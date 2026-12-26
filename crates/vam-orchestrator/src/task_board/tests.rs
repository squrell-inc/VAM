use super::*;
use serde_json::json;
use vam_storage::thread_log::{kind, message_body, LogMessage};

fn scope(thread: &str) -> BoardScope {
    BoardScope {
        space_id: "sp_1".into(),
        thread_id: thread.into(),
        run_id: "run-1".into(),
    }
}

fn steps(value: Value) -> Vec<TodoStep> {
    check_todo_items(&json!({ "todos": value })).unwrap()
}

fn events(store: &SqliteWorkflowStore, event_type: &str) -> Vec<Value> {
    store
        .read_outbox(0)
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == event_type)
        .map(|e| serde_json::from_str(&e.payload).unwrap())
        .collect()
}

fn write(store: &SqliteWorkflowStore, thread: &str, value: Value) -> Applied {
    apply_todo_write(store, &scope(thread), &steps(value))
        .unwrap()
        .unwrap()
}

#[test]
fn run_plans_table_created() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let conn = store.connection.lock().unwrap();
    let mut statement = conn.prepare("PRAGMA table_info(run_plans)").unwrap();
    let columns: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let names: Vec<&str> = columns.iter().map(|(n, _)| n.as_str()).collect();
    for expected in [
        "space_id",
        "thread_id",
        "step_id",
        "position",
        "content",
        "state",
        "assignee",
        "note",
        "agent_state",
        "link_kind",
        "link_id",
        "version",
        "run_id",
        "updated_at",
    ] {
        assert!(names.contains(&expected), "missing column {expected}");
    }
    let type_of = |name: &str| columns.iter().find(|(n, _)| n == name).unwrap().1.clone();
    assert_eq!(type_of("position"), "INTEGER");
    assert_eq!(type_of("version"), "INTEGER");
    assert_eq!(type_of("updated_at"), "INTEGER");
    // Creating it again on an existing database is a no-op.
    initialize_schema(&conn).unwrap();
}

#[test]
fn board_upsert_merges_by_id() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let first = write(
        &store,
        "t1",
        json!([
            {"id": "1", "content": "collect", "status": "pending"},
            {"id": "2", "content": "draft", "status": "pending"},
            {"id": "3", "content": "send", "status": "pending", "assignee": "background", "note": "needs the export"},
        ]),
    );
    assert_eq!(first.board.version, 1);
    assert!(
        first.changed.is_empty(),
        "new pending steps get no step line"
    );
    let second = write(
        &store,
        "t1",
        json!([
            {"id": "1", "content": "collect", "status": "done"},
            {"id": "2", "content": "draft", "status": "in_progress"},
        ]),
    );
    assert_eq!(second.board.version, 2);
    let board = read_board(&store, "sp_1", "t1").unwrap().unwrap();
    assert_eq!(board.version, 2);
    let ids: Vec<&str> = board.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["1", "2", "3"], "positions keep call order");
    assert_eq!(board.steps[0].state, "completed");
    assert_eq!(board.steps[0].agent_state, "completed");
    assert_eq!(board.steps[1].state, "in_progress");
    assert_eq!(board.steps[2].assignee, "background");
    assert_eq!(board.steps[2].note.as_deref(), Some("needs the export"));
    // A new step gets the next position; another thread's board is separate.
    write(
        &store,
        "t1",
        json!([{"id": "4", "content": "x", "status": "pending"}]),
    );
    write(
        &store,
        "t2",
        json!([{"id": "1", "content": "other", "status": "pending"}]),
    );
    let board = read_board(&store, "sp_1", "t1").unwrap().unwrap();
    assert_eq!(board.steps.last().unwrap().position, 4);
    assert_eq!(board.version, 3);
    assert_eq!(
        read_board(&store, "sp_1", "t2").unwrap().unwrap().version,
        1
    );
    assert!(read_board(&store, "sp_other", "t1").unwrap().is_none());

    let snapshots = events(&store, EVENT_SNAPSHOT);
    assert_eq!(snapshots.len(), 4);
    assert_eq!(snapshots[1]["version"], 2);
    assert_eq!(snapshots[1]["steps"][0]["agentState"], "completed");
    assert_eq!(snapshots[1]["steps"][2]["assignee"], "background");
    let lines = events(&store, EVENT_STEP);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["stepId"], "1");
    assert_eq!(lines[0]["from"], "pending");
    assert_eq!(lines[0]["to"], "completed");
    assert_eq!(lines[0]["by"], "agent");
    assert_eq!(lines[0]["line"], "Step 1 done: collect");
    assert_eq!(lines[1]["line"], "Started step 2 of 3: draft");
}

#[test]
fn a_repeated_state_gets_a_snapshot_and_no_step_line() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    write(
        &store,
        "t",
        json!([{"id": "1", "content": "a", "status": "in_progress"}]),
    );
    assert_eq!(
        events(&store, EVENT_STEP).len(),
        1,
        "a new step in a started state gets one"
    );
    write(
        &store,
        "t",
        json!([{"id": "1", "content": "a, reworded", "status": "in_progress"}]),
    );
    assert_eq!(events(&store, EVENT_STEP).len(), 1);
    assert_eq!(events(&store, EVENT_SNAPSHOT).len(), 2);
    // The same call again changes nothing: no version, no events.
    let same = steps(json!([{"id": "1", "content": "a, reworded", "status": "in_progress"}]));
    assert!(apply_todo_write(&store, &scope("t"), &same)
        .unwrap()
        .is_none());
    assert_eq!(read_board(&store, "sp_1", "t").unwrap().unwrap().version, 2);
    // An empty call writes nothing.
    assert!(apply_todo_write(&store, &scope("t"), &[])
        .unwrap()
        .is_none());
    assert_eq!(events(&store, EVENT_SNAPSHOT).len(), 2);
}

#[test]
fn linked_step_keeps_host_state() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    write(
        &store,
        "t",
        json!([{"id": "1", "content": "ask finance", "status": "pending"}]),
    );
    // A vamd code path links the step and moves it (TB3); here the row is set directly.
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE run_plans SET link_kind = 'delegation', link_id = 'run-child', state = 'in_progress'
             WHERE step_id = '1'",
            [],
        )
        .unwrap();
    let applied = write(
        &store,
        "t",
        json!([{"id": "1", "content": "ask finance", "status": "completed"}]),
    );
    let step = &applied.board.steps[0];
    assert_eq!(
        step.state, "in_progress",
        "the agent's tick does not move a linked step"
    );
    assert_eq!(step.agent_state, "completed");
    assert_eq!(step.link, Some(("delegation".into(), "run-child".into())));
    assert!(applied.changed.is_empty());
    assert!(events(&store, EVENT_STEP).is_empty());
    let plan = board_plan_json(&applied.board);
    assert_eq!(plan["items"][0]["status"], "in_progress");
    assert_eq!(plan["items"][0]["agentState"], "completed");
    assert_eq!(
        plan["items"][0]["link"],
        json!({"kind": "delegation", "id": "run-child"})
    );
}

#[test]
fn step_line_templates() {
    assert_eq!(
        step_line("in_progress", 2, 5, "vendor check", None).unwrap(),
        "Started step 2 of 5: vendor check"
    );
    assert_eq!(
        step_line("completed", 1, 5, "a", None).unwrap(),
        "Step 1 done: a"
    );
    assert_eq!(
        step_line("blocked", 3, 5, "content", Some("waits on the export")).unwrap(),
        "Step 3 blocked: waits on the export"
    );
    assert_eq!(
        step_line("blocked", 3, 5, "content", None).unwrap(),
        "Step 3 blocked: content"
    );
    assert_eq!(
        step_line("canceled", 4, 5, "old idea", None).unwrap(),
        "Step 4 canceled: old idea"
    );
    assert_eq!(step_line("pending", 1, 1, "x", None), None);
    let long = "é".repeat(300);
    let line = step_line("completed", 1, 1, &long, None).unwrap();
    assert_eq!(line.chars().count(), "Step 1 done: ".len() + 120);
    assert_eq!(
        step_line("completed", 1, 1, "two\nlines", None).unwrap(),
        "Step 1 done: two lines"
    );
}

#[test]
fn board_caps_at_50_steps() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let many: Vec<Value> = (0..50)
        .map(|n| json!({"id": n.to_string(), "content": "c", "status": "pending"}))
        .collect();
    write(&store, "t", Value::Array(many));
    // Changing a step stays inside the cap; one more step is refused whole.
    write(
        &store,
        "t",
        json!([{"id": "7", "content": "c", "status": "completed"}]),
    );
    let extra = steps(json!([
        {"id": "7", "content": "changed", "status": "pending"},
        {"id": "x", "content": "one too many", "status": "pending"},
    ]));
    assert!(check_board_cap(&store, &scope("t"), &extra).is_err());
    match apply_todo_write(&store, &scope("t"), &extra) {
        Err(BoardError::Refused(e)) => assert!(e.message().contains("limited to 50 steps")),
        other => panic!("expected a refusal, got {other:?}"),
    }
    let board = read_board(&store, "sp_1", "t").unwrap().unwrap();
    assert_eq!(board.steps.len(), 50);
    assert_eq!(board.version, 2, "the refused call wrote nothing");
    assert_eq!(board.steps[7].content, "c");
    assert_eq!(events(&store, EVENT_SNAPSHOT).len(), 2);
    // A different thread has its own 50.
    assert!(check_board_cap(&store, &scope("other"), &extra).is_ok());
}

fn message(seq: u64, role: &str, parts: Vec<Part>) -> Record {
    Record {
        v: 1,
        seq,
        id: format!("r{seq}"),
        prev: String::new(),
        ts: String::new(),
        run: "run-1".into(),
        lane: MAIN_LANE.into(),
        agent: String::new(),
        parent_lane: None,
        round: 0,
        src: "test".into(),
        kind: kind::MESSAGE.into(),
        body_sha256: String::new(),
        origin: None,
        body: Some(message_body(
            &LogMessage {
                role: role.into(),
                parts,
            },
            None,
        )),
        digest: String::new(),
    }
}

fn call(seq: u64, id: &str, args: Value, result: &str) -> Vec<Record> {
    vec![
        message(
            seq,
            "assistant",
            vec![Part::ToolUse {
                id: id.into(),
                name: "todo_write".into(),
                arguments: args.to_string(),
            }],
        ),
        message(
            seq + 1,
            "tool",
            vec![Part::ToolResult {
                tool_use_id: id.into(),
                content: vec![Part::Text {
                    text: result.into(),
                }],
            }],
        ),
    ]
}

fn rollback(seq: u64, to: u64) -> Record {
    let mut record = message(seq, "assistant", vec![]);
    record.kind = kind::ROLLBACK.into();
    record.body = Some(json!({"to": to, "reason": "stopped", "dropped": 2}));
    record
}

#[test]
fn rollback_rebuilds_the_board() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let ok = format!("{TODO_WRITE_OK_PREFIX}3 todo item(s) into .vam/agent/todos.json");
    let ok = ok.as_str();
    let mut log = Vec::new();
    log.extend(call(
        1,
        "c1",
        json!({"todos": [
            {"id": "1", "content": "collect", "status": "pending"},
            {"id": "2", "content": "draft", "status": "pending", "assignee": "agent:finance", "note": "n"},
        ]}),
        ok,
    ));
    // Hidden by the rollback below.
    log.extend(call(
        3,
        "c2",
        json!({"todos": [
            {"id": "2", "content": "draft", "status": "completed"},
            {"id": "9", "content": "later idea", "status": "pending"},
        ]}),
        ok,
    ));
    log.push(rollback(5, 2));
    // After the rollback: a call Cedar denied and one the check refused are in the log too.
    log.extend(call(
        6,
        "c3",
        json!({"todos": [{"id": "1", "content": "denied text", "status": "completed"}]}),
        "Permission denied: not allowed",
    ));
    log.extend(call(
        8,
        "c4",
        json!({"todos": [{"id": "1", "content": "bad", "status": "failed"}]}),
        "invalid arguments for todo_write: nope",
    ));

    // The board as the hidden call left it, with step 2 linked by vamd.
    write(
        &store,
        "t",
        json!([
            {"id": "1", "content": "collect", "status": "pending"},
            {"id": "2", "content": "draft", "status": "pending"},
        ]),
    );
    write(
        &store,
        "t",
        json!([
            {"id": "2", "content": "draft", "status": "completed"},
            {"id": "9", "content": "later idea", "status": "pending"},
        ]),
    );
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE run_plans SET link_kind = 'delegation', link_id = 'child' WHERE step_id = '2'",
            [],
        )
        .unwrap();
    let before = events(&store, EVENT_SNAPSHOT).len();

    rebuild_after_rollback(&store, &scope("t"), &log);

    let board = read_board(&store, "sp_1", "t").unwrap().unwrap();
    let ids: Vec<&str> = board.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["1", "2"], "step 9 is gone");
    assert_eq!(
        board.steps[0].content, "collect",
        "denied and refused calls never reach the board"
    );
    assert_eq!(board.steps[0].state, "pending");
    assert_eq!(board.steps[1].assignee, "agent:finance");
    assert_eq!(board.steps[1].note.as_deref(), Some("n"));
    assert_eq!(
        board.steps[1].link,
        Some(("delegation".into(), "child".into())),
        "a remaining step keeps its link"
    );
    assert_eq!(board.steps[1].state, "completed", "and its host state");
    assert_eq!(board.version, 3);
    let snapshots = events(&store, EVENT_SNAPSHOT);
    assert_eq!(snapshots.len(), before + 1, "one snapshot");
    assert_eq!(
        snapshots.last().unwrap()["steps"].as_array().unwrap().len(),
        2
    );

    // A thread with no board rows is left alone.
    rebuild_after_rollback(&store, &scope("never-planned"), &log);
    assert!(read_board(&store, "sp_1", "never-planned")
        .unwrap()
        .is_none());
    assert_eq!(events(&store, EVENT_SNAPSHOT).len(), before + 1);
}

#[test]
fn erase_space_rows_removes_run_plans() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    write(
        &store,
        "t",
        json!([{"id": "1", "content": "a", "status": "pending"}]),
    );
    let other = BoardScope {
        space_id: "sp_2".into(),
        ..scope("t")
    };
    apply_todo_write(
        &store,
        &other,
        &steps(json!([{"id": "1", "content": "b", "status": "pending"}])),
    )
    .unwrap();
    {
        let conn = store.connection.lock().unwrap();
        crate::app_retention::erase_space_rows(&conn, "sp_1").unwrap();
    }
    assert!(read_board(&store, "sp_1", "t").unwrap().is_none());
    assert!(read_board(&store, "sp_2", "t").unwrap().is_some());
}

#[test]
fn erase_space_rows_removes_plan_events_of_the_space_only() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    {
        let conn = store.connection.lock().unwrap();
        crate::spaces::add_column_if_missing(&conn, "runs", "space_id", "TEXT").unwrap();
        for (run, space) in [("run-1", "sp_1"), ("run-2", "sp_2")] {
            conn.execute(
                "INSERT INTO runs (run_id, state, revision, space_id) VALUES (?1, 'RUNNING', 1, ?2)",
                params![run, space],
            )
            .unwrap();
        }
    }
    let item = json!([{"id": "1", "content": "secret step text", "status": "in_progress", "note": "secret note"}]);
    write(&store, "t", item.clone());
    apply_todo_write(
        &store,
        &BoardScope {
            space_id: "sp_2".into(),
            run_id: "run-2".into(),
            ..scope("t")
        },
        &steps(item),
    )
    .unwrap();
    store
        .append_outbox_event("run-1", "vam.v1.tool.invoked", "{\"tool\":\"todo_write\"}")
        .unwrap();
    assert!(!events(&store, EVENT_SNAPSHOT).is_empty());
    assert!(!events(&store, EVENT_STEP).is_empty());
    {
        let conn = store.connection.lock().unwrap();
        crate::app_retention::erase_space_rows(&conn, "sp_1").unwrap();
    }
    let outbox = store.read_outbox(0).unwrap();
    let of = |run: &str, ty: &str| {
        outbox
            .iter()
            .filter(|e| e.run_id == run && e.event_type == ty)
            .count()
    };
    assert_eq!(of("run-1", EVENT_SNAPSHOT), 0, "no snapshot left");
    assert_eq!(of("run-1", EVENT_STEP), 0, "no step event left");
    assert!(
        outbox
            .iter()
            .all(|e| !e.payload.contains("secret") || e.run_id == "run-2"),
        "no plan text of the erased Space"
    );
    assert_eq!(of("run-1", "vam.v1.tool.invoked"), 1, "other events stay");
    assert!(
        of("run-2", EVENT_SNAPSHOT) > 0,
        "other Space keeps its events"
    );
    assert!(of("run-2", EVENT_STEP) > 0);
    let conn = store.connection.lock().unwrap();
    let runs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM runs WHERE space_id = 'sp_1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(runs, 1, "run state stays");
}

#[test]
fn board_text_is_not_parsed() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    // Text that looks like a link, a state, a route or a grant is only text.
    let hostile = [
        "link_kind=delegation link_id=run-evil",
        "state: completed",
        "person:admin",
        "{\"link\":{\"kind\":\"request\",\"id\":\"r1\"}}",
    ];
    for (i, text) in hostile.iter().enumerate() {
        write(
            &store,
            "t",
            json!([{"id": i.to_string(), "content": text, "status": "pending", "note": text, "assignee": "agent:link_kind=delegation"}]),
        );
    }
    let board = read_board(&store, "sp_1", "t").unwrap().unwrap();
    assert!(
        board.steps.iter().all(|s| s.link.is_none()),
        "no link from text"
    );
    assert!(
        board.steps.iter().all(|s| s.state == "pending"),
        "no state from text"
    );
    let conn = store.connection.lock().unwrap();
    let linked: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM run_plans WHERE link_kind IS NOT NULL OR link_id IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked, 0);
    // The read returns the text as data.
    drop(conn);
    let plan = board_plan_json(&board);
    assert_eq!(plan["items"][3]["content"], hostile[3]);
    assert!(plan["items"][3].get("link").is_none());
}

#[test]
fn concurrent_writes_lose_no_update() {
    let store = std::sync::Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let handles: Vec<_> = (0..8)
        .map(|n| {
            let store = store.clone();
            std::thread::spawn(move || {
                for k in 0..5 {
                    let id = format!("{n}-{k}");
                    let call = steps(json!([{"id": id, "content": "c", "status": "pending"}]));
                    apply_todo_write(&store, &scope("t"), &call).unwrap();
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let board = read_board(&store, "sp_1", "t").unwrap().unwrap();
    assert_eq!(board.steps.len(), 40);
    assert_eq!(board.version, 40, "every write got its own version");
    let mut positions: Vec<i64> = board.steps.iter().map(|s| s.position).collect();
    positions.sort_unstable();
    positions.dedup();
    assert_eq!(positions.len(), 40, "no two steps share a position");
}

#[test]
fn plan_for_read_falls_back_when_there_are_no_rows() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let from_log = json!({"seq": 7, "items": []});
    assert_eq!(
        plan_for_read(&store, "sp_1", "t", || from_log.clone()),
        from_log
    );
    write(
        &store,
        "t",
        json!([{"id": "1", "content": "a", "status": "pending"}]),
    );
    let plan = plan_for_read(&store, "sp_1", "t", || from_log.clone());
    assert_eq!(plan["seq"], 1);
    assert_eq!(plan["items"][0]["agentState"], "pending");
    assert_eq!(
        plan_for_read(&store, "sp_other", "t", || from_log.clone()),
        from_log
    );
}

/// The fold keeps a call only if its result starts with the guest's success text. This ties the
/// fold to the guest's real `todo_write` result, so rewording the guest's answer cannot make a
/// rollback rebuild silently drop every call and wipe the board.
#[test]
fn the_guests_real_todo_write_result_is_what_the_fold_keeps() {
    use prost_types::{value::Kind, ListValue, Struct, Value as PbValue};

    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    std::fs::create_dir_all(&ws).unwrap();
    std::env::set_var("VAM_WORKSPACE_ROOT", &ws);

    let string = |text: &str| PbValue {
        kind: Some(Kind::StringValue(text.into())),
    };
    let item = Struct {
        fields: [
            ("id".to_string(), string("1")),
            ("content".to_string(), string("collect")),
            ("status".to_string(), string("pending")),
        ]
        .into_iter()
        .collect(),
    };
    let args = Struct {
        fields: [(
            "todos".to_string(),
            PbValue {
                kind: Some(Kind::ListValue(ListValue {
                    values: vec![PbValue {
                        kind: Some(Kind::StructValue(item)),
                    }],
                })),
            },
        )]
        .into_iter()
        .collect(),
    };
    let result = vam_runtime::primitives::execute_builtin("todo_write", Some(&args)).unwrap();
    let text = String::from_utf8(result.stdout).unwrap();
    std::env::remove_var("VAM_WORKSPACE_ROOT");

    let calls = json!({"todos": [{"id": "1", "content": "collect", "status": "pending"}]});
    let folded = fold_log_steps(&call(1, "c1", calls.clone(), &text));
    assert_eq!(
        folded.len(),
        1,
        "the guest's real result {text:?} must be kept by the fold"
    );
    assert_eq!(folded[0].id, "1");
    // The same call with the text a refused call gets is not kept.
    assert!(
        fold_log_steps(&call(1, "c1", calls, "invalid arguments for todo_write: x")).is_empty()
    );
}

// ---------------------------------------------------------------------------
// Hand-offs and host ticks (TB-R24 to R32)

use crate::ask_person::test_support::{seed_people, PLAIN};
use crate::delegation::{DelegationRow, STATE_DONE, STATE_FAILED, STATE_NOT_STARTED, STATE_QUEUED};

fn hand_off(kind: &'static str, link_id: &str, assignee: &str, label: &str) -> HandOff {
    HandOff {
        space_id: "sp_1".into(),
        thread_id: "t1".into(),
        run_id: "run-1".into(),
        kind,
        link_id: link_id.into(),
        assignee: assignee.into(),
        label: label.into(),
    }
}

fn link(store: &SqliteWorkflowStore, h: &HandOff, step: &str) -> StepLink {
    let conn = store.connection.lock().unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    let linked = link_in_tx(&tx, h, Some(step));
    tx.commit().unwrap();
    linked
}

fn delegation(store: &SqliteWorkflowStore, child: &str, parent_run: &str) {
    store
        .insert_delegation(&DelegationRow {
            child_run_id: child.into(),
            parent_run_id: parent_run.into(),
            parent_space_id: "sp_1".into(),
            parent_thread_id: "t1".into(),
            owner_user_id: crate::users::LOCAL_USER_ID.into(),
            agent_urn: PLAIN.into(),
            title: "T".into(),
            request_digest: "sha256:00".into(),
            state: "running".into(),
            reason: String::new(),
            reported_at: None,
            created_at: 1,
        })
        .unwrap();
}

fn world_with_board() -> SqliteWorkflowStore {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    seed_people(&store);
    write(
        &store,
        "t1",
        json!([
            {"id": "1", "content": "gather", "status": "pending", "note": "private note"},
            {"id": "2", "content": "check", "status": "pending"},
        ]),
    );
    store
}

fn board(store: &SqliteWorkflowStore) -> Board {
    read_board(store, "sp_1", "t1").unwrap().unwrap()
}

fn host_steps(store: &SqliteWorkflowStore) -> Vec<Value> {
    events(store, EVENT_STEP)
        .into_iter()
        .filter(|p| p["by"] == "host")
        .collect()
}

#[test]
fn plan_step_columns_added() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let conn = store.connection.lock().unwrap();
    for table in ["delegations", "requests"] {
        let mut statement = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        let columns: Vec<(String, String, i64)> = statement
            .query_map([], |row| Ok((row.get(1)?, row.get(2)?, row.get(3)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let column = columns.iter().find(|(n, _, _)| n == "plan_step");
        assert_eq!(
            column.map(|(_, t, notnull)| (t.as_str(), *notnull)),
            Some(("TEXT", 0)),
            "{table}.plan_step is nullable TEXT"
        );
    }
    // Starting again on an existing database adds nothing and fails nothing.
    crate::delegation::initialize_schema(&conn).unwrap();
    crate::requests::initialize_schema(&conn).unwrap();
}

#[test]
fn a_linked_step_is_in_progress_assigned_and_announced_by_the_host() {
    let store = world_with_board();
    let h = hand_off(
        LINK_DELEGATION,
        "c1",
        &agent_assignee("Finance agent"),
        "Finance agent",
    );
    let linked = link(&store, &h, "2");
    assert!(linked.linked() && linked.note.is_none());
    let b = board(&store);
    assert_eq!(b.version, 2);
    let step = &b.steps[1];
    assert_eq!(step.state, "in_progress");
    assert_eq!(step.agent_state, "pending");
    assert_eq!(step.assignee, "agent:Finance_agent");
    assert_eq!(step.link, Some(("delegation".into(), "c1".into())));
    assert_eq!(b.steps[0].link, None);
    let steps = host_steps(&store);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["stepId"], "2");
    assert_eq!(steps[0]["from"], "pending");
    assert_eq!(steps[0]["to"], "in_progress");
    assert_eq!(
        steps[0]["line"],
        "Started step 2 of 2: check (Finance agent)"
    );
    assert_eq!(
        events(&store, EVENT_SNAPSHOT).len(),
        2,
        "one snapshot per write"
    );
    // An assignee the agent chose stands; the agent's early tick keeps the host state and
    // assignee (TB-R32).
    write(
        &store,
        "t1",
        json!([{"id": "2", "content": "check", "status": "completed"}]),
    );
    let step = &board(&store).steps[1];
    assert_eq!(step.state, "in_progress");
    assert_eq!(step.agent_state, "completed");
    assert_eq!(step.assignee, "agent:Finance_agent");
    let own = hand_off(LINK_DELEGATION, "c2", "agent:Other", "Other");
    write(
        &store,
        "t1",
        json!([{"id": "1", "content": "gather", "status": "pending", "assignee": "person:bob"}]),
    );
    link(&store, &own, "1");
    assert_eq!(board(&store).steps[0].assignee, "person:bob");
}

#[test]
fn a_step_not_on_the_board_is_not_linked_and_changes_nothing() {
    let store = world_with_board();
    let h = hand_off(LINK_DELEGATION, "c1", "agent:Plain", "Plain");
    let linked = link(&store, &h, "9\u{7}\n");
    assert!(!linked.linked());
    assert_eq!(
        linked.note.as_deref(),
        Some("step \"9\" is not on the board, not linked")
    );
    assert_eq!(board(&store).version, 1);
    assert!(host_steps(&store).is_empty());
    // No step, a blank step and a thread with no board are all no link and no note.
    let blank = link(&store, &h, "  ");
    assert!(!blank.linked() && blank.note.is_none());
    let conn = store.connection.lock().unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    assert!(link_in_tx(&tx, &h, None).note.is_none());
    let elsewhere = HandOff {
        thread_id: "no-board".into(),
        ..h.clone()
    };
    assert!(link_in_tx(&tx, &elsewhere, Some("1")).note.is_some());
}

#[test]
fn relink_follows_latest_hand_off() {
    let store = world_with_board();
    delegation(&store, "c1", "run-1");
    delegation(&store, "c2", "run-1");
    link(
        &store,
        &hand_off(LINK_DELEGATION, "c1", "agent:Plain", "Plain"),
        "1",
    );
    link(
        &store,
        &hand_off(LINK_DELEGATION, "c2", "agent:Plain", "Plain"),
        "1",
    );
    let b = board(&store);
    assert_eq!(b.steps[0].link, Some(("delegation".into(), "c2".into())));
    // The older hand-off's row is as it was, and it no longer moves the step.
    store.set_delegation_state("c1", STATE_DONE, "").unwrap();
    let b = board(&store);
    assert_eq!(b.steps[0].state, "in_progress");
    assert_eq!(b.steps[0].link, Some(("delegation".into(), "c2".into())));
    assert_eq!(
        store.get_delegation("c1").unwrap().unwrap().state,
        STATE_DONE
    );
    store.set_delegation_state("c2", STATE_DONE, "").unwrap();
    assert_eq!(board(&store).steps[0].state, "completed");
}

#[test]
fn delegation_states_move_the_step() {
    let long_reason = "x".repeat(200);
    let cases: [(&str, &str, &str, String); 5] = [
        (STATE_DONE, "", "completed", "Step 1 done by Plain".into()),
        (
            STATE_FAILED,
            "timed out",
            "failed",
            "Step 1 failed: Plain timed out".into(),
        ),
        (
            STATE_NOT_STARTED,
            "no access",
            "failed",
            "Step 1 failed: Plain no access".into(),
        ),
        (
            STATE_FAILED,
            &long_reason,
            "failed",
            format!("Step 1 failed: Plain {}", "x".repeat(80)),
        ),
        (
            STATE_QUEUED,
            "",
            "in_progress",
            "Step 1 waiting: Plain is busy".into(),
        ),
    ];
    for (state, reason, to, line) in cases {
        let store = world_with_board();
        delegation(&store, "c1", "run-1");
        link(
            &store,
            &hand_off(LINK_DELEGATION, "c1", "agent:Plain", "Plain"),
            "1",
        );
        let before = board(&store).version;
        store.set_delegation_state("c1", state, reason).unwrap();
        let b = board(&store);
        assert_eq!(b.steps[0].state, to, "{state}");
        assert_eq!(b.steps[0].agent_state, "pending");
        assert_eq!(b.version, before + 1);
        let last = host_steps(&store).pop().unwrap();
        assert_eq!(last["line"], line.as_str(), "{state}");
        assert_eq!(last["from"], "in_progress");
        assert_eq!(last["to"], to);
    }
    // A delegation that links no step moves nothing.
    let store = world_with_board();
    delegation(&store, "c9", "run-1");
    store.set_delegation_state("c9", STATE_DONE, "").unwrap();
    assert_eq!(board(&store).version, 1);
}

#[test]
fn host_tick_lines_carry_no_report_text() {
    let store = world_with_board();
    delegation(&store, "c1", "run-1");
    link(
        &store,
        &hand_off(LINK_DELEGATION, "c1", "agent:Plain", "Plain"),
        "1",
    );
    // The step's note and a report's text are never put in a line: the line is vamd's words and
    // the agent's label.
    store
        .set_delegation_state("c1", STATE_DONE, "SECRET REPORT TEXT")
        .unwrap();
    for event in events(&store, EVENT_STEP)
        .iter()
        .chain(events(&store, EVENT_SNAPSHOT).iter().skip(1))
    {
        let line = event["line"].as_str().unwrap_or("");
        assert!(!line.contains("private note"), "{line}");
        if event["to"] == "completed" {
            assert_eq!(line, "Step 1 done by Plain");
            assert_eq!(event["by"], "host");
        }
    }
    let all = serde_json::to_string(&events(&store, EVENT_STEP)).unwrap();
    assert!(!all.contains("SECRET REPORT TEXT"), "{all}");
}

#[test]
fn host_ticks_go_to_the_parent_run_or_the_last_writer() {
    for (parent_state, expected_run) in [("RUNNING", "run-2"), ("SUCCEEDED", "run-1")] {
        let store = world_with_board();
        {
            let c = store.connection.lock().unwrap();
            c.execute(
                "INSERT INTO runs (run_id, state, revision) VALUES ('run-2', ?1, 1)",
                [parent_state],
            )
            .unwrap();
        }
        delegation(&store, "c1", "run-2");
        link(
            &store,
            &hand_off(LINK_DELEGATION, "c1", "agent:Plain", "Plain"),
            "1",
        );
        store.set_delegation_state("c1", STATE_DONE, "").unwrap();
        let rows: Vec<(String, String)> = store
            .read_outbox(0)
            .unwrap()
            .into_iter()
            .filter(|e| e.event_type == EVENT_STEP && e.payload.contains("\"completed\""))
            .map(|e| (e.run_id, e.payload))
            .collect();
        assert_eq!(rows.len(), 1, "{parent_state}");
        assert_eq!(rows[0].0, expected_run, "{parent_state}");
    }
}

fn thread_scope(thread: &str) -> SeedScope {
    SeedScope::Thread {
        space_id: "sp_1".into(),
        thread_id: thread.into(),
    }
}

fn seed_items(bytes: Vec<u8>) -> Vec<Value> {
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn seed_is_empty_list_for_a_thread_without_steps() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    write(
        &store,
        "t1",
        json!([{"id": "1", "content": "alpha-chore", "status": "pending"}]),
    );
    // Another thread of the same Space starts with nothing of t1's (HH-R25).
    let other = todo_seed(&store, "sess-2", &thread_scope("t2")).unwrap();
    assert!(seed_items(other).is_empty());
    // t1 gets its own steps back, as the guest file's items.
    let own = seed_items(todo_seed(&store, "sess-1", &thread_scope("t1")).unwrap());
    assert_eq!(
        own,
        vec![json!({"id": "1", "content": "alpha-chore", "status": "pending", "assignee": "self"})]
    );
}

#[test]
fn seed_is_skipped_without_a_run() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    assert_eq!(seed_scope(&store, "sess-without-run"), SeedScope::NoRun);
    assert_eq!(
        todo_seed(&store, "sess-without-run", &SeedScope::NoRun),
        None
    );
}

#[test]
fn seed_is_empty_list_when_the_board_cannot_be_read() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    assert_eq!(
        todo_seed(&store, "s", &SeedScope::Unreadable),
        Some(b"[]".to_vec())
    );
    store
        .connection
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE run_plans")
        .unwrap();
    assert_eq!(
        todo_seed(&store, "s", &thread_scope("t1")),
        Some(b"[]".to_vec())
    );
}

#[test]
fn seeding_leaves_the_board_and_outbox_unchanged() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    write(
        &store,
        "t1",
        json!([
            {"id": "1", "content": "collect", "status": "completed"},
            {"id": "2", "content": "send", "status": "blocked", "assignee": "agent:finance", "note": "waits"},
        ]),
    );
    let board_before = read_board(&store, "sp_1", "t1").unwrap();
    let outbox_before = store.read_outbox(0).unwrap().len();
    let items = seed_items(todo_seed(&store, "s", &thread_scope("t1")).unwrap());
    assert_eq!(items[0]["status"], "completed");
    assert_eq!(items[1]["assignee"], "agent:finance");
    assert_eq!(items[1]["note"], "waits");
    assert_eq!(read_board(&store, "sp_1", "t1").unwrap(), board_before);
    assert_eq!(store.read_outbox(0).unwrap().len(), outbox_before);
}
