use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::catalog_auth::{
    require_catalog_read, require_publish_grant, require_release_authorization,
};
use crate::api::error::{json_response, parse_json_body, ApiError};
use crate::api::{ensure_ready, json_http_response, percent_decode_path, AppState};
use crate::catalog::CatalogVersionRow;
use crate::catalog_publish::ReleaseMeta;
use crate::error::OrchestratorError;
use vam_spec::v1::{
    CatalogVersionEntry, ListCatalogVersionsResponse, ReleaseAgentResponse, ReleaseCatalogRequest,
    ReleasePlaybookResponse, ReleasePolicyResponse, ReleaseSkillResponse, SkillChannel, Version,
};

pub fn agent_release_route() -> axum::routing::MethodRouter<AppState> {
    axum::routing::post(release_agent_wildcard)
}

pub fn playbook_release_route() -> axum::routing::MethodRouter<AppState> {
    axum::routing::post(release_playbook_wildcard)
}

pub fn skill_release_route() -> axum::routing::MethodRouter<AppState> {
    axum::routing::post(release_skill_wildcard)
}

pub fn policy_release_route() -> axum::routing::MethodRouter<AppState> {
    axum::routing::post(release_policy_wildcard)
}

pub(crate) async fn release_agent_wildcard(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(rest): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    let urn = parse_release_urn(&rest)?;
    ensure_ready(&state, true)?;
    // Authorize before the body is read: a caller without `catalog:write` gets 403 whatever it sent.
    state.pdp.authorize(&auth, "PutCatalog", "catalog:write")?;
    let (version, note) = parse_release_request(&body)?;
    // Agent access: a Hidden agent answers as a missing URN does, so this runs after the
    // publish grant (a missing URN is refused for that first) and before the owner check.
    require_publish_grant(&auth)?;
    state
        .store
        .refuse_hidden_agent(&urn, auth.owner_user_id(), auth.has_users_admin(), || {
            crate::owner::catalog_owner_not_found("agent", &urn)
        })?;
    require_release_authorization(&state.store, &auth, "agents", &urn, "agent")?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    // An `allow` on `builtin:ask_person` is refused here, before anything is released: a request
    // to a colleague always asks the person, so an allow could never do what it says (AC-R28).
    refuse_allow_on_ask_person(&state.store, &urn)?;
    let meta = release_meta(&note, &auth);
    // Read before the release: the version this one follows.
    let previous = state
        .store
        .latest_released_catalog_pin("agents", &urn)
        .ok()
        .and_then(|pin| state.store.get_agent_at_version(&urn, &pin.version).ok());
    let spec = state.store.release_agent_with_meta(&urn, &version, &meta)?;
    let warnings = crate::node_base::image_drop_warnings(&state.store, previous.as_ref(), &spec);
    // Bake the snapshot this version will restore from, in the background, before its first run.
    if let Some(short) = spec
        .image_ref
        .as_ref()
        .and_then(vam_spec::image_ref::ref_to_short)
    {
        let request = spec
            .resource_requirements
            .as_ref()
            .map(|r| (r.vcpu_count, r.memory_mib));
        let size = crate::vm_size::SizeClasses::from_env()
            .resolve_floor(request, crate::node_base::image_floor(&short));
        crate::golden_queue::want(&short, size.size.vcpu, size.size.mem_mib);
    }
    let resp = ReleaseAgentResponse {
        spec: Some(spec),
        warnings,
    };
    let (code, json) = json_response("vam.v1.ReleaseAgentResponse", &resp)?;
    Ok(json_http_response(code, json))
}

/// 400 when the draft about to be released gives `builtin:ask_person` the decision `allow`.
/// A missing or unreadable draft passes: the release itself answers for it.
pub(crate) fn refuse_allow_on_ask_person(
    store: &crate::workflow::SqliteWorkflowStore,
    urn: &str,
) -> Result<(), OrchestratorError> {
    use prost::Message;
    let Ok(draft) = store.draft_for_freeze(crate::catalog::CatalogKind::Agent, urn) else {
        return Ok(());
    };
    let Ok(spec) = vam_spec::v1::AgentSpec::decode(draft.spec_bytes.as_slice()) else {
        return Ok(());
    };
    if crate::ask_person::has_allow_rule(spec.permissions.as_ref()) {
        return Err(OrchestratorError::InvalidContract(
            "builtin:ask_person cannot be allowed: every request to a colleague asks the person \
             first. Set the rule to ask and release again."
                .into(),
        ));
    }
    // The same for the two tools that answer a colleague's request (AC-R44).
    if let Some(target) = crate::request_reply::allow_rule_target(spec.permissions.as_ref()) {
        return Err(OrchestratorError::InvalidContract(format!(
            "{target} cannot be allowed: every answer to a colleague asks the person first. \
             Set the rule to ask and release again."
        )));
    }
    Ok(())
}

async fn release_playbook_wildcard(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(rest): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    let urn = parse_release_urn(&rest)?;
    ensure_ready(&state, true)?;
    // Authorize before the body is read: a caller without `catalog:write` gets 403 whatever it sent.
    state.pdp.authorize(&auth, "PutCatalog", "catalog:write")?;
    let (version, note) = parse_release_request(&body)?;
    require_release_authorization(&state.store, &auth, "playbooks", &urn, "playbook")?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let meta = release_meta(&note, &auth);
    let spec = state
        .store
        .release_playbook_with_meta(&urn, &version, &meta)?;
    let resp = ReleasePlaybookResponse { spec: Some(spec) };
    let (code, json) = json_response("vam.v1.ReleasePlaybookResponse", &resp)?;
    Ok(json_http_response(code, json))
}

async fn release_skill_wildcard(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(rest): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    let urn = parse_release_urn(&rest)?;
    ensure_ready(&state, true)?;
    // Authorize before the body is read: a caller without `catalog:write` gets 403 whatever it sent.
    state.pdp.authorize(&auth, "PutCatalog", "catalog:write")?;
    let (version, note) = parse_release_request(&body)?;
    require_release_authorization(&state.store, &auth, "skills", &urn, "skill")?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    crate::node_base::check_draft_skill(&state.store, &urn, auth.owner_user_id())?;
    let meta = release_meta(&note, &auth);
    let spec = state.store.release_skill_with_meta(&urn, &version, &meta)?;
    let resp = ReleaseSkillResponse { spec: Some(spec) };
    let (code, json) = json_response("vam.v1.ReleaseSkillResponse", &resp)?;
    Ok(json_http_response(code, json))
}

async fn release_policy_wildcard(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(rest): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    let urn = parse_release_urn(&rest)?;
    ensure_ready(&state, true)?;
    // Authorize before the body is read: a caller without `catalog:write` gets 403 whatever it sent.
    state.pdp.authorize(&auth, "PutCatalog", "catalog:write")?;
    let (version, note) = parse_release_request(&body)?;
    require_release_authorization(&state.store, &auth, "policies", &urn, "policy")?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let meta = release_meta(&note, &auth);
    let record = state
        .store
        .release_policy_with_meta(&urn, &version, &meta)?;
    let resp = ReleasePolicyResponse {
        record: Some(record),
    };
    let (code, json) = json_response("vam.v1.ReleasePolicyResponse", &resp)?;
    Ok(json_http_response(code, json))
}

/// `GET /v1/<kind>/<urn>/versions`: the artifact's version history. Released
/// rows are visible to every catalog reader. The caller's draft is listed
/// first only for its owner, or for a caller with `users:admin`.
pub(crate) fn versions_response(
    state: &AppState,
    auth: &AuthContext,
    table: &str,
    urn_raw: &str,
) -> Result<Response, ApiError> {
    require_catalog_read(auth)?;
    let urn = percent_decode_path(urn_raw);
    let rows = state.store.list_catalog_versions(
        table,
        &urn,
        auth.owner_user_id(),
        auth.has_users_admin(),
    )?;
    let resp = ListCatalogVersionsResponse {
        versions: rows.into_iter().map(version_entry).collect(),
    };
    let (code, json) = json_response("vam.v1.ListCatalogVersionsResponse", &resp)?;
    Ok(json_http_response(code, json))
}

fn release_meta<'a>(note: &'a str, auth: &'a AuthContext) -> ReleaseMeta<'a> {
    ReleaseMeta {
        note,
        released_by: Some(auth.owner_user_id()),
    }
}

fn version_entry(row: CatalogVersionRow) -> CatalogVersionEntry {
    let released = row.channel == SkillChannel::Released;
    CatalogVersionEntry {
        version: Some(row.version),
        channel: row.channel as i32,
        digest: row.digest,
        released_by: row.released_by,
        released_at: released.then(|| unix_to_timestamp(row.released_at)),
        updated_at: (!released).then(|| unix_to_timestamp(row.updated_at)),
        note: row.note,
    }
}

fn unix_to_timestamp(secs: i64) -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: secs,
        nanos: 0,
    }
}

fn parse_release_urn(rest: &str) -> Result<String, ApiError> {
    let rest = rest.trim_start_matches('/');
    let Some(urn_raw) = rest.strip_suffix("/release") else {
        return Err(OrchestratorError::NotFound(format!("POST /v1/catalog/{rest}")).into());
    };
    Ok(percent_decode_path(urn_raw))
}

/// The version and the optional note. The note is trimmed and length-checked
/// in the store, so an over-long note is a 400.
fn parse_release_request(body: &str) -> Result<(Version, String), ApiError> {
    let req: ReleaseCatalogRequest = parse_json_body("vam.v1.ReleaseCatalogRequest", body)?;
    let version = req.version.ok_or_else(|| {
        OrchestratorError::InvalidContract("ReleaseCatalogRequest.version is required".into())
    })?;
    if !version.prerelease.is_empty() {
        return Err(OrchestratorError::InvalidContract(
            "release version must not include a prerelease suffix".into(),
        )
        .into());
    }
    Ok((version, req.note))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::v1::{
        AgentPermissions, AgentSpec, PermissionDecision, PermissionRule, ResourceId,
        ToolPermissions,
    };

    const URN: &str = "urn:vam:agent:local.vam.dev/acme/asker";

    fn agent(rule: Option<(&str, PermissionDecision)>) -> AgentSpec {
        AgentSpec {
            resource_id: Some(ResourceId { urn: URN.into() }),
            display_name: "Asker".into(),
            description: "release test".into(),
            role: "assistant".into(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
            ),
            permissions: rule.map(|(target, decision)| AgentPermissions {
                tools: Some(ToolPermissions {
                    rules: vec![PermissionRule {
                        target: target.into(),
                        decision: decision as i32,
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn check(rule: Option<(&str, PermissionDecision)>) -> Result<(), OrchestratorError> {
        let store = crate::workflow::SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        store.create_user("owner", "owner").unwrap();
        store.put_agent_with_owner(&agent(rule), "owner").unwrap();
        refuse_allow_on_ask_person(&store, URN)
    }

    #[test]
    fn allow_on_the_reply_tools_is_refused() {
        for target in ["builtin:request_reply", "builtin:request_decline"] {
            let err = check(Some((target, PermissionDecision::Allow))).unwrap_err();
            assert!(
                matches!(&err, OrchestratorError::InvalidContract(m) if m.contains(target)),
                "{err:?}"
            );
            check(Some((target, PermissionDecision::Ask))).unwrap();
            check(Some((target, PermissionDecision::Deny))).unwrap();
        }
        check(Some(("tools:*", PermissionDecision::Allow))).unwrap();
        check(None).unwrap();
    }

    #[test]
    fn allow_on_ask_person_is_refused() {
        let err = check(Some(("builtin:ask_person", PermissionDecision::Allow))).unwrap_err();
        assert!(
            matches!(&err, OrchestratorError::InvalidContract(m) if m.contains("builtin:ask_person")),
            "{err:?}"
        );
        // Only an allow on exactly this tool is refused.
        check(Some(("builtin:ask_person", PermissionDecision::Ask))).unwrap();
        check(Some(("builtin:ask_person", PermissionDecision::Deny))).unwrap();
        check(Some(("builtin:delegate_run", PermissionDecision::Allow))).unwrap();
        check(Some(("tools:*", PermissionDecision::Allow))).unwrap();
        check(None).unwrap();
        // No draft: the release answers for itself.
        let store = crate::workflow::SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        refuse_allow_on_ask_person(&store, URN).unwrap();
    }
}
