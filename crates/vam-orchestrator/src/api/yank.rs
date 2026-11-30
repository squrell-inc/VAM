//! `POST /v1/agents/{urn}/versions/{version}/yank {reason}`: the publisher withdraws a
//! released version (self-aware S2, minimal yank).
//!
//! A yanked version takes no new runs (`start_run` refuses it with a typed denial), is skipped
//! by the latest-release lookup, and shows its Spaces a blocking upgrade prompt. A session that
//! is running on it finishes. A draft cannot be yanked.

use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::json;

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::catalog_auth::{require_publish_grant, require_release_authorization};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, percent_decode_path, AppState};
use crate::error::OrchestratorError;
use crate::space_upgrade::parse_version_label;

const MAX_REASON_CHARS: usize = 500;

/// `(urn, version)` of a `…/versions/{v}/yank` rest path.
pub(super) fn yank_target(rest: &str) -> Option<(String, String)> {
    let rest = rest.trim_start_matches('/').strip_suffix("/yank")?;
    let (urn, version) = rest.rsplit_once("/versions/")?;
    (!urn.is_empty() && !version.is_empty() && !version.contains('/'))
        .then(|| (percent_decode_path(urn), version.to_string()))
}

pub(super) async fn yank_agent_version(
    state: &AppState,
    auth: &AuthContext,
    urn: &str,
    version: &str,
    headers: &HeaderMap,
    body: &str,
) -> Result<Response, ApiError> {
    ensure_ready(state, true)?;
    state.pdp.authorize(auth, "PutCatalog", "catalog:write")?;
    require_publish_grant(auth)?;
    state
        .store
        .refuse_hidden_agent(urn, auth.owner_user_id(), auth.has_users_admin(), || {
            crate::owner::catalog_owner_not_found("agent", urn)
        })?;
    require_release_authorization(&state.store, auth, "agents", urn, "agent")?;
    let _idempotency = require_idempotency_key(headers).map_err(ApiError::from)?;
    let value: serde_json::Value =
        serde_json::from_str(if body.trim().is_empty() { "{}" } else { body })
            .map_err(|e| OrchestratorError::InvalidContract(format!("invalid JSON body: {e}")))?;
    let reason = value
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(MAX_REASON_CHARS)
        .collect::<String>();
    let pin = parse_version_label(version)
        .filter(|p| p.prerelease.is_empty())
        .ok_or_else(|| {
            OrchestratorError::InvalidContract(format!(
                "'{version}' is not a released version like 1.2.0"
            ))
        })?;
    state.store.yank_agent_version(urn, &pin)?;
    let payload = json!({
        "agentUrn": urn,
        "version": pin.label(),
        "reason": reason,
    })
    .to_string();
    state.store.record_identity_audit_event(
        auth.owner_user_id(),
        "vam.v1.agent.version_yanked",
        payload.as_bytes(),
    )?;
    let latest = state
        .store
        .latest_released_agent_version(urn)?
        .map(|v| v.label());
    Ok(json_http_response(
        axum::http::StatusCode::OK,
        json!({
            "agentUrn": urn,
            "version": pin.label(),
            "channel": "yanked",
            "latestVersion": latest.unwrap_or_default(),
        })
        .to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_is_read_from_the_rest_path() {
        assert_eq!(
            yank_target("/urn:vam:agent:local.vam.dev/e2e/a/versions/1.0.0/yank"),
            Some(("urn:vam:agent:local.vam.dev/e2e/a".into(), "1.0.0".into()))
        );
        assert_eq!(yank_target("urn:x/release"), None);
        assert_eq!(yank_target("urn:x/versions/yank"), None);
    }
}
