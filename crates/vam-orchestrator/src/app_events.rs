//! The activity of an app: one row for each thing that was done to it (team-apps TA-R206). The
//! table is shared with the activity of phase 6, which adds its kinds here.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::error::OrchestratorError;

/// The app was passed on to a new owner. `detail` is `{"from", "to", "asAdmin"}`, and the row's
/// user is who did it.
pub(crate) const OWNER: &str = "owner";

/// Safe on every start.
pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_events (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             page_id TEXT NOT NULL,
             user_id TEXT NOT NULL,
             kind TEXT NOT NULL,
             detail TEXT NOT NULL,
             at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_app_events_page ON app_events(page_id, at, id);",
    )?;
    Ok(())
}

/// Writes one event, in the transaction that makes the change it tells of. `detail` is a JSON
/// object.
pub(crate) fn add_event_in(
    tx: &Connection,
    page_id: &str,
    user_id: &str,
    kind: &str,
    detail: &Value,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO app_events (page_id, user_id, kind, detail, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            page_id,
            user_id,
            kind,
            detail.to_string(),
            crate::page_share::now_secs()
        ],
    )?;
    Ok(())
}

/// Who did the last thing of this kind to the app, and its detail.
pub(crate) fn last_event_in(
    connection: &Connection,
    page_id: &str,
    kind: &str,
) -> rusqlite::Result<Option<(String, String)>> {
    connection
        .query_row(
            "SELECT user_id, detail FROM app_events WHERE page_id = ?1 AND kind = ?2
             ORDER BY id DESC LIMIT 1",
            params![page_id, kind],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
}

/// The events go with the page.
pub(crate) fn delete_rows_of_page(tx: &Connection, page_id: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM app_events WHERE page_id = ?1",
        params![page_id],
    )?;
    Ok(())
}
