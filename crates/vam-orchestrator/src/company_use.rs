//! Which runs may use a company's key (KT-R421, KT-R427).
//!
//! With their own account, a member may add any released skill to a draft agent and nothing is
//! gained by it. With the company's key that would go around the access rules of the agents that
//! have the connector. So the key works in released agents, through the skills they were released
//! with, and in an org admin's own draft. Everything else is refused, also what can't be read.

use rusqlite::OptionalExtension;
use vam_spec::v1::{AgentSpec, PlaybookSpec, ResourceRef, RunSpec};

use crate::connection_egress::{declared_by, ToolEgressRow};
use crate::error::OrchestratorError;
use crate::owner::resolved_owner;
use crate::skill_package_resolve::skill_label;
use crate::workflow::SqliteWorkflowStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotAllowed {
    /// A draft, no agent, no run, or a run that can't be read.
    NotReleased,
    SharedApp,
    /// The tool came with something that the person of the run added, not with the agent.
    NotItsOwnTool,
}

impl NotAllowed {
    /// What the agent and the person are told. `name` is the connector's.
    pub(crate) fn text(self, name: &str) -> String {
        match self {
            Self::NotReleased => {
                format!("`{name}` uses a company key, which works only in released agents")
            }
            Self::SharedApp => {
                format!("`{name}` uses a company key, which doesn't work in shared Apps yet")
            }
            Self::NotItsOwnTool => format!(
                "`{name}` uses a company key, which works only in agents that were released with it"
            ),
        }
    }
}

/// Whether the call of `tool` in the run `run_id` may use a company's key. `run_id` is the run that
/// makes the call, not the latest of its session, and `tool` is what the session has of the tool.
pub(crate) fn check(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: Option<&str>,
    tool: &ToolEgressRow,
) -> Result<(), NotAllowed> {
    let run_id = run_id
        .filter(|id| !id.is_empty())
        .ok_or(NotAllowed::NotReleased)?;
    match store.run_app_kind(run_id) {
        Ok(RunApp::Personal) => {}
        Ok(RunApp::Shared) => return Err(NotAllowed::SharedApp),
        Ok(RunApp::Unknown) | Err(_) => return Err(NotAllowed::NotReleased),
    }
    match decide(store, session_id, run_id, tool) {
        Ok(Some(true)) => Ok(()),
        Ok(Some(false)) => Err(NotAllowed::NotItsOwnTool),
        Ok(None) => Err(NotAllowed::NotReleased),
        Err(e) => {
            tracing::warn!(run_id, error = %e, "company key refused: the run's agent is unreadable");
            Err(NotAllowed::NotReleased)
        }
    }
}

/// `None`: the version isn't one that may use the key. Else whether the agent has the tool itself.
fn decide(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    tool: &ToolEgressRow,
) -> Result<Option<bool>, OrchestratorError> {
    let (spec_json, _, _) = store.get_run_spec_context(run_id)?;
    let unreadable = |what: &str| OrchestratorError::CorruptState(what.to_string());
    let spec = vam_spec::encoding::json_to_proto::<RunSpec>(
        "vam.v1.RunSpec",
        &spec_json.unwrap_or_default(),
    )
    .map_err(|_| unreadable("the run's spec does not parse"))?;
    let Some(agent) = spec.agent_ref else {
        return Ok(None);
    };
    let (Some(urn), Some(version)) = (urn_of(&agent), agent.version.as_ref()) else {
        return Ok(None);
    };
    let (bytes, owner, channel) = store.agent_row_at_version(urn, version)?;
    match channel.as_str() {
        "draft" => {
            let person = store.run_owner_user_id(run_id)?;
            let own = resolved_owner(&owner) == resolved_owner(&person);
            let admin = crate::denials::caller_is_org_admin(store, resolved_owner(&person));
            Ok((own && admin).then_some(true))
        }
        // A version that was withdrawn was released, and its runs go on.
        "released" | "yanked" => {
            let agent = <AgentSpec as prost::Message>::decode(bytes.as_slice())
                .map_err(|_| unreadable("the agent's spec does not parse"))?;
            // Another skill may have the same folder name and declare the same tool, so what counts
            // is the skill that is in the session.
            let Some(skill) = store.tool_skill(session_id, &tool.tool)? else {
                return Ok(Some(false));
            };
            has_tool(store, &agent, &owner, tool, &skill).map(Some)
        }
        _ => Ok(None),
    }
}

fn urn_of(r: &ResourceRef) -> Option<&str> {
    let id = r.resource_id.as_ref()?;
    Some(id.urn.as_str()).filter(|urn| !urn.is_empty())
}

/// Whether `mounted`, the skill that `tool` came with, is one that the agent was released with, and
/// declares the tool just as the session has it. Those are the agent's own skills and those that its
/// own playbooks require. A playbook that the person of the run named may require more skills, and
/// those don't count (KT-R427).
fn has_tool(
    store: &SqliteWorkflowStore,
    agent: &AgentSpec,
    owner: &str,
    tool: &ToolEgressRow,
    mounted: &str,
) -> Result<bool, OrchestratorError> {
    let added = agent.overlay.as_ref().and_then(|o| o.skills.as_ref());
    let mut skills: Vec<ResourceRef> = agent.skill_refs.clone();
    skills.extend(added.into_iter().flat_map(|s| s.add.clone()));
    let playbooks = agent
        .default_playbook_ref
        .iter()
        .chain(&agent.allowed_playbook_refs);
    for playbook in playbooks {
        // A release names the version of each part.
        let (Some(urn), Some(version)) = (urn_of(playbook), &playbook.version) else {
            continue;
        };
        let playbook: PlaybookSpec = match store.get_playbook_at_version(urn, version, owner, false)
        {
            Ok(playbook) => playbook,
            Err(OrchestratorError::NotFound(_)) => continue,
            Err(e) => return Err(e),
        };
        skills.extend(vam_spec::required_skill_refs(&playbook).iter().cloned());
    }
    for skill in &skills {
        let (Some(urn), Some(version)) = (urn_of(skill), &skill.version) else {
            continue;
        };
        if skill_label(urn, version) != mounted {
            continue;
        }
        match store.get_skill_manifest_any(urn, Some(version), owner, false) {
            Ok(manifest) if declared_by(&manifest).contains(tool) => return Ok(true),
            Ok(_) | Err(OrchestratorError::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

/// The App that a run belongs to.
enum RunApp {
    Personal,
    Shared,
    /// There is no such run, or its App is gone.
    Unknown,
}

impl SqliteWorkflowStore {
    fn run_app_kind(&self, run_id: &str) -> Result<RunApp, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let found: Option<(Option<String>, Option<String>)> = connection
            .query_row(
                "SELECT r.app_id, a.kind FROM runs r LEFT JOIN apps a ON a.app_id = r.app_id
                 WHERE r.run_id = ?1",
                [run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(match found {
            Some((None, _)) => RunApp::Personal,
            Some((Some(_), Some(kind))) if kind == "shared" => RunApp::Shared,
            Some((Some(_), Some(_))) => RunApp::Personal,
            Some((Some(_), None)) | None => RunApp::Unknown,
        })
    }
}
