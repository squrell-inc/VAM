use super::*;

const RUN: &str = "urn:vam:run:local.vam.dev/acme/ledger";
const MARKER: &str = "LEDGER-MARKER-7f3a";

fn store() -> SqliteWorkflowStore {
    SqliteWorkflowStore::in_memory().expect("store")
}

/// One row in every source, each free-text column holding the marker.
fn seed(store: &SqliteWorkflowStore, with_judge: bool) {
    let c = store.connection.lock().unwrap();
    c.execute(
        "INSERT INTO run_routes (run_id, seq, route, prior_calls, picked_at)
         VALUES (?1, 1, 'do', 0, 1700000000)",
        [RUN],
    )
    .unwrap();
    for (n, state) in [(1, "done"), (2, "doing")] {
        c.execute(
            "INSERT INTO run_plans (space_id, thread_id, step_id, position, content, state,
               assignee, note, agent_state, link_kind, link_id, version, run_id, updated_at)
             VALUES ('space-1', 'thread-1', ?1, ?2, ?3, ?4, 'self', ?3, ?4, NULL, NULL, 1, ?5,
               1700000001)",
            rusqlite::params![format!("s{n}"), n, format!("Step {n} {MARKER}"), state, RUN],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO run_decisions (run_id, seq, session_id, decided_at, tool_name, target,
           side_effect, disposition, decided_by, deciding_scope, deciding_rule, args_digest)
         VALUES (?1, 1, 'sess', 1700000002, 'send_email', ?2, 1, 'allow', 'policy', 'org',
           'rule', 'sha256:args')",
        rusqlite::params![RUN, format!("to {MARKER}")],
    )
    .unwrap();
    c.execute(
        "INSERT INTO denials (id, run_id, session_id, caller_user_id, agent_urn, reason, subject,
           deciding_scope, target, change, who, created_at)
         VALUES ('den-1', ?1, 'sess', 'user-1', 'urn:agent', 'egress', ?2, 'org', ?2, ?2,
           'admin', 1700000003)",
        rusqlite::params![RUN, MARKER],
    )
    .unwrap();
    c.execute(
        "INSERT INTO effect_journal (run_id, call_id, tool, adapter, class, state,
           idempotency_key, args_digest, result_digest, detail, created_at, updated_at)
         VALUES (?1, 'call-1', 'send_email', 'mcp', 'non_idempotent', 'confirmed', 'k',
           'sha256:a', 'sha256:r', ?2, 1700000004, 1700000004)",
        rusqlite::params![RUN, MARKER],
    )
    .unwrap();
    c.execute(
        "INSERT INTO gap_notes (id, run_id, space_id, kind, reason, subject, fix_change, hits,
           created_at)
         VALUES ('gap-1', ?1, 'space-1', 'denied', 'egress', ?2, ?2, 1, 1700000005)",
        rusqlite::params![RUN, MARKER],
    )
    .unwrap();
    c.execute(
        "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id,
           main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, state,
           plan_step, created_at)
         VALUES ('job-1', 'user-1', 'urn:agent', 'space-1', 'thread-1', ?1, 'copy-1', 'ct',
           'run-child', ?2, 'review', 's2', 1700000006)",
        rusqlite::params![RUN, MARKER],
    )
    .unwrap();
    let review = if with_judge {
        json!({"roleNotes": [], "judgeCalls": 1, "judgeVerdict": "pass"})
    } else {
        json!({"roleNotes": []})
    };
    let document = json!({"receipt": {"review": review, "prompt": MARKER}}).to_string();
    c.execute(
        "INSERT INTO run_receipts (run_id, generation, document, digest, key_id, created_at)
         VALUES (?1, 1, ?2, 'sha256:receipt', 'key-1', 1700000007)",
        rusqlite::params![RUN, document],
    )
    .unwrap();
}

fn kinds(ledger: &Ledger) -> Vec<&'static str> {
    ledger.items.iter().map(|i| i.kind).collect()
}

#[test]
fn each_source_maps_to_its_kind() {
    let store = store();
    seed(&store, true);
    let ledger = store.work_ledger(RUN).unwrap();
    assert!(!ledger.partial, "{ledger:?}");
    assert_eq!(
        kinds(&ledger),
        vec![
            "route",
            "step",
            "step",
            "decision",
            "denial",
            "effect",
            "gap",
            "background",
            "receipt",
            "review"
        ]
    );
    let step = &ledger.items[1];
    assert_eq!(step.reference.table, "run_plans");
    assert_eq!(step.reference.key, "space-1:thread-1:s1");
    assert_eq!(step.at, 1_700_000_001_000);
    assert_eq!(
        step.digest.as_deref(),
        Some(sha256(&format!("Step 1 {MARKER}")).as_str())
    );
    let review = ledger.items.iter().find(|i| i.kind == "review").unwrap();
    assert_eq!(review.state, "pass");
    assert_eq!(review.reference.key, format!("{RUN}:1"));
}

#[test]
fn no_receipt_and_no_judge_give_no_review() {
    let store = store();
    assert!(store.work_ledger(RUN).unwrap().items.is_empty());
    seed(&store, false);
    let ledger = store.work_ledger(RUN).unwrap();
    assert!(ledger.items.iter().any(|i| i.kind == "receipt"));
    assert!(!ledger.items.iter().any(|i| i.kind == "review"));
}

#[test]
fn the_ledger_holds_no_free_text() {
    let store = store();
    seed(&store, true);
    let json = store.work_ledger(RUN).unwrap().to_json().unwrap();
    assert!(!json.contains(MARKER), "{json}");
}

#[test]
fn two_builds_over_the_same_rows_are_identical() {
    let store = store();
    seed(&store, true);
    let a = store.work_ledger(RUN).unwrap();
    let b = store.work_ledger(RUN).unwrap();
    assert_eq!(a.to_json().unwrap(), b.to_json().unwrap());
    assert_eq!(a.digest, sha256(&serde_json::to_string(&a.items).unwrap()));
}

#[test]
fn building_the_ledger_writes_nothing() {
    let store = store();
    seed(&store, true);
    let before = store.connection.lock().unwrap().total_changes();
    store.work_ledger(RUN).unwrap();
    assert_eq!(store.connection.lock().unwrap().total_changes(), before);
}

#[test]
fn an_unreadable_source_marks_the_ledger_partial() {
    let store = store();
    seed(&store, true);
    store
        .connection
        .lock()
        .unwrap()
        .execute("DROP TABLE gap_notes", [])
        .unwrap();
    let ledger = store.work_ledger(RUN).unwrap();
    assert!(ledger.partial);
    assert!(ledger.items.iter().any(|i| i.kind == "step"));
    assert!(!ledger.items.iter().any(|i| i.kind == "gap"));
}

#[test]
fn erased_rows_leave_the_ledger() {
    let store = store();
    seed(&store, true);
    {
        let c = store.connection.lock().unwrap();
        crate::app_retention::erase_space_rows(&c, "space-1").unwrap();
    }
    let ledger = store.work_ledger(RUN).unwrap();
    for gone in ["step", "gap", "background"] {
        assert!(
            !ledger.items.iter().any(|i| i.kind == gone),
            "{gone} survived: {ledger:?}"
        );
    }
}

#[test]
fn model_chosen_ids_and_assignees_travel_without_their_text() {
    assert_eq!(plain_id("2"), "2");
    assert_eq!(plain_id("draft-summary_1.a"), "draft-summary_1.a");
    let odd = plain_id("Ask Priya about invoices");
    assert!(
        odd.starts_with("sha256:") && !odd.contains("Priya"),
        "{odd}"
    );
    assert_eq!(assignee_kind("self"), "self");
    assert_eq!(assignee_kind("person:Priya Shah"), "person");
    assert_eq!(assignee_kind("agent:finance-bot"), "agent");
    assert_eq!(assignee_kind("Weird Value"), "other");
}

#[test]
fn an_unreadable_row_is_left_out_and_marks_the_ledger_partial() {
    let store = store();
    seed(&store, true);
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO denials (id, run_id, session_id, caller_user_id, agent_urn, reason,
               subject, deciding_scope, target, change, who, created_at)
             VALUES ('den-2', ?1, 's', 'u', 'a', 'egress', 'x', 'org', 'x', 'x', 'admin',
               'not-a-time')",
            [RUN],
        )
        .unwrap();
    let ledger = store.work_ledger(RUN).unwrap();
    assert!(ledger.partial);
    let denials: Vec<_> = ledger.items.iter().filter(|i| i.kind == "denial").collect();
    assert_eq!(denials.len(), 1, "{denials:?}");
}

#[test]
fn seconds_become_milliseconds() {
    assert_eq!(millis(1_700_000_000), 1_700_000_000_000);
    assert_eq!(millis(1_700_000_000_123), 1_700_000_000_123);
}

#[test]
fn a_model_chosen_call_id_reaches_the_ledger_only_as_a_plain_id() {
    let store = store();
    seed(&store, false);
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO effect_journal (run_id, call_id, tool, adapter, class, state,
               idempotency_key, args_digest, result_digest, detail, created_at, updated_at)
             VALUES (?1, 'Ask Priya about invoices', 'send_email', 'mcp', 'non_idempotent',
               'confirmed', 'k2', 'sha256:a', 'sha256:r', '', 1700000008, 1700000008)",
            [RUN],
        )
        .unwrap();
    let ledger = store.work_ledger(RUN).unwrap();
    let keys: Vec<_> = ledger
        .items
        .iter()
        .filter(|i| i.kind == "effect")
        .map(|i| i.reference.key.clone())
        .collect();
    assert!(keys.contains(&format!("{RUN}:call-1")), "{keys:?}");
    assert!(!keys.iter().any(|k| k.contains("Priya")), "{keys:?}");
}

#[test]
fn an_unreadable_receipt_document_marks_the_ledger_partial() {
    let store = store();
    // Receipts are insert-only: a second generation carries the unreadable document.
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO run_receipts (run_id, generation, document, digest, key_id, created_at)
             VALUES (?1, 1, 'not json', 'sha256:receipt', 'key-1', 1700000007)",
            [RUN],
        )
        .unwrap();
    let ledger = store.work_ledger(RUN).unwrap();
    assert!(ledger.partial);
    assert!(ledger.items.iter().any(|i| i.kind == "receipt"));
}
