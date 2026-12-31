//! The confirm of an outside-effect action (OA-R18 to OA-R28, design `pages-actions.md` sections
//! 4 and 5).
//!
//! [`confirm`] takes the owner's decision on a confirm the start route wrote:
//!
//! 1. Who and what: an unknown confirm id, another page's, a deleted page or Space, or any
//!    caller who is not the owner gets one 404 body and nothing changes (OA-R25, OA-R33).
//! 2. When: a confirm past `expires_at` is set `expired` and answered 410 (OA-R24); one already
//!    decided is answered 409 (OA-R26). Every decision is one conditional UPDATE on
//!    `awaiting_confirm`, so of two racing decisions exactly one wins and sends.
//! 3. `cancel` sets `cancelled` and sends nothing (OA-R18).
//! 4. `confirm`, inside the Space's turn: the Space's live session (`ensure_session_for`, as a
//!    page-app call takes it). An app session has no run, so a system run for the agent is bound
//!    to it and the session's targets are assembled for that agent; a run's session uses its run.
//!    Each confirm presents its own attempt lease (step [`OUTSIDE_ACTION_STEP`]). vamd sends a
//!    host-started `ToolIntentRequest` through the session's policy, caller the session owner
//!    (the page owner), with the catalog digest as the script digest and `call_id` the confirm
//!    id (OA-R19). AUTHORIZED runs the host tool with the token through the effect journal, whose
//!    idempotency key derives from the run and the confirm id (OA-R20). SUSPENDED raises a
//!    normal approval request and answers `pending_approval` (OA-R21); [`after_approval`] runs
//!    the tool once on approve and sets `denied` on deny, amend or timeout (OA-R31). A denial is
//!    `denied` (OA-R22); a session that cannot start or a tool call that fails is `failed`
//!    (OA-R23, OA-R32).
//! 5. The row keeps how it ended (OA-R28); the decision row and the journal row stay, so the
//!    system run's receipt lists the call. A journal row past `intended` is answered from the
//!    journal and never sent again, also after the session or VM ended (OA-R27).
//!
//! The MCP or broker call runs in vamd (`host_tools`), with vamd's own HTTP client and the
//! owner's connection token from the vault. It does not go through the guest's port-54 egress
//! proxy, so the deny-all egress authorizer of an app session does not apply to it.

use std::sync::Arc;

use serde_json::{json, Value};
use vam_spec::v1::tool_intent_response::Disposition;
use vam_spec::v1::{
    ExecuteHostToolRequest, ExecutionLease, ResourceId, ResourceRef, RunSpec, SignedEnvelope,
    ToolIntentRequest,
};

use crate::app_call::storage_unavailable;
use crate::error::OrchestratorError;
use crate::manager::SessionManager;
use crate::outside_action::{forget_args, now_secs, take_args};
use crate::page_calls::{status, OutsideEnd, OutsideRow, Reply};
use crate::secrets::SecretsVault;
use crate::session::ObservedState;
use crate::workflow::SqliteWorkflowStore;

/// The step id of an outside action's attempt. Approvals on this step never fail or stop the
/// run they belong to (a run's live session may be the one the action used).
pub const OUTSIDE_ACTION_STEP: &str = vam_spec::validation::RESERVED_OUTSIDE_ACTION_STEP;
/// Run ids of the system runs bound to app sessions for outside actions.
pub const SYSTEM_RUN_PREFIX: &str = "urn:vam:run:local.vam.dev/acme/oa-";
/// How long an outside action's lease lasts: past the longest approval wait.
const LEASE_SECS: i64 = 7 * 24 * 3600;
/// How long the args of a confirm that waits on an approval are kept in memory.
const APPROVAL_ARGS_KEEP_SECS: i64 = 7 * 24 * 3600;

/// What the owner decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Confirm,
    Cancel,
}

/// A decision that reached the route.
pub struct ConfirmJob {
    pub store: Arc<SqliteWorkflowStore>,
    pub manager: SessionManager,
    pub vault: Arc<SecretsVault>,
    pub page_id: String,
    /// The authenticated caller's owner id.
    pub caller: String,
    pub confirm_id: String,
    pub decision: Decision,
}

/// What the policy answered a host-started intent.
pub(crate) enum Intent {
    Authorized(SignedEnvelope),
    Suspended(String),
    Denied(String),
}

/// A session, a run and a lease ready for one call.
pub(crate) struct Prepared<C> {
    pub session_id: String,
    pub run_id: String,
    pub call: C,
}

/// Where a call resumes after an approval: the session and run that raised it.
pub(crate) struct Resume {
    pub session_id: String,
    pub run_id: String,
}

/// The side of a confirm that needs a machine, the policy and the tool. Production is
/// [`LiveHost`]; unit tests use a fake.
#[allow(async_fn_in_trait)] // crate-private seam; callers are generic, never `dyn`
pub(crate) trait ActionHost {
    type Call;
    /// The Space's turn, its live session (or a new one), the run and the lease; with `resume`,
    /// the session and run that raised the approval, never a new one. `Err` is the reason.
    async fn prepare(
        &self,
        row: &OutsideRow,
        args: &Value,
        resume: Option<Resume>,
    ) -> Result<Prepared<Self::Call>, String>;
    fn intent(&self, call: &Self::Call) -> Intent;
    /// Runs the tool with the token; `Ok` carries the bytes of the result.
    async fn execute(&self, call: &Self::Call, token: SignedEnvelope) -> Result<i64, String>;
    /// Raises the normal approval request for a suspended call.
    fn park(&self, call: &Self::Call, approval_id: &str) -> Result<(), String>;
    /// Ends the run when it is a system run of outside actions.
    fn end_run(&self, run_id: &str, ok: bool);
}

/// The one 404 body for an unknown confirm, another page's, a deleted page or Space, and every
/// caller who is not the owner (OA-R25, OA-R33).
pub fn not_found() -> Reply {
    Reply::error(
        404,
        "NotFound",
        "confirm_not_found",
        "this confirm was not found",
    )
}

fn gone() -> Reply {
    Reply::error(
        410,
        "Gone",
        "confirm_expired",
        "this confirm has expired; nothing was sent",
    )
}

fn already_decided() -> Reply {
    Reply::error(
        409,
        "Aborted",
        "already_decided",
        "this confirm was already decided; nothing more was sent",
    )
}

/// The answer to a decision on a confirm that is no longer open, or `None` while it is.
fn closed(store: &SqliteWorkflowStore, row: &OutsideRow, now: i64) -> Option<Reply> {
    match row.status.as_str() {
        status::AWAITING_CONFIRM if row.expires_at > now => None,
        status::AWAITING_CONFIRM => {
            // OA-R24: the window passed with no decision.
            let _ = store.expire_outside_action(&row.confirm_id, now);
            forget_args(&row.confirm_id);
            Some(gone())
        }
        status::EXPIRED => Some(gone()),
        _ => Some(already_decided()),
    }
}

/// Runs one decision to its answer. Every refusal is a [`Reply`].
pub async fn confirm(job: ConfirmJob) -> Reply {
    let host = LiveHost {
        store: job.store.clone(),
        manager: job.manager.clone(),
        vault: job.vault.clone(),
    };
    decide(
        &job.store,
        &host,
        &job.page_id,
        &job.caller,
        &job.confirm_id,
        job.decision,
    )
    .await
}

pub(crate) async fn decide<H: ActionHost>(
    store: &SqliteWorkflowStore,
    host: &H,
    page_id: &str,
    caller: &str,
    confirm_id: &str,
    decision: Decision,
) -> Reply {
    let row = match store.outside_row(confirm_id) {
        Ok(Some(row)) => row,
        Ok(None) => return not_found(),
        Err(_) => return storage_unavailable(),
    };
    // OA-R33: the owner only; anyone else learns nothing, not even that the confirm exists.
    if row.page_id != page_id || crate::owner::resolved_owner(caller) != row.user_id {
        return not_found();
    }
    // OA-R25: the page and its Space still exist.
    match store.get_page_any_owner(&row.page_id) {
        Ok(Some(page)) if page.space_id == row.space_id && page.owner_user_id == row.user_id => {}
        Ok(_) => return not_found(),
        Err(_) => return storage_unavailable(),
    }
    match store.get_space(&row.user_id, &row.space_id) {
        Ok(_) => {}
        Err(OrchestratorError::NotFound(_)) => return not_found(),
        Err(_) => return storage_unavailable(),
    }
    let now = now_secs();
    if let Some(reply) = closed(store, &row, now) {
        return reply;
    }
    let target = match decision {
        Decision::Cancel => status::CANCELLED,
        Decision::Confirm => status::RUNNING,
    };
    match store.decide_outside_action(confirm_id, target, now) {
        Ok(true) => {}
        // Another decision won, or the window closed in between.
        Ok(false) => {
            return match store.outside_row(confirm_id) {
                Ok(Some(row)) => closed(store, &row, now_secs()).unwrap_or_else(already_decided),
                Ok(None) => not_found(),
                Err(_) => storage_unavailable(),
            }
        }
        Err(_) => return storage_unavailable(),
    }
    if decision == Decision::Cancel {
        // OA-R18: nothing is sent.
        forget_args(confirm_id);
        let reply = Reply::ok(json!({ "status": status::CANCELLED, "record_id": row.call_id }));
        let _ = store.finish_outside_action(
            confirm_id,
            status::CANCELLED,
            &OutsideEnd {
                status: status::CANCELLED,
                reason: Some("cancelled"),
                session_id: None,
                bytes: None,
            },
            &reply,
        );
        return reply;
    }
    let Some(args) = take_args(confirm_id) else {
        // The args are kept in memory only; a vamd restart forgot them.
        return end(store, &row, status::FAILED, "args_unavailable", None, None);
    };
    run(store, host, &row, args, None).await
}

/// Writes the end of an action on its row (from `running`) and answers with it.
fn end(
    store: &SqliteWorkflowStore,
    row: &OutsideRow,
    end_status: &str,
    reason: &str,
    session_id: Option<&str>,
    bytes: Option<i64>,
) -> Reply {
    let mut body = json!({ "status": end_status, "record_id": row.call_id });
    if end_status == status::DONE {
        body["result_summary"] = Value::String(done_summary(row));
    }
    let reply = Reply::ok(body);
    let _ = store.finish_outside_action(
        &row.confirm_id,
        status::RUNNING,
        &OutsideEnd {
            status: end_status,
            reason: (end_status != status::DONE).then_some(reason),
            session_id,
            bytes,
        },
        &reply,
    );
    reply
}

/// The short summary of a done action, in vamd's words: the vendor's answer is never shown as
/// host text.
fn done_summary(row: &OutsideRow) -> String {
    let source = row
        .connection_id
        .as_deref()
        .or(row.broker_id.as_deref())
        .unwrap_or_default();
    format!("{} on {} was sent and answered", row.tool, source)
}

/// One confirmed (or approved) action from `running` to its end.
async fn run<H: ActionHost>(
    store: &SqliteWorkflowStore,
    host: &H,
    row: &OutsideRow,
    args: Value,
    resume: Option<Resume>,
) -> Reply {
    // OA-R23: no machine, nothing sent. On an approve, the system run the approval was raised
    // under ends too (`end_run` never ends a person's run).
    let resumed_run = resume.as_ref().map(|r| r.run_id.clone());
    let prepared = match host.prepare(row, &args, resume).await {
        Ok(p) => p,
        Err(reason) => {
            let reply = end(store, row, status::FAILED, &reason, None, None);
            if let Some(run_id) = resumed_run {
                host.end_run(&run_id, false);
            }
            return reply;
        }
    };
    let session = Some(prepared.session_id.as_str());
    match host.intent(&prepared.call) {
        Intent::Authorized(token) => match host.execute(&prepared.call, token).await {
            Ok(bytes) => {
                let reply = end(store, row, status::DONE, "", session, Some(bytes));
                host.end_run(&prepared.run_id, true);
                reply
            }
            // OA-R32: the journal settled the row (`failed` or `unknown`); never sent again.
            Err(reason) => {
                let reply = end(store, row, status::FAILED, &reason, session, None);
                host.end_run(&prepared.run_id, false);
                reply
            }
        },
        Intent::Suspended(approval_id) => {
            // OA-R21: the args wait with the approval; the tool runs only on approve. The row is
            // `pending_approval` before the approval is raised, so a decision made at once finds it.
            crate::outside_action::keep_args_for_approval(
                &row.confirm_id,
                now_secs() + APPROVAL_ARGS_KEEP_SECS,
                args,
            );
            let reply = Reply::ok(json!({
                "status": status::PENDING_APPROVAL,
                "approval_request_id": approval_id,
                "record_id": row.call_id,
            }));
            let _ = store.finish_outside_action(
                &row.confirm_id,
                status::RUNNING,
                &OutsideEnd {
                    status: status::PENDING_APPROVAL,
                    reason: None,
                    session_id: session,
                    bytes: None,
                },
                &reply,
            );
            if let Err(reason) = host.park(&prepared.call, &approval_id) {
                forget_args(&row.confirm_id);
                let _ = store
                    .effect_get(&prepared.run_id, &row.confirm_id)
                    .map(|r| {
                        if r.is_some_and(|r| r.state == crate::effect_store::EffectState::Intended)
                        {
                            let _ = store.effect_mark_failed(
                                &prepared.run_id,
                                &row.confirm_id,
                                "approval_not_raised",
                                None,
                            );
                        }
                    });
                let failed =
                    Reply::ok(json!({ "status": status::FAILED, "record_id": row.call_id }));
                let _ = store.finish_outside_action(
                    &row.confirm_id,
                    status::PENDING_APPROVAL,
                    &OutsideEnd {
                        status: status::FAILED,
                        reason: Some(&reason),
                        session_id: session,
                        bytes: None,
                    },
                    &failed,
                );
                host.end_run(&prepared.run_id, false);
                return failed;
            }
            reply
        }
        // OA-R22: denied, nothing sent.
        Intent::Denied(reason) => {
            let reply = end(store, row, status::DENIED, &reason, session, None);
            host.end_run(&prepared.run_id, false);
            reply
        }
    }
}

/// The outside action an approval belongs to: its row while it waits on the approval, and the
/// run its journal row is under.
fn waiting_action(store: &SqliteWorkflowStore, approval_id: &str) -> Option<(OutsideRow, String)> {
    let effect = store.effect_get_by_approval(approval_id).ok().flatten()?;
    let row = store.outside_row(&effect.call_id).ok().flatten()?;
    (row.status == status::PENDING_APPROVAL).then_some((row, effect.run_id))
}

/// `true` when `approval_id` is the approval of an outside action (the expiry sweep leaves its
/// session alone).
pub fn is_outside_action_approval(store: &SqliteWorkflowStore, approval_id: &str) -> bool {
    store
        .effect_get_by_approval(approval_id)
        .ok()
        .flatten()
        .is_some_and(|effect| store.outside_row(&effect.call_id).ok().flatten().is_some())
}

/// OA-R31: an approval that was rejected, amended or timed out. The row becomes `denied`, the
/// journal row `failed`, nothing is sent. Returns the system run to end, if any.
fn settle_refused(
    store: &SqliteWorkflowStore,
    row: &OutsideRow,
    run_id: &str,
    reason: &str,
) -> bool {
    forget_args(&row.confirm_id);
    if let Ok(Some(effect)) = store.effect_get(run_id, &row.confirm_id) {
        if effect.state == crate::effect_store::EffectState::Intended {
            let _ = store.effect_mark_failed(run_id, &row.confirm_id, "denied", None);
        }
    }
    let reply = Reply::ok(json!({ "status": status::DENIED, "record_id": row.call_id }));
    store
        .finish_outside_action(
            &row.confirm_id,
            status::PENDING_APPROVAL,
            &OutsideEnd {
                status: status::DENIED,
                reason: Some(reason),
                session_id: None,
                bytes: None,
            },
            &reply,
        )
        .unwrap_or(false)
}

/// The expiry sweep timed `approval_id` out: the outside action waiting on it is `denied`.
pub fn after_approval_expired(store: &SqliteWorkflowStore, approval_id: &str) {
    if let Some((row, run_id)) = waiting_action(store, approval_id) {
        if settle_refused(store, &row, &run_id, "approval_expired") {
            end_system_run(store, &run_id, false);
        }
    }
}

/// A decision on `approval_id` was recorded (`decide_as`). For an outside action waiting on it:
/// approve runs the tool once in the session that raised it; anything else is `denied`.
pub async fn after_approval(
    store: Arc<SqliteWorkflowStore>,
    manager: SessionManager,
    vault: Arc<SecretsVault>,
    approval_id: String,
    decision: String,
) {
    let host = LiveHost {
        store: store.clone(),
        manager,
        vault,
    };
    let _ = after_approval_with(&store, &host, &approval_id, &decision).await;
}

pub(crate) async fn after_approval_with<H: ActionHost>(
    store: &SqliteWorkflowStore,
    host: &H,
    approval_id: &str,
    decision: &str,
) -> Option<Reply> {
    let (row, run_id) = waiting_action(store, approval_id)?;
    if decision != "APPROVED" {
        let reason = match decision {
            "REJECTED" => "approval_denied",
            "EXPIRED" => "approval_expired",
            _ => "approval_amended",
        };
        if settle_refused(store, &row, &run_id, reason) {
            host.end_run(&run_id, false);
        }
        return None;
    }
    // One run per approval: the row moves `pending_approval -> running` once.
    if !store
        .move_outside_action(
            &row.confirm_id,
            status::PENDING_APPROVAL,
            status::RUNNING,
            None,
        )
        .unwrap_or(false)
    {
        return None;
    }
    let Some(args) = take_args(&row.confirm_id) else {
        let reply = end(store, &row, status::FAILED, "args_unavailable", None, None);
        host.end_run(&run_id, false);
        return Some(reply);
    };
    let resume = row.session_id.clone().map(|session_id| Resume {
        session_id,
        run_id: run_id.clone(),
    });
    let Some(resume) = resume else {
        let reply = end(store, &row, status::FAILED, "session_ended", None, None);
        host.end_run(&run_id, false);
        return Some(reply);
    };
    Some(run(store, host, &row, args, Some(resume)).await)
}

/// Ends a system run of outside actions (never a person's run) and issues its receipt.
pub(crate) fn end_system_run(store: &SqliteWorkflowStore, run_id: &str, ok: bool) {
    if !run_id.starts_with(SYSTEM_RUN_PREFIX) {
        return;
    }
    let terminal = store
        .get_run_state(run_id)
        .is_ok_and(|state| crate::receipt::is_terminal(&state));
    if terminal {
        return;
    }
    let state = if ok { "SUCCEEDED" } else { "FAILED" };
    if let Err(e) = store.update_run_state(run_id, state) {
        tracing::warn!(run_id, "outside action run not ended: {e}");
        return;
    }
    crate::receipt::issue_receipt_logged(store, run_id, None);
}

// ---------------------------------------------------------------------------------------------
// Production host
// ---------------------------------------------------------------------------------------------

/// The node: sessions, the policy of the session, the effect journal and the host tools.
pub(crate) struct LiveHost {
    pub store: Arc<SqliteWorkflowStore>,
    pub manager: SessionManager,
    pub vault: Arc<SecretsVault>,
}

/// One prepared call. Holding it holds the Space's turn.
pub(crate) struct LiveCall {
    _turn: crate::app_queue::Turn,
    ctx: crate::security::SessionSecurityContext,
    lease: ExecutionLease,
    tool_name: String,
    script_digest: String,
    arguments: prost_types::Struct,
    skills_dir: std::path::PathBuf,
    confirm_id: String,
}

fn rid(urn: String) -> Option<ResourceId> {
    Some(ResourceId { urn })
}

/// The confirm id as a URN segment.
fn urn_segment(confirm_id: &str) -> String {
    confirm_id
        .trim_start_matches(crate::page_calls::CONFIRM_PREFIX)
        .to_ascii_lowercase()
}

/// The attempt lease of one confirm on `run_id`. Its ids derive from the confirm id, so the
/// approve path presents the same lease.
fn lease_for(run_id: &str, confirm_id: &str, expires_at: i64) -> ExecutionLease {
    let segment = urn_segment(confirm_id);
    ExecutionLease {
        run_id: rid(run_id.to_string()),
        step_id: OUTSIDE_ACTION_STEP.to_string(),
        attempt_id: rid(format!("urn:vam:attempt:local.vam.dev/acme/oa-{segment}")),
        lease_id: rid(format!("urn:vam:lease:local.vam.dev/acme/oa-{segment}")),
        lifecycle_generation: 1,
        fencing_token: vec![1],
        expires_at: Some(prost_types::Timestamp {
            seconds: expires_at,
            nanos: 0,
        }),
        idempotency_key: format!("outside-action-{segment}"),
    }
}

/// Binds a system run of the Space's agent to an app session, recorded like any run (design
/// question 4): the policy, the decision rows and the journal are keyed by a run.
fn bind_system_run(
    store: &SqliteWorkflowStore,
    session_id: &str,
    agent_urn: &str,
    space_id: &str,
    owner: &str,
    confirm_id: &str,
) -> Result<String, String> {
    let run_id = format!("{SYSTEM_RUN_PREFIX}{}", urn_segment(confirm_id));
    let spec = RunSpec {
        run_id: rid(run_id.clone()),
        agent_ref: Some(ResourceRef {
            resource_id: rid(agent_urn.to_string()),
            ..Default::default()
        }),
        space_id: space_id.to_string(),
        ..Default::default()
    };
    let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec)
        .map_err(|_| "run_not_recorded".to_string())?;
    store
        .persist_run_spec_with_owner(
            &run_id,
            &json,
            Some(session_id),
            agent_urn,
            None,
            &format!("User::\"{owner}\""),
            owner,
        )
        .map_err(|_| "run_not_recorded".to_string())?;
    Ok(run_id)
}

/// The session's catalog with the owner's MCP plan, and its targets for the run's agent, as a
/// session start writes them (`manager.rs` catalog seed). The MCP manifests go to a scratch
/// folder nobody mounts.
pub(crate) fn seed_targets(
    store: &SqliteWorkflowStore,
    session_id: &str,
    skills_dir: &std::path::Path,
) -> Result<(), String> {
    let fail = |_| "catalog_not_seeded".to_string();
    let owner = store
        .session_secret_principal(session_id)
        .map_err(|_| "catalog_not_seeded".to_string())?;
    let web_enabled = crate::web_admission::session_web_enabled(store, session_id, None);
    std::fs::create_dir_all(skills_dir).map_err(|_| "catalog_not_seeded".to_string())?;
    crate::hsp_store::seed_hsp_skills(skills_dir, store, web_enabled).map_err(fail)?;
    // No agent reads this folder, so it gets no rules for apps.
    crate::pages_skill::seed_or_log(skills_dir, "");
    let mcp_plan = crate::mcp_registry::seed_mcp_skills(skills_dir, store, session_id, &owner)
        .map_err(fail)?;
    let mut builtins = crate::session::builtin_tool_catalog();
    crate::session::gate_image_tools(&mut builtins, store, session_id);
    crate::session::gate_find_tools(&mut builtins, store, session_id);
    crate::session::gate_triage(&mut builtins, store, session_id);
    crate::session::gate_read_threads(&mut builtins, store, session_id);
    builtins.extend(crate::outbox::catalog_entries());
    builtins.push(crate::memory_tool::catalog_entry());
    builtins.push(crate::gap_notes::note_gap_catalog_entry());
    builtins.push(crate::page_publish::catalog_entry());
    let skills: Vec<_> = crate::session::parse_skills_catalog(skills_dir)
        .into_iter()
        .filter(|entry| !entry.entrypoint.starts_with("hosted:"))
        .collect();
    let hosted = store.list_hsp_catalog_entries(web_enabled).map_err(fail)?;
    let catalog = crate::session::merge_tool_catalog(builtins, skills, hosted).map_err(fail)?;
    store
        .record_tool_catalog(session_id, &catalog)
        .map_err(fail)?;
    let full = store.get_tool_catalog(session_id).map_err(fail)?;
    crate::session_targets::assemble_session_targets(store, session_id, &full, &mcp_plan)
        .map_err(fail)
}

/// The session's policy, from the same functions a session start uses (`brokers.rs`): the
/// run's agent, the session's policy and mode, the node's key for this session, the session's
/// budget and the App limit.
pub(crate) fn security_context(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<crate::security::SessionSecurityContext, String> {
    let fail = |_| "policy_unavailable".to_string();
    let identity = crate::manager::resolve_session_identity(store, session_id, "").map_err(fail)?;
    if identity.as_resolved().is_none() {
        return Err("policy_unavailable".to_string());
    }
    let agent_urn = identity.principal_urn().to_string();
    let resolved =
        crate::security::resolve_session_policy(store, session_id, identity.as_resolved())
            .map_err(fail)?;
    let budget = store.get_session_budget(session_id).unwrap_or_else(|| {
        let mut budget = vam_inference::SessionBudget::new(store.session_money_limit(session_id));
        if let Ok(owner) = store.session_owner_user_id(session_id) {
            budget = budget.with_user_id(owner);
        }
        Arc::new(budget)
    });
    #[cfg(test)]
    let key = crate::signing::NodeKeys::ephemeral().session_signing_key(session_id);
    #[cfg(not(test))]
    let key = crate::signing::session_signing_key(session_id).map_err(|_| "policy_unavailable")?;
    let mut ctx = crate::security::SessionSecurityContext::new(
        session_id.to_string(),
        agent_urn,
        &resolved.cedar,
        vam_security::PolicyMode::Enforce,
        1,
        key,
        None,
        budget,
    )
    .map_err(fail)?
    .with_policy_mode(resolved.mode);
    if let Some(gate) = crate::brokers::app_limit_for_session(store, session_id).map_err(fail)? {
        ctx = ctx.with_app_limit(gate);
    }
    Ok(ctx)
}

/// The session's catalog entry of the action's tool (`linear__save_issue` for MCP tool
/// `save_issue` of connection `linear`).
fn catalog_tool(
    store: &SqliteWorkflowStore,
    session_id: &str,
    row: &OutsideRow,
) -> Result<crate::session::ToolCatalogEntry, String> {
    let adapter = match (&row.connection_id, &row.broker_id) {
        (Some(conn), _) => vam_spec::validation::mcp_adapter_id(conn, &row.tool),
        (None, Some(broker)) => vam_spec::validation::hosted_adapter_id(broker, &row.tool),
        (None, None) => return Err("not_host_tool".to_string()),
    };
    store
        .get_tool_catalog(session_id)
        .map_err(|_| "storage_unavailable".to_string())?
        .into_iter()
        .find(|entry| entry.command == "host" && entry.entrypoint == adapter)
        .ok_or_else(|| "tool_not_in_session".to_string())
}

impl LiveHost {
    fn agent_of(&self, row: &OutsideRow) -> Result<vam_spec::v1::AgentSpec, String> {
        let space = self
            .store
            .get_space(&row.user_id, &row.space_id)
            .map_err(|_| "space_gone".to_string())?;
        let page = self
            .store
            .get_page_any_owner(&row.page_id)
            .ok()
            .flatten()
            .ok_or_else(|| "page_gone".to_string())?;
        let urn = space
            .agent_urn
            .filter(|u| !u.is_empty())
            .or_else(|| Some(page.agent_urn).filter(|u| !u.is_empty()))
            .ok_or_else(|| "agent_not_runnable".to_string())?;
        self.store
            .get_agent_visible(&urn, &row.user_id, false)
            .map_err(|_| "agent_not_runnable".to_string())
    }
}

/// The stored reason of an action the security check stopped: a fault of VAM's own is never
/// recorded as a refusal (TU-R334).
fn stopped_reason(response: &vam_spec::v1::ToolIntentResponse) -> &'static str {
    match response.error.as_ref().map(|e| e.code) {
        Some(14) => "effect_journal_unavailable",
        Some(crate::tool_failure::FAULT | crate::tool_failure::UNSENT) => "tool_failed",
        _ => "policy_denied",
    }
}

impl ActionHost for LiveHost {
    type Call = LiveCall;

    async fn prepare(
        &self,
        row: &OutsideRow,
        args: &Value,
        resume: Option<Resume>,
    ) -> Result<Prepared<LiveCall>, String> {
        let store = &self.store;
        let asked_at = crate::catalog::unix_timestamp();
        let agent = self.agent_of(row)?;
        let agent_urn = agent
            .resource_id
            .as_ref()
            .map(|r| r.urn.clone())
            .unwrap_or_default();
        // The Space's turn, as a page-app call takes it: no idle sweep or run start races it.
        let turn = crate::app_queue::queues()
            .call_turn(&row.space_id)
            .await
            .map_err(|_| "app_busy".to_string())?;
        // Its values may come from data that was deleted while this waited (DS-R330).
        if store
            .data_deleted_since(&row.page_id, asked_at)
            .map_err(|_| "storage_unavailable".to_string())?
        {
            return Err("data_deleted".to_string());
        }
        // A share may have moved the app into its own place while this waited: nothing runs in
        // the workspace that it left (team-apps TA-R8).
        let now = store.get_page_any_owner(&row.page_id);
        if now
            .map_err(|_| "storage_unavailable".to_string())?
            .is_some_and(|page| page.space_id != row.space_id)
        {
            return Err("page_gone".to_string());
        }
        let (session_id, run_id, expires_at) = match resume {
            Some(resume) => {
                // The approval was raised in this session; its grant is on it. A session that
                // ended takes the approval with it: nothing is sent.
                let live = store
                    .live_session_on_workspace(&row.space_id)
                    .map_err(|_| "storage_unavailable".to_string())?;
                if !live.is_some_and(|l| {
                    l.session_id == resume.session_id && l.state == ObservedState::Running
                }) {
                    return Err("session_ended".to_string());
                }
                let lease = lease_for(&resume.run_id, &row.confirm_id, 0);
                let expires = store
                    .attempt_expires_at(
                        &resume.run_id,
                        OUTSIDE_ACTION_STEP,
                        &lease.attempt_id.map(|a| a.urn).unwrap_or_default(),
                    )
                    .ok()
                    .flatten()
                    .ok_or_else(|| "session_ended".to_string())?;
                (resume.session_id, resume.run_id, expires)
            }
            None => {
                let target = crate::app_call::ensure_session_for(&crate::app_call::SessionNeed {
                    store,
                    manager: &self.manager,
                    space_id: &row.space_id,
                    owner: &row.user_id,
                    agent: &agent,
                    label: format!("outside-action-{}", row.confirm_id),
                    cap: crate::app_call::SESSION_CAP,
                })
                .await
                .map_err(|reply| {
                    reply
                        .error_code()
                        .unwrap_or("machine_unavailable")
                        .to_string()
                })?;
                let session_id = target.session_id;
                let origin = store
                    .session_origin(&session_id)
                    .map_err(|_| "storage_unavailable".to_string())?;
                let run_id = if origin == "app" {
                    let run_id = bind_system_run(
                        store,
                        &session_id,
                        &agent_urn,
                        &row.space_id,
                        &row.user_id,
                        &row.confirm_id,
                    )?;
                    let scratch = crate::manager::drive9_layout()
                        .session_dir(&session_id)
                        .join("outside-action-skills");
                    let seeded = {
                        let store = store.clone();
                        let session_id = session_id.clone();
                        tokio::task::spawn_blocking(move || {
                            seed_targets(&store, &session_id, &scratch)
                        })
                        .await
                        .map_err(|_| "catalog_not_seeded".to_string())?
                    };
                    if let Err(reason) = seeded {
                        end_system_run(store, &run_id, false);
                        return Err(reason);
                    }
                    run_id
                } else {
                    store
                        .find_run_id_for_session(&session_id)
                        .ok()
                        .flatten()
                        .ok_or_else(|| "no_run".to_string())?
                };
                let expires = now_secs() + LEASE_SECS;
                if store
                    .issue_lease(&lease_for(&run_id, &row.confirm_id, expires))
                    .is_err()
                {
                    end_system_run(store, &run_id, false);
                    return Err("lease_not_issued".to_string());
                }
                (session_id, run_id, expires)
            }
        };
        let fail_run = |reason: String| {
            end_system_run(store, &run_id, false);
            reason
        };
        let entry = catalog_tool(store, &session_id, row).map_err(fail_run)?;
        let ctx = security_context(store, &session_id).map_err(fail_run)?;
        let arguments = vam_spec::encoding::json_to_proto::<prost_types::Struct>(
            "google.protobuf.Struct",
            &args.to_string(),
        )
        .map_err(|_| fail_run("args_invalid".to_string()))?;
        let skills_dir = crate::manager::drive9_layout()
            .session_dir(&session_id)
            .join("materialized/skills");
        Ok(Prepared {
            session_id,
            run_id: run_id.clone(),
            call: LiveCall {
                _turn: turn,
                ctx,
                lease: lease_for(&run_id, &row.confirm_id, expires_at),
                tool_name: entry.tool_name,
                script_digest: entry.digest,
                arguments,
                skills_dir,
                confirm_id: row.confirm_id.clone(),
            },
        })
    }

    fn intent(&self, call: &LiveCall) -> Intent {
        let response = call.ctx.handle_tool_intent_request(
            &self.store,
            ToolIntentRequest {
                lease: Some(call.lease.clone()),
                tool_name: call.tool_name.clone(),
                arguments: Some(call.arguments.clone()),
                arguments_digest: None,
                script_digest: (!call.script_digest.is_empty()).then(|| vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: call.script_digest.clone(),
                }),
                call_id: call.confirm_id.clone(),
            },
        );
        if response.replayed.is_some() {
            // The journal already holds this call: it is never sent again.
            return Intent::Denied("already_sent".to_string());
        }
        match Disposition::try_from(response.disposition) {
            Ok(Disposition::Authorized) => match response.capability_token {
                Some(token) => Intent::Authorized(token),
                None => Intent::Denied("no_token".to_string()),
            },
            Ok(Disposition::Suspended) => match response.approval_request_id {
                Some(id) if !id.urn.is_empty() => Intent::Suspended(id.urn),
                _ => Intent::Denied("no_approval".to_string()),
            },
            _ => Intent::Denied(stopped_reason(&response).to_string()),
        }
    }

    async fn execute(&self, call: &LiveCall, token: SignedEnvelope) -> Result<i64, String> {
        let registry = crate::host_tools_fixtures::registry_for_node(
            crate::brokers::installed_mock_scripts().is_some(),
        );
        let response = call
            .ctx
            .handle_execute_host_tool(
                &self.store,
                Some(self.vault.as_ref()),
                &registry,
                &call.skills_dir,
                ExecuteHostToolRequest {
                    lease: Some(call.lease.clone()),
                    tool_name: call.tool_name.clone(),
                    arguments: Some(call.arguments.clone()),
                    capability_token: Some(token),
                    call_id: call.confirm_id.clone(),
                },
            )
            .await;
        if response.error.is_some() || response.text_result.starts_with("tool_error:") {
            return Err("tool_failed".to_string());
        }
        Ok(response.text_result.len() as i64 + response.artifact_bytes.len() as i64)
    }

    fn park(&self, call: &LiveCall, approval_id: &str) -> Result<(), String> {
        let fail = |_| "approval_not_raised".to_string();
        let segment = urn_segment(&call.confirm_id);
        // There is no guest state to resume: the checkpoint names nothing. The run is never
        // parked, so no resume reads it; the approve path runs the call from vamd.
        let checkpoint = vam_spec::v1::ArtifactRef {
            artifact_id: rid(format!("urn:vam:artifact:local.vam.dev/acme/oa-{segment}")),
            digest: Some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                    .to_string(),
            }),
            media_type: "application/octet-stream".to_string(),
            size_bytes: 0,
            uri: "memory://outside-action".to_string(),
        };
        self.store
            .record_outcome(&vam_spec::v1::TaskOutcome {
                lease: Some(call.lease.clone()),
                state: vam_spec::v1::TaskOutcomeState::Suspended as i32,
                output: None,
                output_artifacts: Vec::new(),
                continuation: Some(checkpoint.clone()),
                evidence: None,
                observed_usage: None,
                error: None,
            })
            .map_err(fail)?;
        let key = crate::error::AttemptKey {
            run_id: call
                .lease
                .run_id
                .as_ref()
                .map(|r| r.urn.clone())
                .unwrap_or_default(),
            step_id: OUTSIDE_ACTION_STEP.to_string(),
            attempt_id: call
                .lease
                .attempt_id
                .as_ref()
                .map(|a| a.urn.clone())
                .unwrap_or_default(),
        };
        self.store
            .create_approval(
                &key,
                &ResourceId {
                    urn: approval_id.to_string(),
                },
                &checkpoint,
                1,
            )
            .map(|_| ())
            .map_err(fail)
    }

    fn end_run(&self, run_id: &str, ok: bool) {
        end_system_run(&self.store, run_id, ok);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::page_calls::{NewOutsideAction, OutsideBegun};

    const OWNER: &str = "usr_owner";
    const RUN: &str = "urn:vam:run:local.vam.dev/acme/oa-test";

    struct World {
        store: SqliteWorkflowStore,
        page_id: String,
        space_id: String,
    }

    fn world() -> World {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let space = store
            .create_space(OWNER, Some("urn:vam:agent:x"), "s", "api", None)
            .unwrap();
        let page = store
            .publish_page_version(&crate::pages::NewVersion {
                owner_user_id: OWNER,
                space_id: &space.space_id,
                path: "apps/t/page.json",
                kind: "app",
                title: "Tickets",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:x",
                agent_version: "1.0.0",
                thread_id: "th_1",
                manifest_hash: "h1",
                source_manifest: None,
                run_id: "run-1",
                call_id: "call-1",
                bytes_total: 10,
                asset_count: 0,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap();
        World {
            store,
            page_id: page.page_id,
            space_id: space.space_id,
        }
    }

    /// An `awaiting_confirm` row as the start route writes it, with its args kept.
    fn start(w: &World, key: &str, ttl: i64) -> String {
        let confirm_id = crate::spaces::mint_id(crate::page_calls::CONFIRM_PREFIX);
        let begun = w
            .store
            .begin_outside_action(&NewOutsideAction {
                page_id: &w.page_id,
                version: 1,
                space_id: &w.space_id,
                user_id: OWNER,
                action: "mark_done",
                key,
                input_sha256: "h",
                input_bytes: 2,
                confirm_id: &confirm_id,
                expires_at: now_secs() + ttl,
                tool: "save_issue",
                connection_id: Some("linear"),
                broker_id: None,
                args_sha256: "a",
                response: &Reply::ok(json!({})),
            })
            .unwrap();
        assert_eq!(begun, OutsideBegun::New);
        crate::outside_action::keep_args_for_approval(
            &confirm_id,
            now_secs() + ttl,
            json!({ "id": "ENG-12" }),
        );
        confirm_id
    }

    #[derive(Clone, Copy)]
    enum Says {
        Authorized,
        Suspended,
        Denied,
    }

    /// A host whose session, policy and tool answer as told, and that counts what it did.
    struct Fake {
        session: Result<(), &'static str>,
        says: Says,
        tool: Result<i64, &'static str>,
        executed: AtomicUsize,
        parked: AtomicUsize,
        ended: AtomicUsize,
        park_fails: bool,
    }

    fn fake(
        session: Result<(), &'static str>,
        says: Says,
        tool: Result<i64, &'static str>,
    ) -> Fake {
        Fake {
            session,
            says,
            tool,
            executed: AtomicUsize::new(0),
            parked: AtomicUsize::new(0),
            ended: AtomicUsize::new(0),
            park_fails: false,
        }
    }

    impl ActionHost for Fake {
        type Call = ();
        async fn prepare(
            &self,
            _row: &OutsideRow,
            _args: &Value,
            _resume: Option<Resume>,
        ) -> Result<Prepared<()>, String> {
            self.session.map_err(str::to_string)?;
            Ok(Prepared {
                session_id: "sess-app-1".to_string(),
                run_id: RUN.to_string(),
                call: (),
            })
        }
        fn intent(&self, _call: &()) -> Intent {
            match self.says {
                Says::Authorized => Intent::Authorized(SignedEnvelope::default()),
                Says::Suspended => {
                    Intent::Suspended("urn:vam:hitl:local.vam.dev/acme/req-1".into())
                }
                Says::Denied => Intent::Denied("policy_denied".into()),
            }
        }
        async fn execute(&self, _call: &(), _token: SignedEnvelope) -> Result<i64, String> {
            self.executed.fetch_add(1, Ordering::SeqCst);
            self.tool.map_err(str::to_string)
        }
        fn park(&self, _call: &(), _approval_id: &str) -> Result<(), String> {
            self.parked.fetch_add(1, Ordering::SeqCst);
            if self.park_fails {
                return Err("approval_not_raised".to_string());
            }
            Ok(())
        }
        fn end_run(&self, _run_id: &str, _ok: bool) {
            self.ended.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn send(w: &World, host: &Fake, caller: &str, confirm_id: &str, d: Decision) -> Reply {
        decide(&w.store, host, &w.page_id, caller, confirm_id, d).await
    }

    fn status_of(w: &World, confirm_id: &str) -> String {
        w.store.outside_row(confirm_id).unwrap().unwrap().status
    }

    fn journal(w: &World, confirm_id: &str, approval: &str) {
        w.store
            .effect_begin(&crate::effect_store::NewEffect {
                run_id: RUN.to_string(),
                call_id: confirm_id.to_string(),
                parent_call_id: None,
                tool: "linear__save_issue".to_string(),
                adapter: "mcp".to_string(),
                class: crate::effect_class::EffectClass::NonIdempotent,
                idempotency_key: format!("k-{confirm_id}"),
                args_digest: "d".to_string(),
                approval_id: Some(approval.to_string()),
            })
            .unwrap();
    }

    /// OA-R25 and OA-R33: unknown, another page's, a deleted page or Space, and a caller who is
    /// not the owner all get the same 404, and the row is unchanged.
    #[tokio::test]
    async fn outside_action_confirm_unknown() {
        let w = world();
        let host = fake(Ok(()), Says::Authorized, Ok(2));
        let unknown = send(&w, &host, OWNER, "oc_nothing", Decision::Confirm).await;
        assert_eq!(unknown, not_found());
        let cid = start(&w, "k1", 300);
        for caller in ["usr_admin", "usr_other"] {
            for d in [Decision::Confirm, Decision::Cancel] {
                assert_eq!(send(&w, &host, caller, &cid, d).await, unknown);
            }
        }
        let other_page = decide(&w.store, &host, "pg_other", OWNER, &cid, Decision::Cancel).await;
        assert_eq!(other_page, unknown);
        assert_eq!(status_of(&w, &cid), status::AWAITING_CONFIRM);
        assert_eq!(host.executed.load(Ordering::SeqCst), 0);
        // The Space is gone.
        w.store
            .spaces_conn()
            .unwrap()
            .execute("DELETE FROM spaces WHERE space_id = ?1", [&w.space_id])
            .unwrap();
        assert_eq!(
            send(&w, &host, OWNER, &cid, Decision::Confirm).await,
            unknown
        );
        // The page is gone.
        let w = world();
        let cid = start(&w, "k1", 300);
        w.store.delete_page(OWNER, &w.page_id).unwrap();
        assert_eq!(
            send(&w, &host, OWNER, &cid, Decision::Confirm).await,
            unknown
        );
        assert_eq!(host.executed.load(Ordering::SeqCst), 0);
    }

    /// OA-R23: no session, nothing sent, `failed`.
    #[tokio::test]
    async fn outside_action_session_start_fails() {
        let w = world();
        let host = fake(Err("node_full"), Says::Authorized, Ok(2));
        let cid = start(&w, "k1", 300);
        let reply = send(&w, &host, OWNER, &cid, Decision::Confirm).await;
        assert_eq!(reply.http_status, 200);
        assert_eq!(reply.body["status"], "failed");
        assert!(reply.body["record_id"].as_str().unwrap().starts_with("pc_"));
        assert_eq!(host.executed.load(Ordering::SeqCst), 0);
        let conn = w.store.spaces_conn().unwrap();
        let reason: String = conn
            .query_row(
                "SELECT reason FROM page_app_calls WHERE confirm_id = ?1",
                [&cid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(reason, "node_full");
        drop(conn);
        assert_eq!(status_of(&w, &cid), status::FAILED);
    }

    /// OA-R32: the authorized call failed: `failed`, the run ended, no second try.
    #[tokio::test]
    async fn outside_action_tool_call_fails() {
        let w = world();
        let host = fake(Ok(()), Says::Authorized, Err("tool_failed"));
        let cid = start(&w, "k1", 300);
        let reply = send(&w, &host, OWNER, &cid, Decision::Confirm).await;
        assert_eq!(reply.body["status"], "failed");
        assert_eq!(status_of(&w, &cid), status::FAILED);
        assert_eq!(host.executed.load(Ordering::SeqCst), 1);
        assert_eq!(host.ended.load(Ordering::SeqCst), 1);
        assert_eq!(
            send(&w, &host, OWNER, &cid, Decision::Confirm)
                .await
                .http_status,
            409
        );
        assert_eq!(host.executed.load(Ordering::SeqCst), 1);
    }

    /// OA-R31: an approval that is denied or times out leaves the action `denied`, its journal
    /// row `failed`, and sends nothing; an approve runs it once.
    #[tokio::test]
    async fn outside_action_approval_denied_or_timed_out() {
        let w = world();
        let host = fake(Ok(()), Says::Suspended, Ok(2));
        for (key, decision) in [("k1", "REJECTED"), ("k2", "EXPIRED")] {
            let cid = start(&w, key, 300);
            let reply = send(&w, &host, OWNER, &cid, Decision::Confirm).await;
            assert_eq!(reply.body["status"], "pending_approval");
            assert!(reply.body["approval_request_id"].is_string());
            let approval = format!("urn:vam:hitl:local.vam.dev/acme/req-{key}");
            journal(&w, &cid, &approval);
            assert!(is_outside_action_approval(&w.store, &approval));
            assert!(after_approval_with(&w.store, &host, &approval, decision)
                .await
                .is_none());
            assert_eq!(status_of(&w, &cid), status::DENIED);
            let row = w.store.effect_get(RUN, &cid).unwrap().unwrap();
            assert_eq!(row.state, crate::effect_store::EffectState::Failed);
        }
        assert_eq!(host.executed.load(Ordering::SeqCst), 0);
        assert_eq!(host.parked.load(Ordering::SeqCst), 2);

        // Approve: the tool runs once, a second decision runs nothing more.
        let approving = fake(Ok(()), Says::Authorized, Ok(2));
        let cid = start(&w, "k3", 300);
        send(&w, &host, OWNER, &cid, Decision::Confirm).await;
        let approval = "urn:vam:hitl:local.vam.dev/acme/req-k3";
        journal(&w, &cid, approval);
        let done = after_approval_with(&w.store, &approving, approval, "APPROVED")
            .await
            .unwrap();
        assert_eq!(done.body["status"], "done");
        assert!(
            after_approval_with(&w.store, &approving, approval, "APPROVED")
                .await
                .is_none()
        );
        assert_eq!(approving.executed.load(Ordering::SeqCst), 1);
        assert_eq!(status_of(&w, &cid), status::DONE);
    }

    /// OA-R21: the action is `pending_approval` before its approval is raised, so a decision
    /// made at once finds it; when raising fails the action ends `failed` and its run ends.
    #[tokio::test]
    async fn outside_action_approval_not_raised_fails_the_action() {
        let w = world();
        let mut host = fake(Ok(()), Says::Suspended, Ok(2));
        host.park_fails = true;
        let cid = start(&w, "k1", 300);
        let reply = send(&w, &host, OWNER, &cid, Decision::Confirm).await;
        assert_eq!(reply.body["status"], "failed");
        assert_eq!(status_of(&w, &cid), status::FAILED);
        assert_eq!(host.ended.load(Ordering::SeqCst), 1);
        assert!(crate::outside_action::take_args(&cid).is_none());
    }

    /// OA-R23: an approve whose session cannot be had (the page was deleted) ends the action
    /// `failed` and ends the run the approval was raised under.
    #[tokio::test]
    async fn outside_action_approve_without_a_session_ends_its_run() {
        let w = world();
        let host = fake(Ok(()), Says::Suspended, Ok(2));
        let cid = start(&w, "k1", 300);
        send(&w, &host, OWNER, &cid, Decision::Confirm).await;
        let approval = "urn:vam:hitl:local.vam.dev/acme/req-k1";
        journal(&w, &cid, approval);
        let gone = fake(Err("page_gone"), Says::Authorized, Ok(2));
        let reply = after_approval_with(&w.store, &gone, approval, "APPROVED")
            .await
            .unwrap();
        assert_eq!(reply.body["status"], "failed");
        assert_eq!(status_of(&w, &cid), status::FAILED);
        assert_eq!(gone.ended.load(Ordering::SeqCst), 1);
        assert_eq!(gone.executed.load(Ordering::SeqCst), 0);
    }

    /// OA-R18, OA-R22, OA-R24, OA-R26: cancel and deny send nothing; an expired confirm is 410;
    /// a decided one is 409 and the tool ran once.
    #[tokio::test]
    async fn outside_action_decisions_are_taken_once() {
        let w = world();
        let host = fake(Ok(()), Says::Authorized, Ok(7));
        let cid = start(&w, "k1", 300);
        let done = send(&w, &host, OWNER, &cid, Decision::Confirm).await;
        assert_eq!(done.body["status"], "done");
        assert!(done.body["result_summary"].is_string());
        for d in [Decision::Confirm, Decision::Cancel] {
            let again = send(&w, &host, OWNER, &cid, d).await;
            assert_eq!(again.http_status, 409);
            assert_eq!(again.error_code(), Some("already_decided"));
        }
        assert_eq!(host.executed.load(Ordering::SeqCst), 1);

        let cancelled = start(&w, "k2", 300);
        let reply = send(&w, &host, OWNER, &cancelled, Decision::Cancel).await;
        assert_eq!(reply.body["status"], "cancelled");
        assert_eq!(status_of(&w, &cancelled), status::CANCELLED);

        let late = start(&w, "k3", -1);
        let gone = send(&w, &host, OWNER, &late, Decision::Confirm).await;
        assert_eq!(gone.http_status, 410);
        assert_eq!(status_of(&w, &late), status::EXPIRED);
        assert_eq!(
            send(&w, &host, OWNER, &late, Decision::Cancel)
                .await
                .http_status,
            410
        );

        let denying = fake(Ok(()), Says::Denied, Ok(1));
        let denied = start(&w, "k4", 300);
        let reply = send(&w, &denying, OWNER, &denied, Decision::Confirm).await;
        assert_eq!(reply.body["status"], "denied");
        assert_eq!(denying.executed.load(Ordering::SeqCst), 0);
        assert_eq!(host.executed.load(Ordering::SeqCst), 1);
    }

    /// OA-R26: of two racing decisions on one confirm, exactly one wins.
    #[test]
    fn outside_action_racing_decisions_claim_once() {
        let w = world();
        let cid = start(&w, "k1", 300);
        let now = now_secs();
        assert!(w
            .store
            .decide_outside_action(&cid, status::RUNNING, now)
            .unwrap());
        assert!(!w
            .store
            .decide_outside_action(&cid, status::RUNNING, now)
            .unwrap());
        assert!(!w
            .store
            .decide_outside_action(&cid, status::CANCELLED, now)
            .unwrap());
    }

    /// TU-R334: a check that failed inside VAM is not stored as the policy's refusal.
    #[test]
    fn a_vam_fault_is_not_policy_denied() {
        let reason = |broken: &str| {
            let (store, ctx, call) = crate::security::tests::allowed_call();
            store
                .connection
                .lock()
                .unwrap()
                .execute_batch(broken)
                .unwrap();
            stopped_reason(&ctx.handle_tool_intent_request(&store, call))
        };
        assert_eq!(reason("DROP TABLE session_tool_targets"), "tool_failed");
        assert_eq!(
            reason("DROP TABLE effect_journal"),
            "effect_journal_unavailable"
        );
        assert_eq!(reason("DELETE FROM session_tool_targets"), "policy_denied");
    }

    /// OA-R19 (security): after a confirm seeded the owner's connector tools onto an app
    /// session and bound a system run to it, guest code in that session (a page-app handler)
    /// that asks port 52 for one of those tools is refused, even under a policy that allows it.
    /// vamd's own confirm path, and a run's session, are decided by the policy as before.
    #[test]
    fn outside_action_app_session_guest_cannot_use_seeded_connector_tools() {
        let w = world();
        let app = "sess-app-guest";
        let run_session = "sess-run-guest";
        w.store
            .create_user_with_role(OWNER, "owner", crate::users::UserRole::Member)
            .unwrap();
        w.store
            .create_app_session(app, "k", "vm-app", &w.space_id, OWNER, 64)
            .unwrap();
        w.store
            .create_session(run_session, None, "vm-run", "ws-run", "default")
            .unwrap();
        let entry = crate::session::ToolCatalogEntry {
            tool_name: "linear__save_issue".to_string(),
            command: "host".to_string(),
            entrypoint: vam_spec::validation::mcp_adapter_id("linear", "save_issue"),
            digest: String::new(),
            side_effect: vam_spec::v1::SideEffectClass::MutableExternal as i32,
            skill_name: String::new(),
            approval_required: false,
            brings_outside_words: false,
        };
        let confirm_id = start(&w, "k-guest", 300);
        for session in [app, run_session] {
            let mut catalog = crate::session::builtin_tool_catalog();
            catalog.push(entry.clone());
            w.store.record_tool_catalog(session, &catalog).unwrap();
        }
        // As the confirm leaves the app session: a system run bound to it.
        let run_id = bind_system_run(
            &w.store,
            app,
            "urn:vam:agent:x",
            &w.space_id,
            OWNER,
            &confirm_id,
        )
        .unwrap();
        let ctx = |session: &str| {
            crate::security::SessionSecurityContext::new(
                session.to_string(),
                "urn:vam:agent:x".to_string(),
                "permit(principal, action, resource);",
                vam_security::PolicyMode::Enforce,
                1,
                ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
                None,
                Arc::new(vam_inference::SessionBudget::new(None)),
            )
            .unwrap()
        };
        let request = |call_id: &str| ToolIntentRequest {
            lease: Some(lease_for(&run_id, &confirm_id, now_secs() + 60)),
            tool_name: "linear__save_issue".to_string(),
            arguments: Some(prost_types::Struct::default()),
            arguments_digest: None,
            script_digest: None,
            call_id: call_id.to_string(),
        };
        let clear = || crate::connector_park::ConnectorGate::Clear;
        let disposition =
            |r: &vam_spec::v1::ToolIntentResponse| Disposition::try_from(r.disposition).unwrap();

        // The guest of the app session: refused, no token.
        let guest = crate::brokers::guest_tool_intent(&ctx(app), &w.store, request("g-1"), clear());
        assert_eq!(disposition(&guest), Disposition::Denied);
        assert!(guest.capability_token.is_none());
        assert!(crate::brokers::app_session_refuses(&w.store, app, "linear__save_issue").is_some());
        // A built-in tool of the app session is decided as before.
        assert!(crate::brokers::app_session_refuses(&w.store, app, "read_file").is_none());

        // The same policy authorizes vamd's own call after the owner confirmed (the leak the
        // guard closes), and a run's session is unchanged.
        let host = ctx(app).handle_tool_intent_request(&w.store, request("h-1"));
        assert_eq!(disposition(&host), Disposition::Authorized);
        let run =
            crate::brokers::guest_tool_intent(&ctx(run_session), &w.store, request("r-1"), clear());
        assert_eq!(disposition(&run), Disposition::Authorized);
        assert!(
            crate::brokers::app_session_refuses(&w.store, run_session, "linear__save_issue")
                .is_none()
        );
    }

    /// OA-R27: once the journal row of a confirm is `sent`, a later execute with its token is
    /// answered from the row and never sent again (the session or VM ended in between).
    #[test]
    fn outside_action_sent_journal_row_is_never_sent_again() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let secret = crate::signing::NodeKeys::ephemeral().effect_key_secret();
        let cid = "oc_sent";
        let key = crate::effect_key::derive(&secret, RUN, cid, "d").unwrap();
        store
            .effect_begin(&crate::effect_store::NewEffect {
                run_id: RUN.to_string(),
                call_id: cid.to_string(),
                parent_call_id: None,
                tool: "linear__save_issue".to_string(),
                adapter: "mcp".to_string(),
                class: crate::effect_class::EffectClass::NonIdempotent,
                idempotency_key: key,
                args_digest: "d".to_string(),
                approval_id: None,
            })
            .unwrap();
        store.effect_mark_sent(RUN, cid, 1).unwrap();
        let open = crate::effect_path::open_execute(
            &store,
            Some(&secret),
            RUN,
            cid,
            cid,
            "linear__save_issue",
            "d",
            1,
        );
        assert!(
            matches!(open, Ok(crate::effect_path::ExecuteOpen::Answer(_))),
            "a sent row is answered from the journal"
        );
    }
}
