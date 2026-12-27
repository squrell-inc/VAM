//! Erasing a deleted Space's memory, host side (ME-R114, ME-R115).
//!
//! The transaction that removes a Space's rows also writes one row to `memory_erasures`. A task of
//! the daemon calls the memory service's host-only `erase` for each row, at once, at start and
//! every minute, and deletes the row when the service answers `Erased`. So a delete never waits
//! for the service, and one that is stopped, older or not there yet loses nothing. With no approved
//! service the rows wait and nothing is dialed.

use std::time::Duration;

use prost_types::value::Kind;
use prost_types::Struct;
use rusqlite::{params, Connection};

use crate::memory_tool::MEMORY_BROKER;
use crate::workflow::SqliteWorkflowStore;
use crate::OrchestratorError;

/// The service's host-only export; never in a model's catalog (ME-R115).
pub const ERASE_TOOL: &str = "erase";
/// Dial plus call. The service rewrites its file before it answers.
const ERASE_TIMEOUT_SECS: u64 = 30;
/// How long until the rows that are left are tried again.
const RETRY_EVERY: Duration = Duration::from_secs(60);
/// The manifest asks for a person and an agent. An erase has neither, so the stamp carries this
/// for both, and the service reads only the Space.
const HOST_IDENTITY: &str = "urn:vam:host:erase";
/// What the service answers when the facts are gone: `Erased <n>`.
const ERASED_PREFIX: &str = "Erased ";
/// Why a row stays when the service answered something else.
const NOT_ERASED: &str = "not erased";

static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// A Space whose facts are still to be erased.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Erasure {
    space_id: String,
    /// When its rows went, in Unix milliseconds.
    created_at: i64,
    /// Whether the Space is there again or still, with its apps.
    in_use: bool,
}

impl Erasure {
    /// Facts saved later stay. A Space that is gone has no later facts, only a save that was still
    /// on its way when the rows went.
    fn before(&self) -> i64 {
        match self.in_use {
            true => self.created_at,
            false => self.created_at.max(crate::data_sets::now_ms()),
        }
    }
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_erasures (
            space_id TEXT PRIMARY KEY NOT NULL,
            created_at INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

/// Write the Space down, in the transaction that removes its rows. The caller calls [`wake`] once
/// that is committed.
pub(crate) fn note(tx: &Connection, space_id: &str) -> Result<(), OrchestratorError> {
    tx.execute(
        "INSERT INTO memory_erasures (space_id, created_at) VALUES (?1, ?2)
         ON CONFLICT(space_id) DO UPDATE SET created_at = excluded.created_at",
        params![space_id, crate::data_sets::now_ms()],
    )?;
    Ok(())
}

/// Let the task look now.
pub(crate) fn wake() {
    WAKE.notify_one();
}

/// The daemon's task: never ends.
pub async fn run(store: std::sync::Arc<SqliteWorkflowStore>) {
    let mut left_before = 0;
    loop {
        let left = erase_all(&store).await;
        // Once for each change, not every minute.
        if left != left_before && left > 0 {
            tracing::warn!(
                left,
                "the memory service has not erased every deleted Space yet"
            );
        }
        left_before = left;
        tokio::select! {
            () = WAKE.notified() => {}
            () = tokio::time::sleep(RETRY_EVERY) => {}
        }
    }
}

/// One call for each row. Returns how many rows an approved service left undone.
async fn erase_all(store: &SqliteWorkflowStore) -> usize {
    let Ok(rows) = store.memory_erasures() else {
        tracing::warn!("the Spaces to erase from memory could not be read");
        return 0;
    };
    let mut left = 0;
    for (i, row) in rows.iter().enumerate() {
        // Looked up each time: an operator can disable the service between two calls.
        let approved =
            crate::hsp_registry::HspRegistry::new(store).require_enabled_approval(MEMORY_BROKER);
        let endpoint = store.get_hsp_broker_endpoint(MEMORY_BROKER).ok().flatten();
        let (Ok(_), Some(endpoint)) = (approved, endpoint) else {
            return left;
        };
        match erase_one(store, endpoint, row).await {
            Ok(answer) => match store.finish_memory_erasure(row) {
                Ok(()) => {
                    tracing::info!(space_id = %row.space_id, erased = %answer, "memory of a deleted Space erased")
                }
                Err(_) => left += 1,
            },
            Err(why) => {
                tracing::debug!(space_id = %row.space_id, why, "memory erase will be tried again");
                if why != NOT_ERASED {
                    // It does not answer, so the others would only wait for it too.
                    return left + rows.len() - i;
                }
                left += 1;
            }
        }
    }
    left
}

/// Call `erase` for one Space. `Ok` with the number it erased, or a fixed word: what the service
/// says is not logged.
async fn erase_one(
    store: &SqliteWorkflowStore,
    endpoint: crate::hsp::HspEndpoint,
    row: &Erasure,
) -> Result<u64, &'static str> {
    let limit = Duration::from_secs(ERASE_TIMEOUT_SECS);
    let call = async {
        let mut client = crate::hsp::HspClient::connect_with_timeout(endpoint, limit).await?;
        crate::hsp_registry::HspRegistry::new(store)
            .invoke_admitted(MEMORY_BROKER, &mut client, erase_request(row))
            .await
    };
    match tokio::time::timeout(limit, call).await {
        Ok(Ok(response)) => erased(&response).ok_or(NOT_ERASED),
        Ok(Err(_)) => Err("no answer"),
        Err(_) => Err("too slow"),
    }
}

fn erase_request(row: &Erasure) -> vam_spec::v1::InvokeRequest {
    let before = prost_types::Value {
        kind: Some(Kind::NumberValue(row.before() as f64)),
    };
    vam_spec::v1::InvokeRequest {
        tool_name: ERASE_TOOL.to_string(),
        args: Some(Struct {
            fields: [("before".to_string(), before)].into(),
        }),
        context: Some(vam_spec::v1::InvokeContext {
            iteration: 0,
            side_effect: vam_spec::v1::SideEffectClass::MutableLocal as i32,
            timeout_ms: (ERASE_TIMEOUT_SECS * 1000) as i32,
        }),
        trace_context: Some(vam_telemetry::create_trace_context(None, None)),
        caller_context: Some(vam_spec::v1::CallerContext {
            tenant_id: vam_telemetry::current_tenant_id().as_str().to_string(),
            user_id: HOST_IDENTITY.to_string(),
            agent_urn: HOST_IDENTITY.to_string(),
            space_id: row.space_id.clone(),
            ..Default::default()
        }),
        idempotency_key: format!("erase:{}:{}", row.space_id, row.created_at),
        ..Default::default()
    }
}

fn erased(response: &vam_spec::v1::InvokeResponse) -> Option<u64> {
    let result = response.result.as_ref().filter(|r| r.error.is_none())?;
    let Kind::StringValue(text) = result
        .output
        .as_ref()?
        .fields
        .get("result")?
        .kind
        .as_ref()?
    else {
        return None;
    };
    text.strip_prefix(ERASED_PREFIX)?.parse().ok()
}

impl SqliteWorkflowStore {
    /// The oldest first.
    fn memory_erasures(&self) -> Result<Vec<Erasure>, OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut stmt = conn.prepare(
            "SELECT space_id, created_at,
                    EXISTS (SELECT 1 FROM spaces s WHERE s.space_id = e.space_id)
             FROM memory_erasures e ORDER BY created_at, space_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Erasure {
                space_id: r.get(0)?,
                created_at: r.get(1)?,
                in_use: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The Space may have been emptied again meanwhile: then its row has a later time and stays.
    fn finish_memory_erasure(&self, row: &Erasure) -> Result<(), OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        conn.execute(
            "DELETE FROM memory_erasures WHERE space_id = ?1 AND created_at = ?2",
            params![row.space_id, row.created_at],
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "memory_erase/tests.rs"]
mod tests;
