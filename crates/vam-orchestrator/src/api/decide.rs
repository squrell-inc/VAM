//! The one way an approval is decided (NT-2.4; docs: orchestrator/notifications).
//!
//! [`decide_as`] is the body of the HTTP route `POST /v1/approvals/:id/decide`, moved here: the
//! "remember" rule or choice, the decision, the run state flip and the resume dispatch. It has two
//! callers and no copy:
//!
//! - the HTTP route, after it parsed the body, ran the policy check and the idempotency key. The
//!   surface is the client's `X-Vam-Surface` hint through `run_facts::surface_from_header`, which
//!   maps anything but `cli` and `app` to `api`: a client can never say `slack`. It passes
//!   `allow_remember: true`.
//! - the notification gateway (`notify_gateway.rs::act_on`), after its checklist. The user is the
//!   handle's user and the surface is the one stored on the handle `vamd` issued from the
//!   operator-approved manifest. It passes `allow_remember: false`.
//!
//! The approver check (`HitlApprover::allows_decider`), the gate and question validation and the
//! stored provenance (`decided_by_user_id`, `decided_surface`) are the store's
//! (`decide_approval_with_surface`) and unchanged.

use vam_security::ScopeRule;
use vam_spec::v1::ResourceId;

use super::{
    resume_run_after_approval, resume_run_after_gate, resume_run_after_rejection, uuid_like,
    AppState,
};
use crate::error::{ApprovalRecord, OrchestratorError, StoredApproval};
use crate::saved_choices::{Button, Decision};

/// Who decides, and from where. The caller builds it from what it authenticated; nothing in a
/// request body or a broker's claim reaches it.
#[derive(Debug, Clone)]
pub struct DeciderCaller {
    /// The deciding user. The store's approver check and the provenance use it.
    pub user_id: String,
    /// The principal recorded as the reviewer.
    pub principal: String,
    /// `cli`, `app`, `api` from the route; the handle's surface from the gateway.
    pub surface: String,
    /// Whether an "always allow" or "always deny" rule may be written. Only the route may. A
    /// change an agent proposed is decided only where this is true: the app and the CLI.
    pub allow_remember: bool,
    /// The key behind the route carries `users:admin`. A channel never does.
    pub users_admin: bool,
    /// The key behind the route may write an agent's draft. Applying an approved permission
    /// change writes one, so a key without it sends the change on to the queue instead.
    pub can_write_drafts: bool,
}

/// What is decided, already parsed.
#[derive(Debug, Clone)]
pub struct DecideInput {
    /// `APPROVED`, `REJECTED`, `AMENDED` or `SUBMITTED`.
    pub decision: &'static str,
    /// The button that keeps a choice or writes a standing rule (refused unless
    /// `allow_remember`).
    pub remember: Option<Button>,
    pub rejection_reason: String,
    pub amended_args_json: Option<String>,
    pub response_json: Option<String>,
    pub expected_revision: Option<i64>,
}

/// What a decision came to.
#[derive(Debug, Clone)]
pub struct Decided {
    pub record: ApprovalRecord,
    /// The approval row right after the decision, before the run resumes.
    pub stored: StoredApproval,
}

/// Decides `request_id` as `caller`. See the module docs.
pub async fn decide_as(
    state: &AppState,
    caller: DeciderCaller,
    request_id: ResourceId,
    input: DecideInput,
) -> Result<Decided, OrchestratorError> {
    if input.remember.is_some() && !caller.allow_remember {
        return Err(OrchestratorError::PermissionDenied(
            "a standing rule is set in the app or the CLI, not from here".into(),
        ));
    }
    let decision = input.decision;
    // A site for one task is decided only in Change requests, by an org admin, whoever asks here
    // (GN-R59).
    if state.store.is_task_proposal(&request_id.urn) {
        return Err(OrchestratorError::PermissionDenied(
            "An org admin decides this in Change requests.".into(),
        ));
    }
    // A background job's review gate is decided before anything is recorded: it belongs to a run
    // that has ended, so it never claims or resumes one (BG-R21).
    let review = crate::background::Decision {
        request_id: &request_id.urn,
        user_id: &caller.user_id,
        principal: &caller.principal,
        surface: &caller.surface,
        decision,
        remember: input.remember.is_some(),
        rejection_reason: &input.rejection_reason,
        expected_revision: input.expected_revision,
        response_json: input.response_json.as_deref(),
    };
    if let Some((record, stored)) = crate::background::decide(
        &state.store,
        &vam_storage::Drive9Layout::new(super::drive9_root()),
        &review,
    )? {
        return Ok(Decided { record, stored });
    }
    if !caller.allow_remember {
        if let Ok(pending) = state
            .store
            .get_approval_for_owner(&request_id.urn, &caller.user_id)
        {
            if pending.kind == crate::hitl::APPROVAL_KIND_CHANGE_PROPOSAL {
                return Err(OrchestratorError::PermissionDenied(
                    "a change an agent proposed is decided in the app or the CLI, not from here"
                        .into(),
                ));
            }
        }
    }
    check_chore(state, &caller, &request_id.urn, &input)?;
    let token_id = ResourceId {
        urn: format!("urn:vam:token:local.vam.dev/acme/{}", uuid_like()),
    };
    let rejection_reason = match (input.remember, input.rejection_reason.is_empty()) {
        (Some(Button::Always(Decision::Deny)), true) => "Always deny".to_string(),
        _ => input.rejection_reason.clone(),
    };
    // "Allow for this run", and "Always" on a released run, keep a choice, saved in the same
    // transaction as the decision. "Always" on a draft run writes the draft's rule instead.
    let mut press = None;
    if let Some(button) = input.remember {
        let pending = state
            .store
            .get_approval_for_owner(&request_id.urn, &caller.user_id)?;
        let released = pending.kind == crate::hitl::APPROVAL_KIND_TOOL_CALL
            && !crate::policy_legacy::run_pins_a_draft(&state.store, &pending.run_id)?;
        if button == Button::ThisRun && decision != "APPROVED" {
            return Err(OrchestratorError::InvalidContract(
                "Allow for this run records the decision APPROVED".into(),
            ));
        }
        if button == Button::ThisRun || released {
            // The choice is for the tool, not for one set of arguments, and the waiting call gets
            // no lasting grant, so edited arguments would be dropped. Refuse, and leave the card
            // open.
            if input.amended_args_json.is_some() {
                return Err(OrchestratorError::InvalidContract(
                    "amended_args cannot be sent with remember. Edit the arguments with decision \
                     AMENDED, or send remember without them."
                        .into(),
                ));
            }
            press = Some(button);
        }
        // Write the agent rule first, then record the decision. A retry rewrites the identical
        // rule (no new revision) and then decides, so a partial failure leaves neither a
        // duplicate rule nor a double decision. Nothing is saved unless the decision itself can
        // still be recorded.
        let can_decide = pending.published
            && pending.decision.is_none()
            && input
                .expected_revision
                .is_none_or(|expected| expected == pending.decision_revision);
        if let (true, None, Button::Always(choice)) = (can_decide, press, button) {
            if !crate::hitl::HitlApprover::parse(&pending.approver_user_id)
                .allows_decider(&caller.user_id)
            {
                return Err(OrchestratorError::PermissionDenied(
                    "caller is not the selected HITL approver".into(),
                ));
            }
            let rule = match choice {
                Decision::Allow => ScopeRule::Allow,
                Decision::Deny => ScopeRule::Deny,
            };
            let plan = state.store.plan_remember(&pending, &caller.user_id, rule)?;
            state.store.save_remembered_rule(&plan)?;
        }
    }
    let rejection_reason = Some(rejection_reason.as_str()).filter(|reason| !reason.is_empty());
    let record = match press {
        Some(button) => state.store.decide_approval_remembering(
            &request_id,
            &token_id,
            button,
            &caller.principal,
            &caller.user_id,
            rejection_reason,
            input.expected_revision,
            &caller.surface,
        )?,
        None => state.store.decide_approval_with_surface(
            &request_id,
            &token_id,
            decision,
            &caller.principal,
            &caller.user_id,
            rejection_reason,
            input.amended_args_json.as_deref(),
            input.expected_revision,
            input.response_json.as_deref(),
            &caller.surface,
        )?,
    };

    let mut stored = state.store.get_approval(&request_id.urn)?;
    let stored_kind = stored.kind.clone();
    // A proposal's answer to the agent is what the host did, not what the person clicked.
    if stored_kind == crate::hitl::APPROVAL_KIND_CHANGE_PROPOSAL
        && matches!(decision, "SUBMITTED" | "REJECTED")
    {
        let approver = crate::change_proposal::Approver {
            user_id: &caller.user_id,
            users_admin: caller.users_admin,
            can_write_drafts: caller.can_write_drafts,
        };
        let outcome = crate::change_proposal::settle(
            &state.store,
            &approver,
            &stored.request_id,
            &stored.session_id,
            stored.amended_args_json.as_deref(),
            decision,
        );
        state
            .store
            .replace_stored_answer(&request_id.urn, &outcome.to_string())?;
        stored = state.store.get_approval(&request_id.urn)?;
    }
    after_decision(state, record, decision, stored, stored_kind)
}

/// Before anything is recorded: a chore takes no standing choice (CH-R124), and a yes counts only
/// once the secret or the account is there (CH-R120, CH-R121), or while the card about another
/// agent is still true (CH-R430). A caller who may not decide this
/// card, and a card that is closed, get today's answers from the store and learn nothing here.
fn check_chore(
    state: &AppState,
    caller: &DeciderCaller,
    request_id: &str,
    input: &DecideInput,
) -> Result<(), OrchestratorError> {
    let Ok(pending) = state
        .store
        .get_approval_for_owner(request_id, &caller.user_id)
    else {
        return Ok(());
    };
    let open = pending.kind == crate::hitl::APPROVAL_KIND_CHANGE_PROPOSAL
        && pending.published
        && pending.decision.is_none()
        && input
            .expected_revision
            .is_none_or(|expected| expected == pending.decision_revision)
        && crate::hitl::HitlApprover::parse(&pending.approver_user_id)
            .allows_decider(&caller.user_id);
    if !open {
        return Ok(());
    }
    let Some(row) = state
        .store
        .get_change_row(request_id)?
        .filter(crate::change_proposal::ChangeRow::is_chore)
    else {
        return Ok(());
    };
    if input.remember.is_some() {
        return Err(OrchestratorError::InvalidContract(
            "a change the agent proposes is decided each time".into(),
        ));
    }
    if crate::change_proposal::is_approval(input.decision, input.response_json.as_deref()) {
        crate::chores::check_yes(
            &state.store,
            &row,
            caller.users_admin,
            caller.can_write_drafts,
            &pending.requested_args_json,
        )
        .map_err(OrchestratorError::Conflict)?;
    }
    Ok(())
}

/// Everything after a decision is recorded: which decisions resume the parked run, the one resume
/// it owns, and the background dispatch. Shared by [`decide_as`] and [`decide_task_park`].
fn after_decision(
    state: &AppState,
    record: ApprovalRecord,
    decision: &'static str,
    stored: StoredApproval,
    stored_kind: String,
) -> Result<Decided, OrchestratorError> {
    let is_gate = stored_kind == crate::hitl::APPROVAL_KIND_GATE;
    // An outside action's approval belongs to no parked run: it may be recorded under a
    // person's live run, and that run must never be resumed by it (OA-R21, OA-R31).
    let is_outside_action = !is_gate
        && crate::outside_action_confirm::is_outside_action_approval(
            &state.store,
            &record.request_id,
        );
    // Which decisions resume a parked run: a gate's, a tool call's and a question's answer.
    let resumes = !is_outside_action
        && (is_gate
            || matches!(decision, "APPROVED" | "AMENDED" | "REJECTED")
            || (crate::hitl::is_answer_kind(&stored_kind) && decision == "SUBMITTED"));
    // One resume per parked run. The decision that moves the run PAUSED -> RUNNING owns it. A
    // decision that finds the run already resumed (or not waiting) is recorded and starts
    // nothing: the resume in flight reads it when it builds its inputs, or tells the task about
    // it at its next resume (`resume_decisions`).
    let owns_resume = resumes && state.store.claim_parked_run(&record.run_id)?;
    if resumes && !owns_resume {
        eprintln!(
            "[orchestrator] decision {} on run {} recorded without a second resume: the run is not parked (a resume of it is in flight)",
            record.request_id, record.run_id
        );
    }

    // An outside action waiting on this approval runs once on approve, or is denied
    // (OA-R21, OA-R31). Nothing above resumed a run for it.
    if is_outside_action {
        tokio::spawn(crate::outside_action_confirm::after_approval(
            state.store.clone(),
            state.manager.clone(),
            state.vault.clone(),
            record.request_id.clone(),
            decision.to_string(),
        ));
    }

    let manager = state.manager.clone();
    let store_bg = state.store.clone();
    let record_bg = record.clone();
    let decision_bg = decision.to_string();
    let kind_bg = stored_kind;
    tokio::spawn(async move {
        if !owns_resume {
            return;
        }
        if kind_bg == crate::hitl::APPROVAL_KIND_GATE {
            if let Err(e) =
                resume_run_after_gate(manager.clone(), store_bg.clone(), record_bg.clone()).await
            {
                eprintln!("[orchestrator] resume after gate decision failed: {}", e);
                let result_json = serde_json::json!({ "error": e.to_string() }).to_string();
                let _ =
                    store_bg.complete_run_with_result(&record_bg.run_id, "FAILED", &result_json);
                let _ = manager
                    .terminate_session(record_bg.session_id.clone())
                    .await;
            }
            return;
        }
        if crate::hitl::is_answer_kind(&kind_bg) && decision_bg == "SUBMITTED" {
            if let Err(e) = super::question::resume_run_after_answer(
                manager.clone(),
                store_bg.clone(),
                record_bg.clone(),
            )
            .await
            {
                eprintln!("[orchestrator] resume after answer failed: {}", e);
                let result_json = serde_json::json!({ "error": e.to_string() }).to_string();
                let _ =
                    store_bg.complete_run_with_result(&record_bg.run_id, "FAILED", &result_json);
                let _ = manager
                    .terminate_session(record_bg.session_id.clone())
                    .await;
            }
        } else if matches!(decision_bg.as_str(), "APPROVED" | "AMENDED") {
            if let Err(e) =
                resume_run_after_approval(manager.clone(), store_bg.clone(), record_bg.clone())
                    .await
            {
                eprintln!("[orchestrator] resume after approval failed: {}", e);
                let result_json = serde_json::json!({ "error": e.to_string() }).to_string();
                let _ =
                    store_bg.complete_run_with_result(&record_bg.run_id, "FAILED", &result_json);
                // Crash/early-error paths may not have reached finalize_run_session;
                // always release the kept-alive HITL session so the workspace is not pinned.
                let _ = manager
                    .terminate_session(record_bg.session_id.clone())
                    .await;
            }
        } else if decision_bg == "REJECTED" {
            if let Err(e) =
                resume_run_after_rejection(manager.clone(), store_bg.clone(), record_bg.clone())
                    .await
            {
                eprintln!("[orchestrator] resume after rejection failed: {}", e);
                let result_json = serde_json::json!({ "error": e.to_string() }).to_string();
                let _ =
                    store_bg.complete_run_with_result(&record_bg.run_id, "FAILED", &result_json);
                let _ = manager
                    .terminate_session(record_bg.session_id.clone())
                    .await;
            }
        }
    });

    Ok(Decided { record, stored })
}

/// Settles the parked approval of a task-only proposal on behalf of the org admin who decided its
/// row in Change requests (GN-R60, GN-R61). `admin` is the authenticated decider; the approval's
/// owner (the member who ran the task) is only the key the store looks the approval up by, and the
/// decision is recorded as the admin's. `allow_written` is whether the host wrote the allow.
/// Nothing is written to any agent permission.
pub async fn decide_task_park(
    state: &AppState,
    admin: &DeciderCaller,
    request_id: &str,
    approve: bool,
    reason: &str,
) -> Result<Decided, OrchestratorError> {
    let owner = state.store.approval_owner_user_id(request_id)?;
    let id = ResourceId {
        urn: request_id.to_string(),
    };
    let token_id = ResourceId {
        urn: format!("urn:vam:token:local.vam.dev/acme/{}", uuid_like()),
    };
    let decision: &'static str = if approve { "SUBMITTED" } else { "REJECTED" };
    let response_json =
        serde_json::json!({ "decision": if approve { "approve" } else { "refuse" } }).to_string();
    let decided_by = crate::owner::resolved_owner(&admin.user_id).to_string();
    let record = state.store.decide_approval_for_task_park(
        &id,
        &token_id,
        decision,
        &admin.principal,
        &owner,
        &decided_by,
        if reason.is_empty() {
            None
        } else {
            Some(reason)
        },
        Some(response_json.as_str()),
        &admin.surface,
    )?;
    // The approval is decided and the run is not yet resumed (that is `after_decision`): write the
    // allow with the row, so the run finds it on its first retry.
    let now = crate::catalog::unix_timestamp();
    let (change, target) = state
        .store
        .get_change_row(request_id)
        .ok()
        .flatten()
        .map(|r| (r.change, r.target))
        .unwrap_or_default();
    let task_answer =
        |written: bool| task_park_answer(approve, written, &change, &target).to_string();
    // A settle error is not a lost claim: it is a server error, the claim goes back to pending
    // (by the caller) and nothing is said about the task. The answer the run reads is written
    // by the same transaction as the allow, so the two agree.
    let written = state.store.settle_task_row(
        request_id,
        approve,
        &decided_by,
        reason,
        now,
        Some(&task_answer(true)),
    )?;
    if !written {
        // Claim lost (the run ended): the run reads that nothing was allowed. A failed write
        // here must not keep the run paused, so it is logged and the run resumes.
        if let Err(e) = state
            .store
            .replace_stored_answer(request_id, &task_answer(false))
        {
            tracing::warn!("task-only answer for '{request_id}' not written: {e}");
        }
    }
    let stored = state.store.get_approval(request_id)?;
    let kind = stored.kind.clone();
    // The run still resumes, told that nothing was allowed; the caller is told the same (409).
    let decided = after_decision(state, record, decision, stored, kind)?;
    if approve && !written {
        return Err(OrchestratorError::Conflict(format!(
            "change request '{request_id}' is already decided"
        )));
    }
    Ok(decided)
}

/// The answer the run reads for a task-only proposal: what the org admin decided, and whether the
/// host wrote the allow.
fn task_park_answer(approve: bool, written: bool, change: &str, target: &str) -> serde_json::Value {
    if approve && written {
        serde_json::json!({
            "outcome": "allowed_for_task",
            "change": change,
            "target": target,
            "note": "An org admin allowed this site until the task ends. Try it again now.",
        })
    } else if approve {
        serde_json::json!({
            "outcome": "failed",
            "change": change,
            "target": target,
            "note": "The task ended before the site could be allowed, so nothing was changed.",
        })
    } else {
        serde_json::json!({
            "outcome": "refused",
            "change": change,
            "target": target,
            "note": "A person refused this change. Do not propose it again; tell the user what you need instead.",
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    use super::*;
    use crate::api::auth::ControlPlanePdp;
    use crate::change_proposal::{plan_args, RunFacts, SCOPE_LASTING, SCOPE_TASK};
    use crate::manager::SessionManager;
    use crate::secrets::SecretsVault;
    use crate::workflow::SqliteWorkflowStore;

    pub(crate) fn app(store: Arc<SqliteWorkflowStore>) -> AppState {
        let (manager, _rx) = SessionManager::new(
            store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_vm_id, _cid| -> Box<dyn vam_core::Vmm> {
                unreachable!("this test boots no VM")
            }),
        );
        AppState {
            store: store.clone(),
            vault: SecretsVault::for_tests(store),
            manager,
            pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
            listen_addr: "127.0.0.1:0".to_string(),
            draining: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(true)),
            e2e_mock_scripts: false,
        }
    }

    pub(crate) fn caller(user: &str, admin: bool) -> DeciderCaller {
        DeciderCaller {
            user_id: user.to_string(),
            principal: format!("User::\"{user}\""),
            surface: "api".to_string(),
            allow_remember: true,
            users_admin: admin,
            can_write_drafts: admin,
        }
    }

    pub(crate) fn approve() -> DecideInput {
        DecideInput {
            decision: "SUBMITTED",
            remember: None,
            rejection_reason: String::new(),
            amended_args_json: None,
            response_json: Some(r#"{"decision":"approve"}"#.to_string()),
            expected_revision: None,
        }
    }

    fn park(store: &SqliteWorkflowStore, id: &str, run: &str, scope: &str) {
        let mut planned = plan_args(
            &serde_json::json!({"change": "ALLOW_HOST", "target": "portal.vendor.com", "reason": ""}),
        )
        .expect("plan");
        planned.scope = scope.to_string();
        let requested =
            serde_json::json!({"jig": "vam.change_proposal", "data": planned.card}).to_string();
        store
            .record_published_approval_of_kind(
                id,
                run,
                crate::users::LOCAL_USER_ID,
                &requested,
                crate::hitl::APPROVAL_KIND_CHANGE_PROPOSAL,
                vam_spec::outbox::PROPOSE_CHANGE_TOOL,
            )
            .expect("park");
        let facts = RunFacts {
            requester: crate::users::LOCAL_USER_ID.into(),
            thread_id: "th".into(),
        };
        store
            .insert_change_proposal(id, run, &facts, "urn:vam:agent:h/o/a", &planned, 1)
            .expect("proposal");
    }

    #[tokio::test]
    async fn approving_a_task_row_that_cannot_settle_answers_conflict_and_writes_no_allow() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().expect("store"));
        let run = "urn:vam:run:local.vam.dev/acme/run-race";
        store
            .create_run(&ResourceId {
                urn: run.to_string(),
            })
            .expect("run");
        // The row has no session, as a row whose claim was lost to the run ending settles false.
        park(&store, "appr-race", run, SCOPE_TASK);
        assert!(store.claim_task_row("appr-race"));
        let state = app(store.clone());
        let admin = DeciderCaller {
            allow_remember: false,
            can_write_drafts: false,
            ..caller("admin", true)
        };
        let err = decide_task_park(&state, &admin, "appr-race", true, "")
            .await
            .expect_err("the approval cannot be settled");
        assert!(matches!(err, OrchestratorError::Conflict(_)), "{err:?}");
        assert!(!store.session_has_task_allow("", "portal.vendor.com"));
        assert!(store.task_hosts_for_run(run).unwrap().is_empty());
        let row = store.get_change_row("appr-race").unwrap().unwrap();
        assert_ne!(row.state, "approved");
    }

    #[tokio::test]
    async fn a_task_only_park_is_not_listed_and_cannot_be_decided_from_approvals() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().expect("store"));
        for run in [
            "urn:vam:run:local.vam.dev/acme/run-task",
            "urn:vam:run:local.vam.dev/acme/run-lasting",
        ] {
            store
                .create_run(&ResourceId {
                    urn: run.to_string(),
                })
                .expect("run");
        }
        park(
            &store,
            "appr-task",
            "urn:vam:run:local.vam.dev/acme/run-task",
            SCOPE_TASK,
        );
        park(
            &store,
            "appr-lasting",
            "urn:vam:run:local.vam.dev/acme/run-lasting",
            SCOPE_LASTING,
        );
        store
            .record_published_approval(
                "appr-tool",
                "urn:vam:run:local.vam.dev/acme/run-lasting",
                crate::users::LOCAL_USER_ID,
                "{}",
            )
            .expect("tool approval");
        let state = app(store.clone());

        let ids = |rows: Vec<StoredApproval>| -> Vec<String> {
            rows.into_iter().map(|a| a.request_id).collect()
        };
        let listed = ids(store
            .list_published_approvals_for_owner(crate::users::LOCAL_USER_ID)
            .unwrap());
        assert!(!listed.contains(&"appr-task".to_string()), "{listed:?}");
        assert!(listed.contains(&"appr-lasting".to_string()), "{listed:?}");
        assert!(listed.contains(&"appr-tool".to_string()), "{listed:?}");
        let page = ids(store
            .list_published_approvals_page_for_owner(crate::users::LOCAL_USER_ID, 10, None)
            .unwrap());
        assert_eq!(page, listed);
        // The run's own wait still sees the row.
        assert!(store
            .list_published_approvals()
            .unwrap()
            .iter()
            .any(|a| a.request_id == "appr-task"));

        for (user, admin) in [(crate::users::LOCAL_USER_ID, false), ("admin", true)] {
            let id = ResourceId {
                urn: "appr-task".to_string(),
            };
            let err = decide_as(&state, caller(user, admin), id, approve())
                .await
                .expect_err("task-only park is not decided here");
            assert!(
                matches!(&err, OrchestratorError::PermissionDenied(m)
                    if m == "An org admin decides this in Change requests."),
                "{user}: {err:?}"
            );
        }
        assert!(store
            .get_approval("appr-task")
            .expect("still there")
            .decision
            .is_none());
    }
}

#[cfg(test)]
mod press_tests;
