//! "Always allow", "Always deny" and "Allow for this run" pressed on a card: what is saved, what
//! the waiting call gets, and every way a press saves nothing.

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
    approve, asking, assert_asks, assert_refused, assert_runs, card, card_reason, count,
    every_time, flag, grants, last_record, recorded, reset, space, sql, text, world, write, World,
    DENIED_BY_CHOICE, FILE_A, FILE_B, WRITE,
};
use crate::manager::SessionManager;
use crate::secrets::SecretsVault;
use crate::security::permissions_mode_tests::{
    context, context_of, draft_ver, permissions, screen_in_own_chat, setup, AGENT, RUN, SESSION,
};
use crate::session_targets::{NOT_OWNER_DRAFT_LOCKED_REASON, RELEASED_LOCKED_REASON};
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
        remember: Some(Button::Always(if rule == ScopeRule::Allow {
            Decision::Allow
        } else {
            Decision::Deny
        })),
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
                            Button::Always(choice),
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

/// The run after a cold resume: its new session holds the catalog, the rules and the grants.
fn resumed_world(w: &World) -> World {
    resume(w, SESSION, "sess-resumed");
    let store = &w.store;
    let catalog = store.get_tool_catalog(SESSION).expect("catalog");
    store
        .record_tool_catalog("sess-resumed", &catalog)
        .expect("record");
    crate::session_targets::assemble_session_targets(store, "sess-resumed", &catalog, &[])
        .expect("assemble");
    store
        .copy_session_hitl_grants(SESSION, "sess-resumed")
        .expect("copy");
    World {
        store: store.clone(),
        ctx: context_of(store, "sess-resumed"),
    }
}

#[tokio::test]
async fn the_waiting_call_runs_from_a_resumed_session() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    always(&p, &asked, ScopeRule::Allow).await;

    let resumed = resumed_world(&p.w);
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

fn this_run_input() -> DecideInput {
    DecideInput {
        remember: Some(Button::ThisRun),
        ..input(ScopeRule::Allow)
    }
}

async fn press_this_run(p: &Press, request_id: &str) -> Result<Decided, OrchestratorError> {
    decide_as(&p.state, owner(), id(request_id), this_run_input()).await
}

async fn this_run(p: &Press, request_id: &str) {
    press_this_run(p, request_id).await.expect("press");
}

/// The run of every stored choice; `""` for a saved one.
fn choice_runs(w: &World) -> Vec<String> {
    let connection = w.store.connection.lock().unwrap();
    let mut statement = connection
        .prepare("SELECT run_id FROM tool_choices ORDER BY run_id")
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// The owner's own draft run, in their own chat.
fn draft_asking() -> Press {
    let store = setup(Some(permissions(&[(WRITE, AskRule)])), draft_ver());
    screen_in_own_chat(&store);
    let ctx = context(&store);
    state_of(World {
        store: Arc::new(store),
        ctx,
    })
}

/// A second run: a copy of the run's row under another id and session.
fn second_run(w: &World, run_id: &str, session: &str) {
    sql(
        w,
        "CREATE TEMP TABLE second AS SELECT * FROM runs WHERE run_id = ?1",
        [RUN],
    );
    sql(
        w,
        "UPDATE second SET run_id = ?1, session_id = ?2",
        [run_id, session],
    );
    sql(w, "INSERT INTO runs SELECT * FROM second", []);
    sql(w, "DROP TABLE second", []);
}

#[tokio::test]
async fn this_run_press_grants_only_the_waiting_call() {
    let p = state_of(asking());
    // Two cards of the very same call. The first is allowed once, which leaves a session grant,
    // and a resume copies it to the session that carries the run on.
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_A));
    approve(&p.w, &first);
    p.w.store
        .create_session("sess-resumed", None, "vm2", "ws", "storage-default")
        .unwrap();
    p.w.store.set_run_session_id(RUN, "sess-resumed").unwrap();
    p.w.store
        .copy_session_hitl_grants(SESSION, "sess-resumed")
        .unwrap();
    assert_eq!(grants(&p.w), vec![None, None]);

    this_run(&p, &second).await;
    assert_eq!(
        grants(&p.w),
        Vec::<Option<String>>::new(),
        "no grant and no pass, and the older one is gone"
    );
    assert_eq!(choice_runs(&p.w), vec![RUN.to_string()]);
    let saved = choices(&p.w);
    assert_eq!(saved[0].1, space(&p.w));
    assert_eq!((saved[0].2.as_str(), saved[0].3.as_str()), (WRITE, "allow"));
    assert_eq!(saved[0].4, second);
    assert_eq!(
        decided(&p.w, &second),
        (Some("APPROVED".to_string()), Some("this_run".to_string()))
    );

    // The waiting call runs because of the choice, not because of the press.
    p.w.store.set_run_session_id(RUN, SESSION).unwrap();
    assert_runs(&write(&p.w, FILE_A));
    assert_eq!(
        last_record(&p.w),
        recorded("allowed", "saved_choice", false)
    );
    assert_eq!(grants(&p.w), Vec::<Option<String>>::new());
    sql(&p.w, "DELETE FROM tool_choices", []);
    assert_asks(&write(&p.w, FILE_A));
}

#[tokio::test]
async fn this_run_with_another_decision_is_refused_by_decide_as() {
    // A caller that is not the HTTP route, which checks this itself.
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    for decision in ["REJECTED", "AMENDED", "SUBMITTED"] {
        let mut wrong = this_run_input();
        wrong.decision = decision;
        let err = decide_as(&p.state, owner(), id(&asked), wrong)
            .await
            .expect_err(decision);
        assert!(
            matches!(err, OrchestratorError::InvalidContract(_)),
            "{err:?}"
        );
        assert_nothing_saved(&p.w, &asked);
    }
}

#[tokio::test]
async fn this_run_with_amended_args_is_400() {
    for p in [state_of(asking()), draft_asking()] {
        let asked = card(&p.w, &write(&p.w, FILE_A));
        let rule = draft_rule(&p, WRITE);
        let mut edited = this_run_input();
        edited.amended_args_json = Some(r#"{"path":"/mnt/drive9/workspace/b.txt"}"#.to_string());
        let err = decide_as(&p.state, owner(), id(&asked), edited)
            .await
            .expect_err("edits would be dropped");
        assert!(
            matches!(err, OrchestratorError::InvalidContract(_)),
            "{err:?}"
        );
        assert_nothing_saved(&p.w, &asked);
        assert_eq!(draft_rule(&p, WRITE), rule);
    }
}

#[tokio::test]
async fn other_open_card_still_needs_its_answer_after_this_run() {
    let p = state_of(asking());
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_B));
    let pressed = card(&p.w, &write(&p.w, FILE_C));
    this_run(&p, &pressed).await;
    assert_eq!(decided(&p.w, &first), (None, None));
    assert_eq!(decided(&p.w, &second), (None, None));

    approve(&p.w, &first);
    this_run(&p, &second).await;
    assert_eq!(decided(&p.w, &first).0.as_deref(), Some("APPROVED"));
    assert_eq!(decided(&p.w, &second).1.as_deref(), Some("this_run"));
}

#[tokio::test]
async fn losing_this_run_press_saves_nothing() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    approve(&p.w, &asked);
    let err = press_this_run(&p, &asked)
        .await
        .expect_err("already decided");
    assert!(
        matches!(err, OrchestratorError::ApprovalAlreadyDecided(_)),
        "{err:?}"
    );
    assert_eq!(choices(&p.w), vec![]);
    assert_eq!(decided(&p.w, &asked), (Some("APPROVED".to_string()), None));
    assert_eq!(grants(&p.w), vec![None], "the winner's grant stays");

    // "Allow for this run" and "Always deny" at once on one card: one wins.
    for _ in 0..8 {
        let p = state_of(asking());
        let asked = card(&p.w, &write(&p.w, FILE_A));
        let results: Vec<(Button, bool)> = std::thread::scope(|scope| {
            let pressers: Vec<_> = [Button::ThisRun, Button::Always(Decision::Deny)]
                .into_iter()
                .enumerate()
                .map(|(n, button)| {
                    let (store, asked) = (&p.state.store, &asked);
                    scope.spawn(move || {
                        let pressed = store.decide_approval_remembering(
                            &id(asked),
                            &id(&format!("urn:vam:token:local.vam.dev/acme/race{n}")),
                            button,
                            "reviewer",
                            LOCAL_USER_ID,
                            Some("no"),
                            None,
                            "app",
                        );
                        (button, pressed.is_ok())
                    })
                })
                .collect();
            pressers.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let winners: Vec<Button> = results
            .iter()
            .filter(|(_, won)| *won)
            .map(|(button, _)| *button)
            .collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        let (run, decision) = match winners[0] {
            Button::ThisRun => (RUN, "allow"),
            Button::Always(_) => ("", "deny"),
        };
        assert_eq!(choice_runs(&p.w), vec![run.to_string()]);
        assert_eq!(choices(&p.w)[0].3, decision);
        assert_eq!(
            decided(&p.w, &asked).1.as_deref(),
            Some(winners[0].as_str())
        );
    }
}

#[tokio::test]
async fn failed_this_run_press_saves_nothing() {
    let p = state_of(asking());
    // An earlier "Allow once" of the same call, and a saved deny, so that the press would also
    // leave a pass.
    let first = card(&p.w, &write(&p.w, FILE_A));
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let other = card(&p.w, &write(&p.w, FILE_B));
    approve(&p.w, &first);
    always(&p, &other, ScopeRule::Deny).await;
    let saved = choices(&p.w);
    let unchanged = |w: &World| {
        assert_eq!(choices(w), saved, "no choice");
        assert_eq!(grants(w), vec![None], "no pass, and the older grant");
        assert_eq!(decided(w, &asked), (None, None), "an open card");
    };

    // A stale revision.
    let mut stale = this_run_input();
    stale.expected_revision = Some(7);
    let err = decide_as(&p.state, owner(), id(&asked), stale)
        .await
        .expect_err("stale");
    assert!(
        matches!(err, OrchestratorError::StaleDecisionRevision { .. }),
        "{err:?}"
    );
    unchanged(&p.w);

    // Past the deadline.
    sql(&p.w, "UPDATE approvals SET expires_at = 1", []);
    let message = conflict(press_this_run(&p, &asked).await);
    assert!(message.contains("passed its deadline"), "{message}");
    unchanged(&p.w);
    sql(&p.w, "UPDATE approvals SET expires_at = NULL", []);

    // The choice, or the write after the pass, fails.
    for table in ["tool_choices", "workflow_outbox"] {
        sql(
            &p.w,
            &format!(
                "CREATE TRIGGER no_write BEFORE INSERT ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'no'); END"
            ),
            [],
        );
        press_this_run(&p, &asked)
            .await
            .expect_err("the write refuses");
        unchanged(&p.w);
        sql(&p.w, "DROP TRIGGER no_write", []);
    }

    // A run that has ended, whatever its state says, and then a finished one.
    sql(&p.w, "UPDATE runs SET ended_at = 1", []);
    let err = press_this_run(&p, &asked).await.expect_err("ended");
    assert!(matches!(err, OrchestratorError::NotFound(_)), "{err:?}");
    unchanged(&p.w);
    sql(
        &p.w,
        "UPDATE runs SET ended_at = NULL, state = 'SUCCEEDED'",
        [],
    );
    let message = conflict(press_this_run(&p, &asked).await);
    assert!(message.contains("finished"), "{message}");
    unchanged(&p.w);
}

#[tokio::test]
async fn same_this_run_press_keeps_one_row() {
    let p = state_of(asking());
    let first = card(&p.w, &write(&p.w, FILE_A));
    let second = card(&p.w, &write(&p.w, FILE_B));
    this_run(&p, &first).await;
    let saved = choices(&p.w);
    assert_eq!(saved.len(), 1, "{saved:?}");
    this_run(&p, &second).await;
    assert_eq!(choices(&p.w), saved, "the same id, from the first press");
    assert_eq!(saved[0].4, first);
    for asked in [&first, &second] {
        assert_eq!(decided(&p.w, asked).1.as_deref(), Some("this_run"));
    }
}

#[tokio::test]
async fn only_the_owner_can_allow_for_this_run() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    p.w.store.create_user("root", "root").unwrap();
    let admin = DeciderCaller {
        user_id: "root".to_string(),
        users_admin: true,
        ..owner()
    };
    let err = decide_as(&p.state, admin.clone(), id(&asked), this_run_input())
        .await
        .expect_err("not the owner");
    assert!(
        matches!(err, OrchestratorError::ApprovalNotFound(_)),
        "{err:?}"
    );
    assert_nothing_saved(&p.w, &asked);

    // Even an approval that names somebody else saves nothing in the owner's workspace.
    sql(
        &p.w,
        "UPDATE approvals SET owner_user_id = 'root', approver_user_id = 'root' \
         WHERE request_id = ?1",
        [&asked],
    );
    let err = decide_as(&p.state, admin, id(&asked), this_run_input())
        .await
        .expect_err("not their workspace");
    assert!(matches!(err, OrchestratorError::NotFound(_)), "{err:?}");
    assert_nothing_saved(&p.w, &asked);

    // Another person's draft run offers no button.
    let p = draft_asking();
    sql(
        &p.w,
        "UPDATE session_tool_targets SET always_offered = 0, locked_reason = ?1",
        [NOT_OWNER_DRAFT_LOCKED_REASON],
    );
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let message = conflict(press_this_run(&p, &asked).await);
    assert!(message.contains(NOT_OWNER_DRAFT_LOCKED_REASON), "{message}");
    assert_nothing_saved(&p.w, &asked);
}

#[tokio::test]
async fn slack_press_cannot_allow_for_this_run() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let slack = DeciderCaller {
        surface: "slack".to_string(),
        allow_remember: false,
        ..owner()
    };
    let err = decide_as(&p.state, slack, id(&asked), this_run_input())
        .await
        .expect_err("once only from a channel");
    assert!(
        matches!(err, OrchestratorError::PermissionDenied(_)),
        "{err:?}"
    );
    assert_nothing_saved(&p.w, &asked);
}

#[tokio::test]
async fn this_run_not_offered_is_409_with_the_reason() {
    for p in [state_of(asking()), draft_asking()] {
        flag(&p.w);
        let asked = card(&p.w, &write(&p.w, FILE_A));
        let reason = card_reason(&p.w, &asked);
        assert!(reason.starts_with("suspicious text"), "{reason}");
        let message = conflict(press_this_run(&p, &asked).await);
        assert_eq!(
            message,
            format!("{NOT_OFFERED}{reason}. Only Allow once is possible.")
        );
        assert_nothing_saved(&p.w, &asked);
        approve(&p.w, &asked);
        assert_runs(&write(&p.w, FILE_A));
    }
}

#[tokio::test]
async fn always_on_an_ask_every_time_draft_is_409() {
    let p = draft_asking();
    every_time(&p.w, "write_file");
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let every = crate::choice_use::EVERY_TIME_LOCKED_REASON;
    assert_eq!(card_reason(&p.w, &asked), every);
    let refused = format!("{NOT_OFFERED}{every}. Only Allow once is possible.");
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let message = conflict(press_as(&p, owner(), &asked, rule).await);
        assert_eq!(message, refused);
        assert_nothing_saved(&p.w, &asked);
    }
    assert_eq!(conflict(press_this_run(&p, &asked).await), refused);
    assert_nothing_saved(&p.w, &asked);
    assert_eq!(draft_rule(&p, WRITE), Some(AskRule as i32));
    approve(&p.w, &asked);
    assert_eq!(grants(&p.w), vec![Some(String::new())]);
    assert_runs(&write(&p.w, FILE_A));
    assert_asks(&write(&p.w, FILE_A));
}

#[tokio::test]
async fn always_on_an_ask_every_time_released_card_is_409() {
    let p = state_of(asking());
    every_time(&p.w, "write_file");
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let every = crate::choice_use::EVERY_TIME_LOCKED_REASON;
    assert_eq!(card_reason(&p.w, &asked), every);
    let refused = format!("{NOT_OFFERED}{every}. Only Allow once is possible.");
    for rule in [ScopeRule::Allow, ScopeRule::Deny] {
        let message = conflict(press_as(&p, owner(), &asked, rule).await);
        assert_eq!(message, refused);
        assert_nothing_saved(&p.w, &asked);
    }
    assert_eq!(conflict(press_this_run(&p, &asked).await), refused);
    assert_nothing_saved(&p.w, &asked);
    assert_eq!(choice_runs(&p.w), Vec::<String>::new());
}

#[tokio::test]
async fn card_from_before_aa2_takes_this_run_if_it_offers_always() {
    let p = state_of(asking());
    let offered = card(&p.w, &write(&p.w, FILE_A));
    this_run(&p, &offered).await;
    assert_eq!(choice_runs(&p.w), vec![RUN.to_string()]);

    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    sql(
        &p.w,
        "UPDATE approvals SET always_offered = 0, locked_reason = ?2 WHERE request_id = ?1",
        [asked.as_str(), RELEASED_LOCKED_REASON],
    );
    let message = conflict(press_this_run(&p, &asked).await);
    assert!(message.contains(RELEASED_LOCKED_REASON), "{message}");
    assert_nothing_saved(&p.w, &asked);

    // A draft card that was offered, in a chat that is paused by the time of the press: no
    // this-run row is read there, so the person's answer is a pass for the one call.
    let p = draft_asking();
    let asked = card(&p.w, &write(&p.w, FILE_A));
    flag(&p.w);
    this_run(&p, &asked).await;
    assert_eq!(grants(&p.w), vec![Some(String::new())]);
    assert_runs(&write(&p.w, FILE_A));
    let again = card(&p.w, &write(&p.w, FILE_A));
    assert_eq!(
        card_reason(&p.w, &again),
        "suspicious text in this chat: asks every time, a new chat starts clean"
    );
}

#[tokio::test]
async fn this_run_press_after_always_deny_runs_one_call() {
    // The waiting call runs in the same session, or in the one the run resumes in.
    for cold in [false, true] {
        let p = state_of(asking());
        let waiting = card(&p.w, &write(&p.w, FILE_A));
        let other = card(&p.w, &write(&p.w, FILE_B));
        always(&p, &other, ScopeRule::Deny).await;
        let deny = choices(&p.w)[0].0.clone();
        this_run(&p, &waiting).await;
        assert_eq!(grants(&p.w), vec![Some(deny)]);
        let w = if cold { resumed_world(&p.w) } else { p.w };
        assert_runs(&write(&w, FILE_A));
        assert_eq!(
            last_record(&w),
            recorded("allowed", "cedar_rule", true),
            "the person's own answer, not the choice"
        );
        assert_refused(&write(&w, FILE_A), DENIED_BY_CHOICE);
        assert_refused(&write(&w, FILE_B), DENIED_BY_CHOICE);
    }

    // Paused before the press: nothing is left behind, and the call asks.
    let p = state_of(asking());
    let waiting = card(&p.w, &write(&p.w, FILE_A));
    let other = card(&p.w, &write(&p.w, FILE_B));
    always(&p, &other, ScopeRule::Deny).await;
    flag(&p.w);
    this_run(&p, &waiting).await;
    assert_eq!(grants(&p.w), Vec::<Option<String>>::new());
    assert_asks(&write(&p.w, FILE_A));

    // A draft run reads no saved deny, so there is nothing to get past.
    let p = draft_asking();
    let asked = card(&p.w, &write(&p.w, FILE_A));
    let home = space(&p.w);
    sql(
        &p.w,
        "INSERT INTO tool_choices \
         (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
         VALUES ('chc_deny', ?1, '', ?2, 'deny', 0, 'a')",
        [home.as_str(), WRITE],
    );
    this_run(&p, &asked).await;
    assert_eq!(grants(&p.w), Vec::<Option<String>>::new());
    assert_runs(&write(&p.w, FILE_A));
}

#[tokio::test]
async fn pause_between_card_and_this_run_press_asks_once_more() {
    const SUSPICIOUS: &str =
        "suspicious text in this chat: asks every time, a new chat starts clean";
    // Released, paused before the press.
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    flag(&p.w);
    this_run(&p, &asked).await;
    assert_eq!(grants(&p.w), Vec::<Option<String>>::new());
    assert_eq!(choice_runs(&p.w), vec![RUN.to_string()]);
    let again = card(&p.w, &write(&p.w, FILE_A));
    assert_eq!(card_reason(&p.w, &again), SUSPICIOUS);

    // Released, paused after it.
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    this_run(&p, &asked).await;
    flag(&p.w);
    assert_asks(&write(&p.w, FILE_A));

    // Draft, paused before the press: the waiting call runs once.
    let p = draft_asking();
    let asked = card(&p.w, &write(&p.w, FILE_A));
    flag(&p.w);
    this_run(&p, &asked).await;
    assert_runs(&write(&p.w, FILE_A));
    assert_asks(&write(&p.w, FILE_A));
}

#[tokio::test]
async fn allow_once_beside_a_this_run_row_is_one_call() {
    for p in [state_of(asking()), draft_asking()] {
        let pressed = card(&p.w, &write(&p.w, FILE_A));
        let once = card(&p.w, &write(&p.w, FILE_B));
        let amended = card(&p.w, &write(&p.w, FILE_A));
        this_run(&p, &pressed).await;
        let row = choices(&p.w)[0].0.clone();

        approve(&p.w, &once);
        assert_eq!(grants(&p.w), vec![Some(row.clone())]);
        assert_runs(&write(&p.w, FILE_B));
        assert_eq!(last_record(&p.w), recorded("allowed", "cedar_rule", true));
        assert_eq!(grants(&p.w), Vec::<Option<String>>::new());

        // Sorted keys, as the API writes them.
        let edited = format!(r#"{{"content":"x","path":"{FILE_C}"}}"#);
        p.w.store
            .decide_approval(
                &id(&amended),
                &id("urn:vam:token:local.vam.dev/acme/amended"),
                "AMENDED",
                "reviewer",
                LOCAL_USER_ID,
                None,
                Some(&edited),
                None,
                None,
            )
            .expect("amend");
        assert_eq!(grants(&p.w), vec![Some(row)]);
        assert_runs(&write(&p.w, FILE_C));
        assert_eq!(grants(&p.w), Vec::<Option<String>>::new());

        // Once the choice is paused, the very calls allowed once ask.
        flag(&p.w);
        card(&p.w, &write(&p.w, FILE_B));
        assert_asks(&write(&p.w, FILE_C));
    }

    // "Always allow" in a draft writes the draft's rule, and leaves this run a pass, not a grant.
    let p = draft_asking();
    let pressed = card(&p.w, &write(&p.w, FILE_A));
    let other = card(&p.w, &write(&p.w, FILE_B));
    this_run(&p, &pressed).await;
    let row = choices(&p.w)[0].0.clone();
    always(&p, &other, ScopeRule::Allow).await;
    assert_eq!(grants(&p.w), vec![Some(row)]);

    // A saved deny beside the row: the pass is made over the deny, so the call runs.
    let p = state_of(asking());
    let denied = card(&p.w, &write(&p.w, FILE_A));
    let pressed = card(&p.w, &write(&p.w, FILE_B));
    let once = card(&p.w, &write(&p.w, FILE_C));
    always(&p, &denied, ScopeRule::Deny).await;
    let deny = choices(&p.w)[0].0.clone();
    this_run(&p, &pressed).await;
    assert_runs(&write(&p.w, FILE_B));
    approve(&p.w, &once);
    assert_eq!(grants(&p.w), vec![Some(deny)]);
    assert_runs(&write(&p.w, FILE_C));
    assert_refused(&write(&p.w, FILE_C), DENIED_BY_CHOICE);
}

#[tokio::test]
async fn this_run_press_leaves_the_draft_unchanged() {
    let p = draft_asking();
    let draft = || {
        crate::catalog_publish::load_agent_draft(&p.w.store, AGENT, LOCAL_USER_ID, false)
            .expect("draft")
            .permissions
    };
    let before = draft();
    let asked = card(&p.w, &write(&p.w, FILE_A));
    this_run(&p, &asked).await;
    assert_eq!(draft(), before);
    assert_eq!(
        text(
            &p.w,
            "SELECT agent_rule FROM session_tool_targets \
             WHERE session_id = ?1 AND tool_name = 'write_file'",
            [SESSION]
        )
        .as_deref(),
        Some("ask")
    );
    assert_eq!(grants(&p.w), Vec::<Option<String>>::new());
    assert_eq!(choice_runs(&p.w), vec![RUN.to_string()]);
    assert_runs(&write(&p.w, FILE_B));
    assert_eq!(
        last_record(&p.w),
        recorded("allowed", "saved_choice", false)
    );

    // The run ends, and the choice with it.
    sql(&p.w, "UPDATE runs SET state = 'SUCCEEDED'", []);
    assert_eq!(choices(&p.w), vec![]);
    assert_asks(&write(&p.w, FILE_B));
}

#[tokio::test]
async fn a_this_run_press_from_a_session_of_another_run_is_409() {
    const OTHER: &str = "urn:vam:run:local.vam.dev/acme/other";
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    // The card names a run that its session does not carry, as a forged lease would.
    second_run(&p.w, OTHER, "sess-other");
    sql(
        &p.w,
        "UPDATE approvals SET run_id = ?2 WHERE request_id = ?1",
        [asked.as_str(), OTHER],
    );
    let message = conflict(press_this_run(&p, &asked).await);
    assert!(message.contains("could not check"), "{message}");
    assert_nothing_saved(&p.w, &asked);
}

#[tokio::test]
async fn this_run_receipt_survives_the_cleanup() {
    let p = state_of(asking());
    let asked = card(&p.w, &write(&p.w, FILE_A));
    this_run(&p, &asked).await;
    assert_runs(&write(&p.w, FILE_A));
    assert_runs(&write(&p.w, FILE_B));
    p.w.store.update_run_state(RUN, "SUCCEEDED").unwrap();
    assert_eq!(count(&p.w, "SELECT COUNT(*) FROM tool_choices"), 0);

    let input = crate::receipt::gather(&p.w.store, RUN, None).unwrap();
    let receipt = crate::receipt::build(&input).unwrap().0;
    let lines = receipt["toolCalls"]["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["resolution"], "approved-for-run");
    assert_eq!(lines[0]["approvedBy"], LOCAL_USER_ID);
    assert_eq!(lines[1]["decidedBy"], "saved_choice");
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
