use super::*;
use crate::workflow::SqliteWorkflowStore;
use vam_spec::v1::{FixChange, FixWho, SuggestedFix};

const RUN: &str = "urn:vam:run:local.vam.dev/acme/r1";
const SESSION: &str = "sess-1";
const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/a";

fn store() -> SqliteWorkflowStore {
    let store = SqliteWorkflowStore::in_memory().expect("store");
    store
        .persist_run_spec(RUN, "{}", Some(SESSION), AGENT, None, "User::\"t\"")
        .expect("run");
    store
}

fn denial(reason: DenialReason, subject: &str, fix: Option<FixChange>) -> Denial {
    Denial {
        reason: reason as i32,
        subject: subject.to_string(),
        fix: fix.map(|change| SuggestedFix {
            change: change as i32,
            target: subject.to_string(),
            who: FixWho::OrgAdmin as i32,
            route: None,
            caller_can_apply: false,
        }),
        text: String::new(),
        decision_ref: String::new(),
    }
}

fn policy_event(store: &SqliteWorkflowStore, d: &Denial) {
    crate::trajectory::emit_policy_decided(
        store,
        RUN,
        "run",
        "DENY",
        "digest",
        None,
        crate::denials::denial_json(d).as_ref(),
    );
}

fn end(store: &SqliteWorkflowStore, error: Option<&str>) {
    let result = match error {
        Some(e) => serde_json::json!({ "error": e }).to_string(),
        None => r#"{"answer":"ok"}"#.to_string(),
    };
    let state = if error.is_some() {
        "FAILED"
    } else {
        "SUCCEEDED"
    };
    store
        .complete_run_with_result_now(RUN, state, &result)
        .expect("end");
}

type Row = (String, String, String, String, i64);

fn rows(store: &SqliteWorkflowStore) -> Vec<Row> {
    let c = store.connection.lock().unwrap();
    let mut s = c
        .prepare("SELECT kind, reason, subject, fix_change, hits FROM gap_notes ORDER BY rowid")
        .unwrap();
    s.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })
    .unwrap()
    .map(|r| r.unwrap())
    .collect()
}

fn catalog(store: &SqliteWorkflowStore, names: &[&str]) {
    let c = store.connection.lock().unwrap();
    // The test registers tools without opening a session row.
    c.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    for n in names {
        c.execute(
            "INSERT INTO session_tool_catalog (session_id, tool_name, command, entrypoint, digest, side_effect)
             VALUES (?1, ?2, '', '', '', 0)",
            params![SESSION, n],
        )
        .unwrap();
    }
}

fn row(kind: &str, reason: &str, subject: &str, fix: &str, hits: i64) -> Row {
    (kind.into(), reason.into(), subject.into(), fix.into(), hits)
}

#[test]
fn schema_has_no_person_column_and_is_unique_per_run_kind_reason_subject() {
    let store = store();
    let c = store.connection.lock().unwrap();
    let mut s = c.prepare("PRAGMA table_info(gap_notes)").unwrap();
    let cols: Vec<String> = s
        .query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(
        cols,
        [
            "id",
            "run_id",
            "space_id",
            "agent_urn",
            "agent_version",
            "kind",
            "reason",
            "subject",
            "fix_change",
            "hits",
            "created_at"
        ]
    );
    let insert = "INSERT INTO gap_notes (id, run_id, kind, reason, subject, hits, created_at)
                  VALUES (?1, 'r', 'denial', 'QUOTA', '', 1, 1)";
    c.execute(insert, ["a"]).unwrap();
    assert!(c.execute(insert, ["b"]).is_err());
    let idx: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_gap_notes_created_at'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(idx, 1);
}

#[test]
fn a_denial_with_a_fix_becomes_a_note_with_hits_and_the_first_fix() {
    let store = store();
    policy_event(
        &store,
        &denial(DenialReason::PolicyRule, "run", Some(FixChange::AllowTool)),
    );
    policy_event(
        &store,
        &denial(DenialReason::PolicyRule, "run", Some(FixChange::RaiseLimit)),
    );
    end(&store, None);
    assert_eq!(
        rows(&store),
        vec![row("denial", "POLICY_RULE", "run", "ALLOW_TOOL", 2)]
    );
    let (agent, space): (String, Option<String>) = store
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT agent_urn, space_id FROM gap_notes", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((agent.as_str(), space), (AGENT, None));
}

#[test]
fn the_egress_copy_on_the_run_counts_and_a_denial_without_a_fix_writes_nothing() {
    let store = store();
    crate::events::append_egress_decided_with_denial(
        &store,
        SESSION,
        "example.com",
        443,
        "DENY",
        "p",
        Some(&denial(
            DenialReason::EgressRule,
            "example.com",
            Some(FixChange::AllowHost),
        )),
    );
    // The platform floor: refused, no fix.
    crate::events::append_egress_decided_with_denial(
        &store,
        SESSION,
        "169.254.169.254",
        80,
        "DENY",
        "floor",
        Some(&denial(DenialReason::EgressRule, "169.254.169.254", None)),
    );
    policy_event(&store, &denial(DenialReason::PolicyRule, "run", None));
    end(&store, None);
    assert_eq!(
        rows(&store),
        vec![row("denial", "EGRESS_RULE", "example.com", "ALLOW_HOST", 1)]
    );
}

#[test]
fn a_quota_denial_counts_without_a_fix() {
    let store = store();
    policy_event(&store, &denial(DenialReason::Quota, "", None));
    end(&store, None);
    assert_eq!(rows(&store), vec![row("denial", "QUOTA", "", "", 1)]);
}

fn log_record(
    seq: u64,
    run: &str,
    lane: &str,
    role: &str,
    text: &str,
) -> vam_storage::thread_log::Record {
    vam_storage::thread_log::Record {
        v: 1,
        seq,
        id: format!("r{seq}"),
        prev: String::new(),
        ts: "t".into(),
        run: run.into(),
        lane: lane.into(),
        agent: String::new(),
        parent_lane: None,
        round: 0,
        src: "test".into(),
        kind: vam_storage::thread_log::kind::MESSAGE.into(),
        body_sha256: String::new(),
        body: Some(
            serde_json::json!({"msg": {"role": role, "parts": [{"type": "text", "text": text}]}}),
        ),
        digest: String::new(),
    }
}

#[test]
fn loop_warnings_are_counted_from_the_runs_user_messages_and_never_stored_as_text() {
    use vam_storage::thread_log::MAIN_LANE;
    let warn = format!("{LOOP_OBSERVATION_PREFIX} you repeated the same call");
    let records = vec![
        log_record(1, RUN, MAIN_LANE, "user", &warn),
        log_record(2, RUN, MAIN_LANE, "user", "please go on"),
        log_record(3, RUN, MAIN_LANE, "assistant", &warn),
        log_record(4, "other-run", MAIN_LANE, "user", &warn),
        log_record(5, RUN, MAIN_LANE, "user", &warn),
    ];
    let n = count_loop_warnings(&records, RUN);
    assert_eq!(n, 2);
    let notes = map_run(&RunRecords {
        events: &[],
        error: "",
        loop_warnings: Some(n),
        advertised: &[],
        last_route: None,
    });
    assert_eq!(
        notes,
        vec![Note {
            kind: KIND_LOOP_WARNING,
            reason: String::new(),
            subject: String::new(),
            fix_change: String::new(),
            hits: 2
        }]
    );
    // No log, no note.
    let none = map_run(&RunRecords {
        events: &[],
        error: "",
        loop_warnings: None,
        advertised: &[],
        last_route: None,
    });
    assert!(none.is_empty());
}

#[test]
fn a_loop_stop_names_the_one_advertised_tool_and_an_alternation_names_none() {
    let store = store();
    catalog(&store, &["read_file", "write_file", "run"]);
    end(
        &store,
        Some("loop_detected: identical_calls: read_file called 5 times; the task was stopped"),
    );
    assert_eq!(rows(&store), vec![row("loop_stop", "", "read_file", "", 1)]);

    let tools = ["read_file".to_string(), "write_file".to_string()];
    let notes = map_run(&RunRecords {
        events: &[],
        error: "loop_detected: alternation: read_file then write_file; the task was stopped",
        loop_warnings: None,
        advertised: &tools,
        last_route: None,
    });
    assert_eq!(notes.len(), 1);
    assert_eq!(
        (notes[0].kind, notes[0].subject.as_str()),
        (KIND_LOOP_STOP, "")
    );
}

#[test]
fn a_tool_name_matches_only_as_a_whole_word() {
    let tools = ["read".to_string()];
    assert_eq!(
        tool_named_in("loop_detected: read_file called 5 times", &tools),
        ""
    );
    assert_eq!(
        tool_named_in("loop_detected: read called 5 times", &tools),
        "read"
    );
}

#[test]
fn a_spent_repair_budget_becomes_a_note_with_the_tool() {
    let store = store();
    catalog(&store, &["read_file"]);
    end(
        &store,
        Some("repair_budget_exhausted: 1 invalid calls in a row to read_file"),
    );
    assert_eq!(
        rows(&store),
        vec![row("repair_budget", "", "read_file", "", 1)]
    );
}

#[test]
fn a_run_that_ran_clean_writes_no_note() {
    let store = store();
    end(&store, None);
    assert!(rows(&store).is_empty());
    // An ordinary failure is not a loop kind.
    let other = SqliteWorkflowStore::in_memory().unwrap();
    other
        .persist_run_spec(RUN, "{}", None, AGENT, None, "User::\"t\"")
        .unwrap();
    other
        .complete_run_with_result_now(RUN, "FAILED", r#"{"error":"model unavailable"}"#)
        .unwrap();
    assert!(rows(&other).is_empty());
}

#[test]
fn update_run_state_to_a_terminal_state_writes_notes_too() {
    let store = store();
    policy_event(&store, &denial(DenialReason::Quota, "", None));
    store.update_run_state(RUN, "CANCELLED").unwrap();
    assert_eq!(rows(&store).len(), 1);
    // A second call for the same run adds nothing.
    store.write_gap_notes(RUN);
    assert_eq!(rows(&store).len(), 1);
}

#[test]
fn writer_failure_leaves_the_run_unchanged() {
    let store = store();
    policy_event(&store, &denial(DenialReason::Quota, "", None));
    store
        .connection
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE gap_notes")
        .unwrap();
    let events_before = store.read_outbox_for_run(RUN, 0).unwrap().len();
    store
        .complete_run_with_result_now(RUN, "SUCCEEDED", r#"{"answer":"ok"}"#)
        .expect("the run ends although the writer cannot write");
    assert_eq!(store.get_run_state(RUN).unwrap(), "SUCCEEDED");
    assert_eq!(
        store.get_run_result_json(RUN).unwrap().as_deref(),
        Some(r#"{"answer":"ok"}"#)
    );
    // Only the two end events were added; the writer appended none and did not retry.
    assert_eq!(
        store.read_outbox_for_run(RUN, 0).unwrap().len(),
        events_before + 2
    );
    assert!(store.try_write_gap_notes(RUN).is_err());
}

#[test]
fn writer_caps_notes_per_run() {
    let store = store();
    for i in 0..(MAX_NOTES_PER_RUN + 6) {
        policy_event(
            &store,
            &denial(
                DenialReason::PolicyRule,
                &format!("tool{i:03}"),
                Some(FixChange::AllowTool),
            ),
        );
    }
    end(&store, None);
    let got = rows(&store);
    assert_eq!(got.len(), MAX_NOTES_PER_RUN);
    assert_eq!(got[0].2, "tool000");
    assert_eq!(
        got[MAX_NOTES_PER_RUN - 1].2,
        format!("tool{:03}", MAX_NOTES_PER_RUN - 1)
    );
}

#[test]
fn sweep_drops_notes_older_than_90_days() {
    let store = store();
    let now = 1_800_000_000;
    {
        let c = store.connection.lock().unwrap();
        for (id, age_days) in [("old", 91), ("edge", 89), ("new", 0)] {
            c.execute(
                "INSERT INTO gap_notes (id, run_id, kind, reason, subject, hits, created_at)
                 VALUES (?1, ?1, 'denial', 'QUOTA', '', 1, ?2)",
                params![id, now - age_days * 86_400],
            )
            .unwrap();
        }
    }
    assert_eq!(sweep_old_notes(&store, now).unwrap(), 1);
    let c = store.connection.lock().unwrap();
    let left: Vec<String> = c
        .prepare("SELECT id FROM gap_notes ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(left, ["edge", "new"]);
}

#[test]
fn erasing_a_space_deletes_its_notes_and_only_its_notes() {
    let store = store();
    store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE runs SET space_id = 'sp_1' WHERE run_id = ?1", [RUN])
        .unwrap();
    policy_event(&store, &denial(DenialReason::Quota, "", None));
    end(&store, None);
    {
        let c = store.connection.lock().unwrap();
        let space: String = c
            .query_row("SELECT space_id FROM gap_notes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(space, "sp_1");
        c.execute(
            "INSERT INTO gap_notes (id, run_id, space_id, kind, hits, created_at)
             VALUES ('x', 'other', 'sp_2', 'loop_warning', 1, 1)",
            [],
        )
        .unwrap();
        crate::app_retention::erase_space_rows(&c, "sp_1").unwrap();
    }
    let left = rows(&store);
    assert_eq!(left, vec![row("loop_warning", "", "", "", 1)]);
}

// ---- read (GN-R11, GN-R12) -------------------------------------------------------------------

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn put(
    store: &SqliteWorkflowStore,
    id: &str,
    run: &str,
    agent: &str,
    (kind, reason, subject, fix): (&str, &str, &str, &str),
    hits: i64,
    at: i64,
) {
    let c = store.connection.lock().unwrap();
    c.execute(
        "INSERT INTO gap_notes (id, run_id, agent_urn, kind, reason, subject, fix_change, hits, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![id, run, agent, kind, reason, subject, fix, hits, at],
    )
    .unwrap();
}

const D1: i64 = 1_796_083_200; // 2026-12-01T00:00:00Z
const EGRESS: (&str, &str, &str, &str) = ("denial", "EGRESS_RULE", "example.com", "ALLOW_HOST");

#[test]
fn report_groups_across_runs_and_agents() {
    let store = store();
    put(&store, "1", "r1", "a2", EGRESS, 2, D1 + 10);
    put(
        &store,
        "2",
        "r2",
        "a1",
        ("denial", "EGRESS_RULE", "example.com", ""),
        3,
        D1 + 50,
    );
    put(
        &store,
        "3",
        "r2",
        "a1",
        ("loop_stop", "", "", ""),
        1,
        D1 + 60,
    );
    let report = store
        .gap_notes_report(day("2026-12-01"), day("2026-12-01"), None)
        .unwrap();
    assert_eq!(report.runs, 2);
    assert_eq!(report.notes, 3);
    let row = &report.rows[0];
    assert_eq!(
        (
            row.kind.as_str(),
            row.subject.as_str(),
            row.fix_change.as_str()
        ),
        ("denial", "example.com", "ALLOW_HOST")
    );
    assert_eq!((row.runs, row.hits, row.agents), (2, 5, 2));
    assert_eq!(row.agent_urns, ["a1", "a2"]);
    assert_eq!(row.last_seen, D1 + 50);
    assert_eq!(rfc3339(row.last_seen), "2026-12-01T00:00:50Z");
    assert_eq!(report.rows[1].kind, "loop_stop");
}

#[test]
fn report_sorts_by_runs_then_last_seen_and_lists_five_urns() {
    let store = store();
    put(
        &store,
        "1",
        "r1",
        "a1",
        ("denial", "POLICY_RULE", "x", ""),
        1,
        D1 + 100,
    );
    put(
        &store,
        "2",
        "r1",
        "a1",
        ("denial", "POLICY_RULE", "y", ""),
        1,
        D1 + 200,
    );
    for i in 0..7 {
        put(
            &store,
            &format!("m{i}"),
            &format!("m{i}"),
            &format!("a{i}"),
            ("denial", "QUOTA", "", ""),
            1,
            D1 + 5,
        );
    }
    let report = store
        .gap_notes_report(day("2026-12-01"), day("2026-12-02"), None)
        .unwrap();
    let subjects: Vec<_> = report.rows.iter().map(|r| r.subject.as_str()).collect();
    assert_eq!(subjects, ["", "y", "x"]);
    assert_eq!(report.rows[0].agents, 7);
    assert_eq!(report.rows[0].agent_urns, ["a0", "a1", "a2", "a3", "a4"]);
    assert_eq!(report.runs, 8);
    assert_eq!(report.notes, 9);
}

#[test]
fn report_caps_rows_at_200_but_totals_count_all() {
    let store = store();
    for i in 0..205 {
        put(
            &store,
            &format!("n{i}"),
            &format!("r{i}"),
            "a",
            ("denial", "EGRESS_RULE", &format!("h{i:03}.com"), ""),
            1,
            D1 + i,
        );
    }
    let report = store
        .gap_notes_report(day("2026-12-01"), day("2026-12-01"), None)
        .unwrap();
    assert_eq!(report.rows.len(), MAX_ROWS);
    assert_eq!(report.notes, 205);
    assert_eq!(report.runs, 205);
    // equal runs: the latest seen first
    assert_eq!(report.rows[0].subject, "h204.com");
}

#[test]
fn report_keeps_only_the_utc_days_in_range() {
    let store = store();
    put(&store, "1", "r1", "a", EGRESS, 1, D1 - 1);
    put(&store, "2", "r2", "a", EGRESS, 1, D1);
    put(&store, "3", "r3", "a", EGRESS, 1, D1 + 86_399);
    put(&store, "4", "r4", "a", EGRESS, 1, D1 + 86_400);
    let report = store
        .gap_notes_report(day("2026-12-01"), day("2026-12-01"), None)
        .unwrap();
    assert_eq!((report.runs, report.notes, report.rows[0].runs), (2, 2, 2));
    let none = store
        .gap_notes_report(day("2026-11-01"), day("2026-11-02"), None)
        .unwrap();
    assert_eq!((none.rows.len(), none.runs, none.notes), (0, 0, 0));
}

#[test]
fn report_filters_by_agent() {
    let store = store();
    put(&store, "1", "r1", "a1", EGRESS, 1, D1);
    put(&store, "2", "r2", "a2", EGRESS, 4, D1);
    let report = store
        .gap_notes_report(day("2026-12-01"), day("2026-12-01"), Some("a2"))
        .unwrap();
    assert_eq!((report.runs, report.notes), (1, 1));
    assert_eq!(
        (report.rows[0].hits, report.rows[0].agent_urns.clone()),
        (4, vec!["a2".to_string()])
    );
}

#[test]
fn parse_range_defaults_and_refuses_bad_ranges() {
    let today = day("2026-12-10");
    assert_eq!(
        parse_range(None, None, today).unwrap(),
        (day("2026-11-11"), today)
    );
    assert_eq!(
        parse_range(Some("2026-12-01"), Some("2026-12-01"), today).unwrap(),
        (day("2026-12-01"), day("2026-12-01"))
    );
    assert!(parse_range(Some("2026-09-10"), Some("2026-12-10"), today).is_ok()); // 92 days
    assert!(parse_range(Some("2026-09-09"), Some("2026-12-10"), today).is_err()); // 93 days
    for (from, to) in [
        (Some("2026-12-05"), Some("2026-12-01")),
        (Some("2026-13-01"), None),
        (None, Some("soon")),
        (Some("2026-01-01"), Some("2026-04-11")),
    ] {
        let err = parse_range(from, to, today).unwrap_err().to_string();
        assert!(err.contains("invalid_range"), "{err}");
    }
}

#[test]
fn declined_note_only_when_the_last_route_is_decline() {
    // Last pick decline: one note.
    let store = store();
    store.record_run_route(RUN, "do").unwrap();
    store.record_run_route(RUN, "decline").unwrap();
    end(&store, None);
    assert_eq!(rows(&store), vec![row("declined", "", "", "", 1)]);
    // Decline then do: none.
    let swapped = store_with_picks(&["decline", "do"]);
    end(&swapped, None);
    assert!(rows(&swapped).is_empty());
    // No pick: none.
    let none = store_with_picks(&[]);
    end(&none, None);
    assert!(rows(&none).is_empty());
}

fn store_with_picks(picks: &[&str]) -> SqliteWorkflowStore {
    let store = store();
    for pick in picks {
        store.record_run_route(RUN, pick).unwrap();
    }
    store
}

#[test]
fn declined_note_has_no_text() {
    let store = store_with_picks(&["decline"]);
    end(&store, Some("model unavailable"));
    let notes = rows(&store);
    assert_eq!(notes, vec![row("declined", "", "", "", 1)]);
    // The map reads only the route, and fits inside the cap beside 64 other notes.
    let events: Vec<OutboxEvent> = Vec::new();
    let made = map_run(&RunRecords {
        events: &events,
        error: "",
        loop_warnings: None,
        advertised: &[],
        last_route: Some("decline"),
    });
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].kind, KIND_DECLINED);
    assert!(
        made[0].reason.is_empty() && made[0].subject.is_empty() && made[0].fix_change.is_empty()
    );
    assert_eq!(made[0].hits, 1);
}

#[test]
fn two_declining_runs_make_one_row_with_runs_2() {
    let store = store();
    put(
        &store,
        "1",
        "r1",
        "a1",
        ("declined", "", "", ""),
        1,
        D1 + 10,
    );
    put(
        &store,
        "2",
        "r2",
        "a1",
        ("declined", "", "", ""),
        1,
        D1 + 20,
    );
    let report = store
        .gap_notes_report(day("2026-12-01"), day("2026-12-01"), None)
        .unwrap();
    assert_eq!(report.rows.len(), 1);
    let row = &report.rows[0];
    assert_eq!(
        (row.kind.as_str(), row.reason.as_str(), row.subject.as_str()),
        ("declined", "", "")
    );
    assert_eq!((row.runs, row.hits), (2, 2));
    // One row per agent filter too.
    let other = store
        .gap_notes_report(day("2026-12-01"), day("2026-12-01"), Some("a2"))
        .unwrap();
    assert!(other.rows.is_empty());
}
