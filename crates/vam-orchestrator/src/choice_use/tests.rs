//! Offering "Always", using a saved choice and the pass for one waiting call, against the real
//! permissions policy. Choices are written by SQL here; the presses that save them, and the passes
//! made after a press, are tested with the decide path.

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

pub(crate) const WRITE: &str = "builtin:write_file";
pub(crate) const FILE_A: &str = "/mnt/drive9/workspace/a.txt";
pub(crate) const FILE_B: &str = "/mnt/drive9/workspace/b.txt";
pub(crate) const DENIED_BY_CHOICE: &str =
    "The person chose Always deny for this tool in this workspace. \
                                They can reset it in the agent's Permissions.";
const RELEASED: &str = RELEASED_LOCKED_REASON;

pub(crate) struct World {
    pub(crate) store: Arc<SqliteWorkflowStore>,
    pub(crate) ctx: SessionSecurityContext,
}

/// A released run in the owner's own chat, of an agent with `rules`.
pub(crate) fn world(rules: &[(&str, PermissionDecision)]) -> World {
    let store = setup(Some(permissions(rules)), release_ver());
    screen_in_own_chat(&store);
    let ctx = context(&store);
    World {
        store: Arc::new(store),
        ctx,
    }
}

pub(crate) fn asking() -> World {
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

pub(crate) fn write(w: &World, path: &str) -> ToolIntentResponse {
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
pub(crate) fn assert_runs(response: &ToolIntentResponse) {
    assert!(is(response, Disposition::Authorized), "{response:?}");
    assert!(response.capability_token.is_some());
}

#[track_caller]
pub(crate) fn assert_refused(response: &ToolIntentResponse, text: &str) {
    assert!(is(response, Disposition::Denied), "{response:?}");
    assert_eq!(
        response.error.as_ref().map(|e| e.message.as_str()),
        Some(text),
        "{response:?}"
    );
}

#[track_caller]
pub(crate) fn assert_asks(response: &ToolIntentResponse) -> String {
    assert!(is(response, Disposition::Suspended), "{response:?}");
    response
        .approval_request_id
        .as_ref()
        .expect("approval id")
        .urn
        .clone()
}

pub(crate) fn sql(w: &World, sql: &str, params: impl rusqlite::Params) {
    w.store
        .connection
        .lock()
        .unwrap()
        .execute(sql, params)
        .unwrap();
}

pub(crate) fn text(w: &World, sql: &str, params: impl rusqlite::Params) -> Option<String> {
    w.store
        .connection
        .lock()
        .unwrap()
        .query_row(sql, params, |row| row.get(0))
        .unwrap()
}

pub(crate) fn count(w: &World, sql: &str) -> i64 {
    w.store
        .connection
        .lock()
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

/// The run's own workspace.
pub(crate) fn space(w: &World) -> String {
    text(
        w,
        "SELECT json_extract(spec_json, '$.spaceId') FROM runs WHERE run_id = ?1",
        [RUN],
    )
    .expect("space")
}

/// Saves a choice for the run's workspace, replacing one for the target; returns its id.
pub(crate) fn save(w: &World, target: &str, decision: &str) -> String {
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

pub(crate) fn reset(w: &World, id: &str) {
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
pub(crate) fn publish(w: &World, request_id: &str) {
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
pub(crate) fn card(w: &World, response: &ToolIntentResponse) -> String {
    let id = assert_asks(response);
    publish(w, &id);
    id
}

/// Allow once.
pub(crate) fn approve(w: &World, request_id: &str) {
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

/// A card's `lockedReason`, published or not. A card offers "Always" exactly when it has none.
#[track_caller]
pub(crate) fn card_reason(w: &World, request_id: &str) -> String {
    let (offered, reason): (bool, String) = w
        .store
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT always_offered, locked_reason FROM approvals WHERE request_id = ?1 \
             UNION ALL SELECT always_offered, locked_reason FROM hitl_pending \
             WHERE request_id = ?1 LIMIT 1",
            [request_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("card");
    assert_eq!(offered, reason.is_empty(), "offered {offered}: {reason:?}");
    reason
}

/// `pass_over` of every grant row, `None` for a session grant.
pub(crate) fn grants(w: &World) -> Vec<Option<String>> {
    let connection = w.store.connection.lock().unwrap();
    let mut statement = connection
        .prepare("SELECT pass_over FROM hitl_grants ORDER BY session_id, args_digest")
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// How the last call of the run was recorded.
pub(crate) fn last_record(w: &World) -> (String, String, bool) {
    let row = rows(&w.store).pop().expect("a decision row");
    (row.disposition, row.decided_by, row.via_grant)
}

pub(crate) fn recorded(disposition: &str, by: &str, via_grant: bool) -> (String, String, bool) {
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
fn saved_allow_still_meets_the_safety_checks() {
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
fn words_from_a_shared_app_ask_past_a_saved_allow() {
    let w = asking();
    save(&w, WRITE, "allow");
    assert_runs(&write(&w, FILE_A));
    crate::whose_words::pause_for_outside_words(
        &w.store,
        SESSION,
        crate::whose_words::Cause::AppWords(None),
    )
    .unwrap();
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(
        card_reason(&w, &asked),
        "this chat holds words from a shared app: asks every time, a new chat starts clean"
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

/// An attached policy that asks for `write_file` where the agent's rule is `rule`.
fn attached(rule: &str) -> String {
    format!(
        "forbid (principal, action == Action::\"ExecuteTool\", resource == Tool::\"write_file\") \
         when {{ resource.agent_rule == \"{rule}\" }} \
         unless {{ context has hitl_approved && context.hitl_approved == true }};"
    )
}

#[test]
fn attached_policy_ask_beats_a_saved_allow() {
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
        store: Arc::new(store),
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

/// The owner's own draft run in their own chat, of an agent with `rules`.
fn draft_world(rules: &[(&str, PermissionDecision)]) -> World {
    let store = setup(Some(permissions(rules)), draft_ver());
    screen_in_own_chat(&store);
    let ctx = context(&store);
    World {
        store: Arc::new(store),
        ctx,
    }
}

#[test]
fn draft_run_ignores_saved_choices() {
    let w = draft_world(&[(WRITE, AskRule)]);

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

    // Paused, a saved deny still does not stand between an earlier Allow once and its call.
    let w = draft_world(&[(WRITE, AskRule)]);
    let asked = card(&w, &write(&w, FILE_A));
    approve(&w, &asked);
    save(&w, WRITE, "deny");
    flag(&w);
    assert_runs(&write(&w, FILE_A));
}

#[test]
fn reset_counts_in_a_run_that_is_going() {
    let w = asking();
    let id = save(&w, WRITE, "allow");
    assert_runs(&write(&w, FILE_A));
    reset(&w, &id);
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(
        card_reason(&w, &asked),
        "",
        "a plain ask, which offers Always"
    );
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
            brings_outside_words: false,
        });
    }
    store
        .record_tool_catalog(SESSION, &catalog)
        .expect("record");
    crate::session_targets::assemble_session_targets(&store, SESSION, &catalog, &[])
        .expect("assemble");
    let ctx = context(&store);
    World {
        store: Arc::new(store),
        ctx,
    }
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

const RUN_STEP: &str = "builtin:run_step";

/// `run_step` asks. Its bound step `send` takes an argument from an earlier step's output, so the
/// arguments are asked about too.
fn bound_step() -> World {
    let rules = permissions(&[(RUN_STEP, AskRule), ("builtin:echo", Allow)]);
    let store = setup(Some(rules), release_ver());
    screen_in_own_chat(&store);
    let mut catalog = store.get_tool_catalog(SESSION).expect("catalog");
    for name in ["run_step", "echo"] {
        catalog.retain(|entry| entry.tool_name != name);
        catalog.push(ToolCatalogEntry {
            tool_name: name.to_string(),
            command: "builtin".to_string(),
            entrypoint: name.to_string(),
            digest: String::new(),
            side_effect: 2,
            skill_name: String::new(),
            approval_required: false,
            brings_outside_words: false,
        });
    }
    store
        .record_tool_catalog(SESSION, &catalog)
        .expect("record");
    crate::session_targets::assemble_session_targets(&store, SESSION, &catalog, &[])
        .expect("assemble");
    // Both run on the host; `echo` needs a builtin's target first, to have a rule.
    for entry in &mut catalog {
        if ["run_step", "echo"].contains(&entry.tool_name.as_str()) {
            entry.command = "host".to_string();
        }
    }
    store
        .record_tool_catalog(SESSION, &catalog)
        .expect("record");
    let step = |id: &str| vam_spec::v1::PlaybookStep {
        id: id.to_string(),
        instruction: id.to_string(),
        ..Default::default()
    };
    let mut send = step("send");
    send.mode = vam_spec::v1::StepMode::Bound as i32;
    send.after = vec!["look".to_string()];
    send.binding = Some(vam_spec::v1::StepBinding {
        tool_name: "echo".to_string(),
        arguments: crate::playbook_activation::json_to_struct(
            &serde_json::json!({ "id": "{{steps.look.output.id}}" }),
        ),
    });
    store
        .init_playbook_run(
            RUN,
            &PlaybookRunPin {
                urn: "urn:vam:playbook:local.vam.dev/acme/bound".to_string(),
                version: "1.0.0".to_string(),
                digest: "d".repeat(64),
            },
            &vam_spec::v1::PlaybookSpec {
                steps: vec![step("look"), send],
                ..Default::default()
            },
        )
        .expect("playbook");
    store
        .complete_playbook_step(
            RUN,
            "look",
            &crate::workflow::PlaybookStepCompletion {
                outcome: "done".to_string(),
                output_json: Some(r#"{"id":"M7"}"#.to_string()),
                agent_summary: None,
            },
        )
        .expect("look");
    let ctx = context(&store);
    World {
        store: Arc::new(store),
        ctx,
    }
}

/// The model's own call: the step alone.
fn by_id() -> serde_json::Value {
    serde_json::json!({ "step_id": "send" })
}

/// The call that the arguments card resumes with.
fn resolved() -> serde_json::Value {
    serde_json::json!({ "step_id": "send", "arguments": { "id": "M7" } })
}

fn step_intent(w: &World, args: serde_json::Value) -> ToolIntentResponse {
    send(w, request(lease(), "run_step", args))
}

/// Runs an authorized `run_step`; `Err` is what the host refused it with.
async fn execute(
    w: &World,
    intent: &ToolIntentResponse,
    args: serde_json::Value,
) -> Result<(), String> {
    assert_runs(intent);
    let registry = crate::host_tools::HostToolRegistry::with_test_adapters();
    let response = w
        .ctx
        .handle_execute_host_tool(
            &w.store,
            None,
            &registry,
            &std::env::temp_dir(),
            vam_spec::v1::ExecuteHostToolRequest {
                lease: Some(lease()),
                tool_name: "run_step".to_string(),
                arguments: crate::playbook_activation::json_to_struct(&args),
                capability_token: intent.capability_token.clone(),
                call_id: String::new(),
            },
        )
        .await;
    match response.error {
        Some(error) => Err(error.message),
        None => match response.text_result.strip_prefix("tool_error:") {
            Some(refused) => Err(refused.trim().to_string()),
            None => {
                assert!(
                    response.text_result.contains("M7"),
                    "{}",
                    response.text_result
                );
                Ok(())
            }
        },
    }
}

/// Puts the step back, so that only the person's answers decide whether it runs again.
fn step_again(w: &World) {
    sql(
        w,
        "UPDATE run_playbook_steps SET state = 'available' WHERE step_id = 'send'",
        [],
    );
}

/// Allow once on the policy's card, then on the arguments' card.
fn approve_both_cards(w: &World) {
    for _ in 0..2 {
        let asked = card(w, &step_intent(w, by_id()));
        approve(w, &asked);
    }
}

const NEEDS_APPROVAL: &str = "needs the user's approval of its arguments";

#[tokio::test]
async fn allow_once_of_a_bound_step_after_always_deny_runs_once() {
    let w = bound_step();
    let asked = card(&w, &step_intent(&w, by_id()));
    let deny = save(&w, RUN_STEP, "deny");
    approve(&w, &asked);
    // The pass answers the call, not the arguments: they get their own card.
    let asked = card(&w, &step_intent(&w, by_id()));
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![Some(deny.clone())]);

    let intent = step_intent(&w, resolved());
    assert_runs(&intent);
    assert_eq!(grants(&w).len(), 1, "looked at, used where the step runs");
    execute(&w, &intent, resolved()).await.expect("runs");
    assert_eq!(grants(&w), Vec::<Option<String>>::new());

    step_again(&w);
    assert_refused(&step_intent(&w, by_id()), DENIED_BY_CHOICE);
    assert_refused(&step_intent(&w, resolved()), DENIED_BY_CHOICE);
    reset(&w, &deny);
    assert_asks(&step_intent(&w, resolved()));
}

#[tokio::test]
async fn a_bound_steps_pass_is_used_once_and_a_reset_leaves_nothing() {
    let w = bound_step();
    let allow = save(&w, RUN_STEP, "allow");
    // The saved allow answers the policy's ask; the arguments are still asked about.
    let asked = card(&w, &step_intent(&w, by_id()));
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![Some(allow.clone())]);

    let first = step_intent(&w, resolved());
    let second = step_intent(&w, resolved());
    execute(&w, &first, resolved()).await.expect("runs");
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
    step_again(&w);
    let refused = execute(&w, &second, resolved()).await.unwrap_err();
    assert!(refused.contains(NEEDS_APPROVAL), "{refused}");

    reset(&w, &allow);
    assert_asks(&step_intent(&w, resolved()));
}

#[tokio::test]
async fn an_always_deny_between_intent_and_execute_stops_the_bound_step() {
    // Over a pass made before the deny, and over a session grant.
    for choice in [Some("allow"), None] {
        let w = bound_step();
        match choice {
            Some(choice) => {
                save(&w, RUN_STEP, choice);
                let asked = card(&w, &step_intent(&w, by_id()));
                approve(&w, &asked);
            }
            None => approve_both_cards(&w),
        }
        let intent = step_intent(&w, resolved());
        assert_runs(&intent);
        save(&w, RUN_STEP, "deny");
        let refused = execute(&w, &intent, resolved()).await.unwrap_err();
        assert_eq!(refused, DENIED_BY_CHOICE, "{choice:?}");
    }
}

#[tokio::test]
async fn a_later_always_deny_leaves_no_bound_step_pass() {
    let w = bound_step();
    save(&w, RUN_STEP, "allow");
    let asked = card(&w, &step_intent(&w, by_id()));
    approve(&w, &asked);
    let deny = save(&w, RUN_STEP, "deny");
    assert_refused(&step_intent(&w, resolved()), DENIED_BY_CHOICE);
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
    reset(&w, &deny);
    assert_asks(&step_intent(&w, resolved()));
}

#[tokio::test]
async fn without_a_choice_a_bound_steps_allow_once_stays() {
    let w = bound_step();
    approve_both_cards(&w);
    assert_eq!(grants(&w), vec![None, None]);
    for _ in 0..2 {
        let intent = step_intent(&w, by_id());
        execute(&w, &intent, by_id()).await.expect("runs");
        step_again(&w);
    }
}

#[tokio::test]
async fn an_older_bound_step_approval_does_not_answer_past_a_saved_deny() {
    let w = bound_step();
    approve_both_cards(&w);
    save(&w, RUN_STEP, "deny");
    assert_refused(&step_intent(&w, by_id()), DENIED_BY_CHOICE);
    assert_refused(&step_intent(&w, resolved()), DENIED_BY_CHOICE);

    // Paused, both are asked again, the arguments too, and each answer counts.
    w.store
        .append_outbox_event(RUN, crate::host_tools::EVENT_VENDOR_TEXT_FLAGGED, "{}")
        .unwrap();
    let asked = card(&w, &step_intent(&w, by_id()));
    approve(&w, &asked);
    let asked = card(&w, &step_intent(&w, by_id()));
    approve(&w, &asked);
    let intent = step_intent(&w, resolved());
    execute(&w, &intent, resolved()).await.expect("runs");
    step_again(&w);
    assert_asks(&step_intent(&w, resolved()));
}

/// An ordinary "Allow once" of `write(FILE_A)`, given while no choice existed.
fn allowed_once_earlier() -> World {
    let w = asking();
    let asked = card(&w, &write(&w, FILE_A));
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![None]);
    w
}

pub(crate) fn flag(w: &World) {
    w.store
        .append_outbox_event(RUN, crate::host_tools::EVENT_VENDOR_TEXT_FLAGGED, "{}")
        .unwrap();
}

fn unknown_source(w: &World) {
    sql(w, "UPDATE runs SET source = 'who knows'", []);
}

fn unknown_main_workspace(w: &World) {
    sql(w, "UPDATE spaces SET hidden_for_job = 'no such job'", []);
}

/// Makes choices not count for the run.
type Pause = fn(&World);

#[test]
fn an_older_allow_once_does_not_answer_past_a_deny_where_choices_are_not_used() {
    let paused: [(&str, Pause); 3] = [
        ("flagged text", flag),
        ("unknown source", unknown_source),
        ("unknown main workspace", unknown_main_workspace),
    ];
    for (why, pause) in paused {
        let w = allowed_once_earlier();
        pause(&w);
        // With no deny anywhere, or only of another tool, the earlier answer counts as before.
        assert_runs(&write(&w, FILE_A));
        save(&w, "builtin:read_file", "deny");
        save(&w, WRITE, "allow");
        assert_runs(&write(&w, FILE_A));

        let deny = save(&w, WRITE, "deny");
        let asked = card(&w, &write(&w, FILE_A));
        assert!(!card_reason(&w, &asked).is_empty(), "{why}");
        // The new card's answer counts for its waiting call, once.
        approve(&w, &asked);
        // Where the workspace cannot be told, the pass is over no choice.
        let over = if why == "unknown main workspace" {
            String::new()
        } else {
            deny
        };
        assert_eq!(grants(&w), vec![Some(over)], "{why}");
        assert_runs(&write(&w, FILE_A));
        assert_asks(&write(&w, FILE_A));
    }
}

#[test]
fn an_unreadable_choice_asks_while_paused_too() {
    let w = allowed_once_earlier();
    flag(&w);
    sql(&w, "PRAGMA ignore_check_constraints = ON", []);
    save(&w, WRITE, "maybe");
    assert_asks(&write(&w, FILE_A));
}

#[test]
fn a_call_with_no_attempt_reads_no_choice() {
    let w = asking();
    let id = save(&w, WRITE, "allow");
    let row = w
        .store
        .list_session_tool_targets(SESSION)
        .expect("targets")
        .into_iter()
        .find(|row| row.tool_name == "write_file")
        .expect("row");
    let consulted =
        |lease: &ExecutionLease| consult(&w.store, SESSION, Some(lease), Some(&row), Ask::Plain);
    let chosen = Chosen {
        decision: Decision::Allow,
        id,
    };
    assert_eq!(consulted(&lease()), Ok(Some(chosen)));
    let mut no_attempt = lease();
    no_attempt.attempt_id = None;
    assert_eq!(consulted(&no_attempt), Ok(None));
}

/// Stands in for Cedar. A request with no entity is asked by the platform's own policy; the
/// what-if, which carries one, is allowed.
struct PlatformAsk {
    allows_once_approved: bool,
}

impl PolicyDecisionPoint for PlatformAsk {
    fn evaluate(&self, request: &EvaluationRequest) -> DecisionOutcome {
        let approved = request.context.hitl_approved == Some(true);
        if (approved && self.allows_once_approved) || (!approved && !request.entities.is_empty()) {
            return DecisionOutcome::Allow {
                matching_policies: vec![],
            };
        }
        DecisionOutcome::Deny {
            diagnostic_message: String::new(),
            matching_policies: vec![PLATFORM_ASK_POLICY_ID.to_string()],
        }
    }

    fn mode(&self) -> PolicyMode {
        PolicyMode::Enforce
    }

    fn generation(&self) -> u64 {
        1
    }

    fn policy_bundle_digest(&self) -> String {
        String::new()
    }
}

/// [`ask_kind`] of a released `write_file` row changed by `change`, called as `tool`.
fn kind_of(
    tool: &str,
    allows_once_approved: bool,
    change: impl FnOnce(&mut SessionToolTarget),
) -> Ask {
    let w = asking();
    let mut row = w
        .store
        .list_session_tool_targets(SESSION)
        .expect("targets")
        .into_iter()
        .find(|row| row.tool_name == "write_file")
        .expect("row");
    assert_eq!(row.locked_reason, RELEASED);
    change(&mut row);
    let mut entry = w
        .store
        .get_tool(SESSION, "write_file")
        .expect("catalog")
        .expect("entry");
    entry.tool_name = tool.to_string();
    let request = EvaluationRequest {
        principal: format!("Agent::\"{AGENT}\""),
        action: "Action::\"ExecuteTool\"".to_string(),
        resource: format!("Tool::\"{tool}\""),
        context: Default::default(),
        entities: vec![],
    };
    let pdp = PlatformAsk {
        allows_once_approved,
    };
    ask_kind(&pdp, Some(&row), &entry, &serde_json::Value::Null, &request)
}

#[test]
fn each_condition_of_a_plain_ask_refuses_on_its_own() {
    assert_eq!(kind_of("write_file", true, |_| {}), Ask::Plain);
    for tool in [
        crate::ask_person::TOOL,
        crate::background::TOOL,
        crate::request_reply::REPLY_TOOL,
        crate::request_reply::DECLINE_TOOL,
    ] {
        assert_eq!(kind_of(tool, true, |_| {}), Ask::Other, "{tool}");
    }
    // An approval that the policy would still refuse is no ask a choice may answer.
    assert_eq!(kind_of("write_file", false, |_| {}), Ask::Other);
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let kind = kind_of("write_file", true, |row| row.agent_rule = rule);
        assert_eq!(kind, Ask::Other, "agent {rule:?}");
    }
    // The owner's own draft run is plain too, and no other draft-shaped row is.
    let draft = |offered: bool, reason: &str| {
        kind_of("write_file", true, |row| {
            row.always_offered = offered;
            row.locked_reason = reason.to_string();
        })
    };
    assert_eq!(draft(true, ""), Ask::Plain);
    assert_eq!(draft(false, ""), Ask::Other);
    let not_owner = crate::session_targets::NOT_OWNER_DRAFT_LOCKED_REASON;
    assert_eq!(draft(false, not_owner), Ask::Other);
    assert_eq!(draft(true, not_owner), Ask::Other);
    for rule in [ScopeRule::Ask, ScopeRule::Deny] {
        let kind = kind_of("write_file", true, |row| row.source_rule = rule);
        assert_eq!(kind, Ask::Other, "source {rule:?}");
        let kind = kind_of("write_file", true, |row| row.org_rule = rule);
        assert_eq!(kind, Ask::Other, "org {rule:?}");
    }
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

#[test]
fn a_connections_demand_is_once_only() {
    let target = "mcp:mcp.atlassian.com/create_issue";
    let w = world(&[(target, AskRule)]);
    // The connection's `ask_tools` names the tool.
    let catalog = w.store.get_tool_catalog(SESSION).expect("catalog");
    let planned = [crate::session_targets::PlannedMcpTool {
        connection_id: "atlassian".to_string(),
        server_url: "https://mcp.atlassian.com/".to_string(),
        vendor_tool: "create_issue".to_string(),
        guest_name: MCP_TOOL.to_string(),
        side_effect: 3,
        ask: true,
    }];
    crate::session_targets::assemble_session_targets(&w.store, SESSION, &catalog, &planned)
        .expect("assemble");
    let w = World {
        ctx: context(&w.store),
        store: w.store,
    };
    save(&w, target, "allow");
    let asked = assert_asks(&create_issue(&w, "call-1"));
    let reason = card_reason(&w, &asked);
    assert!(reason.contains("atlassian"), "{reason}");
}

/// A world in which a person asked for the run, so the host shows a background job's card.
pub(crate) fn background_world() -> World {
    let target = format!("builtin:{}", crate::background::TOOL);
    let store = setup(Some(permissions(&[(&target, AskRule)])), release_ver());
    screen_in_own_chat(&store);
    let mut catalog = store.get_tool_catalog(SESSION).expect("catalog");
    catalog.push(crate::background::catalog_entry());
    store
        .record_tool_catalog(SESSION, &catalog)
        .expect("record");
    crate::session_targets::assemble_session_targets(&store, SESSION, &catalog, &[])
        .expect("assemble");
    let w = World {
        ctx: context(&store),
        store: Arc::new(store),
    };
    // The host shows the card only where a job may start: a run a person started.
    let person = crate::inbox::QueuedCaller {
        key_id: String::new(),
        name: String::new(),
        principal: "User::\"local\"".into(),
        scopes: Vec::new(),
        owner_user_id: LOCAL_USER_ID.into(),
        role: "member".into(),
        session_token: true,
        source: None,
        credential_id: None,
        not_after: None,
    };
    w.store
        .record_run_request(RUN, LOCAL_USER_ID, "api")
        .expect("request");
    sql(
        &w,
        "UPDATE run_requests SET caller_json = ?2 WHERE run_id = ?1",
        params![RUN, serde_json::to_string(&person).unwrap()],
    );
    w
}

pub(crate) fn start_job(w: &World) -> ToolIntentResponse {
    let args = serde_json::json!({ "title": "Look it up", "message": "Find the answer." });
    let mut start = request(lease(), crate::background::TOOL, args);
    start.script_digest = Some(Digest {
        algorithm: 1,
        hex_hash: crate::background::catalog_entry().digest,
    });
    send(w, start)
}

#[test]
fn a_background_start_is_once_only() {
    let w = background_world();
    save(&w, &format!("builtin:{}", crate::background::TOOL), "allow");
    let asked = assert_asks(&start_job(&w));
    assert_eq!(card_reason(&w, &asked), crate::background::LOCKED_REASON);
}

#[test]
fn a_plain_ask_in_the_owners_own_words_offers_always() {
    for (target, tool) in [
        (WRITE, "write_file"),
        ("mcp:mcp.atlassian.com/create_issue", MCP_TOOL),
    ] {
        let w = world(&[(target, AskRule)]);
        let asked = if tool == MCP_TOOL {
            assert_asks(&create_issue(&w, "call-1"))
        } else {
            assert_asks(&write(&w, FILE_A))
        };
        assert_eq!(card_reason(&w, &asked), "", "{tool}");
        // The published card keeps the offer.
        publish(&w, &asked);
        let approval = w.store.get_approval(&asked).expect("approval");
        assert!(approval.always_offered, "{approval:?}");
        assert_eq!(approval.locked_reason, "");
        assert_eq!(approval.target, target);
    }
}

#[test]
fn each_condition_of_the_offer_refuses_on_its_own() {
    let chat = crate::whose_words::testing::Chat::new();
    let clear = Verdict::Clear(chat.clear_run("run-1", "sess-1"));
    assert!(offers_always(Ask::Plain, "step-1", &clear, false));
    for ask in [
        Ask::AttachedPolicy,
        Ask::Question,
        Ask::Proposal,
        Ask::Other,
    ] {
        assert!(!offers_always(ask, "step-1", &clear, false), "{ask:?}");
    }
    assert!(!offers_always(
        Ask::Plain,
        OUTSIDE_ACTION_STEP,
        &clear,
        false
    ));
    assert!(!offers_always(Ask::Plain, "step-1", &clear, true));
    for whose in [
        Verdict::Paused(crate::whose_words::Cause::SharedApp),
        Verdict::Paused(crate::whose_words::Cause::Colleague),
        Verdict::Paused(crate::whose_words::Cause::OutsideTrigger),
        Verdict::Paused(crate::whose_words::Cause::SuspiciousText),
        Verdict::Paused(crate::whose_words::Cause::Others),
        Verdict::CouldNotCheck(Unchecked::Run),
        Verdict::NotCounted(NotCounted::CardRefresh),
        Verdict::NotCounted(NotCounted::StoredCall),
        Verdict::NotCounted(NotCounted::PageButtonRun),
    ] {
        assert!(
            !offers_always(Ask::Plain, "step-1", &whose, false),
            "{whose:?}"
        );
    }
}

/// "Allow for this run" of `target`, for the run and its workspace.
pub(crate) fn save_run(w: &World, target: &str) {
    let space = space(w);
    let connection = w.store.connection.lock().unwrap();
    crate::saved_choices::save_run_choice_tx(&connection, LOCAL_USER_ID, &space, RUN, target, "a")
        .expect("this-run choice");
}

/// A this-run row written past the checks of [`save_run`].
fn raw_run_row(w: &World, space: &str, run_id: &str, target: &str, decision: &str) {
    sql(w, "PRAGMA ignore_check_constraints = ON", []);
    sql(
        w,
        "INSERT INTO tool_choices \
         (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
         VALUES ('raw', ?1, ?2, ?3, ?4, 0, 'a')",
        params![space, run_id, target, decision],
    );
}

fn write_row(w: &World) -> SessionToolTarget {
    w.store
        .list_session_tool_targets(SESSION)
        .expect("targets")
        .into_iter()
        .find(|row| row.tool_name == "write_file")
        .expect("row")
}

#[test]
fn this_run_choice_survives_a_new_session() {
    let w = asking();
    save_run(&w, WRITE);
    w.store
        .create_session("sess-resumed", None, "vm-2", "ws-2", "storage-default")
        .expect("session");
    w.store
        .set_run_session_id(RUN, "sess-resumed")
        .expect("resume");
    let row = write_row(&w);
    let chosen = consult(
        &w.store,
        "sess-resumed",
        Some(&lease()),
        Some(&row),
        Ask::Plain,
    )
    .expect("read")
    .expect("the run's choice");
    assert_eq!(chosen.decision, Decision::Allow);
}

#[test]
fn this_run_choice_does_not_reach_a_hand_off() {
    const CHILD_RUN: &str = "urn:vam:run:local.vam.dev/acme/child";
    const CHILD: &str = "sess-child";
    let w = asking();
    save_run(&w, WRITE);
    w.store
        .create_session_with_owner(
            CHILD,
            None,
            "vm-2",
            "ws-2",
            "storage-default",
            LOCAL_USER_ID,
        )
        .expect("session");
    sql(
        &w,
        "CREATE TEMP TABLE child AS SELECT * FROM runs WHERE run_id = ?1",
        [RUN],
    );
    sql(
        &w,
        "UPDATE child SET run_id = ?1, session_id = ?2",
        [CHILD_RUN, CHILD],
    );
    sql(&w, "INSERT INTO runs SELECT * FROM child", []);
    crate::whose_words::screen_run(&w.store, CHILD_RUN, &[], true);
    let catalog = w.store.get_tool_catalog(SESSION).expect("catalog");
    w.store
        .record_tool_catalog(CHILD, &catalog)
        .expect("record");
    crate::session_targets::assemble_session_targets(&w.store, CHILD, &catalog, &[])
        .expect("assemble");

    let consulted = |session: &str, run: &str| {
        let row = w
            .store
            .list_session_tool_targets(session)
            .expect("targets")
            .into_iter()
            .find(|row| row.tool_name == "write_file")
            .expect("row");
        let mut lease = lease();
        lease.run_id = Some(ResourceId {
            urn: run.to_string(),
        });
        consult(&w.store, session, Some(&lease), Some(&row), Ask::Plain).expect("read")
    };
    assert!(consulted(SESSION, RUN).is_some(), "control");
    assert!(
        matches!(check_session(&w.store, CHILD), Verdict::Clear(_)),
        "so the run is the reason"
    );
    assert_eq!(consulted(CHILD, CHILD_RUN), None);
    // Nor with a lease that echoes the first run.
    assert_eq!(consulted(CHILD, RUN), None);
}

#[test]
fn this_run_choice_answers_only_a_plain_ask() {
    let w = asking();
    save_run(&w, WRITE);
    assert_runs(&write(&w, FILE_A));
    assert_eq!(count(&w, "SELECT COUNT(*) FROM hitl_pending"), 0);
    assert_eq!(last_record(&w), recorded("allowed", "saved_choice", false));
    assert_eq!(grants(&w), Vec::<Option<String>>::new());

    // Neither another kind of ask nor a lease of another run takes it.
    let row = write_row(&w);
    let consulted =
        |lease: &ExecutionLease, ask: Ask| consult(&w.store, SESSION, Some(lease), Some(&row), ask);
    assert!(matches!(consulted(&lease(), Ask::Plain), Ok(Some(_))));
    assert_eq!(consulted(&lease(), Ask::Other), Ok(None));
    let mut other_run = lease();
    other_run.run_id = Some(ResourceId {
        urn: "urn:vam:run:local.vam.dev/acme/other".to_string(),
    });
    assert_eq!(consulted(&other_run, Ask::Plain), Ok(None));
    // Nor does a row that says neither kind of run.
    let mut not_offered = row.clone();
    not_offered.locked_reason = "legacy policy".to_string();
    assert_eq!(
        consult(
            &w.store,
            SESSION,
            Some(&lease()),
            Some(&not_offered),
            Ask::Plain
        ),
        Ok(None)
    );

    // An attached policy asks every time.
    let w = asking();
    let w = World {
        ctx: context_with(&w.store, &attached("ask")),
        store: w.store,
    };
    save_run(&w, WRITE);
    assert_asks(&write(&w, FILE_A));

    // So does a question.
    let target = "builtin:ask_user";
    let w = with_each_time_tools(&[(target, AskRule)]);
    save_run(&w, target);
    assert_asks(&call(&w.ctx, &w.store, "ask_user"));

    // And a skill's own demand.
    let target = "skill:jira/jira_create_issue";
    let w = world(&[(target, AskRule)]);
    save_run(&w, target);
    assert_asks(&call(&w.ctx, &w.store, "jira_create_issue"));

    // The agent's own deny comes first.
    let w = world(&[(WRITE, Deny)]);
    save_run(&w, WRITE);
    let denied = write(&w, FILE_A);
    assert!(is(&denied, Disposition::Denied), "{denied:?}");
    assert_eq!(last_record(&w), recorded("denied", "cedar_rule", false));

    // Another run's choice, and another workspace's.
    let w = asking();
    let own = space(&w);
    sql(
        &w,
        "INSERT INTO runs (run_id, state, revision) VALUES ('run-x', 'RUNNING', 0)",
        [],
    );
    raw_run_row(&w, &own, "run-x", WRITE, "allow");
    assert_asks(&write(&w, FILE_A));
    let w = asking();
    raw_run_row(&w, "another workspace", RUN, WRITE, "allow");
    assert_asks(&write(&w, FILE_A));
}

#[test]
fn this_run_choice_still_meets_the_safety_checks() {
    // The file path limit.
    let w = asking();
    save_run(&w, WRITE);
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
    save_run(&w, WRITE);
    assert_refused(&write(&w, FILE_A), "blocked until step `query` is `done`");
    assert_eq!(last_record(&w).1, "playbook_guard");

    // A call that may already have taken effect is confirmed by the person.
    let w = world(&[]);
    save_run(&w, "mcp:mcp.atlassian.com/create_issue");
    assert_runs(&create_issue(&w, "c1"));
    w.store.effect_mark_sent(RUN, "c1", 1).expect("sent");
    w.store.effect_mark_unknown(RUN, "c1").expect("unknown");
    assert_asks(&create_issue(&w, "c2"));
    assert_eq!(last_record(&w), recorded("asked", "gate", false));
}

#[test]
fn unreadable_this_run_choice_asks() {
    for decision in ["maybe", "deny"] {
        let w = allowed_once_earlier();
        let own = space(&w);
        raw_run_row(&w, &own, RUN, WRITE, decision);
        assert_asks(&write(&w, FILE_A));
    }
}

#[test]
fn saved_deny_beats_a_this_run_allow() {
    for deny_first in [true, false] {
        let w = asking();
        if deny_first {
            save(&w, WRITE, "deny");
            save_run(&w, WRITE);
        } else {
            save_run(&w, WRITE);
            save(&w, WRITE, "deny");
        }
        assert_refused(&write(&w, FILE_A), DENIED_BY_CHOICE);
        assert_eq!(last_record(&w), recorded("denied", "saved_choice", false));
    }
}

const SUSPICIOUS: &str = "suspicious text in this chat: asks every time, a new chat starts clean";
const NOT_CHECKED: &str = "could not check whose words are in this chat: asks every time";

#[test]
fn paused_draft_card_is_once_only() {
    let w = draft_world(&[(WRITE, AskRule)]);
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), "", "control");

    let paused: [(Option<Pause>, &str); 4] = [
        (Some(flag), SUSPICIOUS),
        (Some(unknown_source), NOT_CHECKED),
        (Some(unknown_main_workspace), NOT_CHECKED),
        // A draft run that was never screened.
        (None, NOT_CHECKED),
    ];
    for (pause, reason) in paused {
        let w = match pause {
            Some(pause) => {
                let w = draft_world(&[(WRITE, AskRule)]);
                pause(&w);
                w
            }
            None => {
                let store = setup(Some(permissions(&[(WRITE, AskRule)])), draft_ver());
                let ctx = context(&store);
                World {
                    store: Arc::new(store),
                    ctx,
                }
            }
        };
        let asked = card(&w, &write(&w, FILE_A));
        assert_eq!(card_reason(&w, &asked), reason);
        let approval = w.store.get_approval(&asked).expect("approval");
        let plan = w
            .store
            .plan_remember(&approval, LOCAL_USER_ID, ScopeRule::Allow);
        let Err(refused) = plan else {
            panic!("no Always: {reason}");
        };
        let refused = refused.to_string();
        assert!(refused.contains(reason), "{refused}");
    }
}

#[test]
fn paused_draft_ignores_a_this_run_choice() {
    let w = draft_world(&[(WRITE, AskRule)]);
    save_run(&w, WRITE);
    assert_runs(&write(&w, FILE_A));
    flag(&w);
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), SUSPICIOUS);
}

#[test]
fn paused_draft_keeps_its_own_allow_rule() {
    let w = draft_world(&[(WRITE, Allow)]);
    flag(&w);
    assert_runs(&write(&w, FILE_A));

    let w = draft_world(&[(WRITE, Deny)]);
    flag(&w);
    let denied = write(&w, FILE_A);
    assert!(is(&denied, Disposition::Denied), "{denied:?}");
}

#[test]
fn draft_card_for_an_attached_policy_ask_is_once_only() {
    let w = draft_world(&[(WRITE, AskRule)]);
    let w = World {
        ctx: context_with(&w.store, &attached("ask")),
        store: w.store,
    };
    save_run(&w, WRITE);
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(
        card_reason(&w, &asked),
        "an attached policy asks every time"
    );
}

#[test]
fn a_draft_card_with_no_other_reason_still_says_why() {
    // An ask that is not plain, in a clear chat: once only, and never with an empty reason.
    let w = draft_world(&[(WRITE, AskRule)]);
    let key = crate::security::lease_attempt_key(Some(&lease())).expect("key");
    let request = ResourceId {
        urn: "urn:vam:hitl:local.vam.dev/acme/other-ask".to_string(),
    };
    w.store
        .register_hitl_suspend(&key, SESSION, &request, "write_file", "{}", "abc123", None)
        .expect("register");
    assert_eq!(card_reason(&w, &request.urn), DRAFT_ONCE_ONLY_REASON);
}

const EVERY: &str = EVERY_TIME_LOCKED_REASON;

/// The session row of `tool` says `askEveryTime`. No author can save the value yet, so the row
/// is written here.
pub(crate) fn every_time(w: &World, tool: &str) {
    sql(
        w,
        "UPDATE session_tool_targets SET agent_rule = 'askEveryTime' WHERE tool_name = ?1",
        [tool],
    );
}

/// [`asking`], with `write_file` asking every time.
fn asking_every_time() -> World {
    let w = asking();
    every_time(&w, "write_file");
    w
}

fn write_content(w: &World, content: &str) -> ToolIntentResponse {
    let args = serde_json::json!({ "path": FILE_A, "content": content });
    send(w, request(lease(), "write_file", args))
}

fn decide(
    w: &World,
    request_id: &str,
    decision: &str,
    reason: Option<&str>,
    amended: Option<&str>,
) {
    let n = count(w, "SELECT total_changes()");
    w.store
        .decide_approval(
            &ResourceId {
                urn: request_id.to_string(),
            },
            &ResourceId {
                urn: format!("urn:vam:token:local.vam.dev/acme/t{n}"),
            },
            decision,
            "reviewer",
            LOCAL_USER_ID,
            reason,
            amended,
            None,
            None,
        )
        .expect("decide");
}

/// The connection's `ask_tools` names the MCP tool, so the row carries its label.
fn connection_demands(w: World) -> World {
    let catalog = w.store.get_tool_catalog(SESSION).expect("catalog");
    let planned = [crate::session_targets::PlannedMcpTool {
        connection_id: "atlassian".to_string(),
        server_url: "https://mcp.atlassian.com/".to_string(),
        vendor_tool: "create_issue".to_string(),
        guest_name: MCP_TOOL.to_string(),
        side_effect: 3,
        ask: true,
    }];
    crate::session_targets::assemble_session_targets(&w.store, SESSION, &catalog, &planned)
        .expect("assemble");
    World {
        ctx: context(&w.store),
        store: w.store,
    }
}

#[test]
fn ask_every_time_reason_order() {
    let w = asking_every_time();
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), EVERY);

    let w = asking_every_time();
    flag(&w);
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), SUSPICIOUS);

    for (flagged, reason) in [(false, ATTACHED_POLICY_LOCKED_REASON), (true, SUSPICIOUS)] {
        let w = asking_every_time();
        let w = World {
            ctx: context_with(&w.store, &attached("ask")),
            store: w.store,
        };
        if flagged {
            flag(&w);
        }
        let asked = assert_asks(&write(&w, FILE_A));
        assert_eq!(card_reason(&w, &asked), reason);
    }

    for flagged in [false, true] {
        let w = connection_demands(world(&[("mcp:mcp.atlassian.com/create_issue", AskRule)]));
        every_time(&w, MCP_TOOL);
        if flagged {
            flag(&w);
        }
        let asked = assert_asks(&create_issue(&w, "call-1"));
        let reason = card_reason(&w, &asked);
        if flagged {
            assert_eq!(reason, SUSPICIOUS);
        } else {
            assert!(reason.contains("atlassian"), "{reason}");
        }
    }

    let w = draft_world(&[(WRITE, AskRule)]);
    every_time(&w, "write_file");
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), EVERY);

    // Calls judged on their own say so first.
    let w = asking_every_time();
    let mut button = lease();
    button.step_id = OUTSIDE_ACTION_STEP.to_string();
    w.store.issue_lease(&button).expect("lease");
    let args = serde_json::json!({ "path": FILE_A, "content": "x" });
    let asked = assert_asks(&send(&w, request(button, "write_file", args)));
    assert_eq!(card_reason(&w, &asked), PAGE_BUTTON_LOCKED_REASON);

    // Another kind of ask keeps the old order: the attached policy before whose words.
    let w = asking();
    let w = World {
        ctx: context_with(&w.store, &attached("ask")),
        store: w.store,
    };
    flag(&w);
    let asked = assert_asks(&write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), ATTACHED_POLICY_LOCKED_REASON);
}

#[test]
fn a_row_that_cannot_be_read_asks_every_time() {
    let w = asking();
    assert!(!super::every_time(&w.store, SESSION, "write_file"));
    assert!(!super::every_time(&w.store, SESSION, "no_such_tool"));
    every_time(&w, "write_file");
    assert!(super::every_time(&w.store, SESSION, "write_file"));
    sql(&w, "ALTER TABLE session_tool_targets RENAME TO gone", []);
    assert!(super::every_time(&w.store, SESSION, "write_file"));
}

#[test]
fn ask_every_time_ignores_choices() {
    let w = asking_every_time();
    save(&w, WRITE, "allow");
    save_run(&w, WRITE);
    let asked = card(&w, &write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), EVERY);

    // A saved deny is not used either: the person is asked, and an approve runs the call once.
    save(&w, WRITE, "deny");
    let asked = card(&w, &write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), EVERY);
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![Some(String::new())]);
    assert_runs(&write(&w, FILE_A));
    assert_asks(&write(&w, FILE_A));
    assert_eq!(
        count(&w, "SELECT COUNT(*) FROM tool_choices"),
        2,
        "the saved and this-run rows stay"
    );
}

#[test]
fn ask_every_time_ignores_an_earlier_session_grant() {
    let w = allowed_once_earlier();
    every_time(&w, "write_file");
    let asked = card(&w, &write(&w, FILE_A));

    // A session grant of another call, as an older node would leave it.
    let other = serde_json::json!({ "path": FILE_B, "content": "x" });
    let digest =
        vam_spec::canonical_args_digest(request(lease(), "write_file", other).arguments.as_ref())
            .expect("digest");
    sql(
        &w,
        "INSERT INTO hitl_grants (session_id, tool_name, args_digest) \
         VALUES (?1, 'write_file', ?2)",
        params![SESSION, digest],
    );
    assert_asks(&write(&w, FILE_B));

    // Allow once turns the old grant of the same call into a pass.
    run_again(&w);
    approve(&w, &asked);
    assert!(grants(&w).contains(&Some(String::new())));
    assert_runs(&write(&w, FILE_A));
    assert_asks(&write(&w, FILE_A));
}

#[test]
fn ask_every_time_pass_is_used_by_one_call() {
    use crate::security::permissions_mode_tests::{catalog, mcp_plan};
    let w = asking();
    // The rows a session start makes of the agent's own rule.
    let session =
        crate::policy_legacy::load_session_agent(&w.store, SESSION, Some(AGENT)).expect("session");
    let provenance = crate::security::run_provenance(&w.store, SESSION, &session);
    let every = permissions(&[(WRITE, PermissionDecision::AskEveryTime)]);
    let (targets, _) = crate::session_targets::targets_for_agent(
        Some(&every),
        &provenance,
        &catalog(),
        &mcp_plan(),
    );
    w.store
        .record_session_tool_targets(SESSION, &targets)
        .expect("rows");
    assert_eq!(write_row(&w).agent_rule, ScopeRule::AskEveryTime);
    let w = World {
        ctx: context(&w.store),
        store: w.store,
    };

    let asked = card(&w, &write(&w, FILE_A));
    assert_eq!(card_reason(&w, &asked), EVERY);
    approve(&w, &asked);
    assert_eq!(grants(&w), vec![Some(String::new())]);
    assert_runs(&write(&w, FILE_A));
    assert_eq!(last_record(&w), recorded("allowed", "cedar_rule", true));
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
    assert_asks(&write(&w, FILE_A));
}

#[test]
fn two_identical_calls_get_two_cards() {
    let w = asking_every_time();
    let first = card(&w, &write(&w, FILE_A));
    let second = card(&w, &write(&w, FILE_A));
    assert_ne!(first, second);
    approve(&w, &first);
    approve(&w, &second);
    assert_eq!(grants(&w), vec![Some(String::new())], "one pass");
    assert_runs(&write(&w, FILE_A));
    assert_asks(&write(&w, FILE_A));
}

#[test]
fn amended_call_uses_the_pass_once() {
    let w = asking_every_time();
    let asked = card(&w, &write(&w, FILE_A));
    // Sorted keys, as the API writes amended arguments.
    let amended = format!(r#"{{"content":"y","path":"{FILE_A}"}}"#);
    decide(&w, &asked, "AMENDED", None, Some(&amended));
    assert_eq!(grants(&w), vec![Some(String::new())]);
    // The arguments as first asked are not what was approved.
    card(&w, &write(&w, FILE_A));
    assert_runs(&write_content(&w, "y"));
    assert_asks(&write_content(&w, "y"));
}

#[test]
fn unused_pass_survives_a_new_session() {
    use crate::security::permissions_mode_tests::{context_of, mcp_plan};
    const RESUMED: &str = "sess-resumed";
    let w = asking_every_time();
    let asked = card(&w, &write(&w, FILE_A));
    approve(&w, &asked);

    w.store
        .create_session(RESUMED, None, "vm2", "ws", "storage-default")
        .expect("session");
    w.store.set_run_session_id(RUN, RESUMED).expect("run");
    let catalog = w.store.get_tool_catalog(SESSION).expect("catalog");
    w.store
        .record_tool_catalog(RESUMED, &catalog)
        .expect("catalog");
    crate::session_targets::assemble_session_targets(&w.store, RESUMED, &catalog, &mcp_plan())
        .expect("assemble");
    every_time(&w, "write_file");
    w.store
        .copy_session_hitl_grants(SESSION, RESUMED)
        .expect("copy");
    assert_eq!(
        text(&w, "SELECT MAX(session_id) FROM hitl_grants", []).as_deref(),
        Some(RESUMED)
    );
    assert_eq!(grants(&w), vec![Some(String::new())], "moved, not copied");

    let resumed = World {
        ctx: context_of(&w.store, RESUMED),
        store: w.store,
    };
    assert_runs(&write(&resumed, FILE_A));
    assert_asks(&write(&resumed, FILE_A));
}

#[test]
fn failed_call_does_not_return_its_pass() {
    let w = world(&[("mcp:mcp.atlassian.com/create_issue", AskRule)]);
    every_time(&w, MCP_TOOL);
    let asked = card(&w, &create_issue(&w, "call-1"));
    approve(&w, &asked);
    // Authorized and never executed: the call failed.
    assert_runs(&create_issue(&w, "call-1"));
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
    assert_asks(&create_issue(&w, "call-2"));
}

#[test]
fn denied_call_leaves_no_pass() {
    let w = asking_every_time();
    let asked = card(&w, &write(&w, FILE_A));
    decide(&w, &asked, "REJECTED", Some("not now"), None);
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
    assert_asks(&write(&w, FILE_A));
}

#[tokio::test]
async fn run_step_uses_an_ask_every_time_pass_once() {
    let w = bound_step();
    every_time(&w, "run_step");
    approve_both_cards(&w);
    assert_eq!(grants(&w), vec![Some(String::new())], "one pass");

    let first = step_intent(&w, resolved());
    let second = step_intent(&w, resolved());
    let third = step_intent(&w, resolved());
    assert_runs(&second);
    assert_runs(&third);
    execute(&w, &first, resolved()).await.expect("runs");
    assert_eq!(grants(&w), Vec::<Option<String>>::new());
    step_again(&w);
    let refused = execute(&w, &second, resolved()).await.unwrap_err();
    assert!(refused.contains(NEEDS_APPROVAL), "{refused}");

    // A session grant of the arguments, as an older approval would leave, counts for nothing
    // where the step runs.
    let digest = crate::playbook_flight::plan_bound_step(&w.store, SESSION, RUN, "send")
        .expect("plan")
        .grant_digest;
    sql(
        &w,
        "INSERT INTO hitl_grants (session_id, tool_name, args_digest) VALUES (?1, 'run_step', ?2)",
        params![SESSION, digest],
    );
    step_again(&w);
    let refused = execute(&w, &third, resolved()).await.unwrap_err();
    assert!(refused.contains(NEEDS_APPROVAL), "{refused}");
}
