//! `/v1/apps`: shared Apps (design `vam-apps-spaces.md` section 4.1). A shared App pins one
//! released version of an agent its owner may use. The personal App each agent gets on first use
//! is made by `spaces.rs`, never by these routes; it is listed and read here like any App.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::Router;
use prost_types::Timestamp;
use vam_spec::v1::{
    App, CreateApiKeyResponse, CreateAppKeyRequest, ListApiKeysResponse, ListAppsResponse,
    PaginationResponse, ReassignAppRequest, ReassignAppResponse, Version,
};

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::{json_response, parse_json_body, ApiError};
use crate::api::{copies_secrets, ensure_ready, json_http_response, paging, AppState};
use crate::apps::AppRow;
use crate::error::OrchestratorError;

const SCOPE: &str = "sessions:write";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/apps", get(list_apps).post(create_app))
        .route("/v1/apps/{id}", get(get_app))
        .route("/v1/apps/{id}/deactivate", post(deactivate_app))
        .route(
            "/v1/apps/{id}/keys",
            post(create_app_key).get(list_app_keys),
        )
        .route("/v1/apps/{id}/owner", put(reassign_app))
        .route("/v1/apps/{id}/version", put(set_app_version))
        .route("/v1/admin/reap", post(reap_now))
        .route("/v1/apps/{id}/quota", put(set_app_quota).get(get_app_quota))
        .route(
            "/v1/apps/{id}/retention",
            put(set_app_retention).get(get_app_retention),
        )
        .route(
            "/v1/apps/{id}/limit",
            put(set_app_limit)
                .get(get_app_limit)
                .delete(clear_app_limit),
        )
        .route("/v1/apps/{id}/limit/history", get(app_limit_history))
        .route("/v1/apps/{id}/stage", put(set_app_stage))
        .route(
            "/v1/apps/{id}/surface",
            get(get_app_surface).put(set_app_surface),
        )
        .route("/v1/apps/{id}/secrets", get(list_app_secrets))
        .route(
            "/v1/apps/{id}/secrets/{*name}",
            put(put_app_secret)
                .get(get_app_secret)
                .delete(delete_app_secret),
        )
}

/// The App a caller may manage secrets of: shared and active, owned by the caller (or any, for an
/// org admin). An App key never reaches here (default-deny route allowlist).
fn manageable_shared_app(
    state: &AppState,
    auth: &AuthContext,
    id: &str,
) -> Result<AppRow, OrchestratorError> {
    let app = state
        .store
        .get_app(auth.owner_user_id(), id.trim(), auth.has_users_admin())?;
    if app.kind != "shared" {
        return Err(bad(
            "a personal App uses its owner's secrets; only a shared App has its own",
        ));
    }
    if app.deactivated_at.is_some() {
        return Err(OrchestratorError::Conflict(
            "the App is deactivated; its secrets cannot change".into(),
        ));
    }
    Ok(app)
}

fn secret_json(meta: &crate::secrets::HostSecretMetadata) -> serde_json::Value {
    serde_json::json!({
        "name": meta.binding_id,
        "kind": meta.kind.as_str(),
        "fingerprint": meta.fingerprint,
        "allowedDestinations": meta.allowed_destinations,
        "createdAt": meta.created_at,
        "updatedAt": meta.updated_at,
        "lastUsedAt": meta.last_used_at,
        "auth": meta.auth_or_name(|auth| auth.to_json(), |name| serde_json::json!({ "type": name })),
    })
}

fn secret_name(raw: &str) -> Result<String, OrchestratorError> {
    let name = raw.trim_matches('/').to_string();
    if name.is_empty() || name.len() > 256 {
        return Err(bad("a secret name is 1 to 256 bytes"));
    }
    // A connector's org row is managed through its own route, never as an App secret.
    if name.starts_with("connector/") {
        return Err(bad("a connector row is not an App secret"));
    }
    Ok(name)
}

/// A prod App's secrets change only through an org admin, like its limit.
fn ensure_secret_writable(
    state: &AppState,
    auth: &AuthContext,
    app: &AppRow,
) -> Result<(), OrchestratorError> {
    if state.store.app_stage(&app.app_id)? == crate::apps::STAGE_PROD && !auth.has_users_admin() {
        return Err(OrchestratorError::PermissionDenied(
            "a prod App's secrets can be changed only by an org admin".into(),
        ));
    }
    Ok(())
}

/// `PUT /v1/apps/{id}/secrets/{name}` `{value, kind?, allowedDestinations?, auth?}`: stores a
/// value in the App's own vault partition. Runs of the App read it by that name; the owner's own secrets
/// are never reachable from them. The value is write-only: no route returns it.
async fn put_app_secret(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((id, name)): Path<(String, String)>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "PutAppSecret", SCOPE)?;
    let app = manageable_shared_app(&state, &auth, &id)?;
    ensure_secret_writable(&state, &auth, &app)?;
    let name = secret_name(&name)?;
    copies_secrets::refuse_recovery_key(&body)?;
    let auth_type = copies_secrets::key_type(&body)?;
    if copies_secrets::is_for_operator(&state, &auth, &name)? {
        copies_secrets::org_scope_only(crate::secrets::SecretScope::User)?;
    }
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| bad(&format!("invalid JSON body: {e}")))?;
    let secret = value
        .get("value")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| bad("value is required"))?;
    let kind = match value.get("kind").and_then(|v| v.as_str()) {
        None => None,
        Some("inference") => Some(crate::secrets::SecretKind::Inference),
        Some("egress") => Some(crate::secrets::SecretKind::Egress),
        Some(_) => return Err(bad("kind must be inference or egress").into()),
    };
    let destinations: Vec<String> = value
        .get("allowedDestinations")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|d| d.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let meta = state.vault.put(crate::secrets::NewSecret {
        binding_id: &name,
        value: secret,
        kind,
        auth: auth_type.as_ref(),
        allowed_destinations: &destinations,
        idempotency_key: None,
        scope: crate::secrets::SecretScope::User,
        owner_user_id: &app.app_id,
    })?;
    json_ok(secret_json(&meta))
}

/// `GET /v1/apps/{id}/secrets`: the names and fingerprints of the App's own secrets, never values.
async fn list_app_secrets(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListAppSecrets", SCOPE)?;
    let app = state
        .store
        .get_app(auth.owner_user_id(), id.trim(), auth.has_users_admin())?;
    let rows = state
        .store
        .list_host_secrets_at(crate::secrets::SecretScope::User, &app.app_id)?;
    json_ok(serde_json::json!({
        "secrets": rows.iter().map(secret_json).collect::<Vec<_>>(),
    }))
}

/// `GET /v1/apps/{id}/secrets/{name}`: one secret's metadata. The value is never served.
async fn get_app_secret(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((id, name)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetAppSecret", SCOPE)?;
    let app = state
        .store
        .get_app(auth.owner_user_id(), id.trim(), auth.has_users_admin())?;
    let (scope, name) = (crate::secrets::SecretScope::User, secret_name(&name)?);
    let meta = if copies_secrets::is_for_operator(&state, &auth, &name)? {
        state
            .vault
            .copies_secret_metadata(scope, &app.app_id, &name)?
    } else {
        state.vault.get_metadata_at(scope, &app.app_id, &name)?
    };
    json_ok(secret_json(&meta))
}

/// `DELETE /v1/apps/{id}/secrets/{name}`: removes one of the App's secrets.
async fn delete_app_secret(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((id, name)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeleteAppSecret", SCOPE)?;
    let app = manageable_shared_app(&state, &auth, &id)?;
    ensure_secret_writable(&state, &auth, &app)?;
    let (scope, name) = (crate::secrets::SecretScope::User, secret_name(&name)?);
    let meta = if copies_secrets::is_for_operator(&state, &auth, &name)? {
        state
            .vault
            .delete_copies_secret(scope, &app.app_id, &name)?
    } else {
        state.vault.delete_secret_at(scope, &app.app_id, &name)?
    };
    json_ok(secret_json(&meta))
}

fn limit_json(app_id: &str, l: &crate::apps::AppLimit) -> serde_json::Value {
    serde_json::json!({
        "appId": app_id,
        "seq": l.seq,
        "policy": l.policy_text,
        "digest": l.digest,
        "setBy": l.set_by,
        "setAt": l.set_at,
    })
}

fn json_ok(value: serde_json::Value) -> Result<Response, ApiError> {
    Ok(json_http_response(StatusCode::OK, value.to_string()))
}

/// `PUT /v1/apps/{id}/limit` `{policy}`: sets the App's limit, a forbid-only Cedar policy scoped
/// to this App (anything that could add authority is 400). The owner may while the App is
/// `staging`; a `prod` App's limit changes only through an org admin (403).
async fn set_app_limit(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "SetAppLimit", SCOPE)?;
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| bad(&format!("invalid JSON body: {e}")))?;
    let text = value
        .get("policy")
        .and_then(|v| v.as_str())
        .ok_or_else(|| bad("policy is required"))?;
    let id = id.trim();
    let current =
        state
            .store
            .set_app_limit(auth.owner_user_id(), id, auth.has_users_admin(), Some(text))?;
    let current = current.ok_or_else(|| bad("the limit was not stored"))?;
    json_ok(limit_json(id, &current))
}

/// `GET /v1/apps/{id}/limit`: the current limit; 404 when none is set.
async fn get_app_limit(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetAppLimit", SCOPE)?;
    let id = id.trim();
    match state
        .store
        .get_app_limit(auth.owner_user_id(), id, auth.has_users_admin())?
    {
        Some(l) => json_ok(limit_json(id, &l)),
        None => Err(OrchestratorError::NotFound("the App has no limit".into()).into()),
    }
}

/// `DELETE /v1/apps/{id}/limit`: clears the limit (kept in the history). Same roles as set.
async fn clear_app_limit(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "ClearAppLimit", SCOPE)?;
    let id = id.trim();
    state
        .store
        .set_app_limit(auth.owner_user_id(), id, auth.has_users_admin(), None)?;
    json_ok(serde_json::json!({ "appId": id, "cleared": true }))
}

/// `GET /v1/apps/{id}/limit/history`: every change, oldest first, clears included.
async fn app_limit_history(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetAppLimit", SCOPE)?;
    let id = id.trim();
    let entries =
        state
            .store
            .app_limit_history(auth.owner_user_id(), id, auth.has_users_admin())?;
    json_ok(serde_json::json!({
        "entries": entries.iter().map(|l| limit_json(id, l)).collect::<Vec<_>>(),
    }))
}

/// The JSON of one switches record (AS-R3, AS-R4).
fn surface_json(
    id: &str,
    surface: &crate::app_surface::Surface,
    row: Option<&crate::apps::AppSurfaceRow>,
) -> serde_json::Value {
    let mut v = serde_json::json!({
        "appId": id,
        "surface": surface.to_json(),
        "digest": surface.digest(),
        "seq": row.map_or(0, |r| r.seq),
        "isDefault": row.is_none(),
        // What runs really get, and why each switch is off (HH-R43, HH-R44).
        "effective": surface.effective().to_json(),
        "off": surface.off_reasons(),
    });
    if let Some(r) = row {
        v["setBy"] = serde_json::Value::String(r.set_by.clone());
        v["setAt"] = serde_json::Value::from(r.set_at);
    }
    v
}

/// A stored row read back; a row that no longer parses is an error naming the App, never the
/// default (AS-R14).
fn stored_surface(
    id: &str,
    row: Option<&crate::apps::AppSurfaceRow>,
) -> Result<crate::app_surface::Surface, OrchestratorError> {
    match row {
        None => Ok(crate::app_surface::Surface::default_record()),
        Some(r) => crate::app_surface::Surface::from_stored(&r.surface_json).map_err(|e| {
            OrchestratorError::Core(format!("the switches of App {id} are unusable: {e}"))
        }),
    }
}

/// `GET /v1/apps/{id}/surface`: the App's switches, or the answer preset when none are set. The
/// owner, an org admin, or the App's own key.
async fn get_app_surface(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    let id = id.trim();
    match auth.app_key() {
        Some(own) if id == own => {}
        Some(_) => {
            return Err(OrchestratorError::PermissionDenied(
                crate::api::auth::APP_KEY_REFUSAL.into(),
            )
            .into())
        }
        None => state.pdp.authorize(&auth, "GetAppSurface", SCOPE)?,
    }
    let row = state
        .store
        .get_app_surface(auth.owner_user_id(), id, auth.has_users_admin())?;
    let surface = stored_surface(id, row.as_ref())?;
    json_ok(surface_json(id, &surface, row.as_ref()))
}

/// Names in `tools` that the pinned agent version does not offer (AS-R12). When the agent's tools
/// cannot be read, every name counts as unknown.
fn unknown_tools(
    state: &AppState,
    app: &AppRow,
    surface: &crate::app_surface::Surface,
) -> Vec<String> {
    let names = surface.named_tools();
    if names.is_empty() {
        return Vec::new();
    }
    let known: std::collections::HashSet<String> = crate::permissions_view::effective_permissions(
        &state.store,
        &app.owner_user_id,
        false,
        &app.agent_urn,
        app.agent_version.as_deref(),
    )
    .map(|p| {
        p.tools
            .into_iter()
            .filter(|t| t.source != "builtin")
            .map(|t| t.tool_name)
            .collect()
    })
    .unwrap_or_default();
    let mut unknown: Vec<String> = names
        .iter()
        .filter(|n| !known.contains(*n))
        .cloned()
        .collect();
    unknown.sort();
    unknown
}

/// `PUT /v1/apps/{id}/surface` `{preset?, ...switches}`: stores the App's switches. The owner while
/// the App is `staging`; only an org admin once it is `prod` (403). An App key never reaches here.
async fn set_app_surface(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    if auth.app_key().is_some() {
        return Err(
            OrchestratorError::PermissionDenied(crate::api::auth::APP_KEY_REFUSAL.into()).into(),
        );
    }
    state.pdp.authorize(&auth, "SetAppSurface", SCOPE)?;
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| bad(&format!("invalid JSON body: {e}")))?;
    let id = id.trim();
    let mut stored = None;
    let (app, row) = state.store.set_app_surface(
        auth.owner_user_id(),
        id,
        auth.has_users_admin(),
        |current| {
            // A stored row that no longer parses can only be replaced through a preset (AS-R14).
            let start = match stored_surface(id, current) {
                Ok(s) => s,
                Err(_) if value.get("preset").is_some() => {
                    crate::app_surface::Surface::default_record()
                }
                Err(e) => {
                    return Err(bad(&format!("{e}; name a preset to replace them")));
                }
            };
            let next =
                crate::app_surface::Surface::apply_put(&start, &value).map_err(|e| bad(&e))?;
            let out = (next.canonical_text(), next.digest());
            stored = Some(next);
            Ok(out)
        },
    )?;
    let surface = stored.ok_or_else(|| bad("the switches were not stored"))?;
    let payload = serde_json::json!({
        "appId": id,
        "seq": row.seq,
        "digest": row.digest,
        "setBy": row.set_by,
    });
    if let Err(e) = state.store.record_audit_event(
        "app-surface",
        "app.surface_set",
        payload.to_string().as_bytes(),
    ) {
        tracing::warn!(app_id = %id, error = %e, "could not audit an App switches change");
    }
    let mut out = surface_json(id, &surface, Some(&row));
    let unknown = unknown_tools(&state, &app, &surface);
    if !unknown.is_empty() {
        out["unknownTools"] = serde_json::json!(unknown);
    }
    json_ok(out)
}

/// `PUT /v1/apps/{id}/stage` `{stage}`: `staging` or `prod`. Org admin only.
async fn set_app_stage(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "SetAppStage", SCOPE)?;
    if !auth.has_users_admin() {
        return Err(OrchestratorError::PermissionDenied(
            "only an org admin changes an App's stage".into(),
        )
        .into());
    }
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| bad(&format!("invalid JSON body: {e}")))?;
    let stage = value
        .get("stage")
        .and_then(|v| v.as_str())
        .ok_or_else(|| bad("stage is required"))?;
    let id = id.trim();
    state.store.set_app_stage(id, stage)?;
    json_ok(serde_json::json!({ "appId": id, "stage": stage }))
}

fn ts(seconds: i64) -> Timestamp {
    Timestamp { seconds, nanos: 0 }
}

fn app_message(row: &AppRow) -> App {
    App {
        app_id: row.app_id.clone(),
        name: row.name.clone(),
        kind: row.kind.clone(),
        agent_urn: row.agent_urn.clone(),
        agent_version: row.agent_version.clone().unwrap_or_default(),
        owner_user_id: row.owner_user_id.clone(),
        created_at: Some(ts(row.created_at)),
        deactivated_at: row.deactivated_at.map(ts),
    }
}

fn bad(msg: &str) -> OrchestratorError {
    OrchestratorError::InvalidContract(msg.into())
}

/// An exact released `X.Y.Z`. A prerelease suffix (a draft included) or anything else is 400.
fn parse_released_version(raw: &str) -> Result<Version, OrchestratorError> {
    if raw.contains('-') || raw.contains('+') {
        return Err(bad(
            "agentVersion must be a released X.Y.Z; a draft or prerelease cannot be pinned",
        ));
    }
    let parts: Vec<&str> = raw.split('.').collect();
    let num = |p: &str| {
        (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse::<i32>().ok())
            .flatten()
    };
    match parts.as_slice() {
        [a, b, c] => match (num(a), num(b), num(c)) {
            (Some(major), Some(minor), Some(patch)) => Ok(Version {
                major,
                minor,
                patch,
                prerelease: String::new(),
                build: String::new(),
            }),
            _ => Err(bad("agentVersion must be X.Y.Z")),
        },
        _ => Err(bad("agentVersion must be X.Y.Z")),
    }
}

fn app_response(code: StatusCode, row: &AppRow) -> Result<Response, ApiError> {
    let (_, json) = json_response("vam.v1.App", &app_message(row))?;
    Ok(json_http_response(code, json))
}

/// `POST /v1/apps {name, agentUrn, agentVersion?}`.
async fn create_app(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CreateApp", SCOPE)?;
    let key = require_idempotency_key(&headers)?;
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| bad(&format!("invalid JSON body: {e}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| bad("body must be an object"))?;
    if object.contains_key("kind") {
        return Err(bad("kind is not accepted: an App made here is always shared").into());
    }
    let text = |field: &str| {
        object
            .get(field)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let name =
        crate::spaces::clean_label(text("name").ok_or_else(|| bad("name is required"))?, "")?;
    let agent = text("agentUrn").ok_or_else(|| bad("agentUrn is required"))?;
    // The pin is refused before the catalog is read, so a draft is 400 whatever exists.
    let requested = text("agentVersion")
        .map(parse_released_version)
        .transpose()?;
    let owner = auth.owner_user_id();
    let version = match requested {
        Some(v) => v,
        None => {
            state
                .store
                .latest_released_catalog_pin("agents", agent)?
                .version
        }
    };
    // Admission before any write: Hidden is the missing-version 404, Visible is 403.
    state
        .store
        .get_agent_at_version_visible(agent, &version, owner, false)?;
    let released = format!("{}.{}.{}", version.major, version.minor, version.patch);
    let row = state
        .store
        .create_shared_app_once(owner, &key, &name, agent, &released)?;
    app_response(StatusCode::CREATED, &row)
}

/// `GET /v1/apps?kind=&ownerUserId=&pageSize=&pageToken=`.
async fn list_apps(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(page): Query<paging::PageQuery>,
    Query(extra): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListApps", SCOPE)?;
    let size = page.size()?;
    let after = paging::pair_cursor(page.cursor("apps")?)?;
    let kind = extra
        .get("kind")
        .map(String::as_str)
        .filter(|k| !k.is_empty());
    if let Some(k) = kind {
        if k != "personal" && k != "shared" {
            return Err(bad("kind must be personal or shared").into());
        }
    }
    let owner = match extra
        .get("ownerUserId")
        .map(String::as_str)
        .filter(|o| !o.is_empty())
    {
        Some(other) if other != auth.owner_user_id() => {
            if !auth.has_users_admin() {
                return Err(OrchestratorError::PermissionDenied(
                    "ownerUserId requires users:admin".into(),
                )
                .into());
            }
            other.to_string()
        }
        _ => auth.owner_user_id().to_string(),
    };
    let mut rows = state.store.list_apps(&owner, kind, after, size + 1)?;
    let more = rows.len() > size;
    rows.truncate(size);
    let next_page_token = match (more, rows.last()) {
        (true, Some(last)) => {
            paging::token("apps", &[last.created_at.to_string(), last.app_id.clone()])
        }
        _ => String::new(),
    };
    let resp = ListAppsResponse {
        apps: rows.iter().map(app_message).collect(),
        pagination: Some(PaginationResponse { next_page_token }),
    };
    let (code, json) = json_response("vam.v1.ListAppsResponse", &resp)?;
    Ok(json_http_response(code, json))
}

/// `GET /v1/apps/{id}`: the owner's, or any for `users:admin`; else 404.
async fn get_app(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    // An App key reads its own App and nothing else, with no scope: the narrowing layer has
    // already refused every other path, and this is the second check behind it.
    match auth.app_key() {
        Some(own) if id.trim() == own => {}
        Some(_) => {
            return Err(OrchestratorError::PermissionDenied(
                crate::api::auth::APP_KEY_REFUSAL.into(),
            )
            .into())
        }
        None => state.pdp.authorize(&auth, "GetApp", SCOPE)?,
    }
    let row = state
        .store
        .get_app(auth.owner_user_id(), id.trim(), auth.has_users_admin())?;
    app_response(StatusCode::OK, &row)
}

/// `PUT /v1/apps/{id}/version {agentVersion}`: moves the pin of a shared App to another released
/// version of its agent. The owner (or `users:admin`) needs `sessions:write` and access to that
/// version, checked before anything is written.
async fn set_app_version(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "SetAppVersion", SCOPE)?;
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| bad(&format!("invalid JSON body: {e}")))?;
    let raw = value
        .get("agentVersion")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| bad("agentVersion is required"))?;
    let version = parse_released_version(raw)?;
    let owner = auth.owner_user_id();
    let app = state
        .store
        .get_app(owner, id.trim(), auth.has_users_admin())?;
    if app.kind == "shared" {
        // Admission as the App's owner, before any write: a missing version is 404.
        state.store.get_agent_at_version_visible(
            &app.agent_urn,
            &version,
            &app.owner_user_id,
            false,
        )?;
    }
    let released = format!("{}.{}.{}", version.major, version.minor, version.patch);
    let row = state
        .store
        .set_app_version(owner, id.trim(), auth.has_users_admin(), &released)?;
    app_response(StatusCode::OK, &row)
}

/// `POST /v1/apps/{id}/deactivate`: idempotent; a personal App is 400.
async fn deactivate_app(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeactivateApp", SCOPE)?;
    let row =
        state
            .store
            .deactivate_app(auth.owner_user_id(), id.trim(), auth.has_users_admin())?;
    app_response(StatusCode::OK, &row)
}

/// `POST /v1/apps/{id}/keys {name, expiresAt?}`: the owner mints an App key. The secret is in
/// the response once. `Idempotency-Key` is accepted and ignored: no replay row, so a retry
/// mints a second key.
async fn create_app_key(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CreateAppKey", SCOPE)?;
    let req: CreateAppKeyRequest = parse_json_body("vam.v1.CreateAppKeyRequest", &body)?;
    let expires_at = req.expires_at.map(|t| t.seconds);
    // The minting credential must hold what it grants: an App key's capabilities come from the
    // owner's role, so a key narrowed below that role cannot mint a key that reaches further.
    let granted = crate::apps::granted_app_key_capabilities(Some(&req.capabilities))?;
    for base in crate::apps::base_scopes_for(&granted) {
        state.pdp.authorize(&auth, "CreateAppKey", base)?;
    }
    let (record, secret) = state.store.create_app_key(
        auth.owner_user_id(),
        id.trim(),
        &req.name,
        expires_at,
        Some(&req.capabilities),
    )?;
    tracing::info!(
        app = id.trim(),
        minted_by = auth.key.record.key_id.as_str(),
        key = record.key_id.as_str(),
        "App key minted"
    );
    let resp = CreateApiKeyResponse {
        key: Some(crate::api::to_proto_key(&record)),
        secret,
    };
    let (_, json) = json_response("vam.v1.CreateApiKeyResponse", &resp)?;
    Ok(json_http_response(StatusCode::CREATED, json))
}

/// `GET /v1/apps/{id}/keys`: the owner's list of the App's keys, no secrets. Not even
/// `users:admin` reads the keys of an App it does not own.
async fn list_app_keys(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListAppKeys", SCOPE)?;
    let keys = state.store.list_app_keys(auth.owner_user_id(), id.trim())?;
    let resp = ListApiKeysResponse {
        keys: keys.iter().map(crate::api::to_proto_key).collect(),
        pagination: None,
    };
    let (code, json) = json_response("vam.v1.ListApiKeysResponse", &resp)?;
    Ok(json_http_response(code, json))
}

/// `PUT /v1/apps/{id}/owner {userId, revokeKeys?}` (`users:admin`): moves a shared App to an
/// active user who may use its agent. The App, its Spaces and its App keys move in one
/// transaction (the keys are revoked instead with `revokeKeys`). Reassign before deactivating
/// the previous owner: deactivating a user revokes every key they own, App keys included.
async fn reassign_app(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "ReassignApp", crate::keys::USERS_ADMIN_SCOPE)?;
    let req: ReassignAppRequest = parse_json_body("vam.v1.ReassignAppRequest", &body)?;
    let wanted = req.user_id.trim();
    if wanted.is_empty() {
        return Err(bad("userId is required").into());
    }
    let id = id.trim();
    let target = state.store.resolve_user(wanted)?;
    crate::users::reject_deactivated_user(&target)?;
    crate::users::reject_operator_user_admin_target(&target.user_id)?;
    let app = state.store.get_app(auth.owner_user_id(), id, true)?;
    if app.kind != "shared" {
        return Err(bad("a personal App cannot be reassigned").into());
    }
    // An App of the deployment operator moves only by a caller who holds the operator scope.
    if app.owner_user_id == crate::users::OPERATOR_USER_ID && !auth.has_keys_admin() {
        return Err(OrchestratorError::PermissionDenied(
            "an App of the operator moves only with keys:admin".into(),
        )
        .into());
    }
    // Admission before any write, as create: Hidden is the missing-version 404, Visible is 403.
    // The target's admin flag is its own role's, not the caller's.
    let pin = parse_released_version(app.agent_version.as_deref().unwrap_or_default())?;
    let target_is_admin = crate::keys::default_scopes_for_role(target.role)
        .iter()
        .any(|s| s == crate::keys::USERS_ADMIN_SCOPE);
    state.store.get_agent_at_version_visible(
        &app.agent_urn,
        &pin,
        &target.user_id,
        target_is_admin,
    )?;
    let outcome = state
        .store
        .reassign_app(id, &target.user_id, req.revoke_keys)?;
    // A fire a revoked grant left in a queue ends with it.
    for grant in &outcome.grants_revoked {
        if let Err(err) = state.store.discard_queued_fires(
            Some(grant),
            None,
            crate::gateway::GRANT_REVOKED_MESSAGE,
        ) {
            tracing::warn!("queued fire of grant {grant} not discarded: {err}");
        }
    }
    let resp = ReassignAppResponse {
        app: Some(app_message(&outcome.app)),
        keys: outcome.keys.iter().map(crate::api::to_proto_key).collect(),
        spaces_moved: outcome.spaces_moved as i32,
        grants_revoked: outcome.grants_revoked.len() as i32,
    };
    let (code, json) = json_response("vam.v1.ReassignAppResponse", &resp)?;
    Ok(json_http_response(code, json))
}

/// `POST /v1/admin/reap`: one reaper pass now (org admin). The node runs the same pass every
/// minute; this makes it testable and lets an admin act at once.
async fn reap_now(State(state): State<AppState>, auth: AuthContext) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    if !auth.has_users_admin() {
        return Err(OrchestratorError::PermissionDenied(
            "only an org admin runs the reaper".into(),
        )
        .into());
    }
    let layout = vam_storage::Drive9Layout::new(crate::api::drive9_root());
    let store = state.store.clone();
    let round = tokio::task::spawn_blocking(move || {
        let queues = crate::app_queue::queues();
        crate::app_retention::reaping::reap(&store, &layout, queues, crate::spaces::now(), true)
    });
    let reaped = round
        .await
        .map_err(|e| OrchestratorError::Core(format!("the reaper stopped: {e}")))??;
    json_ok(serde_json::json!({
        "reaped": reaped.deleted.len(), "spaceIds": reaped.deleted,
        "emptied": reaped.emptied.len(), "emptiedSpaceIds": reaped.emptied,
    }))
}

fn quota_json(app_id: &str, q: crate::app_quota::AppQuota) -> serde_json::Value {
    let mut value = q.to_json();
    value["appId"] = app_id.into();
    value
}

/// `PUT /v1/apps/{id}/quota` `{maxConcurrentRuns?, spaceCreatesPerMinute?}`: the App's caps (each
/// 1 to 100000; defaults 10 and 30). The owner while the App is staging, an org admin always.
async fn set_app_quota(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "SetAppQuota", SCOPE)?;
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| bad(&format!("invalid JSON body: {e}")))?;
    let id = id.trim();
    let set =
        state
            .store
            .set_app_quota(auth.owner_user_id(), id, auth.has_users_admin(), &value)?;
    json_ok(quota_json(id, set))
}

/// `GET /v1/apps/{id}/quota`: the App's caps, the defaults when none were set.
async fn get_app_quota(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetAppQuota", SCOPE)?;
    let id = id.trim();
    state
        .store
        .get_app(auth.owner_user_id(), id, auth.has_users_admin())?;
    json_ok(quota_json(id, state.store.app_quota(id)?))
}

fn retention_json(app_id: &str, r: crate::app_retention::Retention) -> serde_json::Value {
    let mut value = r.to_json();
    value["appId"] = app_id.into();
    value
}

/// `PUT /v1/apps/{id}/retention` `{mode: keep|idle_ttl, idleTtlSeconds?}`: how long the App's idle
/// Spaces live (at most 30 days). The owner while the App is staging, an org admin always.
async fn set_app_retention(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "SetAppRetention", SCOPE)?;
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| bad(&format!("invalid JSON body: {e}")))?;
    let mode = value
        .get("mode")
        .and_then(|v| v.as_str())
        .ok_or_else(|| bad("mode is required"))?;
    let ttl = match value.get("idleTtlSeconds") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .ok_or_else(|| bad("idleTtlSeconds must be a whole number of seconds"))?,
        ),
    };
    let retention = crate::app_retention::Retention::parse(mode, ttl)?;
    let id = id.trim();
    let set = state.store.set_app_retention(
        auth.owner_user_id(),
        id,
        auth.has_users_admin(),
        retention,
    )?;
    json_ok(retention_json(id, set))
}

/// `GET /v1/apps/{id}/retention`: the App's retention, its default when none was set.
async fn get_app_retention(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetAppRetention", SCOPE)?;
    let id = id.trim();
    state
        .store
        .get_app(auth.owner_user_id(), id, auth.has_users_admin())?;
    json_ok(retention_json(id, state.store.app_retention(id)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_released_triplet_parses() {
        let v = parse_released_version("1.2.3").unwrap();
        assert_eq!((v.major, v.minor, v.patch), (1, 2, 3));
        for bad in [
            "1.0.1-draft",
            "1.0.0-rc.1",
            "1.0",
            "a.b.c",
            "1.0.0+b",
            "1..0",
            "-1.0.0",
        ] {
            assert!(parse_released_version(bad).is_err(), "{bad}");
        }
    }
}
