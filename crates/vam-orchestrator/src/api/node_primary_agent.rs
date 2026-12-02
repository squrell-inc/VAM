//! Operator node default primary agent: GET/PUT `/v1/node/primary-agent` (`brokers:admin`).

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::{json_response, parse_json_body, ApiError};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::catalog::catalog_not_found;
use crate::keys::BROKERS_ADMIN_SCOPE;
use crate::users::OPERATOR_USER_ID;
use vam_spec::v1::{GetNodePrimaryAgentResponse, PutNodePrimaryAgentRequest};
use vam_spec::v1::{SkillChannel, VamErrorCode};

pub fn node_primary_agent_route() -> axum::routing::MethodRouter<AppState> {
    get(get_node_primary_agent).put(put_node_primary_agent)
}

/// `{agentUrn, label}` for a stored default, an explicit `{"agentUrn": null}` for none.
fn answer(state: &AppState) -> Result<Response, ApiError> {
    let Some(urn) = state.store.get_node_primary_agent()? else {
        return Ok(json_http_response(
            StatusCode::OK,
            r#"{"agentUrn":null}"#.to_string(),
        ));
    };
    // A default whose version was removed later still reads back, with an empty label.
    let label = state
        .store
        .get_agent_record_admitted(&urn, OPERATOR_USER_ID, true)
        .ok()
        .and_then(|r| r.spec)
        .map(|s| s.display_name)
        .unwrap_or_default();
    let resp = GetNodePrimaryAgentResponse {
        agent_urn: Some(urn),
        label,
    };
    let (code, json) = json_response("vam.v1.GetNodePrimaryAgentResponse", &resp)?;
    Ok(json_http_response(code, json))
}

async fn get_node_primary_agent(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "GetNodePrimaryAgent", BROKERS_ADMIN_SCOPE)?;
    answer(&state)
}

async fn put_node_primary_agent(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "PutNodePrimaryAgent", BROKERS_ADMIN_SCOPE)?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let req: PutNodePrimaryAgentRequest =
        parse_json_body("vam.v1.PutNodePrimaryAgentRequest", &body)?;
    let urn = req.agent_urn.trim();
    if urn.is_empty() {
        state.store.set_node_primary_agent(None)?;
        return answer(&state);
    }
    // The operator sees every agent: no visibility filter, only existence and a release.
    let record = state
        .store
        .get_agent_record_admitted(urn, OPERATOR_USER_ID, true)
        .map_err(|e| match e {
            crate::OrchestratorError::NotFound(_) => catalog_not_found("agents", urn),
            other => other,
        })?;
    if record.channel != SkillChannel::Released as i32 {
        return Err(ApiError {
            denials: Vec::new(),
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: VamErrorCode::InvalidArgument,
            message: format!("not_released: {urn} has no released version"),
            retryable: false,
        });
    }
    state.store.set_node_primary_agent(Some(urn))?;
    answer(&state)
}
