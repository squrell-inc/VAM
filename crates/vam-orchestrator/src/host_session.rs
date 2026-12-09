//! The host session of a stored-call refresh (SR-6b.3; SR-R26, SR-R39; 6a spike, GO).
//!
//! A stored-call refresh asks the agent's current policy whether it may make one read host tool
//! call with no ask, and it has no machine to ask in. [`decide`] writes, for one refresh, the
//! rows a session start writes before a VM boots, from store rows only, sends one host-started
//! `ToolIntentRequest` through [`SessionSecurityContext::handle_tool_intent_request`] with the
//! pinning person as the caller, and deletes every row it wrote. The spike's four session
//! assumptions are handled here:
//!
//! 1. `sessions.vm_id` is `NOT NULL UNIQUE`: the row holds the placeholder `host:<session id>`,
//!    which is also the marker [`is_host_session`] reads.
//! 2. A session row looks like a boot request: the row is written `TERMINATED` from the start
//!    (the policy path reads no `observed_state`), writes no `session.created` event, and the
//!    session lists skip `host:` rows (`session.rs`), so reconcile, resume, the process-mode
//!    sweep, the vamd boot scan and the session routes never see one. Guest paths refuse a host
//!    session outright (`brokers.rs`): it has no VM and no guest may ever speak for it.
//! 3. Policy is keyed by a run bound to the session: a run row pins the agent at its current
//!    version, owned by the pinning person, with source `pin_stored_call:<pinId>` (2b's cap counts
//!    only `card_refresh:` runs). It is deleted with the session, so it never shows in the runs
//!    list and there is nothing to resume after a restart (SR-R29); [`purge_leftovers`] drops
//!    the rows a crash left half way.
//! 4. The MCP plan is written as skill files: they go to a scratch folder nobody mounts, removed
//!    when the decision is made.
//!
//! An `ask` can never raise an approval here: the request's lease names the run but no step, so
//! the policy's suspend has no attempt to park on and answers a denial instead. Anything but
//! AUTHORIZED is "not allowed with no ask".

use rusqlite::{params, Connection};
use vam_spec::v1::tool_intent_response::Disposition;
use vam_spec::v1::{ExecutionLease, ResourceId, ResourceRef, RunSpec, ToolIntentRequest, Version};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// `vm_id` prefix of a host session: no VM exists for it, now or later.
pub const VM_PREFIX: &str = "host:";
/// `runs.source` prefix of the run a host session is bound to.
pub const RUN_SOURCE_PREFIX: &str = "pin_stored_call:";
const SESSION_PREFIX: &str = "hs_";
const RUN_PREFIX: &str = "urn:vam:run:local.vam.dev/acme/hs-";

/// The SQL test that a `sessions` row (column `vm_id`) is not a host session.
pub const NOT_HOST_SQL: &str = "vm_id NOT LIKE 'host:%'";

/// The one host tool call a refresh would make.
#[derive(Debug, Clone)]
pub struct HostCallCheck<'a> {
    pub pin_id: &'a str,
    /// The pinning person: the session's and the run's owner, the policy's caller.
    pub owner: &'a str,
    pub agent_urn: &'a str,
    /// The agent's version the run pins (its current visible version).
    pub agent_version: Option<Version>,
    pub connection_id: Option<&'a str>,
    pub broker_id: Option<&'a str>,
    /// The vendor tool name (MCP tool or broker export).
    pub tool: &'a str,
    pub args: Option<prost_types::Struct>,
}

/// Whether a session id is a host session's (its `vm_id` carries the marker). A store error
/// reads as a host session, so a guest path that asks fails closed.
pub fn is_host_session(store: &SqliteWorkflowStore, session_id: &str) -> bool {
    let Ok(conn) = store.connection.lock() else {
        return true;
    };
    match conn.query_row(
        "SELECT vm_id FROM sessions WHERE session_id = ?1",
        params![session_id],
        |r| r.get::<_, String>(0),
    ) {
        Ok(vm) => vm.starts_with(VM_PREFIX),
        Err(rusqlite::Error::QueryReturnedNoRows) => false,
        Err(_) => true,
    }
}

/// `Ok(true)` when the agent's current policy allows the call with no ask. `Ok(false)` when it
/// denies or would ask, or when the policy cannot be built (fail closed). The rows written for
/// the decision are gone when this returns, whatever the answer.
pub fn decide(
    store: &SqliteWorkflowStore,
    check: &HostCallCheck<'_>,
) -> Result<bool, OrchestratorError> {
    let session_id = crate::spaces::mint_id(SESSION_PREFIX);
    let run_id = format!(
        "{RUN_PREFIX}{}",
        session_id.trim_start_matches(SESSION_PREFIX)
    );
    let scratch = tempfile::Builder::new()
        .prefix("vam-host-session-")
        .tempdir()
        .map_err(|e| OrchestratorError::Core(format!("host session scratch: {e}")))?;
    let outcome = setup_and_decide(store, check, &session_id, &run_id, scratch.path());
    let dropped = drop_rows(store, &session_id, &run_id);
    drop(scratch);
    dropped?;
    match outcome {
        Ok(allowed) => Ok(allowed),
        Err(why) => {
            tracing::warn!(
                pin = check.pin_id,
                "stored call: host session check failed closed: {why}"
            );
            Ok(false)
        }
    }
}

fn setup_and_decide(
    store: &SqliteWorkflowStore,
    check: &HostCallCheck<'_>,
    session_id: &str,
    run_id: &str,
    scratch: &std::path::Path,
) -> Result<bool, String> {
    create_session_row(store, session_id, check.owner).map_err(|e| e.to_string())?;
    bind_run(store, check, session_id, run_id).map_err(|e| e.to_string())?;
    crate::outside_action_confirm::seed_targets(store, session_id, &scratch.join("skills"))?;
    let ctx = crate::outside_action_confirm::security_context(store, session_id)?;
    let adapter = match (check.connection_id, check.broker_id) {
        (Some(conn), _) => vam_spec::validation::mcp_adapter_id(conn, check.tool),
        (None, Some(broker)) => vam_spec::validation::hosted_adapter_id(broker, check.tool),
        (None, None) => return Ok(false),
    };
    let Some(entry) = store
        .get_tool_catalog(session_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|e| e.command == "host" && e.entrypoint == adapter)
    else {
        // Not in the agent's catalog any more (the connection or export left the plan).
        return Ok(false);
    };
    let request = ToolIntentRequest {
        lease: Some(lease(run_id)),
        tool_name: entry.tool_name.clone(),
        arguments: check.args.clone(),
        arguments_digest: None,
        script_digest: (!entry.digest.is_empty()).then(|| vam_spec::v1::Digest {
            algorithm: 1,
            hex_hash: entry.digest.clone(),
        }),
        call_id: String::new(),
    };
    let response = ctx.handle_tool_intent_request(store, request);
    Ok(response.disposition == Disposition::Authorized as i32)
}

/// A lease that names the run (decision rows and events are keyed by it) and no step or attempt:
/// with no attempt key the policy cannot park an `ask` on an approval (`lease_attempt_key`).
fn lease(run_id: &str) -> ExecutionLease {
    ExecutionLease {
        run_id: Some(ResourceId {
            urn: run_id.to_string(),
        }),
        lifecycle_generation: 1,
        ..Default::default()
    }
}

fn create_session_row(
    store: &SqliteWorkflowStore,
    session_id: &str,
    owner: &str,
) -> Result<(), OrchestratorError> {
    let conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let now = crate::catalog::unix_timestamp();
    conn.execute(
        "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id, workspace_id,
            storage_profile_id, lifecycle_generation, created_at, updated_at, owner_user_id)
         VALUES (?1, 'TERMINATED', 'TERMINATED', ?2, '', 'default', 1, ?3, ?3, ?4)",
        params![
            session_id,
            format!("{VM_PREFIX}{session_id}"),
            now,
            crate::owner::resolved_owner(owner)
        ],
    )?;
    Ok(())
}

fn bind_run(
    store: &SqliteWorkflowStore,
    check: &HostCallCheck<'_>,
    session_id: &str,
    run_id: &str,
) -> Result<(), OrchestratorError> {
    let spec = RunSpec {
        run_id: Some(ResourceId {
            urn: run_id.to_string(),
        }),
        agent_ref: Some(ResourceRef {
            resource_id: Some(ResourceId {
                urn: check.agent_urn.to_string(),
            }),
            version: check.agent_version.clone(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec)
        .map_err(|e| OrchestratorError::Core(e.to_string()))?;
    let owner = crate::owner::resolved_owner(check.owner);
    store.persist_run_spec_with_origin(
        run_id,
        &json,
        Some(session_id),
        check.agent_urn,
        None,
        &format!("User::\"{owner}\""),
        owner,
        Some(&format!("{RUN_SOURCE_PREFIX}{}", check.pin_id)),
        None,
    )
}

/// Every row keyed by the host session or its run, in every table that has a `session_id` or a
/// `run_id` column, then the run and the session rows themselves. Both ids are fresh and only
/// this refresh ever used them.
fn drop_rows(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
) -> Result<(), OrchestratorError> {
    let conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    drop_rows_on(&conn, &[session_id.to_string()], &[run_id.to_string()])
}

fn drop_rows_on(
    conn: &Connection,
    sessions: &[String],
    runs: &[String],
) -> Result<(), OrchestratorError> {
    if sessions.is_empty() && runs.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    let tables: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             AND name NOT IN ('runs', 'sessions')",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for table in &tables {
        let cols: Vec<String> = {
            let mut stmt = tx.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<Result<_, _>>()?
        };
        if cols.iter().any(|c| c == "session_id") {
            for s in sessions {
                tx.execute(
                    &format!("DELETE FROM \"{table}\" WHERE session_id = ?1"),
                    params![s],
                )?;
            }
        }
        if cols.iter().any(|c| c == "run_id") {
            for r in runs {
                tx.execute(
                    &format!("DELETE FROM \"{table}\" WHERE run_id = ?1"),
                    params![r],
                )?;
            }
        }
    }
    for r in runs {
        tx.execute("DELETE FROM runs WHERE run_id = ?1", params![r])?;
    }
    for s in sessions {
        tx.execute(
            "DELETE FROM sessions WHERE session_id = ?1 AND vm_id LIKE 'host:%'",
            params![s],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// At vamd start: drops the rows of host sessions a stop left half way (SR-R29: nothing to
/// resume; the next trigger tries again). Returns how many sessions and runs went.
pub fn purge_leftovers(store: &SqliteWorkflowStore) -> Result<usize, OrchestratorError> {
    let conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let sessions: Vec<String> = {
        let mut stmt = conn.prepare("SELECT session_id FROM sessions WHERE vm_id LIKE 'host:%'")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    let runs: Vec<String> = {
        let mut stmt = conn.prepare("SELECT run_id FROM runs WHERE source LIKE ?1")?;
        let rows = stmt.query_map(params![format!("{RUN_SOURCE_PREFIX}%")], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    let n = sessions.len() + runs.len();
    drop_rows_on(&conn, &sessions, &runs)?;
    Ok(n)
}

#[cfg(test)]
pub(crate) mod tests;
