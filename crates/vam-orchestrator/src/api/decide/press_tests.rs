//! "Always allow" and "Always deny" pressed on a released run's card: what is saved, what the
//! waiting call gets, and every way a press saves nothing.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use vam_security::ScopeRule;
use vam_spec::v1::{
    PermissionDecision::{Allow, Ask as AskRule},
    ResourceId,
};

use super::*;
use crate::api::auth::ControlPlanePdp;
use crate::choice_use::tests::{
    approve, asking, assert_asks, assert_refused, assert_runs, card, card_reason, count, flag,
    grants, last_record, recorded, reset, space, sql, text, world, write, World, DENIED_BY_CHOICE,
    FILE_A, FILE_B, WRITE,
};
use crate::manager::SessionManager;
use crate::secrets::SecretsVault;
use crate::security::permissions_mode_tests::{
    context, context_of, draft_ver, permissions, screen_in_own_chat, setup, AGENT, RUN, SESSION,
};
use crate::session_targets::RELEASED_LOCKED_REASON;
use crate::users::LOCAL_USER_ID;

const FILE_C: &str = "/mnt/drive9/workspace/c.txt";
const NOT_OFFERED: &str = "cannot save a rule for this tool: ";

/// A world with the decide path over the same store.
struct Press {
    w: World,
    state: AppState,
}

fn state_of(w: World) -> Press {
    let store = w.store.clone();
    let (manager, _rx) = SessionManager::new(
        store.clone(),
        Arc::new(vam_core::CidAllocator::default()),
        Arc::new(|_vm_id, _cid| -> Box<dyn vam_core::Vmm> { unreachable!("no VM here") }),
    );
    let state = AppState {
        store: store.clone(),
        vault: SecretsVault::for_tests(store),
        manager,
        pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
        listen_addr: "127.0.0.1:0".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    };
    Press { w, state }
}

fn owner() -> DeciderCaller {
    DeciderCaller {
        user_id: LOCAL_USER_ID.to_string(),
        principal: "User::\"local\"".to_string(),
        surface: "app".to_string(),
        allow_remember: true,
        users_admin: false,
        can_write_drafts: true,
    }
}

fn input(rule: ScopeRule) -> DecideInput {
    DecideInput {
        decision: if rule == ScopeRule::Allow {
            "APPROVED"
        } else {
            "REJECTED"
        },
        remember: Some(rule),
        rejection_reason: String::new(),
        amended_args_json: None,
        response_json: None,
        expected_revision: None,
    }
}

fn id(request_id: &str) -> ResourceId {
    ResourceId {
        urn: request_id.to_string(),
    }
}

async fn press_as(
    p: &Press,
    caller: DeciderCaller,
    request_id: &str,
    rule: ScopeRule,
) -> Result<Decided, OrchestratorError> {
    decide_as(&p.state, caller, id(request_id), input(rule)).await
}

async fn always(p: &Press, request_id: &str, rule: ScopeRule) {
    press_as(p, owner(), request_id, rule).await.expect("press");
}

/// The saved choices: id, workspace, target, decision, approval.
fn choices(w: &World) -> Vec<(String, String, String, String, String)> {
    let connection = w.store.connection.lock().unwrap();
    let mut statement = connection
        .prepare("SELECT choice_id, space_id, target, decision, approval_id FROM tool_choices")
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// The stored decision and button of an approval.
fn decided(w: &World, request_id: &str) -> (Option<String>, Option<String>) {
    let column = |name: &str| {
        text(
            w,
            &format!("SELECT {name} FROM approvals WHERE request_id = ?1"),
            [request_id],
        )
    };
    (column("decision"), column("remember"))
}

#[track_caller]
fn assert_nothing_saved(w: &World, request_id: &str) {
    assert_eq!(choices(w), vec![], "no choice");
    assert_eq!(decided(w, request_id), (None, None), "an open card");
}

fn conflict(result: Result<Decided, OrchestratorError>) -> String {
    match result.expect_err("refused") {
        OrchestratorError::Conflict(message) => message,
        other => panic!("expected a conflict, got {other:?}"),
    }
}

#[tokio::test]
async fn an_always_allow_press_saves_the_choice_with_the_decision() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    assert_eq!(card_reason(&p.w, &asked), "");
    always(&p, &asked, ScopeRule::Allow).await;

    let saved = choices(&p.w);
    assert_eq!(saved.len(), 1, "{saved:?}");
    let (choice_id, workspace, target, decision, approval) = &saved[0];
    assert!(choice_id.starts_with("chc_"), "{choice_id}");
    assert_eq!(workspace, &space(&p.w));
    assert_eq!((target.as_str(), decision.as_str()), (WRITE, "allow"));
    assert_eq!(approval, &asked);
    assert_eq!(
        decided(&p.w, &asked),
        (Some("APPROVED".to_string()), Some("allow".to_string()))
    );
    // The owner can list it, under the run's agent.
    let listed = p
        .state
        .store
        .list_saved_choices(LOCAL_USER_ID, AGENT)
        .unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
}

#[tokio::test]
async fn an_offered_card_has_no_locked_reason_in_the_api() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let stored = p.state.store.get_approval(&asked).unwrap();
    let request = crate::api::stored_to_approval_request(&stored);
    let json = vam_spec::encoding::proto_to_json("vam.v1.ApprovalRequest", &request).unwrap();
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    let claims = &json["claims"];
    assert_eq!(claims["alwaysOffered"], true, "{json}");
    assert!(claims.get("lockedReason").is_none(), "{json}");
}

#[tokio::test]
async fn always_press_grants_only_the_waiting_call() {
    let p = state_of(asking());
    // Two cards of the very same call. The first is allowed once, which leaves a session grant,
    // and a resume copies it to the session that carries the run on.
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_A));
    approve(&p.w, &first);
    assert_eq!(grants(&p.w), vec![None]);
    p.w.store
        .create_session("sess-resumed", None, "vm2", "ws", "storage-default")
        .unwrap();
    p.w.store.set_run_session_id(RUN, "sess-resumed").unwrap();
    p.w.store
        .copy_session_hitl_grants(SESSION, "sess-resumed")
        .unwrap();
    assert_eq!(grants(&p.w), vec![None, None]);

    always(&p, &second, ScopeRule::Allow).await;
    assert_eq!(
        grants(&p.w),
        Vec::<Option<String>>::new(),
        "no grant and no pass, and the older one is gone"
    );

    // The waiting call runs because of the choice, not because of the press.
    p.w.store.set_run_session_id(RUN, SESSION).unwrap();
    assert_runs(&write(&p.w, FILE_A));
    assert_eq!(
        last_record(&p.w),
        recorded("allowed", "saved_choice", false)
    );
    let choice_id = choices(&p.w)[0].0.clone();
    reset(&p.w, &choice_id);
    let asked = assert_asks(&write(&p.w, FILE_A));
    assert_eq!(card_reason(&p.w, &asked), "");
}

#[tokio::test]
async fn an_always_deny_press_refuses_and_leaves_no_grant() {
    let p = state_of(asking());
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_A));
    approve(&p.w, &first);
    always(&p, &second, ScopeRule::Deny).await;
    assert_eq!(
        decided(&p.w, &second),
        (Some("REJECTED".to_string()), Some("deny".to_string()))
    );
    assert_eq!(
        text(
            &p.w,
            "SELECT rejection_reason FROM approvals WHERE request_id = ?1",
            [&second]
        )
        .as_deref(),
        Some("Always deny")
    );
    assert_eq!(grants(&p.w), Vec::<Option<String>>::new());
    assert_refused(&write(&p.w, FILE_A), DENIED_BY_CHOICE);
    assert_refused(&write(&p.w, FILE_B), DENIED_BY_CHOICE);
}

#[tokio::test]
async fn reset_or_pause_between_press_and_resume_asks() {
    // Reset.
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    always(&p, &asked, ScopeRule::Allow).await;
    let choice_id = choices(&p.w)[0].0.clone();
    reset(&p.w, &choice_id);
    assert_asks(&write(&p.w, FILE_A));

    // Paused after the card was opened: the press saves the choice, and the waiting call asks
    // once more, once only.
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    flag(&p.w);
    always(&p, &asked, ScopeRule::Allow).await;
    assert_eq!(choices(&p.w).len(), 1);
    let again = card(&p.w, &write(&p.w, FILE_A));
    assert_eq!(
        card_reason(&p.w, &again),
        "suspicious text in this chat: asks every time, a new chat starts clean"
    );
    approve(&p.w, &again);
    assert_runs(&write(&p.w, FILE_A));
    assert_asks(&write(&p.w, FILE_A));

    // The other button pressed on another card in between.
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let other = card(&p.w, &write(&p.w, FILE_B));
    always(&p, &asked, ScopeRule::Allow).await;
    always(&p, &other, ScopeRule::Deny).await;
    assert_refused(&write(&p.w, FILE_A), DENIED_BY_CHOICE);
}

#[tokio::test]
async fn losing_always_press_saves_nothing() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    approve(&p.w, &asked);
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let err = press_as(&p, owner(), &asked, rule)
            .await
            .expect_err("already decided");
        assert!(
            matches!(err, OrchestratorError::ApprovalAlreadyDecided(_)),
            "{err:?}"
        );
    }
    assert_eq!(choices(&p.w), vec![]);
    assert_eq!(decided(&p.w, &asked), (Some("APPROVED".to_string()), None));
    assert_eq!(grants(&p.w), vec![None], "the winner's grant stays");

    // Two presses at once on one card: one wins, and only its button is saved.
    for _ in 0..8 {
        let p = state_of(asking());
        let asked = card(&p.w, &write(&p.w, FILE_A));
        let results: Vec<(Decision, bool)> = std::thread::scope(|scope| {
            let pressers: Vec<_> = [Decision::Allow, Decision::Deny]
                .into_iter()
                .enumerate()
                .map(|(n, choice)| {
                    let (store, asked) = (&p.state.store, &asked);
                    scope.spawn(move || {
                        let pressed = store.decide_approval_remembering(
                            &id(asked),
                            &id(&format!("urn:vam:token:local.vam.dev/acme/race{n}")),
                            choice,
                            "reviewer",
                            LOCAL_USER_ID,
                            Some("no"),
                            None,
                            "app",
                        );
                        (choice, pressed.is_ok())
                    })
                })
                .collect();
            pressers.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let winners: Vec<&str> = results
            .iter()
            .filter(|(_, won)| *won)
            .map(|(choice, _)| choice.as_str())
            .collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        assert_eq!(choices(&p.w)[0].3, winners[0]);
        assert_eq!(decided(&p.w, &asked).1.as_deref(), Some(winners[0]));
    }
}

#[tokio::test]
async fn failed_decision_leaves_no_choice_and_an_open_card() {
    let p = state_of(asking());
    // An earlier "Allow once" of the same call, which a failed press must leave as it was.
    let first = card(&p.w, &write(&p.w, FILE_A));
    let asked = card(&p.w, &write(&p.w, FILE_A));
    approve(&p.w, &first);

    // A stale revision.
    let mut stale = input(ScopeRule::Allow);
    stale.expected_revision = Some(7);
    let err = decide_as(&p.state, owner(), id(&asked), stale)
        .await
        .expect_err("stale");
    assert!(
        matches!(err, OrchestratorError::StaleDecisionRevision { .. }),
        "{err:?}"
    );
    assert_nothing_saved(&p.w, &asked);

    // The write after the decision and the choice fails.
    sql(
        &p.w,
        "CREATE TRIGGER no_outbox BEFORE INSERT ON workflow_outbox \
         BEGIN SELECT RAISE(ABORT, 'no'); END",
        [],
    );
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        press_as(&p, owner(), &asked, rule)
            .await
            .expect_err("the outbox refuses");
        assert_nothing_saved(&p.w, &asked);
        assert_eq!(grants(&p.w), vec![None]);
    }
    sql(&p.w, "DROP TRIGGER no_outbox", []);

    // The choice itself cannot be written.
    sql(
        &p.w,
        "CREATE TRIGGER no_choice BEFORE INSERT ON tool_choices \
         BEGIN SELECT RAISE(ABORT, 'no'); END",
        [],
    );
    press_as(&p, owner(), &asked, ScopeRule::Allow)
        .await
        .expect_err("the choice refuses");
    assert_nothing_saved(&p.w, &asked);
    sql(&p.w, "DROP TRIGGER no_choice", []);

    // A finished run.
    sql(&p.w, "UPDATE runs SET state = 'SUCCEEDED'", []);
    let message = conflict(press_as(&p, owner(), &asked, ScopeRule::Allow).await);
    assert!(message.contains("finished"), "{message}");
    assert_nothing_saved(&p.w, &asked);
}

/// A session that a resume starts for the run: its resume key names the session it came from.
fn resume(w: &World, from: &str, to: &str) {
    w.store
        .create_session_with_owner(
            to,
            Some(&format!("resume-{from}-2")),
            &format!("vm-{to}"),
            "ws",
            "storage-default",
            LOCAL_USER_ID,
        )
        .unwrap();
    w.store.set_run_session_id(RUN, to).unwrap();
}

#[tokio::test]
async fn an_always_press_deletes_the_calls_grants_in_every_session_of_the_run() {
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let p = state_of(asking());
        let first = card(&p.w, &write(&p.w, FILE_A));
        let second = card(&p.w, &write(&p.w, FILE_A));
        approve(&p.w, &first);
        resume(&p.w, SESSION, "sess-second");
        p.w.store
            .copy_session_hitl_grants(SESSION, "sess-second")
            .unwrap();
        // The next resume has bound its session and not yet copied the grants.
        resume(&p.w, "sess-second", "sess-third");
        assert_eq!(grants(&p.w), vec![None, None]);

        always(&p, &second, rule).await;
        p.w.store
            .copy_session_hitl_grants("sess-second", "sess-third")
            .unwrap();
        assert_eq!(grants(&p.w), Vec::<Option<String>>::new(), "{rule:?}");
    }
}

#[tokio::test]
async fn the_waiting_call_runs_from_a_resumed_session() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    always(&p, &asked, ScopeRule::Allow).await;

    resume(&p.w, SESSION, "sess-resumed");
    let store = &p.w.store;
    let catalog = store.get_tool_catalog(SESSION).expect("catalog");
    store
        .record_tool_catalog("sess-resumed", &catalog)
        .expect("record");
    crate::session_targets::assemble_session_targets(store, "sess-resumed", &catalog, &[])
        .expect("assemble");
    store
        .copy_session_hitl_grants(SESSION, "sess-resumed")
        .expect("copy");
    let resumed = World {
        store: store.clone(),
        ctx: context_of(store, "sess-resumed"),
    };
    assert_runs(&write(&resumed, FILE_A));
    assert_eq!(
        last_record(&resumed),
        recorded("allowed", "saved_choice", false)
    );
}

#[tokio::test]
async fn other_open_card_still_needs_its_answer() {
    let p = state_of(asking());
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_B));
    let pressed = card(&p.w, &write(&p.w, FILE_C));
    always(&p, &pressed, ScopeRule::Deny).await;
    assert_eq!(decided(&p.w, &first), (None, None));
    assert_eq!(decided(&p.w, &second), (None, None));

    approve(&p.w, &second);
    assert_refused(&write(&p.w, FILE_A), DENIED_BY_CHOICE);
    assert_runs(&write(&p.w, FILE_B));
    assert_refused(&write(&p.w, FILE_B), DENIED_BY_CHOICE);
    assert_eq!(decided(&p.w, &first), (None, None));
}

#[tokio::test]
async fn allow_once_on_an_open_card_after_always_deny_runs_once() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let pressed = card(&p.w, &write(&p.w, FILE_B));
    always(&p, &pressed, ScopeRule::Deny).await;
    approve(&p.w, &asked);
    assert_eq!(grants(&p.w), vec![Some(choices(&p.w)[0].0.clone())]);

    assert_runs(&write(&p.w, FILE_A));
    assert_eq!(
        last_record(&p.w),
        recorded("allowed", "cedar_rule", true),
        "the person's own answer, not the saved choice"
    );
    assert_refused(&write(&p.w, FILE_A), DENIED_BY_CHOICE);
}

#[tokio::test]
async fn an_always_press_with_amended_arguments_saves_nothing() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let mut edited = input(rule);
        edited.amended_args_json = Some(r#"{"path":"/mnt/drive9/workspace/b.txt"}"#.to_string());
        let err = decide_as(&p.state, owner(), id(&asked), edited)
            .await
            .expect_err("edits would be dropped");
        assert!(
            matches!(err, OrchestratorError::InvalidContract(_)),
            "{err:?}"
        );
        assert_nothing_saved(&p.w, &asked);
    }
}

#[tokio::test]
async fn an_always_press_on_a_card_past_its_deadline_saves_nothing() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    // Past `expires_at`, and the expiry sweep has not run.
    sql(
        &p.w,
        "UPDATE approvals SET expires_at = 1 WHERE request_id = ?1",
        [&asked],
    );
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let message = conflict(press_as(&p, owner(), &asked, rule).await);
        assert!(message.contains("passed its deadline"), "{message}");
        assert_nothing_saved(&p.w, &asked);
    }
}

#[tokio::test]
async fn same_always_press_changes_nothing() {
    let p = state_of(asking());
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_B));
    always(&p, &first, ScopeRule::Allow).await;
    let saved = choices(&p.w);
    // The other card stays open until the person answers it.
    assert_eq!(decided(&p.w, &second), (None, None));
    always(&p, &second, ScopeRule::Allow).await;
    assert_eq!(choices(&p.w), saved, "the same id, from the first press");
    assert_eq!(decided(&p.w, &second).1.as_deref(), Some("allow"));
}

#[tokio::test]
async fn opposite_always_press_replaces_the_choice() {
    let p = state_of(asking());
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_B));
    always(&p, &first, ScopeRule::Allow).await;
    let allow = choices(&p.w);
    always(&p, &second, ScopeRule::Deny).await;
    let deny = choices(&p.w);
    assert_eq!(deny.len(), 1, "{deny:?}");
    assert_ne!(deny[0].0, allow[0].0, "a new id");
    assert_eq!(deny[0].3, "deny");
    assert_eq!(deny[0].4, second);

    // And back.
    let p = state_of(asking());
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_B));
    always(&p, &first, ScopeRule::Deny).await;
    always(&p, &second, ScopeRule::Allow).await;
    assert_eq!(choices(&p.w)[0].3, "allow");
    assert_runs(&write(&p.w, FILE_A));
}

#[tokio::test]
async fn an_always_deny_that_keeps_the_deny_takes_the_unused_passes() {
    let p = state_of(asking());
    let first = card(&p.w, &write(&p.w, FILE_A));
    let waiting = card(&p.w, &write(&p.w, FILE_B));
    let third = card(&p.w, &write(&p.w, FILE_C));
    always(&p, &first, ScopeRule::Deny).await;
    let deny = choices(&p.w)[0].0.clone();
    approve(&p.w, &waiting);
    assert_eq!(grants(&p.w), vec![Some(deny.clone())]);
    always(&p, &third, ScopeRule::Deny).await;
    assert_eq!(choices(&p.w)[0].0, deny, "the choice is kept");
    assert_refused(&write(&p.w, FILE_B), DENIED_BY_CHOICE);
}

#[tokio::test]
async fn admin_cannot_save_for_the_owner() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    p.w.store.create_user("root", "root").unwrap();
    let admin = DeciderCaller {
        user_id: "root".to_string(),
        users_admin: true,
        ..owner()
    };
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let err = press_as(&p, admin.clone(), &asked, rule)
            .await
            .expect_err("not the owner");
        assert!(
            matches!(err, OrchestratorError::ApprovalNotFound(_)),
            "{err:?}"
        );
        assert_nothing_saved(&p.w, &asked);
    }

    // Even an approval that names somebody else saves nothing in the owner's workspace.
    sql(
        &p.w,
        "UPDATE approvals SET owner_user_id = 'root', approver_user_id = 'root' \
         WHERE request_id = ?1",
        [&asked],
    );
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let err = press_as(&p, admin.clone(), &asked, rule)
            .await
            .expect_err("not their workspace");
        assert!(matches!(err, OrchestratorError::NotFound(_)), "{err:?}");
        assert_nothing_saved(&p.w, &asked);
    }
}

#[tokio::test]
async fn slack_press_cannot_save() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let slack = DeciderCaller {
        surface: "slack".to_string(),
        allow_remember: false,
        ..owner()
    };
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let err = press_as(&p, slack.clone(), &asked, rule)
            .await
            .expect_err("once only from a channel");
        assert!(
            matches!(err, OrchestratorError::PermissionDenied(_)),
            "{err:?}"
        );
        assert_nothing_saved(&p.w, &asked);
    }
}

#[tokio::test]
async fn always_not_offered_is_409_with_the_reason() {
    let p = state_of(asking());
    flag(&p.w);
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let reason = card_reason(&p.w, &asked);
    assert!(reason.starts_with("suspicious text"), "{reason}");
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let message = conflict(press_as(&p, owner(), &asked, rule).await);
        assert_eq!(
            message,
            format!("{NOT_OFFERED}{reason}. Only Allow once is possible.")
        );
        assert_nothing_saved(&p.w, &asked);
    }
    approve(&p.w, &asked);
    assert_runs(&write(&p.w, FILE_A));
}

#[tokio::test]
async fn card_from_before_the_update_stays_once_only() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    // As the node before this one stamped it, in a run that is clear now.
    sql(
        &p.w,
        "UPDATE approvals SET always_offered = 0, locked_reason = ?2 WHERE request_id = ?1",
        [asked.as_str(), RELEASED_LOCKED_REASON],
    );
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let message = conflict(press_as(&p, owner(), &asked, rule).await);
        assert!(message.contains(RELEASED_LOCKED_REASON), "{message}");
        assert_nothing_saved(&p.w, &asked);
    }
}

#[tokio::test]
async fn a_press_where_the_workspace_cannot_be_told_saves_nothing() {
    for change in [
        "UPDATE spaces SET agent_urn = 'urn:vam:agent:local.vam.dev/acme/other'",
        "UPDATE spaces SET hidden_for_job = 'no such job'",
    ] {
        let p = state_of(asking());
        let asked = card(&p.w, &write(&p.w, FILE_A));
        sql(&p.w, change, []);
        let message = conflict(press_as(&p, owner(), &asked, ScopeRule::Allow).await);
        assert!(message.contains("could not check"), "{message}");
        assert_nothing_saved(&p.w, &asked);
    }
}

/// The rule the agent's draft holds for `target`.
fn draft_rule(p: &Press, target: &str) -> Option<i32> {
    crate::catalog_publish::load_agent_draft(&p.w.store, AGENT, LOCAL_USER_ID, false)
        .expect("draft")
        .permissions
        .and_then(|permissions| permissions.tools)?
        .rules
        .into_iter()
        .find(|rule| rule.target == target)
        .map(|rule| rule.decision)
}

#[tokio::test]
async fn a_draft_run_press_writes_the_draft_and_no_choice() {
    let store = setup(Some(permissions(&[(WRITE, AskRule)])), draft_ver());
    screen_in_own_chat(&store);
    let ctx = context(&store);
    let p = state_of(World {
        store: Arc::new(store),
        ctx,
    });
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let other = card(&p.w, &write(&p.w, FILE_B));
    assert_eq!(draft_rule(&p, WRITE), Some(AskRule as i32));
    always(&p, &asked, ScopeRule::Allow).await;
    assert_eq!(
        draft_rule(&p, WRITE),
        Some(Allow as i32),
        "the draft's rule"
    );
    assert_eq!(choices(&p.w), vec![]);
    assert_eq!(decided(&p.w, &asked), (Some("APPROVED".to_string()), None));
    assert_eq!(grants(&p.w), vec![None], "today's session grant");

    // A card of a session that the run has left is still a draft run's card.
    p.w.store
        .create_session("sess-resumed", None, "vm2", "ws", "storage-default")
        .unwrap();
    p.w.store.set_run_session_id(RUN, "sess-resumed").unwrap();
    press_as(&p, owner(), &other, ScopeRule::Deny)
        .await
        .expect_err("as before: the session is gone");
    assert_nothing_saved(&p.w, &other);
}

#[tokio::test]
async fn a_question_card_saves_nothing() {
    let p = state_of(asking());
    p.w.store
        .record_published_approval_of_kind(
            "appr-q",
            RUN,
            LOCAL_USER_ID,
            "{}",
            crate::hitl::APPROVAL_KIND_QUESTION,
            "ask_user",
        )
        .unwrap();
    press_as(&p, owner(), "appr-q", ScopeRule::Allow)
        .await
        .expect_err("a question");
    assert_nothing_saved(&p.w, "appr-q");
}

#[test]
fn no_agent_tool_saves_or_resets_a_choice() {
    let mut names: Vec<String> = crate::session::builtin_tool_catalog()
        .into_iter()
        .chain([
            crate::notifications_tool::catalog_entry(),
            crate::delegation::catalog_entry(),
            crate::background::catalog_entry(),
            crate::ask_person::catalog_entry(),
            crate::request_reply::catalog_entry(crate::request_reply::Tool::Reply),
            crate::request_reply::catalog_entry(crate::request_reply::Tool::Decline),
            crate::memory_tool::catalog_entry(),
            crate::page_publish::catalog_entry(),
        ])
        .map(|entry| entry.tool_name)
        .collect();
    names.extend(vam_spec::outbox::OUTBOX_TOOLS.iter().map(|t| t.to_string()));
    for name in &names {
        for word in [
            "choice",
            "always",
            "approv",
            "decide",
            "reset",
            "permission",
        ] {
            assert!(!name.contains(word), "{name}");
        }
    }
    // The one change an agent may propose about a tool writes a rule, never a choice.
    assert!(!vam_spec::outbox::PROPOSE_CHANGES
        .iter()
        .any(|change| change.contains("CHOICE") || change.contains("ALWAYS")));

    // The memory tool named like the decide field saves nothing.
    let w = world(&[("builtin:remember", AskRule)]);
    let asked = card(
        &w,
        &crate::security::permissions_mode_tests::call(&w.ctx, &w.store, "remember"),
    );
    approve(&w, &asked);
    assert_eq!(count(&w, "SELECT COUNT(*) FROM tool_choices"), 0);
}
