//! Space upgrade (self-aware S2): the version fields of a Space and
//! `POST /v1/spaces/{id}/agent-version`.
//!
//! The Space row is the authority for the pinned agent version. `workspace.json` keeps the
//! version last run there and is moved at the next session start. One function,
//! [`set_space_agent_version`], holds every check; the route calls it.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use serde_json::json;
use vam_storage::WorkspaceAgentVersion;

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, inbox, AppState};
use crate::error::OrchestratorError;
use crate::space_upgrade::{is_newer, parse_version_label, while_no_run_starts};
use crate::spaces::SpaceRow;

const SCOPE: &str = "sessions:write";

pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/spaces/{id}/agent-version", post(set_agent_version))
}

/// What `GET /v1/spaces` shows about a Space's version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct VersionView {
    pub agent_version: String,
    pub previous_agent_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub pinned_version_yanked: bool,
}

/// The pin of a Space, backfilled once from `workspace.json` when the row has none yet.
fn pinned_label(state: &AppState, owner: &str, row: &SpaceRow) -> Option<String> {
    if let Some(label) = row.agent_version.clone() {
        return Some(label);
    }
    row.agent_urn.as_deref().filter(|u| !u.is_empty())?;
    let meta = super::read_bound_workspace_meta(&row.space_id)
        .ok()
        .flatten()?;
    let label = meta.agent_version?.label();
    if let Err(error) = state
        .store
        .backfill_space_agent_version(owner, &row.space_id, &label)
    {
        tracing::warn!(%error, space = %row.space_id, "could not backfill a Space's agent version");
    }
    Some(label)
}

/// The version fields of a Space for this caller.
pub(super) fn view_for(state: &AppState, auth: &AuthContext, row: &SpaceRow) -> VersionView {
    let owner = auth.owner_user_id();
    let mut view = VersionView {
        previous_agent_version: row.previous_agent_version.clone().unwrap_or_default(),
        ..VersionView::default()
    };
    let Some(label) = pinned_label(state, owner, row) else {
        return view;
    };
    view.agent_version = label.clone();
    let (Some(pin), Some(urn)) = (
        parse_version_label(&label),
        row.agent_urn.as_deref().filter(|u| !u.is_empty()),
    ) else {
        return view;
    };
    if pin.is_draft() {
        return view;
    }
    view.pinned_version_yanked = matches!(
        state.store.agent_version_channel(urn, &pin),
        Ok(Some(channel)) if channel == "yanked"
    );
    // The newest release the caller may run; a newest one they may not run hides the field.
    if let Ok(Some(latest)) = state.store.latest_released_agent_version(urn) {
        let runnable = state
            .store
            .get_agent_at_version_visible(urn, &latest.to_spec(), owner, auth.has_users_admin())
            .is_ok();
        if runnable {
            view.update_available = is_newer(&latest, &pin);
            view.latest_version = latest.label();
        }
    }
    view
}

/// The request of `POST /v1/spaces/{id}/agent-version`.
struct Request {
    version: Option<String>,
    rollback: bool,
    agent_urn: Option<String>,
}

fn parse_request(body: &str) -> Result<Request, OrchestratorError> {
    let value: serde_json::Value =
        serde_json::from_str(if body.trim().is_empty() { "{}" } else { body })
            .map_err(|e| OrchestratorError::InvalidContract(format!("invalid JSON body: {e}")))?;
    let text = |name: &str| {
        value
            .get(name)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let rollback = value
        .get("rollback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let version = text("version");
    if rollback == version.is_some() {
        return Err(OrchestratorError::InvalidContract(
            "send either version (a label, or latest) or rollback: true".into(),
        ));
    }
    Ok(Request {
        version,
        rollback,
        agent_urn: text("agentUrn"),
    })
}

/// What changed.
pub(super) struct Change {
    pub row: SpaceRow,
    pub from: String,
    pub changed: bool,
    pub threads_starting_fresh: Vec<String>,
}

/// What the model of a thread was shown: the agent's skills and capabilities. The host does not
/// assemble the tool catalog (the guest does), so this is the host's proxy for "the tools may
/// differ": two versions with the same skill refs and capabilities offer the same tools.
fn tool_surface(
    state: &AppState,
    urn: &str,
    pin: &WorkspaceAgentVersion,
    owner: &str,
    admin: bool,
) -> Option<String> {
    use prost::Message;
    use sha2::{Digest, Sha256};
    let spec = state
        .store
        .get_agent_at_version_admitted(urn, &pin.to_spec(), owner, admin)
        .ok()?;
    let mut hasher = Sha256::new();
    for skill in &spec.skill_refs {
        hasher.update(skill.encode_to_vec());
    }
    hasher.update(b"|");
    hasher.update(spec.overlay.map(|o| o.encode_to_vec()).unwrap_or_default());
    Some(format!("{:x}", hasher.finalize()))
}

/// The skill tools the move removed or changed, when only skill refs differ (the overlay is the
/// same and both versions read). `None` means the host cannot tell which tools differ, so every
/// thread is marked.
fn changed_skill_tools(
    state: &AppState,
    urn: &str,
    from: &WorkspaceAgentVersion,
    to: &WorkspaceAgentVersion,
    owner: &str,
    admin: bool,
) -> Option<std::collections::BTreeSet<String>> {
    let read = |pin: &WorkspaceAgentVersion| {
        state
            .store
            .get_agent_at_version_admitted(urn, &pin.to_spec(), owner, admin)
            .ok()
    };
    let (old, new) = (read(from)?, read(to)?);
    if old.overlay != new.overlay {
        return None;
    }
    let before = crate::permissions_migrate::skill_tool_digests(&state.store, &old, owner).ok()?;
    let after = crate::permissions_migrate::skill_tool_digests(&state.store, &new, owner).ok()?;
    // A skill ref the host could not load offers no tools it can name: do not trust the diff.
    if before.is_empty() != old.skill_refs.is_empty()
        || after.is_empty() != new.skill_refs.is_empty()
    {
        return None;
    }
    Some(
        before
            .iter()
            .filter(|(target, digest)| after.get(*target) != Some(*digest))
            .map(|(target, _)| target.clone())
            .collect(),
    )
}

/// Marks the threads of a Space that must continue in a new thread because the move changed
/// the tool surface, and clears the marks on a rollback. Returns the marked thread ids.
fn threads_starting_fresh(
    state: &AppState,
    auth: &AuthContext,
    space_id: &str,
    urn: &str,
    from: &WorkspaceAgentVersion,
    to: &WorkspaceAgentVersion,
    rollback: bool,
) -> Result<Vec<String>, OrchestratorError> {
    let owner = auth.owner_user_id();
    if rollback {
        state.store.clear_threads_fresh_start(owner, space_id)?;
        return Ok(Vec::new());
    }
    let admin = auth.has_users_admin();
    let before = tool_surface(state, urn, from, owner, admin);
    let after = tool_surface(state, urn, to, owner, admin);
    // A surface the host cannot read is treated as changed: replay is the unsafe choice.
    if before.is_some() && before == after {
        return Ok(Vec::new());
    }
    if let Some(changed) = changed_skill_tools(state, urn, from, to, owner, admin) {
        return state
            .store
            .mark_threads_fresh_start_using(owner, space_id, &changed);
    }
    state.store.mark_threads_fresh_start(owner, space_id)
}

/// Moves a Space's pin to `request`'s target. Every check is here; the route and the CLI go
/// through it. A Space that is not the caller's is "not found".
fn set_space_agent_version(
    state: &AppState,
    auth: &AuthContext,
    space_id: &str,
    request: &Request,
) -> Result<Change, OrchestratorError> {
    let owner = auth.owner_user_id();
    let row = state.store.get_space(owner, space_id)?;
    let Some(urn) = row.agent_urn.clone().filter(|u| !u.is_empty()) else {
        return Err(OrchestratorError::InvalidContract(
            "this Space has no agent yet; it takes one with its first run".into(),
        ));
    };
    if request.agent_urn.as_deref().is_some_and(|u| u != urn) {
        return Err(OrchestratorError::InvalidContract(
            "switching a Space to another agent is not an upgrade".into(),
        ));
    }
    let current = pinned_label(state, owner, &row).ok_or_else(|| {
        OrchestratorError::InvalidContract(
            "this Space has not run yet, so it has no version to move".into(),
        )
    })?;
    let view = {
        let fresh = state.store.get_space(owner, space_id)?;
        view_for(state, auth, &fresh)
    };
    let target = if request.rollback {
        row.previous_agent_version
            .clone()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                OrchestratorError::InvalidContract(
                    "this Space has no earlier version to go back to".into(),
                )
            })?
    } else {
        match request.version.as_deref().unwrap_or_default() {
            "latest" => Some(view.latest_version.clone())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    OrchestratorError::InvalidContract("no released version to move to".into())
                })?,
            label => label.to_string(),
        }
    };
    let pin: WorkspaceAgentVersion = parse_version_label(&target).ok_or_else(|| {
        OrchestratorError::InvalidContract(format!("'{target}' is not a version like 1.2.0"))
    })?;
    // Released versions, and the caller's own draft; the agent access rule applies, so a
    // version the caller may not run is as missing as a foreign draft.
    state.store.get_agent_at_version_visible(
        &urn,
        &pin.to_spec(),
        owner,
        auth.has_users_admin(),
    )?;
    if matches!(
        state.store.agent_version_channel(&urn, &pin)?,
        Some(channel) if channel == "yanked"
    ) {
        return Err(OrchestratorError::AgentVersionYanked {
            workspace_id: space_id.to_string(),
            version: target,
            latest: Some(view.latest_version).filter(|v| !v.is_empty()),
        });
    }
    if parse_version_label(&current).is_some_and(|c| c.matches(&pin) && c.label() == pin.label()) {
        return Ok(Change {
            row: state.store.get_space(owner, space_id)?,
            from: current,
            changed: false,
            threads_starting_fresh: Vec::new(),
        });
    }
    // The busy check and the write run while no run start is in progress on the Space, and
    // a start waits for them: no run is admitted between the two.
    let written = while_no_run_starts(space_id, || -> Result<SpaceRow, OrchestratorError> {
        if let Some(run_id) = inbox::holding_run(state, space_id)? {
            return Err(OrchestratorError::SpaceBusy {
                space_id: space_id.to_string(),
                run_id,
            });
        }
        state
            .store
            .set_space_agent_version_row(owner, space_id, &current, &pin.label())
    })
    .map_err(|_| OrchestratorError::SpaceBusy {
        space_id: space_id.to_string(),
        run_id: "starting".to_string(),
    })??;
    let from_pin = parse_version_label(&current).unwrap_or_else(|| pin.clone());
    let fresh = threads_starting_fresh(
        state,
        auth,
        space_id,
        &urn,
        &from_pin,
        &pin,
        request.rollback,
    )?;
    let payload = json!({
        "spaceId": space_id,
        "agentUrn": urn,
        "from": current,
        "to": pin.label(),
        "rollback": request.rollback,
    })
    .to_string();
    state.store.record_identity_audit_event(
        owner,
        "vam.v1.space.agent_version_changed",
        payload.as_bytes(),
    )?;
    state
        .store
        .raise_agent_updated(owner, space_id, &urn, &pin.label());
    Ok(Change {
        row: written,
        from: current,
        changed: true,
        threads_starting_fresh: fresh,
    })
}

/// Moves the caller's Space to `version`, as the route does: the fix of a withdrawn-version
/// denial answered on its card (`api/change_requests.rs`). Needs the route's own scope.
pub(super) fn move_space_to_version(
    state: &AppState,
    auth: &AuthContext,
    space: &str,
    version: &str,
) -> Result<(), OrchestratorError> {
    state.pdp.authorize(auth, "SetSpaceAgentVersion", SCOPE)?;
    let space_id = crate::spaces::space_for_route(&state.store, auth.owner_user_id(), space)?;
    let request = Request {
        version: Some(version.to_string()),
        rollback: false,
        agent_urn: None,
    };
    set_space_agent_version(state, auth, &space_id, &request).map(|_| ())
}

/// Whether `space` is known not to sit at `version`: a move that failed after its write (while
/// starting threads fresh or auditing) has still moved the Space, and a Space that cannot be
/// read may have moved too, so only a successful read of another version answers `true`.
pub(super) fn space_not_at_version(
    state: &AppState,
    auth: &AuthContext,
    space: &str,
    version: &str,
) -> bool {
    let owner = auth.owner_user_id();
    let Some(want) = parse_version_label(version) else {
        return false;
    };
    let Ok(row) = crate::spaces::space_for_route(&state.store, owner, space)
        .and_then(|id| state.store.get_space(owner, &id))
    else {
        return false;
    };
    row.agent_version
        .as_deref()
        .and_then(parse_version_label)
        .is_none_or(|have| have.label() != want.label())
}

async fn set_agent_version(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "SetSpaceAgentVersion", SCOPE)?;
    let key = require_idempotency_key(&headers)?;
    let owner = auth.owner_user_id();
    let space_id = crate::spaces::space_for_route(&state.store, owner, &id)?;
    let request = parse_request(&body)?;
    // A retry with the key of an earlier upgrade of this Space answers with the Space as it is.
    let replay = match state.store.space_version_key_space(owner, &key)? {
        Some(space) if space == space_id => true,
        Some(_) => {
            return Err(OrchestratorError::InvalidContract(
                "this Idempotency-Key was used for another Space".into(),
            )
            .into())
        }
        None => false,
    };
    let change = if replay {
        Change {
            row: state.store.get_space(owner, &space_id)?,
            from: String::new(),
            changed: false,
            threads_starting_fresh: Vec::new(),
        }
    } else {
        let change = set_space_agent_version(&state, &auth, &space_id, &request)?;
        state
            .store
            .reserve_space_version_key(owner, &key, &space_id)?;
        change
    };
    let _ = change.from;
    super::spaces::space_response(
        &state,
        &auth,
        &change.row,
        change.changed,
        json!(change.threads_starting_fresh),
    )
}
