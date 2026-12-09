//! The `pins` table (design `pages-artifacts-dashboard.md` section 3, DB-R1).
//!
//! A pin puts a page card, a skill tool card or the Inbox on a person's dashboard. vamd writes
//! every row. A tool card pin stores no IR and no data: the list route reads them from the run's
//! stored `outbox.card` event (DB-R10). Only the tool call arguments are copied, from the host's
//! thread log (DB-R6). Pins are read with their user: another user's pin reads as a missing one.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::Value;

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

pub const PIN_PREFIX: &str = "pn_";
pub const KINDS: &[&str] = &["page", "tool_card", "inbox"];
pub const SIZES: &[&str] = &["s", "m", "l"];
/// Size of a pin whose page has none, of a tool card pin and of the Inbox tile (design question 4).
pub const DEFAULT_SIZE: &str = "m";
pub const INBOX_SIZE: &str = "s";

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS pins (
            pin_id TEXT PRIMARY KEY NOT NULL,
            user_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('page', 'tool_card', 'inbox')),
            page_id TEXT,
            run_id TEXT,
            call_id TEXT,
            tool TEXT,
            skill TEXT,
            args_json TEXT,
            space_id TEXT,
            size TEXT NOT NULL CHECK (size IN ('s', 'm', 'l')),
            position INTEGER NOT NULL,
            refresh_state TEXT NOT NULL DEFAULT 'idle'
                CHECK (refresh_state IN ('idle', 'running', 'failed')),
            refresh_run_id TEXT,
            refresh_error TEXT,
            pinned_at INTEGER NOT NULL,
            refreshed_at INTEGER,
            UNIQUE (user_id, page_id)
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_pins_one_inbox
            ON pins(user_id) WHERE kind = 'inbox';
        CREATE INDEX IF NOT EXISTS idx_pins_user_position ON pins(user_id, position);
        CREATE INDEX IF NOT EXISTS idx_pins_page ON pins(page_id);
        CREATE INDEX IF NOT EXISTS idx_pins_space ON pins(space_id);
        ",
    )?;
    Ok(())
}

/// Drops the pins of a Space's pages and the tool card pins that refresh in it (DB-R16). Runs
/// inside the caller's transaction, before the page rows go.
pub(crate) fn delete_rows_of_space(
    conn: &Connection,
    space_id: &str,
) -> Result<(), OrchestratorError> {
    conn.execute(
        "DELETE FROM pins WHERE page_id IN (SELECT page_id FROM pages WHERE space_id = ?1)
            OR (kind = 'tool_card' AND space_id = ?1)",
        params![space_id],
    )?;
    Ok(())
}

/// Drops every pin of one page (DB-R15), inside the page delete's transaction.
pub(crate) fn delete_rows_of_page(
    conn: &Connection,
    page_id: &str,
) -> Result<(), OrchestratorError> {
    conn.execute("DELETE FROM pins WHERE page_id = ?1", params![page_id])?;
    Ok(())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// One `pins` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRow {
    pub pin_id: String,
    pub user_id: String,
    pub kind: String,
    pub page_id: Option<String>,
    pub run_id: Option<String>,
    pub call_id: Option<String>,
    pub tool: Option<String>,
    pub skill: Option<String>,
    pub args_json: Option<String>,
    pub space_id: Option<String>,
    pub size: String,
    pub position: i64,
    pub refresh_state: String,
    pub refresh_run_id: Option<String>,
    pub refresh_error: Option<String>,
    pub pinned_at: i64,
    pub refreshed_at: Option<i64>,
}

const PIN_COLUMNS: &str = "pin_id, user_id, kind, page_id, run_id, call_id, tool, skill, \
     args_json, space_id, size, position, refresh_state, refresh_run_id, refresh_error, \
     pinned_at, refreshed_at";

fn pin_from_row(r: &Row<'_>) -> rusqlite::Result<PinRow> {
    Ok(PinRow {
        pin_id: r.get(0)?,
        user_id: r.get(1)?,
        kind: r.get(2)?,
        page_id: r.get(3)?,
        run_id: r.get(4)?,
        call_id: r.get(5)?,
        tool: r.get(6)?,
        skill: r.get(7)?,
        args_json: r.get(8)?,
        space_id: r.get(9)?,
        size: r.get(10)?,
        position: r.get(11)?,
        refresh_state: r.get(12)?,
        refresh_run_id: r.get(13)?,
        refresh_error: r.get(14)?,
        pinned_at: r.get(15)?,
        refreshed_at: r.get(16)?,
    })
}

/// What a new pin needs; vamd fills the id, position and times.
#[derive(Debug, Clone, Default)]
pub struct NewPin<'a> {
    pub user_id: &'a str,
    pub kind: &'a str,
    pub size: &'a str,
    pub page_id: Option<&'a str>,
    pub run_id: Option<&'a str>,
    pub call_id: Option<&'a str>,
    pub tool: Option<&'a str>,
    pub skill: Option<&'a str>,
    pub args_json: Option<&'a str>,
    pub space_id: Option<&'a str>,
}

/// A stored `outbox.card` event of a tool call: what a tool card pin shows (DB-R10).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCardEvent {
    pub tool: String,
    pub skill: String,
    pub jig: String,
    pub ir: Value,
    pub data: Value,
    /// Unix seconds, from the event's `time`.
    pub created_at: i64,
}

/// Reads a card event envelope (`{time, data: {jig, ir, data, tool, callId, skill, source}}`).
fn tool_card_from_event(raw: &str) -> Option<ToolCardEvent> {
    let event: Value = serde_json::from_str(raw).ok()?;
    let data = event.get("data")?;
    let text = |k: &str| {
        data.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let created_at = event
        .get("time")
        .and_then(Value::as_str)
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.timestamp())
        .unwrap_or(0);
    Some(ToolCardEvent {
        tool: text("tool"),
        skill: text("skill"),
        jig: text("jig"),
        ir: data.get("ir").cloned().unwrap_or(Value::Null),
        data: data.get("data").cloned().unwrap_or(Value::Null),
        created_at,
    })
}

impl SqliteWorkflowStore {
    fn pins_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// Adds a pin at the end of the user's board (DB-R48). A second pin of the same page or a
    /// second Inbox pin is `Conflict("already_pinned: ...")` (DB-R3).
    pub fn insert_pin(&self, p: &NewPin<'_>) -> Result<PinRow, OrchestratorError> {
        let user = crate::owner::resolved_owner(p.user_id).to_string();
        let id = crate::spaces::mint_id(PIN_PREFIX);
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let position: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM pins WHERE user_id = ?1",
            params![user],
            |r| r.get(0),
        )?;
        let inserted = tx.execute(
            "INSERT INTO pins (pin_id, user_id, kind, page_id, run_id, call_id, tool, skill,
                args_json, space_id, size, position, refresh_state, pinned_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'idle', ?13)",
            params![
                id,
                user,
                p.kind,
                p.page_id,
                p.run_id,
                p.call_id,
                p.tool,
                p.skill,
                p.args_json,
                p.space_id,
                p.size,
                position,
                now_secs()
            ],
        );
        match inserted {
            Ok(_) => {}
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::ConstraintViolation
                    && e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
            {
                return Err(OrchestratorError::Conflict(
                    "already_pinned: this is already on the dashboard".into(),
                ));
            }
            Err(e) => return Err(e.into()),
        }
        let row = tx.query_row(
            &format!("SELECT {PIN_COLUMNS} FROM pins WHERE pin_id = ?1"),
            params![id],
            pin_from_row,
        )?;
        tx.commit()?;
        Ok(row)
    }

    /// The pin when `user` owns it; a foreign or missing id is `None` alike.
    pub fn get_pin(&self, user: &str, pin_id: &str) -> Result<Option<PinRow>, OrchestratorError> {
        let conn = self.pins_conn()?;
        Ok(conn
            .query_row(
                &format!("SELECT {PIN_COLUMNS} FROM pins WHERE pin_id = ?1 AND user_id = ?2"),
                params![pin_id, crate::owner::resolved_owner(user)],
                pin_from_row,
            )
            .optional()?)
    }

    /// The user's pins in board order (DB-R8).
    pub fn list_pins(&self, user: &str) -> Result<Vec<PinRow>, OrchestratorError> {
        let conn = self.pins_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {PIN_COLUMNS} FROM pins WHERE user_id = ?1 ORDER BY position, rowid"
        ))?;
        let rows = stmt
            .query_map(params![crate::owner::resolved_owner(user)], pin_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Saves a size; `None` when `user` has no such pin (DB-R12).
    pub fn set_pin_size(
        &self,
        user: &str,
        pin_id: &str,
        size: &str,
    ) -> Result<Option<PinRow>, OrchestratorError> {
        {
            let conn = self.pins_conn()?;
            let n = conn.execute(
                "UPDATE pins SET size = ?3 WHERE pin_id = ?1 AND user_id = ?2",
                params![pin_id, crate::owner::resolved_owner(user), size],
            )?;
            if n == 0 {
                return Ok(None);
            }
        }
        self.get_pin(user, pin_id)
    }

    /// Stores the board order in one transaction. `Ok(false)` unless `ids` names every one of the
    /// user's pins exactly once, in which case nothing changes (DB-R13).
    pub fn set_pin_order(&self, user: &str, ids: &[String]) -> Result<bool, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let mut have: Vec<String> = {
            let mut stmt = tx.prepare("SELECT pin_id FROM pins WHERE user_id = ?1")?;
            let rows = stmt
                .query_map(params![user], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };
        let mut want: Vec<String> = ids.to_vec();
        have.sort();
        want.sort();
        if have != want {
            return Ok(false);
        }
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE pins SET position = ?3 WHERE pin_id = ?1 AND user_id = ?2",
                params![id, user, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Drops the pin and nothing else (DB-R14); `false` when `user` has no such pin.
    pub fn delete_pin(&self, user: &str, pin_id: &str) -> Result<bool, OrchestratorError> {
        let conn = self.pins_conn()?;
        let n = conn.execute(
            "DELETE FROM pins WHERE pin_id = ?1 AND user_id = ?2",
            params![pin_id, crate::owner::resolved_owner(user)],
        )?;
        Ok(n > 0)
    }

    /// The newest `outbox.card` event a tool call of `run_id` posted with `call_id` (DB-R4, DB-R10).
    pub fn find_tool_card_event(
        &self,
        run_id: &str,
        call_id: &str,
    ) -> Result<Option<ToolCardEvent>, OrchestratorError> {
        let conn = self.pins_conn()?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT payload FROM workflow_outbox
                 WHERE run_id = ?1 AND event_type = ?2
                   AND json_extract(payload, '$.data.source') = 'tool'
                   AND json_extract(payload, '$.data.callId') = ?3
                 ORDER BY sequence DESC LIMIT 1",
                params![run_id, crate::events::TYPE_OUTBOX_CARD, call_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.as_deref().and_then(tool_card_from_event))
    }
}

/// A `POST /v1/pins` body, checked (DB-R5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatePin {
    Page {
        page_id: String,
        size: Option<String>,
    },
    ToolCard {
        run_id: String,
        call_id: String,
        size: Option<String>,
    },
    Inbox {
        size: Option<String>,
    },
}

/// Checks a create body: an unknown `kind`, a bad `size` or a missing field is `Err(message)`.
pub fn parse_create(body: &Value) -> Result<CreatePin, String> {
    let obj = body.as_object().ok_or("the body must be a JSON object")?;
    let text = |k: &str| -> Result<Option<String>, String> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
            Some(_) => Err(format!("{k} must be a non-empty string")),
        }
    };
    let need = |k: &str| text(k)?.ok_or_else(|| format!("{k} is required"));
    let size = match text("size")? {
        None => None,
        Some(s) if SIZES.contains(&s.as_str()) => Some(s),
        Some(_) => return Err("size must be s, m or l".into()),
    };
    match text("kind")?.as_deref() {
        Some("page") => Ok(CreatePin::Page {
            page_id: need("pageId")?,
            size,
        }),
        Some("tool_card") => Ok(CreatePin::ToolCard {
            run_id: need("runId")?,
            call_id: need("callId")?,
            size,
        }),
        Some("inbox") => Ok(CreatePin::Inbox { size }),
        Some(_) => Err("kind must be page, tool_card or inbox".into()),
        None => Err("kind is required".into()),
    }
}

/// The arguments string of the tool call `call_id` in a thread log (`ToolUse.arguments`,
/// byte-exact), the newest such call when a log repeats an id.
pub fn tool_arguments(
    records: &[vam_storage::thread_log::Record],
    call_id: &str,
) -> Option<String> {
    use vam_storage::thread_log::Part;
    let mut found = None;
    for record in records {
        let Some(message) = record.message() else {
            continue;
        };
        for part in &message.parts {
            if let Part::ToolUse { id, arguments, .. } = part {
                if id == call_id {
                    found = Some(arguments.clone());
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
