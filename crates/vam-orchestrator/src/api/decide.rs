//! The one way an approval is decided (NT-2.4; docs: orchestrator/notifications).
//!
//! [`decide_as`] is the body of the HTTP route `POST /v1/approvals/:id/decide`, moved here: the
//! "remember" rule write, the decision, the run state flip and the resume dispatch. It has two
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
    /// A standing rule to write with the decision (refused unless `allow_remember`).
    pub remember: Option<ScopeRule>,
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
    let token_id = ResourceId {
        urn: format!("urn:vam:token:local.vam.dev/acme/{}", uuid_like()),
    };
    // Write the agent rule first, then record the decision. A retry rewrites
    // the identical rule (no new revision) and then decides, so a partial
    // failure leaves neither a duplicate rule nor a double decision. Nothing is
    // saved unless the decision itself can still be recorded.
    let rejection_reason = match (input.remember, input.rejection_reason.is_empty()) {
        (Some(ScopeRule::Deny), true) => "Always deny".to_string(),
        _ => input.rejection_reason.clone(),
    };
    if let Some(rule) = input.remember {
        let pending = state
            .store
            .get_approval_for_owner(&request_id.urn, &caller.user_id)?;
        let can_decide = pending.published
            && pending.decision.is_none()
            && input
                .expected_revision
                .is_none_or(|expected| expected == pending.decision_revision);
        if can_decide {
            if !crate::hitl::HitlApprover::parse(&pending.approver_user_id)
                .allows_decider(&caller.user_id)
            {
                return Err(OrchestratorError::PermissionDenied(
                    "caller is not the selected HITL approver".into(),
                ));
            }
            let plan = state.store.plan_remember(&pending, &caller.user_id, rule)?;
            state.store.save_remembered_rule(&plan)?;
        }
    }
    let record = state.store.decide_approval_with_surface(
        &request_id,
        &token_id,
        decision,
        &caller.principal,
        &caller.user_id,
        if rejection_reason.is_empty() {
            None
        } else {
            Some(rejection_reason.as_str())
        },
        input.amended_args_json.as_deref(),
        input.expected_revision,
        input.response_json.as_deref(),
        &caller.surface,
    )?;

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
    let written = state
        .store
        .settle_task_row(request_id, approve, &decided_by, reason, now)
        .unwrap_or(false);
    let (change, target) = state
        .store
        .get_change_row(request_id)
        .ok()
        .flatten()
        .map(|r| (r.change, r.target))
        .unwrap_or_default();
    let answer = if approve && written {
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
    };
    state
        .store
        .replace_stored_answer(request_id, &answer.to_string())?;
    let stored = state.store.get_approval(request_id)?;
    let kind = stored.kind.clone();
    after_decision(state, record, decision, stored, kind)
}
