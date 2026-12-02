//! Delegation and report back (PA3, `spec/features/primary-agent/3-delegation.md`).
//!
//! The assistant hands a job to another agent the person may use with the `delegate_run` host
//! tool. This module holds the run sources a child and a report carry, the `delegations`
//! store, the per-task limit, the tool's opt-in and catalog entry, the host-written list of
//! agents the tool offers, and the text the approval card shows.
//!
//! Everything the host decides comes from the leased run and the host's own rows, never from
//! the tool's arguments: the agent list in the schema is a hint only.

use std::sync::OnceLock;

use prost_types::value::Kind;
use prost_types::{Struct, Value};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::OrchestratorError;
use crate::session::ToolCatalogEntry;
use crate::workflow::SqliteWorkflowStore;

/// The host tool's name.
pub const TOOL: &str = "delegate_run";
/// The permission target that opts an agent in (owner decision 3).
pub const TARGET: &str = "builtin:delegate_run";
/// `runs.source` prefix of a child run: `delegate:<parentRunId>` (PA-R219, owner decision 1).
pub const DELEGATE_SOURCE_PREFIX: &str = "delegate:";
/// `runs.source` prefix of a report run: `report:<childRunId>` (PA-R219, owner decision 1).
pub const REPORT_SOURCE_PREFIX: &str = "report:";
/// Run-input field carrying the agents the tool offers (a JSON array of [`OfferedAgent`], as a
/// string). Host-written; a caller cannot set it.
pub const AGENTS_FIELD: &str = "delegate_agents";
/// At most this many agents are offered (PA-R201).
pub const MAX_AGENTS: usize = 20;
/// `title` is 1 to 80 characters (PA-R201).
pub const MAX_TITLE_CHARS: usize = 80;
/// `message` is at most 32 KiB (PA-R201).
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024;
/// Env var overriding the per-task limit (PA-R208, owner decision 6).
pub const ENV_MAX_PER_TASK: &str = "VAMD_MAX_DELEGATIONS_PER_TASK";
/// Delegations per task when the env var is unset or invalid (locked 5).
pub const DEFAULT_MAX_PER_TASK: u32 = 4;

/// Stored states of a delegation. `waiting` is derived at read time (open question 4).
pub const STATE_QUEUED: &str = "queued";
pub const STATE_RUNNING: &str = "running";
pub const STATE_DONE: &str = "done";
pub const STATE_FAILED: &str = "failed";
pub const STATE_NOT_STARTED: &str = "not_started";

// ---------------------------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------------------------

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS delegations (
            child_run_id TEXT PRIMARY KEY NOT NULL,
            parent_run_id TEXT NOT NULL,
            parent_space_id TEXT NOT NULL,
            parent_thread_id TEXT NOT NULL,
            owner_user_id TEXT NOT NULL,
            agent_urn TEXT NOT NULL,
            title TEXT NOT NULL,
            request_digest TEXT NOT NULL,
            state TEXT NOT NULL
                CHECK (state IN ('queued', 'running', 'done', 'failed', 'not_started')),
            reason TEXT NOT NULL DEFAULT '',
            reported_at INTEGER,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_delegations_parent_run ON delegations(parent_run_id);
        CREATE INDEX IF NOT EXISTS idx_delegations_parent_thread
            ON delegations(parent_thread_id, created_at);
        ",
    )?;
    Ok(())
}

/// One `delegations` row (design section 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationRow {
    pub child_run_id: String,
    pub parent_run_id: String,
    pub parent_space_id: String,
    pub parent_thread_id: String,
    pub owner_user_id: String,
    pub agent_urn: String,
    /// The asked `title` (the report names it, PA-R226).
    pub title: String,
    /// `sha256:<hex>` of the asked `message` (owner decision 9).
    pub request_digest: String,
    pub state: String,
    /// Short host reason for `failed` / `not_started` (owner decision 15).
    pub reason: String,
    pub reported_at: Option<i64>,
    pub created_at: i64,
}

/// `sha256:<hex>` of a delegation's message: the receipts carry this, never the text.
pub fn request_digest(message: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(message.as_bytes()))
}

fn row_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<DelegationRow> {
    Ok(DelegationRow {
        child_run_id: row.get(0)?,
        parent_run_id: row.get(1)?,
        parent_space_id: row.get(2)?,
        parent_thread_id: row.get(3)?,
        owner_user_id: row.get(4)?,
        agent_urn: row.get(5)?,
        title: row.get(6)?,
        request_digest: row.get(7)?,
        state: row.get(8)?,
        reason: row.get(9)?,
        reported_at: row.get(10)?,
        created_at: row.get(11)?,
    })
}

const COLUMNS: &str = "child_run_id, parent_run_id, parent_space_id, parent_thread_id, \
     owner_user_id, agent_urn, title, request_digest, state, reason, reported_at, created_at";

/// Insert a row on a connection the caller holds (so the child's thread, run and row can be
/// written in one store step).
pub(crate) fn insert_on(c: &Connection, row: &DelegationRow) -> Result<(), OrchestratorError> {
    c.execute(
        &format!("INSERT INTO delegations ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"),
        params![
            row.child_run_id,
            row.parent_run_id,
            row.parent_space_id,
            row.parent_thread_id,
            row.owner_user_id,
            row.agent_urn,
            row.title,
            row.request_digest,
            row.state,
            row.reason,
            row.reported_at,
            row.created_at,
        ],
    )?;
    Ok(())
}

impl SqliteWorkflowStore {
    pub fn insert_delegation(&self, row: &DelegationRow) -> Result<(), OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        insert_on(&c, row)
    }

    /// Set a delegation's state and host reason. A missing row is `NotFound`.
    pub fn set_delegation_state(
        &self,
        child_run_id: &str,
        state: &str,
        reason: &str,
    ) -> Result<(), OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let n = c.execute(
            "UPDATE delegations SET state = ?2, reason = ?3 WHERE child_run_id = ?1",
            params![child_run_id, state, reason],
        )?;
        if n == 0 {
            return Err(OrchestratorError::NotFound(format!(
                "delegation '{child_run_id}' not found"
            )));
        }
        Ok(())
    }

    pub fn get_delegation(
        &self,
        child_run_id: &str,
    ) -> Result<Option<DelegationRow>, OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(c.query_row(
            &format!("SELECT {COLUMNS} FROM delegations WHERE child_run_id = ?1"),
            [child_run_id],
            row_from,
        )
        .optional()?)
    }

    /// Delegations the asking run (task) already made: the limit counts these (PA-R208).
    pub fn count_delegations_for_run(&self, parent_run_id: &str) -> Result<u32, OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(c.query_row(
            "SELECT COUNT(*) FROM delegations WHERE parent_run_id = ?1",
            [parent_run_id],
            |row| row.get::<_, u32>(0),
        )?)
    }

    /// Delegations made from one thread, oldest first (the thread read's `children`, PA-R221).
    pub fn list_delegations_for_thread(
        &self,
        parent_thread_id: &str,
    ) -> Result<Vec<DelegationRow>, OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut stmt = c.prepare(&format!(
            "SELECT {COLUMNS} FROM delegations WHERE parent_thread_id = ?1
             ORDER BY created_at, rowid"
        ))?;
        let rows = stmt.query_map([parent_thread_id], row_from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(OrchestratorError::Database)
    }
}

// ---------------------------------------------------------------------------------------------
// Per-task limit
// ---------------------------------------------------------------------------------------------

/// The limit a raw env value reads as, with the warning to log when it is invalid. Unset reads
/// as the default with no warning; 0, negative or non-numeric reads as the default with a
/// warning (owner decision 6).
pub fn parse_limit(raw: Option<&str>) -> (u32, Option<String>) {
    let Some(raw) = raw else {
        return (DEFAULT_MAX_PER_TASK, None);
    };
    match raw.trim().parse::<i64>() {
        Ok(n) if n > 0 => (u32::try_from(n).unwrap_or(u32::MAX), None),
        _ => (
            DEFAULT_MAX_PER_TASK,
            Some(format!(
                "{ENV_MAX_PER_TASK}={raw:?} is not a positive integer; using {DEFAULT_MAX_PER_TASK}"
            )),
        ),
    }
}

/// [`parse_limit`] over an env lookup, logging the warning.
fn limit_from_env(lookup: impl Fn(&str) -> Option<String>) -> u32 {
    let raw = lookup(ENV_MAX_PER_TASK);
    let (limit, warning) = parse_limit(raw.as_deref());
    if let Some(warning) = warning {
        tracing::warn!("{warning}");
    }
    limit
}

static LIMIT: OnceLock<u32> = OnceLock::new();

/// Read the limit once; vamd calls this at start so an invalid value warns there.
pub fn init_limit_from_env() -> u32 {
    *LIMIT.get_or_init(|| limit_from_env(|name| std::env::var(name).ok()))
}

/// Delegations a task may make (read once; the first call reads the env).
pub fn max_per_task() -> u32 {
    init_limit_from_env()
}

// ---------------------------------------------------------------------------------------------
// Opt-in and catalog
// ---------------------------------------------------------------------------------------------

/// True when the agent has a rule that names exactly `builtin:delegate_run` and allows it or
/// asks for it (owner decision 3). A default or a wildcard never opts in.
pub fn offers(permissions: Option<&vam_spec::v1::AgentPermissions>) -> bool {
    let Ok(want) = vam_spec::permissions::Target::parse(TARGET) else {
        return false;
    };
    let allow = vam_spec::v1::PermissionDecision::Allow as i32;
    let ask = vam_spec::v1::PermissionDecision::Ask as i32;
    permissions
        .and_then(|p| p.tools.as_ref())
        .is_some_and(|tools| {
            tools.rules.iter().any(|rule| {
                (rule.decision == allow || rule.decision == ask)
                    && vam_spec::permissions::Target::parse(&rule.target).is_ok_and(|t| t == want)
            })
        })
}

/// Host-side lookup for a session: the agent the run is pinned to, never the tool args.
pub fn session_opted_in(store: &SqliteWorkflowStore, session_id: &str) -> bool {
    crate::policy_legacy::load_session_agent(store, session_id, None)
        .ok()
        .and_then(|s| s.agent)
        .is_some_and(|a| offers(a.permissions.as_ref()))
}

/// Catalog entry: a host tool of the host's own that acts outside the run (PA-R202), so a
/// policy `ask` raises the approval card first. It is not an internal adapter.
pub fn catalog_entry() -> ToolCatalogEntry {
    ToolCatalogEntry {
        tool_name: TOOL.to_string(),
        command: "host".to_string(),
        entrypoint: TOOL.to_string(),
        digest: vam_spec::validation::host_tool_digest(TOOL),
        side_effect: vam_spec::v1::SideEffectClass::MutableExternal as i32,
        skill_name: String::new(),
        approval_required: false,
    }
}

// ---------------------------------------------------------------------------------------------
// The offered agent list
// ---------------------------------------------------------------------------------------------

/// One agent the tool offers the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferedAgent {
    pub urn: String,
    pub label: String,
}

/// Up to [`MAX_AGENTS`] agents the person may use, most recently run by them first, the run's
/// own agent left out (PA-R201). "May use" is the catalog's own admitted read with the agent
/// access rule (`get_agent_record_visible`, PA1); a hint only, the tool's checks decide.
pub fn agent_list(
    store: &SqliteWorkflowStore,
    owner_user_id: &str,
    org_admin: bool,
    caller_agent_urn: &str,
) -> Result<Vec<OfferedAgent>, OrchestratorError> {
    let owner = crate::owner::resolved_owner(owner_user_id).to_string();
    let candidates: Vec<String> = {
        let c = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut stmt = c.prepare(
            "SELECT a.urn FROM agents a
             WHERE a.channel = 'released' OR a.owner_user_id = ?1
             GROUP BY a.urn
             ORDER BY COALESCE((SELECT MAX(r.rowid) FROM runs r
                                WHERE r.agent_urn = a.urn AND r.owner_user_id = ?1), 0) DESC,
                      MAX(a.rowid) DESC",
        )?;
        let rows = stmt.query_map([&owner], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut out = Vec::new();
    for urn in candidates {
        if out.len() >= MAX_AGENTS {
            break;
        }
        if urn == caller_agent_urn {
            continue;
        }
        let Ok(record) = store.get_agent_record_visible(&urn, owner_user_id, org_admin) else {
            continue;
        };
        let label = record
            .spec
            .as_ref()
            .map(|s| s.display_name.trim().to_string())
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| urn.clone());
        out.push(OfferedAgent { urn, label });
    }
    Ok(out)
}

/// Write the offered list into run inputs. Any caller-supplied value is dropped first.
pub fn insert_agents(inputs: Option<Struct>, agents: &[OfferedAgent]) -> Option<Struct> {
    let mut inputs = inputs;
    if let Some(fields) = inputs.as_mut() {
        fields.fields.remove(AGENTS_FIELD);
    }
    if agents.is_empty() {
        return inputs;
    }
    let json = serde_json::to_string(agents).ok()?;
    let mut merged = inputs.unwrap_or_default();
    merged.fields.insert(
        AGENTS_FIELD.to_string(),
        Value {
            kind: Some(Kind::StringValue(json)),
        },
    );
    Some(merged)
}

/// The agents a run offers, read back from its stored RunSpec.
pub fn run_offered_agents(store: &SqliteWorkflowStore, run_id: &str) -> Vec<OfferedAgent> {
    let Ok((Some(spec_json), _, _)) = store.get_run_spec_context(run_id) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&spec_json) else {
        return Vec::new();
    };
    value
        .get("inputs")
        .and_then(|inputs| inputs.get(AGENTS_FIELD))
        .and_then(|field| field.as_str())
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Approval card and the call
// ---------------------------------------------------------------------------------------------

/// The approval card's message for a `delegate_run` call: the agent, the title and the exact
/// message (PA-R202). The agent's label comes only from the run's offered list (agents the
/// person may use), so a hidden agent's name never shows; otherwise the URN as asked.
pub fn approval_message(args: &serde_json::Value, offered: &[OfferedAgent]) -> String {
    let text = |key: &str| {
        args.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let urn = text("agentUrn");
    let agent = match offered.iter().find(|a| a.urn == urn) {
        Some(a) => format!("{} ({urn})", a.label),
        None => urn.clone(),
    };
    let mut out = format!(
        "Hand a job to another agent, which runs as you in its own Space.\nAgent: {agent}\nTitle: {}\n",
        text("title")
    );
    let thread = text("threadId");
    if !thread.is_empty() {
        out.push_str(&format!("Continue thread: {thread}\n"));
    }
    out.push_str(&format!("Message:\n{}", text("message")));
    out
}

/// `<code>: <advice>`, the typed tool error shape (`grants.rs` `refuse`).
fn refuse(code: &str, advice: impl std::fmt::Display) -> String {
    format!("{code}: {advice}")
}

/// A run, or its place, that could not be read: the call fails closed.
fn unchecked(what: &str) -> String {
    refuse(
        "delegate_unchecked",
        format!("{what} could not be checked, so nothing was started"),
    )
}

/// What the checks resolved, for the child start (PA-3.5). Holds no rows of its own.
#[derive(Debug, Clone)]
pub struct Checked {
    pub owner_user_id: String,
    pub parent_run_id: String,
    pub parent_agent_urn: String,
    pub parent_space_id: String,
    pub parent_thread_id: String,
    pub agent_urn: String,
    pub agent_label: String,
    pub title: String,
    pub message: String,
    /// The earlier child thread `threadId` named (its Space and row), if any.
    pub thread: Option<(crate::spaces::SpaceRow, crate::spaces::ThreadRow)>,
}

/// A string argument: `None` when absent or null, an error when it is another type.
fn string_arg(args: &Struct, key: &str) -> Result<Option<String>, String> {
    match args.fields.get(key).and_then(|v| v.kind.as_ref()) {
        None | Some(Kind::NullValue(_)) => Ok(None),
        Some(Kind::StringValue(text)) => Ok(Some(text.clone())),
        Some(_) => Err(refuse(
            "delegate_invalid",
            format!("{key} must be a string"),
        )),
    }
}

/// The argument shape (PA-R209): `agentUrn` set, `title` 1 to 80 characters with no control
/// characters, `message` 1 to 32 KiB in bytes, `threadId` a string when given.
fn check_shape(args: &Struct) -> Result<(String, String, String, Option<String>), String> {
    let invalid = |advice: &str| refuse("delegate_invalid", advice);
    let agent = string_arg(args, "agentUrn")?.unwrap_or_default();
    if agent.trim().is_empty() {
        return Err(invalid("agentUrn is required"));
    }
    let title = string_arg(args, "title")?.unwrap_or_default();
    let title = title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return Err(invalid(&format!(
            "title must be 1 to {MAX_TITLE_CHARS} characters"
        )));
    }
    if title.chars().any(char::is_control) {
        return Err(invalid("title must not contain control characters"));
    }
    let message = string_arg(args, "message")?.unwrap_or_default();
    if message.trim().is_empty() || message.len() > MAX_MESSAGE_BYTES {
        return Err(invalid(&format!(
            "message must be 1 to {MAX_MESSAGE_BYTES} bytes"
        )));
    }
    let thread = string_arg(args, "threadId")?
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    Ok((agent.trim().to_string(), title.to_string(), message, thread))
}

/// Every refusal of `delegate_run` after Allow, in the approved order: run source, argument
/// shape, self, access, `threadId`, limit (PA-R203 to R209). It only reads: a refusal records no
/// thread, run, delegations row, card or report. Run, owner and place come from the leased run,
/// never from `args`.
pub fn check(store: &SqliteWorkflowStore, run_id: &str, args: &Struct) -> Result<Checked, String> {
    check_with_limit(store, run_id, args, max_per_task())
}

/// [`check`] with the per-task limit given (tests inject it).
pub(crate) fn check_with_limit(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &Struct,
    limit: u32,
) -> Result<Checked, String> {
    let not_from_person = || {
        refuse(
            "delegate_not_from_person",
            "only a run a person started may hand a job to another agent",
        )
    };
    // 1. Run source (PA-R204): a child, a report, a schedule or any trigger; and a shared App's
    // run (owner decision 13, compare `grants.rs` `app_run`).
    if run_id.trim().is_empty() {
        return Err(unchecked("the run"));
    }
    match store.run_source(run_id) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(not_from_person()),
        Err(_) => return Err(unchecked("the run")),
    }
    match store.run_shared_app_id(run_id) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(not_from_person()),
        Err(_) => return Err(unchecked("the run")),
    }
    let owner = store
        .run_owner_user_id(run_id)
        .ok()
        .filter(|o| !o.trim().is_empty())
        .ok_or_else(|| unchecked("the run's owner"))?;
    // The self check needs the asking run's agent and Space. Fail closed: an unreadable or empty
    // spec, agent URN or Space refuses here, before any later check, never skips `delegate_self`.
    let (spec_json, _, agent) = store
        .get_run_spec_context(run_id)
        .map_err(|_| unchecked("the run's agent and Space"))?;
    let parent_agent = agent
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| unchecked("the run's agent"))?;
    let run_spec = spec_json
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .ok_or_else(|| unchecked("the run's Space"))?;
    let parent_space = run_spec.space_id.trim().to_string();
    if parent_space.is_empty() {
        return Err(unchecked("the run's Space"));
    }
    let parent_thread = run_spec.thread_id.trim().to_string();

    // 2. Argument shape (PA-R209).
    let (agent_urn, title, message, thread_id) = check_shape(args)?;

    // 3. Self (PA-R205): the asking run's own agent, or a child that would run in the asking
    // Space. The default Spaces are read, never made.
    let self_refusal = || {
        refuse(
            "delegate_self",
            "an agent cannot hand a job to itself or to its own Space",
        )
    };
    if agent_urn == parent_agent {
        return Err(self_refusal());
    }
    let defaults = store
        .default_space_ids(&owner, &agent_urn)
        .map_err(|_| unchecked("the target's Space"))?;
    if defaults.contains(&parent_space) {
        return Err(self_refusal());
    }

    // 4. Access (PA-R206, PA-R207). A missing URN and a hidden agent answer through the same
    // constructor, so the text is equal by construction.
    //
    // TODO(PA-3.5, W3): the leased run carries no `users:admin` flag, so this reads as a person
    // without it and fails closed (as `grants.rs` does for a run grant). `start_run` re-checks
    // with the real caller copied from the asking run.
    let org_admin = false;
    let missing = || crate::catalog::catalog_no_visible_versions("agents", &agent_urn);
    let record = match store.get_agent_record_admitted(&agent_urn, &owner, org_admin) {
        Ok(record) => record,
        Err(OrchestratorError::NotFound(_)) => return Err(missing().to_string()),
        Err(_) => return Err(unchecked("the agent")),
    };
    let own_draft = record.channel == vam_spec::v1::SkillChannel::Draft as i32
        && crate::owner::resolved_owner(&record.owner_user_id)
            == crate::owner::resolved_owner(&owner);
    match crate::agent_access::agent_access(store, &agent_urn, &owner, org_admin, own_draft) {
        Ok(crate::agent_access::AgentAccess::Usable) => {}
        Ok(denied) => {
            return Err(crate::agent_access::refusal(denied, &agent_urn, missing).to_string())
        }
        Err(_) => return Err(unchecked("the agent")),
    }
    let agent_label = record
        .spec
        .as_ref()
        .map(|s| s.display_name.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| agent_urn.clone());

    // 5. `threadId` (PA-R209, owner decision 5): an earlier child thread of this agent the
    // person owns. Anything else answers with the missing-thread text.
    let thread = match thread_id {
        None => None,
        Some(id) => {
            let found = if crate::spaces::is_thread_id(&id) {
                store
                    .find_child_thread(&owner, &agent_urn, &id)
                    .map_err(|_| unchecked("the thread"))?
            } else {
                None
            };
            let Some(found) = found else {
                return Err(crate::spaces::not_found_thread().to_string());
            };
            if found.0.space_id == parent_space {
                return Err(self_refusal());
            }
            Some(found)
        }
    };

    // 6. Limit (PA-R208): delegations rows of this run, the task (a resume after an approval
    // keeps its run id).
    let made = store
        .count_delegations_for_run(run_id)
        .map_err(|_| unchecked("the delegations of this task"))?;
    if made >= limit {
        return Err(refuse(
            "delegate_limit",
            format!("this task already handed off {made} job(s) (limit {limit})"),
        ));
    }

    Ok(Checked {
        owner_user_id: owner,
        parent_run_id: run_id.to_string(),
        parent_agent_urn: parent_agent,
        parent_space_id: parent_space,
        parent_thread_id: parent_thread,
        agent_urn,
        agent_label,
        title,
        message,
        thread,
    })
}

/// Answer for a `delegate_run` call after the approval. `Err` is the text of a typed tool error.
///
/// W2 (PA-3.4): the checks decide; when they pass, starting the child is not built yet
/// (PA-3.5), so nothing starts and the answer is a typed `delegate_unavailable:`.
pub fn run(store: &SqliteWorkflowStore, run_id: &str, args: &Struct) -> Result<String, String> {
    check(store, run_id, args)?;
    Err(
        "delegate_unavailable: delegate_run passed its checks, but starting the other agent is not built on this node yet; nothing was started"
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::run_start::RunSource;
    use vam_spec::v1::{AgentSpec, ResourceId};

    fn spec(urn: &str, label: &str) -> AgentSpec {
        AgentSpec {
            resource_id: Some(ResourceId {
                urn: urn.to_string(),
            }),
            display_name: label.to_string(),
            description: "delegation test".to_string(),
            role: "assistant".to_string(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".to_string()),
            ),
            ..Default::default()
        }
    }

    fn urn(n: usize) -> String {
        format!("urn:vam:agent:local.vam.dev/acme/agent-{n:02}")
    }

    #[test]
    fn agent_list_leaves_out_the_caller_and_stops_at_20() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        for user in ["u1", "owner"] {
            store.create_user(user, user).unwrap();
        }
        let caller = "urn:vam:agent:local.vam.dev/acme/assistant";
        store
            .put_agent_with_owner(&spec(caller, "Assistant"), "owner")
            .unwrap();
        for n in 0..25 {
            store
                .put_agent_with_owner(&spec(&urn(n), &format!("Agent {n}")), "owner")
                .unwrap();
        }
        // A restricted agent u1 may not use: hidden by the PA1 access rule, never offered.
        let hidden = "urn:vam:agent:local.vam.dev/acme/hidden";
        store
            .put_agent_with_owner(&spec(hidden, "Hidden"), "owner")
            .unwrap();
        {
            let c = store.connection.lock().unwrap();
            crate::agent_access::put_policy_on(
                &c,
                hidden,
                crate::agent_access::Visibility::Restricted,
                crate::agent_access::AccessMode::Approval,
                "owner",
            )
            .unwrap();
            // u1 ran agent-03 most recently, agent-07 before it.
            for (run, agent) in [("r1", urn(7)), ("r2", urn(3))] {
                c.execute(
                    "INSERT INTO runs (run_id, state, revision, agent_urn, owner_user_id)
                     VALUES (?1, 'SUCCEEDED', 1, ?2, 'u1')",
                    params![run, agent],
                )
                .unwrap();
            }
        }

        let list = agent_list(&store, "u1", false, caller).unwrap();
        assert_eq!(list.len(), MAX_AGENTS);
        assert!(list.iter().all(|a| a.urn != caller), "caller left out");
        assert!(list.iter().all(|a| a.urn != hidden), "hidden left out");
        assert_eq!(list[0].urn, urn(3), "most recently used first");
        assert_eq!(list[0].label, "Agent 3");
        assert_eq!(list[1].urn, urn(7));

        // The caller's own slot is not counted against the 20.
        let all = agent_list(&store, "owner", false, caller).unwrap();
        assert_eq!(all.len(), MAX_AGENTS);
        assert!(all.iter().all(|a| a.urn != caller));
    }

    #[test]
    fn run_source_of_child_and_report() {
        let parent = "urn:vam:run:local.vam.dev/acme/run-parent";
        let child = "urn:vam:run:local.vam.dev/acme/run-child";
        let delegate = RunSource::Delegate {
            parent_run_id: parent.to_string(),
        };
        let report = RunSource::Report {
            child_run_id: child.to_string(),
        };
        assert_eq!(
            delegate.record().as_deref(),
            Some(&*format!("delegate:{parent}"))
        );
        assert_eq!(
            report.record().as_deref(),
            Some(&*format!("report:{child}"))
        );
        assert!(!delegate.is_trigger() && !report.is_trigger());
        assert_eq!(delegate.surface(), crate::run_facts::SURFACE_SYSTEM);
        assert_eq!(report.surface(), crate::run_facts::SURFACE_SYSTEM);
        // No `broker:vam.delegate` any more: neither reads as a trigger's source.
        for source in [&delegate, &report] {
            assert!(!source.record().unwrap().starts_with("broker:"));
        }
        // Stored inside queued rows: the serde form round-trips.
        for source in [delegate, report] {
            let json = serde_json::to_string(&source).unwrap();
            assert_eq!(serde_json::from_str::<RunSource>(&json).unwrap(), source);
        }
        // Neither notifies `run.finished` (owner decision 12), even after a wait or a failure.
        for source in [format!("delegate:{parent}"), format!("report:{child}")] {
            assert!(!crate::notifications::run_finished_wanted(
                Some(&source),
                "FAILED",
                None,
                true
            ));
        }
    }

    #[test]
    fn limit_reads_the_env_override() {
        let env = |value: Option<&'static str>| {
            move |name: &str| {
                assert_eq!(name, ENV_MAX_PER_TASK);
                value.map(str::to_string)
            }
        };
        assert_eq!(limit_from_env(env(None)), 4);
        assert_eq!(limit_from_env(env(Some("7"))), 7);
        assert_eq!(limit_from_env(env(Some(" 2 "))), 2);
        for bad in ["0", "-3", "four", "", "1.5"] {
            assert_eq!(limit_from_env(env(Some(bad))), 4, "{bad}");
            let (limit, warning) = parse_limit(Some(bad));
            assert_eq!(limit, DEFAULT_MAX_PER_TASK);
            assert!(warning.unwrap().contains(ENV_MAX_PER_TASK), "{bad}");
        }
        assert_eq!(parse_limit(None), (4, None));
        assert_eq!(parse_limit(Some("12")), (12, None));
    }

    #[test]
    fn only_an_exact_allow_or_ask_rule_offers_the_tool() {
        use vam_spec::v1::{AgentPermissions, PermissionDecision, PermissionRule, ToolPermissions};
        let perms = |target: &str, decision: PermissionDecision| AgentPermissions {
            tools: Some(ToolPermissions {
                rules: vec![PermissionRule {
                    target: target.to_string(),
                    decision: decision as i32,
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(offers(Some(&perms(TARGET, PermissionDecision::Allow))));
        assert!(offers(Some(&perms(TARGET, PermissionDecision::Ask))));
        assert!(!offers(Some(&perms(TARGET, PermissionDecision::Deny))));
        assert!(!offers(Some(&perms("tools:*", PermissionDecision::Allow))));
        assert!(!offers(Some(&perms(
            "builtin:run",
            PermissionDecision::Allow
        ))));
        assert!(!offers(None));
        let entry = catalog_entry();
        assert_eq!(
            entry.side_effect,
            vam_spec::v1::SideEffectClass::MutableExternal as i32
        );
        assert!(!crate::effect_path::is_internal_adapter(&entry.entrypoint));
    }

    #[test]
    fn delegations_store_round_trips_and_counts_per_task() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let row = |child: &str, parent: &str, at: i64| DelegationRow {
            child_run_id: child.into(),
            parent_run_id: parent.into(),
            parent_space_id: "sp_1".into(),
            parent_thread_id: "th_1".into(),
            owner_user_id: "u1".into(),
            agent_urn: "urn:vam:agent:local.vam.dev/acme/kid".into(),
            title: "Write the note".into(),
            request_digest: request_digest("hello"),
            state: STATE_RUNNING.into(),
            reason: String::new(),
            reported_at: None,
            created_at: at,
        };
        store.insert_delegation(&row("c2", "p1", 20)).unwrap();
        store.insert_delegation(&row("c1", "p1", 10)).unwrap();
        store.insert_delegation(&row("c3", "p2", 30)).unwrap();
        assert!(store.insert_delegation(&row("c1", "p1", 10)).is_err());
        assert_eq!(store.count_delegations_for_run("p1").unwrap(), 2);
        assert_eq!(store.count_delegations_for_run("none").unwrap(), 0);
        let listed: Vec<_> = store
            .list_delegations_for_thread("th_1")
            .unwrap()
            .into_iter()
            .map(|r| r.child_run_id)
            .collect();
        assert_eq!(listed, ["c1", "c2", "c3"]);
        store
            .set_delegation_state("c1", STATE_NOT_STARTED, "expired")
            .unwrap();
        let got = store.get_delegation("c1").unwrap().unwrap();
        assert_eq!(
            (got.state.as_str(), got.reason.as_str()),
            ("not_started", "expired")
        );
        assert!(got.request_digest.starts_with("sha256:"));
        assert!(store.set_delegation_state("c1", "bogus", "").is_err());
        assert!(store
            .set_delegation_state("missing", STATE_DONE, "")
            .is_err());
    }

    #[test]
    fn approval_message_shows_agent_title_and_exact_message() {
        let args = serde_json::json!({
            "agentUrn": "urn:vam:agent:local.vam.dev/acme/kid",
            "title": "Write the note",
            "message": "Line one.\nLine two, exactly."
        });
        let offered = [OfferedAgent {
            urn: "urn:vam:agent:local.vam.dev/acme/kid".into(),
            label: "Kid".into(),
        }];
        let text = approval_message(&args, &offered);
        assert!(text.contains("Agent: Kid (urn:vam:agent:local.vam.dev/acme/kid)"));
        assert!(text.contains("Title: Write the note"));
        assert!(text.ends_with("Message:\nLine one.\nLine two, exactly."));
        // Not on the offered list: the URN only, no label from the catalog.
        let text = approval_message(&args, &[]);
        assert!(text.contains("Agent: urn:vam:agent:local.vam.dev/acme/kid\n"));
    }

    #[test]
    fn offered_agents_replace_a_caller_value() {
        let mut inputs = Struct::default();
        inputs.fields.insert(
            AGENTS_FIELD.into(),
            Value {
                kind: Some(Kind::StringValue(
                    "[{\"urn\":\"evil\",\"label\":\"x\"}]".into(),
                )),
            },
        );
        assert!(!insert_agents(Some(inputs.clone()), &[])
            .unwrap()
            .fields
            .contains_key(AGENTS_FIELD));
        let agents = [OfferedAgent {
            urn: "urn:a".into(),
            label: "A".into(),
        }];
        let out = insert_agents(Some(inputs), &agents).unwrap();
        let Some(Kind::StringValue(text)) = out.fields[AGENTS_FIELD].kind.clone() else {
            panic!("string field");
        };
        assert_eq!(
            serde_json::from_str::<Vec<OfferedAgent>>(&text).unwrap(),
            agents
        );
    }

    // -----------------------------------------------------------------------------------------
    // The checks after Allow (PA-R203 to PA-R209)
    // -----------------------------------------------------------------------------------------

    const ASSISTANT: &str = "urn:vam:agent:local.vam.dev/acme/assistant";
    const KID: &str = "urn:vam:agent:local.vam.dev/acme/kid";
    const OTHER: &str = "urn:vam:agent:local.vam.dev/acme/other";
    const HIDDEN: &str = "urn:vam:agent:local.vam.dev/acme/hidden";
    const VISIBLE: &str = "urn:vam:agent:local.vam.dev/acme/visible";
    const MISSING: &str = "urn:vam:agent:local.vam.dev/acme/no-such-agent";

    fn world() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        for user in ["u1", "u2", "owner"] {
            store.create_user(user, user).unwrap();
        }
        for (urn, label) in [
            (ASSISTANT, "Assistant"),
            (KID, "Kid"),
            (OTHER, "Other"),
            (HIDDEN, "Hidden"),
            (VISIBLE, "Visible"),
        ] {
            store
                .put_agent_with_owner(&spec(urn, label), "owner")
                .unwrap();
        }
        let c = store.connection.lock().unwrap();
        for (urn, visibility) in [
            (HIDDEN, crate::agent_access::Visibility::Restricted),
            (VISIBLE, crate::agent_access::Visibility::Org),
        ] {
            crate::agent_access::put_policy_on(
                &c,
                urn,
                visibility,
                crate::agent_access::AccessMode::Approval,
                "owner",
            )
            .unwrap();
        }
        drop(c);
        store
    }

    /// A run of `ASSISTANT` for `u1` in `space_id`, with `runs.source` as given.
    fn add_run(store: &SqliteWorkflowStore, run_id: &str, source: Option<&str>, space_id: &str) {
        let run_spec = vam_spec::v1::RunSpec {
            space_id: space_id.to_string(),
            thread_id: "th_asking".to_string(),
            ..Default::default()
        };
        let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &run_spec).unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, state, revision, spec_json, agent_urn, owner_user_id, \
                 source) VALUES (?1, 'RUNNING', 1, ?2, ?3, 'u1', ?4)",
                params![run_id, json, ASSISTANT, source],
            )
            .unwrap();
    }

    fn assistant_space(store: &SqliteWorkflowStore) -> String {
        store
            .default_space(
                "u1",
                Some(ASSISTANT),
                crate::spaces::DefaultKind::Released,
                "A",
            )
            .unwrap()
            .space_id
    }

    fn person_run(store: &SqliteWorkflowStore) -> String {
        let space = assistant_space(store);
        add_run(store, "run-person", None, &space);
        "run-person".to_string()
    }

    fn args(pairs: &[(&str, &str)]) -> Struct {
        let mut out = Struct::default();
        for (key, value) in pairs {
            out.fields.insert(
                (*key).to_string(),
                Value {
                    kind: Some(Kind::StringValue((*value).to_string())),
                },
            );
        }
        out
    }

    fn good(agent: &str) -> Struct {
        args(&[
            ("agentUrn", agent),
            ("title", "Write the note"),
            ("message", "Please."),
        ])
    }

    /// Spaces, threads, runs and delegations rows: a refusal changes none of them.
    fn row_counts(store: &SqliteWorkflowStore) -> [i64; 4] {
        let c = store.connection.lock().unwrap();
        ["spaces", "threads", "runs", "delegations"].map(|t| {
            c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap()
        })
    }

    fn refused(store: &SqliteWorkflowStore, run: &str, a: &Struct, limit: u32) -> String {
        let before = row_counts(store);
        let err = check_with_limit(store, run, a, limit).unwrap_err();
        assert_eq!(row_counts(store), before, "a refusal wrote rows: {err}");
        err
    }

    fn delegation(child: &str, parent_run: &str) -> DelegationRow {
        DelegationRow {
            child_run_id: child.into(),
            parent_run_id: parent_run.into(),
            parent_space_id: "sp_1".into(),
            parent_thread_id: "th_1".into(),
            owner_user_id: "u1".into(),
            agent_urn: KID.into(),
            title: "t".into(),
            request_digest: request_digest("m"),
            state: STATE_RUNNING.into(),
            reason: String::new(),
            reported_at: None,
            created_at: 1,
        }
    }

    #[test]
    fn refused_in_schedule_and_report_runs() {
        let store = world();
        let space = assistant_space(&store);
        let person = person_run(&store);
        for (n, source) in [
            "broker:vam.schedule",
            "broker:vam.other",
            "delegate:urn:vam:run:local.vam.dev/acme/parent",
            "report:urn:vam:run:local.vam.dev/acme/child",
        ]
        .into_iter()
        .enumerate()
        {
            add_run(&store, &format!("run-{n}"), Some(source), &space);
        }
        // A shared App's run (owner decision 13).
        let app = store
            .create_shared_app_once("u1", "key", "App", ASSISTANT, "1.0.0")
            .unwrap();
        add_run(&store, "run-app", None, &space);
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET app_id = ?1 WHERE run_id = 'run-app'",
                [&app.app_id],
            )
            .unwrap();
        let mut runs: Vec<String> = (0..4).map(|n| format!("run-{n}")).collect();
        runs.push("run-app".to_string());
        for run in &runs {
            let err = refused(&store, run, &good(KID), 4);
            assert!(err.starts_with("delegate_not_from_person:"), "{run}: {err}");
            // The source is the first check: bad arguments and the run's own agent do not
            // change the answer.
            let err = refused(&store, run, &good(ASSISTANT), 4);
            assert!(err.starts_with("delegate_not_from_person:"), "{run}: {err}");
            let err = refused(&store, run, &args(&[]), 4);
            assert!(err.starts_with("delegate_not_from_person:"), "{run}: {err}");
        }
        // An unknown run fails closed; a person's run (source NULL) passes the source check.
        assert!(refused(&store, "no-run", &good(KID), 4).starts_with("delegate_unchecked:"));
        let ok = check_with_limit(&store, &person, &good(KID), 4).unwrap();
        assert_eq!(
            (ok.agent_urn.as_str(), ok.agent_label.as_str()),
            (KID, "Kid")
        );
        assert_eq!(ok.owner_user_id, "u1");
        // After the checks the tool still starts nothing (W3 builds the start).
        let stub = run(&store, &person, &good(KID)).unwrap_err();
        assert!(stub.starts_with("delegate_unavailable:"), "{stub}");
    }

    #[test]
    fn arguments_are_checked() {
        let store = world();
        let person = person_run(&store);
        let with = |extra: &[(&str, &str)]| {
            let mut pairs = vec![("agentUrn", KID), ("title", "T"), ("message", "M")];
            for (k, v) in extra {
                pairs.retain(|(key, _)| key != k);
                pairs.push((k, v));
            }
            args(&pairs)
        };
        let invalid = |a: &Struct| {
            let err = refused(&store, &person, a, 4);
            assert!(err.starts_with("delegate_invalid:"), "{err}");
            err
        };
        // title: 1 to 80 characters, no control characters.
        invalid(&with(&[("title", "")]));
        invalid(&with(&[("title", "   ")]));
        invalid(&with(&[("title", &"x".repeat(81))]));
        invalid(&with(&[("title", &"é".repeat(81))]));
        invalid(&with(&[("title", "a\nb")]));
        check_with_limit(&store, &person, &with(&[("title", &"x".repeat(80))]), 4).unwrap();
        check_with_limit(&store, &person, &with(&[("title", &"é".repeat(80))]), 4).unwrap();
        // message: 1 byte to 32 KiB, counted in bytes.
        invalid(&with(&[("message", "")]));
        invalid(&with(&[("message", " \n ")]));
        invalid(&with(&[("message", &"x".repeat(MAX_MESSAGE_BYTES + 1))]));
        // 10923 three-byte characters are 32769 bytes but only 10923 characters.
        invalid(&with(&[("message", &"€".repeat(10_923))]));
        check_with_limit(
            &store,
            &person,
            &with(&[("message", &"x".repeat(MAX_MESSAGE_BYTES))]),
            4,
        )
        .unwrap();
        check_with_limit(
            &store,
            &person,
            &with(&[("message", &"€".repeat(10_922))]),
            4,
        )
        .unwrap();
        // Missing and mistyped arguments.
        invalid(&args(&[("title", "T"), ("message", "M")]));
        invalid(&with(&[("agentUrn", "  ")]));
        let mut number = with(&[]);
        number.fields.insert(
            "title".into(),
            Value {
                kind: Some(Kind::NumberValue(3.0)),
            },
        );
        invalid(&number);
        let mut thread_number = with(&[]);
        thread_number.fields.insert(
            "threadId".into(),
            Value {
                kind: Some(Kind::BoolValue(true)),
            },
        );
        invalid(&thread_number);

        // threadId: only an earlier child thread of this agent the person owns.
        let child_thread = |owner: &str, agent: &str, origin: &str| {
            let space = store
                .default_space(
                    owner,
                    Some(agent),
                    crate::spaces::DefaultKind::Released,
                    "S",
                )
                .unwrap();
            let thread = store
                .create_thread(owner, &space.space_id, "t", "run")
                .unwrap();
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE threads SET origin_kind = ?2 WHERE thread_id = ?1",
                    params![thread.thread_id, origin],
                )
                .unwrap();
            thread.thread_id
        };
        let mine = child_thread("u1", KID, "sub_agent");
        let foreign = child_thread("u2", KID, "sub_agent");
        let others = child_thread("u1", OTHER, "sub_agent");
        let plain = {
            // A person's own thread in another Space of the same agent is not a child thread.
            let space = store
                .default_space("u1", Some(KID), crate::spaces::DefaultKind::Draft, "D")
                .unwrap();
            store
                .create_thread("u1", &space.space_id, "t", "run")
                .unwrap()
                .thread_id
        };
        let missing_text = crate::spaces::not_found_thread().to_string();
        for bad in [
            &foreign,
            &others,
            &plain,
            "th_00000000000000000000000000",
            "nonsense",
        ] {
            let err = refused(&store, &person, &with(&[("threadId", bad)]), 4);
            assert_eq!(err, missing_text, "{bad}");
        }
        let ok = check_with_limit(&store, &person, &with(&[("threadId", &mine)]), 4).unwrap();
        let (space, thread) = ok.thread.unwrap();
        assert_eq!(thread.thread_id, mine);
        assert_eq!(space.agent_urn.as_deref(), Some(KID));
        // An empty threadId is no threadId.
        assert!(
            check_with_limit(&store, &person, &with(&[("threadId", "")]), 4)
                .unwrap()
                .thread
                .is_none()
        );
    }

    #[test]
    fn delegating_to_oneself_or_to_the_asking_space_is_refused() {
        let store = world();
        let person = person_run(&store);
        let err = refused(&store, &person, &good(ASSISTANT), 4);
        assert!(err.starts_with("delegate_self:"), "{err}");
        // A run of the assistant that sits in the kid's own default Space: the child would run
        // in the asking Space.
        let kid_space = store
            .default_space("u1", Some(KID), crate::spaces::DefaultKind::Released, "K")
            .unwrap()
            .space_id;
        add_run(&store, "run-in-kid-space", None, &kid_space);
        let err = refused(&store, "run-in-kid-space", &good(KID), 4);
        assert!(err.starts_with("delegate_self:"), "{err}");
        // The same through a named child thread of a Space that is not a default Space.
        let thread = store
            .create_thread("u1", &kid_space, "child", "run")
            .unwrap();
        {
            let c = store.connection.lock().unwrap();
            c.execute(
                "UPDATE threads SET origin_kind = 'sub_agent' WHERE thread_id = ?1",
                [&thread.thread_id],
            )
            .unwrap();
            c.execute(
                "UPDATE spaces SET is_default = 0, default_key = NULL WHERE space_id = ?1",
                [&kid_space],
            )
            .unwrap();
        }
        let named = args(&[
            ("agentUrn", KID),
            ("title", "T"),
            ("message", "M"),
            ("threadId", &thread.thread_id),
        ]);
        let err = refused(&store, "run-in-kid-space", &named, 4);
        assert!(err.starts_with("delegate_self:"), "{err}");
        // From the assistant's own Space the same thread is a fine target.
        check_with_limit(&store, &person, &named, 4).unwrap();
    }

    #[test]
    fn hidden_agent_answers_exactly_like_a_missing_one() {
        let store = world();
        let person = person_run(&store);
        let hidden = refused(&store, &person, &good(HIDDEN), 4);
        let missing = refused(&store, &person, &good(MISSING), 4);
        assert!(
            hidden.contains("has no versions visible to this caller"),
            "{hidden}"
        );
        // Equal once the URN is put back: one constructor for both.
        assert_eq!(
            hidden.replace(HIDDEN, "<urn>"),
            missing.replace(MISSING, "<urn>")
        );
        assert_eq!(
            hidden,
            crate::catalog::catalog_no_visible_versions("agents", HIDDEN).to_string()
        );
        // Visible but not usable is the access-required refusal, naming the URN.
        let visible = refused(&store, &person, &good(VISIBLE), 4);
        assert_eq!(
            visible,
            format!("agent_access_required: request access to '{VISIBLE}'")
        );
        // An approved row makes it usable.
        {
            let c = store.connection.lock().unwrap();
            c.execute(
                "INSERT INTO agent_access (request_id, urn, user_id, state, message, \
                 requested_at) VALUES ('rq', ?1, 'u1', 'approved', '', 1)",
                [VISIBLE],
            )
            .unwrap();
        }
        check_with_limit(&store, &person, &good(VISIBLE), 4).unwrap();
    }

    #[test]
    fn limit_counts_the_asking_run_only() {
        let store = world();
        let person = person_run(&store);
        let space = assistant_space(&store);
        add_run(&store, "run-other", None, &space);
        store
            .insert_delegation(&delegation("c1", "run-other"))
            .unwrap();
        store.insert_delegation(&delegation("c2", &person)).unwrap();
        check_with_limit(&store, &person, &good(KID), 2).unwrap();
        let err = refused(&store, &person, &good(KID), 1);
        assert!(err.starts_with("delegate_limit:"), "{err}");
        store.insert_delegation(&delegation("c3", &person)).unwrap();
        let err = refused(&store, &person, &good(KID), 2);
        assert!(err.starts_with("delegate_limit:"), "{err}");
        check_with_limit(&store, "run-other", &good(KID), 2).unwrap();
    }

    #[test]
    fn an_unreadable_asking_run_refuses_unchecked_before_the_self_check() {
        let store = world();
        let person = person_run(&store);
        let space = assistant_space(&store);
        // Delegating to itself would be `delegate_self` if the run could be read; none of these
        // may skip that check or fall through to a later one (here even a bad shape).
        let to_self = good(ASSISTANT);
        let bad_shape = args(&[("agentUrn", KID), ("title", ""), ("message", "M")]);
        let set = |run: &str, column: &str, value: Option<&str>| {
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    &format!("UPDATE runs SET {column} = ?1 WHERE run_id = ?2"),
                    params![value, run],
                )
                .unwrap();
        };
        let empty_space = vam_spec::encoding::proto_to_json(
            "vam.v1.RunSpec",
            &vam_spec::v1::RunSpec {
                thread_id: "th_asking".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let cases: [(&str, Option<&str>); 6] = [
            ("agent_urn", None),
            ("agent_urn", Some("  ")),
            ("spec_json", None),
            ("spec_json", Some("not json")),
            ("spec_json", Some("{}")),
            ("spec_json", Some(&empty_space)),
        ];
        for (n, (column, value)) in cases.into_iter().enumerate() {
            let run = format!("run-broken-{n}");
            add_run(&store, &run, None, &space);
            set(&run, column, value);
            for a in [&to_self, &bad_shape] {
                let err = refused(&store, &run, a, 4);
                assert!(
                    err.starts_with("delegate_unchecked:"),
                    "{column}={value:?}: {err}"
                );
            }
        }
        // A run that does not exist is unchecked too, and the good run still reaches the check.
        let err = refused(&store, "run-absent", &to_self, 4);
        assert!(err.starts_with("delegate_unchecked:"), "{err}");
        assert!(refused(&store, &person, &to_self, 4).starts_with("delegate_self:"));
    }

    #[test]
    fn checks_run_in_the_approved_order() {
        let store = world();
        let person = person_run(&store);
        let space = assistant_space(&store);
        add_run(&store, "run-schedule", Some("broker:vam.schedule"), &space);
        store.insert_delegation(&delegation("c1", &person)).unwrap();
        let code = |run: &str, a: &Struct| {
            refused(&store, run, a, 1)
                .split(':')
                .next()
                .unwrap()
                .to_string()
        };
        let bad_title = |agent: &str, thread: &str| {
            args(&[
                ("agentUrn", agent),
                ("title", ""),
                ("message", "M"),
                ("threadId", thread),
            ])
        };
        let bad_thread = |agent: &str| {
            args(&[
                ("agentUrn", agent),
                ("title", "T"),
                ("message", "M"),
                ("threadId", "nope"),
            ])
        };
        // source, then shape, then self, then access, then threadId, then limit.
        assert_eq!(
            code("run-schedule", &bad_title(ASSISTANT, "nope")),
            "delegate_not_from_person"
        );
        assert_eq!(
            code(&person, &bad_title(ASSISTANT, "nope")),
            "delegate_invalid"
        );
        assert_eq!(code(&person, &bad_thread(ASSISTANT)), "delegate_self");
        assert!(refused(&store, &person, &bad_thread(HIDDEN), 1).contains("no versions visible"));
        assert!(refused(&store, &person, &bad_thread(MISSING), 1).contains("no versions visible"));
        assert_eq!(code(&person, &bad_thread(VISIBLE)), "agent_access_required");
        assert_eq!(
            refused(&store, &person, &bad_thread(KID), 1),
            crate::spaces::not_found_thread().to_string()
        );
        assert_eq!(code(&person, &good(KID)), "delegate_limit");
    }
}
