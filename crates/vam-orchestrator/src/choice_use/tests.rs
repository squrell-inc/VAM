//! Using a saved choice and the pass for one waiting call, against the real permissions policy.
//! Choices are written by SQL: nothing saves one yet.

use std::sync::Arc;

use prost::Message;
use vam_inference::SessionBudget;
use vam_security::PolicyMode;
use vam_spec::v1::{
    tool_intent_response::Disposition,
    ArtifactRef, Denial, Digest, ExecutionLease,
    PermissionDecision::{self, Allow, Ask as AskRule, Deny},
    ResourceId, TaskOutcome, TaskOutcomeState, ToolIntentRequest, ToolIntentResponse,
};

use super::*;
use crate::security::permissions_mode_tests::{
    call, context, draft_ver, lease, permissions, release_ver, rows, screen_in_own_chat, setup,
    AGENT, MCP_TOOL, RUN, SESSION,
};
use crate::security::{compose_policy, resolve_session_policy, SessionSecurityContext};
use crate::users::LOCAL_USER_ID;
use crate::workflow::PlaybookRunPin;

const WRITE: &str = "builtin:write_file";
const FILE_A: &str = "/mnt/drive9/workspace/a.txt";
const FILE_B: &str = "/mnt/drive9/workspace/b.txt";
const DENIED_BY_CHOICE: &str = "The person chose Always deny for this tool in this workspace. \
                                They can reset it in the agent's Permissions.";
const RELEASED: &str = RELEASED_LOCKED_REASON;

struct World {
    store: SqliteWorkflowStore,
    ctx: SessionSecurityContext,
}

/// A released run in the owner's own chat, of an agent with `rules`.
fn world(rules: &[(&str, PermissionDecision)]) -> World {
    let store = setup(Some(permissions(rules)), release_ver());
    screen_in_own_chat(&store);
    let ctx = context(&store);
    World { store, ctx }
}

fn asking() -> World {
    world(&[(WRITE, AskRule)])
}

/// The session's context with `attached` composed into its policy, as an attached policy is.
fn context_with(store: &SqliteWorkflowStore, attached: &str) -> SessionSecurityContext {
    let resolved = resolve_session_policy(store, SESSION, Some(AGENT)).expect("resolve");
    SessionSecurityContext::new(
        SESSION.to_string(),
        AGENT.to_string(),
        &compose_policy(&resolved.cedar, attached),
        PolicyMode::Enforce,
        1,
        ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
        None,
        Arc::new(SessionBudget::new(None)),
    )
    .expect("context")
    .with_policy_mode(resolved.mode)
}

fn request(lease: ExecutionLease, tool: &str, args: serde_json::Value) -> ToolIntentRequest {
    let arguments = vam_spec::encoding::json_to_proto::<prost_types::Struct>(
        "google.protobuf.Struct",
        &args.to_string(),
    )
    .expect("arguments");
    let builtin = matches!(tool, "write_file" | "read_file");
    ToolIntentRequest {
        lease: Some(lease),
        tool_name: tool.to_string(),
        arguments: Some(arguments),
        arguments_digest: None,
        script_digest: builtin.then(|| Digest {
            algorithm: 1,
            hex_hash: vam_spec::validation::builtin_tool_digest(tool),
        }),
        call_id: String::new(),
    }
}

fn send(w: &World, request: ToolIntentRequest) -> ToolIntentResponse {
    w.ctx.handle_tool_intent_request(&w.store, request)
}

fn write(w: &World, path: &str) -> ToolIntentResponse {
    let args = serde_json::json!({ "path": path, "content": "x" });
    send(w, request(lease(), "write_file", args))
}

/// An MCP call the run journals under `call_id`.
fn create_issue(w: &World, call_id: &str) -> ToolIntentResponse {
    let mut request = request(lease(), MCP_TOOL, serde_json::json!({ "title": "t" }));
    request.call_id = call_id.to_string();
    send(w, request)
}

fn is(response: &ToolIntentResponse, disposition: Disposition) -> bool {
    response.disposition == disposition as i32
}

#[track_caller]
fn assert_runs(response: &ToolIntentResponse) {
    assert!(is(response, Disposition::Authorized), "{response:?}");
    assert!(response.capability_token.is_some());
}

#[track_caller]
fn assert_refused(response: &ToolIntentResponse, text: &str) {
    assert!(is(response, Disposition::Denied), "{response:?}");
    assert_eq!(
        response.error.as_ref().map(|e| e.message.as_str()),
        Some(text),
        "{response:?}"
    );
}

#[track_caller]
fn assert_asks(response: &ToolIntentResponse) -> String {
    assert!(is(response, Disposition::Suspended), "{response:?}");
    response
        .approval_request_id
        .as_ref()
        .expect("approval id")
        .urn
        .clone()
}

fn sql(w: &World, sql: &str, params: impl rusqlite::Params) {
    w.store
        .connection
        .lock()
        .unwrap()
        .execute(sql, params)
        .unwrap();
}

fn text(w: &World, sql: &str, params: impl rusqlite::Params) -> Option<String> {
    w.store
        .connection
        .lock()
        .unwrap()
        .query_row(sql, params, |row| row.get(0))
        .unwrap()
}

fn count(w: &World, sql: &str) -> i64 {
    w.store
        .connection
        .lock()
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

/// The run's own workspace.
fn space(w: &World) -> String {
    text(
        w,
        "SELECT json_extract(spec_json, '$.spaceId') FROM runs WHERE run_id = ?1",
        [RUN],
    )
    .expect("space")
}

/// Saves a choice for the run's workspace, replacing one for the target; returns its id.
fn save(w: &World, target: &str, decision: &str) -> String {
    let space = space(w);
    let n = count(w, "SELECT total_changes()");
    let id = format!("choice-{n}");
    sql(
        w,
        "INSERT OR REPLACE INTO tool_choices \
         (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
         VALUES (?1, ?2, '', ?3, ?4, 0, 'a')",
        params![id, space, target, decision],
    );
    id
}

fn reset(w: &World, id: &str) {
    w.store
        .reset_saved_choice(LOCAL_USER_ID, AGENT, id)
        .expect("reset");
}

fn run_again(w: &World) {
    sql(
        w,
        "UPDATE attempts SET state = ?1",
        [crate::error::AttemptState::Running.as_str()],
    );
}

/// Publishes the parked card and lets the run carry on.
fn publish(w: &World, request_id: &str) {
    let checkpoint = ArtifactRef {
        artifact_id: Some(ResourceId {
            urn: "urn:vam:artifact:local.vam.dev/acme/checkpoint".to_string(),
        }),
        digest: Some(Digest {
            algorithm: 1,
            hex_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                .to_string(),
        }),
        media_type: "application/octet-stream".to_string(),
        size_bytes: 0,
        uri: "memory://checkpoint".to_string(),
    };
    w.store
        .record_outcome(&TaskOutcome {
            lease: Some(lease()),
            state: TaskOutcomeState::Suspended as i32,
            output: None,
            output_artifacts: Vec::new(),
            continuation: Some(checkpoint.clone()),
            evidence: None,
            observed_usage: None,
            error: None,
        })
        .expect("suspended");
    let key = crate::security::lease_attempt_key(Some(&lease())).expect("key");
    let id = ResourceId {
        urn: request_id.to_string(),
    };
    w.store
        .create_approval(&key, &id, &checkpoint, 1)
        .expect("approval");
    run_again(w);
}

/// The call asks, and its card is published; returns the request id.
#[track_caller]
fn card(w: &World, response: &ToolIntentResponse) -> String {
    let id = assert_asks(response);
    publish(w, &id);
    id
}

/// Allow once.
fn approve(w: &World, request_id: &str) {
    let n = count(w, "SELECT total_changes()");
    w.store
        .decide_approval(
            &ResourceId {
                urn: request_id.to_string(),
            },
            &ResourceId {
                urn: format!("urn:vam:token:local.vam.dev/acme/t{n}"),
            },
            "APPROVED",
            "reviewer",
            LOCAL_USER_ID,
            None,
            None,
            None,
            None,
        )
        .expect("approve");
}

/// A card's `lockedReason`, published or not.
fn card_reason(w: &World, request_id: &str) -> String {
    text(
        w,
        "SELECT locked_reason FROM approvals WHERE request_id = ?1 \
         UNION ALL SELECT locked_reason FROM hitl_pending WHERE request_id = ?1 LIMIT 1",
        [request_id],
    )
    .expect("reason")
}

/// `pass_over` of every grant row, `None` for a session grant.
fn grants(w: &World) -> Vec<Option<String>> {
    let connection = w.store.connection.lock().unwrap();
    let mut statement = connection
        .prepare("SELECT pass_over FROM hitl_grants ORDER BY session_id, args_digest")
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// How the last call of the run was recorded.
fn last_record(w: &World) -> (String, String, bool) {
    let row = rows(&w.store).pop().expect("a decision row");
    (row.disposition, row.decided_by, row.via_grant)
}

fn recorded(disposition: &str, by: &str, via_grant: bool) -> (String, String, bool) {
    (disposition.to_string(), by.to_string(), via_grant)
}

#[test]
fn a_saved_allow_runs_the_call_with_no_card() {
    let w = asking();
    save(&w, WRITE, "allow");
    assert_runs(&write(&w, FILE_A));
    assert_eq!(count(&w, "SELECT COUNT(*) FROM hitl_pending"), 0);
    assert_eq!(
        last_record(&w),
        recorded("allowed", "saved_choice", false),
        "not shown as approved by the person"
    );
    // No pass and no grant is left behind, so a reset counts at once.
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
}

#[test]
fn a_saved_allow_still_meets_the_safety_checks() {
    // The file path limit.
    let w = asking();
    save(&w, WRITE, "allow");
    let outside = write(&w, "/etc/passwd");
    assert!(is(&outside, Disposition::Denied), "{outside:?}");
    assert_eq!(last_record(&w).1, "path_limb");

    // A playbook guard, which only ever refuses.
    let w = asking();
    w.store
        .init_playbook_run(
            RUN,
            &PlaybookRunPin {
                urn: "urn:vam:playbook:local.vam.dev/acme/guards".to_string(),
                version: "1.0.0".to_string(),
                digest: "d".repeat(64),
            },
            &vam_spec::v1::PlaybookSpec {
                steps: vec![vam_spec::v1::PlaybookStep {
                    id: "query".to_string(),
                    instruction: "query".to_string(),
                    ..Default::default()
                }],
                guards: vec![vam_spec::v1::PlaybookGuard {
                    tools: vec!["write_file".to_string()],
                    allowed_when: vec!["query:done".to_string()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .expect("playbook");
    let w = World {
        ctx: context(&w.store),
        store: w.store,
    };
    let blocked = "blocked until step `query` is `done`";
    save(&w, WRITE, "allow");
    assert_refused(&write(&w, FILE_A), blocked);
    assert_eq!(last_record(&w).1, "playbook_guard");
    // The guard is also what a saved deny is recorded as.
    save(&w, WRITE, "deny");
    assert_refused(&write(&w, FILE_A), blocked);
    assert_eq!(last_record(&w).1, "playbook_guard");

    // A call that may already have taken effect is confirmed by the person each time.
    let w = world(&[]);
    let target = "mcp:mcp.atlassian.com/create_issue";
    save(&w, target, "allow");
    assert_runs(&create_issue(&w, "c1"));
    w.store.effect_mark_sent(RUN, "c1", 1).expect("sent");
    w.store.effect_mark_unknown(RUN, "c1").expect("unknown");
    let asked = card(&w, &create_issue(&w, "c2"));
    assert_eq!(
        last_record(&w),
        recorded("asked", "gate", false),
        "the gate decided this one, not the choice"
    );
    // Its Allow once lets that call through the gate once, and no other.
    approve(&w, &asked);
    assert_eq!(grants(&w).len(), 1);
    assert!(grants(&w)[0].is_some(), "single use under a saved allow");
    assert_runs(&create_issue(&w, "c2"));
    assert_asks(&create_issue(&w, "c3"));
}

#[test]
fn a_pass_answers_the_memory_gate_of_the_same_call() {
    let w = world(&[("builtin:remember", AskRule)]);
    let target = text(
        &w,
        "SELECT target FROM session_tool_targets WHERE session_id = ?1 AND tool_name = 'remember'",
        [SESSION],
    )
    .expect("target");
    save(&w, &target, "allow");
    w.store
        .append_outbox_event(RUN, crate::host_tools::EVENT_VENDOR_TEXT_FLAGGED, "{}")
        .unwrap();
    let asked = card(&w, &call(&w.ctx, &w.store, "remember"));
    approve(&w, &asked);
    assert!(grants(&w)[0].is_some());
    assert_runs(&call(&w.ctx, &w.store, "remember"));
    assert_asks(&call(&w.ctx, &w.store, "remember"));
}

#[test]
fn saved_deny_beats_an_earlier_allow_once() {
    let w = asking();
    let asked = card(&w, &write(&w, FILE_A));
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![None], "no choice: today's session grant");
    assert_runs(&write(&w, FILE_A));
    assert_runs(&write(&w, FILE_A));

    save(&w, WRITE, "deny");
    let refused = write(&w, FILE_A);
    assert_refused(&refused, DENIED_BY_CHOICE);
    let details = &refused.error.as_ref().unwrap().details;
    let denial = Denial::decode(details[0].value.as_slice()).expect("a typed denial");
    assert_eq!(denial.text, DENIED_BY_CHOICE);
    assert!(denial.fix.is_none());
    assert_eq!(last_record(&w), recorded("denied", "saved_choice", false));
}

#[test]
fn saved_deny_pauses_too() {
    let w = asking();
    save(&w, WRITE, "deny");
    w.store
        .append_outbox_event(RUN, crate::host_tools::EVENT_VENDOR_TEXT_FLAGGED, "{}")
        .unwrap();
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(
        card_reason(&w, &asked),
        "suspicious text in this chat: asks every time, a new chat starts clean"
    );
}

#[test]
fn agent_allow_rule_ignores_a_saved_deny() {
    let w = world(&[(WRITE, Allow)]);
    save(&w, WRITE, "deny");
    assert_runs(&write(&w, FILE_A));

    let w = world(&[(WRITE, Deny)]);
    save(&w, WRITE, "allow");
    let denied = write(&w, FILE_A);
    assert!(is(&denied, Disposition::Denied), "{denied:?}");
    assert_eq!(last_record(&w), recorded("denied", "cedar_rule", false));
}

#[test]
fn attached_policy_ask_beats_a_saved_allow() {
    let attached = |rule: &str| {
        format!(
            "forbid (principal, action == Action::\"ExecuteTool\", resource == Tool::\"write_file\") \
             when {{ resource.agent_rule == \"{rule}\" }} \
             unless {{ context has hitl_approved && context.hitl_approved == true }};"
        )
    };
    // `ask`: passes the what-if, and is seen among the policies that asked.
    // `allow`: not among them, and only the what-if sees that it would still ask.
    // Both ways a saved allow, and a saved deny, give way to the card.
    for rule in ["ask", "allow"] {
        for decision in ["allow", "deny"] {
            let w = asking();
            let w = World {
                ctx: context_with(&w.store, &attached(rule)),
                store: w.store,
            };
            save(&w, WRITE, decision);
            let response = write(&w, FILE_A);
            assert!(
                is(&response, Disposition::Suspended),
                "{rule} {decision}: {response:?}"
            );
            let asked = assert_asks(&response);
            let reason = card_reason(&w, &asked);
            // With the agent's rule at `ask`, a policy on `allow` changes no card today.
            assert_eq!(reason, "an attached policy asks every time", "{rule}");
        }
    }

    // A policy that asks although the agent's own rule allows.
    let w = world(&[(WRITE, Allow)]);
    let w = World {
        ctx: context_with(&w.store, &attached("allow")),
        store: w.store,
    };
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(
        card_reason(&w, &asked),
        "an attached policy asks every time"
    );
}

#[test]
fn legacy_policy_is_once_only() {
    let store = setup(None, release_ver());
    screen_in_own_chat(&store);
    // The ask of an old-format `hitlPolicy` for `write_file`.
    let monitored = crate::security::derive_hitl_overlay(AGENT, &["write_file".to_string()]);
    let w = World {
        ctx: context_with(&store, &monitored),
        store,
    };
    for decision in ["allow", "deny"] {
        run_again(&w);
        save(&w, WRITE, decision);
        let asked = assert_asks(&write(&w, FILE_A));
        assert_eq!(card_reason(&w, &asked), "legacy policy");
    }
}

#[test]
fn page_button_ignores_saved_choices() {
    for decision in ["allow", "deny"] {
        let w = asking();
        save(&w, WRITE, decision);
        let mut button = lease();
        button.step_id = OUTSIDE_ACTION_STEP.to_string();
        w.store.issue_lease(&button).expect("lease");
        let args = serde_json::json!({ "path": FILE_A, "content": "x" });
        let asked = assert_asks(&send(&w, request(button, "write_file", args)));
        assert_eq!(card_reason(&w, &asked), "a page button asks every time");
    }
}

#[test]
fn card_refresh_ignores_saved_choices() {
    for decision in ["allow", "deny"] {
        let w = asking();
        save(&w, WRITE, decision);
        sql(
            &w,
            "UPDATE runs SET source = ?1 WHERE run_id = ?2",
            params![format!("{}x", crate::card_refresh::SOURCE_PREFIX), RUN],
        );
        let asked = assert_asks(&write(&w, FILE_A));
        assert_eq!(card_reason(&w, &asked), "a card refresh asks every time");
    }
}

#[test]
fn draft_run_ignores_saved_choices() {
    let store = setup(Some(permissions(&[(WRITE, AskRule)])), draft_ver());
    screen_in_own_chat(&store);
    let ctx = context(&store);
    let w = World { store, ctx };

    save(&w, WRITE, "allow");
    let asked = card(&w, &write(&w, FILE_A));
    assert_eq!(
        card_reason(&w, &asked),
        "",
        "the owner's draft run offers Always"
    );
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![None], "a session grant, as before");

    // The saved deny is not read either: the earlier Allow once still counts, and another call
    // gets a card.
    save(&w, WRITE, "deny");
    assert_runs(&write(&w, FILE_A));
    let asked = card(&w, &write(&w, FILE_B));

    // Always on a draft run writes the draft, not a choice.
    let choices = count(&w, "SELECT COUNT(*) FROM tool_choices");
    let approval = w.store.get_approval(&asked).expect("approval");
    let plan = w
        .store
        .plan_remember(&approval, LOCAL_USER_ID, vam_security::ScopeRule::Allow)
        .expect("plan");
    w.store.save_remembered_rule(&plan).expect("rule");
    approve(&w, &asked);
    assert_eq!(count(&w, "SELECT COUNT(*) FROM tool_choices"), choices);
    assert_eq!(grants(&w), vec![None, None]);
}

#[test]
fn reset_counts_in_a_run_that_is_going() {
    let w = asking();
    let id = save(&w, WRITE, "allow");
    assert_runs(&write(&w, FILE_A));
    reset(&w, &id);
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), RELEASED, "a plain ask, unchanged");
}

#[test]
fn an_unreadable_choice_asks_despite_an_earlier_allow_once() {
    let w = asking();
    let asked = card(&w, &write(&w, FILE_A));
    approve(&w, &asked);
    assert_runs(&write(&w, FILE_A));

    sql(&w, "PRAGMA ignore_check_constraints = ON", []);
    save(&w, WRITE, "maybe");
    let asked = card(&w, &write(&w, FILE_A));
    // The answer to that card still counts, once.
    approve(&w, &asked);
    assert_runs(&write(&w, FILE_A));
    assert_asks(&write(&w, FILE_A));
}

#[test]
fn a_workspace_that_is_not_the_agents_own_holds_no_choice() {
    let w = asking();
    save(&w, WRITE, "allow");
    sql(
        &w,
        "UPDATE spaces SET agent_urn = 'urn:vam:agent:local.vam.dev/acme/other'",
        [],
    );
    let asked = card(&w, &write(&w, FILE_A));
    assert_eq!(
        card_reason(&w, &asked),
        "could not check whose words are in this chat: asks every time"
    );
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![None]);
}

#[test]
fn allow_once_on_an_open_card_after_always_deny_runs_once() {
    let w = asking();
    let asked = card(&w, &write(&w, FILE_A));
    let deny = save(&w, WRITE, "deny");
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![Some(deny)]);

    assert_runs(&write(&w, FILE_A));
    assert_eq!(
        last_record(&w),
        recorded("allowed", "cedar_rule", true),
        "the person's own answer, not the saved choice"
    );
    assert_refused(&write(&w, FILE_A), DENIED_BY_CHOICE);
}

#[test]
fn allow_once_under_a_saved_allow_is_used_once() {
    let w = asking();
    let asked = card(&w, &write(&w, FILE_A));
    let allow = save(&w, WRITE, "allow");
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![Some(allow.clone())]);

    assert_runs(&write(&w, FILE_A));
    assert_eq!(last_record(&w), recorded("allowed", "cedar_rule", true));
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
    reset(&w, &allow);
    assert_asks(&write(&w, FILE_A));
}

#[test]
fn a_newer_always_deny_revokes_an_unused_pass() {
    // Replaced: the newer choice has a new id.
    let w = asking();
    let asked = card(&w, &write(&w, FILE_A));
    save(&w, WRITE, "deny");
    approve(&w, &asked);
    save(&w, WRITE, "deny");
    assert_refused(&write(&w, FILE_A), DENIED_BY_CHOICE);

    // Kept: the press that keeps it takes the passes made over it.
    let w = asking();
    let asked = card(&w, &write(&w, FILE_A));
    let deny = save(&w, WRITE, "deny");
    approve(&w, &asked);
    revoke_passes(&w.store.connection.lock().unwrap(), &deny).expect("revoke");
    assert_refused(&write(&w, FILE_A), DENIED_BY_CHOICE);
}

#[test]
fn other_open_card_still_needs_its_answer() {
    let w = asking();
    let first = card(&w, &write(&w, FILE_A));
    let second = card(&w, &write(&w, FILE_B));
    save(&w, WRITE, "deny");
    let undecided = "SELECT COUNT(*) FROM approvals WHERE decision IS NULL";
    assert_eq!(count(&w, undecided), 2);

    approve(&w, &second);
    assert_refused(&write(&w, FILE_A), DENIED_BY_CHOICE);
    assert_runs(&write(&w, FILE_B));
    assert_refused(&write(&w, FILE_B), DENIED_BY_CHOICE);
    assert!(w.store.get_approval(&first).unwrap().decision.is_none());
}

#[test]
fn one_pass_survives_a_resume_and_is_used_once() {
    let w = asking();
    let asked = card(&w, &write(&w, FILE_A));
    let allow = save(&w, WRITE, "allow");
    approve(&w, &asked);
    let digest = w.store.get_approval(&asked).unwrap().args_digest;

    w.store
        .copy_session_hitl_grants(SESSION, "sess-resumed")
        .expect("copy");
    assert!(w.store.take_pass(SESSION, "write_file", &digest).is_none());
    // A pass is no session grant, and no second session gets it.
    assert!(!w
        .store
        .has_hitl_grant("sess-resumed", "write_file", &digest));
    w.store
        .copy_session_hitl_grants("sess-resumed", "sess-third")
        .expect("copy");
    assert!(w
        .store
        .take_pass("sess-resumed", "write_file", &digest)
        .is_none());

    // Parallel calls: one gets it.
    let taken: Vec<String> = std::thread::scope(|scope| {
        let takers: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| w.store.take_pass("sess-third", "write_file", &digest)))
            .collect();
        takers
            .into_iter()
            .filter_map(|taker| taker.join().expect("taker"))
            .collect()
    });
    assert_eq!(taken, vec![allow]);
}

#[test]
fn a_moved_pass_makes_the_same_grant_single_use() {
    let w = asking();
    sql(
        &w,
        "INSERT INTO hitl_grants (session_id, tool_name, args_digest, pass_over) \
         VALUES ('from', 't', 'd', 'c'), ('to', 't', 'd', NULL)",
        [],
    );
    w.store
        .copy_session_hitl_grants("from", "to")
        .expect("copy");
    assert!(!w.store.has_hitl_grant("to", "t", "d"));
    assert_eq!(w.store.take_pass("to", "t", "d").as_deref(), Some("c"));
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
}

/// The session also has `ask_user`, `propose_change` and `run_step`.
fn with_each_time_tools(rules: &[(&str, PermissionDecision)]) -> World {
    let store = setup(Some(permissions(rules)), release_ver());
    screen_in_own_chat(&store);
    let mut catalog = store.get_tool_catalog(SESSION).expect("catalog");
    for name in ["ask_user", "propose_change", "run_step"] {
        catalog.retain(|entry| entry.tool_name != name);
        catalog.push(ToolCatalogEntry {
            tool_name: name.to_string(),
            command: "builtin".to_string(),
            entrypoint: name.to_string(),
            digest: String::new(),
            side_effect: 2,
            skill_name: String::new(),
            approval_required: false,
        });
    }
    store
        .record_tool_catalog(SESSION, &catalog)
        .expect("record");
    crate::session_targets::assemble_session_targets(&store, SESSION, &catalog, &[])
        .expect("assemble");
    let ctx = context(&store);
    World { store, ctx }
}

#[test]
fn a_tool_that_asks_each_time_says_so_and_ignores_a_choice() {
    for (tool, reason) in [
        ("ask_user", "a question is asked each time"),
        ("propose_change", "a proposed change is decided each time"),
    ] {
        let target = format!("builtin:{tool}");
        let w = with_each_time_tools(&[(&target, AskRule)]);
        save(&w, &target, "allow");
        let asked = assert_asks(&call(&w.ctx, &w.store, tool));
        assert_eq!(card_reason(&w, &asked), reason);
    }
}

#[test]
fn allow_once_of_run_step_stays_a_session_grant() {
    let w = with_each_time_tools(&[("builtin:run_step", AskRule)]);
    let asked = card(&w, &call(&w.ctx, &w.store, "run_step"));
    save(&w, "builtin:run_step", "allow");
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![None]);
}

#[test]
fn a_skills_demand_ignores_a_saved_allow() {
    // The agent's rule asks too, so only the skill's own demand makes the ask not plain.
    for rule in [AskRule, Allow] {
        let w = world(&[("skill:jira/jira_create_issue", rule)]);
        save(&w, "skill:jira/jira_create_issue", "allow");
        let asked = assert_asks(&call(&w.ctx, &w.store, "jira_create_issue"));
        let reason = card_reason(&w, &asked);
        assert!(reason.contains("skill jira"), "{reason}");
    }
}
