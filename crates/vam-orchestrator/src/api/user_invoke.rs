//! `POST /v1/brokers/{id}/tools/{tool}:invoke`: a signed-in user calls a broker tool the broker's
//! manifest lists in `user_tools`. The checks live in `crate::user_invoke`; this file decides who
//! may knock (a user session, never a key and never a `broker:` holder) and shapes the answer.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use vam_spec::v1::VamErrorCode;

use crate::api::auth::{require_replay_key, AuthContext};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::keys::AuthSource;
use crate::user_invoke::{user_invoke, UserInvoke, UserInvokeError};

const SCOPE: &str = "runs:write";

pub fn routes() -> Router<AppState> {
    // The verb is part of the last segment (`schedule_create:invoke`), so the whole segment is
    // captured and the suffix checked here.
    Router::new().route("/v1/brokers/{id}/tools/{call}", post(invoke))
}

/// Only a login session of a user: not an API key (even the user's own), not an App key, not a
/// grant (`broker:<id>` holder).
fn require_user_session(auth: &AuthContext) -> Result<(), OrchestratorError> {
    let record = &auth.key.record;
    if auth.key.source != AuthSource::Session || !record.is_http() || auth.app_key().is_some() {
        return Err(OrchestratorError::PermissionDenied(
            "this call is for a signed-in user session; keys and broker grants cannot make it"
                .into(),
        ));
    }
    Ok(())
}

fn refused(status: u16, code: &str, message: String) -> ApiError {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
    ApiError {
        denials: Vec::new(),
        status,
        code: match status {
            StatusCode::NOT_FOUND => VamErrorCode::NotFound,
            StatusCode::FORBIDDEN => VamErrorCode::PermissionDenied,
            StatusCode::CONFLICT => VamErrorCode::AlreadyExists,
            StatusCode::TOO_MANY_REQUESTS => VamErrorCode::ResourceExhausted,
            s if s.is_server_error() => VamErrorCode::Unavailable,
            _ => VamErrorCode::InvalidArgument,
        },
        // `<code>: <advice>` is the form the agent path's typed refusals have.
        message: format!("{code}: {message}"),
        retryable: status.is_server_error(),
    }
}

async fn invoke(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((broker_id, call)): Path<(String, String)>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    require_user_session(&auth)?;
    state.pdp.authorize(&auth, "InvokeBrokerTool", SCOPE)?;
    let key = require_replay_key(&headers)?;
    let tool = call
        .strip_suffix(":invoke")
        .filter(|t| !t.is_empty())
        .ok_or_else(|| OrchestratorError::NotFound(format!("no route /tools/{call}")))?;
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| OrchestratorError::InvalidContract(format!("invalid JSON body: {e}")))?;
    let answer = user_invoke(
        &state.store,
        UserInvoke {
            owner: auth.owner_user_id(),
            broker_id: &broker_id,
            tool,
            idempotency_key: &key,
            body: &value,
        },
    )
    .await
    .map_err(|e| match e {
        UserInvokeError::Refused(r) => refused(r.status, &r.code, r.message),
        UserInvokeError::Orchestrator(e) => ApiError::from(e),
    })?;
    Ok(json_http_response(StatusCode::OK, answer.to_string()))
}
