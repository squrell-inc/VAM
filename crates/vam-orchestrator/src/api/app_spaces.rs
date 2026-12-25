//! `/v1/apps/{id}/spaces`: a shared App's Spaces. The App key makes them (get-or-create by an
//! opaque ref) and reads them; the App's owner lists and reads them and cannot make or change
//! one. The personal routes never reach these Spaces (`spaces::space_for_route`).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::Router;

use crate::api::auth::AuthContext;
use crate::api::error::{json_response, ApiError};
use crate::api::spaces::space_message;
use crate::api::{ensure_ready, json_http_response, paging, AppState};
use crate::app_retention::asking::Request;
use crate::app_retention::removing::Removed;
use crate::error::OrchestratorError;
use crate::spaces::SpaceRow;

/// The owner's scope on these routes, and the App key's capabilities.
const OWNER_SCOPE: &str = "sessions:write";
const CAP_READ: &str = "spaces:read";
const CAP_CREATE: &str = "spaces:create";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/apps/{id}/spaces",
            get(list_app_spaces).post(get_or_create_app_space),
        )
        .route("/v1/apps/{id}/usage", get(app_usage))
        .route(
            "/v1/apps/{id}/spaces/{space}",
            get(get_app_space)
                .put(keep_app_space)
                .delete(delete_app_space),
        )
}

fn holds(auth: &AuthContext, scope: &str) -> bool {
    auth.key.record.scopes.iter().any(|s| s == scope)
}

/// An App key may name only its own App (the narrowing layer already refuses the rest; this is
/// the second check behind it).
fn check_own_app(auth: &AuthContext, id: &str) -> Result<(), ApiError> {
    match auth.app_key() {
        Some(own) if own != id => Err(OrchestratorError::PermissionDenied(
            crate::api::auth::APP_KEY_REFUSAL.into(),
        )
        .into()),
        _ => Ok(()),
    }
}

/// The scope a read needs: `spaces:read` for an App key, `sessions:write` for the owner.
fn authorize_read(state: &AppState, auth: &AuthContext, action: &str) -> Result<(), ApiError> {
    let scope = if auth.app_key().is_some() {
        CAP_READ
    } else {
        OWNER_SCOPE
    };
    state.pdp.authorize(auth, action, scope)?;
    Ok(())
}

fn space_json(
    state: &AppState,
    owner: &str,
    row: &SpaceRow,
) -> Result<serde_json::Value, ApiError> {
    let (_, json) = json_response(
        "vam.v1.Space",
        &space_message(row, &super::space_upgrade::VersionView::default()),
    )?;
    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
    let threads = state.store.list_thread_rows(owner, &row.space_id)?;
    let retention = match row.app_id.as_deref() {
        Some(app) => Some(state.store.app_retention(app)?),
        None => None,
    };
    let blocked = state.store.space_reap_blocked(&row.space_id)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("keep".into(), row.keep.into());
        object.insert("reapBlocked".into(), blocked.into());
        let expires = retention
            .and_then(|r| r.expires_at(row.last_active_at, row.keep))
            .filter(|_| !blocked);
        object.insert(
            "expiresAt".into(),
            expires.map_or(serde_json::Value::Null, |t| t.into()),
        );
        object.insert(
            "threads".into(),
            threads
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "threadId": t.thread_id,
                        "spaceId": t.space_id,
                        "name": t.label,
                        "createdAt": t.created_at,
                    })
                })
                .collect(),
        );
    }
    Ok(value)
}

/// A list row: the Space message plus `keep`, `expiresAt` and `reapBlocked` (no threads), so a
/// list shows when each Space may expire without one read per Space.
fn space_row_json(
    state: &AppState,
    retention: &crate::app_retention::Retention,
    row: &SpaceRow,
) -> Result<serde_json::Value, ApiError> {
    let (_, json) = json_response(
        "vam.v1.Space",
        &space_message(row, &super::space_upgrade::VersionView::default()),
    )?;
    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
    let blocked = state.store.space_reap_blocked(&row.space_id)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("keep".into(), row.keep.into());
        object.insert("reapBlocked".into(), blocked.into());
        let expires = retention
            .expires_at(row.last_active_at, row.keep)
            .filter(|_| !blocked);
        object.insert(
            "expiresAt".into(),
            expires.map_or(serde_json::Value::Null, |t| t.into()),
        );
    }
    Ok(value)
}

async fn list_app_spaces(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    Query(page): Query<paging::PageQuery>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    let id = id.trim().to_string();
    check_own_app(&auth, &id)?;
    authorize_read(&state, &auth, "ListAppSpaces")?;
    let size = page.size()?;
    let after = paging::pair_cursor(page.cursor("app-spaces")?)?;
    let mut rows = state
        .store
        .list_app_spaces(auth.owner_user_id(), &id, after, size + 1)?;
    let more = rows.len() > size;
    rows.truncate(size);
    let next_page_token = match (more, rows.last()) {
        (true, Some(last)) => paging::token(
            "app-spaces",
            &[last.created_at.to_string(), last.space_id.clone()],
        ),
        _ => String::new(),
    };
    let retention = state.store.app_retention(&id)?;
    let spaces = rows
        .iter()
        .map(|row| space_row_json(&state, &retention, row))
        .collect::<Result<Vec<_>, _>>()?;
    let body = serde_json::json!({ "spaces": spaces, "nextPageToken": next_page_token });
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

async fn get_app_space(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((id, space)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    let id = id.trim().to_string();
    check_own_app(&auth, &id)?;
    authorize_read(&state, &auth, "GetAppSpace")?;
    let row = state
        .store
        .get_app_space(auth.owner_user_id(), &id, space.trim())?;
    let value = space_json(&state, auth.owner_user_id(), &row)?;
    Ok(json_http_response(StatusCode::OK, value.to_string()))
}

/// `POST /v1/apps/{id}/spaces {ref, label?}`: the Space of this ref, made on first use (201) and
/// returned after (200). Only the App key calls it. With `spaces:create` an unknown ref is made;
/// with `spaces:read` alone it is 404. The ref is never stored, logged or returned.
async fn get_or_create_app_space(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    let id = id.trim().to_string();
    check_own_app(&auth, &id)?;
    if auth.app_key().is_none() {
        return Err(OrchestratorError::PermissionDenied(
            "only an App key makes or looks up an App's Spaces by ref; the owner reads them".into(),
        )
        .into());
    }
    let may_create = holds(&auth, CAP_CREATE);
    if !may_create && !holds(&auth, CAP_READ) {
        return Err(OrchestratorError::PermissionDenied(format!(
            "missing required capability '{CAP_CREATE}'"
        ))
        .into());
    }
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| OrchestratorError::InvalidContract(format!("invalid JSON body: {e}")))?;
    let raw_ref = value
        .get("ref")
        .and_then(|v| v.as_str())
        .ok_or_else(|| OrchestratorError::InvalidContract("ref is required".into()))?;
    let label = match value.get("label").and_then(|v| v.as_str()) {
        Some(l) if !l.trim().is_empty() => crate::spaces::clean_label(l, crate::spaces::UNTITLED)?,
        _ => crate::spaces::UNTITLED.to_string(),
    };
    let (row, made) = state.store.get_or_create_app_space(
        auth.owner_user_id(),
        &id,
        raw_ref,
        &label,
        may_create,
    )?;
    let code = if made {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let value = space_json(&state, auth.owner_user_id(), &row)?;
    Ok(json_http_response(code, value.to_string()))
}

/// `PUT /v1/apps/{id}/spaces/{space} {keep}`: keeps (or stops keeping) one of the App's Spaces.
/// Only the App key with `spaces:create` calls it, so an integrator can hold a customer's
/// history without asking the App's owner.
async fn keep_app_space(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((id, space)): Path<(String, String)>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    let id = id.trim().to_string();
    check_own_app(&auth, &id)?;
    if auth.app_key().is_none() || !holds(&auth, CAP_CREATE) {
        return Err(OrchestratorError::PermissionDenied(format!(
            "only an App key with '{CAP_CREATE}' keeps a Space"
        ))
        .into());
    }
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| OrchestratorError::InvalidContract(format!("invalid JSON body: {e}")))?;
    let keep = value.get("keep").and_then(|v| v.as_bool()).ok_or_else(|| {
        OrchestratorError::InvalidContract("keep (true or false) is required".into())
    })?;
    let row = state
        .store
        .set_app_space_keep(auth.owner_user_id(), &id, space.trim(), keep)?;
    let value = space_json(&state, auth.owner_user_id(), &row)?;
    Ok(json_http_response(StatusCode::OK, value.to_string()))
}

#[derive(serde::Deserialize)]
struct DeleteQuery {
    #[serde(rename = "appData")]
    app_data: Option<String>,
}

/// `DELETE /v1/apps/{id}/spaces/{space}?appData=keep|delete`: erases the Space at once (rows and
/// workspace tree), or with `keep` everything but its apps with data. The App key needs
/// `spaces:create`; the App's owner may also erase. 409 while a run is live, or when the Space has
/// an app with data and the caller did not choose (DS-R432 to R435, DS-R445, DS-R446).
async fn delete_app_space(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((id, space)): Path<(String, String)>,
    Query(q): Query<DeleteQuery>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    let id = id.trim().to_string();
    check_own_app(&auth, &id)?;
    if auth.app_key().is_some() {
        if !holds(&auth, CAP_CREATE) {
            return Err(OrchestratorError::PermissionDenied(format!(
                "missing required capability '{CAP_CREATE}'"
            ))
            .into());
        }
    } else {
        state.pdp.authorize(&auth, "DeleteAppSpace", OWNER_SCOPE)?;
    }
    let space = space.trim().to_string();
    let ask = Request {
        owner: auth.owner_user_id().to_string(),
        app_id: id,
        space_id: space.clone(),
        app_data: q.app_data,
    };
    let done = crate::api::page_data::changes(&state)
        .remove_space(ask)
        .await;
    let body = match done {
        Ok(Removed::Deleted) => serde_json::json!({ "spaceId": space, "deleted": true }),
        Ok(Removed::Emptied { apps_kept }) => serde_json::json!({
            "spaceId": space, "deleted": false, "emptied": true, "appsKept": apps_kept,
        }),
        Err(not_removed) => {
            let reply = not_removed.reply(&state.store, auth.owner_user_id())?;
            return Ok(crate::api::page_calls::reply_response(reply));
        }
    };
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

#[derive(serde::Deserialize)]
struct UsageQuery {
    #[serde(rename = "spaceId")]
    space_id: Option<String>,
    since: Option<i64>,
    until: Option<i64>,
}

/// `GET /v1/apps/{id}/usage?spaceId=&since=&until=`: runs, tokens and spend per Space of the
/// App, from the run metering already kept. Read-only: the App key (`spaces:read`) or the owner.
/// VAM enforces no per-Space cap; this lets a client bill or cap its own customers.
async fn app_usage(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    Query(q): Query<UsageQuery>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    let id = id.trim().to_string();
    check_own_app(&auth, &id)?;
    authorize_read(&state, &auth, "GetAppUsage")?;
    let rows = state.store.app_usage(
        auth.owner_user_id(),
        &id,
        q.space_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        q.since,
        q.until,
    )?;
    let spaces: Vec<serde_json::Value> = rows
        .iter()
        .map(|u| {
            serde_json::json!({
                "spaceId": u.space_id,
                "runs": u.runs,
                "promptTokens": u.prompt_tokens,
                "completionTokens": u.completion_tokens,
                "spendMicro": u.spend_micro,
                "erased": u.erased,
            })
        })
        .collect();
    Ok(json_http_response(
        StatusCode::OK,
        serde_json::json!({ "appId": id, "spaces": spaces }).to_string(),
    ))
}
