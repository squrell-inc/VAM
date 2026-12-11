use super::*;
use crate::ask_person::test_support::{seed_people, PLAIN};
use crate::delegation::DelegationRow;
use crate::requests::{insert_request_on, NewRequest};
use crate::task_board::{apply_todo_write, BoardScope};

const NOW: i64 = 10_000;

fn store() -> SqliteWorkflowStore {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    seed_people(&store);
    store
}

fn seed_run(store: &SqliteWorkflowStore, run: &str, state: &str) {
    let spec = vam_spec::v1::RunSpec {
        space_id: "sp_1".into(),
        thread_id: "t1".into(),
        ..Default::default()
    };
    let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap();
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO runs (run_id, state, revision, spec_json, owner_user_id,
                               active_elapsed_secs, active_since)
             VALUES (?1, ?2, 1, ?3, 'local', 100, NULL)",
            params![run, state, json],
        )
        .unwrap();
}

fn board(store: &SqliteWorkflowStore, run: &str, todos: Value) {
    let steps = vam_spec::call_check::check_todo_items(&json!({ "todos": todos })).unwrap();
    let scope = BoardScope {
        space_id: "sp_1".into(),
        thread_id: "t1".into(),
        run_id: run.into(),
    };
    apply_todo_write(store, &scope, &steps).unwrap();
}

/// A run with a live delegation, an open request, a pending approval and an open question, made
/// at different times.
fn busy_run(store: &SqliteWorkflowStore, state: &str) {
    seed_run(store, "run-1", state);
    board(
        store,
        "run-1",
        json!([
            {"id": "1", "content": "pull invoices", "status": "completed"},
            {"id": "2", "content": "vendor check", "status": "in_progress", "assignee": "agent:Plain"},
        ]),
    );
    store
        .record_published_approval_of_kind(
            "ap-1",
            "run-1",
            "local",
            "{}",
            "tool_call",
            "write_file",
        )
        .unwrap();
    store
        .record_published_approval_of_kind("ap-2", "run-1", "local", "{}", "question", "ask_user")
        .unwrap();
    {
        let c = store.connection.lock().unwrap();
        c.execute(
            "UPDATE approvals SET created_at = 9700 WHERE request_id = 'ap-1'",
            [],
        )
        .unwrap();
        c.execute(
            "UPDATE approvals SET created_at = 9400 WHERE request_id = 'ap-2'",
            [],
        )
        .unwrap();
        insert_request_on(
            &c,
            &NewRequest {
                request_id: "rq_1".into(),
                from_user_id: "local".into(),
                from_run_id: "run-1".into(),
                from_space_id: "sp_1".into(),
                from_thread_id: "t1".into(),
                to_user_id: "ada".into(),
                to_space_id: "sp_b".into(),
                to_thread_id: "th_b".into(),
                message: "hello".into(),
                message_digest: "sha256:00".into(),
                caller_json: None,
            },
        )
        .unwrap();
        c.execute("UPDATE requests SET created_at = 9500", [])
            .unwrap();
    }
    store
        .insert_delegation(&DelegationRow {
            child_run_id: "child-1".into(),
            parent_run_id: "run-1".into(),
            parent_space_id: "sp_1".into(),
            parent_thread_id: "t1".into(),
            owner_user_id: "local".into(),
            agent_urn: PLAIN.into(),
            title: "T".into(),
            request_digest: "sha256:00".into(),
            state: "running".into(),
            reason: String::new(),
            reported_at: None,
            created_at: 9600,
        })
        .unwrap();
    // A finished delegation, an answered request and a decided approval wait on nothing.
    store
        .insert_delegation(&DelegationRow {
            child_run_id: "child-0".into(),
            parent_run_id: "run-1".into(),
            parent_space_id: "sp_1".into(),
            parent_thread_id: "t1".into(),
            owner_user_id: "local".into(),
            agent_urn: PLAIN.into(),
            title: "T".into(),
            request_digest: "sha256:00".into(),
            state: "done".into(),
            reason: String::new(),
            reported_at: None,
            created_at: 9000,
        })
        .unwrap();
}

#[test]
fn waiting_on_kinds() {
    let store = store();
    busy_run(&store, "PAUSED");
    let status = status_json(&store, "run-1", NOW).unwrap();
    let kinds: Vec<(&str, &str, &str)> = status["waitingOn"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            (
                w["kind"].as_str().unwrap(),
                w["id"].as_str().unwrap(),
                w["label"].as_str().unwrap(),
            )
        })
        .collect();
    // Oldest first, each with the label a person would use.
    assert_eq!(
        kinds,
        [
            ("question", "ap-2", "ask_user"),
            ("request", "rq_1", "Ada Rao"),
            ("delegation", "child-1", "Plain"),
            ("approval", "ap-1", "write_file"),
        ]
    );
    assert!(status["waitingOn"]
        .as_array()
        .unwrap()
        .iter()
        .all(|w| w["since"].as_str().unwrap().ends_with('Z')));
    // A decided approval and a finished delegation are not waited on.
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE approvals SET decision = 'APPROVED' WHERE request_id = 'ap-1'",
            [],
        )
        .unwrap();
    let status = status_json(&store, "run-1", NOW).unwrap();
    assert_eq!(status["waitingOn"].as_array().unwrap().len(), 3);
}

#[test]
fn the_route_body_has_every_field_from_stored_rows() {
    let store = store();
    busy_run(&store, "RUNNING");
    store
        .append_outbox_event(
            "run-1",
            "vam.v1.tool.invoked",
            r#"{"tool_name":"todo_write"}"#,
        )
        .unwrap();
    store
        .append_outbox_event("run-1", "vam.v1.tool.invoked", r#"{"tool_name":"run"}"#)
        .unwrap();
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO run_models (run_id, model, provider, endpoint_host, calls, prompt_tokens,
                                     completion_tokens, first_at, last_at, cost_micro, model_id)
             VALUES ('run-1', 'm', 'p', 'h', 2, 700, 300, 1, 2, 41200, '')",
            [],
        )
        .unwrap();
    let status = status_json(&store, "run-1", NOW).unwrap();
    assert_eq!(status["runId"], "run-1");
    assert_eq!(status["state"], "RUNNING");
    assert_eq!(status["elapsedSec"], 100);
    assert_eq!(status["currentStep"]["id"], "2");
    assert_eq!(status["lastTool"]["name"], "run");
    assert!(status["lastTool"]["at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(
        status["spend"],
        json!({"costMicros": 41200, "tokens": 1000})
    );
    assert_eq!(status["steps"][0]["id"], "1");
    assert_eq!(status["steps"][1]["assignee"], "agent:Plain");
    assert!(status["lines"].as_array().unwrap().len() >= 2);
    // A run with no tool call yet has no last tool.
    seed_run(&store, "run-2", "RUNNING");
    assert!(status_json(&store, "run-2", NOW).unwrap()["lastTool"].is_null());
    // A run that does not exist is not found.
    assert!(matches!(
        status_json(&store, "nope", NOW),
        Err(OrchestratorError::NotFound(_))
    ));
}

fn step(id: &str, position: i64, content: &str, state: &str, updated_at: i64) -> StepFact {
    StepFact {
        step: BoardStep {
            id: id.into(),
            position,
            content: content.into(),
            state: state.into(),
            assignee: "self".into(),
            note: Some("NOTE TEXT THAT MUST NOT APPEAR".into()),
            agent_state: state.into(),
            link: None,
            updated_at,
        },
        who: "the agent".into(),
    }
}

#[test]
fn status_lines_use_templates_only() {
    let long = "c".repeat(300);
    let facts = Facts {
        run_id: "run-1".into(),
        state: "RUNNING".into(),
        elapsed_sec: 5,
        steps: vec![
            step("1", 1, "first", "completed", 0),
            step("2", 2, &long, "in_progress", NOW - 12 * 60),
            step("3", 3, "third", "pending", 0),
            step("4", 4, "fourth", "blocked", 0),
            step("5", 5, "fifth", "failed", 0),
            step("6", 6, "sixth", "canceled", 0),
        ],
        last_tool: Some(("run".into(), None)),
        waiting: (0..12)
            .map(|i| Wait {
                kind: "delegation",
                id: format!("c{i}"),
                label: format!("Agent\n{i}\u{7}"),
                since: NOW - 30,
            })
            .collect(),
        cost_micros: 0,
        tokens: 0,
        route: None,
    };
    let body = render(&facts, NOW);
    let lines: Vec<&str> = body["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect();
    assert_eq!(lines.len(), LINES_MAX, "at most 10 lines");
    assert_eq!(
        lines[0],
        format!(
            "Step 2 of 6: {}, the agent, running 12 min",
            "c".repeat(120)
        ),
        "content is cut to 120 chars"
    );
    assert_eq!(
        lines[1],
        "Waiting for Agent 0 to report back, under a minute"
    );
    let steps: Vec<&str> = body["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["line"].as_str().unwrap())
        .collect();
    assert_eq!(
        steps,
        [
            "Done by the agent, 00:00 UTC",
            "In progress, the agent, 12 min",
            "Not started",
            "Blocked, the agent",
            "Failed, the agent",
            "Canceled",
        ]
    );
    let text = body.to_string();
    assert!(!text.contains("NOTE TEXT"), "a board note is never shown");
    assert!(
        !body["lines"].to_string().contains('\u{7}') && !text.contains("\\u0007"),
        "control characters never reach a line"
    );
    // A request and an approval each have their own template.
    let kinds = [
        ("approval", "Waiting for your approval of write_file, 5 min"),
        ("question", "Waiting for your answer, 5 min"),
        ("request", "Waiting for write_file to reply, 5 min"),
    ];
    for (kind, expected) in kinds {
        let wait = Wait {
            kind,
            id: "x".into(),
            label: "write_file".into(),
            since: NOW - 300,
        };
        assert_eq!(wait_line(&wait, NOW), expected);
    }
}

#[test]
fn status_of_an_ended_run() {
    let store = store();
    busy_run(&store, "SUCCEEDED");
    store
        .append_outbox_event("run-1", "vam.v1.tool.invoked", r#"{"tool_name":"run"}"#)
        .unwrap();
    let status = status_json(&store, "run-1", NOW).unwrap();
    assert_eq!(status["state"], "SUCCEEDED");
    // The board, current step and last tool are as last known; nothing is waited on.
    assert_eq!(status["waitingOn"], json!([]));
    assert_eq!(status["currentStep"]["id"], "2");
    assert_eq!(status["lastTool"]["name"], "run");
    assert_eq!(status["steps"].as_array().unwrap().len(), 2);
    assert_eq!(status["elapsedSec"], 100, "an ended run's time is frozen");
    assert_eq!(status["lines"].as_array().unwrap().len(), 1);
}

fn lines_of(status: &Value) -> Vec<String> {
    status["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn status_starts_with_the_last_route() {
    let store = store();
    busy_run(&store, "RUNNING");
    store.record_run_route("run-1", "decline").unwrap();
    store.record_run_route("run-1", "make").unwrap();
    let lines = lines_of(&status_json(&store, "run-1", NOW).unwrap());
    assert_eq!(lines[0], "Chose to make something to look at");
    assert!(lines[1].starts_with("Step 2 of 2"), "{lines:?}");
    assert_eq!(lines.len(), 6, "route, current step and four waits");
}

#[test]
fn route_line_is_kept_under_the_ten_line_cap() {
    let facts = Facts {
        run_id: "run-1".into(),
        state: "RUNNING".into(),
        elapsed_sec: 5,
        steps: vec![step("1", 1, "first", "in_progress", NOW - 60)],
        last_tool: None,
        waiting: (0..12)
            .map(|i| Wait {
                kind: "delegation",
                id: format!("c{i}"),
                label: format!("Agent {i}"),
                since: NOW - 30,
            })
            .collect(),
        cost_micros: 0,
        tokens: 0,
        route: Some("hand".into()),
    };
    let lines = lines_of(&render(&facts, NOW));
    assert_eq!(lines.len(), LINES_MAX);
    assert_eq!(lines[0], "Chose to hand it to another agent");
    assert!(lines[1].starts_with("Step 1 of 1"));
    assert_eq!(
        lines[9],
        "Waiting for Agent 7 to report back, under a minute"
    );
}

#[test]
fn ended_run_status_keeps_the_route_line() {
    let store = store();
    busy_run(&store, "SUCCEEDED");
    store.record_run_route("run-1", "decline").unwrap();
    let lines = lines_of(&status_json(&store, "run-1", NOW).unwrap());
    assert_eq!(lines[0], "Chose to decline this request");
    assert_eq!(lines.len(), 2, "the route line and the last known step");
}

#[test]
fn status_has_no_route_line_without_a_pick() {
    let store = store();
    busy_run(&store, "RUNNING");
    let status = status_json(&store, "run-1", NOW).unwrap();
    assert!(lines_of(&status).iter().all(|l| !l.starts_with("Chose to")));
    // Another run's pick does not leak in.
    store.record_run_route("run-2", "do").unwrap();
    let again = status_json(&store, "run-1", NOW).unwrap();
    assert_eq!(status["lines"], again["lines"]);
}
