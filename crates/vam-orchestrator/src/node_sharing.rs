//! The node's sharing setting (share links, design `pages-share-links.md` section 3): one switch,
//! `orgSharing`, on by default. While it is off a page whose audience is `org` reads as owner
//! only (SL-R6); the stored audience is kept.
//!
//! Stored the way the notify settings are (`node_notify.rs`): a single-row table holding the
//! settings as JSON. A node with no row has the default, `orgSharing` on. The routes that
//! read and write it are `api/node_sharing.rs` (SL-R23, SL-R24).

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The body of `PUT /v1/node/sharing` and what is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeSharingSettings {
    pub org_sharing: bool,
}

impl Default for NodeSharingSettings {
    fn default() -> Self {
        Self { org_sharing: true }
    }
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS node_sharing_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            settings_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );
        ",
    )?;
    Ok(())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The stored settings on a held connection; the default when nothing is stored.
pub(crate) fn settings_on(
    connection: &Connection,
) -> Result<NodeSharingSettings, OrchestratorError> {
    let json: Option<String> = connection
        .query_row(
            "SELECT settings_json FROM node_sharing_settings WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match json {
        None => Ok(NodeSharingSettings::default()),
        Some(json) => {
            serde_json::from_str(&json).map_err(|e| OrchestratorError::Core(e.to_string()))
        }
    }
}

impl SqliteWorkflowStore {
    /// Whether org sharing is on now: true when the operator has never set it.
    pub fn node_org_sharing(&self) -> Result<bool, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(settings_on(&connection)?.org_sharing)
    }

    /// Stores the switch.
    pub fn put_node_org_sharing(&self, on: bool) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        put_in(&connection, on)?;
        Ok(())
    }
}

/// Stores the switch on a connection the caller holds.
pub(crate) fn put_in(connection: &rusqlite::Connection, on: bool) -> rusqlite::Result<()> {
    let json = serde_json::to_string(&NodeSharingSettings { org_sharing: on })
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
    connection.execute(
        "INSERT INTO node_sharing_settings (id, settings_json, updated_at) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET settings_json = excluded.settings_json,
                                       updated_at = excluded.updated_at",
        params![json, now_secs()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn org_sharing_is_on_until_set_and_then_follows_the_last_write() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        assert!(store.node_org_sharing().unwrap());
        store.put_node_org_sharing(false).unwrap();
        assert!(!store.node_org_sharing().unwrap());
        store.put_node_org_sharing(true).unwrap();
        assert!(store.node_org_sharing().unwrap());
    }

    #[test]
    fn the_stored_body_is_exactly_org_sharing() {
        let ok: NodeSharingSettings = serde_json::from_str(r#"{"orgSharing":false}"#).unwrap();
        assert!(!ok.org_sharing);
        assert!(serde_json::from_str::<NodeSharingSettings>(r#"{}"#).is_err());
        assert!(
            serde_json::from_str::<NodeSharingSettings>(r#"{"orgSharing":true,"x":1}"#).is_err()
        );
    }
}
