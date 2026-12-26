//! The pin routes (DB-R2 to DB-R6, DB-R8 to DB-R14): the dashboard's list of page cards, skill
//! tool cards and the Inbox. Scope `runs:write`; an App key is refused by the allowlist (no row,
//! so 403 by default); a pin the caller does not own is 404, exactly as a missing one.
//! Timestamps are unix seconds, as the Squrell-App client reads them.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::Router;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::pins::{CreatePin, NewPin, PinRow, Place, DEFAULT_SIZE, INBOX_SIZE};

const SCOPE: &str = "runs:write";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/pins", get(list_pins).post(create_pin))
        .route("/v1/pins/order", put(set_order))
        .route(
            "/v1/pins/{id}/refresh",
            axum::routing::post(super::pin_refresh::refresh_pin),
        )
        .route(
            "/v1/pins/{id}/stored-call",
            get(super::pin_stored_call::get_stored_call)
                .put(super::pin_stored_call::put_stored_call)
                .delete(super::pin_stored_call::delete_stored_call),
        )
        .route(
            "/v1/pins/{id}",
            axum::routing::patch(patch_pin).delete(delete_pin),
        )
}

pub(crate) fn missing() -> ApiError {
    OrchestratorError::NotFound("pin not found".into()).into()
}

pub(super) fn bad(msg: &str) -> ApiError {
    OrchestratorError::InvalidContract(msg.to_string()).into()
}

/// A refusal whose body `code` is the host's own word (`already_pinned`, `order_mismatch`).
pub(crate) fn typed(status: StatusCode, code: &str, message: &str) -> Response {
    json_http_response(
        status,
        json!({ "code": code, "message": format!("{code}: {message}"), "retryable": false })
            .to_string(),
    )
}

pub(super) fn parse_body(raw: &Bytes) -> Result<Value, ApiError> {
    serde_json::from_slice(raw).map_err(|_| bad("the body must be JSON"))
}

/// `toolCard` of a pin, read from the run's stored card event; `None` when the run or event is
/// gone (DB-R10, DB-R11).
pub(crate) fn tool_card_json(state: &AppState, row: &PinRow) -> Option<Value> {
    let (run, call) = (row.run_id.as_deref()?, row.call_id.as_deref()?);
    let mut ev = state.store.find_tool_card_event(run, call).ok().flatten()?;
    // A stored call's last result replaces the run's (SR-R32); a data card is re-shaped and its
    // page drawn again from it (SR-R48).
    if let Some(view) = state
        .store
        .get_stored_call(&row.pin_id)
        .ok()
        .flatten()
        .and_then(|sc| crate::stored_refresh::stored_view(&state.store, &ev.template, &sc))
    {
        ev.data = view.data;
        ev.created_at = view.at;
        if let Some(page) = view.page {
            ev.page = page;
        }
    }
    if ev.template == crate::outbox::data_card::TEMPLATE_ID {
        // The built-in data card: its template, data and drawn page, no `jig` or `ir` (SR-R47).
        return Some(json!({
            "tool": ev.tool,
            "skill": ev.skill,
            "template": ev.template,
            "data": ev.data,
            "page": ev.page,
            "runId": run,
            "callId": call,
            "createdAt": ev.created_at,
        }));
    }
    Some(json!({
        "tool": ev.tool,
        "skill": ev.skill,
        "jig": ev.jig,
        "ir": ev.ir,
        "data": ev.data,
        "runId": run,
        "callId": call,
        "createdAt": ev.created_at,
    }))
}

fn pin_json(state: &AppState, row: &PinRow) -> Value {
    let mut out = json!({
        "pinId": row.pin_id,
        "kind": row.kind,
        "cols": row.size.cols(),
        "rows": row.size.rows(),
        "size": row.size.old_name(),
        "position": row.position,
        "dashboardId": row.dashboard_id,
        "sidebar": row.sidebar_position.is_some(),
        "sidebarPosition": row.sidebar_position,
        "pinnedAt": row.pinned_at,
        "refresh": {
            "state": row.refresh_state,
            "runId": row.refresh_run_id,
            "error": row.refresh_error,
            "refreshedAt": row.refreshed_at,
        },
        "updatedAt": row.refreshed_at.unwrap_or(row.pinned_at),
    });
    if let Some(page_id) = row.page_id.as_deref() {
        if let Ok(Some(page)) = state.store.get_page(&row.user_id, page_id) {
            let mut p = super::pages::page_json(state, &page);
            p["createdAt"] = json!(page.created_at);
            p["updatedAt"] = json!(page.updated_at);
            out["page"] = p;
            out["updatedAt"] = json!(row.refreshed_at.unwrap_or(page.updated_at));
        }
    }
    if row.kind == "tool_card" {
        if let Some(card) = tool_card_json(state, row) {
            out["toolCard"] = card;
        }
    }
    out
}

fn etag_of(body: &str) -> String {
    let digest = Sha256::digest(body.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{hex}\"")
}

/// Whether the request's `If-None-Match` names the current tag (DB-R9).
fn if_none_match_hits(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|t| t.trim().trim_start_matches("W/") == etag)
        })
}

async fn list_pins(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListPins", SCOPE)?;
    let rows = state.store.list_pins(auth.owner_user_id())?;
    let body =
        json!({ "pins": rows.iter().map(|r| pin_json(&state, r)).collect::<Vec<_>>() }).to_string();
    let etag = etag_of(&body);
    let value = HeaderValue::from_str(&etag)
        .map_err(|_| OrchestratorError::Core("etag is not a header value".into()))?;
    let matches = if_none_match_hits(&headers, &etag);
    let mut resp = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        json_http_response(StatusCode::OK, body)
    };
    resp.headers_mut().insert(header::ETAG, value);
    Ok(resp)
}

/// The tool call's arguments from the run's thread log, copied byte-exact (DB-R6). `None` when
/// the log does not hold the call (nothing is invented).
async fn logged_arguments(
    state: &AppState,
    run_id: &str,
    call_id: &str,
) -> (String, Option<String>) {
    let (store, run, call) = (state.store.clone(), run_id.to_string(), call_id.to_string());
    tokio::task::spawn_blocking(move || crate::pins::logged_arguments(&store, &run, &call))
        .await
        .unwrap_or_default()
}

async fn create_pin(
    State(state): State<AppState>,
    auth: AuthContext,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CreatePin", SCOPE)?;
    let body = parse_body(&raw)?;
    let req = crate::pins::parse_create(&body).map_err(|m| bad(&m))?;
    let place = crate::pins::parse_new_place(&body).map_err(|m| bad(&m))?;
    let user = auth.owner_user_id();
    let inserted = match &req {
        CreatePin::Page { page_id, size } => state.store.pin_page(user, page_id, &place, *size),
        CreatePin::ToolCard {
            run_id,
            call_id,
            size,
        } => {
            state.store.require_run_owner(run_id, user)?;
            let event = state
                .store
                .find_tool_card_event(run_id, call_id)?
                .ok_or_else(|| OrchestratorError::NotFound("card not found".into()))?;
            let (space, args) = logged_arguments(&state, run_id, call_id).await;
            state.store.insert_pin(&NewPin {
                user_id: user,
                kind: "tool_card",
                size: size.unwrap_or(DEFAULT_SIZE),
                run_id: Some(run_id),
                call_id: Some(call_id),
                tool: Some(&event.tool),
                skill: Some(&event.skill),
                args_json: args.as_deref(),
                space_id: Some(&space).filter(|s| !s.is_empty()).map(|s| s.as_str()),
                place,
                ..Default::default()
            })
        }
        CreatePin::Inbox { size } => state.store.insert_pin(&NewPin {
            user_id: user,
            kind: "inbox",
            size: size.unwrap_or(INBOX_SIZE),
            place,
            ..Default::default()
        }),
    };
    match inserted {
        Ok(row) => Ok(json_http_response(
            StatusCode::CREATED,
            pin_json(&state, &row).to_string(),
        )),
        Err(OrchestratorError::Conflict(m)) => Ok(typed(
            StatusCode::CONFLICT,
            "already_pinned",
            m.trim_start_matches("already_pinned: "),
        )),
        Err(e) => Err(e.into()),
    }
}

async fn patch_pin(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "UpdatePin", SCOPE)?;
    let body = parse_body(&raw)?;
    let size = crate::pins::parse_size(&body).map_err(|m| bad(&m))?;
    let place = crate::pins::parse_place(&body).map_err(|m| bad(&m))?;
    if size.is_none() && place == Place::default() {
        return Err(bad(
            "cols and rows, size, dashboardId or sidebar is required",
        ));
    }
    let row = state
        .store
        .change_pin(auth.owner_user_id(), &id, &place, size)?
        .ok_or_else(missing)?;
    Ok(json_http_response(
        StatusCode::OK,
        pin_json(&state, &row).to_string(),
    ))
}

async fn set_order(
    State(state): State<AppState>,
    auth: AuthContext,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "OrderPins", SCOPE)?;
    let body = parse_body(&raw)?;
    let ids = ids_of(&body, "pinIds")?;
    let user = auth.owner_user_id();
    let (saved, which) = match body.get("list").filter(|l| !l.is_null()) {
        None => (
            state.store.set_pin_order(user, &ids)?,
            "every one of your pins",
        ),
        Some(list) if list == "sidebar" => (
            state.store.set_sidebar_order(user, &ids)?,
            "every pin in the sidebar",
        ),
        Some(_) => return Err(bad("list must be sidebar")),
    };
    Ok(order_answer(saved, "pinIds", which))
}

/// The list of ids that an order body holds under `key`.
pub(super) fn ids_of(body: &Value, key: &str) -> Result<Vec<String>, ApiError> {
    body.get(key)
        .and_then(Value::as_array)
        .and_then(|ids| ids.iter().map(|v| v.as_str().map(str::to_string)).collect())
        .ok_or_else(|| bad(&format!("{key} must be a list of strings")))
}

/// 204, or 400 `order_mismatch` when the ids were not exactly those to order.
pub(super) fn order_answer(saved: bool, key: &str, which: &str) -> Response {
    if saved {
        return StatusCode::NO_CONTENT.into_response();
    }
    typed(
        StatusCode::BAD_REQUEST,
        "order_mismatch",
        &format!("{key} must name {which} exactly once"),
    )
}

async fn delete_pin(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeletePin", SCOPE)?;
    if state.store.delete_pin(auth.owner_user_id(), &id)? {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(missing())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_etag_is_the_sha256_of_the_body_and_a_matching_tag_hits() {
        let body = r#"{"pins":[]}"#;
        let tag = etag_of(body);
        assert_eq!(tag.len(), 66, "quoted sha256 hex");
        assert_eq!(tag, etag_of(body));
        assert_ne!(tag, etag_of(r#"{"pins":[{}]}"#));
        let mut h = HeaderMap::new();
        assert!(!if_none_match_hits(&h, &tag));
        h.insert(header::IF_NONE_MATCH, HeaderValue::from_str(&tag).unwrap());
        assert!(if_none_match_hits(&h, &tag));
        h.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&format!("\"old\", {tag}")).unwrap(),
        );
        assert!(if_none_match_hits(&h, &tag));
        h.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"old\""));
        assert!(!if_none_match_hits(&h, &tag));
    }
}
