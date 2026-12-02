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

/// Answer for a `delegate_run` call after the approval. `Err` is the text of a typed tool error.
///
/// W1 stub (PA-3.3): the tool is offered and asked for, but nothing starts. Replaced in W2
/// (PA-3.4) by the checks and in W3 (PA-3.5) by the child start.
pub fn run(
    _store: &SqliteWorkflowStore,
    _run_id: &str,
    _args: &prost_types::Struct,
) -> Result<String, String> {
    Err(
        "delegate_unavailable: delegate_run is not available on this node yet; nothing was \
         started"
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
}
