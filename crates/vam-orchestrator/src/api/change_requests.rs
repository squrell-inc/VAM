//! `GET /v1/change-requests` and `POST /v1/change-requests/{id}/decide`: the queue of agent
//! proposals the host sent to a person because the first approver lacked the right to apply
//! them (design: agent-proposed change card). The admin test is the one the access queue uses:
//! an org admin, or for a change that belongs to an agent's owner, only the owner.
//! Anyone else, and an unknown id, gets the same 404. Applying a change is a normal write under
//! the decider's own rights.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use crate::api::auth::{require_replay_key, AuthContext};
use crate::api::catalog_auth::require_catalog_read;
use crate::api::error::ApiError;
use crate::api::paging::{self, PageQuery};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::change_proposal::{may_decide, Approver, ChangeRow, QueueError};
use crate::error::OrchestratorError;

const REASON_MAX_CHARS: usize = 1000;

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// The row as the API shows it. `reason` is the agent's own text and is labelled as such.
fn row_json(row: &ChangeRow) -> Value {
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
        "card": crate::change_proposal::card_for(&row.change, &row.target),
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

/// `POST /v1/change-requests/{id}/decide {decision: approve|refuse, reason?}`.
pub(crate) async fn post_decide(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    require_catalog_read(&auth)?;
    // Approving writes the owner's draft permissions: it needs the draft-write gate.
    crate::api::catalog_auth::require_agent_draft_write(&auth)?;
    let _key = require_replay_key(&headers)?;
    let (approve, reason) = parse_decision(&body)?;
    let approver = Approver {
        user_id: auth.owner_user_id(),
        users_admin: auth.has_users_admin(),
        can_write_drafts: true, // checked above by `require_agent_draft_write`
    };
    match state
        .store
        .decide_queued_change(&id, &approver, approve, &reason)
    {
        Ok(row) => Ok(json_http_response(
            StatusCode::OK,
            json!({ "request": row_json(&row) }).to_string(),
        )),
        Err(QueueError::NotFound) => {
            Err(OrchestratorError::NotFound(format!("change request '{id}' not found")).into())
        }
        Err(QueueError::Closed) => Err(OrchestratorError::Conflict(format!(
            "change request '{id}' is already decided"
        ))
        .into()),
        Err(QueueError::CannotApply(why)) => {
            Err(OrchestratorError::PermissionDenied(why.to_string()).into())
        }
    }
}
