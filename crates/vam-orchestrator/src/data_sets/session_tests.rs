//! Sessions, the daily job and what may never be shown.

use super::daily::{DailyJob, LOCK_HOLDER};
use super::moving::Mover;
use super::saving::{Save, Why};
use super::starting::{refuse_without_register, NOTE_FILE};
use super::test_node::Node;
use super::tests::{files, Files, Lab, Logs, SPACE};
use super::*;
use crate::app_queue::SpaceQueues;
use crate::session_end::{Disposition, SettleOutcome};
use vam_storage::app_data_state::{write_held_data, Saving};
use vam_storage::{Cause, DataFrom};

const S: &str = "sess-ds";
const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-ds";
const A: &str = "apps/bills/data/a";

fn a(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    vec![("a".to_string(), bytes.to_vec())]
}

fn a_file(bytes: &[u8]) -> Files {
    files(&[("a", bytes)])
}

fn edit() -> Why {
    Why {
        cause: Cause::AgentEdit,
        who: "run".into(),
        press: None,
    }
}

fn save(node: &Node, session: &str, page: &str) -> Result<(), Reason> {
    let save = Save {
        from: DataFrom::Live,
        why: &edit(),
        at: None,
        limits: moving::NO_LIMITS,
        may_finish: &|| true,
    };
    node.data_session(session).save(page, &save).map(|_| ())
}

// ---- Starts ----

#[test]
fn an_old_copy_in_head_is_never_used_once_there_is_a_row() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    node.add_version(&page, &a_file(b"two"));
    // An older VAM, or a copy of an old HEAD, put the folder back.
    node.set_head(&files(&[(A, b"old"), ("notes.md", b"n")]));
    node.start(S, Some(RUN));
    assert_eq!(node.read(S, A).unwrap(), b"two");
    assert_eq!(node.held_set(S, &page).version, Some(2));
    assert_eq!(node.head(), ["notes.md"]);
    assert_eq!(node.versions(&page).len(), 2);
}

#[test]
fn an_empty_version_and_a_missing_folder_are_the_same() {
    let node = Node::new();
    let page = node.publish("bills", Some("data"));
    node.set_head(&files(&[("notes.md", b"n")]));
    node.start(S, Some(RUN));
    assert_eq!(node.newest(&page), []);
    assert!(!node.tree(S).join("apps/bills/data").exists());
    // No folder, an empty one, and one with only empty folders in it: all are version 1.
    for folder in ["", "apps/bills/data", "apps/bills/data/x/y"] {
        std::fs::create_dir_all(node.tree(S).join(folder)).unwrap();
        save(&node, S, &page).unwrap();
        assert_eq!(node.versions(&page).len(), 1, "{folder:?}");
    }
    let row = node.row(&page).unwrap();
    assert_eq!((row.state, row.state_reason), (State::Safe, None));
    node.write(S, A, b"first");
    save(&node, S, &page).unwrap();
    assert_eq!(node.newest(&page), a(b"first"));
}

#[test]
fn the_fallback_store_starts_no_machine_over_moved_data() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    // VAM could not open its database and runs on an empty one.
    let empty = SqliteWorkflowStore::in_memory().unwrap();
    empty.set_degraded();
    let refused = refuse_without_register(&empty, node.wm.layout()).unwrap_err();
    assert!(refused.to_string().contains("could not open its database"));
    let session = saving::DataSession {
        store: &empty,
        ..node.data_session(S)
    };
    assert!(session.move_before_start().is_err());
    assert_eq!(node.newest(&page), a(b"one"));

    // Without any history there is nothing to miss: it starts machines as before.
    let lab = Lab::new();
    lab.publish("bills", Some("data"));
    refuse_without_register(&empty, &lab.layout).unwrap();
}

// ---- Saves ----

#[test]
fn an_old_machine_can_never_save_over_newer_data() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    node.start(S, Some(RUN));
    node.add_version(&page, &a_file(b"newer"));
    node.write(S, A, b"from the old machine");
    assert_eq!(save(&node, S, &page), Err(Reason::VersionMoved));
    assert_eq!(node.newest(&page), a(b"newer"));
    let row = node.row(&page).unwrap();
    let state = (row.state, row.state_reason.as_deref());
    assert_eq!(state, (State::NotSaved, Some("version_moved")));
    // It stays behind, however often it tries.
    assert_eq!(save(&node, S, &page), Err(Reason::VersionMoved));
    assert_eq!(node.versions(&page).len(), 2);
}

/// The state right after a kill between version 2 and its note.
fn cut_before_the_note(who: &str) -> (Node, String) {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    node.start(S, Some(RUN));
    let mut held = node.held(S);
    node.write(S, A, b"two");
    save(&node, S, &page).unwrap();
    let newest = node.history(&page).newest().unwrap();
    held.get_mut(&page).unwrap().saving = Some(Saving {
        number: 2,
        at_ms: newest.facts.at_ms,
        who: who.to_string(),
        press: None,
        save: Some(Node::at(RUN, 3)),
    });
    write_held_data(node.wm.layout(), S, &held).unwrap();
    (node, page)
}

#[test]
fn a_save_cut_before_its_note_is_recognised() {
    let (node, page) = cut_before_the_note("run");
    node.write(S, A, b"three");
    save(&node, S, &page).unwrap();
    assert_eq!(node.newest(&page), a(b"three"));
    assert_eq!(node.versions(&page).len(), 3);
    let held = node.held_set(S, &page);
    assert_eq!((held.version, held.saving), (Some(3), None));
}

#[test]
fn a_newer_version_from_elsewhere_is_not() {
    let (node, page) = cut_before_the_note("somebody else");
    node.write(S, A, b"three");
    assert_eq!(save(&node, S, &page), Err(Reason::VersionMoved));
    assert_eq!(node.newest(&page), a(b"two"));
}

#[test]
fn not_saved_becomes_safe_after_the_next_good_save() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    node.start(S, Some(RUN));
    let folder = node.tree(S).join("apps/bills/data");
    let aside = node.tree(S).join("aside");
    std::fs::rename(&folder, &aside).unwrap();
    let before = now_ms();
    assert_eq!(save(&node, S, &page), Err(Reason::FolderMissing));
    let row = node.row(&page).unwrap();
    let state = (row.state, row.state_reason.as_deref());
    assert_eq!(state, (State::NotSaved, Some("folder_missing")));
    assert!(row.state_since >= before);
    std::fs::rename(&aside, &folder).unwrap();
    node.write(S, A, b"two");
    save(&node, S, &page).unwrap();
    let row = node.row(&page).unwrap();
    assert_eq!((row.state, row.state_reason), (State::Safe, None));
    assert_eq!(node.newest(&page), a(b"two"));
}

#[test]
fn a_folder_over_the_press_limits_moves_and_ends() {
    let over = usize::try_from(crate::app_data::DEFAULT_MAX_ENTRIES).unwrap() + 1;
    let names: Vec<String> = (0..over).map(|n| format!("{}/{n}", n % 100)).collect();
    let data: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), n.as_bytes())).collect();
    let (node, page) = Node::with_bills(&data);
    let files = || {
        let mut history = node.history(&page);
        let newest = history.newest().unwrap().number;
        history.files(newest).unwrap().1.len()
    };
    assert_eq!(files(), over);
    node.start(S, Some(RUN));
    node.write(S, A, b"one more");
    let reply = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(node.press(S, Some(RUN), &page, "call"));
    assert!(!reply.accepted);
    assert_eq!(node.versions(&page).len(), 1, "a press is over the limit");
    node.end(S, Disposition::Live);
    assert_eq!(files(), over + 1);
}

/// Presses, publishes that rename nothing, and at last the end, all at once (DS-R227).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_press_a_publish_and_an_end_at_once_lose_no_version() {
    for round in 0..15u64 {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.start(S, Some(RUN));
        let node = Arc::new(node);
        let publisher = {
            let node = node.clone();
            std::thread::spawn(move || {
                for _ in 0..5 {
                    node.publish("bills", Some("data"));
                    node.move_all();
                }
            })
        };
        let presses = {
            let (node, page) = (node.clone(), page.clone());
            tokio::spawn(async move {
                let mut saved = Vec::new();
                for n in 0..20u8 {
                    node.write(S, A, &[n]);
                    if !node.press(S, Some(RUN), &page, "call").await.accepted {
                        break;
                    }
                    let outcome = node.outcome(S);
                    let Some(crate::app_data::CheckpointOutcome::Durable { version }) = outcome
                    else {
                        panic!("{outcome:?}");
                    };
                    saved.push((version, n));
                }
                saved
            })
        };
        tokio::time::sleep(Duration::from_millis(round * 5)).await;
        let end = {
            let node = node.clone();
            tokio::task::spawn_blocking(move || node.end(S, Disposition::Live))
        };
        let (_, done) = end.await.unwrap();
        assert!(matches!(done, SettleOutcome::Committed(_)), "{done:?}");
        publisher.join().unwrap();
        // The files are gone after the end, so a later write fails: that is not what is tested.
        let saved = presses.await.unwrap_or_default();
        let mut history = node.history(&page);
        for (version, n) in &saved {
            let bytes = history.read_file(*version, "a", 10).unwrap().unwrap();
            assert_eq!(bytes, [*n], "round {round}, version {version}");
        }
        let numbers: Vec<u64> = node.versions(&page).into_iter().map(|v| v.0).collect();
        let want: Vec<u64> = (1..=numbers.len() as u64).rev().collect();
        assert_eq!(numbers, want, "none missing, none twice");
        assert!(numbers.len() >= saved.len());
        assert!(node
            .head()
            .iter()
            .all(|p| !p.starts_with("apps/bills/data")));
    }
}

/// DS-R235: whoever writes a HEAD or a turn's list, the data stays out of it.
#[test]
fn no_head_writer_puts_app_data_back() {
    let started = || {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.start(S, Some(RUN));
        node.write(S, A, b"two");
        node.write(S, "new.md", b"new");
        (node, page)
    };
    let without = |node: &Node, who: &str| {
        let head = node.head();
        assert!(head.iter().all(|p| !p.contains("/data")), "{who}: {head:?}");
        assert!(head.contains(&"notes.md".to_string()), "{who}: {head:?}");
    };
    for how in [Disposition::Live, Disposition::Stopped] {
        let (node, _) = started();
        node.end(S, how);
        without(&node, "an end");
    }
    // The end of a session nobody planned, and the commit of `POST` snapshot.
    let (node, _) = started();
    node.wm.commit(S, SPACE).unwrap();
    without(&node, "a commit");
    // The session's file names no data set, the register does.
    let (node, _) = started();
    write_held_data(node.wm.layout(), S, &Default::default()).unwrap();
    let turn = node.wm.snapshot_tree_manifest(S, SPACE).unwrap();
    assert!(!node.manifest(&turn).contains(&A.to_string()));
    node.wm.commit(S, SPACE).unwrap();
    without(&node, "a commit of a session that holds none");
    // An upload next to an old copy of the data.
    let (node, _) = started();
    node.set_head(&files(&[(A, b"old"), ("notes.md", b"n")]));
    let put = crate::api::workspace_files::put_file(
        &node.store,
        node.wm.layout(),
        SPACE,
        "workspace/up.md",
        b"up",
    );
    assert!(put.is_ok());
    without(&node, "an upload");
    // A HEAD that was lost and comes back from an old snapshot is the start's to clean.
    let (node, _) = started();
    node.close(S);
    node.wm.release_lock(SPACE, S).unwrap();
    node.set_head(&files(&[(A, b"old"), ("notes.md", b"n")]));
    Mover::new(&node.store, node.wm.layout())
        .finish_cuts(SPACE)
        .unwrap();
    without(&node, "a restored HEAD");
}

/// An app deleted while its machine runs is no failure of the other app's presses.
#[tokio::test]
async fn a_press_beside_a_deleted_app_reports_nothing() {
    let (node, bills) = Node::with_bills(&[("a", b"one")]);
    let other = node.publish("other", Some("data"));
    node.move_all();
    node.start(S, Some(RUN));
    node.store.delete_page("alice", &other).unwrap().unwrap();
    node.write(S, A, b"two");
    let answer = node.press(S, Some(RUN), &bills, "call").await;
    assert!(answer.accepted, "{answer:?}");
    assert!(node.outcome(S).unwrap().durable());
    let failed = "vam.v1.workspace.app_data_checkpoint_failed";
    assert!(node.events(RUN, failed).is_empty());
    assert_eq!(node.newest(&bills), a(b"two"));
}

/// The register changed and the session's own note did not, as when a publish is cut off between
/// the two: what the session has is in no version and no list, so its files stay (DS-R237).
#[test]
fn an_end_keeps_the_files_of_an_app_its_session_does_not_know() {
    for renamed in [false, true] {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.start(S, Some(RUN));
        let path = if renamed {
            node.store
                .set_data_set_folder(&page, "apps/bills/rows")
                .unwrap();
            "apps/bills/rows/a"
        } else {
            write_held_data(node.wm.layout(), S, &Default::default()).unwrap();
            A
        };
        node.write(S, path, b"only here");
        node.end(S, Disposition::Live);
        assert_eq!(node.newest(&page), a(b"one"));
        let kept = node.wm.layout().kept_session_dir(S);
        let kept = kept.join("materialized/workspace").join(path);
        assert_eq!(std::fs::read(kept).unwrap(), b"only here", "{renamed}");
    }
}

// ---- What is never shown ----

#[test]
fn events_and_logs_never_show_app_data() {
    const NAME: &str = "very-secret-name";
    const TEXT: &[u8] = b"very-secret-text";
    let logs = Logs::default();
    let mut events = String::new();
    logs.during(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            // A move, a press, an end, a failed save and an unreadable history.
            let node = Node::new();
            let page = node.publish("bills", Some("data"));
            let path = format!("apps/bills/data/{NAME}");
            node.set_head(&files(&[(path.as_str(), TEXT)]));
            node.start(S, Some(RUN));
            node.write(S, &path, b"very-secret-text 2");
            node.press(S, Some(RUN), &page, "call").await;
            // Someone else's version makes the next save fail.
            node.write(S, &path, b"very-secret-text 4");
            node.add_version(&page, &a_file(b"very-secret-text 5"));
            node.press(S, Some(RUN), &page, "call").await;
            node.end(S, Disposition::Live);
            node.damage(&page);
            node.start("sess-next", Some("run-next"));
            node.end("sess-next", Disposition::Stopped);
            for run in [RUN, "run-next"] {
                for event in node.store.read_outbox_for_run(run, 0).unwrap() {
                    events += &format!("{} {}\n", event.event_type, event.payload);
                }
            }
        });
    });
    let logs = logs.text();
    assert!(events.contains("app_data_unreadable"), "{events}");
    assert!(events.contains("app_data_checkpoint_failed"), "{events}");
    assert!(events.contains("app_data_moved"), "{events}");
    assert!(logs.contains("an app's data can't be read"), "{logs}");
    for text in [&events, &logs] {
        assert!(!text.contains("very-secret"), "{text}");
    }
    assert!(!events.contains(NOTE_FILE));
}

// ---- The daily job ----

const DAY: i64 = 24 * 60 * 60 * 1000;

fn job<'a>(node: &'a Lab, queues: &'a SpaceQueues) -> DailyJob<'a> {
    DailyJob {
        store: &node.store,
        layout: &node.layout,
        queues,
    }
}

/// A node with one app that nothing has moved yet.
fn unmoved() -> (Node, String) {
    let node = Node::new();
    let page = node.publish("bills", Some("data"));
    node.set_head(&files(&[(A, b"one")]));
    (node, page)
}

#[test]
fn the_daily_job_runs_on_a_node_restarted_every_day() {
    let lab = Lab::new();
    lab.publish("first", Some("data"));
    lab.set_head(&files(&[("apps/first/data/x", b"1")]));
    let start = 1_800_000_000_000;
    let queues = SpaceQueues::default();
    // It never ran: the first look after a start runs it.
    assert!(job(&lab, &queues).run_if_due(start).unwrap().is_some());
    assert_eq!(lab.store.data_sets_in_space(SPACE).unwrap().len(), 1);
    // Every "restart" opens the database again. What counts is the time of the last job.
    let again = |at: i64| {
        let store = SqliteWorkflowStore::open(lab.root.path().join("vam.db")).unwrap();
        let store = Arc::new(store);
        let queues = SpaceQueues::default();
        let job = DailyJob {
            store: &store,
            layout: &lab.layout,
            queues: &queues,
        };
        job.run_if_due(at).unwrap().is_some()
    };
    assert!(!again(start + DAY - 1));
    assert!(again(start + DAY));
    assert!(!again(start + DAY + 1));
    assert!(again(start + 3 * DAY));
    // A clock that was set back does not stop it for good.
    assert!(again(start - 30 * DAY));
}

#[tokio::test]
async fn the_daily_job_skips_a_space_in_use() {
    let queues = SpaceQueues::default();
    let tries = |node: &Node, queues: &SpaceQueues| -> bool {
        let done = job(node, queues).run_if_due(now_ms()).unwrap().unwrap();
        let conn = node.store.connection.lock().unwrap();
        conn.execute("DELETE FROM data_set_daily_job", []).unwrap();
        done.contains(SPACE)
    };
    // A session in any state but an ended one, also an app's machine, which holds no run.
    for state in ["CREATING", "RUNNING", "PAUSED", "TERMINATING"] {
        let (node, page) = unmoved();
        node.add_session(S, None);
        let set = |state: &str| {
            let sql = "UPDATE sessions SET observed_state = ?1";
            let conn = node.store.connection.lock().unwrap();
            conn.execute(sql, [state]).unwrap();
        };
        set(state);
        assert!(!tries(&node, &queues), "{state}");
        assert_eq!(node.row(&page), None);
        set("TERMINATED");
        assert!(tries(&node, &queues));
        assert_eq!(node.newest(&page), a(b"one"));
    }
    // A press that runs, a run that is starting, and a machine that is being started.
    let (node, _) = unmoved();
    let turn = queues.call_turn(SPACE).await.unwrap();
    assert!(!tries(&node, &queues));
    drop(turn);
    let start = queues.run_start(SPACE, Duration::ZERO).await.unwrap();
    assert!(!tries(&node, &queues));
    drop(start);
    let start = node.store.space_moves.begin_start(SPACE).await;
    assert!(!tries(&node, &queues));
    drop(start);
    // A session's write lock that is not over yet.
    node.wm.acquire_lock(SPACE, S).unwrap();
    node.store.session_ends.track(S);
    node.store.session_ends.begin_finalize(S);
    assert!(!tries(&node, &queues));
    assert_eq!(node.wm.lock_holder(SPACE).unwrap().as_deref(), Some(S));
    node.wm.release_lock(SPACE, S).unwrap();
    // A parked run's reservation.
    let later = now_ms() / 1000 + 600;
    let reserve = "INSERT INTO run_reservations (run_id, workspace_id, created_at, expires_at)
                   VALUES ('run-parked', ?1, 0, ?2)";
    let sql = |sql: &str, values: &[&dyn rusqlite::ToSql]| {
        let conn = node.store.connection.lock().unwrap();
        conn.execute(sql, values).unwrap();
    };
    node.add_run("elsewhere", "run-parked");
    sql(reserve, &[&SPACE, &later]);
    assert!(!tries(&node, &queues));
    sql("DELETE FROM run_reservations", &[]);
    // A machine that sleeps between two runs.
    let sleeps = "INSERT INTO run_suspend (run_id, state, golden_key, workspace_head, vm_size, dir,
                  bytes, expires_at, created_at, kind, workspace_id)
                  VALUES ('run-slept', 'SUSPENDED', '', '', '', '', 0, 0, 0, 'between_runs', ?1)";
    sql(sleeps, &[&SPACE]);
    assert!(!tries(&node, &queues));
    sql("DELETE FROM run_suspend", &[]);
    assert!(tries(&node, &queues), "now it is free");
    assert_eq!(node.wm.lock_holder(SPACE).unwrap(), None);
}

/// The job works on `SPACE` while the first half of the test runs: its move waits for the lock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_during_the_daily_move_waits_for_that_space_only() {
    let (node, page) = unmoved();
    let node = Arc::new(node);
    let queues = Arc::new(SpaceQueues::new(4, Duration::from_millis(100)));
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (held, is_held) = std::sync::mpsc::channel();
    let holder = {
        let store = node.store.clone();
        std::thread::spawn(move || {
            store.data_set_locks.with(SPACE, || {
                held.send(()).unwrap();
                wait.recv().ok();
            });
        })
    };
    is_held.recv().unwrap();
    let working = {
        let (node, queues) = (node.clone(), queues.clone());
        tokio::task::spawn_blocking(move || job(&node, &queues).run_if_due(now_ms()).unwrap())
    };
    let moves = node.store.space_moves.clone();
    let lock_holder = || node.wm.lock_holder(SPACE).unwrap();
    while lock_holder().as_deref() != Some(LOCK_HOLDER) {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(moves.is_moving(SPACE));
    // Its lock is not stale, and a press gives up after its wait.
    let layout = node.wm.layout();
    crate::manager::reclaim_stale_workspace_lock_at(&node.store, layout, SPACE, S);
    assert_eq!(lock_holder().as_deref(), Some(LOCK_HOLDER));
    assert!(node.wm.acquire_lock(SPACE, S).is_err());
    assert_eq!(
        queues.call_turn(SPACE).await.err(),
        Some(crate::app_queue::Busy::Timeout)
    );
    // Another Space starts at once, this one waits.
    let soon = Duration::from_millis(200);
    let other = tokio::time::timeout(soon, moves.begin_start("bob--ws")).await;
    assert!(other.is_ok());
    assert!(tokio::time::timeout(soon, moves.begin_start(SPACE))
        .await
        .is_err());
    let start = {
        let moves = moves.clone();
        tokio::spawn(async move { moves.begin_start(SPACE).await })
    };
    drop(release);
    holder.join().unwrap();
    let start = tokio::time::timeout(Duration::from_secs(20), start).await;
    assert!(start.is_ok(), "the start goes on when the job is done");
    assert!(working.await.unwrap().unwrap().contains(SPACE));
    assert_eq!(lock_holder(), None);
    assert_eq!(node.newest(&page), a(b"one"));
}

#[test]
fn a_lock_left_by_a_dead_job_is_cleared() {
    // By a start.
    let (node, page) = unmoved();
    node.wm.acquire_lock(SPACE, LOCK_HOLDER).unwrap();
    let layout = node.wm.layout();
    crate::manager::reclaim_stale_workspace_lock_at(&node.store, layout, SPACE, S);
    assert_eq!(node.wm.lock_holder(SPACE).unwrap(), None);
    // By the next job.
    node.wm.acquire_lock(SPACE, LOCK_HOLDER).unwrap();
    let queues = SpaceQueues::default();
    assert!(job(&node, &queues).run_if_due(now_ms()).unwrap().is_some());
    assert_eq!(node.newest(&page), a(b"one"));
    assert_eq!(node.wm.lock_holder(SPACE).unwrap(), None);
}
