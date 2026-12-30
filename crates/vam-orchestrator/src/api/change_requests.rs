//! `GET /v1/change-requests` and `POST /v1/change-requests/{id}/decide`: the queue of changes the
//! host sent to a person because the one asking lacked the right to apply them: an agent's
//! proposal (design: agent-proposed change card) or the fix on a typed denial's card
//! (`denial_fix.rs`). The admin test is the one the access queue uses: an org admin, or for a
//! change that belongs to an agent's owner, only the owner. Anyone else, and an unknown id, gets
//! the same 404. Applying a change is a normal write under the decider's own rights.
//!
//! The same decide route answers the card of a denial: its id is the denial's `decisionRef`
//! (`dnl_...`), and only the refused caller may answer it, once.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use vam_spec::v1::{FixChange, FixWho, VamErrorCode};

use crate::api::auth::{require_replay_key, AuthContext};
use crate::api::catalog_auth::{require_agent_draft_write, require_catalog_read};
use crate::api::error::ApiError;
use crate::api::paging::{self, PageQuery};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::change_proposal::{
    apply_permission, may_decide, Applied, Approver, ChangeRow, QueueError, STATE_APPROVED,
    STATE_FAILED, STATE_PENDING, STATE_REFUSED,
};
use crate::denial_fix::{self, Offered};
use crate::error::OrchestratorError;

const REASON_MAX_CHARS: usize = 1000;

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// The row as the API shows it. `reason` is the agent's own text and is labelled as such.
pub(crate) fn row_json(row: &ChangeRow) -> Value {
    json!({
        "id": row.proposal_id,
        "agentUrn": row.agent_urn,
        "change": row.change,
        "target": row.target,
        "agentReason": row.reason,
        "state": row.state,
        "requester": row.requester_user_id,
        "routedTo": row.routed_to,
        "decidedBy": row.decided_by,
        "decisionReason": row.decision_reason,
        "createdAt": rfc3339(row.created_at),
        "decidedAt": row.decided_at.map(rfc3339),
        "source": row.source,
        "website": row.website,
        "forWhom": row.for_whom,
        "proposedBy": row.proposed_by,
        "card": row.card(),
    })
}

/// `GET /v1/change-requests?state&scope&pageSize&pageToken`. By default the proposals that wait
/// for the caller (`state=pending`); `scope=mine` lists the caller's own proposals instead, in
/// every state.
pub(crate) async fn get_change_requests(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(page): Query<PageQuery>,
    Query(extra): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    require_catalog_read(&auth)?;
    let filter = match extra.get("state").map(String::as_str) {
        None | Some("pending") => Some("pending"),
        Some("approved") => Some("approved"),
        Some("refused") => Some("refused"),
        Some("failed") => Some("failed"),
        Some("all") => None,
        Some(other) => {
            return Err(OrchestratorError::InvalidContract(format!(
                "state must be pending, approved, refused, failed or all, got '{other}'"
            ))
            .into())
        }
    };
    let mine = match extra.get("scope").map(String::as_str) {
        None | Some("administered") => false,
        Some("mine") => true,
        Some(other) => {
            return Err(OrchestratorError::InvalidContract(format!(
                "scope must be administered or mine, got '{other}'"
            ))
            .into())
        }
    };
    let size = page.size()?;
    let after = paging::pair_cursor(page.cursor("change-requests")?)?;
    let (user, org_admin) = (auth.owner_user_id(), auth.has_users_admin());
    let mut rows: Vec<ChangeRow> = if mine {
        state
            .store
            .list_my_changes(user, after.as_ref())?
            .into_iter()
            .filter(|r| filter.is_none_or(|f| r.state == f))
            .collect()
    } else {
        state
            .store
            .list_queued_changes(filter, after.as_ref())?
            .into_iter()
            .filter(|r| may_decide(&state.store, r, user, org_admin))
            .collect()
    };
    let more = rows.len() > size;
    rows.truncate(size);
    let next = match (more, rows.last()) {
        (true, Some(last)) => paging::token(
            "change-requests",
            &[last.created_at.to_string(), last.proposal_id.clone()],
        ),
        _ => String::new(),
    };
    Ok(json_http_response(
        StatusCode::OK,
        json!({
            "requests": rows.iter().map(row_json).collect::<Vec<_>>(),
            "pagination": { "nextPageToken": next },
        })
        .to_string(),
    ))
}

fn parse_decision(body: &str) -> Result<(bool, String), OrchestratorError> {
    let bad = |m: &str| OrchestratorError::InvalidContract(m.to_string());
    let value: Value =
        serde_json::from_str(body).map_err(|_| bad("the body must be a JSON object"))?;
    let map = value
        .as_object()
        .ok_or_else(|| bad("the body must be a JSON object"))?;
    if let Some(k) = map.keys().find(|k| *k != "decision" && *k != "reason") {
        return Err(bad(&format!("unknown field '{k}'")));
    }
    let approve = match map.get("decision").and_then(Value::as_str) {
        Some("approve") => true,
        Some("refuse") => false,
        _ => return Err(bad("decision must be approve or refuse")),
    };
    let reason = match map.get("reason") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(t)) if t.chars().count() <= REASON_MAX_CHARS => t.clone(),
        Some(Value::String(_)) => {
            return Err(bad(&format!(
                "reason is longer than {REASON_MAX_CHARS} characters"
            )))
        }
        Some(_) => return Err(bad("reason must be a string")),
    };
    Ok((approve, reason))
}

/// `POST /v1/change-requests/{id}/decide {decision: approve|refuse, reason?}`. A `dnl_` id with
/// no row yet is the fix on a denial's card, answered by its caller ([`decide_denial`]).
pub(crate) async fn post_decide(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    if id.starts_with("dnl_") {
        match state.store.get_change_row(&id)? {
            None => return decide_denial_to_end(state, auth, id, headers, body).await,
            // The caller's own card mid-answer (or stuck there): the claim decides whether this
            // click may take it over.
            Some(row)
                if row.source == denial_fix::SOURCE_DENIAL
                    && row.state == "deciding"
                    && row.requester_user_id
                        == crate::owner::resolved_owner(auth.owner_user_id()) =>
            {
                return decide_denial_to_end(state, auth, id, headers, body).await;
            }
            // The caller's own card, answered already: say so rather than "not found".
            Some(row)
                if row.source == denial_fix::SOURCE_DENIAL
                    && row.requester_user_id
                        == crate::owner::resolved_owner(auth.owner_user_id())
                    && !may_decide(
                        &state.store,
                        &row,
                        auth.owner_user_id(),
                        auth.has_users_admin(),
                    ) =>
            {
                state
                    .pdp
                    .authorize(&auth, "AnswerDenialFix", "runs:write")?;
                return Err(OrchestratorError::Conflict(format!(
                    "change request '{id}' is already decided"
                ))
                .into());
            }
            Some(_) => {}
        }
    }
    require_catalog_read(&auth)?;
    let existing = state.store.get_change_row(&id)?;
    let is_task = existing
        .as_ref()
        .is_some_and(|r| r.scope == crate::change_proposal::SCOPE_TASK);
    // Approving writes the owner's draft permissions: it needs the draft-write gate. A task-only
    // row, a secret and an account write no draft, so only `may_decide` (org admin) gates them.
    let is_chore = existing
        .as_ref()
        .is_some_and(|r| r.is_chore() && !r.is_allow_chore());
    if !is_task && !is_chore {
        require_agent_draft_write(&auth)?;
    }
    let _key = require_replay_key(&headers)?;
    let (approve, reason) = parse_decision(&body)?;
    let approver = Approver {
        user_id: auth.owner_user_id(),
        users_admin: auth.has_users_admin(),
        can_write_drafts: true, // `require_agent_draft_write` above; the other rows never read it
    };
    if let Some(row) = existing.filter(|_| is_task) {
        return decide_task(&state, &auth, &row, approve, &reason).await;
    }
    match state
        .store
        .decide_queued_change(&id, &approver, approve, &reason)
    {
        Ok(row) => Ok(answer(&row, None, false)),
        Err(QueueError::NotFound) => Err(not_found(&id).into()),
        Err(QueueError::Closed) => Err(OrchestratorError::Conflict(format!(
            "change request '{id}' is already decided"
        ))
        .into()),
        Err(QueueError::NotReady(why)) => Err(OrchestratorError::Conflict(why).into()),
        Err(QueueError::CannotApply(why)) => {
            Err(OrchestratorError::PermissionDenied(why.to_string()).into())
        }
    }
}

/// Decides a task-only row (GN5): only an org admin sees it (`may_decide`), and deciding it
/// settles the run's parked approval, so the run resumes. Approving writes the session's allow and
/// nothing to the agent's permissions.
async fn decide_task(
    state: &AppState,
    auth: &AuthContext,
    row: &ChangeRow,
    approve: bool,
    reason: &str,
) -> Result<Response, ApiError> {
    let id = &row.proposal_id;
    if !may_decide(
        &state.store,
        row,
        auth.owner_user_id(),
        auth.has_users_admin(),
    ) {
        return Err(not_found(id).into());
    }
    let closed =
        || OrchestratorError::Conflict(format!("change request '{id}' is already decided"));
    if row.state != STATE_PENDING || !state.store.claim_task_row(id) {
        return Err(closed().into());
    }
    let admin = crate::api::decide::DeciderCaller {
        user_id: auth.owner_user_id().to_string(),
        principal: auth.key.record.principal.clone(),
        surface: crate::run_facts::SURFACE_API.to_string(),
        allow_remember: false,
        users_admin: auth.has_users_admin(),
        can_write_drafts: false,
    };
    match crate::api::decide::decide_task_park(state, &admin, id, approve, reason).await {
        Ok(_) => {
            let done = state
                .store
                .get_change_row(id)?
                .ok_or_else(|| not_found(id))?;
            state.store.raise_change_decided(&done);
            Ok(answer(&done, None, false))
        }
        // The approval is closed (timed out, stopped, run ended): nothing is allowed.
        Err(
            OrchestratorError::ApprovalAlreadyDecided(_)
            | OrchestratorError::ApprovalNotFound(_)
            | OrchestratorError::Conflict(_),
        ) => {
            state.store.fail_task_row(
                id,
                "The request was no longer open when an org admin answered, so nothing was allowed.",
            );
            Err(closed().into())
        }
        Err(e) => {
            state.store.release_task_row(id);
            Err(e.into())
        }
    }
}

/// One text for every reference the caller may not use. A denial reference answers
/// `denial not found` without echoing the id, so another member's real reference and one that
/// never existed give the same body.
fn not_found(id: &str) -> OrchestratorError {
    if id.starts_with("dnl_") {
        OrchestratorError::NotFound("denial not found".into())
    } else {
        OrchestratorError::NotFound(format!("change request '{id}' not found"))
    }
}

/// The answer of a decide: the row, the form that finishes it (`next`, when one does), a host
/// sentence on what happened, and `existing` when an earlier row already covers it.
fn answer(row: &ChangeRow, note: Option<&str>, existing: bool) -> Response {
    let mut body = json!({ "request": row_json(row) });
    // A chore is approved after its value is saved, so no form is left to open.
    if let Some(next) = denial_fix::next_for_row(row).filter(|_| !row.is_chore()) {
        body["next"] = next;
    }
    if let Some(note) = note {
        body["note"] = json!(note);
    }
    if existing {
        body["existing"] = json!(true);
    }
    json_http_response(StatusCode::OK, body.to_string())
}

/// What answering a denial's card does, decided before the row is claimed.
enum Act {
    Refuse,
    /// Recorded as approved; a form of the app finishes it (`next`).
    Record,
    /// An allow written into the agent's draft with the caller's rights.
    Allow,
    /// The caller's Space moved to a released version.
    Space {
        space: String,
        version: String,
    },
    /// Someone else holds the right: a pending row for them.
    Send(FixWho),
}

fn routed_name(who: FixWho) -> &'static str {
    if who == FixWho::OrgAdmin {
        "org_admin"
    } else {
        "agent_owner"
    }
}

fn nobody() -> ApiError {
    ApiError {
        status: StatusCode::CONFLICT,
        code: VamErrorCode::FailedPrecondition,
        message: "nobody can be asked to apply this fix right now".into(),
        retryable: false,
        denials: Vec::new(),
    }
}

/// The checks a row sent to someone needs, before it is claimed: an earlier row still waiting
/// answers the repeat, nobody to ask is a 409, and too many hosts in a day a 429.
fn send_checks(
    state: &AppState,
    o: &Offered,
    who: FixWho,
    now: i64,
) -> Result<Option<ChangeRow>, ApiError> {
    if let Some(row) = state.store.waiting_denial_fix(o, now)? {
        return Ok(Some(row));
    }
    if denial_fix::recipients(&state.store, who, &o.den.agent_urn, &o.den.caller_user_id)?
        .is_empty()
    {
        return Err(nobody());
    }
    if o.change == FixChange::AllowHost
        && state.store.sent_host_fixes(o, now)? >= denial_fix::HOST_REQUESTS_PER_DAY
    {
        return Err(ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: VamErrorCode::ResourceExhausted,
            message: "too many host requests for this agent in the last 24 hours; try again later"
                .into(),
            retryable: false,
            denials: Vec::new(),
        });
    }
    Ok(None)
}

/// [`decide_denial`] in its own task: a move of the Space can wait, and a caller that goes away
/// meanwhile must not leave the card claimed.
async fn decide_denial_to_end(
    state: AppState,
    auth: AuthContext,
    id: String,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    tokio::spawn(async move { decide_denial(&state, &auth, &id, &headers, &body).await })
        .await
        .map_err(|e| OrchestratorError::Core(format!("the answer stopped before its end: {e}")))?
}

/// Answers the fix on a denial's card as its caller. Every reference that is not the caller's
/// to answer (no such row, another caller's, stale, a text-only fix) gets the same 404 as an
/// unknown id, after the same single lookup.
async fn decide_denial(
    state: &AppState,
    auth: &AuthContext,
    id: &str,
    headers: &HeaderMap,
    body: &str,
) -> Result<Response, ApiError> {
    state.pdp.authorize(auth, "AnswerDenialFix", "runs:write")?;
    let _key = require_replay_key(headers)?;
    let (approve, _reason) = parse_decision(body)?;
    let user = crate::owner::resolved_owner(auth.owner_user_id()).to_string();
    let now = crate::catalog::unix_timestamp();
    let stored = if id.len() > 256 {
        None
    } else {
        state.store.get_denial(id)?
    };
    let Some(o) = stored.and_then(|d| denial_fix::offered(d, &user, now)) else {
        return Err(not_found(id).into());
    };
    let act = if !approve {
        Act::Refuse
    } else {
        match o.change {
            FixChange::ConnectConnector => Act::Record,
            FixChange::SetSecret if o.who == FixWho::OrgAdmin && !auth.has_users_admin() => {
                Act::Send(FixWho::OrgAdmin)
            }
            FixChange::SetSecret => Act::Record,
            FixChange::EnableConnector if auth.has_users_admin() => Act::Record,
            FixChange::EnableConnector => Act::Send(FixWho::OrgAdmin),
            FixChange::AllowTool | FixChange::AllowHost => {
                // Only the draft's owner can write it; anyone else asks the owner.
                let owns = state
                    .store
                    .agent_owner_user_id(&o.den.agent_urn)
                    .is_ok_and(|owner| crate::owner::resolved_owner(&owner) == user);
                if !owns {
                    Act::Send(FixWho::AgentOwner)
                } else if require_agent_draft_write(auth).is_ok() {
                    Act::Allow
                } else {
                    return Err(OrchestratorError::PermissionDenied(
                        "this key cannot write the agent's draft permissions".into(),
                    )
                    .into());
                }
            }
            FixChange::SetSpaceVersion => match o.target.split_once('#') {
                Some((space, version)) if !space.is_empty() && !version.is_empty() => Act::Space {
                    space: space.to_string(),
                    version: version.to_string(),
                },
                _ => return Err(not_found(id).into()),
            },
            _ => return Err(not_found(id).into()),
        }
    };
    if let Act::Send(who) = act {
        if let Some(row) = send_checks(state, &o, who, now)? {
            return Ok(answer(
                &row,
                Some("Already asked. Nothing has changed yet."),
                true,
            ));
        }
    }
    let Some(claim) = state.store.claim_denial_fix(&o, now, approve)? else {
        return Err(OrchestratorError::Conflict(format!(
            "change request '{id}' is already decided"
        ))
        .into());
    };
    let settle = |state_name: &str, routed: &str| {
        state
            .store
            .settle_denial_fix(id, claim, state_name, routed, &user, now)
    };
    // Before anything was applied, a failed settle releases the claim so the card can be
    // answered again. After a permission write or a Space move the claim stays; the next click
    // making the same decision takes it over once it is stale (`CLAIM_STALE_SECS`) and redoes
    // the idempotent effect.
    let settle_or_release = |state_name: &str, routed: &str| {
        settle(state_name, routed).inspect_err(|_| state.store.release_denial_fix(id, claim))
    };
    let send = |who: FixWho| -> Result<&'static str, ApiError> {
        settle_or_release(STATE_PENDING, routed_name(who))?;
        state.store.raise_change_requested(id);
        Ok(if who == FixWho::OrgAdmin {
            "Sent to an org admin. Nothing has changed yet."
        } else {
            "Sent to the agent's owner. Nothing has changed yet."
        })
    };
    let note = match act {
        Act::Refuse => {
            settle_or_release(STATE_REFUSED, "self")?;
            "Dismissed."
        }
        Act::Record => {
            let routed = if o.who == FixWho::OrgAdmin {
                "org_admin"
            } else {
                "self"
            };
            settle_or_release(STATE_APPROVED, routed)?;
            "Finish it in the form that opens, then send your message again."
        }
        Act::Allow => {
            match apply_permission(
                &state.store,
                &o.den.agent_urn,
                o.change.as_str_name(),
                &o.target,
                &o.den.session_id,
                &user,
            ) {
                Applied::Done => {
                    settle(STATE_APPROVED, "self")?;
                    "Added to the agent's draft permissions. It takes effect on the next release of the agent, or in a draft run."
                }
                Applied::NotOwner => {
                    if denial_fix::recipients(
                        &state.store,
                        FixWho::AgentOwner,
                        &o.den.agent_urn,
                        &o.den.caller_user_id,
                    )?
                    .is_empty()
                    {
                        state.store.release_denial_fix(id, claim);
                        return Err(nobody());
                    }
                    send(FixWho::AgentOwner)?
                }
                Applied::Unnameable | Applied::Failed => {
                    settle_or_release(STATE_FAILED, "self")?;
                    "The change could not be written, so nothing was changed."
                }
            }
        }
        Act::Space { space, version } => {
            if let Err(e) =
                super::space_upgrade::move_space_to_version(state, auth, &space, &version).await
            {
                // Only a move known not to have happened frees the card. One that wrote the
                // version and failed after, or whose outcome cannot be read, keeps its claim, so
                // no later answer can contradict it; the next Fix it takes it over once stale.
                if super::space_upgrade::space_not_at_version(state, auth, &space, &version) {
                    state.store.release_denial_fix(id, claim);
                }
                return Err(e.into());
            }
            settle(STATE_APPROVED, "self")?;
            "The Space now uses the new version. Send your message again to continue."
        }
        Act::Send(who) => send(who)?,
    };
    let row = state
        .store
        .get_change_row(id)?
        .ok_or_else(|| not_found(id))?;
    Ok(answer(&row, Some(note), false))
}
