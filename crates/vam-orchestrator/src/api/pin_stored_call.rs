//! `GET`, `PUT` and `DELETE /v1/pins/{id}/stored-call` (SR-R2 to SR-R11, SR-R38, SR-R41, SR-R42):
//! the pinning person's agreement to keep a read card fresh by re-running its stored call. Scope
//! `runs:write`. Anyone but the pinning person gets 404 (SR-R3). The refresh is the pin refresh
//! route's job; these routes only store and show the agreement.
//!
//! PUT checks in this order: the pin is the caller's (404), the body (400), then the first of
//! `no_tool_call`, `not_host_tool`, `connection_not_yours`, `needs_reauth`, `not_read_only`
//! (409 `FailedPrecondition`, the word in `reason`), then the timer against the floor (400).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::pins::missing;
use super::{ensure_ready, json_http_response, AppState};
use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::error::OrchestratorError;
use crate::pin_stored_calls as sc;
use crate::pins::PinRow;

const SCOPE: &str = "runs:write";

fn bad(msg: &str) -> ApiError {
    OrchestratorError::InvalidContract(msg.to_string()).into()
}

fn owned_pin(state: &AppState, auth: &AuthContext, id: &str) -> Result<PinRow, ApiError> {
    state
        .store
        .get_pin(auth.owner_user_id(), id)?
        .ok_or_else(missing)
}

fn refused(why: sc::Refusal) -> Response {
    let reason = why.as_str();
    json_http_response(
        StatusCode::CONFLICT,
        json!({
            "code": "FailedPrecondition",
            "message": format!("{reason}: this card cannot keep fresh by a stored call"),
            "retryable": false,
            "reason": reason,
        })
        .to_string(),
    )
}

pub(crate) async fn get_stored_call(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetPinStoredCall", SCOPE)?;
    let pin = owned_pin(&state, &auth, &id)?;
    let body = sc::answer_json(&state.store, &pin, auth.owner_user_id())?;
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

/// `{consent: true, timer_minutes: null|int}`; `Err` is the 400 message.
fn parse_put(raw: &Bytes) -> Result<Option<i64>, &'static str> {
    let body: Value = serde_json::from_slice(raw).map_err(|_| "the body must be JSON")?;
    if body.get("consent") != Some(&Value::Bool(true)) {
        return Err("consent must be true");
    }
    match body.get("timer_minutes") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_i64() {
            Some(n) if n >= 0 => Ok(Some(n)),
            _ => Err("timer_minutes must be null or a whole number of minutes"),
        },
    }
}

pub(crate) async fn put_stored_call(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "PutPinStoredCall", SCOPE)?;
    let pin = owned_pin(&state, &auth, &id)?;
    let timer = parse_put(&raw).map_err(bad)?;
    let user = auth.owner_user_id();
    let call = match sc::resolve_host_call(&state.store, &pin, user) {
        Ok(call) => call,
        Err((why, _)) => return Ok(refused(why)),
    };
    if let Some(minutes) = timer {
        if (minutes as u64) < sc::floor_minutes() {
            return Err(bad(&format!(
                "timer_minutes must be at least {} (the refresh floor)",
                sc::floor_minutes()
            )));
        }
    }
    // The agent of the pinned run, as the pin refresh route finds it.
    let agent = pin
        .run_id
        .as_deref()
        .and_then(|r| state.store.get_run_spec_context(r).ok())
        .and_then(|(_, _, urn)| urn)
        .unwrap_or_default();
    state.store.put_stored_call(&sc::NewStoredCall {
        pin_id: &pin.pin_id,
        user_id: &pin.user_id,
        agent_urn: &agent,
        call: &call,
        args_json: pin.args_json.as_deref().unwrap_or_default(),
        timer_minutes: timer,
    })?;
    let body = sc::answer_json(&state.store, &pin, user)?;
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

pub(crate) async fn delete_stored_call(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeletePinStoredCall", SCOPE)?;
    let pin = owned_pin(&state, &auth, &id)?;
    state.store.delete_stored_call(&pin.pin_id)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<i64>, &'static str> {
        parse_put(&Bytes::from(s.to_string()))
    }

    #[test]
    fn the_put_body_needs_consent_and_a_whole_timer() {
        assert_eq!(parse(r#"{"consent":true,"timer_minutes":null}"#), Ok(None));
        assert_eq!(parse(r#"{"consent":true}"#), Ok(None));
        assert_eq!(
            parse(r#"{"consent":true,"timer_minutes":10}"#),
            Ok(Some(10))
        );
        assert!(parse(r#"{"consent":false}"#).is_err());
        assert!(parse(r#"{"timer_minutes":10}"#).is_err());
        assert!(parse(r#"{"consent":true,"timer_minutes":"10"}"#).is_err());
        assert!(parse(r#"{"consent":true,"timer_minutes":-1}"#).is_err());
        assert!(parse("nope").is_err());
    }
}
