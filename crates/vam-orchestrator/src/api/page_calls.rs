//! `POST /v1/pages/{pageId}/calls` (AP-R8 to AP-R14, AP-R18 to AP-R20, AP-R48): one press of an
//! app button. This file checks the scope, the body and the page; `app_call.rs` does the rest.
//!
//! Scope `sessions:write` (a refusal is 403 from the one scope check). An App key is refused by
//! the allowlist before it gets here. Errors carry the VamError shape plus `errorCode`.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use serde_json::Value;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::app_call::{self, CallJob};
use crate::error::OrchestratorError;
use crate::page_calls::Reply;

const SCOPE: &str = "sessions:write";

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/v1/pages/{id}/calls",
        post(post_call).layer(super::pages::packed()),
    )
}

pub(super) fn reply_response(reply: Reply) -> Response {
    let status =
        StatusCode::from_u16(reply.http_status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut resp = json_http_response(status, reply.body.to_string());
    if let Some(secs) = reply.retry_after {
        if let Ok(v) = HeaderValue::from_str(&secs.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
    }
    resp
}

fn bad_request(field: &str, message: &str) -> Response {
    reply_response(
        Reply::error(400, "InvalidArgument", "input_invalid", message)
            .with("field", Value::String(field.to_string())),
    )
}

/// The caller's `Idempotency-Key`: `None` when absent or blank; an unusable one is a 400.
fn call_key(headers: &HeaderMap) -> Result<Option<String>, Reply> {
    match crate::api::auth::require_replay_key(headers) {
        Ok(key) => Ok(Some(key)),
        Err(OrchestratorError::MissingIdempotencyKey) => Ok(None),
        Err(e) => Err(Reply::error(
            400,
            "InvalidArgument",
            "idempotency_key_invalid",
            e.to_string(),
        )),
    }
}

async fn post_call(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(page_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CallApp", SCOPE)?;

    let parsed: Option<serde_json::Map<String, Value>> = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        });
    let Some(mut fields) = parsed else {
        return Ok(bad_request("", "the body must be a JSON object"));
    };
    let action = match fields.remove("action") {
        Some(Value::String(a)) if !a.is_empty() => a,
        _ => {
            return Ok(bad_request(
                "action",
                "action must be the name of an action",
            ))
        }
    };
    let input = match fields.remove("input") {
        None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
        Some(v @ Value::Object(_)) => v,
        Some(_) => return Ok(bad_request("input", "input must be a map of fields")),
    };
    let key = match call_key(&headers) {
        Ok(key) => key,
        Err(reply) => return Ok(reply_response(reply)),
    };

    // Any owner's page: a caller who is not the owner is told so (403), not "not found".
    let Some(page) = state.store.get_page_any_owner(&page_id)? else {
        return Ok(reply_response(Reply::error(
            404,
            "NotFound",
            "page_not_found",
            "page not found",
        )));
    };
    let reply = app_call::handle(CallJob {
        store: state.store.clone(),
        manager: state.manager.clone(),
        page,
        caller: auth.owner_user_id().to_string(),
        key,
        action,
        input,
    })
    .await;
    Ok(reply_response(reply))
}
