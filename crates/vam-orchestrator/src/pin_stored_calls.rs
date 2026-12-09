//! The `pin_stored_calls` table (SR-R1) and the checks behind the stored-call routes (SR-R2 to
//! SR-R11, SR-R38, SR-R41, SR-R42, design `pages-actions.md` section 3 and 4).
//!
//! A tool card pin made from a read host tool call (an MCP connector tool or a broker export) can
//! keep its card fresh: the pinning person agrees once, and vamd stores the call (source, connection
//! or broker, tool, arguments and their SHA-256) to run again as them. This module holds the row,
//! the answer of `GET /v1/pins/{id}/stored-call` and the order PUT refuses in. The refresh itself
//! is the next wave. Times in the row are unix milliseconds; the routes answer unix seconds, as
//! the pin routes do.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::OrchestratorError;
use crate::mcp_registry::{McpConnection, McpOauthStatus};
use crate::pins::PinRow;
use crate::secrets::SecretScope;
use crate::workflow::SqliteWorkflowStore;

pub const STATE_ACTIVE: &str = "active";
pub const STATE_STOPPED: &str = "stopped";
pub const SOURCE_MCP: &str = "mcp";
pub const SOURCE_BROKER: &str = "broker";

/// `stopped_reason` values (SR-R41).
pub const STOPPED_TOOL_NOT_READ: &str = "tool_not_read";
pub const STOPPED_CONNECTION_GONE: &str = "connection_gone";
pub const STOPPED_ARGS_CHANGED: &str = "args_changed";

/// The side-effect class of a read tool (`SIDE_EFFECT_CLASS_READ_ONLY`).
const READ_CLASS: i32 = 1;
/// Setting `VAMD_PIN_REFRESH_FLOOR_SECS`: least seconds between vendor calls of one pin (SR-R16).
pub const FLOOR_SECS_ENV: &str = "VAMD_PIN_REFRESH_FLOOR_SECS";
pub const DEFAULT_FLOOR_SECS: u64 = 300;

/// The floor between vendor calls of one pin, in seconds (node setting, default 300).
pub fn floor_secs() -> u64 {
    std::env::var(FLOOR_SECS_ENV)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_FLOOR_SECS)
}

/// The floor in whole minutes, rounded up: the smallest `timer_minutes` PUT accepts.
pub fn floor_minutes() -> u64 {
    floor_secs().div_ceil(60)
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS pin_stored_calls (
            pin_id TEXT PRIMARY KEY NOT NULL,
            user_id TEXT NOT NULL,
            agent_urn TEXT NOT NULL,
            source TEXT NOT NULL CHECK (source IN ('mcp', 'broker')),
            connection_id TEXT,
            broker_id TEXT,
            tool TEXT NOT NULL,
            args_json TEXT NOT NULL,
            args_digest TEXT NOT NULL,
            timer_minutes INTEGER,
            state TEXT NOT NULL CHECK (state IN ('active', 'stopped')),
            stopped_reason TEXT,
            consented_at INTEGER NOT NULL,
            last_call_at INTEGER,
            last_ok_at INTEGER,
            last_result_json TEXT,
            calls_this_hour INTEGER NOT NULL DEFAULT 0,
            hour_started_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_pin_stored_calls_user ON pin_stored_calls(user_id);
        ",
    )?;
    Ok(())
}

/// Drops the stored calls of the pins a Space delete removes. Runs in the caller's transaction,
/// before the pin rows go (SR-R33).
pub(crate) fn delete_rows_of_space(
    conn: &Connection,
    space_id: &str,
) -> Result<(), OrchestratorError> {
    conn.execute(
        "DELETE FROM pin_stored_calls WHERE pin_id IN (SELECT pin_id FROM pins
            WHERE page_id IN (SELECT page_id FROM pages WHERE space_id = ?1)
               OR (kind = 'tool_card' AND space_id = ?1))",
        params![space_id],
    )?;
    Ok(())
}

/// Drops the stored calls of the pins of one page, inside the page delete's transaction (SR-R33).
pub(crate) fn delete_rows_of_page(
    conn: &Connection,
    page_id: &str,
) -> Result<(), OrchestratorError> {
    conn.execute(
        "DELETE FROM pin_stored_calls WHERE pin_id IN (SELECT pin_id FROM pins WHERE page_id = ?1)",
        params![page_id],
    )?;
    Ok(())
}

/// One `pin_stored_calls` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCallRow {
    pub pin_id: String,
    pub user_id: String,
    pub agent_urn: String,
    pub source: String,
    pub connection_id: Option<String>,
    pub broker_id: Option<String>,
    pub tool: String,
    pub args_json: String,
    pub args_digest: String,
    pub timer_minutes: Option<i64>,
    pub state: String,
    pub stopped_reason: Option<String>,
    pub consented_at: i64,
    pub last_call_at: Option<i64>,
    pub last_ok_at: Option<i64>,
    pub last_result_json: Option<String>,
    pub calls_this_hour: i64,
    pub hour_started_at: Option<i64>,
}

const COLUMNS: &str = "pin_id, user_id, agent_urn, source, connection_id, broker_id, tool, \
     args_json, args_digest, timer_minutes, state, stopped_reason, consented_at, last_call_at, \
     last_ok_at, last_result_json, calls_this_hour, hour_started_at";

fn from_row(r: &Row<'_>) -> rusqlite::Result<StoredCallRow> {
    Ok(StoredCallRow {
        pin_id: r.get(0)?,
        user_id: r.get(1)?,
        agent_urn: r.get(2)?,
        source: r.get(3)?,
        connection_id: r.get(4)?,
        broker_id: r.get(5)?,
        tool: r.get(6)?,
        args_json: r.get(7)?,
        args_digest: r.get(8)?,
        timer_minutes: r.get(9)?,
        state: r.get(10)?,
        stopped_reason: r.get(11)?,
        consented_at: r.get(12)?,
        last_call_at: r.get(13)?,
        last_ok_at: r.get(14)?,
        last_result_json: r.get(15)?,
        calls_this_hour: r.get(16)?,
        hour_started_at: r.get(17)?,
    })
}

/// SHA-256 (hex) of the stored arguments, byte for byte (SR-R4, SR-R27).
pub fn args_digest(args_json: &str) -> String {
    Sha256::digest(args_json.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// What a PUT stores, taken from the pin and the host tool it resolved to.
#[derive(Debug, Clone)]
pub struct NewStoredCall<'a> {
    pub pin_id: &'a str,
    pub user_id: &'a str,
    pub agent_urn: &'a str,
    pub call: &'a HostCall,
    pub args_json: &'a str,
    pub timer_minutes: Option<i64>,
}

impl SqliteWorkflowStore {
    fn stored_calls_conn(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// The stored call of a pin, whoever owns it. Callers check the pin's owner first.
    pub fn get_stored_call(
        &self,
        pin_id: &str,
    ) -> Result<Option<StoredCallRow>, OrchestratorError> {
        let conn = self.stored_calls_conn()?;
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM pin_stored_calls WHERE pin_id = ?1"),
                params![pin_id],
                from_row,
            )
            .optional()?)
    }

    /// Stores the agreed call: `active`, `consented_at` now, `stopped_reason` cleared (SR-R4,
    /// SR-R38). A second PUT (after `stopped`) keeps the last result and the hour counters.
    pub fn put_stored_call(
        &self,
        n: &NewStoredCall<'_>,
    ) -> Result<StoredCallRow, OrchestratorError> {
        let conn = self.stored_calls_conn()?;
        conn.execute(
            "INSERT INTO pin_stored_calls (pin_id, user_id, agent_urn, source, connection_id,
                broker_id, tool, args_json, args_digest, timer_minutes, state, stopped_reason,
                consented_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'active', NULL, ?11)
             ON CONFLICT(pin_id) DO UPDATE SET
                user_id = excluded.user_id, agent_urn = excluded.agent_urn,
                source = excluded.source, connection_id = excluded.connection_id,
                broker_id = excluded.broker_id, tool = excluded.tool,
                args_json = excluded.args_json, args_digest = excluded.args_digest,
                timer_minutes = excluded.timer_minutes, state = 'active',
                stopped_reason = NULL, consented_at = excluded.consented_at",
            params![
                n.pin_id,
                n.user_id,
                n.agent_urn,
                n.call.source,
                n.call.connection_id,
                n.call.broker_id,
                n.call.vendor_tool,
                n.args_json,
                args_digest(n.args_json),
                n.timer_minutes,
                now_ms()
            ],
        )?;
        Ok(conn.query_row(
            &format!("SELECT {COLUMNS} FROM pin_stored_calls WHERE pin_id = ?1"),
            params![n.pin_id],
            from_row,
        )?)
    }

    /// Sets the row `stopped` with `reason` (SR-R21, SR-R22, SR-R27); `false` when it has no row.
    pub fn stop_stored_call(&self, pin_id: &str, reason: &str) -> Result<bool, OrchestratorError> {
        let conn = self.stored_calls_conn()?;
        Ok(conn.execute(
            "UPDATE pin_stored_calls SET state = 'stopped', stopped_reason = ?2 WHERE pin_id = ?1",
            params![pin_id, reason],
        )? > 0)
    }

    /// Deletes the stored call of a pin (SR-R11); `false` when it had none.
    pub fn delete_stored_call(&self, pin_id: &str) -> Result<bool, OrchestratorError> {
        let conn = self.stored_calls_conn()?;
        Ok(conn.execute(
            "DELETE FROM pin_stored_calls WHERE pin_id = ?1",
            params![pin_id],
        )? > 0)
    }
}

/// Why a pin cannot keep fresh: the word PUT refuses with and GET shows as `reason` (SR-R42).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NoToolCall,
    NotHostTool,
    ConnectionNotYours,
    NeedsReauth,
    NotReadOnly,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::NoToolCall => "no_tool_call",
            Refusal::NotHostTool => "not_host_tool",
            Refusal::ConnectionNotYours => "connection_not_yours",
            Refusal::NeedsReauth => "needs_reauth",
            Refusal::NotReadOnly => "not_read_only",
        }
    }
}

/// The host tool a pin's card came from, found again in the registries by its guest name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCall {
    /// `mcp` or `broker`.
    pub source: &'static str,
    pub connection_id: Option<String>,
    pub broker_id: Option<String>,
    /// The vendor's tool name (the MCP tool or the broker export), what the consent text names.
    pub vendor_tool: String,
}

impl HostCall {
    /// The connection or broker id, for the consent text.
    pub fn connection_label(&self) -> &str {
        self.connection_id
            .as_deref()
            .or(self.broker_id.as_deref())
            .unwrap_or_default()
    }
}

/// The checked host tool of a pin, or the first refusal in PUT's order: tool call present, host
/// tool, connection is the caller's, not `needs_reauth`, read class (SR-R6 to SR-R10).
pub fn resolve_host_call(
    store: &SqliteWorkflowStore,
    pin: &PinRow,
    caller: &str,
) -> Result<HostCall, (Refusal, Option<HostCall>)> {
    let tool = pin.tool.as_deref().unwrap_or_default();
    if pin.kind != "tool_card" || tool.is_empty() || pin.args_json.is_none() {
        return Err((Refusal::NoToolCall, None));
    }
    let Some((call, class, conn)) = find_host_tool(store, caller, tool) else {
        return Err((Refusal::NotHostTool, None));
    };
    if let Some(conn) = &conn {
        let mine = conn.scope == SecretScope::User
            && conn.owner_user_id == crate::owner::resolved_owner(caller);
        if !mine {
            return Err((Refusal::ConnectionNotYours, Some(call)));
        }
        if conn
            .oauth
            .as_ref()
            .is_some_and(|o| o.status == McpOauthStatus::NeedsReauth)
        {
            return Err((Refusal::NeedsReauth, Some(call)));
        }
    }
    if class != READ_CLASS {
        return Err((Refusal::NotReadOnly, Some(call)));
    }
    Ok(call)
}

/// The MCP tool or broker export that has the guest name `guest`, with its side-effect class and,
/// for MCP, the connection the caller sees under that id (their own row wins over the org's).
fn find_host_tool(
    store: &SqliteWorkflowStore,
    caller: &str,
    guest: &str,
) -> Option<(HostCall, i32, Option<McpConnection>)> {
    let mut hit: Option<(HostCall, i32, McpConnection)> = None;
    for conn in store.list_visible_mcp_connections(caller).ok()? {
        let Ok(planned) = crate::mcp_registry::plan_mcp_tools(&conn.connection_id, &conn.tools)
        else {
            continue;
        };
        for (tool, name) in planned {
            if name != guest {
                continue;
            }
            let class = crate::mcp_registry::mcp_tool_side_effect(&conn, &tool.name);
            let call = HostCall {
                source: SOURCE_MCP,
                connection_id: Some(conn.connection_id.clone()),
                broker_id: None,
                vendor_tool: tool.name.clone(),
            };
            let mine = |c: &McpConnection| matches!(c.scope, SecretScope::User);
            if hit
                .as_ref()
                .is_none_or(|(_, _, old)| mine(&conn) && !mine(old))
            {
                hit = Some((call, class, conn.clone()));
            }
        }
    }
    if let Some((call, class, conn)) = hit {
        return Some((call, class, Some(conn)));
    }
    for broker_id in store.list_enabled_hsp_broker_ids().ok()? {
        if store.hsp_broker_is_web(&broker_id) {
            continue;
        }
        let host_only = store.hsp_broker_host_only(&broker_id).ok()?;
        for t in store.list_hsp_broker_tools(&broker_id).ok()? {
            if t.tool_name != guest || host_only.contains(&t.tool_name) {
                continue;
            }
            let (_, export) = vam_spec::validation::parse_hosted_adapter_id(&t.adapter_id)?;
            return Some((
                HostCall {
                    source: SOURCE_BROKER,
                    connection_id: None,
                    broker_id: Some(broker_id),
                    vendor_tool: export,
                },
                t.side_effect,
                None,
            ));
        }
    }
    None
}

/// The answer of GET and PUT `/v1/pins/{id}/stored-call` (SR-R2, SR-R38, SR-R41, SR-R42).
pub fn answer_json(
    store: &SqliteWorkflowStore,
    pin: &PinRow,
    caller: &str,
) -> Result<Value, OrchestratorError> {
    let (state, reason, tool, connection, timer, last_ok_at) =
        match store.get_stored_call(&pin.pin_id)? {
            Some(row) => (
                row.state.clone(),
                row.stopped_reason
                    .clone()
                    .filter(|_| row.state == STATE_STOPPED),
                Some(row.tool.clone()),
                row.connection_id.clone().or(row.broker_id.clone()),
                row.timer_minutes,
                row.last_ok_at.map(|ms| ms / 1000),
            ),
            None => match resolve_host_call(store, pin, caller) {
                Ok(call) => (
                    "eligible".to_string(),
                    None,
                    Some(call.vendor_tool.clone()),
                    Some(call.connection_label().to_string()),
                    None,
                    None,
                ),
                Err((why, call)) => (
                    "not_eligible".to_string(),
                    Some(why.as_str().to_string()),
                    call.as_ref()
                        .map(|c| c.vendor_tool.clone())
                        .or_else(|| pin.tool.clone()),
                    call.as_ref().map(|c| c.connection_label().to_string()),
                    None,
                    None,
                ),
            },
        };
    Ok(json!({
        "state": state,
        "reason": reason,
        "tool_label": tool,
        "connection_label": connection,
        "timer_minutes": timer,
        "floor_minutes": floor_minutes(),
        "last_ok_at": last_ok_at,
    }))
}

#[cfg(test)]
mod tests;
