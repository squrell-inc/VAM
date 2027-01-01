use serde_json::{json, Value};
use vam_spec::v1::tool_intent_response::Disposition;
use vam_spec::v1::{PermissionDecision, ToolDefault};

use super::*;
use crate::chores::tests::{caller, sql, started_by};
use crate::outbox::tests::{fixture_for, intent_signed, Fx, Perms, AGENT, SESSION};
use crate::users::UserRole;

const RULE: (&str, PermissionDecision) = (TARGET, PermissionDecision::Allow);

/// A run that `ada` started herself in a chat of her own workspace.
struct World {
    fx: Fx,
    space: String,
    thread: String,
}

fn world() -> World {
    world_with(Perms::Rules(ToolDefault::Deny, vec![RULE]))
}

fn world_with(perms: Perms) -> World {
    let fx = fixture_for("ada", perms, json!({}));
    started_by(&fx, &caller("ada", UserRole::Member));
    let made = fx
        .store
        .create_space("ada", Some(AGENT), "Work", "api", None);
    let space = made.unwrap().space_id;
    let made = fx.store.create_thread("ada", &space, "Chat", "api");
    let thread = made.unwrap().thread_id;
    let run = fx.run.clone();
    place(&fx, &run, &space, &thread);
    crate::whose_words::screen_run(&fx.store, &run, &[], true);
    World { fx, space, thread }
}

/// Writes the run's workspace and chat, as a start records them.
fn place(fx: &Fx, run: &str, space: &str, thread: &str) {
    sql(
        fx,
        &format!(
            "UPDATE runs SET space_id = '{space}', spec_json = \
             json_set(spec_json, '$.spaceId', '{space}', '$.threadId', '{thread}') \
             WHERE run_id = '{run}'"
        ),
    );
}

fn offered(store: &SqliteWorkflowStore) -> bool {
    let mut tools = Vec::new();
    crate::session::gate_open_thread(&mut tools, store, SESSION);
    tools.iter().any(|tool| tool.tool_name == TOOL)
}

// The texts of the spec, written out so that a change of one shows here.
const NOT_ALLOWED_TEXT: &str = "open_thread_not_allowed: only a run your person or their \
                                schedule started, or the report of a hand-off, can open a thread";
const LIMIT_TEXT: &str =
    "open_thread_limit: this chat opened 5 threads in 12 hours. Ask the rest here";
const NOT_SAVED_TEXT: &str = "open_thread: VAM could not save this. No thread was opened";

fn ask(title: &str, message: &str, key: &str) -> Value {
    json!({ "title": title, "message": message, "key": key })
}

fn call(w: &World, args: Value) -> Result<Value, String> {
    call_at(w, args, crate::spaces::now())
}

fn call_at(w: &World, args: Value, now: i64) -> Result<Value, String> {
    let args = vam_spec::harness::json_to_struct(&args).unwrap();
    run_at(&w.fx.store, SESSION, &args, now).map(|text| serde_json::from_str(&text).unwrap())
}

/// Opens a thread for `key` and gives its id.
fn open(w: &World, key: &str) -> String {
    let answer = call(w, ask("Units", "How many?", key)).unwrap();
    assert_eq!(answer["opened"], true, "{key}");
    answer["threadId"].as_str().unwrap().to_string()
}

fn count(w: &World, sql: &str) -> i64 {
    let conn = w.fx.store.connection.lock().unwrap();
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn records(w: &World) -> i64 {
    count(w, "SELECT COUNT(*) FROM prepared_threads")
}

fn threads(w: &World) -> i64 {
    count(w, "SELECT COUNT(*) FROM threads")
}

// ---- who may open one ------------------------------------------------------------------------

#[test]
fn open_thread_needs_its_own_rule() {
    use PermissionDecision::{Allow, Ask, Deny};
    assert!(offered(&world().fx.store));
    for perms in [
        Perms::Rules(ToolDefault::Deny, vec![]),
        Perms::Rules(ToolDefault::Allow, vec![]),
        Perms::Rules(ToolDefault::Deny, vec![("tools:*", Allow)]),
        Perms::Rules(ToolDefault::Deny, vec![("builtin:delegate_run", Allow)]),
        Perms::Rules(ToolDefault::Allow, vec![(TARGET, Ask)]),
        Perms::Rules(ToolDefault::Allow, vec![(TARGET, Deny)]),
        Perms::Legacy,
    ] {
        assert!(!offered(&world_with(perms).fx.store));
    }
}

#[test]
fn a_company_rule_still_asks_or_denies() {
    let w = world();
    let mut catalog = crate::session::builtin_tool_catalog();
    catalog.extend(crate::outbox::catalog_entries());
    crate::session::gate_open_thread(&mut catalog, &w.fx.store, SESSION);
    w.fx.store.record_tool_catalog(SESSION, &catalog).unwrap();
    crate::session_targets::assemble_session_targets(&w.fx.store, SESSION, &catalog, &[]).unwrap();
    let args = vam_spec::harness::json_to_struct(&json!({
        "title": "Units", "message": "How many?", "key": "k"
    }))
    .unwrap();
    let ask = || {
        let digest = vam_spec::validation::host_tool_digest(TOOL);
        intent_signed(&w.fx, TOOL, &args, digest)
    };
    let company = |rule: &str| {
        sql(
            &w.fx,
            &format!(
                "UPDATE session_tool_targets SET org_rule = '{rule}' WHERE tool_name = '{TOOL}'"
            ),
        );
    };

    let free = ask();
    assert_eq!(
        free.disposition,
        Disposition::Authorized as i32,
        "{:?}",
        free.error
    );
    assert!(free.approval_request_id.is_none());

    company("deny");
    assert_eq!(ask().disposition, Disposition::Denied as i32);
    company("ask");
    let asked = ask();
    assert_eq!(asked.disposition, Disposition::Suspended as i32);
    assert!(asked.approval_request_id.is_some());
}

#[test]
fn a_skill_tool_named_open_thread_is_refused() {
    use crate::session::{builtin_tool_catalog, merge_tool_catalog};
    let clash = ToolCatalogEntry {
        command: "bun".to_string(),
        skill_name: "tidy".to_string(),
        ..catalog_entry()
    };
    // Also in a session that isn't offered the tool.
    let plain = builtin_tool_catalog();
    let mut offered = plain.clone();
    offered.push(catalog_entry());
    assert!(merge_tool_catalog(offered.clone(), vec![], vec![]).is_ok());
    for builtins in [plain, offered] {
        for (skills, hosted) in [(vec![clash.clone()], vec![]), (vec![], vec![clash.clone()])] {
            let refused = merge_tool_catalog(builtins.clone(), skills, hosted).unwrap_err();
            assert!(refused
                .to_string()
                .contains("name collision: 'open_thread'"));
        }
    }
}

/// The spec of the first run, moved to another chat.
fn spec_of(w: &World, space: &str, thread: &str) -> String {
    let stored: String = {
        let conn = w.fx.store.connection.lock().unwrap();
        conn.query_row(
            "SELECT spec_json FROM runs WHERE run_id = ?1",
            [&w.fx.run],
            |row| row.get(0),
        )
        .unwrap()
    };
    let mut spec: serde_json::Value = serde_json::from_str(&stored).unwrap();
    spec["spaceId"] = json!(space);
    spec["threadId"] = json!(thread);
    spec.to_string()
}

/// Records a run of `ada` in a chat, as a start records it.
fn run_in(
    w: &World,
    run: &str,
    space: &str,
    thread: &str,
    session: Option<&str>,
    source: Option<&str>,
) {
    let spec = spec_of(w, space, thread);
    w.fx.store
        .persist_run_spec_with_origin(
            run,
            &spec,
            session,
            AGENT,
            None,
            "User::\"ada\"",
            "ada",
            source,
            None,
        )
        .unwrap();
    w.fx.store
        .record_run_request_for(run, &caller("ada", UserRole::Member))
        .unwrap();
}

/// Turns the world's run into one kind of run.
type MakeKind = Box<dyn Fn(&World)>;

/// What each kind of run is, and whether it may open a thread.
fn kinds_of_run() -> Vec<(&'static str, bool, MakeKind)> {
    fn from(source: &'static str) -> MakeKind {
        Box::new(move |w| {
            sql(
                &w.fx,
                &format!(
                    "UPDATE runs SET source = '{source}' WHERE run_id = '{}'",
                    w.fx.run
                ),
            )
        })
    }
    fn does(f: fn(&World)) -> MakeKind {
        Box::new(f)
    }
    fn shared_app(w: &World) {
        sql(
            &w.fx,
            "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
             VALUES ('app_shared', 'ada', 'n', 'shared', 'urn:agent:a', 0)",
        );
    }
    vec![
        ("the person's own run", true, does(|_| {})),
        ("an empty source", true, from("")),
        ("a schedule's run", true, from("broker:vam.schedule")),
        ("the report of a hand-off", true, from("report:run-child")),
        ("a hand-off's child", false, from("delegate:run-parent")),
        ("a background job", false, from("background:bg_1")),
        (
            "a run a colleague's request started",
            false,
            from("request:rq_1"),
        ),
        ("another trigger", false, from("broker:vam.web")),
        (
            "a broker like the schedule's",
            false,
            from("broker:vam.schedule2"),
        ),
        ("a card refresh", false, from("card_refresh:pin_1")),
        ("a stored call", false, from("pin_stored_call:pin_1")),
        ("a source nobody knows", false, from("something:new")),
        (
            "a page button's run",
            false,
            does(|w| {
                let run = format!("{}c1", crate::outside_action_confirm::SYSTEM_RUN_PREFIX);
                run_in(w, &run, &w.space, &w.thread, Some(SESSION), None);
            }),
        ),
        (
            "a shared App's run",
            false,
            does(|w| {
                shared_app(w);
                sql(&w.fx, "UPDATE runs SET app_id = 'app_shared'");
            }),
        ),
        (
            "a shared App's workspace",
            false,
            does(|w| {
                shared_app(w);
                sql(&w.fx, "UPDATE spaces SET app_id = 'app_shared'");
            }),
        ),
        (
            "a workspace of an App that can't be read",
            false,
            does(|w| sql(&w.fx, "UPDATE spaces SET app_id = 'app_gone'")),
        ),
        (
            "a run an App key started",
            false,
            does(|w| {
                let store = &w.fx.store;
                store
                    .create_api_key_owned("app-key", "k", "secret-app", "ada", &[], "ada")
                    .unwrap();
                sql(
                    &w.fx,
                    "UPDATE api_keys SET target_kind = 'app', target_id = 'app_1' \
                     WHERE key_id = 'app-key'",
                );
                let mut by_key = caller("ada", UserRole::Member);
                by_key.session_token = false;
                by_key.key_id = "app-key".into();
                started_by(&w.fx, &by_key);
            }),
        ),
        (
            "a deactivated person",
            false,
            does(|w| {
                w.fx.store.deactivate_user("ada").unwrap();
            }),
        ),
        (
            "a run with no record of who started it",
            false,
            does(|w| sql(&w.fx, "DELETE FROM run_requests")),
        ),
        (
            "a run with no chat",
            false,
            does(|w| {
                sql(
                    &w.fx,
                    "UPDATE runs SET spec_json = json_remove(spec_json, '$.threadId')",
                )
            }),
        ),
        (
            "a run whose spec can't be read",
            false,
            does(|w| sql(&w.fx, "UPDATE runs SET spec_json = '{'")),
        ),
        (
            "a session with no run",
            false,
            does(|w| sql(&w.fx, "UPDATE runs SET session_id = 'another'")),
        ),
    ]
}

#[test]
fn each_kind_of_run_may_or_may_not_open_a_thread() {
    for (kind, may, make) in kinds_of_run() {
        let w = world();
        make(&w);
        assert_eq!(offered(&w.fx.store), may, "{kind}");
        let called = call(&w, ask("Units", "How many?", "k"));
        if may {
            assert_eq!(called.expect(kind)["opened"], true, "{kind}");
        } else {
            assert_eq!(called.unwrap_err(), NOT_ALLOWED_TEXT, "{kind}");
            assert_eq!(records(&w), 0, "{kind}");
        }
    }
}

// ---- opening ---------------------------------------------------------------------------------

/// Moves what was opened out of the 12 hours, for a test that is about something else.
fn forget_the_limit(w: &World) {
    sql(&w.fx, "UPDATE prepared_threads SET created_at = 0");
}

#[test]
fn a_thread_without_its_question_is_not_saved() {
    let w = world();
    let before = threads(&w);
    sql(
        &w.fx,
        "CREATE TRIGGER no_questions BEFORE INSERT ON prepared_threads \
         BEGIN SELECT RAISE(ABORT, 'no'); END",
    );
    let refused = call(&w, ask("Units", "How many?", "k")).unwrap_err();
    assert_eq!(refused, NOT_SAVED_TEXT);
    assert_eq!((threads(&w), records(&w)), (before, 0));

    sql(&w.fx, "DROP TRIGGER no_questions");
    let runs = count(&w, "SELECT COUNT(*) FROM runs");
    let thread = open(&w, "k");
    assert_eq!((threads(&w), records(&w)), (before + 1, 1));
    // No run, nothing queued, no notification, and the Space keeps its default thread.
    assert_eq!(count(&w, "SELECT COUNT(*) FROM runs"), runs);
    assert_eq!(count(&w, "SELECT COUNT(*) FROM run_inbox"), 0);
    assert_eq!(count(&w, "SELECT COUNT(*) FROM notifications"), 0);
    let default = w.fx.store.get_space("ada", &w.space).unwrap();
    assert_ne!(default.default_thread_id.as_deref(), Some(thread.as_str()));
    let row = w.fx.store.get_thread("ada", &w.space, &thread).unwrap();
    assert_eq!(row.label, "Units");
    assert_eq!(row.origin_kind.as_deref(), Some("prepared"));
    assert_eq!(row.origin_space_id.as_deref(), Some(w.space.as_str()));
    assert_eq!(row.origin_thread_id.as_deref(), Some(w.thread.as_str()));
    assert_eq!(row.origin_run_id.as_deref(), Some(w.fx.run.as_str()));
}

#[test]
fn one_unanswered_thread_for_each_key() {
    let w = world();
    let first = open(&w, "chat-1");
    let again = call(&w, ask("Another title", "Another question.", "chat-1")).unwrap();
    assert_eq!(again, json!({ "threadId": first, "opened": false }));
    assert_eq!(
        count(
            &w,
            "SELECT COUNT(*) FROM prepared_threads WHERE message = 'How many?'"
        ),
        1
    );
    // The key is compared exactly.
    assert_ne!(open(&w, "Chat-1"), first);

    // Two calls at once, and more, give one thread.
    let barrier = std::sync::Barrier::new(8);
    let answers: Vec<Value> = std::thread::scope(|scope| {
        let calls: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    call(&w, ask("Units", "How many?", "at-once")).unwrap()
                })
            })
            .collect();
        calls.into_iter().map(|c| c.join().unwrap()).collect()
    });
    assert_eq!(answers.iter().filter(|a| a["opened"] == true).count(), 1);
    assert!(answers
        .iter()
        .all(|a| a["threadId"] == answers[0]["threadId"]));

    // Another workspace has its own keys.
    let made =
        w.fx.store
            .create_space("ada", Some(AGENT), "Else", "api", None);
    let space = made.unwrap().space_id;
    let made = w.fx.store.create_thread("ada", &space, "Chat", "api");
    let thread = made.unwrap().thread_id;
    run_in(&w, "run-else", &space, &thread, Some(SESSION), None);
    assert_ne!(open(&w, "chat-1"), first);
    sql(
        &w.fx,
        "UPDATE runs SET session_id = NULL WHERE run_id = 'run-else'",
    );
    assert_eq!(
        call(&w, ask("Units", "How many?", "chat-1")).unwrap()["threadId"],
        first.as_str()
    );

    // What counts as answered: any run in the thread, but not one cancelled while it waited.
    for (n, (state, session, answered)) in [
        ("PENDING", None, true),
        ("RUNNING", Some("sess-answer"), true),
        ("FAILED", Some("sess-answer"), true),
        ("FAILED", None, true),
        ("CANCELLED", Some("sess-answer"), true),
        ("CANCELLED", None, false),
    ]
    .into_iter()
    .enumerate()
    {
        let key = format!("answer-{n}");
        forget_the_limit(&w);
        let asked = open(&w, &key);
        let run = format!("run-answer-{n}");
        let session = session.map(|s| format!("{s}-{n}"));
        run_in(&w, &run, &w.space, &asked, session.as_deref(), None);
        sql(
            &w.fx,
            &format!("UPDATE runs SET state = '{state}' WHERE run_id = '{run}'"),
        );
        forget_the_limit(&w);
        let next = call(&w, ask("Units", "How many?", &key)).unwrap();
        assert_eq!(next["opened"], answered, "{state} {session:?}");
        assert_eq!(next["threadId"] != asked.as_str(), answered, "{state}");
    }

    // A stored run that may name the thread can't be read: the key can't be judged.
    forget_the_limit(&w);
    let asked = open(&w, "unreadable");
    run_in(&w, "run-broken", &w.space, &asked, None, None);
    sql(
        &w.fx,
        &format!("UPDATE runs SET spec_json = '{{{asked}' WHERE run_id = 'run-broken'"),
    );
    assert_eq!(
        call(&w, ask("Units", "How many?", "unreadable")).unwrap_err(),
        NOT_SAVED_TEXT
    );
}

#[test]
fn five_threads_in_twelve_hours() {
    const HOURS_12: i64 = 43_200;
    let w = world();
    let start = 1_800_000_000;
    let at = |key: &str, now: i64| call_at(&w, ask("Units", "How many?", key), now);
    let first = at("job-0", start).unwrap()["threadId"].clone();
    for n in 1..4 {
        assert_eq!(at(&format!("job-{n}"), start).unwrap()["opened"], true);
    }

    // Two at once for the last place: one gets it.
    let barrier = std::sync::Barrier::new(8);
    let answers: Vec<Result<Value, String>> = std::thread::scope(|scope| {
        let calls: Vec<_> = (0..8)
            .map(|n| {
                let (barrier, at) = (&barrier, &at);
                scope.spawn(move || {
                    barrier.wait();
                    at(&format!("race-{n}"), start)
                })
            })
            .collect();
        calls.into_iter().map(|c| c.join().unwrap()).collect()
    });
    assert_eq!(answers.iter().filter(|a| a.is_ok()).count(), 1);
    assert!(answers
        .iter()
        .filter_map(|a| a.as_ref().err())
        .all(|text| text == LIMIT_TEXT));
    assert_eq!(records(&w), 5);

    // A key that is there still gives its thread.
    assert_eq!(
        at("job-0", start).unwrap(),
        json!({ "threadId": first, "opened": false })
    );
    // An answered one still counts.
    let asked = first.as_str().unwrap().to_string();
    run_in(&w, "run-answer", &w.space, &asked, None, None);
    assert_eq!(at("job-0", start).unwrap_err(), LIMIT_TEXT);
    // At the edge of the 12 hours.
    assert_eq!(at("late", start + HOURS_12 - 1).unwrap_err(), LIMIT_TEXT);

    // After upgrades the chat is still the same chat.
    let mut thread = w.thread.clone();
    for n in 0..2 {
        let next = w.fx.store.continue_thread_fresh("ada", &w.space, &thread);
        thread = next.unwrap().thread_id;
        let run = format!("run-upgraded-{n}");
        run_in(&w, &run, &w.space, &thread, Some(SESSION), None);
        assert_eq!(at("upgraded", start).unwrap_err(), LIMIT_TEXT);
    }
    // Another chat has its own count.
    let made = w.fx.store.create_thread("ada", &w.space, "Other", "api");
    let other = made.unwrap().thread_id;
    run_in(&w, "run-other", &w.space, &other, Some(SESSION), None);
    assert_eq!(at("other", start).unwrap()["opened"], true);

    // 12 hours later the first five no longer count.
    run_in(&w, "run-back", &w.space, &w.thread, Some(SESSION), None);
    assert_eq!(at("late", start + HOURS_12).unwrap()["opened"], true);
}

#[test]
fn each_refusal_has_its_text() {
    let w = world();
    let good = || ask("Units", "How many?", "k");
    let with = |field: &str, value: Value| {
        let mut args = good();
        args[field] = value;
        args
    };
    let without = |field: &str| {
        let mut args = good();
        args.as_object_mut().unwrap().remove(field);
        args
    };
    // Each letter takes two bytes.
    let letters = |n: usize| "\u{e9}".repeat(n);
    let rows = [
        (without("title"), "open_thread: title: missing"),
        (without("message"), "open_thread: message: missing"),
        (without("key"), "open_thread: key: missing"),
        (with("key", Value::Null), "open_thread: key: missing"),
        (
            with("title", json!("  ")),
            "open_thread: title: must not be empty",
        ),
        (
            with("message", json!("")),
            "open_thread: message: must not be empty",
        ),
        (
            with("message", json!(" \n ")),
            "open_thread: message: must not be empty",
        ),
        (
            with("key", json!("")),
            "open_thread: key: must not be empty",
        ),
        (
            with("title", json!(7)),
            "open_thread: title: must be a text",
        ),
        (
            with("message", json!(["a"])),
            "open_thread: message: must be a text",
        ),
        (with("key", json!(true)), "open_thread: key: must be a text"),
        (
            with("title", json!("a\nb")),
            "open_thread: title: must be one line",
        ),
        (
            with("title", json!("a\u{2028}b")),
            "open_thread: title: must be one line",
        ),
        (
            with("agentUrn", json!("urn:x")),
            "open_thread: agentUrn: unknown field",
        ),
        (
            with("title", json!(letters(81))),
            "open_thread_too_long: title: at most 80 characters",
        ),
        (
            with("message", json!(format!("{}a", letters(2048)))),
            "open_thread_too_long: message: at most 4096 bytes",
        ),
        (
            with("key", json!(letters(201))),
            "open_thread_too_long: key: at most 200 characters",
        ),
    ];
    for (args, text) in &rows {
        assert_eq!(call(&w, args.clone()).unwrap_err(), *text, "{args}");
    }
    assert_eq!(records(&w), 0);

    // Text at each limit is taken whole, with only the title's outer spaces cut.
    let (title, message, key) = (letters(80), letters(2048), letters(200));
    let args = ask(&format!("  {title} "), &message, &key);
    let thread = call(&w, args).unwrap()["threadId"].clone();
    let thread = thread.as_str().unwrap();
    let row = w.fx.store.get_thread("ada", &w.space, thread).unwrap();
    assert_eq!(row.label, title);
    let stored: (String, String) = {
        let conn = w.fx.store.connection.lock().unwrap();
        conn.query_row(
            "SELECT message, key FROM prepared_threads WHERE thread_id = ?1",
            [thread],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(stored, (message, key.clone()));

    // The shape is judged before the key and the limit, and the key before the limit.
    for n in 0..4 {
        open(&w, &format!("job-{n}"));
    }
    assert_eq!(
        call(&w, ask("Units", "How many?", "six")).unwrap_err(),
        LIMIT_TEXT
    );
    assert_eq!(
        call(&w, ask("Units", "How many?", &key)).unwrap()["opened"],
        false
    );
    assert_eq!(
        call(&w, ask("Units", "", &key)).unwrap_err(),
        "open_thread: message: must not be empty"
    );

    let plain = world_with(Perms::Rules(ToolDefault::Allow, vec![]));
    assert_eq!(call(&plain, good()).unwrap_err(), NOT_ALLOWED_TEXT);
    sql(
        &w.fx,
        "CREATE TRIGGER no_threads BEFORE INSERT ON threads BEGIN SELECT RAISE(ABORT, 'no'); END",
    );
    sql(&w.fx, "DELETE FROM prepared_threads");
    assert_eq!(call(&w, good()).unwrap_err(), NOT_SAVED_TEXT);
}

// ---- the pause -------------------------------------------------------------------------------

/// The cause the chat of a thread is marked with.
fn mark_of(w: &World, thread: &str) -> Option<String> {
    let conn = w.fx.store.connection.lock().unwrap();
    conn.query_row(
        "SELECT cause FROM paused_marks WHERE kind = 'chat' AND key1 = ?1 AND key2 = ?2",
        [&w.space, thread],
        |row| row.get(0),
    )
    .ok()
}

/// Starts another run of the opening chat on the session, screened as a start screens it.
fn next_run(w: &World, run: &str, source: Option<&str>) {
    run_in(w, run, &w.space, &w.thread, Some(SESSION), source);
    crate::whose_words::screen_run(&w.fx.store, run, &[], true);
}

fn chat_mark(w: &World, cause: &str) {
    sql(
        &w.fx,
        &format!(
            "INSERT INTO paused_marks (kind, key1, key2, cause, marked_at) \
             VALUES ('chat', '{}', '{}', '{cause}', 0)",
            w.space, w.thread
        ),
    );
}

#[test]
fn a_prepared_thread_starts_with_the_pause_of_its_opener() {
    // A run whose saved choices are not paused gives none.
    let w = world();
    assert_eq!(mark_of(&w, &open(&w, "clear")), None);

    // Each cause an earlier run left on the chat travels.
    for cause in [
        "shared_app",
        "colleague",
        "trigger",
        "suspicious",
        "others",
        "app_words",
        "app_words:00112233445566778899aabbccddeeff",
    ] {
        let w = world();
        chat_mark(&w, cause);
        next_run(&w, "run-next", None);
        assert_eq!(mark_of(&w, &open(&w, "k")).as_deref(), Some(cause));
    }

    // The run itself read other people's words with a tool.
    let w = world();
    crate::whose_words::pause_for_outside_words(
        &w.fx.store,
        SESSION,
        crate::whose_words::Cause::Others,
    )
    .unwrap();
    assert_eq!(mark_of(&w, &open(&w, "k")).as_deref(), Some("others"));

    // A chat opened for a colleague's request.
    let w = world();
    sql(
        &w.fx,
        &format!(
            "UPDATE threads SET origin_kind = 'request', origin_request_id = 'rq_1' \
             WHERE thread_id = '{}'",
            w.thread
        ),
    );
    next_run(&w, "run-next", None);
    assert_eq!(mark_of(&w, &open(&w, "k")).as_deref(), Some("colleague"));

    // A report: other people's words that only the child read stay behind, the other causes
    // of the child travel.
    for (read_by_child, carried) in [("others", None), ("colleague", Some("colleague"))] {
        let w = world();
        let made = w.fx.store.create_thread("ada", &w.space, "Child", "api");
        let child = made.unwrap().thread_id;
        let handed = format!("delegate:{}", w.fx.run);
        run_in(&w, "run-child", &w.space, &child, None, Some(&handed));
        // The hand-off's row, which says what the report run reports.
        sql(
            &w.fx,
            &format!(
                "INSERT INTO delegations (child_run_id, parent_run_id, parent_space_id, \
                 parent_thread_id, owner_user_id, agent_urn, title, request_digest, state, \
                 created_at, report_run_id) VALUES ('run-child', '{}', '{}', '{}', 'ada', \
                 'urn:agent:a', 't', 'd', 'done', 0, 'run-report')",
                w.fx.run, w.space, w.thread
            ),
        );
        sql(
            &w.fx,
            &format!(
                "INSERT INTO paused_marks (kind, key1, key2, cause, marked_at) \
                 VALUES ('run', 'run-child', '', '{read_by_child}', 0)"
            ),
        );
        next_run(&w, "run-report", Some("report:run-child"));
        assert_eq!(mark_of(&w, &open(&w, "k")).as_deref(), carried);
    }

    // What can't be told asks: a run that was never screened.
    let w = world();
    run_in(&w, "run-new", &w.space, &w.thread, Some(SESSION), None);
    assert_eq!(mark_of(&w, &open(&w, "k")).as_deref(), Some("unchecked"));

    // A mark that can't be written opens no thread.
    let w = world();
    chat_mark(&w, "colleague");
    next_run(&w, "run-next", None);
    sql(
        &w.fx,
        "CREATE TRIGGER no_marks BEFORE INSERT ON paused_marks \
         BEGIN SELECT RAISE(ABORT, 'no'); END",
    );
    let before = threads(&w);
    assert_eq!(
        call(&w, ask("Units", "How many?", "k")).unwrap_err(),
        NOT_SAVED_TEXT
    );
    assert_eq!((threads(&w), records(&w)), (before, 0));
}

// ---- the reads -------------------------------------------------------------------------------

/// A key of a member, and the node's HTTP API over the world's store.
fn http(w: &World, user: &str) -> (axum::Router, String) {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
    let store = w.fx.store.clone();
    let _ = store.create_user(user, user);
    let secret = crate::keys::mint_api_key_secret();
    let scopes: Vec<String> = crate::keys::MEMBER_SCOPES
        .iter()
        .map(|s| s.to_string())
        .collect();
    store
        .create_api_key_owned(
            &format!("key-{user}"),
            user,
            &secret,
            &format!("User::\"{user}\""),
            &scopes,
            user,
        )
        .unwrap();
    let vmm: crate::VmmFactory = Arc::new(|_, _| Box::new(vam_core::MockVmm::new()));
    let (manager, _commands) = crate::manager::SessionManager::new(
        store.clone(),
        Arc::new(vam_core::CidAllocator::default()),
        vmm,
    );
    let state = crate::api::AppState {
        store: store.clone(),
        vault: crate::secrets::SecretsVault::for_tests(store),
        manager,
        pdp: Arc::new(crate::api::auth::ControlPlanePdp::new().unwrap()),
        listen_addr: "127.0.0.1:0".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    };
    (crate::api::router(state), secret)
}

async fn get((app, secret): &(axum::Router, String), uri: &str) -> (u16, String) {
    use tower::ServiceExt;

    let request = axum::http::Request::builder()
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn only_a_prepared_thread_has_the_field() {
    let w = world();
    let asked = call(&w, ask("Units", "How many?", "secret-key-1")).unwrap()["threadId"].clone();
    let asked = asked.as_str().unwrap().to_string();
    let ada = http(&w, "ada");
    let read = |thread: &str| format!("/v1/workspaces/{}/threads/{thread}", w.space);
    let json = |body: &str| serde_json::from_str::<Value>(body).unwrap();

    // With no history yet, and again once it was answered.
    for answered in [false, true] {
        if answered {
            run_in(&w, "run-answer", &w.space, &asked, None, None);
        }
        let (status, body) = get(&ada, &read(&asked)).await;
        assert_eq!(status, 200, "{body}");
        assert!(!body.contains("secret-key-1"), "{body}");
        let thread = json(&body);
        assert_eq!(thread["origin"], json!({ "kind": "prepared" }), "{body}");
        let prepared = &thread["prepared"];
        assert_eq!(prepared["message"], "How many?");
        assert_eq!(prepared["fromThreadId"], w.thread.as_str());
        assert!(prepared["createdAt"].as_i64().unwrap() > 1_700_000_000);
        assert_eq!(prepared.as_object().unwrap().len(), 3);
    }

    // The Space's read gives the kind, and never the key.
    let (status, body) = get(&ada, &format!("/v1/spaces/{}", w.space)).await;
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains("secret-key-1"), "{body}");
    let threads = json(&body)["threads"].clone();
    let listed = threads
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["threadId"] == asked.as_str())
        .unwrap();
    assert_eq!(listed["origin"], json!({ "kind": "prepared" }), "{body}");

    // The opening chat has no record, and neither has the chat that continues a prepared one.
    let next = w.fx.store.continue_thread_fresh("ada", &w.space, &asked);
    let next = next.unwrap().thread_id;
    for (thread, kind) in [(w.thread.as_str(), "person"), (next.as_str(), "prepared")] {
        let (status, body) = get(&ada, &read(thread)).await;
        assert_eq!(status, 200, "{body}");
        let thread = json(&body);
        assert_eq!(thread["origin"]["kind"], kind, "{body}");
        assert!(thread.get("prepared").is_none(), "{body}");
    }

    // Another person gets what they get for any thread that isn't theirs.
    let bob = http(&w, "bob");
    let (status, body) = get(&bob, &read(&asked)).await;
    assert_eq!(status, 404, "{body}");
    assert!(!body.contains("How many?"), "{body}");
    assert_eq!(get(&bob, &read(&w.thread)).await, (status, body));
}

// ---- removing --------------------------------------------------------------------------------

#[test]
fn an_erased_workspace_keeps_no_questions() {
    let w = world();
    open(&w, "k1");
    open(&w, "k2");
    let made =
        w.fx.store
            .create_space("ada", Some(AGENT), "Kept", "api", None);
    let space = made.unwrap().space_id;
    let made = w.fx.store.create_thread("ada", &space, "Chat", "api");
    let thread = made.unwrap().thread_id;
    run_in(&w, "run-kept", &space, &thread, Some(SESSION), None);
    open(&w, "k3");

    {
        let conn = w.fx.store.connection.lock().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        crate::app_retention::erase_space_rows(&tx, &w.space).unwrap();
        tx.commit().unwrap();
    }

    assert_eq!(records(&w), 1);
    assert_eq!(
        count(&w, "SELECT COUNT(*) FROM prepared_threads WHERE key = 'k3'"),
        1
    );
}
