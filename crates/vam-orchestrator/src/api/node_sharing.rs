//! `GET/PUT /v1/node/sharing`: the node's sharing switch (share links, SL-R23 to SL-R25).
//! An org admin (`users:admin`) reads and sets `orgSharing`, on by default. While it is off a
//! page whose audience is `org` reads as owner only and the audience route refuses to choose
//! `org` (`org_sharing_off`). Stored the way the notify settings are (`node_sharing.rs`).

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::keys::USERS_ADMIN_SCOPE;
use crate::node_sharing::NodeSharingSettings;

pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/node/sharing", get(get_settings).put(put_settings))
}

fn view(org_sharing: bool) -> Response {
    json_http_response(
        StatusCode::OK,
        json!({ "orgSharing": org_sharing }).to_string(),
    )
}

async fn get_settings(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state
        .pdp
        .authorize(&auth, "GetNodeSharing", USERS_ADMIN_SCOPE)?;
    Ok(view(state.store.node_org_sharing()?))
}

async fn put_settings(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "PutNodeSharing", USERS_ADMIN_SCOPE)?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let raw: Value = serde_json::from_str(&body)
        .map_err(|e| OrchestratorError::InvalidContract(format!("body is not JSON: {e}")))?;
    // Exactly `{orgSharing: bool}`: a missing field, a wrong type or an extra key is a 400.
    let asked: NodeSharingSettings = serde_json::from_value(raw)
        .map_err(|e| OrchestratorError::InvalidContract(format!("sharing settings: {e}")))?;
    state.store.put_node_org_sharing(asked.org_sharing)?;
    Ok(view(asked.org_sharing))
}
