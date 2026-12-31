//! `POST /v1/pages/{pageId}/calls` (AP-R8 to AP-R14, AP-R18 to AP-R20, AP-R48): one press of an
//! app button. This file checks the scope, the body and the page; `app_call.rs` does the rest.
//!
//! `POST /v1/pages/{pageId}/open` (FA-R150, FA-R151): an open of an app, or a stay, with the
//! same scope; `app_open.rs` does the rest.
//!
//! Scope `sessions:write` (a refusal is 403 from the one scope check). An App key is refused by
//! the allowlist before it gets here. Errors carry the VamError shape plus `errorCode`.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use serde_json::Value;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::app_call::{self, CallJob};
use crate::app_open::{self, OpenJob};
use crate::error::OrchestratorError;
use crate::page_calls::Reply;
use crate::page_restore::{self, RestoreJob};
use crate::pages::PageRow;

const SCOPE: &str = "sessions:write";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/pages/{id}/calls",
            post(post_call).layer(super::pages::packed()),
        )
        .route(
            "/v1/pages/{id}/open",
            post(post_open).layer(super::pages::packed()),
        )
        .route("/v1/pages/{id}/versions/restore", post(post_restore))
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

/// Any owner's page: whether the caller may use it is asked next (`app_call::let_in`).
fn any_owners_page(state: &AppState, page_id: &str) -> Result<Option<PageRow>, ApiError> {
    Ok(state.store.get_page_any_owner(page_id)?)
}

/// The body of an open (FA-R151, FA-R256): `stay`, true or false, and `at`, a place, which
/// `app_open` checks. `Err` is the field and the words of the 400.
fn open_body(body: &[u8]) -> Result<(bool, Option<Value>), (String, &'static str)> {
    let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(body) else {
        return Err((String::new(), "the body must be a JSON object"));
    };
    let stay = match fields.remove("stay") {
        None => false,
        Some(Value::Bool(stay)) => stay,
        Some(_) => return Err(("stay".to_string(), "stay must be true or false")),
    };
    let at = fields.remove("at");
    if let Some(field) = fields.keys().next() {
        return Err((field.clone(), "the body has no field but stay and at"));
    }
    match at {
        Some(_) if stay => Err(("at".to_string(), "at is not taken with stay: true")),
        at => Ok((stay, at)),
    }
}

async fn post_open(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(page_id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CallApp", SCOPE)?;

    let (stay, at) = match open_body(&body) {
        Ok(read) => read,
        Err((field, words)) => return Ok(bad_request(&field, words)),
    };
    let Some(page) = any_owners_page(&state, &page_id)? else {
        return Ok(reply_response(crate::page_data::page_not_found()));
    };
    let caller = auth.owner_user_id().to_string();
    if stay {
        let refused = app_open::stay(&state.store, &page, &caller, crate::spaces::now());
        return Ok(refused.map_or_else(|| StatusCode::NO_CONTENT.into_response(), reply_response));
    }
    let reply = app_open::open(OpenJob {
        store: state.store.clone(),
        manager: state.manager.clone(),
        page,
        caller,
        at,
    })
    .await;
    Ok(reply_response(reply))
}

/// The `version` and `newest` of the body of a going back; `Err` is the field and the words.
fn restore_body(body: &[u8]) -> Result<(i64, Option<i64>), (&'static str, &'static str)> {
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(body) else {
        return Err(("", "the body must be a JSON object"));
    };
    let number = |name: &str| fields.get(name).map(|v| v.as_i64().filter(|n| *n > 0));
    let words = "version and newest are whole numbers above 0";
    let version = number("version").flatten().ok_or(("version", words))?;
    let newest = match number("newest") {
        None => None,
        Some(newest) => Some(newest.ok_or(("newest", words))?),
    };
    Ok((version, newest))
}

async fn post_restore(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(page_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CallApp", SCOPE)?;

    let caller = auth.owner_user_id().to_string();
    if let Err(reply) = page_restore::may_go_back(&state.store, &page_id, &caller) {
        return Ok(reply_response(reply));
    }
    let (version, newest) = match restore_body(&body) {
        Ok(body) => body,
        Err((field, words)) => return Ok(bad_request(field, words)),
    };
    let key = match call_key(&headers) {
        Ok(key) => key,
        Err(reply) => return Ok(reply_response(reply)),
    };
    let job = RestoreJob {
        store: state.store.clone(),
        manager: state.manager.clone(),
        page_id,
        caller,
        key,
        version,
        newest,
    };
    Ok(reply_response(page_restore::go_back(job).await))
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
    let at = fields.remove("at").filter(|at| !at.is_null());
    let version = match fields.remove("version") {
        None | Some(Value::Null) => None,
        Some(sent) => match sent.as_i64() {
            Some(version) => Some(version),
            None => return Ok(bad_request("version", "version must be a whole number")),
        },
    };
    let (key, bad_key) = match call_key(&headers) {
        Ok(key) => (key, None),
        Err(reply) => (None, Some(reply)),
    };

    let Some(page) = any_owners_page(&state, &page_id)? else {
        return Ok(reply_response(crate::page_data::page_not_found()));
    };
    let job = CallJob {
        store: state.store.clone(),
        manager: state.manager.clone(),
        page,
        caller: auth.owner_user_id().to_string(),
        key,
        action,
        input,
        at,
        version,
    };
    let reply = match bad_key {
        // Who may press is told before anything of the key (team-apps TA-R49).
        Some(reply) => app_call::at_the_door(&job).await.err().unwrap_or(reply),
        None => app_call::handle(job).await,
    };
    Ok(reply_response(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FA-R151.
    #[test]
    fn the_body_of_an_open_says_stay_and_a_place() {
        for (body, want) in [
            (r#"{}"#, false),
            (r#"{"stay": false}"#, false),
            (r#"{"stay": true}"#, true),
        ] {
            assert_eq!(open_body(body.as_bytes()), Ok((want, None)), "{body}");
        }
        let place = serde_json::json!({"screen": "people"});
        for body in [
            r#"{"at": {"screen": "people"}}"#,
            r#"{"stay": false, "at": {"screen": "people"}}"#,
        ] {
            let want = Ok((false, Some(place.clone())));
            assert_eq!(open_body(body.as_bytes()), want, "{body}");
        }
        for (body, field) in [
            ("", ""),
            ("[]", ""),
            ("null", ""),
            ("not json", ""),
            (r#"{"stay": 1}"#, "stay"),
            (r#"{"stay": "true"}"#, "stay"),
            (r#"{"stay": null}"#, "stay"),
            (r#"{"action": "add"}"#, "action"),
            (r#"{"stay": true, "more": 1}"#, "more"),
            (r#"{"stay": true, "at": {"screen": "people"}}"#, "at"),
        ] {
            let got = open_body(body.as_bytes()).map_err(|(field, _)| field);
            assert_eq!(got, Err(field.to_string()), "{body}");
        }
    }
}
