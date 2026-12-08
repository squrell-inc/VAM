//! `GET /v1/me` — identity read for any authenticated caller — and
//! `POST /v1/me/password` — self-service password change for a password session.

use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use axum::Extension;

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::{json_response, parse_json_body, ApiError};
use crate::api::rate_limit::{self, PasswordAttemptLimiter};
use crate::api::users_admin::user_account;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::keys::AuthSource;
use crate::password::validate_password;
use crate::primary_agent::NotUsable;
use crate::users::ChangeOwnPassword;
use vam_spec::v1::{
    ChangeMyPasswordRequest, ChangeMyPasswordResponse, GetMeResponse, PutMyDisplayNameRequest,
    PutMyDisplayNameResponse, PutMyPrimaryAgentRequest, PutMyPrimaryAgentResponse,
};

/// Returns `userId`, `username`, `role`, the bearer's live scopes, and the
/// node's `registryDomain`, `marketplaceDomain` and the caller's `defaultNamespace`.
///
/// Any authenticated password session or API key may call this — it is not
/// `users:admin`. Deactivated users and revoked keys are rejected in bearer
/// auth as 401 (see [`crate::api::auth::bearer_auth_middleware`]).
pub async fn get_me(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    let user_id = auth.owner_user_id().to_string();
    let owner_id = user_id.clone();
    // The stored namespace (user-identity decision 17); a principal with no user row keeps the
    // old derivation from its id, as the member draft rule does.
    let (username, namespace, display_name) = match state.store.get_user(&user_id) {
        Ok(user) => {
            if user.is_deactivated() {
                return Err(OrchestratorError::Unauthenticated.into());
            }
            let namespace = user.effective_namespace();
            (user.username, namespace, user.display_name)
        }
        Err(OrchestratorError::NotFound(_)) => {
            (user_id.clone(), vam_spec::default_namespace(&user_id), None)
        }
        Err(e) => return Err(e.into()),
    };
    let domains = crate::registry::registry_domains();
    // Both are left out when empty (design §6 amendments).
    let (admin_of_agents, pending_access_requests) = state
        .store
        .access_me_summary(&user_id, auth.has_users_admin())?;
    let resp = GetMeResponse {
        user_id,
        default_namespace: namespace,
        registry_domain: domains.registry_domain().to_string(),
        marketplace_domain: domains.marketplace_domain().to_string(),
        username,
        display_name: display_name.unwrap_or_default(),
        role: auth.role().as_str().to_string(),
        scopes: auth.key.record.scopes.clone(),
        admin_of_agents,
        pending_access_requests: i32::try_from(pending_access_requests).unwrap_or(i32::MAX),
        primary_agent: crate::primary_agent::resolve_primary(
            &state.store,
            &owner_id,
            auth.has_users_admin(),
        )?,
    };
    let (code, json) = json_response("vam.v1.GetMeResponse", &resp)?;
    Ok(json_http_response(
        code,
        crate::primary_agent::with_stale_always(json)?,
    ))
}

/// Payload of `vam.v1.user.password_changed`. Field order is the wire order. It holds no
/// password, hash or session token, and that is the whole point of this type.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PasswordChangedAudit<'a> {
    user_id: &'a str,
    username: &'a str,
    role: &'a str,
    actor: &'static str,
    credential: &'static str,
    password_updated_at: i64,
}

/// Changes the caller's own password.
///
/// Only a password session (`vam login`) may call it: any API key, the bootstrap key and run
/// grants included, is refused. The subject is always the caller's own `user_id`, so it works
/// for every role. A wrong `currentPassword` is 403 (never 401: clients read 401 as "session
/// gone") and spends one of the user's wrong-attempt tokens, reserved before every verify. On success
/// every session of the user is revoked, the caller's included; API keys are kept.
/// Neither password is ever logged or echoed.
pub async fn change_my_password(
    State(state): State<AppState>,
    Extension(attempts): Extension<Arc<PasswordAttemptLimiter>>,
    auth: AuthContext,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    if auth.key.source != AuthSource::Session {
        return Err(OrchestratorError::PermissionDenied(
            "changing a password needs a password session (vam login); API keys cannot change a password"
                .to_string(),
        )
        .into());
    }
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let req: ChangeMyPasswordRequest = parse_json_body("vam.v1.ChangeMyPasswordRequest", &body)?;
    if req.current_password.is_empty() {
        return Err(
            OrchestratorError::InvalidContract("currentPassword is required".to_string()).into(),
        );
    }
    validate_password(&req.new_password).map_err(OrchestratorError::from)?;

    let user_id = auth.owner_user_id().to_string();
    // Reserve the attempt before verifying: check and take are one atomic step, so concurrent
    // guesses cannot all pass a check while argon2 runs. Nothing below awaits, so the token
    // is always settled: a wrong password keeps it spent, every other outcome refunds it.
    if let Err(refusal) = attempts.try_take(&user_id, Instant::now()) {
        return Ok(rate_limit::refuse(&refusal));
    }
    let outcome =
        state
            .store
            .change_own_password(&user_id, &req.current_password, &req.new_password);
    match outcome {
        Ok(ChangeOwnPassword::WrongCurrent) => Err(OrchestratorError::PermissionDenied(
            "current password is incorrect".to_string(),
        )
        .into()),
        Err(e) => {
            attempts.refund(&user_id, Instant::now());
            Err(e.into())
        }
        Ok(ChangeOwnPassword::Changed(user)) => {
            attempts.refund(&user_id, Instant::now());
            tracing::info!(
                user_id = user_id.as_str(),
                "user changed their own password"
            );
            let password_updated_at = user.password_updated_at.unwrap_or_default();
            // The password is already changed and every session revoked, so a failed audit
            // write cannot undo it: log loudly and still answer 200.
            let audit = PasswordChangedAudit {
                user_id: &user.user_id,
                username: &user.username,
                role: user.role.as_str(),
                actor: "self",
                credential: "session",
                password_updated_at,
            };
            if let Err(e) = state.store.record_identity_audit_event(
                &user_id,
                "vam.v1.user.password_changed",
                serde_json::to_string(&audit).unwrap_or_default().as_bytes(),
            ) {
                tracing::error!(
                    user_id = user_id.as_str(),
                    error = %e,
                    "password changed but the audit record could not be written"
                );
            }
            let resp = ChangeMyPasswordResponse {
                password_updated_at,
                user: Some(user_account(user)),
                relogin_required: true,
            };
            let (code, json) = json_response("vam.v1.ChangeMyPasswordResponse", &resp)?;
            Ok(json_http_response(code, json))
        }
    }
}

/// `PUT /v1/me/primary-agent`: set or clear the caller's primary agent (PA-R10 to R16, R24).
/// Order: key, body, user row, agent hidden (404) or listed (403), Space owned (404), Space bound
/// to the agent (409). Nothing is stored on a refusal.
pub async fn put_my_primary_agent(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let req: PutMyPrimaryAgentRequest = parse_json_body("vam.v1.PutMyPrimaryAgentRequest", &body)?;
    let user_id = auth.owner_user_id().to_string();
    // A key with no user row (the bootstrap key) has nowhere to keep a pick.
    match state.store.get_user(&user_id) {
        Ok(_) => {}
        Err(OrchestratorError::NotFound(_)) => {
            return Err(OrchestratorError::PermissionDenied(
                "setting a primary agent needs a user account".to_string(),
            )
            .into())
        }
        Err(e) => return Err(e.into()),
    }
    let org_admin = auth.has_users_admin();
    let urn = req.agent_urn.trim();
    if urn.is_empty() {
        state.store.set_user_primary(&user_id, None)?;
    } else {
        crate::primary_agent::usable_record(&state.store, urn, &user_id, org_admin).map_err(
            |denied| match denied {
                NotUsable::Hidden => crate::catalog::catalog_not_found("agents", urn),
                NotUsable::Listed => OrchestratorError::AgentAccessRequired {
                    urn: urn.to_string(),
                },
                NotUsable::Failed(e) => e,
            },
        )?;
        let space_id = match req.space_id.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(raw) => {
                let id = crate::spaces::space_for_route(&state.store, &user_id, raw)?;
                let row = state.store.get_space(&user_id, &id)?;
                if row.agent_urn.as_deref() != Some(urn) {
                    return Err(OrchestratorError::Conflict(format!(
                        "space_agent_mismatch: space {id} is not bound to {urn}"
                    ))
                    .into());
                }
                Some(id)
            }
        };
        state
            .store
            .set_user_primary(&user_id, Some((urn, space_id.as_deref())))?;
    }
    let resp = PutMyPrimaryAgentResponse {
        primary_agent: crate::primary_agent::resolve_primary(&state.store, &user_id, org_admin)?,
    };
    let (code, json) = json_response("vam.v1.PutMyPrimaryAgentResponse", &resp)?;
    Ok(json_http_response(
        code,
        crate::primary_agent::with_stale_always(json)?,
    ))
}

/// `PUT /v1/me/display-name`: set or clear the caller's own display name (AC-R4, R5). Order: key,
/// body, user row (403), then the name rules (400). Any session or personal key may call it.
pub async fn put_my_display_name(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let req: PutMyDisplayNameRequest = parse_json_body("vam.v1.PutMyDisplayNameRequest", &body)?;
    let user_id = auth.owner_user_id().to_string();
    match state.store.get_user(&user_id) {
        Ok(_) => {}
        Err(OrchestratorError::NotFound(_)) => {
            return Err(OrchestratorError::PermissionDenied(
                "setting a display name needs a user account".to_string(),
            )
            .into())
        }
        Err(e) => return Err(e.into()),
    }
    let name = crate::users::validate_display_name(&req.display_name)?;
    let user = state.store.set_display_name(&user_id, name.as_deref())?;
    let resp = PutMyDisplayNameResponse {
        user: Some(user_account(user)),
    };
    let (code, json) = json_response("vam.v1.PutMyDisplayNameResponse", &resp)?;
    Ok(json_http_response(code, json))
}
