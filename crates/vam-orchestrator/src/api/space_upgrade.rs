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
use crate::app_idle::{put_app_away, PutAway, RUN_START_WAIT};
use crate::app_queue::{queues, SpaceQueues};
use crate::error::OrchestratorError;
use crate::page_data::turn::{EndAppSession, Machines};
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

/// A move that passed every check.
struct Checked {
    urn: String,
    current: String,
    pin: WorkspaceAgentVersion,
}

impl Checked {
    /// The Space is at the target already.
    fn stays(&self) -> bool {
        parse_version_label(&self.current)
            .is_some_and(|c| c.matches(&self.pin) && c.label() == self.pin.label())
    }
}

fn check_move(
    state: &AppState,
    auth: &AuthContext,
    space_id: &str,
    request: &Request,
) -> Result<Checked, OrchestratorError> {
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
    Ok(Checked { urn, current, pin })
}

/// Moves a Space's pin to `request`'s target. Every check is here; the route and the CLI go
/// through it. A Space that is not the caller's is "not found".
async fn set_space_agent_version<E: EndAppSession + Clone>(
    state: &AppState,
    auth: &AuthContext,
    space_id: &str,
    request: &Request,
    queues: &SpaceQueues,
    machines: &E,
) -> Result<Change, OrchestratorError> {
    let owner = auth.owner_user_id();
    let mut next = check_move(state, auth, space_id, request)?;
    let unchanged = |from: String| -> Result<Change, OrchestratorError> {
        Ok(Change {
            row: state.store.get_space(owner, space_id)?,
            from,
            changed: false,
            threads_starting_fresh: Vec::new(),
        })
    };
    if next.stays() {
        return unchanged(next.current);
    }
    let busy = |run_id: String| OrchestratorError::SpaceBusy {
        space_id: space_id.to_string(),
        run_id,
    };
    let refuse_if_held = || match inbox::holding_run(state, space_id)? {
        Some(run_id) => Err(busy(run_id)),
        None => Ok(()),
    };
    while_no_run_starts(space_id, refuse_if_held).map_err(|_| busy("starting".to_string()))??;
    // The app's machine is put away first, and the Space stays held until the version is
    // written (FA-R164).
    let away = put_app_away(
        &state.store,
        queues,
        machines,
        space_id,
        RUN_START_WAIT,
        false,
    )
    .await
    .map_err(|e| match e {
        OrchestratorError::AgentRunning { run_id, .. } => busy(run_id),
        e => e,
    })?;
    let _hold = match away {
        PutAway::Free(hold) => hold,
        PutAway::Working(live) | PutAway::Stuck(live) => {
            let run_id = state.store.find_run_id_for_session(&live.session_id)?;
            return Err(busy(run_id.unwrap_or_else(|| "unknown".to_string())));
        }
    };
    // The checks again: the Space may have moved while this waited.
    next = check_move(state, auth, space_id, request)?;
    if next.stays() {
        return unchanged(next.current);
    }
    let Checked { urn, current, pin } = next;
    // The busy check and the write run while no run start is in progress on the Space, and
    // a start waits for them: no run is admitted between the two.
    // Outside the closure: a panic in it would poison the start guard of every test.
    #[cfg(test)]
    assert!(queues.held_alone(space_id), "written without the hold");
    let written = while_no_run_starts(space_id, || -> Result<SpaceRow, OrchestratorError> {
        refuse_if_held()?;
        state
            .store
            .set_space_agent_version_row(owner, space_id, &current, &pin.label())
    })
    .map_err(|_| busy("starting".to_string()))??;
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
pub(super) async fn move_space_to_version(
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
    set_space_agent_version(state, auth, &space_id, &request, queues(), &machines(state))
        .await
        .map(|_| ())
}

fn machines(state: &AppState) -> Machines {
    Machines {
        manager: state.manager.clone(),
        layout: crate::manager::drive9_layout(),
    }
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
        let change = set_space_agent_version(
            &state,
            &auth,
            &space_id,
            &request,
            queues(),
            &machines(&state),
        )
        .await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_idle::made_up::Machines as MadeUp;
    use crate::keys::{ApiKeyRecord, AuthSource, AuthenticatedKey};
    use crate::session::ObservedState;
    use crate::spaces::DefaultKind;
    use crate::users::UserRole;
    use crate::workflow::SqliteWorkflowStore;
    use std::sync::{Arc, Mutex};
    use vam_spec::v1::{AgentSpec, ResourceId};

    const URN: &str = "urn:vam:agent:local.vam.dev/acme/snacks";

    struct Rig {
        state: AppState,
        auth: AuthContext,
        space: String,
        queues: Arc<SpaceQueues>,
        from: String,
    }

    /// A Space at the first release of an agent that has a later one, `9.0.0`.
    fn rig() -> Rig {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        store.initialize_catalog_schema().unwrap();
        store.create_user("u1", "u1").unwrap();
        let spec = AgentSpec {
            resource_id: Some(ResourceId { urn: URN.into() }),
            display_name: "Snacks".into(),
            description: "upgrade test".into(),
            role: "assistant".into(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
            ),
            ..Default::default()
        };
        store.put_agent_with_owner(&spec, "u1").unwrap();
        let from = store.latest_released_agent_version(URN).unwrap().unwrap();
        let changed = AgentSpec {
            description: "a later one".into(),
            ..spec
        };
        store
            .publish_agent_draft_with_owner(&changed, "u1")
            .unwrap();
        let next = vam_spec::v1::Version {
            major: 9,
            ..Default::default()
        };
        store.release_agent(URN, &next).unwrap();
        let space = store
            .default_space("u1", Some(URN), DefaultKind::Released, "Snacks")
            .unwrap()
            .space_id;
        store
            .backfill_space_agent_version("u1", &space, &from.label())
            .unwrap();
        let auth = AuthContext {
            key: AuthenticatedKey {
                record: ApiKeyRecord {
                    principal: "User::\"u1\"".into(),
                    scopes: vec![SCOPE.into()],
                    owner_user_id: "u1".into(),
                    ..Default::default()
                },
                source: AuthSource::ApiKey,
                role: UserRole::Member,
            },
        };
        Rig {
            state: crate::api::decide::tests::app(store),
            auth,
            space,
            queues: Arc::default(),
            from: from.label(),
        }
    }

    impl Rig {
        fn app_awake(&self) {
            self.state
                .store
                .create_app_session("s-app", "k", "vm", &self.space, "u1", 64)
                .unwrap();
        }

        fn closing(&self) -> MadeUp {
            let store = self.state.store.clone();
            MadeUp::new(move |id| store.update_observed_state(id, ObservedState::Terminated))
        }

        fn version(&self) -> String {
            let row = self.state.store.get_space("u1", &self.space).unwrap();
            row.agent_version.unwrap()
        }

        async fn move_up(&self, machines: &MadeUp) -> Result<bool, OrchestratorError> {
            let request = parse_request(r#"{"version":"9.0.0"}"#).unwrap();
            set_space_agent_version(
                &self.state,
                &self.auth,
                &self.space,
                &request,
                &self.queues,
                machines,
            )
            .await
            .map(|change| change.changed)
        }
    }

    #[tokio::test]
    async fn the_version_moves_while_the_app_is_awake_and_a_press_then_sees_it() {
        let rig = rig();
        rig.app_awake();
        // A press that comes right after the machine is gone, before the version is written.
        let press = Arc::new(Mutex::new(None));
        let machines = {
            let store = rig.state.store.clone();
            let (queues, space, press) = (rig.queues.clone(), rig.space.clone(), press.clone());
            MadeUp::new(move |id| {
                store.update_observed_state(id, ObservedState::Terminated)?;
                let (store, queues, space) = (store.clone(), queues.clone(), space.clone());
                *press.lock().unwrap() = Some(tokio::spawn(async move {
                    let _turn = queues.call_turn(&space).await.unwrap();
                    store.get_space("u1", &space).unwrap().agent_version
                }));
                Ok(())
            })
        };
        assert!(rig.move_up(&machines).await.unwrap());
        assert_eq!(machines.ended(), ["s-app"]);
        let press = press.lock().unwrap().take().expect("a press");
        assert_eq!(press.await.unwrap().as_deref(), Some("9.0.0"));
    }

    #[tokio::test]
    async fn a_machine_that_stays_or_a_run_keeps_the_version() {
        let rig = rig();
        rig.app_awake();
        let refused = rig.move_up(&MadeUp::stuck()).await;
        assert!(matches!(refused, Err(OrchestratorError::SpaceBusy { .. })));

        let machines = rig.closing();
        rig.state
            .store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, state, revision, session_id) \
                 VALUES ('sys-1', 'PAUSED', 1, 's-app')",
                [],
            )
            .unwrap();
        let refused = rig.move_up(&machines).await;
        assert!(matches!(
            refused,
            Err(OrchestratorError::SpaceBusy { run_id, .. }) if run_id == "sys-1"
        ));
        assert!(machines.ended().is_empty());
        assert_eq!(rig.version(), rig.from);
        assert!(!rig.queues.is_held(&rig.space));
    }
}
