use super::*;
use crate::keys::{mint_api_key_secret, MEMBER_SCOPES};

fn store() -> Arc<SqliteWorkflowStore> {
    let store = SqliteWorkflowStore::in_memory().expect("store");
    store.create_user("alice", "alice").expect("alice");
    store.create_user("bob", "bob").expect("bob");
    Arc::new(store)
}

fn sql(store: &SqliteWorkflowStore, statement: &str) {
    store
        .connection
        .lock()
        .expect("lock")
        .execute(statement, [])
        .expect(statement);
}

fn run(store: &SqliteWorkflowStore, run_id: &str, owner: &str) {
    sql(
        store,
        &format!(
            "INSERT INTO runs (run_id, state, revision, owner_user_id, created_at)
             VALUES ('{run_id}', 'RUNNING', 0, '{owner}', 1)"
        ),
    );
}

fn event(store: &SqliteWorkflowStore, run_id: &str, event_type: &str, payload: &str) -> i64 {
    store
        .append_outbox_event(run_id, event_type, payload)
        .expect("event");
    store.stream_latest_sequence().expect("latest")
}

fn always() -> StillValid {
    Box::new(|| true)
}

fn feed(store: &Arc<SqliteWorkflowStore>, user: &str, resume: Option<i64>) -> Feed {
    Feed::open(store.clone(), user, resume, always()).expect("feed")
}

/// The next frame, or `None` if none arrives in `ms` of (paused) time.
async fn next_within(feed: &mut Feed, ms: u64) -> Option<Frame> {
    tokio::time::timeout(Duration::from_millis(ms), feed.next())
        .await
        .ok()
        .flatten()
}

fn seq(frame: &Frame) -> i64 {
    match frame {
        Frame::Event { sequence, .. } => *sequence,
        other => panic!("not an event: {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn replay_then_live_has_no_gap() {
    let store = store();
    run(&store, "r1", "alice");
    let s1 = event(&store, "r1", "vam.v1.a", "{}");
    let s2 = event(&store, "r1", "vam.v1.b", "{}");
    let s3 = event(&store, "r1", "vam.v1.c", "{}");
    let mut f = feed(&store, "alice", Some(s1));
    // The replay: everything after the id the client holds, in order, once.
    assert_eq!(seq(&next_within(&mut f, 100).await.unwrap()), s2);
    assert_eq!(seq(&next_within(&mut f, 100).await.unwrap()), s3);
    assert!(next_within(&mut f, 600).await.is_none(), "nothing repeated");
    // Live events follow with no gap and no duplicate across the switch.
    let s4 = event(&store, "r1", "vam.v1.d", "{}");
    let s5 = event(&store, "r1", "vam.v1.e", "{}");
    assert_eq!(seq(&next_within(&mut f, 600).await.unwrap()), s4);
    assert_eq!(seq(&next_within(&mut f, 100).await.unwrap()), s5);
    assert!(next_within(&mut f, 600).await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_stream_without_a_cursor_starts_live() {
    let store = store();
    run(&store, "r1", "alice");
    event(&store, "r1", "vam.v1.old", "{}");
    let mut f = feed(&store, "alice", None);
    assert!(next_within(&mut f, 600).await.is_none());
    let s = event(&store, "r1", "vam.v1.new", "{}");
    assert_eq!(seq(&next_within(&mut f, 600).await.unwrap()), s);
}

#[tokio::test(start_paused = true)]
async fn a_person_never_gets_another_persons_events_or_a_shared_apps() {
    let store = store();
    run(&store, "mine", "alice");
    run(&store, "his", "bob");
    run(&store, "shared", "alice");
    sql(
        &store,
        "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at)
         VALUES ('app_x', 'alice', 'x', 'shared', 'urn:agent:a', 1)",
    );
    sql(
        &store,
        "UPDATE runs SET app_id = 'app_x' WHERE run_id = 'shared'",
    );
    run(&store, "orphan", "alice");
    sql(
        &store,
        "UPDATE runs SET owner_user_id = NULL WHERE run_id = 'orphan'",
    );
    let mut f = feed(&store, "alice", Some(0));
    event(&store, "his", "vam.v1.secret", "{\"private\":true}");
    event(&store, "shared", "vam.v1.customer", "{}");
    event(&store, "orphan", "vam.v1.orphan", "{}");
    event(&store, "no-such-run", "vam.v1.ghost", "{}");
    let own = event(&store, "mine", "vam.v1.mine", "{\"ok\":1}");
    let got = next_within(&mut f, 600).await.unwrap();
    assert_eq!(seq(&got), own);
    let text = String::from_utf8(got.encode().to_vec()).unwrap();
    assert!(text.contains("\"runId\":\"mine\""), "{text}");
    assert!(text.contains("\"payload\":{\"ok\":1}"), "{text}");
    assert!(!text.contains("private"), "{text}");
    assert!(next_within(&mut f, 600).await.is_none());
    // Bob's stream carries his own run and nothing of Alice's.
    let mut g = feed(&store, "bob", Some(0));
    let got = next_within(&mut g, 600).await.unwrap();
    assert!(matches!(&got, Frame::Event { run_id, .. } if run_id == "his"));
    assert!(next_within(&mut g, 600).await.is_none());
}

#[tokio::test(start_paused = true)]
async fn old_cursor_gets_reset() {
    let store = store();
    run(&store, "r1", "alice");
    let s1 = event(&store, "r1", "vam.v1.a", "{}");
    let s2 = event(&store, "r1", "vam.v1.b", "{}");
    // The first event after the cursor is older than 24 h: one reset, no replay.
    sql(
        &store,
        &format!(
            "UPDATE workflow_outbox SET emitted_at = emitted_at - {} WHERE sequence = {s2}",
            MAX_REPLAY_AGE_SECS + 60
        ),
    );
    let mut f = feed(&store, "alice", Some(s1));
    assert_eq!(
        next_within(&mut f, 100).await.unwrap(),
        Frame::Reset { latest: s2 }
    );
    assert!(next_within(&mut f, 600).await.is_none());
    let s3 = event(&store, "r1", "vam.v1.c", "{}");
    assert_eq!(seq(&next_within(&mut f, 600).await.unwrap()), s3);

    // More than 1,000 waiting: one reset, then live events.
    let store = self::store();
    run(&store, "r1", "alice");
    for _ in 0..(MAX_REPLAY_EVENTS + 5) {
        event(&store, "r1", "vam.v1.x", "{}");
    }
    let latest = store.stream_latest_sequence().unwrap();
    let mut f = feed(&store, "alice", Some(0));
    assert_eq!(
        next_within(&mut f, 100).await.unwrap(),
        Frame::Reset { latest }
    );
    let s = event(&store, "r1", "vam.v1.y", "{}");
    assert_eq!(seq(&next_within(&mut f, 600).await.unwrap()), s);

    // Exactly 1,000 is still a replay.
    let store = self::store();
    run(&store, "r1", "alice");
    for _ in 0..MAX_REPLAY_EVENTS {
        event(&store, "r1", "vam.v1.x", "{}");
    }
    let mut f = feed(&store, "alice", Some(0));
    for _ in 0..MAX_REPLAY_EVENTS {
        assert!(matches!(
            next_within(&mut f, 100).await.unwrap(),
            Frame::Event { .. }
        ));
    }
    assert!(next_within(&mut f, 600).await.is_none());

    // A cursor past the end of the outbox is not trusted either.
    let mut f = feed(&store, "alice", Some(1_000_000));
    assert!(matches!(
        next_within(&mut f, 100).await.unwrap(),
        Frame::Reset { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn slow_client_gets_reset() {
    let store = store();
    run(&store, "r1", "alice");
    event(&store, "r1", "vam.v1.a", "{}");
    let mut f = feed(&store, "alice", None);
    // The client reads nothing while more than 1,000 events pile up.
    for _ in 0..(MAX_REPLAY_EVENTS + 1) {
        event(&store, "r1", "vam.v1.x", "{}");
    }
    let latest = store.stream_latest_sequence().unwrap();
    assert_eq!(
        next_within(&mut f, 100).await.unwrap(),
        Frame::Reset { latest }
    );
    // The backlog is dropped, not buffered: the next event is the next live one.
    let s = event(&store, "r1", "vam.v1.after", "{}");
    assert_eq!(seq(&next_within(&mut f, 600).await.unwrap()), s);
    assert!(f.queue.is_empty());
}

#[tokio::test(start_paused = true)]
async fn notification_hint_is_live_only() {
    let store = store();
    let insert = |id: &str, user: &str| {
        sql(
            &store,
            &format!(
                "INSERT INTO notifications (id, user_id, kind, severity, subject_key, title, body,
                    action, created_at, updated_at)
                 VALUES ('{id}', '{user}', 'run.finished', 'info', '{id}', 't', 'b', '{{}}', 1, 1)"
            ),
        )
    };
    insert("n0", "alice");
    let mut f = feed(&store, "alice", None);
    assert!(
        next_within(&mut f, 600).await.is_none(),
        "existing rows do not announce"
    );
    // Created, read, acted on: each is one hint with no id and data `{}`.
    insert("n1", "alice");
    let hint = next_within(&mut f, 600).await.unwrap();
    assert_eq!(hint, Frame::Notifications);
    let text = String::from_utf8(hint.encode().to_vec()).unwrap();
    assert_eq!(text, "event: notifications.changed\ndata: {}\n\n");
    assert!(!text.contains("id:"));
    sql(
        &store,
        "UPDATE notifications SET read_at = 5 WHERE id = 'n1'",
    );
    assert_eq!(
        next_within(&mut f, 600).await.unwrap(),
        Frame::Notifications
    );
    sql(
        &store,
        "UPDATE notifications SET acted_at = 6, resolved_at = 6, updated_at = 6 WHERE id = 'n1'",
    );
    assert_eq!(
        next_within(&mut f, 600).await.unwrap(),
        Frame::Notifications
    );
    // Another person's notification is not a hint for this stream.
    insert("n2", "bob");
    assert!(next_within(&mut f, 600).await.is_none());
    // Never replayed: a new stream, even one resuming from 0, starts quiet.
    let mut g = feed(&store, "alice", Some(0));
    assert!(next_within(&mut g, 600).await.is_none());
}

#[tokio::test(start_paused = true)]
async fn heartbeat_every_20s() {
    let store = store();
    let mut f = feed(&store, "alice", None);
    let start = Instant::now();
    assert_eq!(f.next().await.unwrap(), Frame::Heartbeat);
    assert_eq!(start.elapsed(), HEARTBEAT);
    assert_eq!(f.next().await.unwrap(), Frame::Heartbeat);
    assert_eq!(start.elapsed(), HEARTBEAT * 2);
    assert_eq!(&Frame::Heartbeat.encode()[..], b": keep-alive\n\n");
}

#[tokio::test(start_paused = true)]
async fn fifth_stream_closes_oldest() {
    let store = store();
    let mut feeds: Vec<Feed> = (0..MAX_STREAMS_PER_PERSON)
        .map(|_| feed(&store, "alice", None))
        .collect();
    let mut bobs = feed(&store, "bob", None);
    assert_eq!(store.streams.count("alice"), 4);
    let fifth = feed(&store, "alice", None);
    assert_eq!(store.streams.count("alice"), 4, "the oldest made room");
    // The oldest ends; the others, the newest and another person's stream carry on.
    assert!(feeds[0].next().await.is_none());
    run(&store, "r1", "alice");
    let s = event(&store, "r1", "vam.v1.a", "{}");
    let mut fifth = fifth;
    for f in feeds.iter_mut().skip(1).chain([&mut fifth]) {
        assert_eq!(seq(&next_within(f, 600).await.unwrap()), s);
    }
    assert!(next_within(&mut bobs, 600).await.is_none());
    // A closed stream frees its place.
    drop(feeds);
    drop(fifth);
    assert_eq!(store.streams.count("alice"), 0);
    assert_eq!(store.streams.count("bob"), 1);
}

#[tokio::test(start_paused = true)]
async fn revoked_token_ends_stream() {
    let store = store();
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = MEMBER_SCOPES.iter().map(|s| s.to_string()).collect();
    store
        .create_api_key_owned("k1", "k1", &secret, "User::\"alice\"", &scopes, "alice")
        .unwrap();
    run(&store, "r1", "alice");
    let check = {
        let store = store.clone();
        let secret = secret.clone();
        move || store.authenticate_bearer(&secret).is_ok()
    };
    let mut f = Feed::open(store.clone(), "alice", None, Box::new(check.clone())).unwrap();
    let s1 = event(&store, "r1", "vam.v1.a", "{}");
    assert_eq!(seq(&next_within(&mut f, 600).await.unwrap()), s1);
    // Revoked: the next event is not sent and the stream ends.
    store.revoke_api_key("k1").unwrap();
    event(&store, "r1", "vam.v1.b", "{}");
    assert!(f.next().await.is_none());
    // The same at a heartbeat, with no event.
    let mut g = Feed::open(store.clone(), "alice", None, Box::new(check)).unwrap();
    assert!(g.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_revocation_drops_frames_already_waiting_in_the_queue() {
    let store = store();
    run(&store, "r1", "alice");
    let s1 = event(&store, "r1", "vam.v1.a", "{}");
    event(&store, "r1", "vam.v1.b", "{}");
    event(&store, "r1", "vam.v1.c", "{}");
    let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let check = {
        let live = live.clone();
        move || live.load(std::sync::atomic::Ordering::SeqCst)
    };
    let mut f = Feed::open(store.clone(), "alice", Some(0), Box::new(check)).unwrap();
    // One read queued all three; the first goes out while the token holds.
    assert_eq!(seq(&next_within(&mut f, 100).await.unwrap()), s1);
    live.store(false, std::sync::atomic::Ordering::SeqCst);
    // The two that were already waiting are not sent.
    assert!(f.next().await.is_none());
    assert!(f.queue.is_empty());
}

/// `n` outbox rows of someone else's run, in one statement.
fn filler(store: &SqliteWorkflowStore, n: i64) {
    sql(
        store,
        &format!(
            "INSERT INTO workflow_outbox (run_id, event_type, payload)
             WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < {n})
             SELECT 'his', 'vam.v1.filler', '{{}}' FROM c"
        ),
    );
}

#[test]
fn one_read_looks_at_a_bounded_slice_of_the_outbox() {
    let store = store();
    run(&store, "his", "bob");
    run(&store, "mine", "alice");
    filler(&store, SCAN_SPAN * 2 + 500);
    let mine = event(&store, "mine", "vam.v1.late", "{}");
    let first = store.stream_fetch("alice", 0, BATCH).unwrap();
    assert!(
        first.rows.is_empty(),
        "alice's event lies past the first slice"
    );
    assert_eq!(first.scanned_to, SCAN_SPAN);
    assert_eq!(first.latest, mine);
    let second = store
        .stream_fetch("alice", first.scanned_to, BATCH)
        .unwrap();
    assert!(second.rows.is_empty());
    assert_eq!(second.scanned_to, SCAN_SPAN * 2);
    let third = store
        .stream_fetch("alice", second.scanned_to, BATCH)
        .unwrap();
    assert_eq!(
        third.rows.iter().map(|r| r.sequence).collect::<Vec<_>>(),
        vec![mine]
    );
    assert_eq!(third.scanned_to, mine);
}

#[tokio::test(start_paused = true)]
async fn a_fresh_resume_over_a_long_outbox_still_finds_the_callers_events() {
    let store = store();
    run(&store, "his", "bob");
    run(&store, "mine", "alice");
    filler(&store, SCAN_SPAN * 3);
    let mine = event(&store, "mine", "vam.v1.late", "{}");
    let mut f = feed(&store, "alice", Some(0));
    // Found across slices at once: no poll wait between them.
    assert_eq!(seq(&next_within(&mut f, 100).await.unwrap()), mine);
    assert!(next_within(&mut f, 600).await.is_none());
}

#[tokio::test(start_paused = true)]
async fn an_old_event_past_the_first_slice_still_resets() {
    let store = store();
    run(&store, "his", "bob");
    run(&store, "mine", "alice");
    filler(&store, SCAN_SPAN * 2);
    let mine = event(&store, "mine", "vam.v1.ancient", "{}");
    sql(
        &store,
        &format!("UPDATE workflow_outbox SET emitted_at = 1 WHERE sequence = {mine}"),
    );
    let mut f = feed(&store, "alice", Some(0));
    assert_eq!(
        next_within(&mut f, 100).await.unwrap(),
        Frame::Reset { latest: mine }
    );
    assert!(next_within(&mut f, 600).await.is_none());
}

#[test]
fn frames_are_single_sse_messages() {
    let e = Frame::Event {
        sequence: 7,
        event_type: "vam.v1.plan.snapshot\nevil: 1".into(),
        run_id: "urn:vam:run:x".into(),
        payload: "not json\nline".into(),
    };
    let text = String::from_utf8(e.encode().to_vec()).unwrap();
    // One id, one event name on one line, one data line: no injected field.
    assert_eq!(text.matches('\n').count(), 4, "{text:?}");
    assert!(text.starts_with("id: 7\nevent: vam.v1.plan.snapshotevil: 1\ndata: "));
    assert!(text.contains("\"payload\":\"not json\\nline\""));
    assert_eq!(
        &Frame::Reset { latest: 9 }.encode()[..],
        b"id: 9\nevent: stream.reset\ndata: {\"latest\":9}\n\n"
    );
}

// ---- live answer text (`reply.delta`) ----

use crate::live_reply::{LiveReply, ReplyState};
use vam_security::secret_forms::StreamPatterns;

/// The next reply of alice's run, with nothing to mask.
fn reply(store: &SqliteWorkflowStore, run_id: &str) -> Arc<LiveReply> {
    let reply = store
        .start_live_reply(run_id, "alice", Vec::new())
        .expect("reply");
    let none: [&str; 0] = [];
    reply.mask_with(Arc::new(StreamPatterns::new(&none).expect("patterns")));
    reply
}

/// `(reply, at, text)` of a live piece.
fn delta(frame: Option<Frame>) -> (u64, u64, String) {
    match frame.expect("a frame") {
        Frame::Reply {
            reply, at, text, ..
        } => (reply, at, text.0),
        other => panic!("not a live piece: {other:?}"),
    }
}

/// The text of the next frame, a live piece or an event type.
async fn next_word(feed: &mut Feed) -> Option<String> {
    Some(match next_within(feed, 600).await? {
        Frame::Reply { text, .. } => text.0,
        Frame::Event { event_type, .. } => format!("<{event_type}>"),
        other => format!("{other:?}"),
    })
}

async fn words(feed: &mut Feed) -> Vec<String> {
    let mut all = Vec::new();
    while let Some(word) = next_word(feed).await {
        all.push(word);
    }
    all
}

fn own_run() -> Arc<SqliteWorkflowStore> {
    let store = store();
    run(&store, "r1", "alice");
    store
}

#[tokio::test(start_paused = true)]
async fn reply_delta_has_no_id() {
    let store = own_run();
    let mut f = feed(&store, "alice", None);
    let mut g = feed(&store, "bob", None);
    let r = reply(&store, "r1");
    r.push("Hello \u{1F600} ");
    let frame = next_within(&mut f, 600).await.unwrap();
    let bytes = String::from_utf8(frame.encode().to_vec()).unwrap();
    assert_eq!(
        bytes,
        format!(
            "event: reply.delta\ndata: {{\"runId\":\"r1\",\"payload\":{{\"reply\":{},\"at\":0,\"text\":\"Hello \u{1F600} \"}}}}\n\n",
            r.number()
        )
    );
    assert!(!format!("{frame:?}").contains("Hello"));
    // While the reply is still being written, the next words join the first.
    r.push("world");
    assert_eq!(
        delta(next_within(&mut f, 600).await),
        (r.number(), 9, "world".to_string())
    );
    assert_eq!(r.state(), ReplyState::Open);
    assert!(next_within(&mut f, 600).await.is_none());
    assert!(next_within(&mut g, 600).await.is_none(), "another person");
    // The resume cursor did not move.
    let s = event(&store, "r1", "vam.v1.a", "{}");
    assert_eq!(seq(&next_within(&mut f, 600).await.unwrap()), s);
}

#[tokio::test(start_paused = true)]
async fn finished_text_then_events_then_new_text() {
    let store = own_run();
    let mut f = feed(&store, "alice", None);
    // A reply that ends between two reads.
    let first = reply(&store, "r1");
    first.push("Let me ");
    assert_eq!(words(&mut f).await, ["Let me "]);
    first.push("check.");
    first.finish(false);
    event(&store, "r1", "tool", "{}");
    let second = reply(&store, "r1");
    second.push("Done.");
    assert_eq!(words(&mut f).await, ["check.", "<tool>", "Done."]);

    // A reply that was not there before the outbox was read waits for the next look: steps
    // of the reply before it may not have been read.
    second.finish(false);
    assert_eq!(words(&mut f).await, Vec::<String>::new());
    let third = reply(&store, "r1");
    third.push("later");
    third.advance();
    let (finished, open) = f.live_pieces(&Default::default(), true);
    assert!(finished.is_empty() && open.is_empty());
    assert_eq!(words(&mut f).await, ["later"]);

    // A long replay: the reply being written comes after the last stored event.
    let store = own_run();
    for _ in 0..(BATCH * 2 + 5) {
        event(&store, "r1", "x", "{}");
    }
    let done = reply(&store, "r1");
    done.push("finished");
    done.finish(false);
    let writing = reply(&store, "r1");
    writing.push("writing");
    let mut f = feed(&store, "alice", Some(0));
    // Only the newest reply for a new stream (the finished one is before it).
    let mut all = words(&mut f).await;
    assert_eq!(all.pop().as_deref(), Some("writing"));
    assert_eq!(all.len(), BATCH * 2 + 5);
    assert!(all.iter().all(|w| w == "<x>"));
}

#[tokio::test(start_paused = true)]
async fn reset_sends_the_reply_again() {
    let store = own_run();
    let first = reply(&store, "r1");
    first.push("old");
    first.finish(false);
    let second = reply(&store, "r1");
    second.push("new");
    // A stream that opens during the run gets the newest reply from 0, and no earlier one.
    let mut f = feed(&store, "alice", None);
    assert_eq!(
        delta(next_within(&mut f, 600).await),
        (second.number(), 0, "new".to_string())
    );
    assert!(next_within(&mut f, 600).await.is_none());
    for _ in 0..(MAX_REPLAY_EVENTS + 1) {
        event(&store, "r1", "x", "{}");
    }
    second.push("er");
    let reset = next_within(&mut f, 600).await.unwrap();
    assert!(matches!(reset, Frame::Reset { .. }), "{reset:?}");
    assert_eq!(
        delta(next_within(&mut f, 600).await),
        (second.number(), 0, "newer".to_string())
    );
    assert!(next_within(&mut f, 600).await.is_none());
}

#[tokio::test(start_paused = true)]
async fn slow_stream_gets_previous_then_current() {
    let store = own_run();
    let mut f = feed(&store, "alice", None);
    let a = reply(&store, "r1");
    a.push("a1");
    assert_eq!(words(&mut f).await, ["a1"]);
    a.push("a2");
    a.finish(false);
    let b = reply(&store, "r1");
    b.push("b");
    b.finish(false);
    assert_eq!(words(&mut f).await, ["a2", "b"]);
    // Three replies while nothing was read: the oldest of them is skipped.
    for text in ["c", "d", "e"] {
        let r = reply(&store, "r1");
        r.push(text);
        r.finish(false);
    }
    assert_eq!(words(&mut f).await, ["d", "e"]);
}

#[tokio::test(start_paused = true)]
async fn no_live_text_after_the_token_ends() {
    let store = own_run();
    let valid = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let check = valid.clone();
    let mut f = Feed::open(
        store.clone(),
        "alice",
        None,
        Box::new(move || check.load(Ordering::SeqCst)),
    )
    .unwrap();
    let r = reply(&store, "r1");
    // More than one message, so some are waiting when the token ends.
    r.push(&"x".repeat(40 * 1024));
    assert_eq!(delta(next_within(&mut f, 600).await).2.len(), 16 * 1024);
    valid.store(false, Ordering::SeqCst);
    r.push("more");
    assert!(next_within(&mut f, 600).await.is_none());
    assert!(f.queue.is_empty(), "what waited is gone");
}

/// However a run ends, nothing of its live text is sent afterwards and memory lets it go.
#[tokio::test(start_paused = true)]
async fn an_ended_run_has_no_live_text() {
    type End = fn(&SqliteWorkflowStore);
    let ends: [(&str, End); 6] = [
        ("finished", |s| {
            s.complete_run_with_result("r1", "SUCCEEDED", "{}").unwrap()
        }),
        ("failed", |s| {
            s.complete_run_with_result("r1", "FAILED", "{}").unwrap()
        }),
        ("stopped", |s| {
            s.update_run_state("r1", "CANCELLED").unwrap()
        }),
        ("expired", |s| {
            let expired = s.expire_over_active_budget(1_000_000).unwrap();
            assert_eq!(expired.len(), 1);
        }),
        // Revoked access stops a background job's run as a stop does.
        ("a stopped background job", |s| {
            sql(s, "UPDATE runs SET source = 'background:job_1'");
            s.update_run_state("r1", "CANCELLED").unwrap();
        }),
        ("the run row is gone", |s| {
            sql(s, "DELETE FROM runs WHERE run_id = 'r1'");
            // The next reply of any run sweeps.
            s.sweep_live_runs();
        }),
    ];
    for (name, end) in ends {
        let store = own_run();
        run(&store, "r2", "alice");
        sql(
            &store,
            "UPDATE runs SET spec_json = '{\"maxDuration\":\"30s\"}', active_since = 1
             WHERE run_id = 'r1'",
        );
        let mut f = feed(&store, "alice", None);
        let r = reply(&store, "r1");
        r.push(&"x".repeat(40 * 1024));
        assert_eq!(delta(next_within(&mut f, 600).await).2.len(), 16 * 1024);
        assert!(!f.queue.is_empty());
        end(&store);
        r.push("late");
        while let Some(frame) = next_within(&mut f, 600).await {
            assert!(!matches!(frame, Frame::Reply { .. }), "{name}: {frame:?}");
        }
        assert!(store.live.of_owner("alice").is_empty(), "{name}");
        assert_eq!(r.state(), ReplyState::Dropped, "{name}");
    }
}

/// The check before each piece holds by itself, before memory has heard of the end.
#[tokio::test(start_paused = true)]
async fn a_waiting_piece_of_a_run_that_is_no_longer_theirs_is_not_sent() {
    for change in [
        "state = 'FAILED'",
        "owner_user_id = 'bob'",
        "source = 'delegate:x'",
    ] {
        let store = own_run();
        let mut f = feed(&store, "alice", None);
        let r = reply(&store, "r1");
        r.push(&"x".repeat(40 * 1024));
        assert_eq!(delta(next_within(&mut f, 600).await).2.len(), 16 * 1024);
        sql(&store, &format!("UPDATE runs SET {change}"));
        r.push("late");
        assert!(next_within(&mut f, 600).await.is_none(), "{change}");
    }
}
