use super::*;
use crate::secrets::{SecretKind, SecretsVault};
use vam_security::secret_forms::SecretRedactor;

const OWNER: &str = "user-a";

fn store_with_vault() -> (Arc<SqliteWorkflowStore>, Arc<SecretsVault>) {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    store.set_host_vault(&vault);
    (store, vault)
}

fn put_org(vault: &SecretsVault, id: &str, value: &str) {
    vault
        .put_secret(id, value, SecretKind::Egress, &[], None)
        .unwrap();
}

/// A value made at run time, never a literal credential.
fn value(tag: &str) -> String {
    format!("{tag}-{}", "q7Zr0pLm".repeat(3))
}

fn patterns<S: AsRef<[u8]>>(secrets: &[S]) -> Arc<StreamPatterns> {
    Arc::new(StreamPatterns::new(secrets).unwrap())
}

/// The tools sent with the request.
fn sent() -> Vec<String> {
    vec!["write_file".into()]
}

fn reply_with(secrets: &[&str]) -> LiveReply {
    let reply = LiveReply::new(1, sent());
    reply.mask_with(patterns(secrets));
    reply
}

/// All the live text a new reader gets, checked for `at`.
fn text_of(reply: &LiveReply) -> String {
    let (pieces, _) = reply.pieces(&mut Sent::default());
    let mut text = String::new();
    for piece in pieces {
        assert_eq!(piece.at, text.encode_utf16().count() as u64);
        text.push_str(&piece.text);
    }
    text
}

/// Writes `raw` a few characters at a time and reads after each: returns the joined live
/// text before the reply ended and after it.
fn written(reply: &LiveReply, raw: &str, calls_read: bool) -> (String, String) {
    let mut sent = Sent::default();
    let mut joined = String::new();
    let chars: Vec<char> = raw.chars().collect();
    for chunk in chars.chunks(3) {
        reply.push(&chunk.iter().collect::<String>());
        reply.advance();
        let (pieces, _) = reply.pieces(&mut sent);
        joined.extend(pieces.into_iter().map(|p| p.text));
    }
    let open = joined.clone();
    reply.finish(calls_read);
    let (pieces, state) = reply.pieces(&mut sent);
    assert_eq!(state, ReplyState::Done);
    joined.extend(pieces.into_iter().map(|p| p.text));
    assert_eq!(joined, text_of(reply));
    (open, joined)
}

/// The same, for a reply where the log reads calls as the recorder does: from the whole text.
fn written_as_logged(raw: &str) -> (String, String) {
    let calls = !vam_spec::text_tool_calls::extract_tool_calls_from_text(raw, &sent()).is_empty();
    written(&reply_with(&[]), raw, calls)
}

#[test]
fn a_rotated_secret_is_masked_in_the_next_reply() {
    let (store, vault) = store_with_vault();
    let (first, second, own, other) = (value("one"), value("two"), value("own"), value("oth"));
    put_org(&vault, "crm/api-key", &first);
    vault
        .put_secret_with_owner("mine/key", &own, SecretKind::Egress, &[], None, OWNER)
        .unwrap();
    vault
        .put_secret_with_owner(
            "theirs/key",
            &other,
            SecretKind::Egress,
            &[],
            None,
            "user-b",
        )
        .unwrap();
    let text = format!("{first} {second} {own} {other}");
    let masked = |patterns: Arc<StreamPatterns>| {
        let reply = LiveReply::new(1, sent());
        reply.mask_with(patterns);
        written(&reply, &text, false).1
    };

    let before = store.read_live_patterns(OWNER).unwrap();
    // The organisation's and the owner's own, never another person's.
    let expect = |values: [&str; 2]| SecretRedactor::new(&values).redact_str(&text).into_owned();
    assert_eq!(masked(before.clone()), expect([&first, &own]));
    // The same rows: the same prepared set.
    assert!(Arc::ptr_eq(
        &before,
        &store.read_live_patterns(OWNER).unwrap()
    ));

    put_org(&vault, "crm/api-key", &second);
    let after = store.read_live_patterns(OWNER).unwrap();
    assert!(!Arc::ptr_eq(&before, &after));
    assert_eq!(masked(after), expect([&second, &own]));
}

#[tokio::test]
async fn reading_for_masking_leaves_no_trace() {
    let (store, vault) = store_with_vault();
    put_org(&vault, "crm/api-key", &value("org"));
    vault
        .put_secret_with_owner(
            "mine/key",
            &value("own"),
            SecretKind::Inference,
            &[],
            None,
            OWNER,
        )
        .unwrap();
    let events = store.stream_latest_sequence().unwrap();

    live_patterns(store.clone(), OWNER.to_string())
        .await
        .unwrap();

    let listed = vault.list_metadata().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|secret| secret.last_used_at.is_none()));
    assert_eq!(store.stream_latest_sequence().unwrap(), events);
}

#[test]
fn unreadable_secret_means_no_live_text() {
    let unreadable = |store: &SqliteWorkflowStore| {
        assert_eq!(
            store.read_live_patterns(OWNER).unwrap_err(),
            SecretsUnreadable
        );
    };
    // No vault.
    unreadable(&SqliteWorkflowStore::in_memory().unwrap());

    // One row of two that does not decrypt: no partial set.
    let (store, vault) = store_with_vault();
    put_org(&vault, "crm/api-key", &value("good"));
    let other_key = SecretsVault::new(store.clone(), [9u8; 32]);
    put_org(&other_key, "crm/other-key", &value("lost"));
    unreadable(&store);

    // The list cannot be read.
    let (store, _vault) = store_with_vault();
    store
        .connection
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE host_secrets")
        .unwrap();
    unreadable(&store);

    // Turned off, the run's earlier text is gone and it gets no more.
    let reply = store.start_live_reply("run-1", OWNER, sent()).unwrap();
    reply.mask_with(patterns::<&str>(&[]));
    reply.push("before");
    reply.advance();
    store.live.turn_off("run-1");
    assert_eq!(reply.state(), ReplyState::Dropped);
    assert_eq!(text_of(&reply), "");
    assert!(store.start_live_reply("run-1", OWNER, sent()).is_none());
    assert!(store.live.of_owner(OWNER).is_empty());
}

#[test]
fn json_is_held_only_when_it_starts_like_a_call() {
    for key in [
        "name",
        "tool",
        "cmd",
        "tool_input",
        "arguments",
        "args",
        "parameters",
    ] {
        let reply = reply_with(&[]);
        reply.push(&format!("Now: {{ \n \"{key}\": \"wri"));
        reply.advance();
        assert_eq!(text_of(&reply), "Now: ", "{key} is held");
    }
    // Shown as it is written.
    for raw in [
        r#"Sum: {"total": 42, "rows": ["#,
        r#"{"result": {"name": "write_file", "arguments": {"#,
        "In Rust { let name = \"x\"; } and {name} or {\n  'name': 1",
        r#"{"id": 1, "name": "write_file", "arguments": {"path""#,
        r#"{"names": ["a"#,
        r#"{"nam": "#,
        "a brace { and more",
    ] {
        let reply = reply_with(&[]);
        for c in raw.chars() {
            reply.push(&c.to_string());
            reply.advance();
        }
        assert_eq!(text_of(&reply), raw);
    }
    // Only the brace itself waits, until the next character tells.
    let reply = reply_with(&[]);
    reply.push("a { ");
    reply.advance();
    assert_eq!(text_of(&reply), "a ");

    // A complete call, and all after it, is never shown; an escaped key is a key too.
    for call in [
        r#"{"name": "write_file", "arguments": {"path": "a}.txt", "content": "{\"x\":1}"}}"#,
        r#"{"tool": "read_file", "tool_input": "a.txt"}"#,
        r#"{"cmd": ["ls", "-l"]}"#,
        r#"{"n\u0061me": "write_file"}"#,
    ] {
        let raw = format!("Let me do it.\n{call}\nDone {{\"total\": 1}}.");
        let (open, done) = written_as_logged(&raw);
        assert_eq!(open, "Let me do it.\n", "{call}");
        assert_eq!(done, "Let me do it.\n", "{call}");
    }
}

/// A brace in prose, or JSON that breaks off, hides no call from the gate: the parser looks
/// past it too.
#[test]
fn a_call_after_broken_json_stays_hidden() {
    let call = r#"{"name": "write_file", "arguments": {"path": "a.txt", "content": "x"}}"#;
    for before in [
        "It starts with `{\"`. Now: ",
        "Shape: {\"total\": 1, ...\nNow: ",
        "{\"note\": \"x\", ",
        "println!(\"{\"); then ",
        "Use `echo '{\"a\":'` first.\n",
        "{\"a\": [1, 2} ",
        "{\"a\": tru ",
        "{\"name\" is the first key. ",
    ] {
        let (open, done) = written_as_logged(&format!("{before}{call} after"));
        // At most the brace of the call shows, when a quote before it was still open.
        assert_eq!(open.trim_end_matches('{'), before, "{before}");
        assert_eq!(done, open, "{before}");
    }
    // No JSON goes on over "\nN", so whatever comes before it, the call is outermost there.
    let parts = [
        "{",
        "}",
        "{\"",
        "\"",
        "[",
        "]",
        ":",
        ",",
        "\\",
        " ",
        "1",
        "true",
        "a",
        "\"name\"",
        "{\"a\":",
        "{\"name\":",
        "{\"id\": 1}",
        "\n",
        "\u{e9}",
    ];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..20_000 {
        let mut raw = String::new();
        for _ in 0..12 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            raw.push_str(parts[(seed % parts.len() as u64) as usize]);
        }
        raw.push_str("\nNow: ");
        raw.push_str(call);
        raw.push_str(" after");
        let (open, done) = written_as_logged(&raw);
        assert!(!open.contains(call), "{raw:?} shows {open:?}");
        if vam_spec::text_tool_calls::extract_tool_calls_from_text(&raw, &sent()).is_empty() {
            assert_eq!(done, raw);
        }
    }
    // Deep nesting that ends in prose is read again and again, but not for long.
    let started = std::time::Instant::now();
    let deep = format!("{} oops", "{\"a\":".repeat(40_000));
    let reply = reply_with(&[]);
    reply.push(&deep);
    reply.finish(false);
    assert_eq!(text_of(&reply), deep);
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
}

#[test]
fn held_json_that_is_no_call_is_sent_in_place() {
    // Complete and not a call: shown at once, also a `cmd` that is no list.
    for json in [
        r#"{"name": 7}"#,
        // Only names a tool that was not sent, as the log reads it (TU-R330).
        r#"{"name": "Asha", "age": 30}"#,
        r#"{"cmd": "ls"}"#,
        r#"{"args": [1, 2]}"#,
        r#"{"name": "a", }"#,
    ] {
        let raw = format!("See {json} there.");
        let (open, done) = written_as_logged(&raw);
        assert_eq!(open, raw, "{json}");
        assert_eq!(done, raw, "{json}");
    }
    // Cut off.
    let raw = r#"Calling {"name": "write_file", "arguments": {"path": "a"#;
    let (open, done) = written_as_logged(raw);
    assert_eq!(open, "Calling ");
    assert_eq!(done, raw);
    // Cut off after a call whose name came late, and so was shown.
    let raw = r#"{"id": 1, "name": "w"} and {"name": "cut"#;
    let (_, done) = written_as_logged(raw);
    assert_eq!(done, raw);
    // Beside a native call the log reads nothing from the text: all of it, in order.
    let raw = r#"First {"name": "write_file"} then {"total": 2} and more."#;
    let (open, done) = written(&reply_with(&[]), raw, false);
    assert_eq!(open, "First ");
    assert_eq!(done, raw);
    // A secret across the start of what stays hidden is masked once and not repeated.
    let secret = r#"pa55w0rd-9Xq2Lm{"name":"write_file"#;
    let raw = r#"key pa55w0rd-9Xq2Lm{"name":"write_file", "x": 1} end"#;
    let (_, done) = written(&reply_with(&[secret]), raw, true);
    assert_eq!(done, "key ***");
    let (_, done) = written(&reply_with(&[secret]), raw, false);
    assert_eq!(done, r#"key ***", "x": 1} end"#);
}

#[test]
fn at_counts_utf16_units() {
    let reply = reply_with(&[]);
    let mut sent = Sent::default();
    let mut at = Vec::new();
    for text in ["a\u{e9}", "\u{1f511}", "\u{4e2d}", "z"] {
        reply.push(text);
        reply.advance();
        let (pieces, _) = reply.pieces(&mut sent);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].text, text);
        at.push(pieces[0].at);
    }
    assert_eq!(at, [0, 2, 4, 5]);
    // A new reader starts from the beginning.
    assert_eq!(text_of(&reply), "a\u{e9}\u{1f511}\u{4e2d}z");
}

#[test]
fn long_text_is_split_on_characters() {
    let reply = reply_with(&[]);
    // Three bytes a character: 16 KB falls inside one.
    let text = "\u{4e2d}".repeat(15_000);
    reply.push(&text);
    reply.advance();
    let (pieces, _) = reply.pieces(&mut Sent::default());
    assert_eq!(pieces.len(), 3);
    assert!(pieces.iter().all(|p| p.text.len() <= MAX_PIECE_BYTES));
    assert_eq!(pieces[0].text.len(), MAX_PIECE_BYTES - 1);
    assert_eq!(pieces[1].at, pieces[0].text.chars().count() as u64);
    assert_eq!(text_of(&reply), text);
}

#[test]
fn live_text_stops_at_256_kb() {
    let reply = reply_with(&[]);
    reply.push(&"a".repeat(MAX_REPLY_BYTES - 1));
    reply.advance();
    // Two bytes, with room for one: the character is left out, and all after it.
    reply.push("\u{e9}b");
    reply.advance();
    reply.push("c");
    reply.advance();
    assert_eq!(text_of(&reply), "a".repeat(MAX_REPLY_BYTES - 1));
    reply.finish(false);
    assert_eq!(reply.state(), ReplyState::Done);
    assert_eq!(text_of(&reply).len(), MAX_REPLY_BYTES - 1);

    // Counted after masking: a long secret takes three bytes.
    let secret = value("cap").repeat(4);
    let reply = reply_with(&[&secret]);
    reply.push(&"a".repeat(MAX_REPLY_BYTES - 10));
    reply.push(&secret);
    reply.push("tail");
    reply.finish(false);
    assert_eq!(
        text_of(&reply),
        format!("{}***tail", "a".repeat(MAX_REPLY_BYTES - 10))
    );
}

#[test]
fn each_reply_gets_a_larger_number() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vam.db");
    let store = SqliteWorkflowStore::open(&path).unwrap();
    let first = store
        .start_live_reply("run-1", OWNER, sent())
        .unwrap()
        .number();
    // The next round, and a retry after a failure.
    let failed = store.start_live_reply("run-1", OWNER, sent()).unwrap();
    failed.drop_text();
    let retry = store
        .start_live_reply("run-1", OWNER, sent())
        .unwrap()
        .number();
    assert!(first < failed.number() && failed.number() < retry);
    // Two replies in the same millisecond, and a clock set back.
    let one = store
        .live
        .start("run-2", OWNER, 5_000, 0, sent())
        .unwrap()
        .number();
    let two = store
        .live
        .start("run-2", OWNER, 5_000, 0, sent())
        .unwrap()
        .number();
    let three = store
        .live
        .start("run-2", OWNER, 10, 0, sent())
        .unwrap()
        .number();
    assert_eq!((one, two, three), (5_000, 5_001, 5_002));

    // After a node restart with the clock behind the run's stored events.
    store
        .append_outbox_event("run-1", "tool.invoked", "{}")
        .unwrap();
    let stored_at = now_ms() / 1000 + 3_600;
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE workflow_outbox SET emitted_at = ?1",
            [stored_at as i64],
        )
        .unwrap();
    drop(store);
    let store = SqliteWorkflowStore::open(&path).unwrap();
    let after = store
        .start_live_reply("run-1", OWNER, sent())
        .unwrap()
        .number();
    assert_eq!(after, (stored_at + 1) * 1000);
    assert!(after > retry && after < 1 << 53);
}

#[test]
fn only_the_newest_reply_and_the_complete_one_before_are_kept() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let start = |raw: &str| {
        let reply = store.start_live_reply("run-1", OWNER, sent()).unwrap();
        reply.mask_with(patterns::<&str>(&[]));
        reply.push(raw);
        reply.advance();
        reply
    };
    let kept = || {
        let mut runs = store.live.of_owner(OWNER);
        assert_eq!(runs.len(), 1);
        runs.pop().unwrap()
    };
    let one = start("one");
    one.finish(false);
    let two = start("two");
    two.finish(false);
    let failed = start("failed");
    assert!(Arc::ptr_eq(kept().previous.as_ref().unwrap(), &two));
    failed.drop_text();
    // The failed one gives no place away.
    let three = start("three");
    assert!(Arc::ptr_eq(kept().previous.as_ref().unwrap(), &two));
    assert!(Arc::ptr_eq(kept().current.as_ref().unwrap(), &three));
    assert_eq!(kept().newest, three.number());
    assert_eq!(kept().run_id, "run-1");
    assert!(store.live.of_owner("user-b").is_empty());

    store.live.end_run("run-1");
    assert!(store.live.run_ids().is_empty());
    for reply in [two, three] {
        assert_eq!(reply.state(), ReplyState::Dropped);
        assert_eq!(text_of(&reply), "");
        reply.push("more");
        reply.advance();
        reply.finish(false);
        assert_eq!(text_of(&reply), "");
        assert_eq!(reply.state(), ReplyState::Dropped);
    }
}

#[test]
fn nothing_is_shown_without_secrets_and_debug_prints_no_text() {
    let reply = LiveReply::new(7, sent());
    reply.push("words");
    reply.advance();
    assert_eq!(text_of(&reply), "");
    reply.finish(false);
    assert_eq!(reply.state(), ReplyState::Dropped);

    let reply = reply_with(&[]);
    reply.push("marker-words");
    reply.advance();
    let (pieces, _) = reply.pieces(&mut Sent::default());
    let printed = format!("{reply:?} {pieces:?}");
    assert!(!printed.contains("marker-words"), "{printed}");
}
