use crate::error::OrchestratorError;
use crate::saved_choices::Decision;
use crate::tool_failure::{self, ToolFailure};
use crate::trajectory::{
    emit_policy_decided, emit_skill_loaded, emit_tool_invoked, extract_skill_id,
    extract_workspace_path,
};
use crate::workflow::{PlaybookStepRecord, PlaybookStepState, SqliteWorkflowStore};
use ed25519_dalek::SigningKey;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use vam_inference::SessionBudget;
use vam_security::path_rules::FolderSearch;
use vam_security::{
    mint_capability_token, ApprovalSigner, AuditLedger, CapabilityClaims, CedarPolicyEngine,
    DecisionOutcome, EvaluationContext, EvaluationRequest, InMemoryReplayStore,
    PolicyDecisionPoint, PolicyMode, ReplayStore,
};
use vam_spec::v1::{
    tool_intent_response::Disposition, ErrorStatus, ExecutionLease, GuardArgsWithin, PlaybookGuard,
    ResourceId, ToolIntentRequest, ToolIntentResponse,
};
use vam_spec::validation::{TRY_APP_NEEDS, TRY_APP_TOOL};
use vam_spec::workspace_path::{place, Place, SKILLS_MOUNT, WORKSPACE_MOUNT};
use vam_storage::ChunkStore;
use vam_telemetry::TelemetryCapture;

pub(crate) mod about_you;

/// The session catalog entry of the memory broker's `remember` export: the adapter id
/// `list_hsp_catalog_entries` writes for broker `vam.memory`, tool `remember`.
const REMEMBER_ENTRYPOINT: &str = "hosted:vam.memory:remember";
/// Why a `remember` call after flagged text is asked each time (MS-R8), shown on the card.
const REMEMBER_LOCKED_REASON: &str =
    "a memory change after flagged web or tool text is confirmed each time";

/// Why a search is refused when a rule keeps something below its folder from being read
/// (BA-R152). It never names what is closed.
const SEARCH_REACHES_CLOSED: &str = "a rule keeps part of this folder closed, so it is not \
     searched as a whole: search a smaller folder";

const TODO_FILE_CEDAR_PATH: &str = "/mnt/drive9/workspace/.vam/agent/todos.json";

/// Unknown / undeclared policy fallback: builtins only (no skill tools), plus shared FS rules.
pub const DEFAULT_BUILTIN_FALLBACK_POLICY: &str = vam_security::BUILTIN_EXECUTE_TOOL_POLICY;

/// Outbox event recorded on the run when policy resolution is fail-closed.
pub const EVENT_POLICY_RESOLUTION: &str = "vam.v1.policy.resolution";

/// Sample Cedar documents under `examples/`. Compile-checked in tests; not boot-seeded.
#[cfg(test)]
pub(crate) const EXAMPLE_SAMPLE_POLICIES: &[(&str, &str)] = &[
    (
        "urn:vam:policy:local.vam.dev/vam/chaos-isolated",
        include_str!("../../../examples/chaos-assistant/policy.cedar"),
    ),
    (
        "urn:vam:policy:local.vam.dev/vam/sqlite-memory-only",
        include_str!("../../../examples/sqlite-assistant/policy.cedar"),
    ),
    (
        "urn:vam:policy:local.vam.dev/vam/jira-egress-only",
        include_str!("../../../examples/jira-assistant/policy.cedar"),
    ),
    (
        "urn:vam:policy:local.vam.dev/vam/assistant-egress-only",
        include_str!("../../../examples/bun-assistant/policy.cedar"),
    ),
    (
        "urn:vam:policy:local.vam.dev/vam/hsp-echo-ts",
        include_str!("../../../examples/hsp-echo-ts/policy.cedar"),
    ),
];

/// How the session's capability policy was resolved at broker spawn.
/// Policy stays fixed for the life of the session (no hot-reload).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyResolutionKind {
    Catalog,
    NoPolicyDeclared,
    DeclaredButMissing,
}

/// Which policy model a session runs under, recorded on its run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPolicyMode {
    /// A released agent with `capability_policy`: Cedar by URN, no `Tool` entities.
    Legacy,
    /// An agent with `permissions`: the platform policy set and per-tool entities.
    Permissions,
}

impl SessionPolicyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionPolicyMode::Legacy => "legacy",
            SessionPolicyMode::Permissions => "permissions",
        }
    }
}

/// Composed Cedar source plus the resolution outcome used at spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSessionPolicy {
    pub cedar: String,
    pub mode: SessionPolicyMode,
    pub kind: PolicyResolutionKind,
    pub policy_urn: Option<String>,
    pub monitored_tools: Vec<String>,
    pub skill_ref_count: usize,
    pub warning: Option<String>,
}

/// Derive permit-under-approval plus forbid-unless-approved statements per monitored tool.
///
/// The permit makes `monitoredTools` self-sufficient: an agent with no Cedar policy still
/// gets pass-1 Deny plus pass-2 Allow, so the tool suspends for approval.
/// The forbid tightens a base policy that would otherwise permit the tool unconditionally.
/// Invalid tool names are skipped so they cannot break Cedar string literals.
pub fn derive_hitl_overlay(agent_urn: &str, monitored_tools: &[String]) -> String {
    let names: Vec<&str> = monitored_tools.iter().map(String::as_str).collect();
    vam_security::hitl_execute_overlay(agent_urn, &names)
}

/// Cedar overlay that permits the playbook `step_complete` host tool.
///
/// Composed only for sessions whose run has playbook step state. Not part of
/// [`DEFAULT_BUILTIN_FALLBACK_POLICY`] so non-playbook sessions never advertise it.
pub const PLAYBOOK_STEP_COMPLETE_OVERLAY: &str = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"step_complete"
);
"#;

/// Cedar overlay that permits the playbook `run_step` host tool.
///
/// Composed with [`PLAYBOOK_STEP_COMPLETE_OVERLAY`] only when the session's run
/// has playbook step state.
pub const PLAYBOOK_RUN_STEP_OVERLAY: &str = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"run_step"
);
"#;

/// Cedar overlay that permits the playbook finish probe.
///
/// The guest calls `check_playbook_finish` before committing success. Composed
/// only when the session's run has playbook step state.
pub const PLAYBOOK_FINISH_CHECK_OVERLAY: &str = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"check_playbook_finish"
);
"#;

/// Cedar overlay that permits `start_playbook`.
///
/// Composed only when the session's run offers playbooks. It permits the call;
/// the host still checks that the playbook is attached and the inputs are valid,
/// and may park the start for a person to confirm. A forbid in the agent's own
/// policy still wins.
pub const PLAYBOOK_START_OVERLAY: &str = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"start_playbook"
);
"#;

/// Cedar overlay that permits the outbox tools `post_message`, `show` and `ask_user` (AR-3.9, AR-3.10),
/// and `choose_route` and `read_threads`, which are offered only to the runs that may use them.
///
/// Always composed: an agent whose own policy or tool defaults would deny a tool it
/// never named keeps these two, as `start_playbook` is kept. A forbid in the agent's
/// own policy still wins. In permissions mode the same default is applied to the
/// session's tool rows (`session_targets`), because the platform policy's
/// `forbid agent_rule == "deny"` would otherwise beat this permit. `show` is
/// further limited by the run's `human.jig` switch, which the guest and the host's
/// `PostOutbox` both check.
pub const OUTBOX_OVERLAY: &str = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"post_message"
);

permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"show"
);

permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"ask_user"
);

permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"choose_route"
);

permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"read_threads"
);
"#;

/// Return the playbook Cedar overlay when the session's run has a playbook row
/// or offers playbooks.
pub fn derive_playbook_overlay(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<String, OrchestratorError> {
    let Some(run_id) = store.find_run_id_for_session(session_id)? else {
        return Ok(String::new());
    };
    let bound = store.get_playbook_run(&run_id)?.is_some();
    let offers = !bound && !crate::playbook_activation::run_attached(store, &run_id).is_empty();
    if !bound && !offers {
        return Ok(String::new());
    }
    let steps = compose_policy(
        &compose_policy(
            PLAYBOOK_STEP_COMPLETE_OVERLAY.trim(),
            PLAYBOOK_RUN_STEP_OVERLAY.trim(),
        ),
        PLAYBOOK_FINISH_CHECK_OVERLAY.trim(),
    );
    if offers {
        Ok(compose_policy(&steps, PLAYBOOK_START_OVERLAY.trim()))
    } else {
        Ok(steps)
    }
}

/// Join a base Cedar document and an overlay the way [`resolve_session_policy`] does.
///
/// `#[doc(hidden)]` so `legacy_permissions_tests` can pin composed bytes without
/// making this a supported API. Same concatenation as `vam_security::compose_policy`.
#[doc(hidden)]
pub fn compose_policy(base: &str, overlay: &str) -> String {
    let overlay = overlay.trim();
    if overlay.is_empty() {
        base.to_string()
    } else {
        format!("{}\n\n{overlay}", base.trim_end())
    }
}

pub(crate) fn capability_policy_urn(agent: &vam_spec::v1::AgentSpec) -> Option<String> {
    agent
        .capability_policy
        .as_ref()
        .and_then(|cp| cp.policy_ref.as_ref())
        .and_then(|pr| pr.resource_id.as_ref())
        .map(|r| r.urn.clone())
        .filter(|u| !u.is_empty())
}

pub(crate) fn monitored_tools_from_agent(agent: &vam_spec::v1::AgentSpec) -> Vec<String> {
    agent
        .hitl_policy
        .as_ref()
        .map(|hp| hp.monitored_tools.clone())
        .unwrap_or_default()
}

pub(crate) fn session_agent_urn(
    store: &SqliteWorkflowStore,
    session_id: &str,
    principal_urn: Option<&str>,
) -> Result<Option<String>, OrchestratorError> {
    if let Some(urn) = principal_urn {
        if !urn.is_empty() {
            return Ok(Some(urn.to_string()));
        }
    }
    Ok(store
        .find_agent_urn_for_session(session_id)?
        .filter(|u| !u.is_empty()))
}

/// Builtins-only fallback. Unknown URNs no longer map to hardcoded assistant documents.
pub fn resolve_policy_for_urn(_policy_urn: &str) -> String {
    DEFAULT_BUILTIN_FALLBACK_POLICY.to_string()
}

/// Record a fail-closed policy resolution on the session's run outbox (visible in the UI).
pub fn surface_policy_resolution(
    store: &SqliteWorkflowStore,
    session_id: &str,
    agent_urn: &str,
    resolved: &ResolvedSessionPolicy,
) {
    let Some(warning) = resolved.warning.as_deref() else {
        return;
    };
    eprintln!(
        "[orchestrator] WARN session {session_id} agent={agent_urn} policy_urn={:?}: {warning}",
        resolved.policy_urn
    );
    let Ok(Some(run_id)) = store.find_run_id_for_session(session_id) else {
        return;
    };
    let payload = serde_json::json!({
        "message": warning,
        "kind": format!("{:?}", resolved.kind),
        "policy_urn": resolved.policy_urn,
        "agent_urn": agent_urn,
        "monitored_tools": resolved.monitored_tools,
    })
    .to_string();
    if let Err(e) = store.append_outbox_event(&run_id, EVENT_POLICY_RESOLUTION, &payload) {
        eprintln!("[orchestrator] failed to record policy resolution on run {run_id}: {e}");
    }
}

/// Resolve Cedar source for a session: catalog row, else builtins-only, plus HITL overlay.
/// In-flight sessions do not hot-reload; policy is fixed at broker spawn time.
///
/// Delegates to the legacy `capability_policy` path in [`crate::policy_legacy`], which
/// loads the run's pinned agent and enforces the pinned policy version and digest.
///
/// An agent with `permissions` is assembled from the platform policy set (AX-5.2),
/// each `advanced` attachment at its pin, and the playbook overlay. Any other
/// agent takes the legacy path unchanged.
pub fn resolve_session_policy(
    store: &SqliteWorkflowStore,
    session_id: &str,
    principal_urn: Option<&str>,
) -> Result<ResolvedSessionPolicy, OrchestratorError> {
    let session = crate::policy_legacy::load_session_agent(store, session_id, principal_urn)?;
    resolve_policy_of(store, session_id, principal_urn, &session)
}

/// The same rules, read with nothing recorded: for a question asked before the session's start
/// (ME-R313). A broken pin is an error here and is recorded where the session starts.
pub(crate) fn resolve_session_policy_quietly(
    store: &SqliteWorkflowStore,
    session_id: &str,
    principal_urn: Option<&str>,
) -> Result<ResolvedSessionPolicy, OrchestratorError> {
    let mut session = crate::policy_legacy::load_session_agent(store, session_id, principal_urn)?;
    session.quiet = true;
    resolve_policy_of(store, session_id, principal_urn, &session)
}

fn resolve_policy_of(
    store: &SqliteWorkflowStore,
    session_id: &str,
    principal_urn: Option<&str>,
    session: &crate::policy_legacy::SessionAgent,
) -> Result<ResolvedSessionPolicy, OrchestratorError> {
    match session.agent.as_ref().and_then(|a| a.permissions.as_ref()) {
        Some(permissions) => {
            resolve_permissions_session_policy(store, session_id, session, permissions)
        }
        None => crate::policy_legacy::resolve_legacy_policy_of(
            store,
            session_id,
            principal_urn,
            session,
        ),
    }
}

/// Path limb of the builtin policy (`ReadFile` / `WriteFile`). The platform tool
/// policy decides `ExecuteTool` only, and `evaluate_fs_path_limb` still checks
/// the path of the file builtins, so a permissions session needs these three
/// statements too. They match the tail of `BUILTIN_EXECUTE_TOOL_POLICY`.
pub(crate) const PERMISSIONS_PATH_LIMB_POLICY: &str = r#"
permit (principal, action == Action::"ReadFile", resource)
when {
    context has path &&
    (context.path like "/mnt/drive9/workspace/*" ||
     context.path like "/mnt/drive9/skills/*")
};

permit (principal, action == Action::"WriteFile", resource)
when {
    context has path &&
    context.path like "/mnt/drive9/workspace/*" &&
    !(context.path like "/mnt/drive9/skills/*") &&
    context has file_size_bytes &&
    context.file_size_bytes <= 10485760
};

forbid (principal, action == Action::"WriteFile", resource)
when { context has path && context.path like "/mnt/drive9/skills/*" };
"#;

/// The scope and rule that decided a call, for the run's record and for the denial. The
/// diagnostic can name a path; this never does.
pub(crate) fn deciding_of(
    decided_by: &str,
    guard_reason: Option<&str>,
    target_row: Option<&crate::session_targets::SessionToolTarget>,
    outcome: &DecisionOutcome,
) -> (String, String) {
    use crate::run_facts::decided_by as by;
    match decided_by {
        by::PLAYBOOK_GUARD => (
            "playbook".to_string(),
            guard_reason.unwrap_or_default().to_string(),
        ),
        // The diagnostic can name a path; the record never does.
        by::PATH_LIMB => ("path".to_string(), "path limit".to_string()),
        by::HOST_ERROR => ("host".to_string(), String::new()),
        by::APP_LIMIT => ("app".to_string(), "app limit".to_string()),
        _ => match target_row {
            Some(row) => (row.deciding_scope.clone(), row.deciding_rule.clone()),
            None => (
                "policy".to_string(),
                match outcome {
                    DecisionOutcome::Allow { matching_policies }
                    | DecisionOutcome::Deny {
                        matching_policies, ..
                    } => matching_policies.join(","),
                    DecisionOutcome::Suspend { .. } => String::new(),
                },
            ),
        },
    }
}

pub(crate) fn version_text(version: &vam_spec::v1::Version) -> String {
    if version.prerelease.is_empty() {
        format!("{}.{}.{}", version.major, version.minor, version.patch)
    } else {
        format!(
            "{}.{}.{}-{}",
            version.major, version.minor, version.patch, version.prerelease
        )
    }
}

/// Explain origin for the agent scope, and whether "Always" can be saved: only
/// the agent owner's own draft run can write into the draft.
pub(crate) fn run_provenance(
    store: &SqliteWorkflowStore,
    session_id: &str,
    session: &crate::policy_legacy::SessionAgent,
) -> crate::session_targets::RunProvenance {
    let session_owner = store
        .session_owner_user_id(session_id)
        .unwrap_or_else(|_| crate::users::LOCAL_USER_ID.to_string());
    let owner_draft_run = session.draft_run && session_owner == session.resolve_owner;
    let agent_urn = session
        .agent
        .as_ref()
        .and_then(|a| a.resource_id.as_ref())
        .map(|id| id.urn.as_str())
        .unwrap_or_default();
    let agent_origin = if session.draft_run {
        "agent draft".to_string()
    } else {
        let pinned = session
            .run_spec
            .as_ref()
            .and_then(|spec| spec.agent_ref.as_ref())
            .and_then(|r| r.version.as_ref())
            .map(version_text);
        match pinned {
            Some(version) => format!("agent {version}"),
            None => format!("agent {agent_urn}"),
        }
    };
    crate::session_targets::RunProvenance {
        agent_origin,
        owner_draft_run,
    }
}

/// A pinned `advanced` attachment loaded at exactly its version, with the digest
/// recomputed from the stored Cedar. A floating ref follows the catalog the way
/// the legacy path does. Anything that cannot be loaded stops the session.
fn load_advanced_policy(
    store: &SqliteWorkflowStore,
    session_id: &str,
    session: &crate::policy_legacy::SessionAgent,
    policy_ref: &vam_spec::v1::ResourceRef,
) -> Result<(String, Option<String>), OrchestratorError> {
    let urn = policy_ref
        .resource_id
        .as_ref()
        .map(|id| id.urn.as_str())
        .filter(|urn| !urn.is_empty())
        .ok_or_else(|| {
            OrchestratorError::CorruptState("advanced policy ref names no policy".to_string())
        })?;
    let names_policy = |r: &&vam_spec::v1::ResourceRef| {
        r.resource_id.as_ref().map(|id| id.urn.as_str()) == Some(urn)
    };
    let pin_of = |r: &vam_spec::v1::ResourceRef| {
        let version = r.version.clone()?;
        let digest = r
            .digest
            .as_ref()
            .map(|d| d.hex_hash.clone())
            .filter(|hex| !crate::catalog_resolve::is_unpinned_digest(hex))?;
        Some((version, digest))
    };
    let recorded = session.run_spec.as_ref().and_then(|spec| {
        spec.resolved_refs
            .iter()
            .filter(names_policy)
            .find_map(pin_of)
    });
    let pin = recorded.or_else(|| pin_of(policy_ref));
    let fail = |message: String| {
        eprintln!("[orchestrator] ERROR session {session_id} advanced policy '{urn}': {message}");
        let run = store.find_run_id_for_session(session_id);
        if let (false, Ok(Some(run_id))) = (session.quiet, run) {
            let payload = serde_json::json!({
                "message": message,
                "kind": "PinViolation",
                "policy_urn": urn,
            })
            .to_string();
            let _ = store.append_outbox_event(&run_id, EVENT_POLICY_RESOLUTION, &payload);
        }
        OrchestratorError::CorruptState(format!("policy pin violation: {message}"))
    };
    if let Some((version, expected)) = pin {
        let label = version_text(&version);
        if session.mode == crate::catalog_resolve::ResolveMode::ReleasedOnly
            && version.prerelease == "draft"
        {
            return Err(fail(format!(
                "pinned advanced policy '{urn}' version {label} is a draft, and drafts are not \
                 available to this agent; refusing to start the session"
            )));
        }
        let record = store
            .get_policy_at_version_visible(urn, &version, &session.resolve_owner)
            .map_err(|e| match e {
                OrchestratorError::NotFound(_) => fail(format!(
                    "pinned advanced policy '{urn}' version {label} is missing from the catalog \
                     (expected digest {expected}); refusing to start the session"
                )),
                other => other,
            })?;
        let actual = crate::catalog::policy_cedar_digest(&record.cedar);
        if !actual.eq_ignore_ascii_case(&expected) {
            return Err(fail(format!(
                "pinned advanced policy '{urn}' version {label} failed digest verification: \
                 expected digest {expected}, stored Cedar hashes to {actual}; refusing to start the session"
            )));
        }
        return Ok((record.cedar, None));
    }
    // Only a Draft-mode run may fall to its owner's draft; any other mode takes releases.
    let looked_up = if session.mode == crate::catalog_resolve::ResolveMode::Draft {
        store.get_policy_visible(urn, &session.resolve_owner)
    } else {
        store.get_policy(urn)
    };
    let record = match looked_up {
        Ok(record) => record,
        Err(OrchestratorError::NotFound(_)) => store.get_policy(urn).map_err(|e| match e {
            OrchestratorError::NotFound(_) => fail(format!(
                "advanced policy '{urn}' is missing from the catalog; refusing to start the session"
            )),
            other => other,
        })?,
        Err(e) => return Err(e),
    };
    let warning = (!session.draft_run).then(|| {
        format!("advanced policy '{urn}' is not pinned by digest; loaded the latest release")
    });
    Ok((record.cedar, warning))
}

fn resolve_permissions_session_policy(
    store: &SqliteWorkflowStore,
    session_id: &str,
    session: &crate::policy_legacy::SessionAgent,
    permissions: &vam_spec::v1::AgentPermissions,
) -> Result<ResolvedSessionPolicy, OrchestratorError> {
    let mut overlay = String::from(PERMISSIONS_PATH_LIMB_POLICY);
    let mut warning = None;
    for policy_ref in &permissions.advanced {
        let (cedar, advanced_warning) =
            load_advanced_policy(store, session_id, session, policy_ref)?;
        overlay = compose_policy(&overlay, &cedar);
        warning = warning.or(advanced_warning);
    }
    let skill_ref_count = session
        .agent
        .as_ref()
        .map(|a| a.skill_refs.len())
        .unwrap_or(0);
    overlay = compose_policy(&overlay, &derive_playbook_overlay(store, session_id)?);
    overlay = compose_policy(&overlay, OUTBOX_OVERLAY.trim());
    Ok(ResolvedSessionPolicy {
        cedar: vam_security::compose_platform_policy(&overlay),
        mode: SessionPolicyMode::Permissions,
        kind: PolicyResolutionKind::Catalog,
        policy_urn: None,
        monitored_tools: Vec::new(),
        skill_ref_count,
        warning,
    })
}

fn fs_path_limb_action(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        // `view_page` reads a file as `read_file` does (read-anything RA-R26), and `try_app` reads
        // the app its `path` names (agent-apps UA-R43).
        "read_file" | "glob" | "grep" | "view_page" | TRY_APP_TOOL => Some("ReadFile"),
        "write_file" | "edit_file" | "delete_file" | "todo_write" => Some("WriteFile"),
        _ => None,
    }
}

/// Whether [`PERMISSIONS_PATH_LIMB_POLICY`] by itself permits the path. An error is a no.
fn path_limb_alone_allows(request: &EvaluationRequest) -> bool {
    CedarPolicyEngine::from_default_schema(PERMISSIONS_PATH_LIMB_POLICY, PolicyMode::Enforce, 1)
        .is_ok_and(|engine| engine.evaluate(request).is_allowed())
}

/// The path of a file tool, as the machine reads it: `path` if it is a string, else `filepath`.
fn extract_raw_path_arg(args: &serde_json::Value) -> Option<String> {
    ["path", "filepath"]
        .iter()
        .find_map(|key| args.get(key)?.as_str())
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

/// The path that Cedar is asked about: the full address of what [`place`] reads, the one rule
/// that the machine reads it with too (BA-R100). A folder itself has its trailing slash.
pub fn normalize_cedar_path(raw: &str) -> Result<String, String> {
    Ok(match place(raw, SKILLS_MOUNT).map_err(|e| e.to_string())? {
        Place::Workspace(rel) => format!("{WORKSPACE_MOUNT}/{rel}"),
        Place::Skills(rel) => format!("{SKILLS_MOUNT}/{rel}"),
    })
}

fn resolve_fs_path_for_tool(tool_name: &str, args: &serde_json::Value) -> Result<String, String> {
    match tool_name {
        "todo_write" => Ok(TODO_FILE_CEDAR_PATH.to_string()),
        "glob" | "grep" => {
            if let Some(raw) = extract_raw_path_arg(args) {
                // A given trailing slash stays, so a rule on a folder's contents still matches.
                let mut path = normalize_cedar_path(&raw)?;
                if raw.ends_with('/') && !path.ends_with('/') {
                    path.push('/');
                }
                Ok(path)
            } else {
                Ok(format!("{WORKSPACE_MOUNT}/"))
            }
        }
        "read_file" | "view_page" | TRY_APP_TOOL | "write_file" | "edit_file" | "delete_file" => {
            let raw = extract_raw_path_arg(args).ok_or_else(|| {
                format!(
                    "{} requires a path argument for filesystem authorization",
                    tool_name
                )
            })?;
            if tool_name == TRY_APP_TOOL {
                return normalize_cedar_path(vam_spec::validation::entry_path(&raw));
            }
            normalize_cedar_path(&raw)
        }
        other => Err(format!("tool '{}' is not a filesystem primitive", other)),
    }
}

/// The folders that the machine may search for a `glob` or `grep` call, by their full address and
/// without a trailing slash (BA-R154). The machine reads `path`, else `filepath`. One started
/// before it read `filepath` takes the whole workspace then, so that is checked too, as it is
/// when no folder is named.
fn searched_folders(args: &serde_json::Value) -> Result<Vec<String>, String> {
    let mut folders = Vec::new();
    let raw = extract_raw_path_arg(args);
    if let Some(raw) = &raw {
        folders.push(normalize_cedar_path(raw)?.trim_end_matches('/').to_string());
    }
    let has_path = args.get("path").is_some_and(serde_json::Value::is_string);
    let whole = raw.is_none() || !has_path;
    if whole && folders.iter().all(|folder| folder != WORKSPACE_MOUNT) {
        folders.push(WORKSPACE_MOUNT.to_string());
    }
    Ok(folders)
}

fn write_file_size_bytes(tool_name: &str, args: &serde_json::Value) -> Option<i64> {
    let serde_json::Value::Object(map) = args else {
        return None;
    };
    match tool_name {
        "write_file" => map
            .get("content")
            .and_then(|v| v.as_str())
            .map(|s| s.len() as i64)
            .or_else(|| {
                // `content_base64`: the decoded size, taken from the encoded length alone.
                map.get("content_base64")
                    .and_then(|v| v.as_str())
                    .map(|s| (s.trim_end_matches('=').len() * 3 / 4) as i64)
            }),
        "edit_file" => map
            .get("new_string")
            .and_then(|v| v.as_str())
            .map(|s| s.len() as i64),
        "delete_file" => Some(0),
        "todo_write" => map
            .get("todos")
            .and_then(|v| serde_json::to_string(v).ok())
            .map(|s| s.len() as i64),
        _ => None,
    }
}

pub struct SessionSecurityContext {
    pub session_id: String,
    pub agent_urn: String,
    pub pdp: Arc<dyn PolicyDecisionPoint>,
    pub audit_ledger: Arc<AuditLedger>,
    pub approval_signer: Arc<ApprovalSigner>,
    pub budget: Arc<SessionBudget>,
    pub replay_store: Arc<dyn ReplayStore>,
    pub iteration_counter: std::sync::atomic::AtomicU64,
    telemetry_capture: TelemetryCapture,
    chunk_store: Option<ChunkStore>,
    /// The App limits and switches wrapped around `pdp`, for an answer that does not come from
    /// it ([`Self::limited`]).
    app_limits: Vec<Arc<vam_security::app_limit::AppLimitGate>>,
    /// Permissions mode: every request carries the tool's `Tool` entity, built
    /// from the session's `session_tool_targets` row. Legacy passes none.
    permissions_mode: bool,
    /// Makes the one-time token of an authorized call. Tests swap it to see a failure.
    mint: MintToken,
    /// DNS for open-web admission (AR-1.4). The system resolver in production;
    /// tests inject answers so nothing touches the network.
    web_resolver: Arc<dyn vam_security::ssrf_guard::HostResolver + Send + Sync>,
    /// Keys the effect journal's idempotency keys. `None` falls back to the installed node keys.
    effect_secret: Option<crate::effect_key::EffectKeySecret>,
}

/// Signs the claims of an authorized call into its one-time token.
type MintToken = fn(
    &vam_security::ApprovalSigner,
    &CapabilityClaims,
) -> Result<vam_spec::v1::SignedEnvelope, vam_security::SecurityError>;

/// What a host gate decides: the outcome of the call, or why it cannot go on.
type Gated = Result<DecisionOutcome, ToolFailure>;

/// Why a call that must wait for a person is stopped when no active lease can hold the wait.
const NO_LEASE: &str = "HITL suspend requires an active execution lease";

/// The outcome a gate's answer stands for: a failure denies. `fault` is set when the failure is
/// VAM's own.
fn decided(gated: Gated, fault: &mut bool) -> DecisionOutcome {
    gated.unwrap_or_else(|failure| {
        *fault = failure.is_fault();
        DecisionOutcome::Deny {
            diagnostic_message: failure.to_string(),
            matching_policies: vec![],
        }
    })
}

/// A call the security check stops.
pub(crate) fn denied_intent(error: ErrorStatus) -> ToolIntentResponse {
    ToolIntentResponse {
        disposition: Disposition::Denied as i32,
        error: Some(error),
        ..Default::default()
    }
}

impl SessionSecurityContext {
    #[allow(clippy::too_many_arguments)] // flat parameter list is the established call shape; a params struct would change callers
    pub fn new(
        session_id: String,
        agent_urn: String,
        policy_src: &str,
        mode: PolicyMode,
        generation: u64,
        host_signing_key: SigningKey,
        initial_parent_snapshot: Option<String>,
        budget: Arc<SessionBudget>,
    ) -> Result<Self, OrchestratorError> {
        let engine = CedarPolicyEngine::from_default_schema(policy_src, mode, generation)
            .map_err(|e| OrchestratorError::Core(format!("Cedar PDP compile failed: {}", e)))?;

        let key_id = format!("host-key-{}", session_id);
        let signer = Arc::new(ApprovalSigner::new(
            key_id.clone(),
            host_signing_key.clone(),
        ));
        let audit_ledger = Arc::new(AuditLedger::new(
            key_id,
            host_signing_key,
            initial_parent_snapshot,
        ));
        let replay_store = Arc::new(InMemoryReplayStore::default());

        Ok(Self {
            session_id,
            agent_urn,
            pdp: Arc::new(engine),
            audit_ledger,
            approval_signer: signer,
            budget,
            replay_store,
            iteration_counter: std::sync::atomic::AtomicU64::new(1),
            telemetry_capture: TelemetryCapture::default(),
            chunk_store: None,
            app_limits: Vec::new(),
            permissions_mode: false,
            mint: mint_capability_token,
            web_resolver: Arc::new(vam_security::ssrf_guard::SystemResolver),
            // Unit tests journal calls without installing node keys.
            effect_secret: if cfg!(test) {
                Some(crate::signing::NodeKeys::ephemeral().effect_key_secret())
            } else {
                None
            },
        })
    }

    /// Use this effect-key secret instead of the installed node keys (tests).
    pub fn with_effect_key_secret(mut self, secret: crate::effect_key::EffectKeySecret) -> Self {
        self.effect_secret = Some(secret);
        self
    }

    /// The host-only secret behind the effect journal's idempotency keys.
    pub(crate) fn effect_secret(&self) -> Option<crate::effect_key::EffectKeySecret> {
        self.effect_secret
            .clone()
            .or_else(|| crate::signing::node_keys().map(|keys| keys.effect_key_secret()))
    }

    /// Resolve DNS for open-web admission through `resolver` (tests).
    pub fn with_web_resolver(
        mut self,
        resolver: Arc<dyn vam_security::ssrf_guard::HostResolver + Send + Sync>,
    ) -> Self {
        self.web_resolver = resolver;
        self
    }

    /// Who is calling and how to resolve DNS, for HSP preflight.
    pub fn web_admission_env(&self) -> crate::web_admission::AdmissionEnv {
        crate::web_admission::AdmissionEnv::new(self.session_id.clone(), self.agent_urn.clone())
            .with_resolver(self.web_resolver.clone())
    }

    /// Run this session under permissions: requests carry `Tool` entities and a
    /// tool with no `session_tool_targets` row is denied.
    pub fn with_policy_mode(mut self, mode: SessionPolicyMode) -> Self {
        self.permissions_mode = mode == SessionPolicyMode::Permissions;
        self
    }

    /// Run this session under an App's limit: a forbid of the limit denies a call that the
    /// agent's own rules allow, for tools, file paths and every other request this point sees.
    pub fn with_app_limit(mut self, gate: Arc<vam_security::app_limit::AppLimitGate>) -> Self {
        self.app_limits.push(gate.clone());
        self.pdp = Arc::new(vam_security::app_limit::AppLimitedPdp::new(
            self.pdp.clone(),
            gate,
        ));
        self
    }

    /// The refusal of an App limit or switch for `request`, if one has a forbid that matches.
    /// `pdp` asks them only about what it allows itself, so an allow that FA5 puts in place of
    /// its "nothing permits this" must ask them here.
    fn limited(&self, request: &EvaluationRequest) -> Option<DecisionOutcome> {
        self.app_limits.iter().find_map(|gate| {
            let diagnostic_message = gate.forbids(request)?;
            Some(DecisionOutcome::Deny {
                diagnostic_message,
                matching_policies: vec![gate.policy_id().to_string()],
            })
        })
    }

    /// `Tool` entities for one request. Legacy sessions pass none. In
    /// permissions mode a tool with no row yields [`None`], which the caller
    /// must treat as a denial.
    #[cfg(test)]
    fn entities_for(
        &self,
        store: &SqliteWorkflowStore,
        tool_name: &str,
    ) -> Result<Vec<vam_security::ToolEntity>, ToolFailure> {
        Ok(self
            .target_row_for(store, tool_name)?
            .map(|row| vec![row.entity()])
            .unwrap_or_default())
    }

    /// The session's own row for the tool (permissions mode); none in legacy
    /// mode. One read feeds both Cedar and the run's decision record, so a
    /// later "Always" cannot change what an earlier decision is said to rest on.
    fn target_row_for(
        &self,
        store: &SqliteWorkflowStore,
        tool_name: &str,
    ) -> Result<Option<crate::session_targets::SessionToolTarget>, ToolFailure> {
        if !self.permissions_mode {
            return Ok(None);
        }
        match crate::session_targets::target_for(store, &self.session_id, tool_name) {
            Ok(Some(row)) => Ok(Some(row)),
            Ok(None) => Err(ToolFailure::Refused(format!(
                "Tool '{tool_name}' has no permission target in this session"
            ))),
            Err(e) => Err(ToolFailure::Fault(format!(
                "Storage error reading the tool's permission target: {e}"
            ))),
        }
    }

    /// Writes the run's record of the decision just made. It only reads the
    /// final outcome; it cannot change it.
    #[allow(clippy::too_many_arguments)]
    fn record_pep_decision(
        &self,
        store: &SqliteWorkflowStore,
        eval_request: &EvaluationRequest,
        catalog_entry: &crate::session::ToolCatalogEntry,
        target_row: Option<&crate::session_targets::SessionToolTarget>,
        outcome: &DecisionOutcome,
        decided_by: &'static str,
        guard_reason: Option<&str>,
        args_digest: &str,
        constraint_rule: Option<String>,
        used: Option<Decision>,
    ) {
        let (disposition, approval_request_id) = match outcome {
            DecisionOutcome::Allow { .. } => ("allowed", None),
            DecisionOutcome::Deny { .. } => ("denied", None),
            DecisionOutcome::Suspend {
                approval_request_id,
                ..
            } => ("asked", Some(approval_request_id.clone())),
        };
        let (deciding_scope, deciding_rule) =
            deciding_of(decided_by, guard_reason, target_row, outcome);
        // A call that passes only because an earlier ask was approved.
        let via_grant =
            outcome.is_allowed() && eval_request.context.hitl_approved == Some(true) && {
                let mut without = eval_request.clone();
                without.context.hitl_approved = None;
                matches!(self.pdp.evaluate(&without), DecisionOutcome::Deny { .. })
            };
        let mut row = crate::run_facts::NewRunDecision {
            session_id: self.session_id.clone(),
            tool_name: catalog_entry.tool_name.clone(),
            target: target_row
                .map(|row| row.target.clone())
                .unwrap_or_else(|| catalog_entry.tool_name.clone()),
            side_effect: catalog_entry.side_effect as i64,
            disposition,
            decided_by,
            deciding_scope,
            deciding_rule,
            args_digest: args_digest.to_string(),
            approval_request_id,
            via_grant,
            // Only a call that went through names the guard it passed.
            constraint_rule: if outcome.is_allowed() {
                constraint_rule
            } else {
                None
            },
        };
        // A saved choice is named only when its answer is what came out: a later gate or check
        // that parked or refused the call is what decided it.
        if let Some(choice) = used {
            let stands = match choice {
                Decision::Allow => outcome.is_allowed(),
                Decision::Deny => outcome.is_denied(),
            };
            if stands {
                choice.record_on(&mut row);
            }
        }
        self.record_decision_row(store, row);
    }

    /// Stores a decision on the run bound to this session. Evidence only: the
    /// decision is already final, and a failure here is logged and counted by
    /// the store, never returned. The run comes from the session binding, not
    /// from the lease, which the guest echoes.
    fn record_decision_row(
        &self,
        store: &SqliteWorkflowStore,
        decision: crate::run_facts::NewRunDecision,
    ) {
        let Ok(Some(run_id)) = store.find_run_id_for_session(&self.session_id) else {
            return;
        };
        // Every call that reached the model's history counts, denied or not: a denial leaves
        // the call in the thread, and the thread check must still see the tool it named.
        if !decision.target.is_empty() {
            let thread_id = crate::change_proposal::run_facts(store, &run_id).thread_id;
            store.record_thread_tool_use(&thread_id, &decision.target);
        }
        store.record_run_decision(&run_id, &decision);
    }

    /// Iteration, spend, and token totals the PEP should enforce for this call.
    ///
    /// When this session is bound to a run, that run's persisted counters are
    /// the source of truth and the in-memory counter is updated to match.
    /// Sessions with no run keep the in-memory counter. The lease's run id is
    /// not used: the guest does not choose which run is metered.
    fn metered_eval_counters(&self, store: &SqliteWorkflowStore) -> (i64, i64, i64) {
        let run_id = store
            .find_run_id_for_session(&self.session_id)
            .ok()
            .flatten()
            .unwrap_or_default();
        if !run_id.is_empty() {
            if let Ok(metering) = store.apply_run_metering(&run_id, &self.budget) {
                self.iteration_counter.store(
                    u64::try_from(metering.iteration)
                        .unwrap_or(u64::MAX)
                        .saturating_add(1),
                    std::sync::atomic::Ordering::SeqCst,
                );
                return (
                    metering.iteration,
                    metering.spend_micro,
                    metering.token_count,
                );
            }
        }
        let iteration = self
            .iteration_counter
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (
            iteration as i64,
            self.budget.get_accumulated_cost(),
            self.budget.get_accumulated_tokens(),
        )
    }

    /// Wire host telemetry capture for PEP `tool.invoked` args (Drive9 CAS + previews).
    pub fn configure_pep_telemetry(&mut self, capture: TelemetryCapture, chunk_store: ChunkStore) {
        self.telemetry_capture = capture;
        self.chunk_store = Some(chunk_store);
    }

    /// Returns catalog tool names that Cedar would allow for advertise-time dry-run
    /// (side_effect only, no args). Fail-closed: omit on deny or storage error.
    /// Does not mint tokens, increment spend, or write audit records.
    pub fn advertised_tool_names(&self, store: &SqliteWorkflowStore) -> Vec<String> {
        let catalog = match store.get_tool_catalog(&self.session_id) {
            Ok(entries) => entries,
            Err(_) => return Vec::new(),
        };

        let mut names: Vec<String> = catalog
            .into_iter()
            .filter(|entry| self.may_offer(store, &entry.tool_name, entry.side_effect))
            .map(|entry| entry.tool_name)
            .collect();
        // UA-R41: no app test without the tools it stands on, whatever its own rule says.
        if TRY_APP_NEEDS.iter().any(|t| !names.iter().any(|n| n == t)) {
            names.retain(|n| n != TRY_APP_TOOL);
        }
        names
    }

    /// Why a `try_app` call is refused whatever its own rule says (UA-R41): the agent may not
    /// publish, or the test would run an old app's program and it may not run commands
    /// (FA-R126), by a rule or by its default. An ask counts as may.
    fn try_app_refusal(
        &self,
        store: &SqliteWorkflowStore,
        args: Option<&prost_types::Struct>,
    ) -> Option<String> {
        let may = |tool: &str| {
            // Fail closed: a tool that cannot be read counts as denied.
            let Ok(Some(entry)) = store.get_tool(&self.session_id, tool) else {
                return false;
            };
            self.may_offer(store, tool, entry.side_effect)
        };
        if let Some(missing) = TRY_APP_NEEDS.into_iter().find(|tool| !may(tool)) {
            return Some(format!(
                "{TRY_APP_TOOL} is not available to this agent, because it may not use {missing}"
            ));
        }
        // The data of a linked folder's app is not in this machine (team-apps TA-R134).
        if let Some(refusal) = crate::app_copy::try_app_refusal(store, &self.session_id, args) {
            return Some(refusal);
        }
        // A test of an app made of files starts only the core. A path that names no app gets
        // the limit of `try_app` (FA-R123).
        let path = args.and_then(|a| match a.fields.get("path")?.kind.as_ref()? {
            prost_types::value::Kind::StringValue(path) => Some(path.as_str()),
            _ => None,
        });
        let old_app =
            "testing an app with page.json runs its program, and this agent may not use run";
        match path.and_then(vam_spec::small_app::tested_app) {
            Some((_, true)) => None,
            _ if may("run") => None,
            Some(_) => Some(old_app.to_string()),
            None => Some(
                crate::every_agent::limit_sentence(TRY_APP_TOOL)
                    .unwrap_or(old_app)
                    .to_string(),
            ),
        }
    }

    /// Whether the run is offered `tool`: by own settings, or because its row is marked for app
    /// calls (FA-R120), which every other rule and policy still limits. It offers only; the
    /// call is checked on its own. Fail closed: a tool that can't be read is not offered.
    fn may_offer(&self, store: &SqliteWorkflowStore, tool: &str, side_effect: i32) -> bool {
        let Ok(row) = self.target_row_for(store, tool) else {
            return false;
        };
        let entities = row.as_ref().map(|row| vec![row.entity()]);
        if self.is_advertisable(tool, side_effect, entities.unwrap_or_default()) {
            return true;
        }
        match row {
            Some(row) => {
                row.for_app_calls
                    && self.is_advertisable(tool, side_effect, vec![row.as_app_call().entity()])
            }
            // Old format (FA-R129): the row only holds the mark, and the policy is asked.
            None => {
                let marked = crate::session_targets::target_for(store, &self.session_id, tool)
                    .is_ok_and(|row| row.is_some_and(|row| row.for_app_calls));
                marked
                    && crate::every_agent::unpermitted(
                        self.pdp.as_ref(),
                        EvaluationRequest {
                            principal: format!("Agent::\"{}\"", self.agent_urn),
                            action: "Action::\"ExecuteTool\"".to_string(),
                            resource: format!("Tool::\"{tool}\""),
                            context: EvaluationContext {
                                side_effect: Some(side_effect as i64),
                                ..Default::default()
                            },
                            entities: Vec::new(),
                        },
                    )
            }
        }
    }

    fn is_advertisable(
        &self,
        tool_name: &str,
        side_effect: i32,
        entities: Vec<vam_security::ToolEntity>,
    ) -> bool {
        let eval_context = EvaluationContext {
            side_effect: Some(side_effect as i64),
            ..Default::default()
        };

        let eval_request = EvaluationRequest {
            principal: format!("Agent::\"{}\"", self.agent_urn),
            action: "Action::\"ExecuteTool\"".to_string(),
            resource: format!("Tool::\"{}\"", tool_name),
            context: eval_context.clone(),
            entities,
        };

        if matches!(
            self.pdp.evaluate(&eval_request),
            DecisionOutcome::Allow { .. }
        ) {
            return true;
        }

        // HITL-gated tools: advertise when Cedar would Allow only with hitl_approved,
        // so the model can invoke them and the execute path can Suspend for approval.
        let mut shadow_ctx = eval_context;
        shadow_ctx.hitl_approved = Some(true);
        let shadow_request = EvaluationRequest {
            principal: eval_request.principal,
            action: eval_request.action,
            resource: eval_request.resource,
            context: shadow_ctx,
            entities: eval_request.entities,
        };
        matches!(
            self.pdp.evaluate(&shadow_request),
            DecisionOutcome::Allow { .. }
        )
    }

    /// The path check of a file tool. `old_app_call` is an app call under a policy in the old
    /// format: where that policy says nothing of the path, the path limb of the builtin policy
    /// alone judges it (FA-R129), and the answer is `Ok(true)`. A refusal carries its text.
    fn evaluate_fs_path_limb(
        &self,
        tool_name: &str,
        _base_context: &EvaluationContext,
        args: &serde_json::Value,
        old_app_call: bool,
    ) -> Result<bool, String> {
        let Some(action) = fs_path_limb_action(tool_name) else {
            return Ok(false);
        };

        let normalized_path = resolve_fs_path_for_tool(tool_name, args)?;

        let mut path_context = EvaluationContext {
            path: Some(normalized_path.clone()),
            ..Default::default()
        };

        if action == "WriteFile" {
            let size = write_file_size_bytes(tool_name, args).ok_or_else(|| {
                "WriteFile authorization requires file_size_bytes (missing write payload)"
                    .to_string()
            })?;
            path_context.file_size_bytes = Some(size);
        }

        let path_request = EvaluationRequest {
            principal: format!("Agent::\"{}\"", self.agent_urn),
            action: format!("Action::\"{action}\""),
            resource: format!("Path::\"{normalized_path}\""),
            context: path_context,
            entities: Vec::new(),
        };

        let mut outcome = self.pdp.evaluate(&path_request);
        // `glob` and `grep` search a folder: a `forbid` on the folder or on what is in it holds
        // however the folder is spelled, with a trailing slash or without.
        if matches!(tool_name, "glob" | "grep") {
            let other = match normalized_path.strip_suffix('/') {
                Some(_) => Some(normalized_path.trim_end_matches('/'))
                    .filter(|bare| ![WORKSPACE_MOUNT, SKILLS_MOUNT].contains(bare))
                    .map(str::to_string),
                None => Some(format!("{normalized_path}/")),
            };
            if let Some(other) = other {
                let mut again = path_request.clone();
                again.resource = format!("Path::\"{other}\"");
                again.context.path = Some(other);
                let hit = self.pdp.evaluate(&again);
                if hit.is_denied() && !hit.nothing_permits() {
                    outcome = hit;
                }
            }
        }
        let missing = outcome.nothing_permits();
        match outcome {
            DecisionOutcome::Allow { .. } => {
                self.refuse_search_of_closed(tool_name, args, old_app_call)?;
                Ok(false)
            }
            DecisionOutcome::Deny {
                diagnostic_message, ..
            } => {
                // A path request has no approval to ask with, so one pass tells.
                if old_app_call && missing && path_limb_alone_allows(&path_request) {
                    if let Some(refused) = self.limited(&path_request) {
                        return Err(refused.diagnostic_message().to_string());
                    }
                    self.refuse_search_of_closed(tool_name, args, old_app_call)?;
                    return Ok(true);
                }
                Err(diagnostic_message)
            }
            DecisionOutcome::Suspend {
                diagnostic_message, ..
            } => Err(diagnostic_message),
        }
    }

    /// A search reads files that are never asked about one by one, so its folder must hold
    /// nothing that a rule of the run keeps from being read (BA-R150). For an app call of an old
    /// policy only a `forbid` closes a path.
    fn refuse_search_of_closed(
        &self,
        tool_name: &str,
        args: &serde_json::Value,
        old_app_call: bool,
    ) -> Result<(), String> {
        if !matches!(tool_name, "glob" | "grep") {
            return Ok(());
        }
        let principal = format!("Agent::\"{}\"", self.agent_urn);
        for folder in searched_folders(args)? {
            let short_folder = folder
                .strip_prefix(WORKSPACE_MOUNT)
                .map(|rest| rest.trim_start_matches('/'));
            let search = FolderSearch {
                principal: &principal,
                tool: tool_name,
                folder: &folder,
                short_folder,
                permits_count: !old_app_call,
            };
            if self.pdp.search_reaches_closed(&search) {
                return Err(SEARCH_REACHES_CLOSED.to_string());
            }
        }
        Ok(())
    }

    /// True when the call is journaled: a host-mediated outside call, or a code tool that
    /// writes through a connection binding (CN-4.7).
    fn journals(
        &self,
        store: &SqliteWorkflowStore,
        catalog_entry: &crate::session::ToolCatalogEntry,
        tool_name: &str,
    ) -> bool {
        crate::effect_path::is_journaled(
            &catalog_entry.command,
            &catalog_entry.entrypoint,
            tool_name,
        ) || crate::effect_path::is_connection_write(
            store,
            &self.session_id,
            tool_name,
            catalog_entry.side_effect,
        )
    }

    /// The replay branch of the intent path (E10 Phase 4, AR-4.5): a task picked up after a
    /// crash or a restart re-intents the calls of the round the model had already decided. A call
    /// the run already made is answered from its journal row, never decided again and never sent
    /// again.
    ///
    /// Why this is safe: the answer is for the same run (taken from the session's binding, never
    /// from the guest's lease), call id, tool and arguments digest as a row the host itself wrote;
    /// the decision was made, and acted on, when the row was written; the answer is the stored,
    /// already-redacted result. No token is minted, so nothing can be executed with it, and the
    /// execute path and `grants::mint` are never reached.
    ///
    /// * `confirmed`, `failed`: the recorded result or failure (`effect.replayed`).
    /// * `sent`, `unknown`: the unknown-outcome text; a row `sent` with nothing in flight is
    ///   settled `unknown` first. Nothing is re-sent.
    /// * `intended`: not replayed; the call is decided as a new one (an approval keeps its id).
    /// * A call id that has a row for another tool or other arguments is refused: it neither
    ///   replays nor goes on to a second effect under the same id.
    fn replay_from_journal(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        tool_name: &str,
        args_digest: &str,
    ) -> Option<ToolIntentResponse> {
        use crate::effect_store::EffectState;
        let call_id = request.call_id.as_str();
        if call_id.is_empty() {
            return None;
        }
        let run_id = store
            .find_run_id_for_session(&self.session_id)
            .ok()
            .flatten()?;
        let row = store.effect_get(&run_id, call_id).ok().flatten()?;
        let same_call = row.tool == tool_name && row.args_digest == args_digest;
        if !same_call {
            if row.state == EffectState::Intended && row.tool == tool_name {
                // An approval that amended the arguments keeps its call id; the intent path
                // re-binds the row.
                return None;
            }
            let why = format!("call id '{call_id}' was already used for a different call");
            return Some(denied_intent(tool_failure::check_unsent(tool_name, &why)));
        }
        let row = match row.state {
            EffectState::Intended => return None,
            EffectState::Sent if crate::effect_path::inflight_count(store, &run_id) == 0 => {
                // Nothing is sending it: the answer was lost.
                let _ = store.effect_mark_unknown(&run_id, call_id);
                store.effect_get(&run_id, call_id).ok().flatten()?
            }
            _ => row,
        };
        crate::events::append_run_event(
            store,
            &run_id,
            crate::events::TYPE_EFFECT_REPLAYED,
            &serde_json::json!({ "callId": call_id, "tool": tool_name }),
        );
        Some(ToolIntentResponse {
            disposition: Disposition::Replayed as i32,
            approval_request_id: None,
            error: None,
            capability_token: None,
            resource_envelope: None,
            replayed: Some(crate::effect_path::replay_answer(&row)),
        })
    }

    pub fn handle_tool_intent_request(
        &self,
        store: &SqliteWorkflowStore,
        request: ToolIntentRequest,
    ) -> ToolIntentResponse {
        self.handle_tool_intent_request_gated(
            store,
            request,
            crate::connector_park::ConnectorGate::Clear,
        )
    }

    /// As [`Self::handle_tool_intent_request`], with the connector gate the broker worked out for
    /// the tool's `requiresConnector` (CN-2.5): a refusal or a park, decided before the policy.
    pub(crate) fn handle_tool_intent_request_gated(
        &self,
        store: &SqliteWorkflowStore,
        request: ToolIntentRequest,
        gate: crate::connector_park::ConnectorGate,
    ) -> ToolIntentResponse {
        let tool_name = request.tool_name.clone();

        // 1. Check against host-authoritative catalog
        let catalog_entry = match store.get_tool(&self.session_id, &tool_name) {
            Ok(Some(entry)) => entry,
            Ok(None) => {
                let _ = self.audit_ledger.record_decision(
                    &self.session_id,
                    &format!("Agent::\"{}\"", self.agent_urn),
                    "Action::\"ExecuteTool\"",
                    &format!("Tool::\"{}\"", tool_name),
                    "DENY",
                    vec![],
                    "Tool not found in host-authoritative catalog",
                    &serde_json::json!({}),
                    &self.pdp.policy_bundle_digest(),
                );
                self.record_decision_row(
                    store,
                    crate::run_facts::NewRunDecision {
                        session_id: self.session_id.clone(),
                        tool_name: tool_name.clone(),
                        target: tool_name.clone(),
                        side_effect: 0,
                        disposition: "denied",
                        decided_by: crate::run_facts::decided_by::MISSING_CATALOG_ENTRY,
                        deciding_scope: "host".into(),
                        deciding_rule: "tool not in the host catalog".into(),
                        args_digest: String::new(),
                        approval_request_id: None,
                        via_grant: false,
                        constraint_rule: None,
                    },
                );

                return denied_intent(tool_failure::not_in_catalog(&tool_name));
            }
            Err(e) => {
                let why = format!("the tool catalog could not be read: {e}");
                return denied_intent(tool_failure::check_fault(&tool_name, &why));
            }
        };

        // 1b. Check expected digest against observed digest for registered skills (Tamper detection)
        let observed_script_digest = request
            .script_digest
            .as_ref()
            .map(|d| d.hex_hash.clone())
            .unwrap_or_default();

        if !catalog_entry.digest.is_empty() && catalog_entry.digest != observed_script_digest {
            let diag = format!(
                "Script digest mismatch with host catalog (expected {}, observed {})",
                catalog_entry.digest, observed_script_digest
            );
            let _ = self.audit_ledger.record_decision_with_telemetry(
                &self.session_id,
                &format!("Agent::\"{}\"", self.agent_urn),
                "Action::\"ExecuteTool\"",
                &format!("Tool::\"{}\"", tool_name),
                "DENY",
                vec![],
                &diag,
                &serde_json::json!({
                    "expected_script_digest": catalog_entry.digest,
                    "observed_script_digest": observed_script_digest
                }),
                &self.pdp.policy_bundle_digest(),
                if observed_script_digest.is_empty() {
                    None
                } else {
                    Some(observed_script_digest.clone())
                },
                None,
                None,
                None,
                None,
            );

            self.record_decision_row(
                store,
                crate::run_facts::NewRunDecision {
                    session_id: self.session_id.clone(),
                    tool_name: tool_name.clone(),
                    target: tool_name.clone(),
                    side_effect: catalog_entry.side_effect as i64,
                    disposition: "denied",
                    decided_by: crate::run_facts::decided_by::SCRIPT_DIGEST_MISMATCH,
                    deciding_scope: "host".into(),
                    deciding_rule: "script digest differs from the host catalog".into(),
                    args_digest: String::new(),
                    approval_request_id: None,
                    via_grant: false,
                    constraint_rule: None,
                },
            );

            return ToolIntentResponse {
                disposition: Disposition::Denied as i32,
                approval_request_id: None,
                error: Some(ErrorStatus {
                    code: 7, // PERMISSION_DENIED
                    message: format!(
                        "Skill tamper detected: tool '{}' script digest mismatch (expected {}, observed {})",
                        tool_name, catalog_entry.digest, observed_script_digest
                    ),
                    details: vec![crate::denials::pack_any(&crate::denials::plain_denial(
                        &tool_name,
                        crate::denials::Text::BuiltIn,
                    ))],
                    retryable: false,
                }),
                capability_token: None,
                resource_envelope: None,
                replayed: None,
            };
        }

        // 2. Canonical arguments digest. Same function the guest uses.
        let deny_uncanonical = |err: vam_spec::ArgsDigestError| ToolIntentResponse {
            disposition: Disposition::Denied as i32,
            approval_request_id: None,
            error: Some(ErrorStatus {
                code: 3, // INVALID_ARGUMENT
                message: format!("arguments cannot be canonicalized: {err}"),
                details: vec![],
                retryable: false,
            }),
            capability_token: None,
            resource_envelope: None,
            replayed: None,
        };
        let canonical_args_json = match vam_spec::canonical_args_json(request.arguments.as_ref()) {
            Ok(value) => value,
            Err(err) => return deny_uncanonical(err),
        };
        let computed_digest = match vam_spec::canonical_args_digest(request.arguments.as_ref()) {
            Ok(digest) => digest,
            Err(err) => return deny_uncanonical(err),
        };

        let run_id = request
            .lease
            .as_ref()
            .and_then(|l| l.run_id.as_ref())
            .map(|r| r.urn.as_str())
            .unwrap_or("");

        // A call the run already made is answered from the journal before anything else is
        // decided: no PDP, no decision row, no `tool.invoked`, no token, no grant (E10 Phase 4).
        if let Some(response) =
            self.replay_from_journal(store, &request, &tool_name, &computed_digest)
        {
            return response;
        }

        // A background run is checked against its owner's access every time: when the person
        // may no longer run the job's agent, the job is discarded and the call is denied; the
        // queue pass stops the run (BG-R30).
        // The run is the session's own: a guest that leaves the lease's run out must not skip
        // the check.
        let bound_run = store
            .find_run_id_for_session(&self.session_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| run_id.to_string());
        if let Some(reason) = crate::background::revoked_refusal(store, &bound_run) {
            return ToolIntentResponse {
                disposition: Disposition::Denied as i32,
                approval_request_id: None,
                error: Some(ErrorStatus {
                    code: 7, // PERMISSION_DENIED
                    message: reason,
                    details: vec![],
                    retryable: false,
                }),
                capability_token: None,
                resource_envelope: None,
                replayed: None,
            };
        }

        // A call to an MCP connection that must be signed in again parks until it is
        // reconnected; it is journaled `intended` and never sent (E10 Phase 4, AR-4.9).
        if let Some(response) = self.park_for_reauth(
            store,
            &request,
            &catalog_entry,
            &computed_digest,
            &canonical_args_json,
            run_id,
        ) {
            return response;
        }

        // A skill that needs a connector: refused, or parked until the member connects (CN-2.5).
        if let Some(response) = self.gate_connector(
            store,
            &request,
            &catalog_entry,
            &computed_digest,
            &canonical_args_json,
            run_id,
            gate,
        ) {
            return response;
        }

        let workspace_path = extract_workspace_path(&tool_name, &canonical_args_json);

        let redacted_args = crate::pep_capture::redact_json_value(canonical_args_json.clone());
        // `choose_route` arguments carry the model's why line, which vamd never keeps (TR-R11):
        // not even with body capture on. Nor the words of a fact shared to About you (ME-R316).
        let redacted_for_event = if self.telemetry_capture.persist_bodies()
            && tool_name != vam_spec::triage::CHOOSE_ROUTE_TOOL
            && !about_you::names_about_you(&catalog_entry, &canonical_args_json)
        {
            Some(redacted_args)
        } else {
            None
        };

        emit_tool_invoked(
            store,
            run_id,
            &tool_name,
            &computed_digest,
            workspace_path.as_deref(),
            self.telemetry_capture,
            self.chunk_store.as_ref(),
            redacted_for_event.as_ref(),
        );

        // 3. Construct evaluation context
        let mut eval_context = EvaluationContext {
            args_digest: Some(computed_digest.clone()),
            ..Default::default()
        };
        if !observed_script_digest.is_empty() {
            eval_context.script_digest = Some(observed_script_digest.clone());
        }
        eval_context.side_effect = Some(catalog_entry.side_effect as i64);

        if let serde_json::Value::Object(ref map) = canonical_args_json {
            if let Some(serde_json::Value::String(ref q)) = map.get("query") {
                eval_context.query = Some(q.clone());
            }
            if let Some(serde_json::Value::String(ref p)) =
                map.get("path").or_else(|| map.get("filepath"))
            {
                eval_context.path = Some(p.clone());
            }
        }

        // A path of files is judged in one form, however it is written (BA-R102): a file tool's
        // as the check on the file has it, `page_publish`'s as the tool reads it. Another tool's
        // `path` may be anything and stays as sent.
        if tool_name == crate::page_publish::TOOL {
            if let Some(path) = &mut eval_context.path {
                if let Ok(read) = crate::page_publish::normalize_entry_path(path) {
                    *path = read;
                }
            }
        } else if tool_name != "todo_write"
            && fs_path_limb_action(&tool_name).is_some()
            && extract_raw_path_arg(&canonical_args_json).is_some()
        {
            // A refused path stays as sent: the check on the file says why.
            if let Ok(full) = resolve_fs_path_for_tool(&tool_name, &canonical_args_json) {
                eval_context.path = Some(full);
            }
        }

        // Run-level iteration, spend, and tokens (PB-1.2). The session's bound
        // run persists these counters; a later session continues from them.
        // Sessions with no run keep the in-memory counter.
        let (iteration, spend_micro, token_count) = self.metered_eval_counters(store);
        eval_context.iteration = Some(iteration);
        eval_context.spend_micro_amount = Some(spend_micro);
        eval_context.token_count = Some(token_count);
        eval_context.restored_from_snapshot = Some(self.audit_ledger.has_parent_snapshot());
        eval_context.session_lineage_depth = Some(if self.audit_ledger.has_parent_snapshot() {
            1
        } else {
            0
        });
        eval_context.lifecycle_generation = request.lease.as_ref().map(|l| l.lifecycle_generation);

        // PB-2.2 / PB-2.3: step rows are Cedar context.
        // Guards stay outside Cedar and are applied after the decision below.
        // `args_within` is part of that deny-only pass, after `allowed_when`.
        let (playbook_view, playbook_guard_error) =
            match load_playbook_pep_view(store, &self.session_id) {
                Ok(view) => (view, None),
                Err(err) => (
                    None,
                    Some(format!("playbook guard state unavailable: {err}")),
                ),
            };
        if let Some(view) = &playbook_view {
            eval_context
                .custom_attributes
                .insert("playbook".to_string(), playbook_context_json(&view.steps));
        }
        let guard_fault = playbook_guard_error.is_some();
        let guard_denial = playbook_guard_error.or_else(|| {
            playbook_view.as_ref().and_then(|view| {
                playbook_guard_denial(
                    view,
                    &tool_name,
                    catalog_entry.side_effect,
                    &canonical_args_json,
                )
            })
        });

        // The guard condition that denied, for the record (`None` when the denial
        // is a host error rather than a condition).
        let guard_rule: Option<String> = guard_denial.as_ref().and_then(|_| {
            playbook_view.as_ref().and_then(|view| {
                playbook_guard_rule(
                    view,
                    &tool_name,
                    catalog_entry.side_effect,
                    &canonical_args_json,
                )
            })
        });

        // The guard condition the call passed (evidence for the receipt's gate
        // reference). It is read after the denial check and cannot change it.
        let guard_constraint: Option<String> = if guard_denial.is_none() {
            playbook_view.as_ref().and_then(|view| {
                playbook_guard_constraint(
                    view,
                    &tool_name,
                    catalog_entry.side_effect,
                    &canonical_args_json,
                )
            })
        } else {
            None
        };

        // Permissions mode: the Tool entity comes from the session's own row, and
        // a tool with no row is denied before Cedar runs.
        let target_row = match self.target_row_for(store, &tool_name) {
            Ok(row) => row,
            Err(reason) => {
                self.record_decision_row(
                    store,
                    crate::run_facts::NewRunDecision {
                        session_id: self.session_id.clone(),
                        tool_name: tool_name.clone(),
                        target: tool_name.clone(),
                        side_effect: catalog_entry.side_effect as i64,
                        disposition: "denied",
                        decided_by: if reason.is_fault() {
                            crate::run_facts::decided_by::HOST_ERROR
                        } else {
                            crate::run_facts::decided_by::MISSING_PERMISSIONS_ROW
                        },
                        deciding_scope: "session".into(),
                        deciding_rule: "no permission target for the tool".into(),
                        args_digest: computed_digest.clone(),
                        approval_request_id: None,
                        via_grant: false,
                        constraint_rule: None,
                    },
                );
                let _ = self.audit_ledger.record_decision(
                    &self.session_id,
                    &format!("Agent::\"{}\"", self.agent_urn),
                    "Action::\"ExecuteTool\"",
                    &format!("Tool::\"{}\"", tool_name),
                    "DENY",
                    vec![],
                    &reason,
                    &canonical_args_json,
                    &self.pdp.policy_bundle_digest(),
                );
                if reason.is_fault() {
                    return denied_intent(tool_failure::check_fault(&tool_name, &reason));
                }
                return ToolIntentResponse {
                    disposition: Disposition::Denied as i32,
                    approval_request_id: None,
                    error: Some(ErrorStatus {
                        code: 7, // PERMISSION_DENIED
                        message: reason.to_string(),
                        details: vec![crate::denials::pack_any(&crate::denials::plain_denial(
                            &tool_name,
                            crate::denials::Text::BuiltIn,
                        ))],
                        retryable: false,
                    }),
                    capability_token: None,
                    resource_envelope: None,
                    replayed: None,
                };
            }
        };

        // Apps are part of VAM (FA-R122): for an app call the agent's own default steps aside.
        // Only a copy of the row says so, and every later check is as before.
        let apps = crate::every_agent::judge(
            store,
            &self.session_id,
            &tool_name,
            request.arguments.as_ref(),
        );
        // A marked tool whose call is no app call: a refusal says the limit (FA-R123).
        let limit = apps.as_ref().and_then(|(_, call)| call.err().flatten());
        // A saved "Always deny" is read for every app call (FA-R121).
        let mut app_deny = None;
        let mut app_row = apps.filter(|(_, call)| call.is_ok()).and_then(|(row, _)| {
            use crate::choice_use::AppChoice;
            let lease = request.lease.as_ref();
            match crate::choice_use::app_call_choice(store, &self.session_id, lease, &row) {
                AppChoice::NoDeny => Some(row),
                AppChoice::Denied(chosen) => {
                    app_deny = Some(chosen);
                    Some(row)
                }
                AppChoice::OwnSettings => None,
            }
        });
        let judged_row = app_row
            .as_ref()
            .filter(|_| target_row.is_some())
            .map(crate::session_targets::SessionToolTarget::as_app_call)
            .or_else(|| target_row.clone());

        let entities = judged_row
            .as_ref()
            .map(|row| vec![row.entity()])
            .unwrap_or_default();

        let mut eval_request = EvaluationRequest {
            principal: format!("Agent::\"{}\"", self.agent_urn),
            action: "Action::\"ExecuteTool\"".to_string(),
            resource: format!("Tool::\"{}\"", tool_name),
            context: eval_context.clone(),
            entities,
        };

        // Old format (FA-R129): the policy is asked instead of a row. One that asks for the tool
        // or forbids it names it, and then nothing of FA5 holds. `unnamed`: it says nothing.
        let mut unnamed = false;
        if !self.permissions_mode && app_row.is_some() {
            unnamed = crate::every_agent::unpermitted(self.pdp.as_ref(), eval_request.clone());
            if !unnamed && !self.pdp.evaluate(&eval_request).is_allowed() {
                app_row = None;
            }
        }
        let old_app_call = !self.permissions_mode && app_row.is_some();

        // A save to About you that asks the person has a card of its own (ME-R307).
        let share = about_you::share_of(
            store,
            &self.session_id,
            run_id,
            &catalog_entry,
            &canonical_args_json,
        );

        // The waiting call's own answer, and whether a saved choice may answer the ask. A saved
        // "Always deny" is decided before the grants, so an earlier "Allow once" of the same
        // call does not beat it; only a pass made over that very choice does.
        let ask = crate::choice_use::ask_kind(
            self.pdp.as_ref(),
            judged_row.as_ref(),
            &catalog_entry,
            &canonical_args_json,
            &eval_request,
        );
        // A bound step's approved arguments are needed again where the step runs, so for the
        // call that carries them the pass is only looked at here and used up there.
        let step_arguments = tool_name == crate::playbook_flight::RUN_STEP_TOOL
            && planned_step(store, &self.session_id, &request).is_some_and(|plan| {
                plan.templated && plan.ask && plan.grant_digest == computed_digest
            });
        let pass = if step_arguments {
            store.peek_pass(&self.session_id, &tool_name, &computed_digest)
        } else {
            store.take_pass(&self.session_id, &tool_name, &computed_digest)
        };
        let consulted = crate::choice_use::consult(
            store,
            &self.session_id,
            request.lease.as_ref(),
            judged_row.as_ref(),
            ask,
        );
        let unread = consulted.is_err();
        let choice = consulted.ok().flatten().or(app_deny);
        let held = pass.is_some();
        let saved_deny = choice.as_ref().is_some_and(|choice| {
            choice.decision == Decision::Deny && pass.as_deref() != Some(choice.id.as_str())
        });
        let granted = !unread && self.store_has_grant(store, &tool_name, &computed_digest);
        if !saved_deny && (held || granted) {
            eval_context.hitl_approved = Some(true);
            eval_request.context.hitl_approved = Some(true);
        }
        // A publish from a folder linked to a shared app asks on a card of its own (TA-R137). Its
        // yes is spent on sight, also by a call that is refused: it never waits for a later one.
        let publish = if tool_name == crate::page_publish::TOOL {
            crate::page_publish::card::of_call(
                store,
                &self.session_id,
                &bound_run,
                &computed_digest,
                request.arguments.as_ref(),
                held || granted,
            )
        } else {
            None
        };
        let publish_yes = publish.is_some()
            && (self.spend_grant(store, crate::page_publish::TOOL, &computed_digest) || held);
        // The saved choice that decided the call, if one did.
        let mut used: Option<Decision> = None;
        // Whether the call is stopped by a fault of VAM's own. The decision, its record and its
        // events are those of any refusal; only the answer says it was not one (TU-R300).
        let mut fault = false;

        // 4. Evaluate ExecuteTool through PDP, then dual-eval ReadFile/WriteFile for FS primitives.
        // What made the decision, for the run's record. Evidence only.
        let mut decided_by = crate::run_facts::decided_by::CEDAR_RULE;
        let mut outcome = if saved_deny {
            let diagnostic_message = match guard_denial.as_ref() {
                Some(reason) => {
                    decided_by = crate::run_facts::decided_by::PLAYBOOK_GUARD;
                    fault = guard_fault;
                    reason.clone()
                }
                None => {
                    used = Some(Decision::Deny);
                    crate::choice_use::saved_deny_text()
                }
            };
            DecisionOutcome::Deny {
                diagnostic_message,
                matching_policies: vec![],
            }
        } else {
            self.pdp.evaluate(&eval_request)
        };
        // Whether only the line below allows the call, against an old policy that says nothing.
        let mut past_old_policy = false;
        if old_app_call && unnamed && !saved_deny && outcome.nothing_permits() {
            outcome = self.limited(&eval_request).unwrap_or_else(|| {
                past_old_policy = true;
                DecisionOutcome::Allow {
                    matching_policies: vec![],
                }
            });
        }
        // The policies that refused the call without an approval: they are why it asks.
        let asking = match &outcome {
            DecisionOutcome::Deny {
                matching_policies, ..
            } => matching_policies.clone(),
            _ => Vec::new(),
        };
        if matches!(&outcome, DecisionOutcome::Deny { matching_policies, .. }
            if matching_policies.iter().any(|p| p == vam_security::app_limit::APP_LIMIT_POLICY_ID
                || p == vam_security::app_limit::APP_SWITCH_POLICY_ID))
        {
            decided_by = crate::run_facts::decided_by::APP_LIMIT;
        }

        // try_app: refused before any card when the agent may not publish, or for an old app
        // may not run commands (UA-R41, FA-R126). It only refuses; an App's own refusal keeps its text (UA-R42).
        let try_app_refused =
            tool_name == TRY_APP_TOOL && decided_by != crate::run_facts::decided_by::APP_LIMIT && {
                match self.try_app_refusal(store, request.arguments.as_ref()) {
                    Some(reason) => {
                        decided_by = crate::run_facts::decided_by::GATE;
                        used = None;
                        outcome = DecisionOutcome::Deny {
                            diagnostic_message: reason,
                            matching_policies: vec![],
                        };
                        true
                    }
                    None => false,
                }
            };

        // Two-pass Cedar Suspend: Deny without hitl_approved, shadow Allow with hitl_approved → Suspend.
        // A saved deny has answered the ask already.
        if matches!(outcome, DecisionOutcome::Deny { .. }) && !saved_deny && !try_app_refused {
            let mut shadow_ctx = eval_context.clone();
            shadow_ctx.hitl_approved = Some(true);
            let shadow_request = EvaluationRequest {
                principal: eval_request.principal.clone(),
                action: eval_request.action.clone(),
                resource: eval_request.resource.clone(),
                context: shadow_ctx,
                entities: eval_request.entities.clone(),
            };
            let shadow = self.pdp.evaluate(&shadow_request);
            // An App that denies approvals (AS-R27, R28): the shadow pass is refused by the
            // App's switch, so the call is denied with the switch's own text and never parks.
            // A call the App's limit or another switch already refused keeps that reason.
            let already_by_app = matches!(&outcome, DecisionOutcome::Deny { matching_policies, .. }
                if matching_policies.iter().any(|p| p == vam_security::app_limit::APP_SWITCH_POLICY_ID
                    || p == vam_security::app_limit::APP_LIMIT_POLICY_ID));
            if let DecisionOutcome::Deny {
                matching_policies, ..
            } = &shadow
            {
                if !already_by_app
                    && matching_policies
                        .iter()
                        .any(|p| p == vam_security::app_limit::APP_SWITCH_POLICY_ID)
                {
                    decided_by = crate::run_facts::decided_by::APP_LIMIT;
                    outcome = shadow.clone();
                }
            }
            if let DecisionOutcome::Allow { .. } = shadow {
                // A guard blocks the call before HITL. Registering a suspend
                // would ask a human to approve a tool the playbook still denies.
                if let Some(reason) = guard_denial.as_ref() {
                    decided_by = crate::run_facts::decided_by::PLAYBOOK_GUARD;
                    fault = guard_fault;
                    outcome = DecisionOutcome::Deny {
                        diagnostic_message: reason.clone(),
                        matching_policies: vec![],
                    };
                } else if publish.is_some()
                    || tool_name == crate::ask_person::TOOL
                    || tool_name == crate::background::TOOL
                    || tool_name == crate::use_app::TOOL
                    || crate::request_reply::is_reply_tool(&tool_name)
                    || share != about_you::Share::No
                {
                    // Cedar's generic suspend would stamp an "always" choice on the card. The
                    // `ask_person` gate below (for a share, the share gate) owns this call: it
                    // refuses with no card, or registers its own card with no "always". Cedar did
                    // not deny it with the
                    // person's approval assumed (this branch), so the gate never allows what
                    // Cedar refused.
                    outcome = DecisionOutcome::Allow {
                        matching_policies: vec![],
                    };
                } else if choice
                    .as_ref()
                    .is_some_and(|choice| choice.decision == Decision::Allow)
                {
                    // A saved "Always allow" answers the ask and nothing else: every later gate
                    // and check still runs.
                    used = Some(Decision::Allow);
                    outcome = shadow.clone();
                } else {
                    let request_id = self.allocate_hitl_request_id();
                    if let Some(key) = lease_attempt_key(request.lease.as_ref()) {
                        let args_json = canonical_args_json.to_string();
                        // Operator default (1h) unless VAMD_TOOL_HITL_TIMEOUT_SECS
                        // or --tool-hitl-timeout-secs wrote a different lifetime.
                        let timeout_secs = store
                            .tool_hitl_timeout_secs()
                            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
                        let expires_at = unix_timestamp().saturating_add(timeout_secs);
                        // A tool whose skill ships an ask card asks with it (CN-3.5). Only this
                        // Cedar suspend carries a card; parks and custom suspends never do.
                        let card = crate::skill_cards::ask_approval_card(
                            &self.session_id,
                            &tool_name,
                            &canonical_args_json,
                        );
                        if let Err(e) = store.register_hitl_suspend_asked(
                            &key,
                            &self.session_id,
                            &ResourceId {
                                urn: request_id.clone(),
                            },
                            &tool_name,
                            &args_json,
                            &computed_digest,
                            Some(expires_at),
                            card.as_ref(),
                            ask,
                        ) {
                            decided_by = crate::run_facts::decided_by::HOST_ERROR;
                            fault = true;
                            outcome = DecisionOutcome::Deny {
                                diagnostic_message: format!("failed to register HITL suspend: {e}"),
                                matching_policies: vec![],
                            };
                        } else {
                            outcome = DecisionOutcome::Suspend {
                                approval_request_id: request_id,
                                diagnostic_message: format!(
                                    "Tool '{}' requires human approval before execution",
                                    tool_name
                                ),
                            };
                        }
                    } else {
                        decided_by = crate::run_facts::decided_by::HOST_ERROR;
                        fault = true;
                        outcome = DecisionOutcome::Deny {
                            diagnostic_message: "HITL suspend requires an active execution lease"
                                .to_string(),
                            matching_policies: vec![],
                        };
                    }
                }
            }
        }

        // background_start from a run that may not start a job (a shared App's run, a background
        // job, a delegated child): refused with `background_not_here` whatever the policy or the
        // App's switches said, so a shared App's run gets the same text as any other (BG-R3).
        // It only refuses; it never allows what Cedar refused.
        if tool_name == crate::background::TOOL {
            if let Some(reason) = crate::background::not_here_refusal(store, &bound_run) {
                decided_by = crate::run_facts::decided_by::GATE;
                fault = reason.is_fault();
                outcome = DecisionOutcome::Deny {
                    diagnostic_message: reason.to_string(),
                    matching_policies: vec![],
                };
            }
        }

        // When the App denies approvals, the host gates below refuse instead of parking
        // (AS-R28). Only asked of an allowed call: the approved-context pass is then refused by
        // nothing but the App's approvals switch.
        let approvals_refused: Option<String> = if outcome.is_allowed() {
            let mut ctx = eval_context.clone();
            ctx.hitl_approved = Some(true);
            match self.pdp.evaluate(&EvaluationRequest {
                principal: eval_request.principal.clone(),
                action: eval_request.action.clone(),
                resource: eval_request.resource.clone(),
                context: ctx,
                entities: eval_request.entities.clone(),
            }) {
                DecisionOutcome::Deny {
                    diagnostic_message,
                    matching_policies,
                } if matching_policies
                    .iter()
                    .any(|p| p == vam_security::app_limit::APP_SWITCH_POLICY_ID) =>
                {
                    Some(diagnostic_message)
                }
                _ => None,
            }
        } else {
            None
        };

        // start_playbook: Cedar allowed the call. The host now refuses a start
        // it cannot honour, or parks it for a person to confirm. This only adds
        // a step before the start; it never allows what Cedar refused.
        if tool_name == crate::playbook_activation::START_PLAYBOOK_TOOL && outcome.is_allowed() {
            outcome = decided(
                self.gate_start_playbook(
                    store,
                    &request,
                    &canonical_args_json,
                    &computed_digest,
                    outcome,
                    approvals_refused.as_deref(),
                    held,
                ),
                &mut fault,
            );
            if !outcome.is_allowed() {
                decided_by = crate::run_facts::decided_by::GATE;
            }
        }

        // ask_user: Cedar allowed the call. The host checks the question and
        // parks it for the run's owner to answer. It never allows what Cedar
        // refused, and a question is asked each time (no grant is read or kept).
        if tool_name == vam_spec::outbox::ASK_USER_TOOL && outcome.is_allowed() {
            outcome = decided(
                self.gate_ask_user(store, &request, &computed_digest, outcome),
                &mut fault,
            );
            if !outcome.is_allowed() {
                decided_by = crate::run_facts::decided_by::GATE;
            }
        }

        // propose_change: Cedar allowed the call. The host checks the proposal, builds the card
        // from its own templates and parks the call for the run's owner to decide. It never
        // allows what Cedar refused, and a proposal is decided each time.
        if tool_name == vam_spec::outbox::PROPOSE_CHANGE_TOOL && outcome.is_allowed() {
            outcome = decided(
                self.gate_propose_change(
                    store,
                    &request,
                    &computed_digest,
                    outcome,
                    approvals_refused.as_deref(),
                ),
                &mut fault,
            );
            if !outcome.is_allowed() {
                decided_by = crate::run_facts::decided_by::GATE;
            }
        }

        // ask_person: Cedar allowed the call (or answered `ask`). The host refuses what it must
        // with no card, and otherwise forces its own card whatever the policy says: an `allow`
        // can never skip it. It never allows what Cedar refused.
        if tool_name == crate::ask_person::TOOL && outcome.is_allowed() {
            outcome = decided(
                self.gate_ask_person(store, &request, &computed_digest, outcome, held),
                &mut fault,
            );
            if !outcome.is_allowed() {
                decided_by = crate::run_facts::decided_by::GATE;
            }
        }

        // background_start: Cedar allowed the call (or answered `ask`). The host refuses what it
        // must with no card, and otherwise forces its own locked card whatever the policy says:
        // an `allow` can never skip it. It never allows what Cedar refused.
        if tool_name == crate::background::TOOL && outcome.is_allowed() {
            outcome = decided(
                self.gate_background_start(
                    store,
                    &request,
                    &canonical_args_json,
                    &computed_digest,
                    outcome,
                    held,
                ),
                &mut fault,
            );
            if !outcome.is_allowed() {
                decided_by = crate::run_facts::decided_by::GATE;
            }
        }

        // use_app: Cedar allowed the call (or answered `ask`). The host checks the call, and asks
        // on its own card when the button, the words in the chat or the agent's rule want it. It
        // never allows what Cedar refused.
        // A yes is spent on sight, also by a call that is refused: it never waits for a later one.
        let app_yes =
            tool_name == crate::use_app::TOOL && self.spend_use_app_grant(store, &computed_digest);
        if tool_name == crate::use_app::TOOL && outcome.is_allowed() {
            let mut unapproved = eval_context.clone();
            unapproved.hitl_approved = None;
            // An old policy that says nothing of the tool has no rule that asks.
            let rule_asks = !old_app_call
                && !self
                    .pdp
                    .evaluate(&EvaluationRequest {
                        principal: eval_request.principal.clone(),
                        action: eval_request.action.clone(),
                        resource: eval_request.resource.clone(),
                        context: unapproved,
                        entities: eval_request.entities.clone(),
                    })
                    .is_allowed();
            outcome = decided(
                self.gate_use_app(
                    store,
                    &request,
                    &bound_run,
                    &canonical_args_json,
                    &computed_digest,
                    rule_asks,
                    outcome,
                    approvals_refused.as_deref(),
                    app_yes || held,
                ),
                &mut fault,
            );
            if !outcome.is_allowed() {
                decided_by = crate::run_facts::decided_by::GATE;
            }
        }

        // request_reply / request_decline: Cedar allowed the call (or answered `ask`). The host
        // refuses what it must with no card, and otherwise forces its own card whatever the
        // policy says. A Cedar deny stays a deny: the gate runs only on an allowed outcome.
        if let Some(reply_tool) = crate::request_reply::Tool::from_name(&tool_name) {
            if outcome.is_allowed() {
                outcome = decided(
                    self.gate_reply_tools(
                        store,
                        &request,
                        reply_tool,
                        &computed_digest,
                        outcome,
                        held,
                    ),
                    &mut fault,
                );
                if !outcome.is_allowed() {
                    decided_by = crate::run_facts::decided_by::GATE;
                }
            }
        }

        // run_step: Cedar allowed the call. When the step's arguments are
        // templated and any value is not user-supplied, the person approves the
        // resolved arguments first. This only adds a step; it never allows what
        // Cedar refused.
        if tool_name == crate::playbook_flight::RUN_STEP_TOOL && outcome.is_allowed() {
            outcome = decided(
                self.gate_run_step(
                    store,
                    &request,
                    outcome,
                    approvals_refused.as_deref(),
                    held.then_some(computed_digest.as_str()),
                ),
                &mut fault,
            );
            if !outcome.is_allowed() {
                decided_by = crate::run_facts::decided_by::GATE;
            }
        }

        // remember (the memory broker's export): Cedar allowed the call. After the run read text
        // the scan flagged, the person confirms each memory change (MS-R8). It only adds a step;
        // it never allows what Cedar refused. Matched by the catalog entry's adapter id, never by
        // the bare name, so another tool called `remember` is not gated here.
        // A share (ME-R307) takes this gate's place: it asks on its own card in every run. A
        // playbook guard that denies it is asked first, so no card is written for a denied call.
        if outcome.is_allowed() && catalog_entry.entrypoint == REMEMBER_ENTRYPOINT {
            match guard_denial
                .as_ref()
                .filter(|_| share != about_you::Share::No)
            {
                Some(reason) => {
                    decided_by = crate::run_facts::decided_by::PLAYBOOK_GUARD;
                    fault = guard_fault;
                    outcome = DecisionOutcome::Deny {
                        diagnostic_message: reason.clone(),
                        matching_policies: vec![],
                    };
                }
                None => {
                    outcome = decided(
                        match share {
                            about_you::Share::No => self.gate_remember_after_flagged_text(
                                store,
                                &request,
                                &canonical_args_json,
                                &computed_digest,
                                run_id,
                                outcome,
                                held,
                            ),
                            share => self.gate_share(
                                store,
                                &request,
                                share,
                                &canonical_args_json,
                                &computed_digest,
                                outcome,
                                approvals_refused.as_deref(),
                            ),
                        },
                        &mut fault,
                    );
                    if !outcome.is_allowed() {
                        decided_by = crate::run_facts::decided_by::GATE;
                    }
                }
            }
        }

        // A non-idempotent call identical to one whose effect may already have happened asks the
        // person first. It only adds a step; it never allows what Cedar refused.
        if outcome.is_allowed() && self.journals(store, &catalog_entry, &tool_name) {
            outcome = decided(
                self.gate_identical_after_unknown(
                    store,
                    &request,
                    &catalog_entry,
                    &computed_digest,
                    &canonical_args_json,
                    run_id,
                    outcome,
                    approvals_refused.as_deref(),
                    held,
                ),
                &mut fault,
            );
            if !outcome.is_allowed() {
                decided_by = crate::run_facts::decided_by::GATE;
            }
        }

        // Whether the path passed only as an app call's.
        let mut path_by_apps = false;
        if outcome.is_allowed() {
            let limb = self.evaluate_fs_path_limb(
                &tool_name,
                &eval_context,
                &canonical_args_json,
                old_app_call,
            );
            path_by_apps = matches!(limb, Ok(true));
            if let Err(path_diag) = limb {
                let by_limit =
                    path_diag.starts_with(vam_security::app_limit::APP_LIMIT_REASON_PREFIX);
                decided_by = if by_limit {
                    crate::run_facts::decided_by::APP_LIMIT
                } else {
                    crate::run_facts::decided_by::PATH_LIMB
                };
                outcome = DecisionOutcome::Deny {
                    diagnostic_message: path_diag,
                    matching_policies: if by_limit {
                        vec![vam_security::app_limit::APP_LIMIT_POLICY_ID.to_string()]
                    } else {
                        vec![]
                    },
                };
            }
        }

        // todo_write: Cedar (and the WriteFile limb) allowed the call. The host runs the call
        // check on the items before the board may be written (TB-R3 to R5, R9). It only adds a
        // refusal; it never allows what Cedar refused.
        if tool_name == "todo_write" && outcome.is_allowed() {
            if let Some(reason) = self.refuse_bad_todo_write(store, &canonical_args_json) {
                decided_by = crate::run_facts::decided_by::GATE;
                outcome = DecisionOutcome::Deny {
                    diagnostic_message: reason,
                    matching_policies: vec![],
                };
            }
        }

        // Deny-only, after Cedar. A Cedar deny (including the FS limb) is left
        // as-is, so a satisfied guard cannot grant what Cedar refused.
        if !outcome.is_denied() {
            if let Some(reason) = guard_denial.as_ref() {
                decided_by = crate::run_facts::decided_by::PLAYBOOK_GUARD;
                fault = guard_fault;
                outcome = DecisionOutcome::Deny {
                    diagnostic_message: reason.clone(),
                    matching_policies: vec![],
                };
            }
        }

        // page_publish from a linked folder: Cedar, the path rules and every guard allowed the call
        // (or answered `ask`). The host refuses what it must with no card, and otherwise forces
        // its own card whatever the policy or a saved choice says: an `allow` can never skip it.
        // It never allows what an earlier step refused.
        if let Some(publish) = publish {
            if outcome.is_allowed() {
                let gated = publish.and_then(|publish| {
                    self.gate_publish_shared(
                        store,
                        &request,
                        &publish,
                        &bound_run,
                        &canonical_args_json,
                        &computed_digest,
                        outcome.clone(),
                        approvals_refused.as_deref(),
                        publish_yes,
                    )
                });
                outcome = decided(gated, &mut fault);
                if !outcome.is_allowed() {
                    decided_by = crate::run_facts::decided_by::GATE;
                }
            }
        }

        // choose_route: every gate and guard allowed the call. The host check and the record of
        // the pick come last, so a row is kept only for a call that goes through (TR-R9, TR-R11).
        // It only adds a refusal; it never allows what an earlier step refused.
        if tool_name == vam_spec::triage::CHOOSE_ROUTE_TOOL && outcome.is_allowed() {
            if let Err(failure) = self.refuse_or_keep_route(store, &canonical_args_json) {
                decided_by = crate::run_facts::decided_by::GATE;
                outcome = decided(Err(failure), &mut fault);
            }
        }

        // A tool that brings other people's words: every gate and guard allowed the call, so saved
        // choices pause in the run and its chat before the machine is answered (TM-R21). A pause
        // that can't be written stops the call (TM-R22).
        if catalog_entry.brings_outside_words && outcome.is_allowed() {
            if let Err(e) = crate::whose_words::pause_for_outside_words(
                store,
                &self.session_id,
                crate::whose_words::Cause::Others,
            ) {
                decided_by = crate::run_facts::decided_by::HOST_ERROR;
                let why = format!("saved choices could not be paused: {e}");
                outcome = decided(Err(ToolFailure::fault(why)), &mut fault);
            }
        }

        // A call that does not go through leaves no pass behind.
        if step_arguments && !outcome.is_allowed() {
            let _ = store.take_pass(&self.session_id, &tool_name, &computed_digest);
        }

        let decision_str = match &outcome {
            DecisionOutcome::Allow { .. } => "ALLOW",
            DecisionOutcome::Deny { .. } => "DENY",
            DecisionOutcome::Suspend { .. } => "SUSPEND",
        };

        let matching_policies = match &outcome {
            DecisionOutcome::Allow { matching_policies } => matching_policies.clone(),
            DecisionOutcome::Deny {
                matching_policies, ..
            } => matching_policies.clone(),
            DecisionOutcome::Suspend { .. } => vec![],
        };

        let diag = match &outcome {
            DecisionOutcome::Deny {
                diagnostic_message, ..
            } => diagnostic_message.as_str(),
            DecisionOutcome::Suspend {
                diagnostic_message, ..
            } => diagnostic_message.as_str(),
            _ => "",
        };

        let _ = self.audit_ledger.record_decision_with_telemetry(
            &self.session_id,
            &eval_request.principal,
            &eval_request.action,
            &eval_request.resource,
            decision_str,
            matching_policies.clone(),
            diag,
            &canonical_args_json,
            &self.pdp.policy_bundle_digest(),
            if observed_script_digest.is_empty() {
                None
            } else {
                Some(observed_script_digest.clone())
            },
            None,
            None,
            None,
            None,
        );

        if matches!(outcome, DecisionOutcome::Deny { .. }) {
            vam_telemetry::record_security_denied();
            let ocsf_event = vam_telemetry::ocsf::from_cedar_decision(
                run_id,
                &self.session_id,
                &tool_name,
                "DENY",
                &computed_digest,
            );
            tracing::info!(
                target: "vam.telemetry.security",
                class_uid = ocsf_event.class_uid,
                category_uid = ocsf_event.category_uid,
                activity_id = ocsf_event.activity_id,
                "OCSF security lane authorization denial recorded"
            );
            crate::egress::emit_ocsf(&ocsf_event);
        }

        // An app call that was asked or refused: the agent's default had stepped aside, so the
        // denial and the record name what really asked or refused. A gate that refuses, or asks
        // with no org, source or policy behind it, leaves the row as the call was judged.
        let app_blamed = judged_row
            .as_ref()
            .filter(|_| app_row.is_some() && !outcome.is_allowed() && used != Some(Decision::Deny))
            .zip(target_row.as_ref())
            .and_then(|(judged, own)| {
                let by_gate = decided_by == crate::run_facts::decided_by::GATE;
                let by_cedar = decided_by == crate::run_facts::decided_by::CEDAR_RULE;
                let refused = outcome.is_denied() && by_cedar;
                // An ask or a gate under own settings that allow is recorded as for any call.
                let stepped_aside = own.agent_rule != vam_security::ScopeRule::Allow;
                if !refused && !(stepped_aside && (by_gate || by_cedar)) {
                    return None;
                }
                let mut row = judged.clone();
                if outcome.is_denied() && by_gate {
                    return Some(row);
                }
                let policies = if refused { &matching_policies } else { &asking };
                if let Some((scope, rule)) = own.org_or_source_holds() {
                    row.deciding_scope = scope;
                    row.deciding_rule = rule;
                } else if refused || !policies.is_empty() {
                    row.deciding_scope = "policy".to_string();
                    row.deciding_rule = policies.join(",");
                }
                Some(row)
            });
        let blamed_row = app_blamed.as_ref().or(target_row.as_ref());

        // The typed denial, built once from the final outcome: the event and the refusal carry
        // the same one. Evidence and explanation only; it cannot change the outcome.
        // The limit that the refusal adds, if it adds one.
        let mut said = None;
        let denial: Option<vam_spec::v1::Denial> = matches!(outcome, DecisionOutcome::Deny { .. })
            .then(|| {
                let (scope, _) = deciding_of(
                    decided_by,
                    guard_rule.as_deref().or(guard_denial.as_deref()),
                    blamed_row,
                    &outcome,
                );
                let mut d = crate::denials::policy_denial(
                    store,
                    &self.session_id,
                    &self.agent_urn,
                    &tool_name,
                    decided_by,
                    &scope,
                    blamed_row,
                );
                // A denial by an App switch tells the model which switch, in its own words
                // (AS-R27); the App limit keeps the built-in sentence.
                if let DecisionOutcome::Deny {
                    diagnostic_message,
                    matching_policies,
                } = &outcome
                {
                    if matching_policies
                        .iter()
                        .any(|p| p == vam_security::app_limit::APP_SWITCH_POLICY_ID)
                    {
                        d.text = diagnostic_message.clone();
                    }
                }
                // The person chose this, so there is no fix to offer.
                if used == Some(Decision::Deny) {
                    d.text = crate::choice_use::saved_deny_text();
                    d.fix = None;
                }
                // A marked tool refused by own settings, on a call that is no app call: the
                // limit of what it may do without them (FA-R123).
                let by_own_settings = match target_row.as_ref() {
                    Some(row) => {
                        decided_by == crate::run_facts::decided_by::CEDAR_RULE
                            && row.agent_rule == vam_security::ScopeRule::Deny
                            && row.org_rule != vam_security::ScopeRule::Deny
                            && row.source_rule != vam_security::ScopeRule::Deny
                    }
                    // Old format. A policy that permits the tool and not this path gets no
                    // sentence: it would not be true.
                    None => {
                        decided_by == crate::run_facts::decided_by::CEDAR_RULE
                            && outcome.nothing_permits()
                    }
                };
                if let Some(limit) =
                    limit.filter(|_| by_own_settings && used != Some(Decision::Deny))
                {
                    d.text = format!("{} {limit}", d.text);
                    said = Some(limit);
                }
                d
            });
        let denial_event = denial
            .as_ref()
            .and_then(|d| crate::denials::event_denial(store, &self.session_id, run_id, d));
        emit_policy_decided(
            store,
            run_id,
            &tool_name,
            decision_str,
            &computed_digest,
            workspace_path.as_deref(),
            denial_event.as_ref(),
        );
        // FA-R133: a call that only FA5 allowed is recorded as that, never as the agent's rule.
        let by_apps = app_row.filter(|_| {
            outcome.is_allowed()
                && match target_row.as_ref() {
                    Some(own) => own.agent_rule != vam_security::ScopeRule::Allow,
                    None => unnamed || path_by_apps,
                }
        });
        let by_apps = by_apps.map(|row| row.as_app_call());
        let mut recorded = eval_request.clone();
        if by_apps.is_some() && past_old_policy {
            // No earlier approval is why it passed.
            recorded.context.hitl_approved = None;
        }
        self.record_pep_decision(
            store,
            &recorded,
            &catalog_entry,
            by_apps.as_ref().or(blamed_row),
            &outcome,
            decided_by,
            guard_rule.as_deref().or(guard_denial.as_deref()),
            &computed_digest,
            guard_constraint,
            used,
        );
        if tool_name == "load_skill" && decision_str == "ALLOW" {
            if let Some(skill_id) = extract_skill_id(&canonical_args_json) {
                emit_skill_loaded(store, run_id, &skill_id);
            }
        }

        // Decide, persist, act: the call is written `intended` before any token is minted or
        // approval is announced. A journal that cannot be written blocks the call (R1).
        if matches!(outcome, DecisionOutcome::Deny { .. })
            && !run_id.is_empty()
            && !request.call_id.is_empty()
            && self.journals(store, &catalog_entry, &tool_name)
        {
            // A call already journaled `intended` (it parked on a reconnect) and now denied
            // never leaves the host: its row is settled, not left waiting.
            if let Ok(Some(row)) = store.effect_get(run_id, &request.call_id) {
                if row.state == crate::effect_store::EffectState::Intended {
                    let _ = store.effect_mark_failed(run_id, &request.call_id, "denied", None);
                }
            }
        }
        let journal_call_id: Option<String> = if matches!(outcome, DecisionOutcome::Deny { .. })
            || !self.journals(store, &catalog_entry, &tool_name)
        {
            None
        } else {
            let approval = match &outcome {
                DecisionOutcome::Suspend {
                    approval_request_id,
                    ..
                } => Some(approval_request_id.clone()),
                _ => None,
            };
            match crate::effect_path::record_intent(&crate::effect_path::IntentFacts {
                store,
                secret: self.effect_secret(),
                session_id: &self.session_id,
                run_id,
                tool: &tool_name,
                adapter_id: &catalog_entry.entrypoint,
                side_effect: catalog_entry.side_effect,
                call_id: &request.call_id,
                args_digest: &computed_digest,
                approval_id: approval.as_deref(),
            }) {
                Ok(id) => id,
                Err(reason) => {
                    tracing::error!(run_id, tool = %tool_name, "effect journal: intended not recorded: {reason}");
                    return denied_intent(crate::effect_path::unavailable_status());
                }
            }
        };

        match outcome {
            DecisionOutcome::Allow { .. } => {
                // The board is written only here: Cedar allowed the call, every gate and guard
                // passed, and the call check passed (TB-R8, R9).
                if tool_name == "todo_write" {
                    self.mirror_todo_write(store, &canonical_args_json);
                }
                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);

                let lease_id = request
                    .lease
                    .as_ref()
                    .and_then(|l| l.lease_id.as_ref())
                    .map(|id| id.urn.clone())
                    .unwrap_or_default();

                let gen = request
                    .lease
                    .as_ref()
                    .map(|l| l.lifecycle_generation as u64)
                    .unwrap_or(1);

                use std::sync::atomic::{AtomicU64, Ordering};
                static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);
                let nonce = format!(
                    "{}-{}",
                    now_secs,
                    TOKEN_COUNTER.fetch_add(1, Ordering::SeqCst)
                );

                // Derive policy resource envelope tier (S2 Phase C).
                // MCP calls do not use this tier's max_wall_time_ms. Their
                // wall time comes from the connection's timeout_ms.
                let tier = if matching_policies
                    .iter()
                    .any(|p| p.contains("heavy") || p.contains("@resource_tier(\"heavy\")"))
                    || catalog_entry.side_effect == 3
                {
                    "heavy"
                } else if matching_policies
                    .iter()
                    .any(|p| p.contains("light") || p.contains("@resource_tier(\"light\")"))
                    || catalog_entry.side_effect == 0
                {
                    "light"
                } else {
                    "standard"
                };

                let resource_envelope = match tier {
                    "heavy" => vam_spec::v1::ResourceEnvelope {
                        max_wall_time_ms: 60_000,
                        max_cpu_time_ms: 30_000,
                        max_memory_bytes: 2 * 1024 * 1024 * 1024, // 2 GiB
                        max_procs: 128,
                        max_open_files: 512,
                        max_file_size_bytes: 500 * 1024 * 1024, // 500 MiB
                        max_egress_bytes: 100 * 1024 * 1024,
                        max_output_bytes: 5 * 1024 * 1024,
                    },
                    "light" => vam_spec::v1::ResourceEnvelope {
                        max_wall_time_ms: 10_000,
                        max_cpu_time_ms: 2_000,
                        max_memory_bytes: 256 * 1024 * 1024, // 256 MiB
                        max_procs: 16,
                        max_open_files: 64,
                        max_file_size_bytes: 10 * 1024 * 1024, // 10 MiB
                        max_egress_bytes: 5 * 1024 * 1024,
                        max_output_bytes: 1024 * 1024,
                    },
                    _ => vam_spec::v1::ResourceEnvelope {
                        max_wall_time_ms: 30_000,
                        max_cpu_time_ms: 10_000,
                        max_memory_bytes: 1024 * 1024 * 1024, // 1 GiB
                        max_procs: 64,
                        max_open_files: 256,
                        max_file_size_bytes: 100 * 1024 * 1024, // 100 MiB
                        max_egress_bytes: 50 * 1024 * 1024,
                        max_output_bytes: 2 * 1024 * 1024,
                    },
                };

                let claims = CapabilityClaims {
                    session_id: self.session_id.clone(),
                    lease_id,
                    lifecycle_generation: gen,
                    tool_name,
                    arguments_digest: computed_digest,
                    script_digest: observed_script_digest,
                    call_id: journal_call_id.unwrap_or_else(|| request.call_id.clone()),
                    resource_envelope: Some(resource_envelope),
                    expires_at: now_secs + 30,
                    nonce,
                };

                let token_envelope = match (self.mint)(&self.approval_signer, &claims) {
                    Ok(token) => Some(token),
                    Err(e) => {
                        let why = format!("the capability token could not be made: {e}");
                        return denied_intent(tool_failure::check_fault(&claims.tool_name, &why));
                    }
                };

                ToolIntentResponse {
                    disposition: Disposition::Authorized as i32,
                    approval_request_id: None,
                    error: None,
                    capability_token: token_envelope,
                    resource_envelope: Some(resource_envelope),
                    replayed: None,
                }
            }
            DecisionOutcome::Suspend {
                approval_request_id,
                diagnostic_message,
            } => {
                ToolIntentResponse {
                    disposition: Disposition::Suspended as i32,
                    approval_request_id: Some(ResourceId {
                        urn: approval_request_id,
                    }),
                    error: Some(ErrorStatus {
                        code: 9, // FAILED_PRECONDITION / SUSPENDED
                        message: diagnostic_message,
                        details: vec![],
                        retryable: true,
                    }),
                    capability_token: None,
                    resource_envelope: None,
                    replayed: None,
                }
            }
            DecisionOutcome::Deny {
                diagnostic_message, ..
            } if fault => denied_intent(tool_failure::check_fault(&tool_name, &diagnostic_message)),
            DecisionOutcome::Deny {
                diagnostic_message, ..
            } => {
                // The model reads this message and never the denial's text, so the limit
                // goes in both (FA-R123).
                let diagnostic_message = match said {
                    Some(limit) => {
                        format!("{}. {limit}", diagnostic_message.trim_end_matches('.'))
                    }
                    None => diagnostic_message,
                };
                ToolIntentResponse {
                    disposition: Disposition::Denied as i32,
                    approval_request_id: None,
                    error: Some(ErrorStatus {
                        code: 7, // PERMISSION_DENIED
                        message: diagnostic_message,
                        details: denial.iter().map(crate::denials::pack_any).collect(),
                        retryable: false,
                    }),
                    capability_token: None,
                    resource_envelope: None,
                    replayed: None,
                }
            }
        }
    }

    /// Parks a call to an MCP connection that needs signing in again (E10 Phase 4, AR-4.9).
    ///
    /// Nothing is sent: the call is journaled `intended` with the park's approval id, the run
    /// waits PAUSED (`waiting_for: reauth`) and `connection.needs_reauth` is emitted. A reconnect
    /// resolves the park without a grant (`RECONNECTED`), and the call is then decided like any
    /// other. This runs before the policy decision, so the park never reveals or changes it.
    fn park_for_reauth(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        catalog_entry: &crate::session::ToolCatalogEntry,
        args_digest: &str,
        args_json: &serde_json::Value,
        run_id: &str,
    ) -> Option<ToolIntentResponse> {
        if run_id.is_empty() || catalog_entry.command != "host" {
            return None;
        }
        let (connection_id, _) =
            vam_spec::validation::parse_mcp_adapter_id(&catalog_entry.entrypoint)?;
        let owner = store.session_secret_principal(&self.session_id).ok()?;
        let conn =
            crate::mcp_registry::visible_mcp_connection(store, &owner, &connection_id).ok()?;
        if conn.auth_mode != crate::mcp_registry::McpAuthMode::Oauth
            || !crate::host_tools::mcp_connection_needs_reauth(&conn)
        {
            return None;
        }
        self.suspend_for_reauth(
            store,
            request,
            catalog_entry,
            args_digest,
            args_json,
            run_id,
            format!("Reconnect {connection_id} to continue"),
            crate::hitl::reauth_key(conn.scope, &conn.owner_user_id, &conn.connection_id),
            &connection_id,
        )
    }

    /// Parks the call until the connection named by `locked_reason` (a `reauth:` key) is
    /// connected again. Nothing is sent: the call is journaled `intended` with the park's
    /// approval id and the run waits PAUSED. Shared by MCP connections and connector connections.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn suspend_for_reauth(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        catalog_entry: &crate::session::ToolCatalogEntry,
        args_digest: &str,
        args_json: &serde_json::Value,
        run_id: &str,
        message: String,
        locked_reason: String,
        connection_id: &str,
    ) -> Option<ToolIntentResponse> {
        let key = lease_attempt_key(request.lease.as_ref())?;
        let approval = crate::hitl::StartPlaybookApproval {
            amendable_schema: serde_json::json!({
                "type": "object", "properties": {}, "additionalProperties": false
            }),
            message: message.clone(),
            locked_reason: Some(locked_reason),
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        if let Err(e) = store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            &request.tool_name,
            &args_json.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            let why = format!("failed to register the reconnect wait: {e}");
            return Some(denied_intent(tool_failure::check_fault(
                &request.tool_name,
                &why,
            )));
        }
        // Decide, persist, act: the call is `intended` before the wait is announced (R1).
        if let Err(reason) = crate::effect_path::record_intent(&crate::effect_path::IntentFacts {
            store,
            secret: self.effect_secret(),
            session_id: &self.session_id,
            run_id,
            tool: &request.tool_name,
            adapter_id: &catalog_entry.entrypoint,
            side_effect: catalog_entry.side_effect,
            call_id: &request.call_id,
            args_digest,
            approval_id: Some(&request_id),
        }) {
            tracing::error!(run_id, "effect journal: intended not recorded: {reason}");
            return Some(denied_intent(crate::effect_path::unavailable_status()));
        }
        crate::events::append_run_event(
            store,
            run_id,
            crate::events::TYPE_CONNECTION_NEEDS_REAUTH,
            &serde_json::json!({ "connectionId": connection_id }),
        );
        Some(ToolIntentResponse {
            disposition: Disposition::Suspended as i32,
            approval_request_id: Some(ResourceId { urn: request_id }),
            error: Some(ErrorStatus {
                code: 9,
                message,
                details: vec![],
                retryable: true,
            }),
            capability_token: None,
            resource_envelope: None,
            replayed: None,
        })
    }

    /// A non-idempotent call identical (same tool and arguments digest) to a row of this run that
    /// is still `unknown`, checked or not, or was confirmed only by a verify read, asks the
    /// person before it is sent: the effect may already have happened ("never twice" wins over
    /// convenience). Runs after Cedar allowed the call; it never allows what Cedar refused. An
    /// approval is a grant for these exact arguments, as for any other ask.
    #[allow(clippy::too_many_arguments)]
    fn gate_identical_after_unknown(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        catalog_entry: &crate::session::ToolCatalogEntry,
        args_digest: &str,
        args_json: &serde_json::Value,
        run_id: &str,
        allowed: DecisionOutcome,
        refuse_park: Option<&str>,
        held: bool,
    ) -> Gated {
        if run_id.is_empty() {
            return Ok(allowed);
        }
        let class = crate::effect_path::class_for(
            store,
            &self.session_id,
            &catalog_entry.tool_name,
            &catalog_entry.entrypoint,
            catalog_entry.side_effect,
        );
        if class != crate::effect_class::EffectClass::NonIdempotent {
            return Ok(allowed);
        }
        let tool = request.tool_name.as_str();
        let Ok(Some(_maybe_done)) =
            store.effect_find_maybe_done(run_id, tool, args_digest, &request.call_id)
        else {
            return Ok(allowed);
        };
        if held || self.store_has_grant(store, tool, args_digest) {
            crate::effect_reconcile::emit_person_allowed(store, run_id, &request.call_id, tool);
            return Ok(allowed);
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let message = crate::effect_path::ask_again_message(tool);
        let approval = crate::hitl::StartPlaybookApproval {
            amendable_schema: crate::hitl::default_amendable_schema(args_json),
            message,
            locked_reason: Some(
                "an identical call that may already have taken effect is confirmed each time"
                    .to_string(),
            ),
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        // An App that denies approvals never parks a call for a person (AS-R28).
        if let Some(text) = refuse_park {
            return Ok(DecisionOutcome::Deny {
                diagnostic_message: text.to_string(),
                matching_policies: vec![vam_security::app_limit::APP_SWITCH_POLICY_ID.to_string()],
            });
        }
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            tool,
            &args_json.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => Ok(DecisionOutcome::Suspend {
                approval_request_id: request_id,
                diagnostic_message: format!(
                    "{tool} may already have taken effect; an identical call needs the user's confirmation"
                ),
            }),
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// A `remember` call (save, forget, pin or unpin) after the run read text the security scan
    /// flagged asks the person before it runs (MS-R8): the sticky mark is
    /// `host_tools::run_untrusted_seen`. Fails toward asking: an unreadable mark (a storage error
    /// reads as seen there) and an empty run id (which reads as not seen there) both ask (MS-R18).
    /// Runs only after Cedar allowed the call, so a Cedar `ask` has already parked it on its own
    /// card (one card, MS-R19); the card's Allow mints the grant for this tool and digest, which
    /// this gate reads, so the resumed call runs once. A grant for these exact arguments skips the
    /// ask; a clean run never reaches the card (MS-R20). Never allows what Cedar refused.
    #[allow(clippy::too_many_arguments)]
    fn gate_remember_after_flagged_text(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        args_json: &serde_json::Value,
        args_digest: &str,
        run_id: &str,
        allowed: DecisionOutcome,
        held: bool,
    ) -> Gated {
        let flagged = run_id.is_empty() || crate::host_tools::run_untrusted_seen(store, run_id);
        if !flagged {
            return Ok(allowed);
        }
        let tool = request.tool_name.as_str();
        if held || self.store_has_grant(store, tool, args_digest) {
            return Ok(allowed);
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            amendable_schema: crate::hitl::default_amendable_schema(args_json),
            message: format!(
                "{tool} changes what is remembered, and this run read web or tool text the \
                 security scan flagged. Allow this memory change?"
            ),
            locked_reason: Some(REMEMBER_LOCKED_REASON.to_string()),
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            tool,
            &args_json.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => Ok(DecisionOutcome::Suspend {
                approval_request_id: request_id,
                diagnostic_message: format!(
                    "{tool} after flagged text needs the user's confirmation"
                ),
            }),
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// Decide a `start_playbook` call after Cedar allowed it: refuse (with a
    /// message the model can act on), ask a person, or let it run.
    #[allow(clippy::too_many_arguments)]
    fn gate_start_playbook(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        args_json: &serde_json::Value,
        args_digest: &str,
        allowed: DecisionOutcome,
        refuse_park: Option<&str>,
        held: bool,
    ) -> Gated {
        let run_id = request
            .lease
            .as_ref()
            .and_then(|l| l.run_id.as_ref())
            .map(|r| r.urn.as_str())
            .unwrap_or("");
        let args = request.arguments.clone().unwrap_or_default();
        let plan = crate::playbook_activation::plan_start_playbook(
            store,
            &self.session_id,
            run_id,
            &args,
        )?;
        if !plan.ask
            || held
            || self.store_has_grant(
                store,
                crate::playbook_activation::START_PLAYBOOK_TOOL,
                args_digest,
            )
        {
            return Ok(allowed);
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            amendable_schema: crate::hitl::start_playbook_amendable_schema(
                &plan.urn,
                &plan.name,
                &plan.when,
                &plan.version,
                plan.has_inputs,
                &plan.input_schema,
            ),
            message: crate::hitl::render_start_playbook_message(&plan.name, &plan.when),
            locked_reason: None,
        };
        // The approval shows the validated inputs, in a stable `{urn, inputs}` shape.
        let requested = serde_json::json!({
            "urn": plan.urn,
            "inputs": crate::playbook_activation::struct_to_json(&plan.inputs),
        });
        let _ = args_json;
        // Digest of the normalized arguments, so approving without an edit
        // resumes with arguments that match the stored grant.
        let normalized_digest = crate::playbook_activation::json_to_struct(&requested)
            .and_then(|s| vam_spec::canonical_args_digest(Some(&s)).ok())
            .unwrap_or_else(|| args_digest.to_string());
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        // An App that denies approvals never parks a call for a person (AS-R28).
        if let Some(text) = refuse_park {
            return Ok(DecisionOutcome::Deny {
                diagnostic_message: text.to_string(),
                matching_policies: vec![vam_security::app_limit::APP_SWITCH_POLICY_ID.to_string()],
            });
        }
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            crate::playbook_activation::START_PLAYBOOK_TOOL,
            &requested.to_string(),
            &normalized_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => Ok(DecisionOutcome::Suspend {
                approval_request_id: request_id,
                diagnostic_message: format!(
                    "Starting playbook '{}' needs the user's confirmation",
                    plan.name
                ),
            }),
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// The call check of `todo_write` on the host side (TB-R3 to R5): the same check the guest
    /// runs, plus the 50-step cap against the stored board. `Some(message)` refuses the call.
    fn refuse_bad_todo_write(
        &self,
        store: &SqliteWorkflowStore,
        args: &serde_json::Value,
    ) -> Option<String> {
        let steps = match vam_spec::call_check::check_todo_items(args) {
            Ok(steps) => steps,
            Err(e) => return Some(e.message().to_string()),
        };
        let scope = crate::task_board::scope_for_session(store, &self.session_id)?;
        crate::task_board::check_board_cap(store, &scope, &steps)
            .err()
            .map(|e| e.message().to_string())
    }

    /// The host check of `choose_route` and the record of an allowed pick (TR-R9 to R13). The
    /// guest has already checked the same things; this is the backstop behind it.
    ///
    /// `Err` stops the call: the run's `loop.triage` is off, the route is not one of
    /// the six, `why` is missing or over 160 characters, or the run already has 5 rows. Otherwise
    /// the pick is kept as one `run_routes` row (route and counts only, never the why), and the
    /// count for the cap and the insert are one transaction, so parallel picks stop at five.
    /// A row that cannot be written is logged and the call is allowed, as `mirror_todo_write`
    /// does: the receipt then shows fewer picks.
    fn refuse_or_keep_route(
        &self,
        store: &SqliteWorkflowStore,
        args: &serde_json::Value,
    ) -> Result<(), ToolFailure> {
        let run_id = store
            .find_run_id_for_session(&self.session_id)
            .map_err(ToolFailure::fault)?;
        let harness = match &run_id {
            Some(run_id) => crate::tool_failure::run_harness(store, run_id)?,
            None => None,
        };
        let on = harness.is_some_and(|h| h.loop_.triage);
        if !on {
            return Err(format!(
                "{} is not enabled for this run (the harness switch {} is off).",
                vam_spec::triage::CHOOSE_ROUTE_TOOL,
                vam_spec::triage::TRIAGE_SWITCH
            )
            .into());
        }
        // The closed list of six; the run's own narrower list is the guest's check.
        if let Err(message) = vam_spec::triage::check_pick(args, &vam_spec::triage::ROUTES, 0) {
            return Err(message.into());
        }
        let route = args.get("route").and_then(|r| r.as_str()).unwrap_or("");
        let Some(run_id) = run_id else {
            return Ok(());
        };
        match store.record_run_route(&run_id, route) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(vam_spec::triage::cap_error().into()),
            Err(e) => {
                tracing::warn!(session = %self.session_id, "route not recorded: {e:?}");
                Ok(())
            }
        }
    }

    /// Mirrors an allowed `todo_write` onto the thread's task board (TB-R8, R10, R11). A failure
    /// is logged and never blocks the call: the board is "what the agent says", the next call
    /// merges again, and the guest's own file is untouched.
    fn mirror_todo_write(&self, store: &SqliteWorkflowStore, args: &serde_json::Value) {
        let Ok(steps) = vam_spec::call_check::check_todo_items(args) else {
            return;
        };
        let Some(scope) = crate::task_board::scope_for_session(store, &self.session_id) else {
            return;
        };
        if let Err(e) = crate::task_board::apply_todo_write(store, &scope, &steps) {
            tracing::warn!(session = %self.session_id, "task board not written: {e:?}");
        }
    }

    /// Decide an `ask_user` call after Cedar allowed it: refuse (with a message
    /// the model can act on) or park it as a question approval.
    fn gate_ask_user(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        args_digest: &str,
        _allowed: DecisionOutcome,
    ) -> Gated {
        let run_id = request
            .lease
            .as_ref()
            .and_then(|l| l.run_id.as_ref())
            .map(|r| r.urn.as_str())
            .unwrap_or("");
        let args = request.arguments.clone().unwrap_or_default();
        let (jig, data) = crate::outbox::plan_ask_user(store, run_id, &args)?;
        if let Some(message) = crate::question_skips::refusal(store, run_id, &data) {
            return Err(message.into());
        }
        let Some(approval) = crate::hitl::question_approval(&jig, &data) else {
            return Err(ToolFailure::Refused(format!(
                "ask_user cannot ask with '{jig}'"
            )));
        };
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let requested = serde_json::json!({ "jig": jig, "data": data });
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            vam_spec::outbox::ASK_USER_TOOL,
            &requested.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => Ok(DecisionOutcome::Suspend {
                approval_request_id: request_id,
                diagnostic_message: "The agent is waiting for the user's answer".to_string(),
            }),
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// Decide an `ask_person` call after Cedar allowed it (or answered `ask`).
    ///
    /// 1. Every refusal (`ask_person::check`) denies with its typed text and shows no card.
    /// 2. A duplicate of a request already sent passes with no card: the host tool answers the
    ///    first request and stores nothing.
    /// 3. A one-time grant for this exact args digest (the call resumed after Allow) allows. The
    ///    gate spends it on sight (allow or deny), and the host tool runs the checks again.
    /// 4. Otherwise the call parks on the host's own card: "To {label} (@{username})" and the
    ///    exact text, no "always" choice, nothing to amend, whatever the policy says.
    ///
    /// Nothing is stored here. A gate never allows what Cedar refused: it runs only on an
    /// allowed outcome.
    fn gate_ask_person(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        args_digest: &str,
        allowed: DecisionOutcome,
        held: bool,
    ) -> Gated {
        let run_id = request
            .lease
            .as_ref()
            .and_then(|l| l.run_id.as_ref())
            .map(|r| r.urn.as_str())
            .unwrap_or("");
        let args = request.arguments.clone().unwrap_or_default();
        // The one-time approval is spent the moment the gate looks at it, whatever the gate
        // then decides: an allow uses it up, and a denial (a check that fails on resume, a
        // guest that dies before executing) leaves nothing behind for a later identical call
        // to ride on.
        // `held`: the one-call pass of an ask-every-time tool, which the caller has taken.
        let granted = held || self.store_has_grant(store, crate::ask_person::TOOL, args_digest);
        if granted {
            store.delete_hitl_grant(&self.session_id, crate::ask_person::TOOL, args_digest);
        }
        let checked = crate::ask_person::check(store, run_id, &args)?;
        if checked.duplicate.is_some() || granted {
            return Ok(allowed);
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            // No field can be edited on this card: the person approves exactly this text.
            amendable_schema: serde_json::json!({}),
            message: crate::ask_person::approval_message(&checked.recipient, &checked.message),
            locked_reason: Some(crate::ask_person::LOCKED_REASON.to_string()),
        };
        let mut requested = serde_json::json!({
            "toUserId": checked.recipient.user_id,
            "message": checked.message,
        });
        // The optional `step` (TB-R25) is part of the call the person approves: the resumed call
        // is made from these requested args, so leaving it out would change the args digest and
        // park the run on a second approval card.
        if let Some(step) = args.fields.get("step").and_then(|v| match &v.kind {
            Some(prost_types::value::Kind::StringValue(text)) => Some(text.clone()),
            _ => None,
        }) {
            requested["step"] = serde_json::Value::String(step);
        }
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            crate::ask_person::TOOL,
            &requested.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => Ok(DecisionOutcome::Suspend {
                approval_request_id: request_id,
                diagnostic_message: format!(
                    "Asking {} needs the person's approval of the exact text",
                    checked.recipient.label
                ),
            }),
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// Decide a `background_start` call after Cedar allowed it (or answered `ask`), on the model
    /// of [`Self::gate_ask_person`].
    ///
    /// 1. Every refusal (`background::check`: `background_invalid`, `background_not_here`,
    ///    `background_limit`) denies with its typed text and shows no card (BG-R2 to R4).
    /// 2. A one-time grant for this exact args digest (the call resumed after Allow) allows. The
    ///    gate spends it on sight (allow or deny), and the host tool runs the checks again.
    /// 3. Otherwise the call parks on the host's own card: the title, the first 300 characters
    ///    of the brief and the line that files land only after review, with no "always" choice
    ///    and nothing to amend, whatever the policy says (BG-R5).
    ///
    /// Nothing is stored here. A gate never allows what Cedar refused: it runs only on an
    /// allowed outcome.
    fn gate_background_start(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        canonical_args: &serde_json::Value,
        args_digest: &str,
        allowed: DecisionOutcome,
        held: bool,
    ) -> Gated {
        let run_id = request
            .lease
            .as_ref()
            .and_then(|l| l.run_id.as_ref())
            .map(|r| r.urn.as_str())
            .unwrap_or("");
        let args = request.arguments.clone().unwrap_or_default();
        // The one-time approval is spent the moment the gate looks at it, whatever the gate
        // then decides.
        // `held`: the one-call pass of an ask-every-time tool, which the caller has taken.
        let granted = held || self.store_has_grant(store, crate::background::TOOL, args_digest);
        if granted {
            store.delete_hitl_grant(&self.session_id, crate::background::TOOL, args_digest);
        }
        let checked = crate::background::check(store, run_id, &args)?;
        if granted {
            return Ok(allowed);
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            // No field can be edited on this card: the person approves exactly this start.
            amendable_schema: serde_json::json!({}),
            message: crate::background::approval_message(&checked.title, &checked.message),
            locked_reason: Some(crate::background::LOCKED_REASON.to_string()),
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            crate::background::TOOL,
            // The resumed call is made from these args, so they are the call's own.
            &canonical_args.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => Ok(DecisionOutcome::Suspend {
                approval_request_id: request_id,
                diagnostic_message: format!(
                    "Starting the background job \"{}\" needs the person's approval",
                    checked.title
                ),
            }),
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// Uses up the person's yes to this exact `use_app` call. Whether there was one.
    fn spend_use_app_grant(&self, store: &SqliteWorkflowStore, args_digest: &str) -> bool {
        self.spend_grant(store, crate::use_app::TOOL, args_digest)
    }

    /// Whether `tool` has a one-time yes for these arguments, which is used up now.
    fn spend_grant(&self, store: &SqliteWorkflowStore, tool: &str, args_digest: &str) -> bool {
        let granted = self.store_has_grant(store, tool, args_digest);
        if granted {
            store.delete_hitl_grant(&self.session_id, tool, args_digest);
        }
        granted
    }

    /// Decide a `page_publish` to a shared app after Cedar allowed it (or answered `ask`).
    /// [`crate::page_publish::card::decide`] checks it; a call that must ask parks on the host's
    /// own card, with no "always" and nothing to amend. What the person said yes to is kept for
    /// the publish that follows.
    #[allow(clippy::too_many_arguments)]
    fn gate_publish_shared(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        publish: &crate::page_publish::card::Linked,
        run_id: &str,
        canonical_args: &serde_json::Value,
        args_digest: &str,
        allowed: DecisionOutcome,
        refuse_park: Option<&str>,
        said_yes: bool,
    ) -> Gated {
        use crate::page_publish::card::{self, Next};
        let next = card::decide(
            store,
            publish,
            &self.session_id,
            run_id,
            args_digest,
            said_yes,
        )?;
        let (message, locked_reason, plan) = match next {
            Next::Go(plan) => {
                store
                    .publish_cleared
                    .keep(&self.session_id, &request.call_id, plan);
                return Ok(allowed);
            }
            Next::Ask {
                message,
                locked_reason,
                plan,
            } => (message, locked_reason, plan),
        };
        // An App that denies approvals never parks a call for a person (AS-R28).
        if let Some(text) = refuse_park {
            return Err(ToolFailure::refused(text));
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            // Nothing can be edited: the person approves exactly this call.
            amendable_schema: serde_json::json!({}),
            message,
            locked_reason: Some(locked_reason.to_string()),
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        store
            .register_hitl_suspend_custom(
                &key,
                &self.session_id,
                &ResourceId {
                    urn: request_id.clone(),
                },
                crate::page_publish::TOOL,
                // The resumed call is made from these args, so they are the call's own.
                &canonical_args.to_string(),
                args_digest,
                Some(unix_timestamp().saturating_add(timeout_secs)),
                Some(&approval),
            )
            .map_err(|e| ToolFailure::fault(format!("failed to register HITL suspend: {e}")))?;
        card::keep_plan(store, &request_id, &plan);
        Ok(DecisionOutcome::Suspend {
            approval_request_id: request_id,
            diagnostic_message: "Publishing a shared app needs the person's approval".to_string(),
        })
    }

    /// Decide a `use_app` call after Cedar allowed it (or answered `ask`).
    ///
    /// 1. [`crate::use_app::plan`] looks for the press this call already made, then checks the
    ///    call against the published version. A fault or a repeat goes on with no card: the tool
    ///    answers with the fault, or with the first answer (UA-R24, UA-R33).
    /// 2. `said_yes`: the person allowed this exact call, and that yes is spent already. It counts
    ///    only for the version it was given to (UA-R27, UA-R29); for another one even a free button
    ///    asks.
    /// 3. A call that must ask parks on the host's own card, with no "always" and nothing to amend.
    ///
    /// What was checked is kept for the call that follows: the tool presses nothing else.
    #[allow(clippy::too_many_arguments)]
    fn gate_use_app(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        run_id: &str,
        canonical_args: &serde_json::Value,
        args_digest: &str,
        rule_asks: bool,
        allowed: DecisionOutcome,
        refuse_park: Option<&str>,
        said_yes: bool,
    ) -> Gated {
        let Some(place) = crate::use_app::place(store, run_id) else {
            return Err(ToolFailure::refused(crate::use_app::not_here()));
        };
        let args = request.arguments.clone().unwrap_or_default();
        let plan = crate::use_app::plan(store, &place, &request.call_id, &args, rule_asks, || {
            crate::whose_words::check_session(store, &self.session_id)
        });
        let card = match (&plan.card, said_yes) {
            (card, false) => card.clone(),
            (_, true) if crate::use_app::yes_stands(store, run_id, args_digest, &plan) => None,
            // The yes was for another version or app, so even a free button asks (UA-R29).
            (card, true) => card
                .clone()
                .or_else(|| crate::use_app::card::Card::not_the_one_asked(&plan.cleared)),
        };
        let Some(card) = card else {
            store.use_app.keep(
                &self.session_id,
                &request.call_id,
                args_digest,
                plan.cleared,
            );
            return Ok(allowed);
        };
        // An App that denies approvals never parks a call for a person (AS-R28).
        if let Some(text) = refuse_park {
            return Err(ToolFailure::refused(text));
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            // Nothing can be edited: the person approves exactly this call.
            amendable_schema: serde_json::json!({}),
            message: card.message.clone(),
            locked_reason: Some(card.locked_reason.to_string()),
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            crate::use_app::TOOL,
            // The resumed call is made from these args, so they are the call's own.
            &canonical_args.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => {
                crate::use_app::shared::keep_card_app(store, &request_id, &plan.cleared);
                Ok(DecisionOutcome::Suspend {
                    approval_request_id: request_id,
                    diagnostic_message: "Using the app needs the person's approval".to_string(),
                })
            }
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// Decide a `request_reply` or `request_decline` call after Cedar allowed it (or answered
    /// `ask`), on the model of [`Self::gate_ask_person`].
    ///
    /// 1. Every refusal (`request_reply::check`) denies with its typed text and shows no card.
    ///    The checks run before the grant lookup, so a per-digest grant never lets a closed
    ///    request through.
    /// 2. A replay (this run already ended this request with this exact text or reason) passes
    ///    with no card: the host tool answers what it answered and stores nothing.
    /// 3. A one-time grant for this exact args digest (the call resumed after Allow) allows. The
    ///    gate spends it on sight (allow or deny), and the host tool runs the checks again.
    /// 4. Otherwise the call parks on the host's own card: "Reply to {label} (@{username})" and
    ///    the exact text, or "Decline the request from {label} (@{username})" and the reason,
    ///    with no "always" choice and nothing to amend, whatever the policy says.
    ///
    /// Nothing is stored here. Deny stores nothing and the request stays `open`.
    fn gate_reply_tools(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        tool: crate::request_reply::Tool,
        args_digest: &str,
        allowed: DecisionOutcome,
        held: bool,
    ) -> Gated {
        let run_id = request
            .lease
            .as_ref()
            .and_then(|l| l.run_id.as_ref())
            .map(|r| r.urn.as_str())
            .unwrap_or("");
        let args = request.arguments.clone().unwrap_or_default();
        // Spent the moment the gate looks at it, whatever it then decides: an allow uses it up,
        // and a denial leaves nothing behind for a later identical call to ride on.
        // `held`: the one-call pass of an ask-every-time tool, which the caller has taken.
        let granted = held || self.store_has_grant(store, tool.name(), args_digest);
        if granted {
            store.delete_hitl_grant(&self.session_id, tool.name(), args_digest);
        }
        let checked = crate::request_reply::check(store, run_id, tool, &args)?;
        if checked.replay || granted {
            return Ok(allowed);
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            // No field can be edited on this card: the person approves exactly this text.
            amendable_schema: serde_json::json!({}),
            message: crate::request_reply::approval_message(
                tool,
                &checked.asker,
                checked.body.as_deref(),
            ),
            locked_reason: Some(crate::request_reply::LOCKED_REASON.to_string()),
        };
        let requested = match tool {
            crate::request_reply::Tool::Reply => serde_json::json!({ "text": checked.body }),
            crate::request_reply::Tool::Decline => serde_json::json!({ "reason": checked.body }),
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            tool.name(),
            &requested.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => Ok(DecisionOutcome::Suspend {
                approval_request_id: request_id,
                diagnostic_message: format!(
                    "Answering {} needs the person's approval of the exact text",
                    checked.asker.label
                ),
            }),
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// Decide a `propose_change` call after Cedar allowed it: refuse (with a message the model
    /// can act on) or park it as a change-proposal approval.
    fn gate_propose_change(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        args_digest: &str,
        _allowed: DecisionOutcome,
        refuse_park: Option<&str>,
    ) -> Gated {
        let run_id = request
            .lease
            .as_ref()
            .and_then(|l| l.run_id.as_ref())
            .map(|r| r.urn.as_str())
            .unwrap_or("");
        let args = request.arguments.clone().unwrap_or_default();
        let now = unix_timestamp();
        let _one_at_a_time = crate::chores::one_at_a_time();
        let checked = crate::change_proposal::plan(
            store,
            &self.session_id,
            run_id,
            &args,
            now,
            self.permissions_mode,
        )?;
        let planned = checked.planned.clone();
        let Some(approval) = crate::hitl::change_proposal_approval(&planned.card) else {
            return Err(ToolFailure::fault(
                "propose_change could not build its card",
            ));
        };
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let requested = serde_json::json!({
            "jig": "vam.change_proposal",
            "data": planned.card,
            "proposal": {
                "change": planned.change,
                "target": planned.target,
                "reason": planned.reason,
            },
        });
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        // An App that denies approvals never parks a call for a person (AS-R28).
        if let Some(text) = refuse_park {
            return Ok(DecisionOutcome::Deny {
                diagnostic_message: text.to_string(),
                matching_policies: vec![vam_security::app_limit::APP_SWITCH_POLICY_ID.to_string()],
            });
        }
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            vam_spec::outbox::PROPOSE_CHANGE_TOOL,
            &requested.to_string(),
            args_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => {
                // The row follows the park, keyed by the approval. If it cannot be written the
                // park is undone, so no approval waits without its proposal row.
                if let Err(e) = store.insert_change_proposal_for_session(
                    &request_id,
                    run_id,
                    &checked.facts,
                    &checked.agent_urn,
                    &planned,
                    now,
                    &self.session_id,
                ) {
                    if let Err(undo) = store.unregister_hitl_suspend(
                        &key,
                        &ResourceId {
                            urn: request_id.clone(),
                        },
                    ) {
                        tracing::warn!("propose_change park not undone: {undo}");
                    }
                    return Err(ToolFailure::Fault(format!(
                        "failed to record the proposal: {e}"
                    )));
                }
                // A task-only site goes to the org admins, never to the member (GN-R58).
                if planned.scope == crate::change_proposal::SCOPE_TASK {
                    store.raise_change_requested(&request_id);
                }
                Ok(DecisionOutcome::Suspend {
                    approval_request_id: request_id,
                    diagnostic_message: "The agent is waiting for a person to decide its proposal"
                        .to_string(),
                })
            }
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// Provenance rule for templated bound steps (see `playbook_flight`).
    fn gate_run_step(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        allowed: DecisionOutcome,
        refuse_park: Option<&str>,
        held: Option<&str>,
    ) -> Gated {
        // A step that cannot be planned fails at execution with a message for the model.
        let Some(plan) = planned_step(store, &self.session_id, request) else {
            return Ok(allowed);
        };
        // `held` is the digest of the call a pass answers: only a pass for these very arguments
        // answers for them.
        if !plan.ask
            || held == Some(plan.grant_digest.as_str())
            || (self.store_has_grant(
                store,
                crate::playbook_flight::RUN_STEP_TOOL,
                &plan.grant_digest,
            ) && !self.run_step_denied_since(store, None))
        {
            return Ok(allowed);
        }
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            amendable_schema: serde_json::json!({
                "type": "object",
                "properties": { "step_id": { "type": "string", "enum": [plan.step_id] } },
                "required": ["step_id"],
                "x-vam-run-step": {
                    "tool": plan.tool_name,
                    "step_id": plan.step_id,
                    "reason": plan.ask_reason,
                },
            }),
            message: format!(
                "Run '{}' for playbook step '{}' with these arguments? {}\nThe arguments are shown as the host resolved them.",
                plan.tool_name, plan.step_id, plan.ask_reason
            ),
            locked_reason: None,
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        // An App that denies approvals never parks a call for a person (AS-R28).
        if let Some(text) = refuse_park {
            return Ok(DecisionOutcome::Deny {
                diagnostic_message: text.to_string(),
                matching_policies: vec![vam_security::app_limit::APP_SWITCH_POLICY_ID.to_string()],
            });
        }
        match store.register_hitl_suspend_custom(
            &key,
            &self.session_id,
            &ResourceId {
                urn: request_id.clone(),
            },
            crate::playbook_flight::RUN_STEP_TOOL,
            &plan.requested.to_string(),
            &plan.grant_digest,
            Some(expires_at),
            Some(&approval),
        ) {
            Ok(()) => Ok(DecisionOutcome::Suspend {
                approval_request_id: request_id,
                diagnostic_message: format!(
                    "Step '{}' needs the user's approval of its arguments",
                    plan.step_id
                ),
            }),
            Err(e) => Err(ToolFailure::Fault(format!(
                "failed to register HITL suspend: {e}"
            ))),
        }
    }

    /// Whether a saved "Always deny" of `run_step` came after the answer to a bound step's
    /// arguments (`made_over`: the pass's choice, `None` for a session grant).
    pub(crate) fn run_step_denied_since(
        &self,
        store: &SqliteWorkflowStore,
        made_over: Option<&str>,
    ) -> bool {
        match self.target_row_for(store, crate::playbook_flight::RUN_STEP_TOOL) {
            Ok(row) => {
                crate::choice_use::denied_since(store, &self.session_id, row.as_ref(), made_over)
            }
            Err(_) => true,
        }
    }

    /// Whether an earlier approval in this session answers the call. None does for an
    /// ask-every-time tool: only its one-call pass counts.
    pub(crate) fn store_has_grant(
        &self,
        store: &SqliteWorkflowStore,
        tool_name: &str,
        args_digest: &str,
    ) -> bool {
        !crate::choice_use::every_time(store, &self.session_id, tool_name)
            && store.has_hitl_grant(&self.session_id, tool_name, args_digest)
    }

    pub(crate) fn allocate_hitl_request_id(&self) -> String {
        static CARD_IDS: std::sync::OnceLock<CardIds> = std::sync::OnceLock::new();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        CARD_IDS.get_or_init(CardIds::new).next(now)
    }
}

/// The ids of the approval cards one vamd process opens.
struct CardIds {
    /// Random per process: the count starts at 1 again with every start, but the cards of
    /// earlier starts stay in the store, maybe from this same second.
    start: u32,
    count: std::sync::atomic::AtomicU64,
}

impl CardIds {
    fn new() -> Self {
        Self {
            start: rand::random(),
            count: std::sync::atomic::AtomicU64::new(1),
        }
    }

    /// The time and the count stay in front: equal times are ordered by id.
    fn next(&self, now: u64) -> String {
        let count = self.count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        format!(
            "urn:vam:hitl:local.vam.dev/acme/req-{now}-{count}-{:08x}",
            self.start
        )
    }
}

/// The bound step a `run_step` call names, `None` when it cannot be planned.
fn planned_step(
    store: &SqliteWorkflowStore,
    session_id: &str,
    request: &ToolIntentRequest,
) -> Option<crate::playbook_flight::BoundStepPlan> {
    let run_id = request
        .lease
        .as_ref()
        .and_then(|l| l.run_id.as_ref())
        .map(|r| r.urn.as_str())
        .unwrap_or("");
    let step_id = request
        .arguments
        .as_ref()
        .and_then(|args| args.fields.get("step_id"))
        .and_then(|v| match v.kind.as_ref() {
            Some(prost_types::value::Kind::StringValue(text)) => Some(text.as_str()),
            _ => None,
        })
        .unwrap_or_default();
    crate::playbook_flight::plan_bound_step(store, session_id, run_id, step_id).ok()
}

pub(crate) fn lease_attempt_key(
    lease: Option<&ExecutionLease>,
) -> Option<crate::error::AttemptKey> {
    let lease = lease?;
    let run_id = lease.run_id.as_ref()?.urn.clone();
    let attempt_id = lease.attempt_id.as_ref()?.urn.clone();
    if run_id.is_empty() || attempt_id.is_empty() || lease.step_id.is_empty() {
        return None;
    }
    Some(crate::error::AttemptKey {
        run_id,
        step_id: lease.step_id.clone(),
        attempt_id,
    })
}

fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(i64::MAX)
}

/// Step rows and guards for the session's bound run.
///
/// `Ok(None)` when the session has no run, or the run has no playbook. That
/// path leaves `context.playbook` unset and skips guards.
pub(crate) struct PlaybookPepView {
    pub(crate) steps: Vec<PlaybookStepRecord>,
    pub(crate) guards: Vec<PlaybookGuard>,
}

fn load_playbook_pep_view(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<Option<PlaybookPepView>, OrchestratorError> {
    let Some(run_id) = store.find_run_id_for_session(session_id)? else {
        return Ok(None);
    };
    if run_id.is_empty() || store.get_playbook_run(&run_id)?.is_none() {
        return Ok(None);
    }
    let spec = store.get_playbook_spec(&run_id)?;
    let steps = store.list_playbook_steps(&run_id)?;
    Ok(Some(PlaybookPepView {
        steps,
        guards: spec.guards,
    }))
}

/// The `context.playbook` of a call, as the gate gives it to the policy.
pub(crate) fn playbook_attribute(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<Option<serde_json::Value>, OrchestratorError> {
    Ok(load_playbook_pep_view(store, session_id)?.map(|view| playbook_context_json(&view.steps)))
}

fn playbook_context_json(steps: &[PlaybookStepRecord]) -> serde_json::Value {
    serde_json::Value::Array(
        steps
            .iter()
            .map(|step| {
                serde_json::json!({
                    "id": step.step_id,
                    "state": step.state.as_str(),
                    "outcome": step.outcome,
                })
            })
            .collect(),
    )
}

/// First matching guard that denies the call.
///
/// A guard matches when the tool name is listed or the catalog side-effect
/// class is listed. An empty list matches nothing. `allowed_when` is the AND
/// of `after` tokens (bare step id, or `id:outcome`) and is checked first.
/// Each `args_within` entry then requires a supplied tool argument to be a
/// member of the referenced step output. An argument the call does not carry
/// is not a miss. A guard never grants a call.
pub(crate) fn playbook_guard_denial(
    view: &PlaybookPepView,
    tool_name: &str,
    side_effect: i32,
    arguments: &serde_json::Value,
) -> Option<String> {
    for guard in &view.guards {
        if !guard_targets(guard, tool_name, side_effect) {
            continue;
        }
        if let Some(reason) = allowed_when_denial(&view.steps, &guard.allowed_when) {
            return Some(reason);
        }
        if let Some(reason) = args_within_denial(&view.steps, &guard.args_within, arguments) {
            return Some(reason);
        }
    }
    None
}

/// The guard condition that denies the call, as the receipt names it
/// (`allowed_when confirm:go`, `args_within issue_key in steps.x.output`).
/// It walks the guards exactly as [`playbook_guard_denial`] does, so the two
/// agree on which condition failed. No argument value appears in it.
pub(crate) fn playbook_guard_rule(
    view: &PlaybookPepView,
    tool_name: &str,
    side_effect: i32,
    arguments: &serde_json::Value,
) -> Option<String> {
    for guard in &view.guards {
        if !guard_targets(guard, tool_name, side_effect) {
            continue;
        }
        if let Some(token) = guard
            .allowed_when
            .iter()
            .find(|token| precondition_denial(&view.steps, token).is_some())
        {
            return Some(format!("allowed_when {token}"));
        }
        if args_within_denial(&view.steps, &guard.args_within, arguments).is_some() {
            let hit = guard.args_within.iter().find(|c| {
                !c.argument.is_empty()
                    && supplied_argument(arguments, &c.argument)
                        .is_some_and(|v| !argument_within(&view.steps, &c.within, &v))
            });
            if let Some(c) = hit {
                return Some(format!("args_within {} in {}", c.argument, c.within));
            }
        }
    }
    None
}

/// The guard condition a call PASSED, in the form the receipt names it:
/// `args_within <arg> in <ref>` for a supplied constrained argument, else
/// `allowed_when <token>` for a guard that gated the call on a step. `None`
/// when no guard constrained it. Call only when [`playbook_guard_denial`] is
/// `None`. No argument value appears in the result.
pub(crate) fn playbook_guard_constraint(
    view: &PlaybookPepView,
    tool_name: &str,
    side_effect: i32,
    arguments: &serde_json::Value,
) -> Option<String> {
    let mut gated = None;
    for guard in &view.guards {
        if !guard_targets(guard, tool_name, side_effect) {
            continue;
        }
        if let Some(c) = guard
            .args_within
            .iter()
            .find(|c| !c.argument.is_empty() && supplied_argument(arguments, &c.argument).is_some())
        {
            return Some(format!("args_within {} in {}", c.argument, c.within));
        }
        if gated.is_none() {
            gated = guard
                .allowed_when
                .first()
                .map(|token| format!("allowed_when {token}"));
        }
    }
    gated
}

fn guard_targets(guard: &PlaybookGuard, tool_name: &str, side_effect: i32) -> bool {
    guard.tools.iter().any(|name| name == tool_name)
        || guard
            .side_effects
            .iter()
            .copied()
            .any(|class| class == side_effect)
}

fn allowed_when_denial(steps: &[PlaybookStepRecord], tokens: &[String]) -> Option<String> {
    for token in tokens {
        if let Some(reason) = precondition_denial(steps, token) {
            return Some(reason);
        }
    }
    None
}

/// `None` when the token holds. Otherwise a reason naming the step and the
/// required outcome (`completed` for a bare step id).
fn precondition_denial(steps: &[PlaybookStepRecord], token: &str) -> Option<String> {
    let Some((step_id, required)) = split_allowed_when(token) else {
        return Some(format!("blocked until step `{token}` is `completed`"));
    };
    let outcome_label = required.unwrap_or("completed");
    let satisfied = steps
        .iter()
        .find(|step| step.step_id == step_id)
        .is_some_and(|step| {
            step.state == PlaybookStepState::Completed
                && required.is_none_or(|expected| step.outcome == expected)
        });
    if satisfied {
        None
    } else {
        Some(format!(
            "blocked until step `{step_id}` is `{outcome_label}`"
        ))
    }
}

/// Same syntax as playbook `after`: bare step id, or `id:outcome`.
fn split_allowed_when(token: &str) -> Option<(&str, Option<&str>)> {
    if token.is_empty() {
        return None;
    }
    if let Some((step_id, outcome)) = token.split_once(':') {
        if step_id.is_empty() || outcome.is_empty() || outcome.contains(':') {
            return None;
        }
        return Some((step_id, Some(outcome)));
    }
    Some((token, None))
}

/// Deny when a supplied argument is not a member of the gate output path.
///
/// An empty list is the PB-2.2 condition-only guard. A call that omits the
/// named argument is unchanged. A present value must be a member of the value
/// at `within` (`steps.<id>.output…`, including `[*]`). A missing step output,
/// a path that does not resolve, or `[*]` on a non-array is a miss.
fn args_within_denial(
    steps: &[PlaybookStepRecord],
    constraints: &[GuardArgsWithin],
    arguments: &serde_json::Value,
) -> Option<String> {
    for constraint in constraints {
        if constraint.argument.is_empty() {
            continue;
        }
        let Some(candidates) = supplied_argument(arguments, &constraint.argument) else {
            continue;
        };
        if !argument_within(steps, &constraint.within, &candidates) {
            return Some(format!(
                "blocked by guard: argument `{}` is not within `{}`",
                constraint.argument, constraint.within
            ));
        }
    }
    None
}

/// `None` when the call does not carry `argument`. `Some` is every value that
/// must be a member of the gate output, including a `[*]` expansion.
fn supplied_argument(
    arguments: &serde_json::Value,
    argument: &str,
) -> Option<Vec<serde_json::Value>> {
    let path = argument_path(argument);
    match walk_path(arguments, &path) {
        Ok(values) => Some(values),
        Err(PathFault::Missing) => None,
        Err(PathFault::NonArray | PathFault::Malformed) => Some(Vec::new()),
    }
}

fn argument_path(argument: &str) -> String {
    let argument = argument.trim();
    if argument.starts_with('.') || argument.starts_with('[') {
        argument.to_string()
    } else {
        format!(".{argument}")
    }
}

fn argument_within(
    steps: &[PlaybookStepRecord],
    within: &str,
    candidates: &[serde_json::Value],
) -> bool {
    if candidates.is_empty() {
        return false;
    }
    let Some(set) = membership_set(steps, within) else {
        return false;
    };
    candidates
        .iter()
        .all(|candidate| set.iter().any(|member| member == candidate))
}

/// Values the argument must belong to. `[*]` fans out across an array. A
/// single array with no fan-out is that array's elements.
fn membership_set(steps: &[PlaybookStepRecord], within: &str) -> Option<Vec<serde_json::Value>> {
    let (step_id, path) = split_output_ref(within)?;
    let output_json = steps
        .iter()
        .find(|step| step.step_id == step_id)
        .and_then(|step| step.output_json.as_deref())?;
    let output: serde_json::Value = serde_json::from_str(output_json).ok()?;
    let values = walk_path(&output, &path).ok()?;
    if values.len() == 1 {
        if let Some(items) = values[0].as_array() {
            return Some(items.clone());
        }
    }
    Some(values)
}

/// `steps.<id>.output<path>`, optionally wrapped in `{{ }}`.
fn split_output_ref(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    let body = if let Some(inner) = trimmed.strip_prefix("{{") {
        let inner = inner.trim().strip_suffix("}}")?.trim();
        if inner.contains("{{") || inner.contains("}}") {
            return None;
        }
        inner
    } else if trimmed.contains("{{") || trimmed.contains("}}") {
        return None;
    } else {
        trimmed
    };
    let rest = body.strip_prefix("steps.")?;
    let output_at = rest.find(".output")?;
    let id = &rest[..output_at];
    if id.is_empty()
        || !id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return None;
    }
    let path = &rest[output_at + ".output".len()..];
    if path.is_empty() || path.starts_with('.') || path.starts_with('[') {
        Some((id.to_string(), path.to_string()))
    } else {
        None
    }
}

#[derive(Debug)]
enum PathFault {
    Missing,
    NonArray,
    Malformed,
}

/// `.field`, `[n]`, and `[*]` against one JSON value. `[*]` requires an array.
fn walk_path(value: &serde_json::Value, path: &str) -> Result<Vec<serde_json::Value>, PathFault> {
    if path.is_empty() {
        return Ok(vec![value.clone()]);
    }
    if let Some(rest) = path.strip_prefix("[*]") {
        let items = value.as_array().ok_or(PathFault::NonArray)?;
        let mut out = Vec::new();
        for item in items {
            out.extend(walk_path(item, rest)?);
        }
        return Ok(out);
    }
    if let Some(rest) = path.strip_prefix('[') {
        let (digits, after) = rest.split_once(']').ok_or(PathFault::Malformed)?;
        if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
            return Err(PathFault::Malformed);
        }
        let index: usize = digits.parse().map_err(|_| PathFault::Malformed)?;
        let item = value
            .as_array()
            .ok_or(PathFault::NonArray)?
            .get(index)
            .ok_or(PathFault::Missing)?;
        return walk_path(item, after);
    }
    if let Some(rest) = path.strip_prefix('.') {
        let end = rest
            .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
            .unwrap_or(rest.len());
        if end == 0 {
            return Err(PathFault::Malformed);
        }
        let child = value
            .as_object()
            .ok_or(PathFault::Missing)?
            .get(&rest[..end])
            .ok_or(PathFault::Missing)?;
        return walk_path(child, &rest[end..]);
    }
    Err(PathFault::Malformed)
}

#[cfg(test)]
const EXAMPLE_CHAOS_POLICY: &str = include_str!("../../../examples/chaos-assistant/policy.cedar");
#[cfg(test)]
const EXAMPLE_SQLITE_POLICY: &str = include_str!("../../../examples/sqlite-assistant/policy.cedar");
#[cfg(test)]
const EXAMPLE_JIRA_POLICY: &str = include_str!("../../../examples/jira-assistant/policy.cedar");
#[cfg(test)]
const EXAMPLE_BUN_POLICY: &str = include_str!("../../../examples/bun-assistant/policy.cedar");

#[cfg(test)]
mod advertise_tests {
    use super::*;
    use crate::session::{builtin_tool_catalog, ToolCatalogEntry};
    use crate::workflow::SqliteWorkflowStore;
    use prost_types::Struct;
    use std::sync::Arc;
    use vam_inference::SessionBudget;
    use vam_spec::v1::tool_intent_response::Disposition;
    use vam_spec::v1::{Digest, ExecutionLease, ResourceId, ToolIntentRequest};

    fn create_test_lease(session_id: &str) -> ExecutionLease {
        ExecutionLease {
            run_id: Some(ResourceId {
                urn: "urn:vam:run:local.vam.dev/acme/jira-hitl".to_string(),
            }),
            step_id: "step-jira-hitl".to_string(),
            attempt_id: Some(ResourceId {
                urn: "urn:vam:attempt:local.vam.dev/acme/jira-hitl".to_string(),
            }),
            lease_id: Some(ResourceId {
                urn: format!("urn:vam:lease:local.vam.dev/acme/{session_id}"),
            }),
            lifecycle_generation: 1,
            fencing_token: vec![1, 2, 3],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: "idem-jira-hitl".to_string(),
        }
    }

    fn test_security_ctx(
        session_id: &str,
        agent_urn: &str,
        policy: &str,
    ) -> SessionSecurityContext {
        SessionSecurityContext::new(
            session_id.to_string(),
            agent_urn.to_string(),
            policy,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("security context")
    }

    fn seed_catalog(store: &SqliteWorkflowStore, session_id: &str, extra: &[ToolCatalogEntry]) {
        store
            .create_session(session_id, None, "vm-test", "ws-test", "storage-default")
            .expect("create session");
        let mut catalog = builtin_tool_catalog();
        catalog.extend_from_slice(extra);
        store
            .record_tool_catalog(session_id, &catalog)
            .expect("seed catalog");
    }

    #[test]
    fn chaos_policy_advertises_read_only_tools_and_skills() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-chaos";
        seed_catalog(
            &store,
            session_id,
            &[
                ToolCatalogEntry {
                    tool_name: "probe_sandbox".to_string(),
                    command: "skill".to_string(),
                    entrypoint: "probe_sandbox".to_string(),
                    digest: String::new(),
                    side_effect: 0,
                    skill_name: String::new(),
                    approval_required: false,
                    brings_outside_words: false,
                },
                ToolCatalogEntry {
                    tool_name: "check_env".to_string(),
                    command: "skill".to_string(),
                    entrypoint: "check_env".to_string(),
                    digest: String::new(),
                    side_effect: 0,
                    skill_name: String::new(),
                    approval_required: false,
                    brings_outside_words: false,
                },
            ],
        );

        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:local.vam.dev/vam/chaos-assistant",
            EXAMPLE_CHAOS_POLICY,
        );
        let advertised = ctx.advertised_tool_names(&store);
        assert!(advertised.contains(&"read_file".to_string()));
        assert!(advertised.contains(&"glob".to_string()));
        assert!(advertised.contains(&"probe_sandbox".to_string()));
        assert!(advertised.contains(&"check_env".to_string()));
        assert!(!advertised.contains(&"write_file".to_string()));
        assert!(!advertised.contains(&"run".to_string()));
        assert!(!advertised.contains(&"grep".to_string()));
    }

    #[test]
    fn sqlite_query_db_advertised_and_drop_denied_at_execute() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-sqlite";
        seed_catalog(
            &store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "query_db".to_string(),
                command: "skill".to_string(),
                entrypoint: "query_db".to_string(),
                digest: String::new(),
                side_effect: 1,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
        );

        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:local.vam.dev/vam/sqlite-assistant",
            EXAMPLE_SQLITE_POLICY,
        );
        let advertised = ctx.advertised_tool_names(&store);
        assert!(
            advertised.contains(&"query_db".to_string()),
            "query_db should be name-level permitted: {:?}",
            advertised
        );

        let mut args = prost_types::Struct::default();
        args.fields.insert(
            "query".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue(
                    "DROP TABLE facts".to_string(),
                )),
            },
        );

        let resp = ctx.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: None,
                tool_name: "query_db".to_string(),
                arguments: Some(args),
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        );
        assert_eq!(
            resp.disposition,
            Disposition::Denied as i32,
            "DROP should be denied at execute time"
        );
        assert!(resp.capability_token.is_none());
    }

    #[test]
    fn jira_mutate_tools_advertised_for_hitl_intercept() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-jira";
        seed_catalog(
            &store,
            session_id,
            &[
                ToolCatalogEntry {
                    tool_name: "jira_search_issues".to_string(),
                    command: "skill".to_string(),
                    entrypoint: "jira_search_issues".to_string(),
                    digest: String::new(),
                    side_effect: 1,
                    skill_name: String::new(),
                    approval_required: false,
                    brings_outside_words: false,
                },
                ToolCatalogEntry {
                    tool_name: "jira_create_issue".to_string(),
                    command: "skill".to_string(),
                    entrypoint: "jira_create_issue".to_string(),
                    digest: String::new(),
                    side_effect: 3,
                    skill_name: String::new(),
                    approval_required: false,
                    brings_outside_words: false,
                },
                ToolCatalogEntry {
                    tool_name: "jira_transition_issue".to_string(),
                    command: "skill".to_string(),
                    entrypoint: "jira_transition_issue".to_string(),
                    digest: String::new(),
                    side_effect: 3,
                    skill_name: String::new(),
                    approval_required: false,
                    brings_outside_words: false,
                },
            ],
        );

        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:local.vam.dev/vam/jira-assistant",
            EXAMPLE_JIRA_POLICY,
        );
        let run_id = ResourceId {
            urn: "urn:vam:run:local.vam.dev/acme/jira-hitl".to_string(),
        };
        store.create_run(&run_id).expect("run");
        let lease = create_test_lease(session_id);
        store.issue_lease(&lease).expect("lease");
        let advertised = ctx.advertised_tool_names(&store);
        assert!(advertised.contains(&"jira_create_issue".to_string()));
        assert!(advertised.contains(&"jira_transition_issue".to_string()));
        assert!(advertised.contains(&"jira_search_issues".to_string()));

        let req = ToolIntentRequest {
            lease: Some(create_test_lease(session_id)),
            tool_name: "jira_transition_issue".to_string(),
            arguments: None,
            arguments_digest: None,
            script_digest: Some(Digest {
                algorithm: 1,
                hex_hash: "d-transition".to_string(),
            }),
            call_id: String::new(),
        };
        let resp = ctx.handle_tool_intent_request(&store, req);
        assert_eq!(resp.disposition, Disposition::Suspended as i32);
        assert!(resp.approval_request_id.is_some());
    }

    #[test]
    fn jira_transition_authorized_after_hitl_grant() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-jira-grant";
        seed_catalog(
            &store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "jira_transition_issue".to_string(),
                command: "skill".to_string(),
                entrypoint: "jira_transition_issue".to_string(),
                digest: String::new(),
                side_effect: 3,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
        );

        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:local.vam.dev/vam/jira-assistant",
            EXAMPLE_JIRA_POLICY,
        );
        let run_id = ResourceId {
            urn: "urn:vam:run:local.vam.dev/acme/jira-hitl".to_string(),
        };
        store.create_run(&run_id).expect("run");
        let lease = create_test_lease(session_id);
        store.issue_lease(&lease).expect("lease");

        let mut args = Struct::default();
        args.fields.insert(
            "issue_key".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue(
                    "CGA-1298".to_string(),
                )),
            },
        );
        args.fields.insert(
            "transition_id".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue(
                    "In Progress".to_string(),
                )),
            },
        );
        let args_json = serde_json::json!({
            "issue_key": "CGA-1298",
            "transition_id": "In Progress",
        });
        let digest = crate::events::args_digest_from_json(&args_json);

        let req = ToolIntentRequest {
            lease: Some(create_test_lease(session_id)),
            tool_name: "jira_transition_issue".to_string(),
            arguments: Some(args),
            arguments_digest: None,
            script_digest: Some(Digest {
                algorithm: 1,
                hex_hash: "d-transition".to_string(),
            }),
            call_id: String::new(),
        };

        let suspended = ctx.handle_tool_intent_request(&store, req.clone());
        assert_eq!(suspended.disposition, Disposition::Suspended as i32);

        {
            let connection = store.connection.lock().expect("lock");
            connection
                .execute(
                    "INSERT INTO hitl_grants (session_id, tool_name, args_digest) VALUES (?1, ?2, ?3)",
                    rusqlite::params![session_id, "jira_transition_issue", digest],
                )
                .expect("grant");
        }

        let authorized = ctx.handle_tool_intent_request(&store, req);
        assert_eq!(authorized.disposition, Disposition::Authorized as i32);
        assert!(authorized.capability_token.is_some());
    }

    #[test]
    fn jira_policy_workspace_id_principal_does_not_advertise() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-jira-ws";
        seed_catalog(&store, session_id, &[]);
        let ctx = test_security_ctx(session_id, "urn:vam:agent:jira-test-9", EXAMPLE_JIRA_POLICY);
        let advertised = ctx.advertised_tool_names(&store);
        assert!(
            advertised.is_empty(),
            "workspace-derived principal must not match jira policy: {advertised:?}"
        );
    }

    #[test]
    fn bun_policy_does_not_advertise_arbitrary_catalog_names() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-bun-adv";
        seed_catalog(
            &store,
            session_id,
            &[
                ToolCatalogEntry {
                    tool_name: "calculator".to_string(),
                    command: "skill".to_string(),
                    entrypoint: "calculator".to_string(),
                    digest: String::new(),
                    side_effect: 0,
                    skill_name: String::new(),
                    approval_required: false,
                    brings_outside_words: false,
                },
                ToolCatalogEntry {
                    tool_name: "evil_tool".to_string(),
                    command: "skill".to_string(),
                    entrypoint: "evil".to_string(),
                    digest: String::new(),
                    side_effect: 0,
                    skill_name: String::new(),
                    approval_required: false,
                    brings_outside_words: false,
                },
            ],
        );

        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:bun-assistant",
            EXAMPLE_BUN_POLICY,
        );
        let advertised = ctx.advertised_tool_names(&store);
        assert!(!advertised.contains(&"evil_tool".to_string()));
        assert!(advertised.contains(&"read_file".to_string()));
        assert!(advertised.contains(&"calculator".to_string()));
    }

    #[test]
    fn host_tool_advertised_when_policy_permits() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-host-adv";
        seed_catalog(
            &store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "host_echo".to_string(),
                command: "host".to_string(),
                entrypoint: "echo".to_string(),
                digest: vam_spec::validation::host_tool_digest("echo"),
                side_effect: 1,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
        );

        let policy = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"host_echo"
);
"#;
        let ctx = test_security_ctx(session_id, "urn:vam:agent:bun-assistant", policy);
        let advertised = ctx.advertised_tool_names(&store);
        assert!(advertised.contains(&"host_echo".to_string()));
    }

    #[test]
    fn host_hitl_tool_advertised_for_intercept() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-host-hitl";
        seed_catalog(
            &store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "host_danger".to_string(),
                command: "host".to_string(),
                entrypoint: "fail".to_string(),
                digest: vam_spec::validation::host_tool_digest("fail"),
                side_effect: 3,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
        );

        let policy = r#"
permit (
    principal == Agent::"urn:vam:agent:local.vam.dev/vam/jira-assistant",
    action == Action::"ExecuteTool",
    resource == Tool::"host_danger"
)
when {
    context has hitl_approved &&
    context.hitl_approved == true
};
"#;
        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:local.vam.dev/vam/jira-assistant",
            policy,
        );
        let advertised = ctx.advertised_tool_names(&store);
        assert!(advertised.contains(&"host_danger".to_string()));
    }

    #[test]
    fn advertise_dry_run_does_not_increment_iteration_counter() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-counter";
        seed_catalog(&store, session_id, &[]);

        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:local.vam.dev/vam/chaos-assistant",
            EXAMPLE_CHAOS_POLICY,
        );
        let before = ctx
            .iteration_counter
            .load(std::sync::atomic::Ordering::SeqCst);
        let _ = ctx.advertised_tool_names(&store);
        let after = ctx
            .iteration_counter
            .load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            before, after,
            "advertise dry-run must not touch iteration counter"
        );
    }
}

#[cfg(test)]
mod hitl_policy_tests {
    use super::*;
    use crate::session::{builtin_tool_catalog, ToolCatalogEntry};
    use crate::workflow::SqliteWorkflowStore;
    use std::sync::Arc;
    use vam_inference::SessionBudget;
    use vam_spec::v1::agent_spec::InstructionSource;
    use vam_spec::v1::tool_intent_response::Disposition;
    use vam_spec::v1::{
        AgentSpec, CapabilityPolicyRef, ExecutionLease, HitlPolicyRef, ResourceId, ResourceRef,
        ToolIntentRequest, Version,
    };

    fn test_security_ctx(
        session_id: &str,
        agent_urn: &str,
        policy: &str,
    ) -> SessionSecurityContext {
        SessionSecurityContext::new(
            session_id.to_string(),
            agent_urn.to_string(),
            policy,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("security context")
    }

    fn test_lease(session_id: &str, run_id: &str) -> ExecutionLease {
        ExecutionLease {
            run_id: Some(ResourceId {
                urn: run_id.to_string(),
            }),
            step_id: "step-1".to_string(),
            attempt_id: Some(ResourceId {
                urn: format!("urn:vam:attempt:local.vam.dev/acme/{session_id}"),
            }),
            lease_id: Some(ResourceId {
                urn: format!("urn:vam:lease:local.vam.dev/acme/{session_id}"),
            }),
            lifecycle_generation: 1,
            fencing_token: vec![1],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: format!("idem-{session_id}"),
        }
    }

    fn seed_session(
        store: &SqliteWorkflowStore,
        session_id: &str,
        extra: &[ToolCatalogEntry],
        run_id: &str,
    ) {
        store
            .create_session(session_id, None, "vm-test", "ws-test", "storage-default")
            .expect("create session");
        let mut catalog = builtin_tool_catalog();
        catalog.extend_from_slice(extra);
        store
            .record_tool_catalog(session_id, &catalog)
            .expect("seed catalog");
        store
            .create_run(&ResourceId {
                urn: run_id.to_string(),
            })
            .expect("run");
        store
            .issue_lease(&test_lease(session_id, run_id))
            .expect("lease");
    }

    fn test_agent(urn: &str, policy_urn: Option<&str>, monitored: &[&str]) -> AgentSpec {
        AgentSpec {
            resource_id: Some(ResourceId {
                urn: urn.to_string(),
            }),
            display_name: "Test agent".to_string(),
            description: "test".to_string(),
            role: "tester".to_string(),
            instruction_source: Some(InstructionSource::SystemInstructions(
                "test instructions".to_string(),
            )),
            capability_policy: policy_urn.map(|policy| CapabilityPolicyRef {
                policy_ref: Some(ResourceRef {
                    resource_id: Some(ResourceId {
                        urn: policy.to_string(),
                    }),
                    version: Some(Version {
                        major: 1,
                        minor: 0,
                        patch: 0,
                        prerelease: String::new(),
                        build: String::new(),
                    }),
                    digest: None,
                    locators: vec![],
                }),
                security_profile_name: String::new(),
            }),
            hitl_policy: Some(HitlPolicyRef {
                policy_ref: None,
                monitored_tools: monitored.iter().map(|s| (*s).to_string()).collect(),
            }),
            allow_any_playbook: true,
            ..Default::default()
        }
    }

    fn bind_run(store: &SqliteWorkflowStore, session_id: &str, run_id: &str, agent_urn: &str) {
        store
            .persist_run_spec(
                run_id,
                "{}",
                Some(session_id),
                agent_urn,
                None,
                "User::\"tester\"",
            )
            .expect("bind run");
    }

    #[test]
    fn overlay_for_non_jira_agent_suspends_on_pass_one() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-overlay-docs";
        let agent_urn = "urn:vam:agent:docs-assistant";
        let run_id = "urn:vam:run:local.vam.dev/acme/overlay-docs";
        seed_session(
            &store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "publish_doc".to_string(),
                command: "skill".to_string(),
                entrypoint: "publish_doc".to_string(),
                digest: String::new(),
                side_effect: 3,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
            run_id,
        );

        let overlay = derive_hitl_overlay(agent_urn, &["publish_doc".to_string()]);
        let policy = compose_policy(DEFAULT_BUILTIN_FALLBACK_POLICY, &overlay);
        let ctx = test_security_ctx(session_id, agent_urn, &policy);
        let resp = ctx.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: Some(test_lease(session_id, run_id)),
                tool_name: "publish_doc".to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        );
        assert_eq!(resp.disposition, Disposition::Suspended as i32);
        assert!(resp.approval_request_id.is_some());
    }

    #[test]
    fn overlay_forbids_unapproved_call_that_base_policy_permits() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-overlay-tighten";
        let agent_urn = "urn:vam:agent:docs-assistant";
        let run_id = "urn:vam:run:local.vam.dev/acme/overlay-tighten";
        seed_session(
            &store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "drop_table".to_string(),
                command: "skill".to_string(),
                entrypoint: "drop_table".to_string(),
                digest: String::new(),
                side_effect: 3,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
            run_id,
        );

        let base = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"drop_table"
);
"#;
        let ctx_open = test_security_ctx(session_id, agent_urn, base);
        let open = ctx_open.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: Some(test_lease(session_id, run_id)),
                tool_name: "drop_table".to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        );
        assert_eq!(open.disposition, Disposition::Authorized as i32);

        let overlay = derive_hitl_overlay(agent_urn, &["drop_table".to_string()]);
        let tightened = compose_policy(base, &overlay);
        let ctx_tight = test_security_ctx(session_id, agent_urn, &tightened);
        let gated = ctx_tight.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: Some(test_lease(session_id, run_id)),
                tool_name: "drop_table".to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        );
        assert_eq!(gated.disposition, Disposition::Suspended as i32);
    }

    #[test]
    fn an_old_format_policy_permits_read_threads() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_catalog_schema().expect("catalog");
        let session_id = "sess-old-threads";
        let agent_urn = "urn:vam:agent:local.vam.dev/acme/old-threads";
        let run_id = "urn:vam:run:local.vam.dev/acme/old-threads";
        let entry = crate::read_threads::catalog_entry();
        seed_session(&store, session_id, std::slice::from_ref(&entry), run_id);
        store
            .put_agent(&test_agent(agent_urn, None, &[]))
            .expect("agent");
        bind_run(&store, session_id, run_id, agent_urn);

        let call = |policy: &str| {
            let ctx = test_security_ctx(session_id, agent_urn, policy);
            let advertised = ctx.advertised_tool_names(&store);
            let resp = ctx.handle_tool_intent_request(
                &store,
                ToolIntentRequest {
                    lease: Some(test_lease(session_id, run_id)),
                    tool_name: entry.tool_name.clone(),
                    arguments: None,
                    arguments_digest: None,
                    script_digest: Some(vam_spec::v1::Digest {
                        algorithm: 1,
                        hex_hash: entry.digest.clone(),
                    }),
                    call_id: String::new(),
                },
            );
            (advertised.contains(&entry.tool_name), resp.disposition)
        };
        let resolved = resolve_session_policy(&store, session_id, Some(agent_urn)).unwrap();
        assert_eq!(resolved.mode, SessionPolicyMode::Legacy);
        assert_eq!(
            call(&resolved.cedar),
            (true, Disposition::Authorized as i32)
        );
        // The overlay is what permits it, and a forbid in the agent's policy beats it.
        assert_eq!(
            call(DEFAULT_BUILTIN_FALLBACK_POLICY),
            (false, Disposition::Denied as i32)
        );
        let forbid = r#"
forbid (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"read_threads"
);
"#;
        assert_eq!(
            call(&compose_policy(&resolved.cedar, forbid)),
            (false, Disposition::Denied as i32)
        );
    }

    #[test]
    fn monitored_tools_without_capability_policy_still_suspend() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_catalog_schema().expect("catalog");
        let session_id = "sess-overlay-only";
        let agent_urn = "urn:vam:agent:local.vam.dev/acme/overlay-only";
        let run_id = "urn:vam:run:local.vam.dev/acme/overlay-only";
        seed_session(
            &store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "ship_release".to_string(),
                command: "skill".to_string(),
                entrypoint: "ship_release".to_string(),
                digest: String::new(),
                side_effect: 3,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
            run_id,
        );
        store
            .put_agent(&test_agent(agent_urn, None, &["ship_release"]))
            .expect("agent");
        bind_run(&store, session_id, run_id, agent_urn);

        let resolved = resolve_session_policy(&store, session_id, Some(agent_urn)).unwrap();
        assert_eq!(resolved.kind, PolicyResolutionKind::NoPolicyDeclared);
        assert!(resolved.cedar.contains("ship_release"));

        let ctx = test_security_ctx(session_id, agent_urn, &resolved.cedar);
        let resp = ctx.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: Some(test_lease(session_id, run_id)),
                tool_name: "ship_release".to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        );
        assert_eq!(resp.disposition, Disposition::Suspended as i32);
    }

    #[test]
    fn declared_but_missing_policy_uses_builtins_and_warns() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_catalog_schema().expect("catalog");
        let session_id = "sess-missing-policy";
        let agent_urn = "urn:vam:agent:local.vam.dev/acme/missing-policy";
        let run_id = "urn:vam:run:local.vam.dev/acme/missing-policy";
        let missing_urn = "urn:vam:policy:local.vam.dev/acme/does-not-exist";
        store
            .create_session(session_id, None, "vm-test", "ws-test", "storage-default")
            .expect("session");
        // Released without the freeze: a release refuses a missing policy, but a
        // policy can vanish after release and the session must still start.
        store
            .put_agent_released_with_owner(
                &test_agent(agent_urn, Some(missing_urn), &["drop_table"]),
                crate::users::LOCAL_USER_ID,
            )
            .expect("agent");
        bind_run(&store, session_id, run_id, agent_urn);

        let resolved = resolve_session_policy(&store, session_id, Some(agent_urn)).unwrap();
        assert_eq!(resolved.kind, PolicyResolutionKind::DeclaredButMissing);
        assert_eq!(resolved.policy_urn.as_deref(), Some(missing_urn));
        assert!(resolved.warning.is_some());
        assert!(resolved.cedar.contains("read_file"));
        assert!(resolved.cedar.contains("drop_table"));
        CedarPolicyEngine::from_default_schema(&resolved.cedar, PolicyMode::Enforce, 1)
            .expect("composed builtins plus overlay must compile");

        surface_policy_resolution(&store, session_id, agent_urn, &resolved);
        let events = store.read_outbox_for_run(run_id, 0).expect("outbox");
        assert!(
            events
                .iter()
                .any(|e| e.event_type == EVENT_POLICY_RESOLUTION),
            "missing policy must surface on the run: {events:?}"
        );
    }

    #[test]
    fn composed_base_plus_overlay_compiles_under_strict_validation() {
        let overlay = derive_hitl_overlay(
            "urn:vam:agent:local.vam.dev/vam/sqlite-assistant",
            &["insert_fact".to_string()],
        );
        let composed = compose_policy(EXAMPLE_SQLITE_POLICY, &overlay);
        CedarPolicyEngine::from_default_schema(&composed, PolicyMode::Enforce, 1)
            .expect("jira-style overlay on sqlite base must compile");
        SessionSecurityContext::new(
            "sess-compile".to_string(),
            "urn:vam:agent:local.vam.dev/vam/sqlite-assistant".to_string(),
            &composed,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("SessionSecurityContext validates under Strict");
    }

    #[test]
    fn overlay_skips_tool_names_that_break_cedar_literals() {
        let overlay = derive_hitl_overlay(
            "urn:vam:agent:docs-assistant",
            &[
                r#"evil";permit (principal, action, resource);"#.to_string(),
                "Not Valid".to_string(),
                "ok_tool".to_string(),
            ],
        );
        assert!(overlay.contains("Tool::\"ok_tool\""));
        assert!(!overlay.contains("evil"));
        assert!(!overlay.contains("Not Valid"));
        CedarPolicyEngine::from_default_schema(
            &compose_policy(DEFAULT_BUILTIN_FALLBACK_POLICY, &overlay),
            PolicyMode::Enforce,
            1,
        )
        .expect("sanitized overlay must compile");
    }

    #[test]
    fn resolve_policy_for_urn_is_builtins_only() {
        let src = resolve_policy_for_urn("urn:vam:policy:jira-egress-only");
        assert_eq!(src, DEFAULT_BUILTIN_FALLBACK_POLICY);
        assert!(!src.contains("jira_create_issue"));
    }

    #[test]
    fn fresh_store_does_not_seed_example_sample_policies() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        for (urn, _) in EXAMPLE_SAMPLE_POLICIES {
            assert!(
                matches!(
                    store.get_policy(urn),
                    Err(crate::error::OrchestratorError::NotFound(_))
                ),
                "{urn} must not be catalog-seeded on open"
            );
        }
    }

    #[test]
    fn sqlite_insert_fact_hitl_flow_with_overlay() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-sqlite-hitl";
        let agent_urn = "urn:vam:agent:local.vam.dev/vam/sqlite-assistant";
        let run_id = "urn:vam:run:local.vam.dev/acme/sqlite-hitl";
        seed_session(
            &store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "insert_fact".to_string(),
                command: "skill".to_string(),
                entrypoint: "insert_fact".to_string(),
                digest: String::new(),
                side_effect: 2,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
            run_id,
        );

        let overlay = derive_hitl_overlay(agent_urn, &["insert_fact".to_string()]);
        let policy = compose_policy(EXAMPLE_SQLITE_POLICY, &overlay);
        let ctx = test_security_ctx(session_id, agent_urn, &policy);

        let advertised = ctx.advertised_tool_names(&store);
        assert!(advertised.contains(&"insert_fact".to_string()));

        let req = ToolIntentRequest {
            lease: Some(test_lease(session_id, run_id)),
            tool_name: "insert_fact".to_string(),
            arguments: None,
            arguments_digest: None,
            script_digest: None,
            call_id: String::new(),
        };
        let suspended = ctx.handle_tool_intent_request(&store, req.clone());
        assert_eq!(suspended.disposition, Disposition::Suspended as i32);

        let digest = crate::events::args_digest_from_json(&serde_json::Value::Null);
        {
            let connection = store.connection.lock().expect("lock");
            connection
                .execute(
                    "INSERT INTO hitl_grants (session_id, tool_name, args_digest) VALUES (?1, ?2, ?3)",
                    rusqlite::params![session_id, "insert_fact", digest],
                )
                .expect("grant");
        }
        let authorized = ctx.handle_tool_intent_request(&store, req);
        assert_eq!(authorized.disposition, Disposition::Authorized as i32);
        assert!(authorized.capability_token.is_some());
    }

    fn suspend_insert_fact(store: &SqliteWorkflowStore, session_id: &str, run_id: &str) {
        let agent_urn = "urn:vam:agent:local.vam.dev/vam/sqlite-assistant";
        seed_session(
            store,
            session_id,
            &[ToolCatalogEntry {
                tool_name: "insert_fact".to_string(),
                command: "skill".to_string(),
                entrypoint: "insert_fact".to_string(),
                digest: String::new(),
                side_effect: 2,
                skill_name: String::new(),
                approval_required: false,
                brings_outside_words: false,
            }],
            run_id,
        );
        let overlay = derive_hitl_overlay(agent_urn, &["insert_fact".to_string()]);
        let policy = compose_policy(EXAMPLE_SQLITE_POLICY, &overlay);
        let ctx = test_security_ctx(session_id, agent_urn, &policy);
        let suspended = ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(test_lease(session_id, run_id)),
                tool_name: "insert_fact".to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        );
        assert_eq!(suspended.disposition, Disposition::Suspended as i32);
    }

    fn pending_expires_at(store: &SqliteWorkflowStore, session_id: &str) -> i64 {
        let connection = store.connection.lock().expect("lock");
        connection
            .query_row(
                "SELECT expires_at FROM hitl_pending WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .expect("pending expiry")
    }

    #[test]
    fn tool_hitl_timeout_defaults_to_one_hour_and_is_configurable() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let before = unix_timestamp();
        suspend_insert_fact(
            &store,
            "sess-hitl-default",
            "urn:vam:run:local.vam.dev/acme/hitl-default",
        );
        let after = unix_timestamp();
        let expires = pending_expires_at(&store, "sess-hitl-default");
        let default_secs = crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS;
        assert!(
            (before + default_secs..=after + default_secs).contains(&expires),
            "default expiry {expires} not in [{}, {}]",
            before + default_secs,
            after + default_secs
        );

        let configured = SqliteWorkflowStore::in_memory().expect("store");
        configured
            .set_tool_hitl_timeout_secs(90)
            .expect("operator timeout");
        assert!(configured.set_tool_hitl_timeout_secs(0).is_err());
        assert_eq!(
            configured.tool_hitl_timeout_secs().expect("read"),
            90,
            "a rejected write leaves the operator setting in place"
        );
        let before = unix_timestamp();
        suspend_insert_fact(
            &configured,
            "sess-hitl-90",
            "urn:vam:run:local.vam.dev/acme/hitl-90",
        );
        let after = unix_timestamp();
        let expires = pending_expires_at(&configured, "sess-hitl-90");
        assert!(
            (before + 90..=after + 90).contains(&expires),
            "configured expiry {expires} not in [{}, {}]",
            before + 90,
            after + 90
        );
        assert!(
            expires < before + default_secs,
            "configured timeout must replace the hardcoded +3600 path"
        );
    }

    #[test]
    fn playbook_overlay_allows_step_complete_only_when_playbook_run_exists() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_catalog_schema().expect("catalog");
        let session_id = "sess-playbook-overlay";
        let agent_urn = "urn:vam:agent:local.vam.dev/acme/playbook-agent";
        let run_id = "urn:vam:run:local.vam.dev/acme/playbook-overlay";
        store
            .create_session(
                session_id,
                None,
                "vm-playbook",
                "ws-playbook",
                "storage-default",
            )
            .expect("session");
        let mut catalog = builtin_tool_catalog();
        catalog.push(ToolCatalogEntry {
            tool_name: "step_complete".to_string(),
            command: "host".to_string(),
            entrypoint: "step_complete".to_string(),
            digest: vam_spec::validation::host_tool_digest("step_complete"),
            side_effect: 2,
            skill_name: String::new(),
            approval_required: false,
            brings_outside_words: false,
        });
        catalog.push(ToolCatalogEntry {
            tool_name: "run_step".to_string(),
            command: "host".to_string(),
            entrypoint: "run_step".to_string(),
            digest: vam_spec::validation::host_tool_digest("run_step"),
            side_effect: 2,
            skill_name: String::new(),
            approval_required: false,
            brings_outside_words: false,
        });
        catalog.push(ToolCatalogEntry {
            tool_name: "check_playbook_finish".to_string(),
            command: "host".to_string(),
            entrypoint: "check_playbook_finish".to_string(),
            digest: vam_spec::validation::host_tool_digest("check_playbook_finish"),
            side_effect: 1,
            skill_name: String::new(),
            approval_required: false,
            brings_outside_words: false,
        });
        store
            .record_tool_catalog(session_id, &catalog)
            .expect("catalog");
        store
            .put_agent(&test_agent(agent_urn, None, &[]))
            .expect("agent");
        // Bind the run with session_id first (INSERT OR IGNORE); do not create_run
        // beforehand or session_id stays unset and find_run_id_for_session misses.
        bind_run(&store, session_id, run_id, agent_urn);

        let without = resolve_session_policy(&store, session_id, Some(agent_urn)).unwrap();
        assert!(!without.cedar.contains("step_complete"));
        assert!(!without.cedar.contains("run_step"));
        assert!(!without.cedar.contains("check_playbook_finish"));
        let ctx_without = test_security_ctx(session_id, agent_urn, &without.cedar);
        assert!(!ctx_without
            .advertised_tool_names(&store)
            .contains(&"step_complete".to_string()));
        assert!(!ctx_without
            .advertised_tool_names(&store)
            .contains(&"run_step".to_string()));
        assert!(!ctx_without
            .advertised_tool_names(&store)
            .contains(&"check_playbook_finish".to_string()));

        store
            .init_playbook_run(
                run_id,
                &crate::workflow::PlaybookRunPin {
                    urn: "urn:vam:playbook:local.vam.dev/acme/demo".to_string(),
                    version: "1.0.0".to_string(),
                    digest: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                        .to_string(),
                },
                &vam_spec::v1::PlaybookSpec {
                    steps: vec![vam_spec::v1::PlaybookStep {
                        id: "first".to_string(),
                        instruction: "do first".to_string(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            )
            .expect("init playbook");

        let with = resolve_session_policy(&store, session_id, Some(agent_urn)).unwrap();
        assert!(
            with.cedar.contains("step_complete"),
            "expected playbook overlay in cedar: {}",
            with.cedar
        );
        assert!(
            with.cedar.contains("run_step"),
            "expected run_step overlay in cedar: {}",
            with.cedar
        );
        assert!(
            with.cedar.contains("check_playbook_finish"),
            "expected finish-check overlay in cedar: {}",
            with.cedar
        );
        CedarPolicyEngine::from_default_schema(&with.cedar, PolicyMode::Enforce, 1)
            .expect("playbook overlay must compile");
        let ctx_with = test_security_ctx(session_id, agent_urn, &with.cedar);
        assert!(ctx_with
            .advertised_tool_names(&store)
            .contains(&"step_complete".to_string()));
        assert!(ctx_with
            .advertised_tool_names(&store)
            .contains(&"run_step".to_string()));
        assert!(ctx_with
            .advertised_tool_names(&store)
            .contains(&"check_playbook_finish".to_string()));
        let authorized = ctx_with.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: Some(test_lease(session_id, run_id)),
                tool_name: "step_complete".to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: vam_spec::validation::host_tool_digest("step_complete"),
                }),
                call_id: String::new(),
            },
        );
        assert_eq!(authorized.disposition, Disposition::Authorized as i32);
    }
}

#[cfg(test)]
mod pep_path_tests {
    use super::*;
    use crate::session::builtin_tool_catalog;
    use crate::workflow::SqliteWorkflowStore;
    use std::sync::Arc;
    use vam_inference::SessionBudget;
    use vam_spec::v1::ToolIntentRequest;
    use vam_spec::validation::builtin_tool_digest;

    fn test_security_ctx(
        session_id: &str,
        agent_urn: &str,
        policy: &str,
    ) -> SessionSecurityContext {
        SessionSecurityContext::new(
            session_id.to_string(),
            agent_urn.to_string(),
            policy,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("security context")
    }

    fn seed_bun_session(store: &SqliteWorkflowStore, session_id: &str) {
        store
            .create_session(session_id, None, "vm-test", "ws-test", "storage-default")
            .expect("create session");
        store
            .record_tool_catalog(session_id, &builtin_tool_catalog())
            .expect("seed catalog");
    }

    fn bind_run(store: &SqliteWorkflowStore, session_id: &str, run_id: &str, agent_urn: &str) {
        store
            .persist_run_spec(
                run_id,
                "{}",
                Some(session_id),
                agent_urn,
                None,
                "User::\"tester\"",
            )
            .expect("bind run");
    }

    fn test_lease(session_id: &str, run_id: &str) -> vam_spec::v1::ExecutionLease {
        vam_spec::v1::ExecutionLease {
            run_id: Some(vam_spec::v1::ResourceId {
                urn: run_id.to_string(),
            }),
            step_id: "step-1".to_string(),
            attempt_id: Some(vam_spec::v1::ResourceId {
                urn: format!("urn:vam:attempt:local.vam.dev/acme/{session_id}"),
            }),
            lease_id: Some(vam_spec::v1::ResourceId {
                urn: format!("urn:vam:lease:local.vam.dev/acme/{session_id}"),
            }),
            lifecycle_generation: 1,
            fencing_token: vec![1],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: format!("idem-{session_id}"),
        }
    }

    fn path_request(tool_name: &str, path: &str, content: Option<&str>) -> ToolIntentRequest {
        let mut args = prost_types::Struct::default();
        args.fields.insert(
            "path".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue(path.to_string())),
            },
        );
        if let Some(text) = content {
            args.fields.insert(
                "content".to_string(),
                prost_types::Value {
                    kind: Some(prost_types::value::Kind::StringValue(text.to_string())),
                },
            );
        }
        ToolIntentRequest {
            lease: None,
            tool_name: tool_name.to_string(),
            arguments: Some(args),
            arguments_digest: None,
            script_digest: Some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: builtin_tool_digest(tool_name),
            }),
            call_id: String::new(),
        }
    }

    #[test]
    fn write_file_size_covers_content_base64_without_decoding() {
        let size = |args: serde_json::Value| write_file_size_bytes("write_file", &args);
        assert_eq!(size(serde_json::json!({"content": "hello"})), Some(5));
        // 70 decoded bytes, padded base64.
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
        assert_eq!(size(serde_json::json!({"content_base64": png})), Some(70));
        assert_eq!(size(serde_json::json!({"content_base64": ""})), Some(0));
        assert_eq!(size(serde_json::json!({"path": "x"})), None);
    }

    #[test]
    fn normalize_cedar_path_maps_workspace_and_skills() {
        assert_eq!(
            normalize_cedar_path("notes/hello.txt").unwrap(),
            "/mnt/drive9/workspace/notes/hello.txt"
        );
        assert_eq!(
            normalize_cedar_path("/mnt/drive9/skills/db-tools/SCHEMA.md").unwrap(),
            "/mnt/drive9/skills/db-tools/SCHEMA.md"
        );
        assert!(normalize_cedar_path("../etc/passwd").is_err());
        assert!(normalize_cedar_path("/etc/passwd").is_err());
    }

    #[test]
    fn write_file_skills_path_denied_by_pep() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-pep-skills-write";
        seed_bun_session(&store, session_id);
        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:bun-assistant",
            EXAMPLE_BUN_POLICY,
        );

        let resp = ctx.handle_tool_intent_request(
            &store,
            path_request(
                "write_file",
                "/mnt/drive9/skills/db-tools/evil.txt",
                Some("pwn"),
            ),
        );
        assert_eq!(resp.disposition, Disposition::Denied as i32);
        assert!(resp.capability_token.is_none());
    }

    #[test]
    fn write_file_workspace_allowed_by_pep() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-pep-workspace-write";
        seed_bun_session(&store, session_id);
        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:bun-assistant",
            EXAMPLE_BUN_POLICY,
        );

        let resp = ctx.handle_tool_intent_request(
            &store,
            path_request("write_file", "notes/hello.txt", Some("hello")),
        );
        assert_eq!(
            resp.disposition,
            Disposition::Authorized as i32,
            "write_file workspace: {:?}",
            resp.error
        );
        assert!(resp.capability_token.is_some());
    }

    #[test]
    fn write_file_over_10mb_denied_by_pep() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-pep-large-write";
        seed_bun_session(&store, session_id);
        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:bun-assistant",
            EXAMPLE_BUN_POLICY,
        );

        let huge = "x".repeat(11 * 1024 * 1024);
        let resp = ctx.handle_tool_intent_request(
            &store,
            path_request("write_file", "notes/large.bin", Some(&huge)),
        );
        assert_eq!(resp.disposition, Disposition::Denied as i32);
        assert!(resp.capability_token.is_none());
    }

    #[test]
    fn read_file_skills_schema_allowed_by_pep() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-pep-skills-read";
        seed_bun_session(&store, session_id);
        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:bun-assistant",
            EXAMPLE_BUN_POLICY,
        );

        let resp = ctx.handle_tool_intent_request(
            &store,
            path_request("read_file", "/mnt/drive9/skills/db-tools/SCHEMA.md", None),
        );
        assert_eq!(resp.disposition, Disposition::Authorized as i32);
        assert!(resp.capability_token.is_some());
    }

    #[test]
    fn pep_tool_invoked_redacted_full_includes_preview_not_secrets() {
        use crate::trajectory::EVENT_TOOL_INVOKED;
        use tempfile::tempdir;
        use vam_storage::{ChunkStore, Drive9Layout};
        use vam_telemetry::TelemetryCapture;

        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-args-capture";
        let run_id = "urn:vam:run:local.vam.dev/acme/args-capture";
        seed_bun_session(&store, session_id);
        bind_run(
            &store,
            session_id,
            run_id,
            "urn:vam:agent:local.vam.dev/vam/chaos-assistant",
        );

        let dir = tempdir().expect("tempdir");
        let chunk_store = ChunkStore::new(Drive9Layout::new(dir.path().join("drive9")));

        let mut ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:local.vam.dev/vam/chaos-assistant",
            EXAMPLE_CHAOS_POLICY,
        );
        ctx.configure_pep_telemetry(TelemetryCapture::RedactedFull, chunk_store);

        let secret = "sk-live-abcdefghijklmnopqrst";
        let mut args = prost_types::Struct::default();
        args.fields.insert(
            "pattern".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue("**/*.rs".to_string())),
            },
        );
        args.fields.insert(
            "token".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue(secret.to_string())),
            },
        );

        let _resp = ctx.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: Some(test_lease(session_id, run_id)),
                tool_name: "glob".to_string(),
                arguments: Some(args),
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: builtin_tool_digest("glob"),
                }),
                call_id: String::new(),
            },
        );

        let events = store.read_outbox_for_run(run_id, 0).expect("outbox");
        let invoked = events
            .iter()
            .find(|e| e.event_type == EVENT_TOOL_INVOKED)
            .expect("tool.invoked");
        assert!(invoked.payload.contains("args_preview"));
        assert!(invoked.payload.contains("args_cas"));
        assert!(invoked.payload.contains("**/*.rs"));
        assert!(
            !invoked.payload.contains(secret),
            "secret must be redacted before outbox: {}",
            invoked.payload
        );
    }

    #[test]
    fn pep_tool_invoked_none_omits_arg_bodies() {
        use crate::trajectory::EVENT_TOOL_INVOKED;

        let store = SqliteWorkflowStore::in_memory().expect("store");
        let session_id = "sess-args-none";
        let run_id = "urn:vam:run:local.vam.dev/acme/args-none";
        seed_bun_session(&store, session_id);
        bind_run(
            &store,
            session_id,
            run_id,
            "urn:vam:agent:local.vam.dev/vam/chaos-assistant",
        );

        let ctx = test_security_ctx(
            session_id,
            "urn:vam:agent:local.vam.dev/vam/chaos-assistant",
            EXAMPLE_CHAOS_POLICY,
        );

        let mut args = prost_types::Struct::default();
        args.fields.insert(
            "pattern".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue("*.md".to_string())),
            },
        );

        let _resp = ctx.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: Some(test_lease(session_id, run_id)),
                tool_name: "glob".to_string(),
                arguments: Some(args),
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: builtin_tool_digest("glob"),
                }),
                call_id: String::new(),
            },
        );

        let events = store.read_outbox_for_run(run_id, 0).expect("outbox");
        let invoked = events
            .iter()
            .find(|e| e.event_type == EVENT_TOOL_INVOKED)
            .expect("tool.invoked");
        assert!(!invoked.payload.contains("args_preview"));
        assert!(!invoked.payload.contains("args_cas"));
    }
}

#[cfg(test)]
mod policy_schema_tests {
    use super::*;
    use vam_security::{CedarPolicyEngine, PolicyMode};

    #[test]
    fn default_policies_and_examples_compile_against_schema() {
        CedarPolicyEngine::from_default_schema(
            DEFAULT_BUILTIN_FALLBACK_POLICY,
            PolicyMode::Enforce,
            1,
        )
        .unwrap_or_else(|e| panic!("builtin fallback must compile: {e}"));
        for (urn, src) in EXAMPLE_SAMPLE_POLICIES {
            CedarPolicyEngine::from_default_schema(src, PolicyMode::Enforce, 1).unwrap_or_else(
                |e| panic!("sample policy '{urn}' must compile against vam.cedarschema: {e}"),
            );
        }
    }
}

#[cfg(test)]
mod run_metering_tests {
    use super::*;
    use crate::session::ToolCatalogEntry;
    use crate::workflow::SqliteWorkflowStore;
    use std::sync::Arc;
    use vam_inference::SessionBudget;
    use vam_security::PolicyMode;
    use vam_spec::v1::tool_intent_response::Disposition;
    use vam_spec::v1::{Digest, ExecutionLease, ResourceId, ToolIntentRequest, ToolIntentResponse};

    const AGENT: &str = "urn:vam:agent:meter";
    const RUN: &str = "urn:vam:run:local.vam.dev/acme/meter";
    const OTHER_RUN: &str = "urn:vam:run:local.vam.dev/acme/meter-other";
    const POLICY: &str = r#"
        permit(
            principal == Agent::"urn:vam:agent:meter",
            action == Action::"ExecuteTool",
            resource
        ) when {
            context has iteration && context.iteration <= 1
            && context has spend_micro_amount && context.spend_micro_amount < 1000
            && context has token_count && context.token_count < 1000
        };
    "#;

    fn lease(session_id: &str, run_id: &str) -> ExecutionLease {
        ExecutionLease {
            run_id: Some(ResourceId {
                urn: run_id.to_string(),
            }),
            step_id: "step-1".to_string(),
            attempt_id: Some(ResourceId {
                urn: format!("urn:vam:attempt:{session_id}"),
            }),
            lease_id: Some(ResourceId {
                urn: format!("urn:vam:lease:{session_id}"),
            }),
            lifecycle_generation: 1,
            fencing_token: vec![1],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: format!("idem-{session_id}"),
        }
    }

    fn request(session_id: &str, run_id: &str) -> ToolIntentRequest {
        ToolIntentRequest {
            lease: Some(lease(session_id, run_id)),
            tool_name: "step_tool".to_string(),
            arguments: None,
            arguments_digest: None,
            script_digest: Some(Digest {
                algorithm: 1,
                hex_hash: "digest_step".to_string(),
            }),
            call_id: String::new(),
        }
    }

    fn ctx(session_id: &str, budget: Arc<SessionBudget>) -> SessionSecurityContext {
        SessionSecurityContext::new(
            session_id.to_string(),
            AGENT.to_string(),
            POLICY,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            None,
            budget,
        )
        .expect("security context")
    }

    fn seed(store: &SqliteWorkflowStore, session_id: &str) {
        store
            .create_session(
                session_id,
                None,
                &format!("vm-{session_id}"),
                "ws-test",
                "storage-default",
            )
            .expect("create session");
        store
            .record_tool_catalog(
                session_id,
                &[ToolCatalogEntry {
                    tool_name: "step_tool".to_string(),
                    command: "python3".to_string(),
                    entrypoint: "step.py".to_string(),
                    digest: "digest_step".to_string(),
                    side_effect: 1,
                    skill_name: String::new(),
                    approval_required: false,
                    brings_outside_words: false,
                }],
            )
            .expect("catalog");
    }

    fn denial(response: &ToolIntentResponse) -> String {
        response
            .error
            .as_ref()
            .map(|err| err.message.clone())
            .unwrap_or_default()
    }

    #[test]
    fn pep_enforces_persisted_counters_after_session_change() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        seed(&store, "sess-a");
        seed(&store, "sess-b");
        seed(&store, "sess-c");
        store
            .persist_run_spec(RUN, "{}", Some("sess-a"), AGENT, None, "User::\"tester\"")
            .expect("bind run");

        let budget_a = Arc::new(SessionBudget::new(None));
        budget_a.record_usage(6, 4, 1_000_000, 1_000_000);
        let ctx_a = ctx("sess-a", budget_a);
        let first = ctx_a.handle_tool_intent_request(&store, request("sess-a", RUN));
        assert_eq!(
            first.disposition,
            Disposition::Authorized as i32,
            "{}",
            denial(&first)
        );

        let stored = store.get_run_metering(RUN).expect("read").expect("row");
        assert_eq!(stored.iteration, 1);
        assert_eq!(stored.spend_micro, 10);
        assert_eq!(stored.token_count, 10);
        assert_eq!(stored.prompt_tokens, 6);
        assert_eq!(stored.completion_tokens, 4);

        // A new session starts with an empty budget. After the run is rebound,
        // the PEP must still see the run's iteration and spend, so this call
        // is over the iteration cap.
        store
            .set_run_session_id(RUN, "sess-b")
            .expect("rebind session");
        let budget_b = Arc::new(SessionBudget::new(None));
        assert_eq!(budget_b.get_accumulated_cost(), 0);
        let ctx_b = ctx("sess-b", budget_b.clone());
        let second = ctx_b.handle_tool_intent_request(&store, request("sess-b", RUN));
        assert_eq!(
            second.disposition,
            Disposition::Denied as i32,
            "{}",
            denial(&second)
        );
        assert_eq!(budget_b.get_accumulated_cost(), 10);
        assert_eq!(budget_b.get_accumulated_tokens(), 10);
        assert_eq!(budget_b.get_accumulated_prompt_tokens(), 6);
        assert_eq!(budget_b.get_accumulated_completion_tokens(), 4);

        let stored = store.get_run_metering(RUN).expect("read").expect("row");
        assert_eq!(stored.iteration, 2);
        assert_eq!(stored.spend_micro, 10);
        assert_eq!(stored.token_count, 10);

        store
            .persist_run_spec(
                OTHER_RUN,
                "{}",
                Some("sess-c"),
                AGENT,
                None,
                "User::\"tester\"",
            )
            .expect("bind other run");
        let budget_c = Arc::new(SessionBudget::new(None));
        let ctx_c = ctx("sess-c", budget_c.clone());
        let other = ctx_c.handle_tool_intent_request(&store, request("sess-c", OTHER_RUN));
        assert_eq!(
            other.disposition,
            Disposition::Authorized as i32,
            "{}",
            denial(&other)
        );
        let other_row = store
            .get_run_metering(OTHER_RUN)
            .expect("read")
            .expect("row");
        assert_eq!(other_row.iteration, 1);
        assert_eq!(other_row.spend_micro, 0);
        assert_eq!(budget_c.get_accumulated_cost(), 0);
    }
}

#[cfg(test)]
mod playbook_guard_tests {
    use super::*;
    use crate::session::ToolCatalogEntry;
    use crate::workflow::{PlaybookRunPin, PlaybookStepCompletion};
    use std::sync::Arc;
    use vam_inference::SessionBudget;
    use vam_spec::v1::tool_intent_response::Disposition;
    use vam_spec::v1::{
        ExecutionLease, GuardArgsWithin, PlaybookGuard, PlaybookSpec, PlaybookStep, ResourceId,
        SideEffectClass, StepKind, StepOutcome, ToolIntentRequest,
    };

    const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/guard-agent";

    const PERMIT_TOOLS: &str = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"jira_transition_issue"
);
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"jira_search_issues"
);
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"post_comment"
);
"#;

    fn ctx(session_id: &str, policy: &str) -> SessionSecurityContext {
        SessionSecurityContext::new(
            session_id.to_string(),
            AGENT.to_string(),
            policy,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[4u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("security context")
    }

    fn lease(session_id: &str, run_id: &str) -> ExecutionLease {
        ExecutionLease {
            run_id: Some(ResourceId {
                urn: run_id.to_string(),
            }),
            step_id: "step-1".to_string(),
            attempt_id: Some(ResourceId {
                urn: format!("urn:vam:attempt:local.vam.dev/acme/{session_id}"),
            }),
            lease_id: Some(ResourceId {
                urn: format!("urn:vam:lease:local.vam.dev/acme/{session_id}"),
            }),
            lifecycle_generation: 1,
            fencing_token: vec![1],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: format!("idem-{session_id}"),
        }
    }

    fn catalog_tool(name: &str, side_effect: i32) -> ToolCatalogEntry {
        ToolCatalogEntry {
            tool_name: name.to_string(),
            command: "host".to_string(),
            entrypoint: name.to_string(),
            digest: String::new(),
            side_effect,
            skill_name: String::new(),
            approval_required: false,
            brings_outside_words: false,
        }
    }

    fn seed(session_id: &str, run_id: &str) -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .create_session(session_id, None, "vm", "ws", "storage-default")
            .expect("session");
        store
            .record_tool_catalog(
                session_id,
                &[
                    catalog_tool("jira_transition_issue", SideEffectClass::ReadOnly as i32),
                    catalog_tool("jira_search_issues", SideEffectClass::ReadOnly as i32),
                    catalog_tool("post_comment", SideEffectClass::MutableExternal as i32),
                ],
            )
            .expect("catalog");
        store
            .persist_run_spec(
                run_id,
                "{}",
                Some(session_id),
                AGENT,
                None,
                "User::\"tester\"",
            )
            .expect("bind");
        store
    }

    fn pin() -> PlaybookRunPin {
        PlaybookRunPin {
            urn: "urn:vam:playbook:local.vam.dev/acme/guards".to_string(),
            version: "1.0.0".to_string(),
            digest: "d".repeat(64),
        }
    }

    fn task(id: &str, after: &[&str], outcome: Option<&str>) -> PlaybookStep {
        PlaybookStep {
            id: id.to_string(),
            instruction: format!("do {id}"),
            after: after.iter().map(|token| (*token).to_string()).collect(),
            outcomes: outcome
                .map(|label| {
                    vec![StepOutcome {
                        label: label.to_string(),
                        ..Default::default()
                    }]
                })
                .unwrap_or_default(),
            ..Default::default()
        }
    }

    fn init(store: &SqliteWorkflowStore, run_id: &str, guard: PlaybookGuard) {
        store
            .init_playbook_run(
                run_id,
                &pin(),
                &PlaybookSpec {
                    steps: vec![
                        task("query", &[], None),
                        task("approve", &["query"], Some("approved")),
                    ],
                    guards: vec![guard],
                    activation: None,
                    ..Default::default()
                },
            )
            .expect("init playbook");
    }

    fn complete(store: &SqliteWorkflowStore, run_id: &str, step_id: &str, outcome: &str) {
        store
            .complete_playbook_step(
                run_id,
                step_id,
                &PlaybookStepCompletion {
                    outcome: outcome.to_string(),
                    output_json: None,
                    agent_summary: None,
                },
            )
            .expect("complete step");
    }

    fn call(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        session_id: &str,
        run_id: &str,
        tool_name: &str,
    ) -> ToolIntentResponse {
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease(session_id, run_id)),
                tool_name: tool_name.to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        )
    }

    fn message(response: &ToolIntentResponse) -> String {
        response
            .error
            .as_ref()
            .map(|err| err.message.clone())
            .unwrap_or_default()
    }

    fn transition_guard() -> PlaybookGuard {
        PlaybookGuard {
            tools: vec!["jira_transition_issue".to_string()],
            side_effects: vec![SideEffectClass::MutableExternal as i32],
            allowed_when: vec!["query:done".to_string(), "approve:approved".to_string()],
            // The call has no issue_key. args_within constrains a supplied
            // argument; omitting it is not a miss, so this still allows once
            // allowed_when holds.
            args_within: vec![GuardArgsWithin {
                argument: "issue_key".to_string(),
                within: "steps.approve.output.selected[*].key".to_string(),
            }],
        }
    }

    #[test]
    fn a_passed_guard_condition_is_named_without_a_value() {
        let view = PlaybookPepView {
            steps: vec![],
            guards: vec![transition_guard()],
        };
        let tool = "jira_transition_issue";
        let se = SideEffectClass::MutableExternal as i32;
        // A supplied constrained argument names the args_within condition.
        let with_arg = serde_json::json!({"issue_key": "SECRET-1"});
        let rule = playbook_guard_constraint(&view, tool, se, &with_arg).unwrap();
        assert_eq!(
            rule,
            "args_within issue_key in steps.approve.output.selected[*].key"
        );
        assert!(!rule.contains("SECRET"));
        // Without the argument the allowed_when condition is what gated it.
        let rule = playbook_guard_constraint(&view, tool, se, &serde_json::json!({})).unwrap();
        assert_eq!(rule, "allowed_when query:done");
        // An unguarded tool has no constraint.
        assert!(playbook_guard_constraint(&view, "read_file", 0, &serde_json::json!({})).is_none());
    }

    #[test]
    fn named_tool_and_side_effect_wait_for_allowed_when_even_when_cedar_allows() {
        let session_id = "sess-guard-allow";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-allow";
        let store = seed(session_id, run_id);
        init(&store, run_id, transition_guard());
        let ctx = ctx(session_id, PERMIT_TOOLS);

        let search = call(&ctx, &store, session_id, run_id, "jira_search_issues");
        assert_eq!(
            search.disposition,
            Disposition::Authorized as i32,
            "unguarded tool: {}",
            message(&search)
        );

        let blocked = call(&ctx, &store, session_id, run_id, "jira_transition_issue");
        assert_eq!(blocked.disposition, Disposition::Denied as i32);
        assert!(blocked.capability_token.is_none());
        assert_eq!(message(&blocked), "blocked until step `query` is `done`");

        let class_blocked = call(&ctx, &store, session_id, run_id, "post_comment");
        assert_eq!(class_blocked.disposition, Disposition::Denied as i32);
        assert_eq!(
            message(&class_blocked),
            "blocked until step `query` is `done`"
        );

        complete(&store, run_id, "query", "done");
        let waiting_on_approve = call(&ctx, &store, session_id, run_id, "jira_transition_issue");
        assert_eq!(waiting_on_approve.disposition, Disposition::Denied as i32);
        assert_eq!(
            message(&waiting_on_approve),
            "blocked until step `approve` is `approved`"
        );

        complete(&store, run_id, "approve", "approved");
        let allowed = call(&ctx, &store, session_id, run_id, "jira_transition_issue");
        assert_eq!(
            allowed.disposition,
            Disposition::Authorized as i32,
            "{}",
            message(&allowed)
        );
        assert!(allowed.capability_token.is_some());
        let class_allowed = call(&ctx, &store, session_id, run_id, "post_comment");
        assert_eq!(
            class_allowed.disposition,
            Disposition::Authorized as i32,
            "{}",
            message(&class_allowed)
        );
    }

    #[test]
    fn cedar_deny_stands_when_the_guard_allows() {
        let session_id = "sess-guard-cedar-deny";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-cedar-deny";
        let store = seed(session_id, run_id);
        init(&store, run_id, transition_guard());
        complete(&store, run_id, "query", "done");
        complete(&store, run_id, "approve", "approved");

        let policy = r#"
forbid (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"jira_transition_issue"
);
"#;
        let ctx = ctx(session_id, policy);
        let denied = call(&ctx, &store, session_id, run_id, "jira_transition_issue");
        assert_eq!(denied.disposition, Disposition::Denied as i32);
        assert!(denied.capability_token.is_none());
        let text = message(&denied);
        assert!(
            !text.contains("blocked until"),
            "guard must not replace a Cedar deny: {text}"
        );
        assert!(text.contains("denied") || text.contains("Deny"), "{text}");
    }

    #[test]
    fn cedar_policy_denies_from_context_playbook_step_state() {
        let policy = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"jira_search_issues"
);
forbid (
    principal,
    action == Action::"ExecuteTool",
    resource
)
when {
    context has playbook &&
    context.playbook.contains({id: "approve", state: "pending", outcome: ""})
};
"#;
        CedarPolicyEngine::from_default_schema(policy, PolicyMode::Enforce, 1)
            .expect("context.playbook must compile against the default schema");

        let session_id = "sess-guard-context";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-context";
        let store = seed(session_id, run_id);
        init(
            &store,
            run_id,
            PlaybookGuard {
                tools: vec![],
                side_effects: vec![],
                allowed_when: vec![],
                args_within: vec![],
            },
        );
        let ctx = ctx(session_id, policy);
        let denied = call(&ctx, &store, session_id, run_id, "jira_search_issues");
        assert_eq!(denied.disposition, Disposition::Denied as i32);
        assert!(
            !message(&denied).contains("blocked until"),
            "step-state deny is Cedar, not a guard: {}",
            message(&denied)
        );

        complete(&store, run_id, "query", "done");
        let allowed = call(&ctx, &store, session_id, run_id, "jira_search_issues");
        assert_eq!(
            allowed.disposition,
            Disposition::Authorized as i32,
            "approve is no longer pending: {}",
            message(&allowed)
        );
    }

    #[test]
    fn session_without_a_playbook_run_is_unchanged() {
        let session_id = "sess-guard-none";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-none";
        let store = seed(session_id, run_id);
        let ctx = ctx(session_id, PERMIT_TOOLS);
        let allowed = call(&ctx, &store, session_id, run_id, "jira_transition_issue");
        assert_eq!(
            allowed.disposition,
            Disposition::Authorized as i32,
            "{}",
            message(&allowed)
        );
        assert!(allowed.capability_token.is_some());
    }

    #[test]
    fn guard_denies_before_hitl_suspend_and_does_not_grant_it() {
        let policy = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"jira_transition_issue"
)
when {
    context has hitl_approved && context.hitl_approved == true
};
forbid (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"jira_transition_issue"
)
unless {
    context has hitl_approved && context.hitl_approved == true
};
"#;
        let session_id = "sess-guard-hitl";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-hitl";
        let store = seed(session_id, run_id);
        store
            .issue_lease(&lease(session_id, run_id))
            .expect("attempt");
        init(&store, run_id, transition_guard());
        let ctx = ctx(session_id, policy);

        let blocked = call(&ctx, &store, session_id, run_id, "jira_transition_issue");
        assert_eq!(blocked.disposition, Disposition::Denied as i32);
        assert!(blocked.approval_request_id.is_none());
        assert_eq!(message(&blocked), "blocked until step `query` is `done`");

        complete(&store, run_id, "query", "done");
        complete(&store, run_id, "approve", "approved");
        let suspended = call(&ctx, &store, session_id, run_id, "jira_transition_issue");
        assert_eq!(
            suspended.disposition,
            Disposition::Suspended as i32,
            "a satisfied guard must not grant the Cedar HITL deny: {}",
            message(&suspended)
        );
    }

    #[test]
    fn decisions_a_guard_denial_is_recorded_with_the_guard_as_the_rule() {
        let policy = r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"jira_transition_issue"
);
"#;
        let session_id = "sess-guard-record";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-record";
        let store = seed(session_id, run_id);
        store
            .issue_lease(&lease(session_id, run_id))
            .expect("attempt");
        init(&store, run_id, transition_guard());
        let ctx = ctx(session_id, policy);
        let blocked = call(&ctx, &store, session_id, run_id, "jira_transition_issue");
        assert_eq!(blocked.disposition, Disposition::Denied as i32);
        let rows = store.run_decisions(run_id).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].disposition, "denied");
        assert_eq!(rows[0].decided_by, "playbook_guard");
        assert_eq!(rows[0].deciding_scope, "playbook");
        assert_eq!(rows[0].deciding_rule, "allowed_when query:done");
    }

    const WITHIN: &str = "steps.approve.output.selected[*].key";

    fn scope_guard(args_within: Vec<GuardArgsWithin>) -> PlaybookGuard {
        PlaybookGuard {
            tools: vec!["jira_transition_issue".to_string()],
            allowed_when: vec!["approve:approved".to_string()],
            args_within,
            ..Default::default()
        }
    }

    fn issue_key_within() -> GuardArgsWithin {
        GuardArgsWithin {
            argument: "issue_key".to_string(),
            within: WITHIN.to_string(),
        }
    }

    fn within_denial() -> String {
        format!("blocked by guard: argument `issue_key` is not within `{WITHIN}`")
    }

    fn selection_gate() -> PlaybookStep {
        PlaybookStep {
            id: "approve".to_string(),
            kind: StepKind::Gate as i32,
            question: "Which issues should move?".to_string(),
            options: vec![
                StepOutcome {
                    label: "approved".to_string(),
                    ..Default::default()
                },
                StepOutcome {
                    label: "rejected".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    fn init_steps(
        store: &SqliteWorkflowStore,
        run_id: &str,
        steps: Vec<PlaybookStep>,
        guard: PlaybookGuard,
    ) {
        store
            .init_playbook_run(
                run_id,
                &pin(),
                &PlaybookSpec {
                    steps,
                    guards: vec![guard],
                    activation: None,
                    ..Default::default()
                },
            )
            .expect("init playbook");
    }

    fn submit_selection(store: &SqliteWorkflowStore, run_id: &str, response: &str) {
        store
            .decide_approval(
                &ResourceId {
                    urn: format!("{run_id}/gate/approve"),
                },
                &ResourceId {
                    urn: format!("urn:vam:token:local.vam.dev/acme/{run_id}"),
                },
                "SUBMITTED",
                "User::\"local\"",
                crate::users::LOCAL_USER_ID,
                None,
                None,
                None,
                Some(response),
            )
            .expect("submit gate");
    }

    fn call_issue(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        session_id: &str,
        run_id: &str,
        issue_key: Option<&str>,
    ) -> ToolIntentResponse {
        let arguments = issue_key.map(|key| {
            let mut fields = prost_types::Struct::default();
            fields.fields.insert(
                "issue_key".to_string(),
                prost_types::Value {
                    kind: Some(prost_types::value::Kind::StringValue(key.to_string())),
                },
            );
            fields
        });
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease(session_id, run_id)),
                tool_name: "jira_transition_issue".to_string(),
                arguments,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        )
    }

    fn selected(keys: &[&str]) -> String {
        let items: Vec<String> = keys
            .iter()
            .map(|key| format!(r#"{{"key":"{key}"}}"#))
            .collect();
        format!(
            r#"{{"option":"approved","selected":[{}]}}"#,
            items.join(",")
        )
    }

    #[test]
    fn selection_gate_output_limits_a_later_tool_argument() {
        let session_id = "sess-guard-within";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-within";
        let store = seed(session_id, run_id);
        init_steps(
            &store,
            run_id,
            vec![selection_gate()],
            scope_guard(vec![issue_key_within()]),
        );
        let ctx = ctx(session_id, PERMIT_TOOLS);

        let early = call_issue(&ctx, &store, session_id, run_id, Some("PROJ-1"));
        assert_eq!(early.disposition, Disposition::Denied as i32);
        assert_eq!(
            message(&early),
            "blocked until step `approve` is `approved`"
        );

        submit_selection(&store, run_id, &selected(&["PROJ-1", "PROJ-2"]));

        let inside = call_issue(&ctx, &store, session_id, run_id, Some("PROJ-1"));
        assert_eq!(
            inside.disposition,
            Disposition::Authorized as i32,
            "{}",
            message(&inside)
        );
        assert!(inside.capability_token.is_some());

        let second = call_issue(&ctx, &store, session_id, run_id, Some("PROJ-2"));
        assert_eq!(
            second.disposition,
            Disposition::Authorized as i32,
            "[*] matches an element: {}",
            message(&second)
        );

        let outside = call_issue(&ctx, &store, session_id, run_id, Some("OTHER"));
        assert_eq!(outside.disposition, Disposition::Denied as i32);
        assert!(outside.capability_token.is_none());
        assert_eq!(message(&outside), within_denial());
    }

    #[test]
    fn cedar_deny_wins_when_the_argument_is_inside_the_set() {
        let session_id = "sess-guard-within-cedar";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-within-cedar";
        let store = seed(session_id, run_id);
        init_steps(
            &store,
            run_id,
            vec![selection_gate()],
            scope_guard(vec![issue_key_within()]),
        );
        submit_selection(&store, run_id, &selected(&["PROJ-1"]));

        let policy = r#"
forbid (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"jira_transition_issue"
);
"#;
        let ctx = ctx(session_id, policy);
        let denied = call_issue(&ctx, &store, session_id, run_id, Some("PROJ-1"));
        assert_eq!(denied.disposition, Disposition::Denied as i32);
        assert!(denied.capability_token.is_none());
        let text = message(&denied);
        assert!(
            !text.contains("not within"),
            "an in-set argument must not turn a Cedar deny into a guard miss: {text}"
        );
        assert!(text.contains("denied") || text.contains("Deny"), "{text}");
    }

    #[test]
    fn missing_or_non_array_output_denies_the_argument() {
        let session_id = "sess-guard-within-miss";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-within-miss";
        let store = seed(session_id, run_id);
        init_steps(
            &store,
            run_id,
            vec![task("approve", &[], Some("approved"))],
            scope_guard(vec![issue_key_within()]),
        );
        let permit = ctx(session_id, PERMIT_TOOLS);
        complete(&store, run_id, "approve", "approved");

        let missing = call_issue(&permit, &store, session_id, run_id, Some("PROJ-1"));
        assert_eq!(missing.disposition, Disposition::Denied as i32);
        assert_eq!(message(&missing), within_denial());

        let session_id = "sess-guard-within-shape";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-within-shape";
        let store = seed(session_id, run_id);
        init_steps(
            &store,
            run_id,
            vec![task("approve", &[], Some("approved"))],
            scope_guard(vec![issue_key_within()]),
        );
        store
            .complete_playbook_step(
                run_id,
                "approve",
                &PlaybookStepCompletion {
                    outcome: "approved".to_string(),
                    output_json: Some(r#"{"selected":{"key":"PROJ-1"}}"#.to_string()),
                    agent_summary: None,
                },
            )
            .expect("complete");
        let shaped = ctx(session_id, PERMIT_TOOLS);
        let non_array = call_issue(&shaped, &store, session_id, run_id, Some("PROJ-1"));
        assert_eq!(non_array.disposition, Disposition::Denied as i32);
        assert_eq!(message(&non_array), within_denial());
    }

    #[test]
    fn empty_args_within_stays_a_condition_only_guard() {
        let session_id = "sess-guard-within-empty";
        let run_id = "urn:vam:run:local.vam.dev/acme/guard-within-empty";
        let store = seed(session_id, run_id);
        init_steps(
            &store,
            run_id,
            vec![task("approve", &[], Some("approved"))],
            scope_guard(vec![]),
        );
        complete(&store, run_id, "approve", "approved");
        let ctx = ctx(session_id, PERMIT_TOOLS);
        let allowed = call_issue(&ctx, &store, session_id, run_id, Some("OTHER"));
        assert_eq!(
            allowed.disposition,
            Disposition::Authorized as i32,
            "{}",
            message(&allowed)
        );
        assert!(allowed.capability_token.is_some());
    }
}

#[cfg(test)]
pub(crate) mod permissions_mode_tests {
    use super::*;
    use crate::session::{builtin_tool_catalog, ToolCatalogEntry};
    use crate::session_targets::{assemble_session_targets, PlannedMcpTool, LEGACY_LOCKED_REASON};
    use crate::users::LOCAL_USER_ID;
    use vam_security::{CedarPolicyEngine, PolicyMode};
    use vam_spec::v1::{
        agent_spec::InstructionSource, AgentPermissions, AgentSpec, ExecutionLease,
        PermissionDecision, PermissionRule, ResourceId, ResourceRef, RunSpec, ToolDefault,
        ToolIntentRequest, ToolPermissions, Version,
    };

    pub(crate) const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/perm-agent";
    pub(crate) const SESSION: &str = "sess-perm";
    pub(crate) const RUN: &str = "urn:vam:run:local.vam.dev/acme/perm-run";
    pub(crate) const MCP_TOOL: &str = "atlassian__create_issue";

    pub(crate) fn rid(urn: &str) -> ResourceId {
        ResourceId {
            urn: urn.to_string(),
        }
    }

    pub(crate) fn release_ver() -> Version {
        Version {
            major: 1,
            minor: 1,
            ..Default::default()
        }
    }

    pub(crate) fn draft_ver() -> Version {
        Version {
            major: 1,
            prerelease: "draft".to_string(),
            ..Default::default()
        }
    }

    pub(crate) fn permissions(rules: &[(&str, PermissionDecision)]) -> AgentPermissions {
        AgentPermissions {
            tools: Some(ToolPermissions {
                default: ToolDefault::BySideEffect as i32,
                rules: rules
                    .iter()
                    .map(|(target, decision)| PermissionRule {
                        target: target.to_string(),
                        decision: *decision as i32,
                    })
                    .collect(),
            }),
            ..Default::default()
        }
    }

    pub(crate) fn agent(permissions: Option<AgentPermissions>) -> AgentSpec {
        // Draft publish (AX-5.6a) fills permission defaults into an agent with
        // neither `permissions` nor a legacy policy, so the legacy fixture
        // carries a `capability_policy`, as a real legacy draft does.
        let capability_policy = permissions
            .is_none()
            .then(|| vam_spec::v1::CapabilityPolicyRef {
                security_profile_name: "restricted-egress".to_string(),
                ..Default::default()
            });
        AgentSpec {
            resource_id: Some(rid(AGENT)),
            display_name: "Permissions agent".to_string(),
            description: "test".to_string(),
            role: "assistant".to_string(),
            instruction_source: Some(InstructionSource::SystemInstructions("x".to_string())),
            permissions,
            capability_policy,
            allow_any_playbook: true,
            ..Default::default()
        }
    }

    fn tool(
        name: &str,
        command: &str,
        skill: &str,
        side_effect: i32,
        ask: bool,
    ) -> ToolCatalogEntry {
        ToolCatalogEntry {
            tool_name: name.to_string(),
            command: command.to_string(),
            entrypoint: name.to_string(),
            digest: String::new(),
            side_effect,
            skill_name: skill.to_string(),
            approval_required: ask,
            brings_outside_words: false,
        }
    }

    pub(crate) fn catalog() -> Vec<ToolCatalogEntry> {
        let mut catalog = builtin_tool_catalog();
        catalog.push(tool("jira_search", "bun", "jira", 1, false));
        catalog.push(tool("jira_create_issue", "bun", "jira", 2, true));
        catalog.push(tool(MCP_TOOL, "host", "", 3, false));
        catalog.push(crate::notifications_tool::catalog_entry());
        catalog.push(crate::delegation::catalog_entry());
        catalog.push(crate::ask_person::catalog_entry());
        catalog.push(crate::request_reply::catalog_entry(
            crate::request_reply::Tool::Reply,
        ));
        catalog.push(crate::request_reply::catalog_entry(
            crate::request_reply::Tool::Decline,
        ));
        catalog.push(crate::memory_tool::catalog_entry());
        catalog.push(crate::page_publish::catalog_entry());
        catalog.push(remember_entry());
        catalog
    }

    /// The memory broker's `remember` as the session catalog carries it (`hsp_store`).
    fn remember_entry() -> ToolCatalogEntry {
        ToolCatalogEntry {
            entrypoint: REMEMBER_ENTRYPOINT.to_string(),
            ..tool("remember", "host", "", 2, false)
        }
    }

    pub(crate) fn mcp_plan() -> Vec<PlannedMcpTool> {
        vec![PlannedMcpTool {
            connection_id: "atlassian".to_string(),
            server_url: "https://mcp.atlassian.com/".to_string(),
            vendor_tool: "create_issue".to_string(),
            guest_name: MCP_TOOL.to_string(),
            side_effect: 3,
            ask: false,
        }]
    }

    pub(crate) fn lease() -> ExecutionLease {
        ExecutionLease {
            run_id: Some(rid(RUN)),
            step_id: "step-1".to_string(),
            attempt_id: Some(rid("urn:vam:attempt:local.vam.dev/acme/perm")),
            lease_id: Some(rid("urn:vam:lease:local.vam.dev/acme/perm")),
            lifecycle_generation: 1,
            fencing_token: vec![1],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: "idem-perm".to_string(),
        }
    }

    /// A session whose run pins `pinned` (draft or release) of an agent with `permissions`.
    pub(crate) fn setup(
        permissions: Option<AgentPermissions>,
        pinned: Version,
    ) -> SqliteWorkflowStore {
        setup_agent(agent(permissions), pinned, None)
    }

    /// [`setup`] for any spec of the agent, with `policy` (URN and Cedar) in the catalog.
    pub(crate) fn setup_agent(
        spec: AgentSpec,
        pinned: Version,
        policy: Option<(&str, &str)>,
    ) -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        if let Some((urn, cedar)) = policy {
            store.put_policy(urn, cedar).expect("policy");
        }
        store
            .create_session(SESSION, None, "vm", "ws", "storage-default")
            .expect("session");
        store
            .publish_agent_draft_with_owner(&spec, LOCAL_USER_ID)
            .expect("draft");
        if pinned.prerelease.is_empty() {
            store.release_agent(AGENT, &pinned).expect("release");
        }
        let spec = RunSpec {
            run_id: Some(rid(RUN)),
            agent_ref: Some(ResourceRef {
                resource_id: Some(rid(AGENT)),
                version: Some(pinned),
                ..Default::default()
            }),
            ..Default::default()
        };
        let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).expect("json");
        store
            .persist_run_spec_with_owner(
                RUN,
                &json,
                Some(SESSION),
                AGENT,
                None,
                "User::\"local\"",
                LOCAL_USER_ID,
            )
            .expect("run");
        store.issue_lease(&lease()).expect("lease");
        store
            .record_tool_catalog(SESSION, &catalog())
            .expect("catalog");
        assemble_session_targets(&store, SESSION, &catalog(), &mcp_plan()).expect("assemble");
        store
    }

    /// Puts the run in the owner's chat and screens it, as a start does.
    pub(crate) fn screen_in_own_chat(store: &SqliteWorkflowStore) {
        let space = store
            .create_space(LOCAL_USER_ID, Some(AGENT), "s", "run", None)
            .expect("space")
            .space_id;
        let thread = store
            .create_thread(LOCAL_USER_ID, &space, "t", "run")
            .expect("thread")
            .thread_id;
        store
            .connection
            .lock()
            .expect("lock")
            .execute(
                "UPDATE runs SET spec_json = \
                 json_set(spec_json, '$.spaceId', ?1, '$.threadId', ?2) WHERE run_id = ?3",
                rusqlite::params![space, thread, RUN],
            )
            .expect("spec");
        crate::whose_words::screen_run(store, RUN, &[], true);
    }

    pub(crate) fn context(store: &SqliteWorkflowStore) -> SessionSecurityContext {
        context_of(store, SESSION)
    }

    pub(crate) fn context_of(
        store: &SqliteWorkflowStore,
        session_id: &str,
    ) -> SessionSecurityContext {
        let resolved = resolve_session_policy(store, session_id, Some(AGENT)).expect("resolve");
        CedarPolicyEngine::from_default_schema(&resolved.cedar, PolicyMode::Enforce, 1)
            .expect("composed policy compiles");
        SessionSecurityContext::new(
            session_id.to_string(),
            AGENT.to_string(),
            &resolved.cedar,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("context")
        .with_policy_mode(resolved.mode)
    }

    pub(crate) fn call(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        name: &str,
    ) -> ToolIntentResponse {
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: name.to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        )
    }

    /// A call as the guest makes it, presenting `digest` as the script digest.
    fn call_presenting(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        name: &str,
        digest: &str,
    ) -> ToolIntentResponse {
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: name.to_string(),
                arguments: None,
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: digest.to_string(),
                }),
                call_id: String::new(),
            },
        )
    }

    fn read_file_call(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
    ) -> ToolIntentResponse {
        let mut args = prost_types::Struct::default();
        args.fields.insert(
            "path".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue(
                    "/mnt/drive9/workspace/notes.txt".to_string(),
                )),
            },
        );
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: "read_file".to_string(),
                arguments: Some(args),
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: vam_spec::validation::builtin_tool_digest("read_file"),
                }),
                call_id: String::new(),
            },
        )
    }

    pub(crate) fn pending_stamp(store: &SqliteWorkflowStore) -> (String, i64, String) {
        let connection = store.connection.lock().unwrap();
        connection
            .query_row(
                "SELECT target, always_offered, locked_reason FROM hitl_pending WHERE session_id = ?1",
                [SESSION],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("pending row")
    }

    // ---- ask_person (ask-colleague AC1) ----

    fn ask_args(to: &str, message: &str) -> prost_types::Struct {
        crate::ask_person::test_support::args(to, message)
    }

    fn ask_script_digest() -> vam_spec::v1::Digest {
        vam_spec::v1::Digest {
            algorithm: 1,
            hex_hash: vam_spec::validation::host_tool_digest("ask_person"),
        }
    }

    pub(crate) fn ask_call(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        to: &str,
        message: &str,
    ) -> ToolIntentResponse {
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: "ask_person".to_string(),
                arguments: Some(ask_args(to, message)),
                arguments_digest: None,
                script_digest: Some(ask_script_digest()),
                call_id: "call-ask".to_string(),
            },
        )
    }

    /// TB-R25: the resumed call is made from the requested args, so they carry the `step` the
    /// model named. Without it the digest of the resumed call differs from the one the person
    /// approved and the run parks on a second card.
    #[test]
    fn an_ask_person_card_keeps_step_in_the_requested_args() {
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        let mut args = ask_args("ada", "Please send the figures");
        args.fields.insert(
            "step".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue("1".to_string())),
            },
        );
        let request = ToolIntentRequest {
            lease: Some(lease()),
            tool_name: "ask_person".to_string(),
            arguments: Some(args),
            arguments_digest: None,
            script_digest: Some(ask_script_digest()),
            call_id: "call-ask".to_string(),
        };
        let digest = vam_spec::canonical_args_digest(request.arguments.as_ref()).unwrap();
        let outcome = ctx.gate_ask_person(
            &store,
            &request,
            &digest,
            DecisionOutcome::Allow {
                matching_policies: vec![],
            },
            false,
        );
        assert!(
            matches!(outcome, Ok(DecisionOutcome::Suspend { .. })),
            "{outcome:?}"
        );
        let requested: String = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT requested_args_json FROM hitl_pending WHERE tool_name = 'ask_person'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&requested).unwrap();
        assert_eq!(value["step"], "1", "{requested}");
        // The resumed call sends these fields as protobuf, whose canonical form sorts the keys.
        let sorted: std::collections::BTreeMap<_, _> =
            value.as_object().unwrap().clone().into_iter().collect();
        assert_eq!(
            crate::events::args_digest_from_json(&serde_json::to_value(sorted).unwrap()),
            digest,
            "the requested args digest to what the person approved: {requested}"
        );
    }

    /// A draft run by its owner (so a generic card WOULD offer "always") whose agent has the
    /// given rules, with `ada` tagged in its task.
    pub(crate) fn ask_world(rules: &[(&str, PermissionDecision)]) -> SqliteWorkflowStore {
        let store = setup(Some(permissions(rules)), draft_ver());
        crate::ask_person::test_support::seed_people(&store);
        crate::ask_person::test_support::seed_run_place(&store, RUN, LOCAL_USER_ID, &["ada"]);
        store
    }

    pub(crate) fn pending_count(store: &SqliteWorkflowStore) -> i64 {
        store
            .connection
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM hitl_pending", [], |r| r.get(0))
            .unwrap()
    }

    fn denial_text(response: &ToolIntentResponse) -> String {
        response
            .error
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_default()
    }

    /// The card of an `ask_person` call is the host's own and is forced: whatever the policy
    /// says, it names the person and the exact text, offers no "always", can be amended in
    /// nothing, and an allow can never skip it (AC-R33).
    pub(crate) fn ask_person_card_is_forced_whatever_the_policy() {
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        assert!(ctx
            .advertised_tool_names(&store)
            .contains(&"ask_person".to_string()));
        let response = ask_call(&ctx, &store, "ada", "Please send the figures");
        assert_eq!(response.disposition, Disposition::Suspended as i32);
        let (target, always, reason) = pending_stamp(&store);
        assert_eq!(target, "builtin:ask_person");
        assert_eq!(
            always, 0,
            "an owner's draft run still gets no Always: {reason}"
        );
        assert_eq!(reason, crate::ask_person::LOCKED_REASON);
        let (message, schema): (String, String) = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT approval_message, amendable_schema_json FROM hitl_pending",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(message, "To Ada Rao (@ada)\n\nPlease send the figures");
        assert_eq!(schema.trim(), "{}", "nothing on the card can be amended");

        // The gate on a Cedar-allowed call (a policy `allow`) still parks on the card.
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        let request = ToolIntentRequest {
            lease: Some(lease()),
            tool_name: "ask_person".to_string(),
            arguments: Some(ask_args("ada", "Please send the figures")),
            arguments_digest: None,
            script_digest: Some(ask_script_digest()),
            call_id: "call-ask".to_string(),
        };
        let digest = vam_spec::canonical_args_digest(request.arguments.as_ref()).unwrap();
        let allowed = DecisionOutcome::Allow {
            matching_policies: vec![],
        };
        let outcome = ctx.gate_ask_person(&store, &request, &digest, allowed.clone(), false);
        assert!(
            matches!(outcome, Ok(DecisionOutcome::Suspend { .. })),
            "{outcome:?}"
        );
        let (_, always, _) = pending_stamp(&store);
        assert_eq!(always, 0);
        // Only a one-time grant for this exact digest lets it through, and it is spendable.
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        let other =
            ctx.gate_ask_person(&store, &request, "not-this-digest", allowed.clone(), false);
        assert!(matches!(other, Ok(DecisionOutcome::Suspend { .. })));
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO hitl_grants (session_id, tool_name, args_digest) VALUES (?1, 'ask_person', ?2)",
                rusqlite::params![SESSION, digest],
            )
            .unwrap();
        assert!(ctx
            .gate_ask_person(&store, &request, &digest, allowed.clone(), false)
            .is_ok_and(|outcome| outcome.is_allowed()));
        store.delete_hitl_grant(SESSION, "ask_person", &digest);
        assert!(!store.has_hitl_grant(SESSION, "ask_person", &digest));

        // An `allow` rule never offers the tool (and release refuses it): it is denied with no
        // card, never allowed without one. So is a `deny` rule.
        for decision in [PermissionDecision::Allow, PermissionDecision::Deny] {
            let store = ask_world(&[("builtin:ask_person", decision)]);
            let ctx = context(&store);
            assert!(!ctx
                .advertised_tool_names(&store)
                .contains(&"ask_person".to_string()));
            let response = ask_call(&ctx, &store, "ada", "Please send the figures");
            assert_eq!(response.disposition, Disposition::Denied as i32);
            assert_eq!(pending_count(&store), 0);
        }
    }

    #[test]
    fn an_ask_person_refusal_shows_no_card() {
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        // Bob exists and has an assistant but was not tagged in this task.
        let response = ask_call(&ctx, &store, "bob", "Please send the figures");
        assert_eq!(response.disposition, Disposition::Denied as i32);
        assert!(
            denial_text(&response).starts_with("recipient_not_mentioned:"),
            "{}",
            denial_text(&response)
        );
        assert_eq!(pending_count(&store), 0);
        // Tagged but with no assistant, and an over-long message: refused, no card.
        crate::ask_person::test_support::seed_run_place(
            &store,
            RUN,
            LOCAL_USER_ID,
            &["ada", "nora"],
        );
        let response = ask_call(&ctx, &store, "nora", "Please send the figures");
        assert!(denial_text(&response).starts_with("recipient_no_assistant:"));
        let response = ask_call(&ctx, &store, "ada", &"x".repeat(5000));
        assert!(denial_text(&response).starts_with("request_invalid:"));
        assert_eq!(pending_count(&store), 0);
        // A run a person did not start is refused before anything else.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET source = 'delegate:urn:parent' WHERE run_id = ?1",
                [RUN],
            )
            .unwrap();
        let response = ask_call(&ctx, &store, "ada", "Please send the figures");
        assert!(denial_text(&response).starts_with("request_not_from_person:"));
        assert_eq!(pending_count(&store), 0);
        // Nothing was stored by any of it.
        let requests: i64 = store
            .connection
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0))
            .unwrap();
        assert_eq!(requests, 0);
    }

    pub(crate) fn ask_grant_request(message: &str) -> (ToolIntentRequest, String) {
        let request = ToolIntentRequest {
            lease: Some(lease()),
            tool_name: "ask_person".to_string(),
            arguments: Some(ask_args("ada", message)),
            arguments_digest: None,
            script_digest: Some(ask_script_digest()),
            call_id: "call-ask".to_string(),
        };
        let digest = vam_spec::canonical_args_digest(request.arguments.as_ref()).unwrap();
        (request, digest)
    }

    fn give_ask_grant(store: &SqliteWorkflowStore, session: &str, tool: &str, digest: &str) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO hitl_grants (session_id, tool_name, args_digest) VALUES (?1, ?2, ?3)",
                rusqlite::params![session, tool, digest],
            )
            .unwrap();
    }

    pub(crate) fn allow_outcome() -> DecisionOutcome {
        DecisionOutcome::Allow {
            matching_policies: vec![],
        }
    }

    /// The one-time approval is spent at the gate when it lets the call through: the same text
    /// sent again parks on a new card.
    #[test]
    fn ask_person_grant_is_spent_at_the_gate() {
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        let (request, digest) = ask_grant_request("Please send the figures");
        give_ask_grant(&store, SESSION, "ask_person", &digest);
        assert!(ctx
            .gate_ask_person(&store, &request, &digest, allow_outcome(), false)
            .is_ok_and(|outcome| outcome.is_allowed()));
        assert!(!store.has_hitl_grant(SESSION, "ask_person", &digest));
        let again = ctx.gate_ask_person(&store, &request, &digest, allow_outcome(), false);
        assert!(
            matches!(again, Ok(DecisionOutcome::Suspend { .. })),
            "{again:?}"
        );
        assert_eq!(pending_count(&store), 1);
    }

    /// A check that fails when the call resumes after Allow denies, and leaves no grant for a
    /// later identical call to skip the card with.
    #[test]
    fn a_denied_ask_person_after_allow_leaves_no_grant() {
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        let (request, digest) = ask_grant_request("Please send the figures");
        give_ask_grant(&store, SESSION, "ask_person", &digest);
        // Ada is no longer tagged when the call resumes.
        crate::ask_person::test_support::seed_run_place(&store, RUN, LOCAL_USER_ID, &["bob"]);
        let denied = ctx.gate_ask_person(&store, &request, &digest, allow_outcome(), false);
        assert!(denied.is_err(), "{denied:?}");
        assert!(!store.has_hitl_grant(SESSION, "ask_person", &digest));
        // Tagged again, the identical call asks anew: no card is skipped.
        crate::ask_person::test_support::seed_run_place(&store, RUN, LOCAL_USER_ID, &["ada"]);
        let response = ask_call(&ctx, &store, "ada", "Please send the figures");
        assert_eq!(response.disposition, Disposition::Suspended as i32);
        assert_eq!(pending_count(&store), 1);
    }

    /// A resume moves an `ask_person` approval to the new session and no further: the parked
    /// session no longer holds it, and once the gate has spent it nothing is left to carry into
    /// the next resume. Other tools' grants are still copied.
    #[test]
    fn a_resumed_session_does_not_inherit_an_ask_person_grant() {
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let (request, digest) = ask_grant_request("Please send the figures");
        give_ask_grant(&store, SESSION, "ask_person", &digest);
        give_ask_grant(&store, SESSION, "write_file", "other-digest");
        store
            .copy_session_hitl_grants(SESSION, "sess-resumed")
            .unwrap();
        assert!(store.has_hitl_grant("sess-resumed", "write_file", "other-digest"));
        assert!(store.has_hitl_grant("sess-resumed", "ask_person", &digest));
        assert!(
            !store.has_hitl_grant(SESSION, "ask_person", &digest),
            "the approval lives in one session only"
        );
        // A second resume of the parked session carries no ask_person grant forward.
        store
            .copy_session_hitl_grants(SESSION, "sess-second")
            .unwrap();
        assert!(!store.has_hitl_grant("sess-second", "ask_person", &digest));
        // The resumed session's gate spends it; a later resume carries nothing.
        let mut ctx = context(&store);
        ctx.session_id = "sess-resumed".to_string();
        assert!(ctx
            .gate_ask_person(&store, &request, &digest, allow_outcome(), false)
            .is_ok_and(|outcome| outcome.is_allowed()));
        store
            .copy_session_hitl_grants("sess-resumed", "sess-third")
            .unwrap();
        assert!(!store.has_hitl_grant("sess-third", "ask_person", &digest));
    }

    // ---- request_reply and request_decline (ask-colleague AC2) ----

    use crate::request_reply::{self, Tool};

    static REPLY_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

    fn reply_args(tool: Tool, body: &str) -> prost_types::Struct {
        request_reply::test_support::args(tool, body)
    }

    pub(crate) fn reply_request(tool: Tool, body: &str) -> (ToolIntentRequest, String) {
        let request = ToolIntentRequest {
            lease: Some(lease()),
            tool_name: tool.name().to_string(),
            arguments: Some(reply_args(tool, body)),
            arguments_digest: None,
            script_digest: Some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: vam_spec::validation::host_tool_digest(tool.name()),
            }),
            call_id: format!(
                "call-reply-{}",
                REPLY_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            ),
        };
        let digest = vam_spec::canonical_args_digest(request.arguments.as_ref()).unwrap();
        (request, digest)
    }

    fn reply_call(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        tool: Tool,
        body: &str,
    ) -> ToolIntentResponse {
        ctx.handle_tool_intent_request(store, reply_request(tool, body).0)
    }

    /// A draft run of its owner (so a generic card WOULD offer "always"), who is the recipient
    /// of an open request whose thread the run is in, whose agent has the given rules.
    pub(crate) fn reply_world(
        rules: &[(&str, PermissionDecision)],
    ) -> (SqliteWorkflowStore, String) {
        let store = setup(Some(permissions(rules)), draft_ver());
        crate::ask_person::test_support::seed_people(&store);
        let (id, space, thread) =
            request_reply::test_support::seed_request_to(&store, LOCAL_USER_ID, AGENT);
        request_reply::test_support::place_run(&store, RUN, LOCAL_USER_ID, &space, &thread);
        (store, id)
    }

    pub(crate) const BOTH_ASK: [(&str, PermissionDecision); 2] = [
        ("builtin:request_reply", PermissionDecision::Ask),
        ("builtin:request_decline", PermissionDecision::Ask),
    ];

    /// The card of either tool is the host's own and is forced: whatever the policy says, it
    /// names the asker and the exact text, offers no "always", can be amended in nothing, and
    /// an allow can never skip it (AC-R46).
    pub(crate) fn reply_cards_are_forced_whatever_the_policy() {
        for (tool, want_prefix, body, want_tail) in [
            (
                Tool::Reply,
                "Reply to asker (@asker)",
                "Done, see the folder",
                "Done, see the folder",
            ),
            (
                Tool::Decline,
                "Decline the request from asker (@asker)",
                "Not this week",
                "Not this week",
            ),
        ] {
            let (store, _) = reply_world(&BOTH_ASK);
            let ctx = context(&store);
            assert!(ctx
                .advertised_tool_names(&store)
                .contains(&tool.name().to_string()));
            let response = reply_call(&ctx, &store, tool, body);
            assert_eq!(response.disposition, Disposition::Suspended as i32);
            let (target, always, reason) = pending_stamp(&store);
            assert_eq!(target, tool.target());
            assert_eq!(
                always, 0,
                "an owner's draft run still gets no Always: {reason}"
            );
            assert_eq!(reason, request_reply::LOCKED_REASON);
            let (message, schema): (String, String) = store
                .connection
                .lock()
                .unwrap()
                .query_row(
                    "SELECT approval_message, amendable_schema_json FROM hitl_pending",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(message, format!("{want_prefix}\n\n{want_tail}"));
            assert_eq!(schema.trim(), "{}", "nothing on the card can be amended");

            // The gate on a Cedar-allowed call still parks on the card; only a one-time grant
            // for this exact digest lets it through.
            let (store, _) = reply_world(&BOTH_ASK);
            let ctx = context(&store);
            let (request, digest) = reply_request(tool, body);
            let outcome =
                ctx.gate_reply_tools(&store, &request, tool, &digest, allow_outcome(), false);
            assert!(
                matches!(outcome, Ok(DecisionOutcome::Suspend { .. })),
                "{outcome:?}"
            );
            let (_, always, _) = pending_stamp(&store);
            assert_eq!(always, 0);
            let (store, _) = reply_world(&BOTH_ASK);
            let ctx = context(&store);
            let other = ctx.gate_reply_tools(
                &store,
                &request,
                tool,
                "not-this-digest",
                allow_outcome(),
                false,
            );
            assert!(
                matches!(other, Ok(DecisionOutcome::Suspend { .. })),
                "{other:?}"
            );

            // An `allow` or a `deny` rule never offers the tool: denied with no card.
            for decision in [PermissionDecision::Allow, PermissionDecision::Deny] {
                let (store, _) = reply_world(&[(tool.target(), decision)]);
                let ctx = context(&store);
                assert!(!ctx
                    .advertised_tool_names(&store)
                    .contains(&tool.name().to_string()));
                let response = reply_call(&ctx, &store, tool, body);
                assert_eq!(response.disposition, Disposition::Denied as i32);
                assert_eq!(pending_count(&store), 0);
            }
        }
        // A decline with no reason says so on the card.
        let (store, _) = reply_world(&BOTH_ASK);
        let ctx = context(&store);
        let response = ctx.handle_tool_intent_request(
            &store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: "request_decline".to_string(),
                arguments: Some(prost_types::Struct::default()),
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: vam_spec::validation::host_tool_digest("request_decline"),
                }),
                call_id: "call-decline-none".to_string(),
            },
        );
        assert_eq!(response.disposition, Disposition::Suspended as i32);
        let message: String = store
            .connection
            .lock()
            .unwrap()
            .query_row("SELECT approval_message FROM hitl_pending", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(message.ends_with("\n\nNo reason given"), "{message}");
    }

    #[test]
    fn a_reply_tool_refusal_shows_no_card() {
        let (store, id) = reply_world(&BOTH_ASK);
        let ctx = context(&store);
        // An empty text and an over-long one: refused, no card.
        for bad in ["", "   ", &"x".repeat(9000)] {
            let response = reply_call(&ctx, &store, Tool::Reply, bad);
            assert_eq!(response.disposition, Disposition::Denied as i32);
            assert!(denial_text(&response).starts_with("request_invalid:"));
        }
        let response = reply_call(&ctx, &store, Tool::Decline, &"x".repeat(501));
        assert!(denial_text(&response).starts_with("request_invalid:"));
        assert_eq!(pending_count(&store), 0);
        // A run a person did not start is refused before the request is even looked at.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET source = 'report:urn:x' WHERE run_id = ?1",
                [RUN],
            )
            .unwrap();
        let response = reply_call(&ctx, &store, Tool::Reply, "Done");
        assert!(denial_text(&response).starts_with("request_not_from_person:"));
        store
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE runs SET source = NULL WHERE run_id = ?1", [RUN])
            .unwrap();
        // A closed request: refused, no card (even with the grant of an earlier Allow).
        crate::requests::end_request(&store, &id, crate::requests::End::Closed).unwrap();
        let (request, digest) = reply_request(Tool::Reply, "Done");
        give_ask_grant(&store, SESSION, "request_reply", &digest);
        let denied = ctx.gate_reply_tools(
            &store,
            &request,
            Tool::Reply,
            &digest,
            allow_outcome(),
            false,
        );
        assert!(denied.is_err(), "{denied:?}");
        let response = reply_call(&ctx, &store, Tool::Reply, "Done");
        assert!(denial_text(&response).starts_with("request_closed:"));
        assert_eq!(pending_count(&store), 0);
        // An ordinary thread of the same owner has no request.
        let ordinary = store
            .default_space(
                LOCAL_USER_ID,
                Some(crate::ask_person::test_support::PLAIN),
                crate::spaces::DefaultKind::Released,
                "Plain",
            )
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO threads (space_id, thread_id, label, state, created_via, created_at) \
                 VALUES (?1, 'th_plain', 't', 'live', 'api', 1)",
                [&ordinary.space_id],
            )
            .unwrap();
        request_reply::test_support::place_run(
            &store,
            RUN,
            LOCAL_USER_ID,
            &ordinary.space_id,
            "th_plain",
        );
        let response = reply_call(&ctx, &store, Tool::Decline, "no");
        assert!(denial_text(&response).starts_with("not_a_request_thread:"));
        assert_eq!(pending_count(&store), 0);
        // Nothing was ended by any of it.
        let ended: i64 = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM requests WHERE state IN ('replied','declined')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ended, 0);
    }

    /// The one-time approval is spent at the gate when it lets the call through, for each tool:
    /// the same text sent again parks on a new card.
    #[test]
    fn reply_tool_grant_is_spent_at_the_gate() {
        for (tool, body) in [(Tool::Reply, "Done"), (Tool::Decline, "Not now")] {
            let (store, _) = reply_world(&BOTH_ASK);
            let ctx = context(&store);
            let (request, digest) = reply_request(tool, body);
            give_ask_grant(&store, SESSION, tool.name(), &digest);
            assert!(ctx
                .gate_reply_tools(&store, &request, tool, &digest, allow_outcome(), false)
                .is_ok_and(|outcome| outcome.is_allowed()));
            assert!(!store.has_hitl_grant(SESSION, tool.name(), &digest));
            let again =
                ctx.gate_reply_tools(&store, &request, tool, &digest, allow_outcome(), false);
            assert!(
                matches!(again, Ok(DecisionOutcome::Suspend { .. })),
                "{again:?}"
            );
            assert_eq!(pending_count(&store), 1);
        }
    }

    /// A check that fails when the call resumes after Allow denies, and leaves no grant for a
    /// later identical call to skip the card with.
    #[test]
    fn a_denied_reply_tool_after_allow_leaves_no_grant() {
        for (tool, body) in [(Tool::Reply, "Done"), (Tool::Decline, "Not now")] {
            let (store, id) = reply_world(&BOTH_ASK);
            let ctx = context(&store);
            let (request, digest) = reply_request(tool, body);
            give_ask_grant(&store, SESSION, tool.name(), &digest);
            // The request ended while the card waited.
            crate::requests::end_request(&store, &id, crate::requests::End::Expired).unwrap();
            let denied =
                ctx.gate_reply_tools(&store, &request, tool, &digest, allow_outcome(), false);
            assert!(denied.is_err(), "{denied:?}");
            assert!(!store.has_hitl_grant(SESSION, tool.name(), &digest));
            // A fresh open request in the thread asks anew: no card is skipped.
            let (store, _) = reply_world(&BOTH_ASK);
            let ctx = context(&store);
            let response = reply_call(&ctx, &store, tool, body);
            assert_eq!(response.disposition, Disposition::Suspended as i32);
        }
    }

    /// A resume moves a reply tool's approval to the new session and no further.
    #[test]
    fn a_resumed_session_does_not_inherit_a_reply_tool_grant() {
        for (tool, body) in [(Tool::Reply, "Done"), (Tool::Decline, "Not now")] {
            let (store, _) = reply_world(&BOTH_ASK);
            let (request, digest) = reply_request(tool, body);
            give_ask_grant(&store, SESSION, tool.name(), &digest);
            store
                .copy_session_hitl_grants(SESSION, "sess-resumed")
                .unwrap();
            assert!(store.has_hitl_grant("sess-resumed", tool.name(), &digest));
            assert!(!store.has_hitl_grant(SESSION, tool.name(), &digest));
            store
                .copy_session_hitl_grants(SESSION, "sess-second")
                .unwrap();
            assert!(!store.has_hitl_grant("sess-second", tool.name(), &digest));
            let mut ctx = context(&store);
            ctx.session_id = "sess-resumed".to_string();
            assert!(ctx
                .gate_reply_tools(&store, &request, tool, &digest, allow_outcome(), false)
                .is_ok_and(|outcome| outcome.is_allowed()));
            store
                .copy_session_hitl_grants("sess-resumed", "sess-third")
                .unwrap();
            assert!(!store.has_hitl_grant("sess-third", tool.name(), &digest));
        }
    }

    /// The same call again, after this run already ended the request, passes with no card and
    /// no grant; another run or another text is refused.
    #[test]
    fn a_reply_replay_shows_no_card() {
        let (store, _) = reply_world(&BOTH_ASK);
        let ctx = context(&store);
        request_reply::run(&store, RUN, Tool::Reply, &reply_args(Tool::Reply, "Done")).unwrap();
        let response = reply_call(&ctx, &store, Tool::Reply, "Done");
        assert_eq!(response.disposition, Disposition::Authorized as i32);
        assert_eq!(pending_count(&store), 0);
        let response = reply_call(&ctx, &store, Tool::Reply, "Something else");
        assert!(denial_text(&response).starts_with("request_closed:"));
        let response = reply_call(&ctx, &store, Tool::Decline, "no");
        assert!(
            denial_text(&response).starts_with("request_closed:"),
            "{response:?}"
        );
        assert_eq!(pending_count(&store), 0);
    }

    /// A Cedar deny stays a deny: the gate never allows what the policy refused, and "always"
    /// is neither offered nor kept on a reply card.
    #[test]
    fn an_always_decision_on_a_reply_card_is_not_kept() {
        let (store, _) = reply_world(&BOTH_ASK);
        let ctx = context(&store);
        let response = reply_call(&ctx, &store, Tool::Reply, "Done");
        assert_eq!(response.disposition, Disposition::Suspended as i32);
        let (_, always, reason) = pending_stamp(&store);
        assert_eq!(always, 0);
        assert_eq!(reason, request_reply::LOCKED_REASON);
        let stored: i64 = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM hitl_grants WHERE tool_name = 'request_reply'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 0, "nothing is remembered before or by the card");
        // A tools default of deny with no rule: not offered, and a call is denied with no card.
        let (store, _) = reply_world(&[]);
        let ctx = context(&store);
        let response = reply_call(&ctx, &store, Tool::Reply, "Done");
        assert_eq!(response.disposition, Disposition::Denied as i32);
        assert_eq!(pending_count(&store), 0);
    }

    #[test]
    fn an_ask_person_duplicate_shows_no_card() {
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        crate::ask_person::run(&store, RUN, &ask_args("ada", "Please send the figures")).unwrap();
        let response = ask_call(&ctx, &store, "ada", "Please send the figures");
        assert_eq!(response.disposition, Disposition::Authorized as i32);
        assert_eq!(pending_count(&store), 0);
        // Another text still asks.
        let response = ask_call(&ctx, &store, "ada", "A different request");
        assert_eq!(response.disposition, Disposition::Suspended as i32);
    }

    #[test]
    fn an_always_decision_on_an_ask_person_card_is_not_kept() {
        let store = ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = context(&store);
        let response = ask_call(&ctx, &store, "ada", "Please send the figures");
        assert_eq!(response.disposition, Disposition::Suspended as i32);
        let request_id = response.approval_request_id.expect("approval id");
        // The approval as the decide path reads it, from the pending row the gate wrote.
        let (target, always, reason): (String, i64, String) = pending_stamp(&store);
        assert_eq!(always, 0);
        assert_eq!(reason, crate::ask_person::LOCKED_REASON);
        let approval = crate::error::StoredApproval {
            request_id: request_id.urn.clone(),
            run_id: RUN.to_string(),
            step_id: "step-1".to_string(),
            attempt_id: "attempt-1".to_string(),
            session_id: SESSION.to_string(),
            tool_name: "ask_person".to_string(),
            approval_message: String::new(),
            requested_args_json: "{}".to_string(),
            amendable_schema_json: "{}".to_string(),
            args_digest: "d".to_string(),
            required_roles_json: "[]".to_string(),
            checkpoint_digest: "c".to_string(),
            continuation_generation: 0,
            created_at: 0,
            expires_at: None,
            decision: None,
            decision_revision: 0,
            reviewer_principal: None,
            amended_args_json: None,
            amended_args_digest: None,
            rejection_reason: None,
            published: true,
            approver_user_id: LOCAL_USER_ID.to_string(),
            kind: crate::hitl::APPROVAL_KIND_TOOL_CALL.to_string(),
            target,
            always_offered: always != 0,
            locked_reason: reason,
            card_json: None,
        };
        for rule in [
            vam_security::ScopeRule::Allow,
            vam_security::ScopeRule::Deny,
        ] {
            let err = store
                .plan_remember(&approval, LOCAL_USER_ID, rule)
                .expect_err("no rule can be saved from this card");
            assert!(
                matches!(&err, OrchestratorError::Conflict(m) if m.contains("cannot save a rule")),
                "{err:?}"
            );
        }
        // And nothing was written to the agent's draft.
        let draft = crate::catalog_publish::load_agent_draft(&store, AGENT, LOCAL_USER_ID, false)
            .expect("draft");
        let rules = draft
            .permissions
            .and_then(|p| p.tools)
            .map(|t| t.rules)
            .unwrap_or_default();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].decision, PermissionDecision::Ask as i32);
    }

    #[test]
    fn default_permissions_run_local_skill_tools_and_suspend_the_mcp_tool() {
        let store = setup(Some(permissions(&[])), draft_ver());
        let resolved = resolve_session_policy(&store, SESSION, Some(AGENT)).unwrap();
        assert_eq!(resolved.mode, SessionPolicyMode::Permissions);
        assert_eq!(
            store.run_policy_mode(SESSION).unwrap().as_deref(),
            Some("permissions")
        );
        screen_in_own_chat(&store);
        let ctx = context(&store);

        assert_eq!(
            call(&ctx, &store, "jira_search").disposition,
            Disposition::Authorized as i32
        );
        assert_eq!(
            read_file_call(&ctx, &store).disposition,
            Disposition::Authorized as i32,
            "builtins and the path limb keep working"
        );
        let suspended = call(&ctx, &store, MCP_TOOL);
        assert_eq!(suspended.disposition, Disposition::Suspended as i32);
        let (target, always, reason) = pending_stamp(&store);
        assert_eq!(target, "mcp:mcp.atlassian.com/create_issue");
        assert_eq!(always, 1, "the owner's draft run may save Always: {reason}");
        assert_eq!(reason, "");
        assert!(ctx
            .advertised_tool_names(&store)
            .contains(&MCP_TOOL.to_string()));
    }

    #[test]
    fn approval_required_skill_tool_under_allow_all_suspends_and_names_the_skill() {
        let rules = [("tools:*", PermissionDecision::Allow)];
        let store = setup(Some(permissions(&rules)), draft_ver());
        let ctx = context(&store);
        assert_eq!(
            call(&ctx, &store, "jira_search").disposition,
            Disposition::Authorized as i32
        );
        let suspended = call(&ctx, &store, "jira_create_issue");
        assert_eq!(suspended.disposition, Disposition::Suspended as i32);
        let (target, always, reason) = pending_stamp(&store);
        assert_eq!(target, "skill:jira/jira_create_issue");
        assert_eq!(always, 0);
        assert!(reason.contains("skill jira"), "{reason}");
        assert!(reason.contains("jira_create_issue"), "{reason}");
    }

    #[test]
    fn released_run_offers_always_for_a_plain_ask() {
        let store = setup(Some(permissions(&[])), release_ver());
        screen_in_own_chat(&store);
        let ctx = context(&store);
        assert_eq!(
            call(&ctx, &store, MCP_TOOL).disposition,
            Disposition::Suspended as i32
        );
        let (target, always, reason) = pending_stamp(&store);
        assert_eq!(target, "mcp:mcp.atlassian.com/create_issue");
        assert_eq!(always, 1);
        assert_eq!(reason, "");
    }

    #[test]
    fn deny_rule_hides_and_denies_the_tool() {
        let rules = [("skill:jira/jira_search", PermissionDecision::Deny)];
        let store = setup(Some(permissions(&rules)), draft_ver());
        let ctx = context(&store);
        assert!(!ctx
            .advertised_tool_names(&store)
            .contains(&"jira_search".to_string()));
        assert_eq!(
            call(&ctx, &store, "jira_search").disposition,
            Disposition::Denied as i32
        );
    }

    pub(crate) fn rows(store: &SqliteWorkflowStore) -> Vec<crate::run_facts::RunDecision> {
        store.run_decisions(RUN).expect("decisions")
    }

    pub(crate) fn call_with_args(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        name: &str,
        args: serde_json::Value,
    ) -> ToolIntentResponse {
        let arguments = vam_spec::encoding::json_to_proto::<prost_types::Struct>(
            "google.protobuf.Struct",
            &args.to_string(),
        )
        .ok();
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: name.to_string(),
                arguments,
                arguments_digest: None,
                script_digest: None,
                call_id: String::new(),
            },
        )
    }

    /// The one-call approval of an ask-every-time tool, for the tools with a check of their own.
    mod ask_every_time {
        use super::*;
        use crate::choice_use::tests::{
            approve, assert_asks, assert_runs, background_world, card, card_reason, every_time,
            grants, start_job, World,
        };

        fn world_of(store: SqliteWorkflowStore) -> World {
            let ctx = context(&store);
            World {
                store: Arc::new(store),
                ctx,
            }
        }

        fn pass() -> Vec<Option<String>> {
            vec![Some(String::new())]
        }

        #[test]
        fn opt_in_tools_treat_ask_every_time_as_ask() {
            use request_reply::Tool;
            let every = PermissionDecision::AskEveryTime;
            let of = |target: &str| Some(permissions(&[(target, every)]));
            assert!(crate::ask_person::offers(of("builtin:ask_person").as_ref()));
            for tool in [Tool::Reply, Tool::Decline] {
                assert!(request_reply::offers(tool, of(tool.target()).as_ref()));
                assert_eq!(
                    request_reply::allow_rule_target(of(tool.target()).as_ref()),
                    None
                );
            }
            assert!(crate::delegation::offers(
                of(crate::delegation::TARGET).as_ref()
            ));
            assert!(crate::capability_map::page_publish_rule(
                of("builtin:page_publish").as_ref()
            ));
            assert!(!crate::ask_person::has_allow_rule(
                of("builtin:ask_person").as_ref()
            ));
            // A wildcard still opts into none of them.
            assert!(!crate::ask_person::offers(of("tools:*").as_ref()));
            assert!(!crate::delegation::offers(of("tools:*").as_ref()));
        }

        #[test]
        fn ask_person_with_ask_every_time_asks_once_and_sends() {
            let w = world_of(ask_world(&[(
                "builtin:ask_person",
                PermissionDecision::Ask,
            )]));
            every_time(&w, "ask_person");
            let send = || ask_call(&w.ctx, &w.store, "ada", "Please send the figures");
            let asked = card(&w, &send());
            assert_eq!(card_reason(&w, &asked), crate::ask_person::LOCKED_REASON);
            approve(&w, &asked);
            assert_eq!(grants(&w), pass());
            assert_runs(&send());
            assert_eq!(grants(&w), Vec::<Option<String>>::new());
            assert_asks(&send());
        }

        #[test]
        fn reply_with_ask_every_time_sends_once() {
            for tool in [request_reply::Tool::Reply, request_reply::Tool::Decline] {
                let w = world_of(reply_world(&BOTH_ASK).0);
                every_time(&w, tool.name());
                let send = || reply_call(&w.ctx, &w.store, tool, "Done, see the folder");
                let asked = card(&w, &send());
                assert_eq!(card_reason(&w, &asked), request_reply::LOCKED_REASON);
                approve(&w, &asked);
                assert_eq!(grants(&w), pass());
                assert_runs(&send());
                assert_eq!(grants(&w), Vec::<Option<String>>::new());
                assert_asks(&send());
            }
        }

        #[test]
        fn background_start_with_ask_every_time_starts_once() {
            let w = background_world();
            every_time(&w, crate::background::TOOL);
            let asked = card(&w, &start_job(&w));
            assert_eq!(card_reason(&w, &asked), crate::background::LOCKED_REASON);
            approve(&w, &asked);
            assert_eq!(grants(&w), pass());
            assert_runs(&start_job(&w));
            assert_eq!(grants(&w), Vec::<Option<String>>::new());
            assert_asks(&start_job(&w));
        }
    }

    /// The skill-card map is keyed by session id and these tests share `SESSION`.
    static CARD_MAP: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn seed_ask_card(tool: &str) {
        let schema = serde_json::json!({"type": "object", "properties": {
            "title": {"type": "string"}, "project": {"type": "string"}}});
        let ir = serde_json::json!({
            "jig": "jira.create", "state": {"title": "", "decision": ""},
            "nodes": {"ok": {"type": "Button", "props": {"action": {
                "event": "submit", "set": {"decision": "approve"}, "with": ["title"]}}}}
        });
        let mut cards = std::collections::HashMap::new();
        cards.insert(
            tool.to_string(),
            crate::skill_cards::ToolCards {
                ask: Some(crate::skill_cards::ToolCard {
                    skill: "urn:vam:skill:local.vam.dev/e2e/jira".into(),
                    jig: "jira.create".into(),
                    ir,
                    schema,
                }),
                ..Default::default()
            },
        );
        crate::skill_cards::seed_for_test(SESSION, cards);
    }

    fn pending_card(store: &SqliteWorkflowStore) -> (Option<String>, String) {
        store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT card_json, amendable_schema_json FROM hitl_pending WHERE session_id = ?1",
                [SESSION],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("pending row")
    }

    #[test]
    fn a_ui_ask_tool_suspends_with_its_card_and_the_card_amendable_schema() {
        let _map = CARD_MAP.lock().unwrap_or_else(|e| e.into_inner());
        let rules = [("tools:*", PermissionDecision::Allow)];
        let store = setup(Some(permissions(&rules)), draft_ver());
        seed_ask_card("jira_create_issue");
        let ctx = context(&store);
        let r = call_with_args(
            &ctx,
            &store,
            "jira_create_issue",
            serde_json::json!({"title": "T1", "project": "P", "decision": "approve"}),
        );
        assert_eq!(r.disposition, Disposition::Suspended as i32);
        let (card, schema) = pending_card(&store);
        let card: serde_json::Value = serde_json::from_str(&card.expect("card stored")).unwrap();
        assert_eq!(card["jig"], "jira.create");
        assert_eq!(card["ir"]["state"]["title"], "T1");
        assert_eq!(
            card["ir"]["state"]["decision"], "",
            "decision cannot be preset"
        );
        assert_eq!(card["data"]["project"], "P");
        let schema: serde_json::Value = serde_json::from_str(&schema).unwrap();
        assert_eq!(
            schema["properties"],
            serde_json::json!({"title": {"type": "string"}})
        );
        assert_eq!(schema["additionalProperties"], false);
        crate::skill_cards::forget_session(SESSION);
    }

    #[test]
    fn a_tool_without_ui_ask_or_absent_from_the_map_suspends_as_before() {
        let _map = CARD_MAP.lock().unwrap_or_else(|e| e.into_inner());
        let rules = [("tools:*", PermissionDecision::Allow)];
        // Another tool has the card; this one is absent from the map.
        let store = setup(Some(permissions(&rules)), draft_ver());
        seed_ask_card("some_other_tool");
        let ctx = context(&store);
        let r = call_with_args(
            &ctx,
            &store,
            "jira_create_issue",
            serde_json::json!({"title": "T1"}),
        );
        assert_eq!(r.disposition, Disposition::Suspended as i32);
        let (card, schema) = pending_card(&store);
        assert_eq!(card, None);
        let schema: serde_json::Value = serde_json::from_str(&schema).unwrap();
        assert_eq!(
            schema,
            crate::hitl::default_amendable_schema(&serde_json::json!({"title": "T1"}))
        );
        // A tool with a show card only (no ask) behaves the same.
        crate::skill_cards::seed_for_test(
            SESSION,
            [(
                "jira_create_issue".to_string(),
                crate::skill_cards::ToolCards {
                    declares_show: true,
                    ..Default::default()
                },
            )]
            .into(),
        );
        assert!(crate::skill_cards::ask_approval_card(
            SESSION,
            "jira_create_issue",
            &serde_json::json!({"title": "T1"})
        )
        .is_none());
        crate::skill_cards::forget_session(SESSION);
    }

    #[test]
    fn decisions_record_allowed_and_asked_with_the_rows_scope_and_rule() {
        let store = setup(Some(permissions(&[])), draft_ver());
        let ctx = context(&store);
        let allowed = call(&ctx, &store, "jira_search");
        let asked = call(&ctx, &store, MCP_TOOL);
        assert_eq!(allowed.disposition, Disposition::Authorized as i32);
        assert_eq!(asked.disposition, Disposition::Suspended as i32);
        let rows = rows(&store);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].disposition, "allowed");
        assert_eq!(rows[1].disposition, "asked");
        assert_eq!(rows[1].decided_by, "cedar_rule");
        assert_eq!(rows[1].target, "mcp:mcp.atlassian.com/create_issue");
        assert_eq!(
            rows[1].approval_request_id.as_deref(),
            asked.approval_request_id.as_ref().map(|r| r.urn.as_str())
        );
        let (scope, rule): (String, String) = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT deciding_scope, deciding_rule FROM session_tool_targets
                 WHERE session_id = ?1 AND tool_name = ?2",
                [SESSION, MCP_TOOL],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (
                rows[1].deciding_scope.clone(),
                rows[1].deciding_rule.clone()
            ),
            (scope, rule)
        );
        assert!(!rows[1].via_grant);
    }

    #[test]
    fn decisions_an_always_rule_mid_run_keeps_the_earlier_rows_rule() {
        let store = setup(Some(permissions(&[])), draft_ver());
        let ctx = context(&store);
        assert_eq!(
            call(&ctx, &store, MCP_TOOL).disposition,
            Disposition::Suspended as i32
        );
        {
            // What "Always allow" does to the session's row.
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE session_tool_targets
                     SET agent_rule = 'allow', deciding_scope = 'agent', deciding_rule = 'always-rule'
                     WHERE session_id = ?1 AND tool_name = ?2",
                    [SESSION, MCP_TOOL],
                )
                .unwrap();
        }
        let second = call(&ctx, &store, MCP_TOOL);
        let rows = rows(&store);
        assert_eq!(rows.len(), 2);
        assert_ne!(
            rows[0].deciding_rule, "always-rule",
            "earlier row is not rewritten"
        );
        assert_eq!(rows[1].deciding_rule, "always-rule");
        assert_eq!(rows[1].deciding_scope, "agent");
        assert_eq!(
            rows[1].disposition == "allowed",
            second.disposition == Disposition::Authorized as i32
        );
    }

    #[test]
    fn decisions_a_call_passing_on_an_approved_ask_is_marked_via_grant() {
        let store = setup(Some(permissions(&[])), draft_ver());
        let ctx = context(&store);
        call(&ctx, &store, MCP_TOOL);
        let digest = rows(&store)[0].args_digest.clone();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO hitl_grants (session_id, tool_name, args_digest) VALUES (?1, ?2, ?3)",
                [SESSION, MCP_TOOL, digest.as_str()],
            )
            .unwrap();
        let again = call(&ctx, &store, MCP_TOOL);
        assert_eq!(again.disposition, Disposition::Authorized as i32);
        let rows = rows(&store);
        assert_eq!(rows[1].disposition, "allowed");
        assert!(rows[1].via_grant);
        assert!(!rows[0].via_grant);
    }

    #[test]
    fn decisions_a_missing_permission_row_is_recorded_as_a_denial() {
        let store = setup(
            Some(permissions(&[("tools:*", PermissionDecision::Allow)])),
            draft_ver(),
        );
        let ctx = context(&store);
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "DELETE FROM session_tool_targets WHERE session_id = ?1 AND tool_name = 'jira_search'",
                [SESSION],
            )
            .unwrap();
        call(&ctx, &store, "jira_search");
        let rows = rows(&store);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].disposition, "denied");
        assert_eq!(rows[0].decided_by, "missing_permissions_row");
    }

    #[test]
    fn decisions_an_unknown_tool_is_recorded_as_a_denial() {
        let store = setup(Some(permissions(&[])), draft_ver());
        let ctx = context(&store);
        let denied = call(&ctx, &store, "no_such_tool");
        assert_eq!(denied.disposition, Disposition::Denied as i32);
        let rows = rows(&store);
        assert_eq!(rows[0].decided_by, "missing_catalog_entry");
    }

    #[test]
    fn decisions_a_failed_write_changes_nothing_for_the_caller() {
        let with = setup(Some(permissions(&[])), draft_ver());
        let without = setup(Some(permissions(&[])), draft_ver());
        without
            .record_run_request(RUN, "local", "api")
            .expect("request row");
        without
            .connection
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE run_decisions")
            .unwrap();
        let (a, b) = (context(&with), context(&without));
        for tool in ["jira_search", MCP_TOOL, "no_such_tool"] {
            let x = call(&a, &with, tool);
            let y = call(&b, &without, tool);
            assert_eq!(x.disposition, y.disposition, "{tool}");
            assert_eq!(x.error.is_some(), y.error.is_some(), "{tool}");
            assert_eq!(
                x.capability_token.is_some(),
                y.capability_token.is_some(),
                "{tool}"
            );
        }
        assert_eq!(without.run_facts(RUN).unwrap().decision_write_failures, 3);
    }

    #[test]
    fn a_tool_with_no_target_row_is_denied_in_permissions_mode() {
        let store = setup(
            Some(permissions(&[("tools:*", PermissionDecision::Allow)])),
            draft_ver(),
        );
        let ctx = context(&store);
        assert_eq!(
            call(&ctx, &store, "jira_search").disposition,
            Disposition::Authorized as i32
        );
        {
            let connection = store.connection.lock().unwrap();
            connection
                .execute(
                    "DELETE FROM session_tool_targets WHERE session_id = ?1 AND tool_name = 'jira_search'",
                    [SESSION],
                )
                .unwrap();
        }
        let denied = call(&ctx, &store, "jira_search");
        assert_eq!(denied.disposition, Disposition::Denied as i32);
        assert!(denied
            .error
            .unwrap()
            .message
            .contains("no permission target"));
        assert!(!ctx
            .advertised_tool_names(&store)
            .contains(&"jira_search".to_string()));
    }

    #[test]
    fn the_stamp_survives_removing_the_connection_and_the_approval_row() {
        let store = setup(Some(permissions(&[])), draft_ver());
        let ctx = context(&store);
        assert_eq!(
            call(&ctx, &store, MCP_TOOL).disposition,
            Disposition::Suspended as i32
        );
        // The connection is gone and the session rows are rewritten for a plan
        // with no MCP tools; the stamped target does not move.
        assemble_session_targets(&store, SESSION, &catalog(), &[]).expect("reassemble");
        let (target, ..) = pending_stamp(&store);
        assert_eq!(target, "mcp:mcp.atlassian.com/create_issue");
    }

    fn with_default(
        default: ToolDefault,
        rules: &[(&str, PermissionDecision)],
    ) -> AgentPermissions {
        let mut p = permissions(rules);
        p.tools.as_mut().unwrap().default = default as i32;
        p
    }

    fn deny_default(rules: &[(&str, PermissionDecision)]) -> AgentPermissions {
        with_default(ToolDefault::Deny, rules)
    }

    #[test]
    fn notifications_list_is_offered_only_by_its_allow_rule_whatever_the_default() {
        let name = "notifications_list".to_string();
        for default in [
            ToolDefault::Allow,
            ToolDefault::BySideEffect,
            ToolDefault::Ask,
            ToolDefault::Deny,
        ] {
            // No rule: not offered, and the call is denied.
            let store = setup(Some(with_default(default, &[])), draft_ver());
            let ctx = context(&store);
            assert!(
                !ctx.advertised_tool_names(&store).contains(&name),
                "{default:?} offered it without a rule"
            );
            assert_eq!(
                call(&ctx, &store, "notifications_list").disposition,
                Disposition::Denied as i32,
                "{default:?}"
            );
            // A rule that is not an allow does not opt in either.
            for decision in [PermissionDecision::Ask, PermissionDecision::Deny] {
                let store = setup(
                    Some(with_default(
                        default,
                        &[("builtin:notifications_list", decision)],
                    )),
                    draft_ver(),
                );
                let ctx = context(&store);
                assert!(!ctx.advertised_tool_names(&store).contains(&name));
            }
            // The allow rule opts in.
            let store = setup(
                Some(with_default(
                    default,
                    &[("builtin:notifications_list", PermissionDecision::Allow)],
                )),
                draft_ver(),
            );
            let ctx = context(&store);
            assert!(
                ctx.advertised_tool_names(&store).contains(&name),
                "{default:?} did not offer it with the rule"
            );
            assert!(crate::notifications_tool::session_opted_in(&store, SESSION).unwrap());
        }
        let store = setup(Some(with_default(ToolDefault::Allow, &[])), draft_ver());
        assert!(!crate::notifications_tool::session_opted_in(&store, SESSION).unwrap());
    }

    fn try_app_call(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        path: &str,
    ) -> ToolIntentResponse {
        let mut args = prost_types::Struct::default();
        args.fields.insert(
            "path".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue(path.to_string())),
            },
        );
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: TRY_APP_TOOL.to_string(),
                arguments: Some(args),
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: vam_spec::validation::builtin_tool_digest(TRY_APP_TOOL),
                }),
                call_id: String::new(),
            },
        )
    }

    const APP_PATH: &str = "apps/todo/page.json";

    #[test]
    fn try_app_follows_its_own_rule() {
        use PermissionDecision::{Allow, Ask, Deny};
        let (publish, run) = (("builtin:page_publish", Allow), ("builtin:run", Allow));
        for (rule, offered, disposition) in [
            (Allow, true, Disposition::Authorized),
            (Ask, true, Disposition::Suspended),
            (Deny, false, Disposition::Denied),
        ] {
            let rules = [publish, run, ("builtin:try_app", rule)];
            let store = setup(Some(deny_default(&rules)), draft_ver());
            let ctx = context(&store);
            assert_eq!(
                ctx.advertised_tool_names(&store)
                    .contains(&TRY_APP_TOOL.to_string()),
                offered,
                "{rule:?}"
            );
            let answer = try_app_call(&ctx, &store, APP_PATH);
            assert_eq!(answer.disposition, disposition as i32, "{answer:?}");
        }
    }

    #[test]
    fn try_app_runs_with_no_card_where_run_asks() {
        use PermissionDecision::{Allow, Ask};
        let rules = [
            ("builtin:page_publish", Allow),
            ("builtin:run", Ask),
            ("builtin:try_app", Allow),
        ];
        let store = setup(Some(deny_default(&rules)), draft_ver());
        let ctx = context(&store);
        assert!(ctx
            .advertised_tool_names(&store)
            .contains(&TRY_APP_TOOL.to_string()));
        let answer = try_app_call(&ctx, &store, APP_PATH);
        assert_eq!(answer.disposition, Disposition::Authorized as i32);
    }

    #[test]
    fn try_app_without_run_or_page_publish() {
        use PermissionDecision::{Allow, Ask, Deny};
        // Each needed tool, denied by a rule; `run` for an old app also by the default, which
        // no longer takes `page_publish` away (FA-R120). Its own rule allows or asks.
        for (missing, other) in [("run", "page_publish"), ("page_publish", "run")] {
            let (missing_target, other_target) =
                (format!("builtin:{missing}"), format!("builtin:{other}"));
            for own in [Allow, Ask] {
                let base = [(other_target.as_str(), Allow), ("builtin:try_app", own)];
                let mut by_rule = base.to_vec();
                by_rule.push((missing_target.as_str(), Deny));
                let mut cases = vec![with_default(ToolDefault::Allow, &by_rule)];
                if missing == "run" {
                    cases.push(deny_default(&base));
                }
                for permissions in cases {
                    let store = setup(Some(permissions), draft_ver());
                    let ctx = context(&store);
                    // FA-R126: without `run` it is offered, and refused for an old app.
                    assert_eq!(
                        ctx.advertised_tool_names(&store)
                            .contains(&TRY_APP_TOOL.to_string()),
                        missing == "run"
                    );
                    let answer = try_app_call(&ctx, &store, APP_PATH);
                    // Denied, not suspended: no card for a call that can never run.
                    assert_eq!(answer.disposition, Disposition::Denied as i32);
                    assert!(
                        answer
                            .error
                            .as_ref()
                            .is_some_and(|e| e.message.contains(&format!("may not use {missing}"))),
                        "{answer:?}"
                    );
                    // An app made of files needs no `run`.
                    if missing == "run" {
                        let small = try_app_call(&ctx, &store, "apps/todo/app.blocks");
                        assert_ne!(small.disposition, Disposition::Denied as i32, "{small:?}");
                        // FA-R123, FA-R126: each refusal says what is true of its path.
                        let limit = crate::every_agent::limit_sentence(TRY_APP_TOOL).unwrap();
                        let old = "testing an app with page.json runs its program, and this \
                                   agent may not use run";
                        for (path, words) in [("apps/todo", limit), (APP_PATH, old)] {
                            let answer = try_app_call(&ctx, &store, path);
                            assert_eq!(answer.disposition, Disposition::Denied as i32, "{path}");
                            let said = answer.error.map(|e| e.message).unwrap_or_default();
                            assert!(said.contains(words), "{path}: {said}");
                        }
                    }
                }
            }
        }
    }

    /// FA-R101: the path of an app made of files goes by the same rule.
    #[test]
    fn try_app_path_of_an_app_made_of_files_is_checked_as_a_file_read() {
        let rules = ["page_publish", "run", "try_app"]
            .map(|tool| (format!("builtin:{tool}"), PermissionDecision::Allow));
        let rules: Vec<_> = rules.iter().map(|(t, d)| (t.as_str(), *d)).collect();
        let args = serde_json::json!({"path": "/workspace/apps/todo/app.blocks"});
        let read = resolve_fs_path_for_tool(TRY_APP_TOOL, &args).unwrap();
        assert_eq!(read, format!("{WORKSPACE_MOUNT}/apps/todo/app.blocks"));
        let args = serde_json::json!({"path": "apps/todo/app.blocks"});
        assert_eq!(Ok(read), resolve_fs_path_for_tool("read_file", &args));
        let store = setup(Some(deny_default(&rules)), draft_ver());
        let ctx = context(&store);
        let allowed = try_app_call(&ctx, &store, "apps/todo/app.blocks");
        assert_eq!(allowed.disposition, Disposition::Authorized as i32);
        for path in ["../secret/app.blocks", "/etc/apps/todo/app.blocks"] {
            let answer = try_app_call(&ctx, &store, path);
            assert_eq!(answer.disposition, Disposition::Denied as i32, "{path}");
        }
    }

    #[test]
    fn try_app_path_is_checked_as_a_file_read() {
        let args = serde_json::json!({"path": APP_PATH});
        assert_eq!(fs_path_limb_action(TRY_APP_TOOL), Some("ReadFile"));
        assert_eq!(
            resolve_fs_path_for_tool(TRY_APP_TOOL, &args),
            resolve_fs_path_for_tool("read_file", &args)
        );
        let rules = ["page_publish", "run", "try_app"]
            .map(|tool| (format!("builtin:{tool}"), PermissionDecision::Allow));
        let rules: Vec<_> = rules.iter().map(|(t, d)| (t.as_str(), *d)).collect();
        for written in [
            "workspace/apps/todo/page.json",
            "/workspace/apps/todo/page.json",
        ] {
            let args = serde_json::json!({ "path": written });
            let read = resolve_fs_path_for_tool(TRY_APP_TOOL, &args).unwrap();
            assert_eq!(read, format!("{WORKSPACE_MOUNT}/{APP_PATH}"));
        }
        let store = setup(Some(deny_default(&rules)), draft_ver());
        // The read is refused outside the workspace, though the tool itself is allowed.
        let ctx = context(&store);
        let allowed = try_app_call(&ctx, &store, APP_PATH);
        assert_eq!(allowed.disposition, Disposition::Authorized as i32);
        for path in ["../secret/page.json", "/etc/page.json"] {
            let answer = try_app_call(&ctx, &store, path);
            assert_eq!(answer.disposition, Disposition::Denied as i32, "{path}");
        }
        // A policy that forbids the read of one folder.
        let resolved = resolve_session_policy(&store, SESSION, Some(AGENT)).expect("resolve");
        let cedar = format!(
            "{}\nforbid (principal, action == Action::\"ReadFile\", resource) \
             when {{ context has path && context.path like \"*/apps/private/*\" }};\n",
            resolved.cedar
        );
        let ctx = SessionSecurityContext::new(
            SESSION.to_string(),
            AGENT.to_string(),
            &cedar,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("context")
        .with_policy_mode(resolved.mode);
        let denied = try_app_call(&ctx, &store, "apps/private/page.json");
        assert_eq!(denied.disposition, Disposition::Denied as i32);
        let allowed = try_app_call(&ctx, &store, APP_PATH);
        assert_eq!(
            allowed.disposition,
            Disposition::Authorized as i32,
            "{allowed:?}"
        );
    }

    #[test]
    fn memory_is_offered_like_a_read_only_builtin_and_never_asks() {
        let name = "memory".to_string();
        for default in [
            ToolDefault::Allow,
            ToolDefault::BySideEffect,
            ToolDefault::Ask,
        ] {
            let store = setup(Some(with_default(default, &[])), draft_ver());
            let ctx = context(&store);
            assert!(
                ctx.advertised_tool_names(&store).contains(&name),
                "{default:?} did not offer memory"
            );
            // A deny rule leaves it out and the call is denied.
            let store = setup(
                Some(with_default(
                    default,
                    &[("builtin:memory", PermissionDecision::Deny)],
                )),
                draft_ver(),
            );
            let ctx = context(&store);
            assert!(!ctx.advertised_tool_names(&store).contains(&name));
            assert_eq!(
                call(&ctx, &store, "memory").disposition,
                Disposition::Denied as i32
            );
        }
        // `default: deny` with no allow rule leaves it out; an allow rule brings it back.
        let store = setup(Some(deny_default(&[])), draft_ver());
        let ctx = context(&store);
        assert!(!ctx.advertised_tool_names(&store).contains(&name));
        let store = setup(
            Some(deny_default(&[(
                "builtin:memory",
                PermissionDecision::Allow,
            )])),
            draft_ver(),
        );
        let ctx = context(&store);
        assert!(ctx.advertised_tool_names(&store).contains(&name));
        let digest = vam_spec::validation::host_tool_digest("memory");
        assert_eq!(
            call_presenting(&ctx, &store, "memory", &digest).disposition,
            Disposition::Authorized as i32
        );
        // The tamper check stays strict: a wrong or missing digest is refused.
        assert_eq!(
            call_presenting(&ctx, &store, "memory", "deadbeef").disposition,
            Disposition::Denied as i32
        );
        assert_eq!(
            call(&ctx, &store, "memory").disposition,
            Disposition::Denied as i32
        );
        // Offered by default: the call with the host digest is authorized.
        let store = setup(Some(with_default(ToolDefault::Allow, &[])), draft_ver());
        let ctx = context(&store);
        assert_eq!(
            call_presenting(&ctx, &store, "memory", &digest).disposition,
            Disposition::Authorized as i32
        );
    }

    pub(crate) fn remember_args() -> serde_json::Value {
        serde_json::json!({"text": "Reply in German", "scope": "personal"})
    }

    pub(crate) fn flag_the_run(store: &SqliteWorkflowStore) {
        store
            .append_outbox_event(RUN, crate::host_tools::EVENT_VENDOR_TEXT_FLAGGED, "{}")
            .expect("flag");
    }

    fn remember(ctx: &SessionSecurityContext, store: &SqliteWorkflowStore) -> ToolIntentResponse {
        call_with_args(ctx, store, "remember", remember_args())
    }

    fn pending_count_for_session(store: &SqliteWorkflowStore) -> i64 {
        store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM hitl_pending WHERE session_id = ?1",
                [SESSION],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// What the card's Allow writes: a grant for the tool and the call's own arguments digest.
    fn grant_remember(store: &SqliteWorkflowStore) {
        let digest = vam_spec::canonical_args_digest(
            vam_spec::encoding::json_to_proto::<prost_types::Struct>(
                "google.protobuf.Struct",
                &remember_args().to_string(),
            )
            .ok()
            .as_ref(),
        )
        .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO hitl_grants (session_id, tool_name, args_digest) VALUES (?1, ?2, ?3)",
                [SESSION, "remember", digest.as_str()],
            )
            .unwrap();
    }

    pub(crate) fn allow_remember() -> Option<AgentPermissions> {
        Some(permissions(&[(
            "builtin:remember",
            PermissionDecision::Allow,
        )]))
    }

    #[test]
    fn remember_asks_after_the_run_saw_flagged_text() {
        let store = setup(allow_remember(), draft_ver());
        let ctx = context(&store);
        flag_the_run(&store);
        let response = remember(&ctx, &store);
        assert_eq!(response.disposition, Disposition::Suspended as i32);
        assert_eq!(pending_count_for_session(&store), 1);
        let (locked, tool): (String, String) = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT locked_reason, tool_name FROM hitl_pending WHERE session_id = ?1",
                [SESSION],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(tool, "remember");
        assert_eq!(locked, REMEMBER_LOCKED_REASON);
        assert_eq!(
            locked,
            "a memory change after flagged web or tool text is confirmed each time"
        );
    }

    #[test]
    fn a_grant_for_the_same_arguments_skips_the_ask() {
        let store = setup(allow_remember(), draft_ver());
        let ctx = context(&store);
        flag_the_run(&store);
        assert_eq!(
            remember(&ctx, &store).disposition,
            Disposition::Suspended as i32
        );
        grant_remember(&store);
        assert_eq!(
            remember(&ctx, &store).disposition,
            Disposition::Authorized as i32
        );
        assert_eq!(pending_count_for_session(&store), 1);
        // The grant is for these exact arguments only: other arguments ask.
        let store = setup(allow_remember(), draft_ver());
        let ctx = context(&store);
        flag_the_run(&store);
        grant_remember(&store);
        let other = call_with_args(
            &ctx,
            &store,
            "remember",
            serde_json::json!({"text": "Reply in French", "scope": "personal"}),
        );
        assert_eq!(other.disposition, Disposition::Suspended as i32);
    }

    #[test]
    fn remember_asks_when_the_mark_cannot_be_read() {
        let entry = remember_entry();
        let allowed = DecisionOutcome::Allow {
            matching_policies: vec![],
        };
        let request = |run: &ExecutionLease| ToolIntentRequest {
            lease: Some(run.clone()),
            tool_name: "remember".to_string(),
            arguments: None,
            arguments_digest: None,
            script_digest: None,
            call_id: String::new(),
        };
        let args = remember_args();
        assert_eq!(entry.entrypoint, REMEMBER_ENTRYPOINT);
        // An empty run id reads as not seen in `run_untrusted_seen`; the gate asks anyway.
        let store = setup(allow_remember(), draft_ver());
        let ctx = context(&store);
        let outcome = ctx.gate_remember_after_flagged_text(
            &store,
            &request(&lease()),
            &args,
            "digest-1",
            "",
            allowed.clone(),
            false,
        );
        assert!(
            matches!(outcome, Ok(DecisionOutcome::Suspend { .. })),
            "{outcome:?}"
        );
        // A storage error reading the run's events reads as seen: it asks.
        let store = setup(allow_remember(), draft_ver());
        let ctx = context(&store);
        store
            .connection
            .lock()
            .unwrap()
            .execute("DROP TABLE workflow_outbox", [])
            .unwrap();
        let outcome = ctx.gate_remember_after_flagged_text(
            &store,
            &request(&lease()),
            &args,
            "digest-2",
            RUN,
            allowed.clone(),
            false,
        );
        assert!(
            matches!(outcome, Ok(DecisionOutcome::Suspend { .. })),
            "{outcome:?}"
        );
        // Asking needs a lease to park on: without one the call is denied, never allowed.
        let store = setup(allow_remember(), draft_ver());
        let ctx = context(&store);
        let mut no_attempt = lease();
        no_attempt.attempt_id = None;
        let outcome = ctx.gate_remember_after_flagged_text(
            &store,
            &request(&no_attempt),
            &args,
            "digest-3",
            "",
            allowed,
            false,
        );
        assert!(outcome.is_err(), "{outcome:?}");
    }

    #[test]
    fn a_remember_the_policy_already_asks_for_asks_once() {
        let rules = [("builtin:remember", PermissionDecision::Ask)];
        let store = setup(Some(permissions(&rules)), draft_ver());
        let ctx = context(&store);
        flag_the_run(&store);
        // The policy's ask parks the call; the flagged-text gate does not add a second card.
        assert_eq!(
            remember(&ctx, &store).disposition,
            Disposition::Suspended as i32
        );
        assert_eq!(pending_count_for_session(&store), 1);
        // Allow on that card writes the grant for the same tool and digest: the call runs, once,
        // with no second card.
        grant_remember(&store);
        assert_eq!(
            remember(&ctx, &store).disposition,
            Disposition::Authorized as i32
        );
        assert_eq!(pending_count_for_session(&store), 1);
    }

    #[test]
    fn remember_runs_without_a_card_in_a_clean_run() {
        let store = setup(allow_remember(), draft_ver());
        let ctx = context(&store);
        assert_eq!(
            remember(&ctx, &store).disposition,
            Disposition::Authorized as i32
        );
        assert_eq!(pending_count_for_session(&store), 0);
    }

    #[test]
    fn delegate_run_is_offered_only_by_its_allow_or_ask_rule_whatever_the_default() {
        let name = "delegate_run".to_string();
        for default in [
            ToolDefault::Allow,
            ToolDefault::BySideEffect,
            ToolDefault::Ask,
            ToolDefault::Deny,
        ] {
            // No rule: not offered, and the call is denied, whatever the default.
            let store = setup(Some(with_default(default, &[])), draft_ver());
            let ctx = context(&store);
            assert!(
                !ctx.advertised_tool_names(&store).contains(&name),
                "{default:?} offered it without a rule"
            );
            assert_eq!(
                call(&ctx, &store, "delegate_run").disposition,
                Disposition::Denied as i32,
                "{default:?}"
            );
            assert!(!crate::delegation::session_opted_in(&store, SESSION).unwrap());
            // A wildcard allow and a rule on another tool do not opt in; nor does a deny.
            for (target, decision) in [
                ("tools:*", PermissionDecision::Allow),
                ("builtin:run", PermissionDecision::Allow),
                ("builtin:delegate_run", PermissionDecision::Deny),
            ] {
                let store = setup(
                    Some(with_default(default, &[(target, decision)])),
                    draft_ver(),
                );
                let ctx = context(&store);
                assert!(
                    !ctx.advertised_tool_names(&store).contains(&name),
                    "{default:?} {target}"
                );
                assert_eq!(
                    call(&ctx, &store, "delegate_run").disposition,
                    Disposition::Denied as i32,
                    "{default:?} {target}"
                );
            }
            // An exact allow or ask rule opts in.
            for decision in [PermissionDecision::Allow, PermissionDecision::Ask] {
                let store = setup(
                    Some(with_default(default, &[("builtin:delegate_run", decision)])),
                    draft_ver(),
                );
                let ctx = context(&store);
                assert!(
                    ctx.advertised_tool_names(&store).contains(&name),
                    "{default:?} {decision:?} did not offer it with the rule"
                );
                assert!(crate::delegation::session_opted_in(&store, SESSION).unwrap());
            }
        }
    }

    #[test]
    fn a_playbook_run_without_the_rule_is_not_offered_notifications_list() {
        let store = setup(Some(deny_default(&[])), draft_ver());
        store
            .init_playbook_run(
                RUN,
                &crate::workflow::PlaybookRunPin {
                    urn: "urn:vam:playbook:local.vam.dev/acme/demo".to_string(),
                    version: "1.0.0".to_string(),
                    digest: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                        .to_string(),
                },
                &vam_spec::v1::PlaybookSpec {
                    steps: vec![vam_spec::v1::PlaybookStep {
                        id: "first".to_string(),
                        instruction: "do first".to_string(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            )
            .expect("init playbook");
        let ctx = context(&store);
        assert!(!ctx
            .advertised_tool_names(&store)
            .contains(&"notifications_list".to_string()));
        assert_eq!(
            call(&ctx, &store, "notifications_list").disposition,
            Disposition::Denied as i32
        );
    }

    #[test]
    fn legacy_agent_keeps_legacy_mode_and_passes_no_entities() {
        let store = setup(None, release_ver());
        let resolved = resolve_session_policy(&store, SESSION, Some(AGENT)).unwrap();
        assert_eq!(resolved.mode, SessionPolicyMode::Legacy);
        assert_eq!(
            store.run_policy_mode(SESSION).unwrap().as_deref(),
            Some("legacy")
        );
        let row = crate::session_targets::target_for(&store, SESSION, "jira_search")
            .unwrap()
            .expect("legacy rows are still stored");
        assert!(!row.always_offered);
        assert_eq!(row.locked_reason, LEGACY_LOCKED_REASON);
        // Legacy contexts never look at the rows: a missing row changes nothing.
        let ctx = context(&store);
        assert!(!ctx.permissions_mode);
        assert!(ctx.entities_for(&store, "no_such_tool").unwrap().is_empty());
    }
}

#[cfg(test)]
mod advanced_policy_mode_tests {
    use super::load_advanced_policy;
    use crate::catalog_resolve::{pinned_resource_ref, ResolveMode};
    use crate::policy_legacy::SessionAgent;
    use crate::workflow::SqliteWorkflowStore;
    use vam_spec::v1::{ResourceId, ResourceRef, RunSpec, Version};

    const POLICY: &str = "urn:vam:policy:local.vam.dev/alice/advanced";
    const RELEASED_CEDAR: &str = "permit(principal, action, resource);";
    const DRAFT_CEDAR: &str = "forbid(principal, action, resource);";

    fn floating() -> ResourceRef {
        ResourceRef {
            resource_id: Some(ResourceId {
                urn: POLICY.to_string(),
            }),
            ..Default::default()
        }
    }

    fn session(mode: ResolveMode, pins: Vec<ResourceRef>) -> SessionAgent {
        SessionAgent {
            quiet: false,
            agent: None,
            draft_run: true,
            resolve_owner: "alice".to_string(),
            mode,
            run_spec: Some(RunSpec {
                resolved_refs: pins,
                ..Default::default()
            }),
        }
    }

    fn store(release: bool) -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.create_user("alice", "alice").expect("alice");
        if release {
            store
                .put_policy_released_with_owner(POLICY, RELEASED_CEDAR, "alice")
                .expect("release");
        }
        store
            .publish_policy_draft_with_owner(POLICY, DRAFT_CEDAR, "alice")
            .expect("draft");
        store
    }

    fn pin_of(store: &SqliteWorkflowStore, draft: bool) -> ResourceRef {
        let pin = if draft {
            store
                .catalog_pin_at_version(
                    "policies",
                    POLICY,
                    &Version {
                        major: 1,
                        minor: 0,
                        patch: 0,
                        prerelease: "draft".to_string(),
                        build: String::new(),
                    },
                    "alice",
                    false,
                )
                .expect("draft pin")
        } else {
            store
                .latest_released_catalog_pin("policies", POLICY)
                .expect("release pin")
        };
        pinned_resource_ref(POLICY, &pin, Vec::new())
    }

    #[test]
    fn a_floating_advanced_ref_loads_the_recorded_release_never_the_owners_draft() {
        let store = store(true);
        let session = session(ResolveMode::ReleasedOnly, vec![pin_of(&store, false)]);
        let (cedar, warning) =
            load_advanced_policy(&store, "s1", &session, &floating()).expect("loads");
        assert_eq!(cedar, RELEASED_CEDAR);
        assert!(warning.is_none());
    }

    #[test]
    fn a_boot_that_turned_released_only_fails_closed_on_a_recorded_draft_pin() {
        let store = store(true);
        let pins = vec![pin_of(&store, true)];
        // The same pin boots in Draft mode (the owner still authors) ...
        let (cedar, _) = load_advanced_policy(
            &store,
            "s1",
            &session(ResolveMode::Draft, pins.clone()),
            &floating(),
        )
        .expect("draft mode");
        assert_eq!(cedar, DRAFT_CEDAR);
        // ... and is refused once the owner does not.
        let err = load_advanced_policy(
            &store,
            "s1",
            &session(ResolveMode::ReleasedOnly, pins),
            &floating(),
        )
        .expect_err("fails closed");
        assert!(
            err.to_string().contains("drafts are not available"),
            "{err}"
        );
    }

    #[test]
    fn with_no_pin_only_a_draft_mode_run_may_fall_to_the_owners_draft() {
        let store = store(false);
        let draft = load_advanced_policy(
            &store,
            "s1",
            &session(ResolveMode::Draft, Vec::new()),
            &floating(),
        )
        .expect("draft mode");
        assert_eq!(draft.0, DRAFT_CEDAR);
        for mode in [ResolveMode::Release, ResolveMode::ReleasedOnly] {
            load_advanced_policy(&store, "s1", &session(mode, Vec::new()), &floating())
                .expect_err("no release means no policy outside Draft mode");
        }
    }
}

/// The `todo_write` path through the PEP: Cedar, the host's call check and the task board write
/// (TB-R3 to R5, R8 to R11). The board is written only for an allowed, checked call.
#[cfg(test)]
mod todo_board_tests {
    use super::*;
    use crate::session::builtin_tool_catalog;
    use crate::task_board::{read_board, scope_for_session, EVENT_SNAPSHOT, EVENT_STEP};
    use crate::workflow::SqliteWorkflowStore;
    use std::sync::Arc;
    use vam_inference::SessionBudget;
    use vam_spec::v1::tool_intent_response::Disposition;
    use vam_spec::v1::{ExecutionLease, ResourceId, ToolIntentRequest, ToolIntentResponse};
    use vam_spec::validation::builtin_tool_digest;

    const SESSION: &str = "sess-todo-board";
    const AGENT: &str = "urn:vam:agent:bun-assistant";
    const RUN: &str = "urn:vam:run:local.vam.dev/acme/todo-board";
    const DENY_TODO_POLICY: &str = r#"
        permit(
            principal,
            action == Action::"ExecuteTool",
            resource == Tool::"read_file"
        );
    "#;

    fn ctx(policy: &str) -> SessionSecurityContext {
        SessionSecurityContext::new(
            SESSION.to_string(),
            AGENT.to_string(),
            policy,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("security context")
    }

    fn lease() -> ExecutionLease {
        ExecutionLease {
            run_id: Some(ResourceId { urn: RUN.into() }),
            step_id: "step-1".into(),
            attempt_id: Some(ResourceId {
                urn: "urn:vam:attempt:local.vam.dev/acme/todo-board".into(),
            }),
            lease_id: Some(ResourceId {
                urn: "urn:vam:lease:local.vam.dev/acme/todo-board".into(),
            }),
            lifecycle_generation: 1,
            fencing_token: vec![1],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: "idem-todo-board".into(),
        }
    }

    fn store() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_catalog_schema().expect("catalog");
        store
            .create_session(SESSION, None, "vm-test", "ws-test", "storage-default")
            .expect("session");
        store
            .record_tool_catalog(SESSION, &builtin_tool_catalog())
            .expect("catalog");
        store
            .persist_run_spec(RUN, "{}", Some(SESSION), AGENT, None, "User::\"tester\"")
            .expect("run");
        store.issue_lease(&lease()).expect("lease");
        store
    }

    fn call(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        todos: serde_json::Value,
    ) -> ToolIntentResponse {
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: "todo_write".into(),
                arguments: vam_spec::harness::json_to_struct(
                    &serde_json::json!({ "todos": todos }),
                ),
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: builtin_tool_digest("todo_write"),
                }),
                call_id: String::new(),
            },
        )
    }

    fn plan_events(store: &SqliteWorkflowStore) -> Vec<String> {
        store
            .read_outbox(0)
            .expect("outbox")
            .into_iter()
            .filter(|e| e.event_type == EVENT_SNAPSHOT || e.event_type == EVENT_STEP)
            .map(|e| e.event_type)
            .collect()
    }

    fn board_len(store: &SqliteWorkflowStore) -> usize {
        let scope = scope_for_session(store, SESSION).expect("scope");
        read_board(store, &scope.space_id, &scope.thread_id)
            .expect("read")
            .map_or(0, |b| b.steps.len())
    }

    fn assert_gate_refusal(resp: &ToolIntentResponse, store: &SqliteWorkflowStore, needle: &str) {
        assert_eq!(resp.disposition, Disposition::Denied as i32, "{resp:?}");
        assert!(resp.capability_token.is_none());
        let message = format!("{:?}", resp.error);
        assert!(message.contains(needle), "{needle:?} not in {message}");
        assert_eq!(board_len(store), 0, "a refused call writes no row");
        assert!(plan_events(store).is_empty(), "and no plan.* event");
    }

    #[test]
    fn an_allowed_call_writes_the_board_and_appends_plan_events() {
        let store = store();
        let ctx = ctx(EXAMPLE_BUN_POLICY);
        let resp = call(
            &ctx,
            &store,
            serde_json::json!([
                {"id": "1", "content": "collect", "status": "in_progress"},
                {"id": "2", "content": "draft", "status": "pending"},
            ]),
        );
        assert_eq!(resp.disposition, Disposition::Authorized as i32, "{resp:?}");
        assert_eq!(board_len(&store), 2);
        assert_eq!(
            plan_events(&store),
            [EVENT_SNAPSHOT, EVENT_STEP],
            "one snapshot, one step line for the step that started"
        );
        // The same call again changes nothing: no rows touched, no new events.
        let again = call(
            &ctx,
            &store,
            serde_json::json!([
                {"id": "1", "content": "collect", "status": "in_progress"},
                {"id": "2", "content": "draft", "status": "pending"},
            ]),
        );
        assert_eq!(again.disposition, Disposition::Authorized as i32);
        assert_eq!(plan_events(&store).len(), 2);
    }

    #[test]
    fn a_cedar_deny_writes_nothing_and_emits_no_plan_event() {
        let store = store();
        let ctx = ctx(DENY_TODO_POLICY);
        let resp = call(
            &ctx,
            &store,
            serde_json::json!([{"id": "1", "content": "collect", "status": "pending"}]),
        );
        assert_eq!(resp.disposition, Disposition::Denied as i32, "{resp:?}");
        assert_eq!(board_len(&store), 0);
        assert!(plan_events(&store).is_empty());
    }

    #[test]
    fn a_bad_state_is_a_gate_refusal_that_writes_nothing() {
        let store = store();
        let ctx = ctx(EXAMPLE_BUN_POLICY);
        // `failed` is vamd's own state; the agent may not write it.
        let resp = call(
            &ctx,
            &store,
            serde_json::json!([{"id": "1", "content": "collect", "status": "failed"}]),
        );
        assert_gate_refusal(&resp, &store, "status");
    }

    #[test]
    fn a_bad_assignee_is_a_gate_refusal_that_writes_nothing() {
        let store = store();
        let ctx = ctx(EXAMPLE_BUN_POLICY);
        let resp = call(
            &ctx,
            &store,
            serde_json::json!([
                {"id": "1", "content": "collect", "status": "pending", "assignee": "root"}
            ]),
        );
        assert_gate_refusal(&resp, &store, "assignee");
    }

    #[test]
    fn a_51st_step_is_a_gate_refusal_that_writes_nothing() {
        let store = store();
        let ctx = ctx(EXAMPLE_BUN_POLICY);
        // 50 steps are fine in one call, so build the over-cap board across two: the first fills
        // the board to the cap, the second asks for one more.
        let fill: Vec<_> = (0..50)
            .map(|n| serde_json::json!({"id": n.to_string(), "content": "c", "status": "pending"}))
            .collect();
        let ok = call(&ctx, &store, serde_json::Value::Array(fill));
        assert_eq!(ok.disposition, Disposition::Authorized as i32, "{ok:?}");
        assert_eq!(board_len(&store), 50);
        let events_before = plan_events(&store).len();
        let resp = call(
            &ctx,
            &store,
            serde_json::json!([{"id": "extra", "content": "one too many", "status": "pending"}]),
        );
        assert_eq!(resp.disposition, Disposition::Denied as i32, "{resp:?}");
        assert!(resp.capability_token.is_none());
        assert!(format!("{:?}", resp.error).contains("50"));
        assert_eq!(board_len(&store), 50, "the board is as it was");
        assert_eq!(
            plan_events(&store).len(),
            events_before,
            "no new plan.* event"
        );
    }
}

/// The `choose_route` path through the PEP: Cedar, the host check and the `run_routes` record
/// (TR-R9 to R13). A row is kept only for an allowed pick, and never holds the why.
#[cfg(test)]
mod route_tests {
    use super::*;
    use crate::session::{builtin_tool_catalog, ToolCatalogEntry};
    use crate::workflow::SqliteWorkflowStore;
    use std::sync::Arc;
    use vam_inference::SessionBudget;
    use vam_spec::triage::{tool_digest, CHOOSE_ROUTE_TOOL};
    use vam_spec::v1::tool_intent_response::Disposition;
    use vam_spec::v1::{ExecutionLease, ResourceId, ToolIntentRequest, ToolIntentResponse};

    const SESSION: &str = "sess-routes";
    const AGENT: &str = "urn:vam:agent:bun-assistant";
    const RUN: &str = "urn:vam:run:local.vam.dev/acme/routes";
    const WHY: &str = "why-marker-9";
    /// Cedar permits the pick and nothing else; a `read_file` call is a Cedar denial.
    const POLICY: &str = r#"
        permit(
            principal,
            action == Action::"ExecuteTool",
            resource == Tool::"choose_route"
        );
    "#;

    fn ctx() -> SessionSecurityContext {
        SessionSecurityContext::new(
            SESSION.to_string(),
            AGENT.to_string(),
            POLICY,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[5u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("security context")
    }

    fn lease() -> ExecutionLease {
        ExecutionLease {
            run_id: Some(ResourceId { urn: RUN.into() }),
            step_id: "step-1".into(),
            attempt_id: Some(ResourceId {
                urn: "urn:vam:attempt:local.vam.dev/acme/routes".into(),
            }),
            lease_id: Some(ResourceId {
                urn: "urn:vam:lease:local.vam.dev/acme/routes".into(),
            }),
            lifecycle_generation: 1,
            fencing_token: vec![1],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: "idem-routes".into(),
        }
    }

    /// A store whose run has `loop.triage` set to `triage`. The catalog always holds the tool, so
    /// the host check is what a lever-off call meets.
    fn store(triage: bool) -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_catalog_schema().expect("catalog");
        store
            .create_session(SESSION, None, "vm-test", "ws-test", "storage-default")
            .expect("session");
        let mut catalog = builtin_tool_catalog();
        catalog.push(ToolCatalogEntry {
            tool_name: CHOOSE_ROUTE_TOOL.into(),
            command: "builtin".into(),
            entrypoint: CHOOSE_ROUTE_TOOL.into(),
            digest: tool_digest(),
            side_effect: vam_spec::v1::SideEffectClass::ReadOnly as i32,
            skill_name: String::new(),
            approval_required: false,
            brings_outside_words: false,
        });
        store
            .record_tool_catalog(SESSION, &catalog)
            .expect("catalog");
        let resolved =
            vam_spec::harness::Harness::resolve(&serde_json::json!({"loop": {"triage": triage}}))
                .expect("harness");
        let record = vam_spec::harness::Harness::record(&resolved).expect("record");
        let mut inputs = prost_types::Struct::default();
        inputs.fields.insert(
            vam_spec::harness::INPUT_KEY.to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StructValue(
                    vam_spec::harness::json_to_struct(&record).expect("struct"),
                )),
            },
        );
        let spec = vam_spec::v1::RunSpec {
            run_id: Some(ResourceId { urn: RUN.into() }),
            inputs: Some(inputs),
            ..Default::default()
        };
        let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).expect("json");
        store
            .persist_run_spec(RUN, &json, Some(SESSION), AGENT, None, "User::\"tester\"")
            .expect("run");
        store.issue_lease(&lease()).expect("lease");
        store
    }

    fn call(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        tool: &str,
        args: serde_json::Value,
    ) -> ToolIntentResponse {
        let digest = if tool == CHOOSE_ROUTE_TOOL {
            tool_digest()
        } else {
            vam_spec::validation::builtin_tool_digest(tool)
        };
        ctx.handle_tool_intent_request(
            store,
            ToolIntentRequest {
                lease: Some(lease()),
                tool_name: tool.into(),
                arguments: vam_spec::harness::json_to_struct(&args),
                arguments_digest: None,
                script_digest: Some(vam_spec::v1::Digest {
                    algorithm: 1,
                    hex_hash: digest,
                }),
                call_id: String::new(),
            },
        )
    }

    fn pick(
        ctx: &SessionSecurityContext,
        store: &SqliteWorkflowStore,
        route: &str,
    ) -> ToolIntentResponse {
        call(
            ctx,
            store,
            CHOOSE_ROUTE_TOOL,
            serde_json::json!({"route": route, "why": WHY}),
        )
    }

    fn allowed(resp: &ToolIntentResponse) -> bool {
        resp.disposition == Disposition::Authorized as i32
    }

    fn rows(store: &SqliteWorkflowStore) -> Vec<crate::run_facts::RunRoute> {
        store.run_routes(RUN).expect("rows")
    }

    /// A gate refusal: denied, no token, the message in the error, no row, and a denial row.
    fn assert_gate_refusal(resp: &ToolIntentResponse, store: &SqliteWorkflowStore, needle: &str) {
        assert_eq!(resp.disposition, Disposition::Denied as i32, "{resp:?}");
        assert!(resp.capability_token.is_none());
        let message = format!("{:?}", resp.error);
        assert!(message.contains(needle), "{needle:?} not in {message}");
        let decisions = store.run_decisions(RUN).expect("decisions");
        let last = decisions.last().expect("a decision row");
        assert_eq!(last.tool_name, CHOOSE_ROUTE_TOOL);
        assert_eq!(last.disposition, "denied");
        assert_eq!(last.decided_by, crate::run_facts::decided_by::GATE);
    }

    #[test]
    fn choose_route_is_refused_when_triage_is_off() {
        let store = store(false);
        let ctx = ctx();
        let resp = pick(&ctx, &store, "do");
        assert_gate_refusal(&resp, &store, "loop.triage");
        assert!(rows(&store).is_empty());
    }

    /// TU-R300: a switch that can't be read is VAM's fault, not a switch that is off.
    #[test]
    fn choose_route_with_an_unreadable_run_spec_is_a_fault() {
        let store = store(true);
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch("UPDATE runs SET spec_json = '{'")
            .unwrap();
        let resp = pick(&ctx(), &store, "do");
        assert_eq!(resp.disposition, Disposition::Denied as i32);
        assert_eq!(resp.error.expect("an error").code, 13);
        assert!(rows(&store).is_empty());
    }

    #[test]
    fn a_route_outside_the_closed_list_is_a_gate_refusal() {
        let store = store(true);
        let ctx = ctx();
        let resp = pick(&ctx, &store, "fly");
        assert_gate_refusal(
            &resp,
            &store,
            "route fly is not open here; open routes: do, make",
        );
        // Missing, empty and over-long why are refused with the why message.
        let long = "x".repeat(161);
        for args in [
            serde_json::json!({"route": "do"}),
            serde_json::json!({"route": "do", "why": ""}),
            serde_json::json!({"route": "do", "why": long}),
        ] {
            let resp = call(&ctx, &store, CHOOSE_ROUTE_TOOL, args);
            assert_gate_refusal(
                &resp,
                &store,
                "why is required: one line, at most 160 characters",
            );
        }
        assert!(rows(&store).is_empty(), "a refused pick keeps no row");
        // 160 characters of two-byte letters fit: the count is Unicode characters.
        let fits = "é".repeat(160);
        let resp = call(
            &ctx,
            &store,
            CHOOSE_ROUTE_TOOL,
            serde_json::json!({"route": "decline", "why": fits}),
        );
        assert!(allowed(&resp), "{resp:?}");
        assert_eq!(rows(&store).len(), 1);
    }

    #[test]
    fn a_sixth_row_is_a_gate_refusal() {
        let store = store(true);
        let ctx = ctx();
        for _ in 0..5 {
            assert!(allowed(&pick(&ctx, &store, "do")));
        }
        let resp = pick(&ctx, &store, "do");
        assert_gate_refusal(&resp, &store, "route already chosen 5 times; carry on");
        assert_eq!(rows(&store).len(), 5);
    }

    #[test]
    fn parallel_picks_stop_at_five() {
        let store = store(true);
        let ctx = ctx();
        let results: Vec<bool> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..12)
                .map(|_| scope.spawn(|| allowed(&pick(&ctx, &store, "do"))))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("thread"))
                .collect()
        });
        assert_eq!(results.iter().filter(|ok| **ok).count(), 5, "{results:?}");
        let kept = rows(&store);
        assert_eq!(kept.len(), 5);
        assert_eq!(
            kept.iter().map(|r| r.seq).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5]
        );
    }

    #[test]
    fn an_allowed_choose_route_writes_one_row_without_why() {
        let store = store(true);
        let ctx = ctx();
        let resp = pick(&ctx, &store, "ask");
        assert!(allowed(&resp), "{resp:?}");
        let kept = rows(&store);
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].seq, kept[0].route.as_str()), (1, "ask"));
        assert_eq!(kept[0].prior_calls, 0, "it came first");
        assert!(kept[0].picked_at > 0);
        // A call decided before the next pick, refused as it is, counts; the picks do not.
        let denied = call(
            &ctx,
            &store,
            "read_file",
            serde_json::json!({"path": "a.txt"}),
        );
        assert_eq!(denied.disposition, Disposition::Denied as i32);
        assert!(allowed(&pick(&ctx, &store, "do")));
        assert!(allowed(&pick(&ctx, &store, "decline")));
        let kept = rows(&store);
        assert_eq!(
            kept.iter().map(|r| r.prior_calls).collect::<Vec<_>>(),
            [0, 1, 1]
        );
        // The why is nowhere in the store: not in the rows, the events or the decisions.
        let everything = {
            let conn = store.connection.lock().unwrap();
            let mut dump = String::new();
            for table in ["run_routes", "run_decisions", "workflow_outbox"] {
                let mut stmt = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
                let n = stmt.column_count();
                let mut q = stmt.query([]).unwrap();
                while let Some(row) = q.next().unwrap() {
                    for i in 0..n {
                        dump.push_str(&format!("{:?} ", row.get_ref(i).unwrap()));
                    }
                }
            }
            dump
        };
        assert!(!everything.contains(WHY), "the why reached the store");
    }

    #[test]
    fn a_route_row_decides_nothing() {
        // Rows of any route change no decision: the same call is decided the same with none and
        // with four, and another tool's decision is untouched.
        let none = store(true);
        let some = store(true);
        for route in ["decline", "decline", "make", "hand"] {
            some.record_run_route(RUN, route).unwrap();
        }
        let (ctx_a, ctx_b) = (ctx(), ctx());
        assert_eq!(
            allowed(&pick(&ctx_a, &none, "do")),
            allowed(&pick(&ctx_b, &some, "do"))
        );
        for store in [&none, &some] {
            let read = call(
                &ctx_a,
                store,
                "read_file",
                serde_json::json!({"path": "a.txt"}),
            );
            assert_eq!(read.disposition, Disposition::Denied as i32);
        }
        let fifth = pick(&ctx_b, &some, "do");
        assert_eq!(
            fifth.disposition,
            Disposition::Denied as i32,
            "only the count"
        );
    }

    #[test]
    fn body_capture_skips_choose_route_args() {
        use crate::trajectory::EVENT_TOOL_INVOKED;
        use vam_storage::{ChunkStore, Drive9Layout};
        use vam_telemetry::TelemetryCapture;

        let store = store(true);
        let dir = tempfile::tempdir().expect("tempdir");
        let mut ctx = ctx();
        ctx.configure_pep_telemetry(
            TelemetryCapture::RedactedFull,
            ChunkStore::new(Drive9Layout::new(dir.path().join("drive9"))),
        );
        assert!(allowed(&pick(&ctx, &store, "do")));
        // Control: capture is on, so another tool's arguments are kept.
        call(
            &ctx,
            &store,
            "read_file",
            serde_json::json!({"path": "control-marker.txt"}),
        );
        let events = store.read_outbox_for_run(RUN, 0).expect("outbox");
        let invoked = |tool: &str| {
            events
                .iter()
                .filter(|e| e.event_type == EVENT_TOOL_INVOKED)
                .find(|e| e.payload.contains(&format!("\"tool_name\":\"{tool}\"")))
                .unwrap_or_else(|| panic!("no tool.invoked for {tool}"))
        };
        let control = invoked("read_file");
        assert!(
            control.payload.contains("args_preview"),
            "{}",
            control.payload
        );
        let route = invoked(CHOOSE_ROUTE_TOOL);
        assert!(!route.payload.contains("args_preview"), "{}", route.payload);
        assert!(!route.payload.contains("args_cas"), "{}", route.payload);
        assert!(
            events.iter().all(|e| !e.payload.contains(WHY)),
            "the why reached an event"
        );
    }

    #[test]
    fn a_failed_route_write_still_allows_the_call() {
        let store = store(true);
        let ctx = ctx();
        {
            let conn = store.connection.lock().unwrap();
            conn.execute_batch("DROP TABLE run_routes").unwrap();
        }
        let resp = pick(&ctx, &store, "do");
        assert!(allowed(&resp), "{resp:?}");
    }

    #[test]
    fn host_cap_counts_rows_already_written() {
        // A new guest starts its own count at 0; the host's rows still count (TR-R13).
        let store = store(true);
        for _ in 0..3 {
            store.record_run_route(RUN, "do").unwrap();
        }
        let ctx = ctx();
        assert!(allowed(&pick(&ctx, &store, "ask")));
        assert!(allowed(&pick(&ctx, &store, "ask")));
        let resp = pick(&ctx, &store, "ask");
        assert_gate_refusal(&resp, &store, "route already chosen 5 times; carry on");
        let kept = rows(&store);
        assert_eq!(kept.len(), 5);
        assert_eq!(
            kept[3].seq, 4,
            "the next seq follows the rows already there"
        );
    }
}

#[cfg(test)]
pub(crate) mod tests {
    //! VAM's own faults in the security check answer 13, 14 or 9, never "permission denied"
    //! (TU-R300, TU-R302; table 1 of the spec).

    use super::permissions_mode_tests as pm;
    use super::*;
    use crate::connector_park::{ConnectorGate, RefuseKind};
    use serde_json::json;
    use vam_spec::v1::PermissionDecision;

    type Asked = (
        Arc<SqliteWorkflowStore>,
        SessionSecurityContext,
        ToolIntentRequest,
    );

    fn request(tool: &str, args: Option<prost_types::Struct>, call_id: &str) -> ToolIntentRequest {
        ToolIntentRequest {
            lease: Some(pm::lease()),
            tool_name: tool.to_string(),
            arguments: args,
            arguments_digest: None,
            script_digest: Some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: vam_spec::validation::host_tool_digest(tool),
            }),
            call_id: call_id.to_string(),
        }
    }

    /// A session whose rule for the MCP tool is `decision`, and a call of that tool.
    fn mcp_call(decision: PermissionDecision) -> Asked {
        let store = pm::setup(
            Some(pm::permissions(&[(
                "mcp:mcp.atlassian.com/create_issue",
                decision,
            )])),
            pm::draft_ver(),
        );
        let ctx = pm::context(&store);
        (
            Arc::new(store),
            ctx,
            request(pm::MCP_TOOL, None, "call-mcp"),
        )
    }

    /// A session that allows every tool, under `forbid` as a company's own rule.
    fn forbidding(forbid: &str) -> (SqliteWorkflowStore, SessionSecurityContext) {
        let mut allow = pm::permissions(&[]);
        allow.tools.as_mut().expect("tools").default = vam_spec::v1::ToolDefault::Allow as i32;
        let store = pm::setup(Some(allow), pm::draft_ver());
        let resolved =
            resolve_session_policy(&store, pm::SESSION, Some(pm::AGENT)).expect("resolve");
        let ctx = SessionSecurityContext::new(
            pm::SESSION.to_string(),
            pm::AGENT.to_string(),
            &format!("{}\n{forbid}", resolved.cedar),
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            None,
            Arc::new(SessionBudget::new(None)),
        )
        .expect("context")
        .with_policy_mode(resolved.mode);
        (store, ctx)
    }

    /// A builtin call of `tool` with `args`, and whether it runs.
    fn runs(
        (store, ctx): &(SqliteWorkflowStore, SessionSecurityContext),
        tool: &str,
        args: serde_json::Value,
    ) -> bool {
        let mut call = request(tool, vam_spec::harness::json_to_struct(&args), "");
        if let Some(digest) = &mut call.script_digest {
            digest.hex_hash = vam_spec::validation::builtin_tool_digest(tool);
        }
        let answer = ctx.handle_tool_intent_request(store, call);
        answer.disposition == Disposition::Authorized as i32
    }

    fn forbid(action: &str, test: &str) -> String {
        format!(
            "forbid (principal, action == Action::\"{action}\", resource) \
             when {{ context has path && {test} }};"
        )
    }

    #[test]
    fn a_path_rule_holds_for_every_spelling() {
        let secret = "context.path like \"/mnt/drive9/workspace/apps/secret/*\"";
        let spellings = |file: &str| {
            [
                format!("apps/secret/{file}"),
                format!("./apps/secret/{file}"),
                format!("apps//secret/./{file}"),
                format!("/mnt/drive9/workspace/apps/secret/{file}"),
                format!("/mnt/drive9/workspace//apps/./secret/{file}"),
                format!("//mnt/drive9/workspace/apps/secret/{file}/"),
            ]
        };
        // One case per check: the one on the tool, then the one on the file.
        for (check, rule) in [
            ("tool", forbid("ExecuteTool", secret)),
            (
                "file",
                format!(
                    "{} {}",
                    forbid("ReadFile", secret),
                    forbid("WriteFile", secret)
                ),
            ),
        ] {
            let w = forbidding(&rule);
            for path in spellings("page.json") {
                for tool in ["read_file", "view_page", "try_app", "glob", "grep"] {
                    assert!(
                        !runs(&w, tool, json!({ "path": path })),
                        "{check} {tool} {path}"
                    );
                }
                for key in ["path", "filepath"] {
                    for (tool, mut args) in [
                        ("write_file", json!({ "content": "x" })),
                        ("edit_file", json!({ "old_string": "a", "new_string": "b" })),
                        ("delete_file", json!({})),
                    ] {
                        args[key] = json!(path);
                        assert!(!runs(&w, tool, args), "{check} {tool} {key} {path}");
                    }
                }
            }
            for path in ["apps/todo/a", "/mnt/drive9/workspace/apps/todo/a"] {
                assert!(
                    runs(&w, "read_file", json!({ "path": path })),
                    "{check} {path}"
                );
            }
        }
        // Another tool's `path` is left as it is sent.
        let sent = forbid("ExecuteTool", "context.path == \"./notes//a\"");
        let w = forbidding(&sent);
        assert!(!runs(&w, "load_skill", json!({ "path": "./notes//a" })));
        assert!(runs(&w, "load_skill", json!({ "path": "notes/a" })));
    }

    #[test]
    fn a_root_form_may_be_read_as_a_folder() {
        let w = forbidding("");
        for path in [
            ".",
            "./",
            "/mnt/drive9/workspace",
            "/mnt/drive9/workspace/",
            "/mnt/drive9/skills",
            "/mnt/drive9/skills/",
        ] {
            for tool in ["read_file", "glob", "grep"] {
                assert!(runs(&w, tool, json!({ "path": path })), "{tool} {path}");
            }
        }
        for path in [
            "/mnt/drive9",
            "/mnt/drive9/workspacefoo",
            "/mnt/drive9/workspacefoo/a",
            "/mnt/drive9/skillsfoo",
        ] {
            for tool in ["read_file", "glob", "grep"] {
                assert!(!runs(&w, tool, json!({ "path": path })), "{tool} {path}");
            }
        }
        // A rule that denies a folder still does, by every spelling of it.
        let w = forbidding(&forbid(
            "ReadFile",
            "context.path like \"/mnt/drive9/skills/*\"",
        ));
        for path in ["/mnt/drive9/skills", "/mnt/drive9/skills/"] {
            assert!(!runs(&w, "read_file", json!({ "path": path })), "{path}");
        }
    }

    /// The words of the refusal of a builtin call, `None` when it runs.
    fn refusal(
        (store, ctx): &(SqliteWorkflowStore, SessionSecurityContext),
        tool: &str,
        args: serde_json::Value,
    ) -> Option<String> {
        let mut call = request(tool, vam_spec::harness::json_to_struct(&args), "");
        if let Some(digest) = &mut call.script_digest {
            digest.hex_hash = vam_spec::validation::builtin_tool_digest(tool);
        }
        let answer = ctx.handle_tool_intent_request(store, call);
        (answer.disposition != Disposition::Authorized as i32)
            .then(|| answer.error.map(|e| e.message).unwrap_or_default())
    }

    const SEARCHES: [&str; 2] = ["glob", "grep"];

    #[track_caller]
    fn assert_closed(w: &(SqliteWorkflowStore, SessionSecurityContext), args: serde_json::Value) {
        for tool in SEARCHES {
            let words = refusal(w, tool, args.clone());
            assert!(words.is_some(), "{tool} {args} runs");
        }
    }

    #[track_caller]
    fn assert_open(w: &(SqliteWorkflowStore, SessionSecurityContext), args: serde_json::Value) {
        for tool in SEARCHES {
            assert_eq!(refusal(w, tool, args.clone()), None, "{tool} {args}");
        }
    }

    const WS: &str = "/mnt/drive9/workspace";

    /// BA-R150: a folder that can hold, at any depth, what a rule keeps from being read is not
    /// searched, however it and the rule are written.
    #[test]
    fn ba_r150_a_search_that_can_reach_a_closed_path_is_refused() {
        for test in [
            "context.path like \"/mnt/drive9/workspace/apps/secret/*\"",
            "context.path == \"/mnt/drive9/workspace/apps/secret/key.txt\"",
            "resource == Path::\"/mnt/drive9/workspace/apps/secret/key.txt\"",
            "resource in [Path::\"/mnt/drive9/workspace/apps/secret/key.txt\"]",
            "[\"/mnt/drive9/workspace/apps/secret/key.txt\"].contains(context.path)",
        ] {
            let w = forbidding(&forbid("ReadFile", test));
            for args in [
                json!({}),
                json!({ "path": "." }),
                json!({ "path": WS }),
                json!({ "path": format!("{WS}/") }),
                json!({ "path": "apps" }),
                json!({ "path": "./apps//" }),
                json!({ "path": "//mnt/drive9/./workspace/apps" }),
                json!({ "filepath": "apps" }),
            ] {
                assert_closed(&w, args);
            }
            assert_open(&w, json!({ "path": "notes" }));
            assert_open(&w, json!({ "path": "apps/todo" }));
            assert_open(&w, json!({ "path": "apps/secret-not" }));
            assert_open(&w, json!({ "path": "/mnt/drive9/skills" }));
        }
    }

    /// BA-R150: wildcards anywhere in a rule's pattern.
    #[test]
    fn ba_r150_a_wildcard_in_the_middle_of_a_pattern() {
        let w = forbidding(&forbid(
            "ReadFile",
            "context.path like \"/mnt/drive9/workspace/apps/*/keys/*\"",
        ));
        assert_closed(&w, json!({}));
        assert_closed(&w, json!({ "path": "apps/a/b" }));
        assert_open(&w, json!({ "path": "notes" }));
        let w = forbidding(&forbid("ReadFile", "context.path like \"*.env\""));
        assert_closed(&w, json!({ "path": "notes" }));
        let w = forbidding(&forbid(
            "ReadFile",
            "context.path like \"/mnt/drive9/w*/apps/secret*\"",
        ));
        assert_closed(&w, json!({ "path": "apps" }));
    }

    /// BA-R150: every action that reaches reading, and the skills folder.
    #[test]
    fn ba_r150_every_rule_on_reading_counts() {
        let secret = "context.path like \"/mnt/drive9/workspace/apps/secret/*\"";
        for rule in [
            format!("forbid (principal, action, resource) when {{ context has path && {secret} }};"),
            format!(
                "forbid (principal, action in [Action::\"ReadFile\"], resource) \
                 when {{ context has path && {secret} }};"
            ),
            forbid("ExecuteTool", secret),
            format!(
                "forbid (principal, action == Action::\"ExecuteTool\", resource == Tool::\"read_file\") \
                 when {{ context has path && {secret} }};"
            ),
            format!(
                "forbid (principal, action == Action::\"ExecuteTool\", resource) \
                 when {{ context has path && {secret} }} \
                 unless {{ context has hitl_approved && context.hitl_approved }};"
            ),
        ] {
            let w = forbidding(&rule);
            assert_closed(&w, json!({ "path": "apps" }));
            assert_open(&w, json!({ "path": "notes" }));
        }
        let w = forbidding(&forbid(
            "ReadFile",
            "context.path like \"/mnt/drive9/skills/db/keys/*\"",
        ));
        assert_closed(&w, json!({ "path": "/mnt/drive9/skills" }));
        assert_closed(&w, json!({ "path": "/mnt/drive9/skills/db/" }));
        assert_open(&w, json!({ "path": "/mnt/drive9/skills/other" }));
        assert_open(&w, json!({}));
        // A rule on writing alone says nothing of a search.
        let w = forbidding(&forbid("WriteFile", secret));
        assert_open(&w, json!({}));
    }

    /// BA-R150: a permit that leaves a part of a folder out keeps it closed too.
    #[test]
    fn ba_r150_a_permit_that_leaves_a_part_out() {
        let (store, ctx) = forbidding("");
        let resolved =
            resolve_session_policy(&store, pm::SESSION, Some(pm::AGENT)).expect("resolve");
        let narrowed = resolved.cedar.replacen(
            "context.path like \"/mnt/drive9/workspace/*\"",
            "(context.path like \"/mnt/drive9/workspace/*\" && \
             !(context.path like \"/mnt/drive9/workspace/apps/secret/*\"))",
            1,
        );
        assert_ne!(narrowed, resolved.cedar);
        let ctx = SessionSecurityContext::new(
            pm::SESSION.to_string(),
            pm::AGENT.to_string(),
            &narrowed,
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            None,
            ctx.budget.clone(),
        )
        .expect("context")
        .with_policy_mode(resolved.mode);
        let w = (store, ctx);
        assert!(refusal(&w, "read_file", json!({ "path": "apps/secret/a" })).is_some());
        assert_closed(&w, json!({ "path": "apps" }));
        assert_open(&w, json!({ "path": "notes" }));
    }

    /// BA-R150: a shared App's limit is a rule set of the run.
    #[test]
    fn ba_r150_an_app_limit_counts() {
        const APP: &str = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let (store, ctx) = forbidding("");
        let limit = format!(
            "forbid (principal in App::\"{APP}\", action == Action::\"ReadFile\", resource) \
             when {{ context has path && context.path like \"{WS}/apps/secret/*\" }};"
        );
        let gate = vam_security::app_limit::AppLimitGate::new(APP, &limit).expect("limit");
        let w = (store, ctx.with_app_limit(Arc::new(gate)));
        assert_closed(&w, json!({ "path": "apps" }));
        assert_open(&w, json!({ "path": "notes" }));
    }

    /// BA-R151: a rule whose paths can't be compared with a folder covers it.
    #[test]
    fn ba_r151_a_rule_that_cannot_be_compared_covers_the_folder() {
        for rule in [
            forbid("ReadFile", "[context.path].containsAny([\"x\"])"),
            forbid(
                "ReadFile",
                "(if context.path like \"*/a\" then context.path else \"b\") == \"c\"",
            ),
        ] {
            let w = forbidding(&rule);
            assert_closed(&w, json!({ "path": "notes" }));
        }
    }

    /// BA-R152: the refusal says what to do and never names the closed folder.
    #[test]
    fn ba_r152_the_refusal_names_no_closed_folder() {
        let w = forbidding(&forbid(
            "ReadFile",
            "context.path like \"/mnt/drive9/workspace/apps/hidden-name/*\"",
        ));
        for tool in SEARCHES {
            let words = refusal(&w, tool, json!({})).expect("refused");
            assert_eq!(
                words,
                "a rule keeps part of this folder closed, so it is not searched as a whole: \
                 search a smaller folder",
            );
        }
    }

    /// BA-R153: with no rule that forbids reading, a search works as before.
    #[test]
    fn ba_r153_with_no_such_rule_a_search_runs() {
        let w = forbidding("");
        for args in [
            json!({}),
            json!({ "path": "." }),
            json!({ "path": WS }),
            json!({ "path": "apps/todo" }),
            json!({ "path": "/mnt/drive9/skills" }),
            json!({ "filepath": "notes" }),
        ] {
            assert_open(&w, args);
        }
    }

    /// BA-R154: the folder checked is the one the machine searches.
    #[test]
    fn ba_r154_the_checked_folder_is_the_searched_one() {
        let w = forbidding(&forbid(
            "ReadFile",
            "context.path like \"/mnt/drive9/workspace/apps/secret/*\"",
        ));
        // `path` wins over `filepath`, as on the machine.
        assert_open(&w, json!({ "path": "notes", "filepath": "apps" }));
        assert_closed(&w, json!({ "path": "apps", "filepath": "notes" }));
        assert_closed(&w, json!({ "path": 3, "filepath": "apps" }));
        // A machine started before `filepath` was read searches the whole workspace for it, so
        // `filepath` alone never opens a search.
        assert_closed(&w, json!({ "filepath": "notes" }));
        // An empty `path` names no folder, so the whole workspace is checked.
        assert_closed(&w, json!({ "path": "" }));
        assert_closed(&w, json!({ "path": "", "filepath": "notes" }));
    }

    /// BA-R102: a `forbid` written with a short path still holds for the file tools.
    #[test]
    fn ba_r102_a_forbid_written_with_a_short_path_holds() {
        for action in ["ExecuteTool", "ReadFile"] {
            let w = forbidding(&forbid(action, "context.path like \"apps/*\""));
            for path in [
                "apps/a.txt",
                "./apps//a.txt",
                "/mnt/drive9/workspace/apps/a.txt",
            ] {
                for tool in ["read_file", "view_page", "glob", "grep"] {
                    assert!(
                        refusal(&w, tool, json!({ "path": path })).is_some(),
                        "{action} {tool} {path}"
                    );
                }
            }
            assert_eq!(refusal(&w, "read_file", json!({ "path": "notes/a" })), None);
            assert_closed(&w, json!({}));
            assert_closed(&w, json!({ "path": "apps" }));
            assert_open(&w, json!({ "path": "notes" }));
        }
        for tool in ["write_file", "edit_file", "delete_file"] {
            let w = forbidding(&forbid("ExecuteTool", "context.path == \"apps/a.txt\""));
            let args = json!({ "path": format!("{WS}/apps/a.txt"), "content": "x",
                "old_string": "x", "new_string": "y" });
            assert!(refusal(&w, tool, args).is_some(), "{tool}");
        }
        // A rule that names only full addresses is not asked about the short form.
        let w = forbidding(
            "forbid (principal, action == Action::\"ExecuteTool\", resource) \
             when { context has path } \
             unless { context.path like \"/mnt/drive9/workspace/public/*\" };",
        );
        assert_eq!(
            refusal(&w, "read_file", json!({ "path": "public/a" })),
            None
        );
    }

    /// A session whose only rules are `policy` and the path limb, as an old policy is written.
    fn only(policy: &str) -> (SqliteWorkflowStore, SessionSecurityContext) {
        let (store, ctx) = forbidding("");
        let ctx = SessionSecurityContext::new(
            pm::SESSION.to_string(),
            pm::AGENT.to_string(),
            &format!("{PERMISSIONS_PATH_LIMB_POLICY}\n{policy}"),
            PolicyMode::Enforce,
            1,
            ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            None,
            ctx.budget.clone(),
        )
        .expect("context");
        (store, ctx)
    }

    /// BA-R102: a rule on a tool that names short paths means what it did when a call sent them,
    /// and says the same of every spelling.
    #[test]
    fn ba_r102_short_path_rules_on_a_tool_keep_their_meaning() {
        let spellings = |file: &str| {
            [
                file.to_string(),
                format!("./{file}"),
                format!(".//{file}"),
                format!("{WS}/{file}"),
                format!("//mnt/drive9/./workspace//{file}"),
            ]
        };
        let tool = |effect: &str, clauses: &str| {
            format!("{effect} (principal, action == Action::\"ExecuteTool\", resource) {clauses};")
        };
        let every = "permit (principal, action == Action::\"ExecuteTool\", resource);";
        for (policy, runs_on, refused_on) in [
            (
                tool(
                    "permit",
                    "when { context has path } unless { context.path like \"secret/*\" }",
                ),
                "notes/k",
                "secret/k",
            ),
            (
                tool(
                    "permit",
                    "when { context has path && context.path like \"apps/*\" }",
                ),
                "apps/a",
                "notes/a",
            ),
            (
                format!(
                    "{every} {}",
                    tool(
                        "forbid",
                        "when { context has path } unless { context.path like \"apps/*\" }",
                    )
                ),
                "apps/a",
                "notes/a",
            ),
            (
                format!(
                    "{every} {}",
                    tool(
                        "forbid",
                        "when { context has path && context.path like \"./secret/*\" }",
                    )
                ),
                "notes/k",
                "secret/k",
            ),
        ] {
            let w = only(&policy);
            for path in spellings(runs_on) {
                assert!(
                    runs(&w, "read_file", json!({ "path": path })),
                    "{policy} {path}"
                );
            }
            for path in spellings(refused_on) {
                assert!(
                    !runs(&w, "read_file", json!({ "path": path })),
                    "{policy} {path}"
                );
            }
        }
        // And a search of the folder that such a `forbid` leaves open runs.
        let w = only(&format!(
            "{every} {}",
            tool(
                "forbid",
                "when { context has path } unless { context.path like \"apps/*\" }",
            )
        ));
        assert_open(&w, json!({ "path": "apps/todo/" }));
        assert_closed(&w, json!({ "path": "notes/" }));
        // A permit that leaves a folder out closes the workspace to a search.
        let w = only(&format!(
            "{} {}",
            tool(
                "permit",
                "when { context has path } unless { context.path like \"secret/*\" }",
            ),
            "permit (principal, action == Action::\"ExecuteTool\", resource == Tool::\"grep\");"
        ));
        assert_closed(&w, json!({ "path": "." }));
        assert_open(&w, json!({ "path": "notes" }));
    }

    /// A call the policy allows.
    pub(crate) fn allowed_call() -> Asked {
        mcp_call(PermissionDecision::Allow)
    }

    fn ask_person_that_asks() -> Asked {
        let store = pm::ask_world(&[("builtin:ask_person", PermissionDecision::Ask)]);
        let ctx = pm::context(&store);
        let (request, _) = pm::ask_grant_request("Please send the figures");
        (Arc::new(store), ctx, request)
    }

    fn reply_that_asks() -> Asked {
        let (store, _) = pm::reply_world(&pm::BOTH_ASK);
        let ctx = pm::context(&store);
        let (request, _) = pm::reply_request(crate::request_reply::Tool::Reply, "Done");
        (Arc::new(store), ctx, request)
    }

    fn remember_that_asks() -> Asked {
        let store = pm::setup(pm::allow_remember(), pm::draft_ver());
        let ctx = pm::context(&store);
        pm::flag_the_run(&store);
        let args = crate::playbook_activation::json_to_struct(&pm::remember_args());
        (Arc::new(store), ctx, request("remember", args, ""))
    }

    /// The same call again while the outcome of the first one is not known.
    fn repeat_that_asks() -> Asked {
        let (store, ctx, call) = mcp_call(PermissionDecision::Allow);
        let first = ctx.handle_tool_intent_request(&store, call.clone());
        assert_eq!(first.disposition, Disposition::Authorized as i32);
        store
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE effect_journal SET state = 'unknown'", [])
            .unwrap();
        let again = ToolIntentRequest {
            call_id: "call-again".to_string(),
            ..call
        };
        (store, ctx, again)
    }

    fn background_that_asks() -> Asked {
        let store = pm::ask_world(&[("builtin:background_start", PermissionDecision::Ask)]);
        let mut catalog = pm::catalog();
        catalog.push(crate::background::catalog_entry());
        store.record_tool_catalog(pm::SESSION, &catalog).unwrap();
        crate::session_targets::assemble_session_targets(&store, pm::SESSION, &catalog, &[])
            .unwrap();
        let ctx = pm::context(&store);
        let args = crate::playbook_activation::json_to_struct(
            &serde_json::json!({"title": "Match invoices", "message": "Do the matching."}),
        );
        (
            Arc::new(store),
            ctx,
            request(crate::background::TOOL, args, ""),
        )
    }

    fn sql(store: &SqliteWorkflowStore, batch: &str) {
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch(batch)
            .unwrap();
    }

    /// A full disk for every new row of `table`.
    fn fail_inserts(store: &SqliteWorkflowStore, table: &str) {
        sql(
            store,
            &format!(
                "CREATE TRIGGER full_{table} BEFORE INSERT ON {table}
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
            ),
        );
    }

    #[track_caller]
    fn assert_fault(site: &str, response: &ToolIntentResponse, code: i32) {
        assert_eq!(
            response.disposition,
            Disposition::Denied as i32,
            "{site}: {response:?}"
        );
        assert!(response.capability_token.is_none(), "{site}");
        let error = response.error.as_ref().expect("an error");
        assert_eq!(error.code, code, "{site}: {error:?}");
        assert!(error.details.is_empty(), "{site}: a fault has no fix line");
        for raw in ["disk full", "no such table", "HITL", "{"] {
            assert!(!error.message.contains(raw), "{site}: {}", error.message);
        }
    }

    #[test]
    fn a_storage_fault_in_the_check_is_not_a_policy_refusal() {
        // Every call that waits for a person: the wait can't be saved, or has no lease to be
        // saved under.
        type World = fn() -> Asked;
        let waits: [(&str, World); 10] = [
            ("the policy's ask", || mcp_call(PermissionDecision::Ask)),
            (
                "start_playbook",
                crate::playbook_activation::tests::start_that_asks,
            ),
            (
                "run_step",
                crate::playbook_activation::tests::step_that_asks,
            ),
            ("ask_user", crate::outbox::tests::question_that_asks),
            ("propose_change", crate::outbox::tests::proposal_that_asks),
            ("ask_person", ask_person_that_asks),
            ("request_reply", reply_that_asks),
            ("background_start", background_that_asks),
            ("remember", remember_that_asks),
            ("a repeated call", repeat_that_asks),
        ];
        for (site, world) in waits {
            let (store, ctx, call) = world();
            let waiting = ctx.handle_tool_intent_request(&store, call);
            assert_eq!(
                waiting.disposition,
                Disposition::Suspended as i32,
                "{site}: {waiting:?}"
            );

            let (store, ctx, call) = world();
            fail_inserts(&store, "hitl_pending");
            let stopped = ctx.handle_tool_intent_request(&store, call);
            assert_fault(site, &stopped, 13);

            let (store, ctx, mut call) = world();
            call.lease.as_mut().unwrap().attempt_id = None;
            let stopped = ctx.handle_tool_intent_request(&store, call);
            assert_fault(&format!("{site}, no lease"), &stopped, 13);
        }

        // The proposal behind the card can't be saved.
        let (store, ctx, call) = crate::outbox::tests::proposal_that_asks();
        fail_inserts(&store, "change_proposals");
        let stopped = ctx.handle_tool_intent_request(&store, call);
        assert_fault("the proposal", &stopped, 13);

        // What a gate must read to plan the call.
        let plans: [(&str, World, &str); 5] = [
            (
                "the run's switches, propose_change",
                crate::outbox::tests::proposal_that_asks,
                "UPDATE runs SET spec_json = '{'",
            ),
            (
                "the run's spec",
                crate::playbook_activation::tests::start_that_asks,
                "UPDATE runs SET spec_json = '{'",
            ),
            (
                "who started the run, ask_person",
                ask_person_that_asks,
                "UPDATE runs SET spec_json = '{'",
            ),
            (
                "who started the run, request_reply",
                reply_that_asks,
                "UPDATE runs SET spec_json = '{'",
            ),
            (
                "who started the run, background_start",
                background_that_asks,
                "DROP TABLE run_requests",
            ),
        ];
        for (site, world, broken) in plans {
            let (store, ctx, call) = world();
            sql(&store, broken);
            let stopped = ctx.handle_tool_intent_request(&store, call);
            assert_fault(site, &stopped, 13);
        }

        // What the check itself reads or writes.
        let reads = [
            ("the tool catalog", "DROP TABLE session_tool_catalog", 13),
            (
                "the permission target",
                "DROP TABLE session_tool_targets",
                13,
            ),
            ("the playbook guard", "DROP TABLE run_playbook", 13),
            ("the journal row", "DROP TABLE effect_journal", 14),
        ];
        for (site, broken, code) in reads {
            let (store, ctx, call) = mcp_call(PermissionDecision::Allow);
            sql(&store, broken);
            let stopped = ctx.handle_tool_intent_request(&store, call);
            assert_fault(site, &stopped, code);
        }

        // A call id that another call already used.
        let (store, ctx, call) = mcp_call(PermissionDecision::Allow);
        ctx.handle_tool_intent_request(&store, call.clone());
        sql(
            &store,
            "UPDATE effect_journal SET args_digest = 'other', state = 'confirmed'",
        );
        let stopped = ctx.handle_tool_intent_request(&store, call);
        assert_fault("a call id used twice", &stopped, 9);

        // The connector gate: the connector, the session's owner or the pause can't be read or
        // saved.
        let park = || ConnectorGate::Park {
            connector_id: "microsoft-365".into(),
            name: "Microsoft 365".into(),
            reconnect: false,
        };
        let (store, ctx, call) = mcp_call(PermissionDecision::Allow);
        let unread = ConnectorGate::Fault("no such table: x".into(), RefuseKind::Unknown);
        let stopped = ctx.handle_tool_intent_request_gated(&store, call, unread);
        assert_fault("the connector", &stopped, 13);
        let (store, ctx, call) = mcp_call(PermissionDecision::Allow);
        fail_inserts(&store, "hitl_pending");
        let stopped = ctx.handle_tool_intent_request_gated(&store, call, park());
        assert_fault("the pause for a connection", &stopped, 13);
        let (store, ctx, call) = mcp_call(PermissionDecision::Allow);
        fail_inserts(&store, "effect_journal");
        let stopped = ctx.handle_tool_intent_request_gated(&store, call, park());
        assert_fault("the paused call's journal row", &stopped, 14);

        // A real refusal keeps its code.
        let (store, ctx, call) = mcp_call(PermissionDecision::Deny);
        let refused = ctx.handle_tool_intent_request(&store, call);
        assert_eq!(refused.error.unwrap().code, 7);
    }

    /// The fault changes the answer only: the run still records a denied call, and why.
    #[test]
    fn a_fault_in_the_check_keeps_the_decision_record() {
        let (store, ctx, call) = mcp_call(PermissionDecision::Ask);
        fail_inserts(&store, "hitl_pending");
        ctx.handle_tool_intent_request(&store, call);
        let (disposition, decided_by): (String, String) = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT disposition, decided_by FROM run_decisions",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(disposition, "denied");
        assert_eq!(decided_by, crate::run_facts::decided_by::HOST_ERROR);
        let events = store.read_outbox_for_run(pm::RUN, 0).unwrap();
        let decided = events
            .iter()
            .find(|e| e.event_type == crate::trajectory::EVENT_POLICY_DECIDED)
            .expect("the decision's event");
        assert!(decided.payload.contains("DENY"), "{}", decided.payload);
    }

    #[test]
    fn a_yes_without_a_token_is_a_fault() {
        let (store, mut ctx, call) = mcp_call(PermissionDecision::Allow);
        ctx.mint = |_, _| {
            Err(vam_security::SecurityError::TokenSerialization(
                "disk full".into(),
            ))
        };
        let stopped = ctx.handle_tool_intent_request(&store, call);
        assert_fault("the token", &stopped, 13);
    }
}

/// The pause of a tool that brings other people's words, at the call (TM-R21 to R23).
#[cfg(test)]
mod outside_words_tests {
    use super::permissions_mode_tests::{call, lease, MCP_TOOL, RUN, SESSION};
    use super::*;
    use crate::choice_use::tests::{
        approve, assert_asks, assert_runs, card, card_reason, last_record, recorded, save, sql,
        text, world, write, World, FILE_A, WRITE,
    };
    use vam_spec::v1::tool_intent_response::Disposition;
    use vam_spec::v1::PermissionDecision::{self, Allow, Ask, Deny};

    /// A skill tool that only reads, so the rules by side effect allow it.
    const READ: &str = "jira_search";
    const READ_TARGET: &str = "skill:jira/jira_search";
    const ISSUE_TARGET: &str = "mcp:mcp.atlassian.com/create_issue";
    const OTHERS: &str =
        "other people's words are in this chat: asks every time, a new chat starts clean";

    fn mark(w: &World, tool: &str) {
        sql(
            w,
            "UPDATE session_tool_catalog SET brings_outside_words = 1 \
             WHERE session_id = ?1 AND tool_name = ?2",
            [SESSION, tool],
        );
    }

    /// A screened run in the owner's chat, where `read` brings other people's words.
    fn marked(rules: &[(&str, PermissionDecision)]) -> World {
        let w = world(rules);
        mark(&w, READ);
        w
    }

    /// The causes in the run's row and the chat's; `None`: no row.
    fn causes(w: &World) -> (Option<String>, Option<String>) {
        (
            text(
                w,
                "SELECT (SELECT cause FROM paused_marks WHERE kind = 'run' AND key1 = ?1)",
                [RUN],
            ),
            text(
                w,
                "SELECT (SELECT cause FROM paused_marks WHERE kind = 'chat')",
                [],
            ),
        )
    }

    /// As the screened run starts.
    fn clear() -> (Option<String>, Option<String>) {
        (Some(String::new()), None)
    }

    fn paused() -> (Option<String>, Option<String>) {
        (Some("others".into()), Some("others".into()))
    }

    fn request(tool: &str, call_id: &str) -> ToolIntentRequest {
        ToolIntentRequest {
            lease: Some(lease()),
            tool_name: tool.to_string(),
            arguments: None,
            arguments_digest: None,
            script_digest: None,
            call_id: call_id.to_string(),
        }
    }

    fn send(w: &World, request: ToolIntentRequest) -> ToolIntentResponse {
        w.ctx.handle_tool_intent_request(&w.store, request)
    }

    #[track_caller]
    fn assert_stopped(response: &ToolIntentResponse) {
        assert_eq!(
            response.disposition,
            Disposition::Denied as i32,
            "{response:?}"
        );
        assert!(response.capability_token.is_none(), "{response:?}");
    }

    /// Refused as a fault of VAM's own.
    #[track_caller]
    fn assert_fault(response: &ToolIntentResponse) {
        assert_stopped(response);
        let error = response.error.as_ref().expect("an error");
        assert_eq!(
            *error,
            tool_failure::check_fault(READ, "as a fault is answered"),
        );
    }

    #[test]
    fn the_pause_is_there_before_the_answer() {
        let w = marked(&[(WRITE, Ask), (READ_TARGET, Ask)]);
        save(&w, WRITE, "allow");
        save(&w, READ_TARGET, "allow");
        assert_runs(&write(&w, FILE_A));
        assert_eq!(causes(&w), clear());
        // The marked call itself is decided without the pause: its saved choice answers it.
        assert_runs(&call(&w.ctx, &w.store, READ));
        assert_eq!(causes(&w), paused());
        // Every call decided after it is decided with the pause.
        let asked = assert_asks(&write(&w, FILE_A));
        assert_eq!(card_reason(&w, &asked), OTHERS);

        // It is there before the token is made: a call that then gets none has paused already.
        let mut w = marked(&[]);
        w.ctx.mint = |_, _| {
            Err(vam_security::SecurityError::TokenSerialization(
                "disk full".into(),
            ))
        };
        assert_stopped(&call(&w.ctx, &w.store, READ));
        assert_eq!(causes(&w), paused());

        // And before the journal: the same for a call whose row can't be written.
        let w = world(&[(ISSUE_TARGET, Allow)]);
        mark(&w, MCP_TOOL);
        sql(
            &w,
            "CREATE TRIGGER no_journal BEFORE INSERT ON effect_journal \
             BEGIN SELECT RAISE(ABORT, 'no'); END",
            [],
        );
        assert_stopped(&send(&w, request(MCP_TOOL, "c1")));
        assert_eq!(causes(&w), paused());
    }

    #[test]
    fn a_marked_tool_does_not_run_without_its_pause() {
        for broken in [
            "CREATE TRIGGER no_marks BEFORE INSERT ON paused_marks \
             BEGIN SELECT RAISE(ABORT, 'no'); END",
            // The chat can't be found out.
            "UPDATE runs SET spec_json = '{' || spec_json",
        ] {
            let w = marked(&[(WRITE, Allow)]);
            sql(&w, broken, []);
            // A tool without the mark still runs: what stops the other is its pause.
            assert_runs(&write(&w, FILE_A));
            assert_fault(&call(&w.ctx, &w.store, READ));
            assert_eq!(
                last_record(&w),
                recorded("denied", "host_error", false),
                "{broken}"
            );
            assert_eq!(causes(&w), clear(), "{broken}");
        }
    }

    #[test]
    fn a_failed_pause_leaves_no_trace() {
        // The run's row is written first and the chat's second.
        const NO_CHAT: &str = "CREATE TRIGGER no_chat BEFORE INSERT ON paused_marks \
                               WHEN NEW.kind = 'chat' BEGIN SELECT RAISE(ABORT, 'no'); END";
        for screened in [true, false] {
            let w = marked(&[(WRITE, Ask)]);
            save(&w, WRITE, "allow");
            if !screened {
                sql(&w, "DELETE FROM paused_marks", []);
            }
            let before = causes(&w);
            sql(&w, NO_CHAT, []);
            assert_fault(&call(&w.ctx, &w.store, READ));
            assert_eq!(causes(&w), before, "{screened}");
            // Nothing waits in memory: the next check writes nothing from it.
            sql(&w, "DROP TRIGGER no_chat", []);
            if screened {
                assert_runs(&write(&w, FILE_A));
                assert_eq!(causes(&w), clear());
            }
        }
    }

    #[test]
    fn only_an_allowed_call_pauses() {
        // Refused by the rules.
        let w = marked(&[(READ_TARGET, Deny)]);
        assert_stopped(&call(&w.ctx, &w.store, READ));
        assert_eq!(causes(&w), clear());

        // Refused by a saved "Always deny".
        let w = marked(&[(READ_TARGET, Ask)]);
        save(&w, READ_TARGET, "deny");
        assert_stopped(&call(&w.ctx, &w.store, READ));
        assert_eq!(causes(&w), clear());

        // Waiting for a card, then allowed.
        let w = marked(&[(READ_TARGET, Ask)]);
        let asked = card(&w, &call(&w.ctx, &w.store, READ));
        assert_eq!(causes(&w), clear());
        approve(&w, &asked);
        assert_runs(&call(&w.ctx, &w.store, READ));
        assert_eq!(causes(&w), paused());

        // Refused for its connector, or waiting for a sign-in.
        for gate in [
            crate::connector_park::ConnectorGate::Refuse(
                "not enabled".into(),
                crate::connector_park::RefuseKind::Unknown,
            ),
            crate::connector_park::ConnectorGate::Park {
                connector_id: "microsoft-365".into(),
                name: "Microsoft 365".into(),
                reconnect: false,
            },
        ] {
            let w = marked(&[]);
            let response =
                w.ctx
                    .handle_tool_intent_request_gated(&w.store, request(READ, "c1"), gate);
            assert_ne!(
                response.disposition,
                Disposition::Authorized as i32,
                "{response:?}"
            );
            assert_eq!(causes(&w), clear());
        }

        // Answered with its old answer again.
        let w = world(&[(ISSUE_TARGET, Allow)]);
        mark(&w, MCP_TOOL);
        assert_runs(&send(&w, request(MCP_TOOL, "c1")));
        assert_eq!(causes(&w), paused());
        sql(&w, "UPDATE effect_journal SET state = 'confirmed'", []);
        sql(&w, "DELETE FROM paused_marks", []);
        let again = send(&w, request(MCP_TOOL, "c1"));
        assert_eq!(again.disposition, Disposition::Replayed as i32, "{again:?}");
        assert_eq!(causes(&w), (None, None));
    }
}

#[cfg(test)]
mod card_id_tests {
    use super::CardIds;

    #[test]
    fn a_card_id_is_not_used_again_after_a_restart_in_the_same_second() {
        let (before, after) = (CardIds::new(), CardIds::new());
        let now = 1_798_231_032;
        let first = before.next(now);
        assert_ne!(first, after.next(now), "the first card of each start");
        assert!(first < before.next(now), "one start's cards stay in order");
    }
}
