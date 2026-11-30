//! Space upgrade (self-aware S2): the Space row is the authority for a Space's agent version.
//!
//! This module holds what is not HTTP: the start guard that keeps a re-pin and a run start from
//! overlapping, the version label helpers, and the store reads and writes. The route and the
//! seam live in `api/space_upgrade.rs`.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use rusqlite::{params, OptionalExtension};
use vam_storage::WorkspaceAgentVersion;

use crate::error::OrchestratorError;
use crate::spaces::SpaceRow;
use crate::workflow::SqliteWorkflowStore;

fn starting() -> &'static Mutex<HashSet<String>> {
    static STARTING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    STARTING.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Held by `start_run` from before it checks whether the Space is busy until it returns, so a
/// re-pin never lands while a run is being admitted. The set is short-locked and never held
/// across an await.
pub struct StartGuard {
    space_id: String,
}

/// Marks the Space as starting a run until the guard drops.
pub fn begin_start(space_id: &str) -> StartGuard {
    if let Ok(mut set) = starting().lock() {
        set.insert(space_id.to_string());
    }
    StartGuard {
        space_id: space_id.to_string(),
    }
}

impl Drop for StartGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = starting().lock() {
            set.remove(&self.space_id);
        }
    }
}

/// A run is starting on the Space now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartInProgress;

/// Runs `f` while no run start is in progress on the Space, and blocks new starts from taking
/// the Space until `f` returns. `Err(StartInProgress)` when a run is starting now. Start guards are taken
/// through the same lock, so there is no gap between the check and `f`.
pub fn while_no_run_starts<R>(space_id: &str, f: impl FnOnce() -> R) -> Result<R, StartInProgress> {
    let set = starting().lock().map_err(|_| StartInProgress)?;
    if set.contains(space_id) {
        return Err(StartInProgress);
    }
    // `begin_start` waits on the same mutex, so a start that arrives now runs after `f`.
    let out = f();
    drop(set);
    Ok(out)
}

/// `1.2.0` or `1.2.0-draft` as a pin.
pub fn parse_version_label(label: &str) -> Option<WorkspaceAgentVersion> {
    let (numbers, prerelease) = match label.split_once('-') {
        Some((n, p)) => (n, p.to_string()),
        None => (label, String::new()),
    };
    let mut parts = numbers.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() || (!prerelease.is_empty() && prerelease != "draft") {
        return None;
    }
    Some(WorkspaceAgentVersion {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Whether `a` is newer than `b` (released numbers only).
pub fn is_newer(a: &WorkspaceAgentVersion, b: &WorkspaceAgentVersion) -> bool {
    (a.major, a.minor, a.patch) > (b.major, b.minor, b.patch)
}

impl SqliteWorkflowStore {
    /// Sets the pinned version of a Space that has none yet (the first run, or a read that found
    /// the version in `workspace.json`). A Space that already has one is unchanged.
    pub fn backfill_space_agent_version(
        &self,
        owner: &str,
        space_id: &str,
        label: &str,
    ) -> Result<(), OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        conn.execute(
            "UPDATE spaces SET agent_version = ?3 \
             WHERE space_id = ?1 AND owner_user_id = ?2 AND agent_version IS NULL",
            params![space_id, owner, label],
        )?;
        Ok(())
    }

    /// Moves the pin: `previous := agent_version`, `agent_version := to`. Returns the row.
    pub fn set_space_agent_version_row(
        &self,
        owner: &str,
        space_id: &str,
        previous: &str,
        to: &str,
    ) -> Result<SpaceRow, OrchestratorError> {
        {
            let conn = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            conn.execute(
                "UPDATE spaces SET previous_agent_version = ?3, agent_version = ?4 \
                 WHERE space_id = ?1 AND owner_user_id = ?2",
                params![space_id, owner, previous, to],
            )?;
        }
        self.get_space(owner, space_id)
    }

    /// Remembers an upgrade's `Idempotency-Key`; false when the owner already used it.
    pub fn reserve_space_version_key(
        &self,
        owner: &str,
        key: &str,
        space_id: &str,
    ) -> Result<bool, OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let changed = conn.execute(
            "INSERT OR IGNORE INTO space_version_keys (owner_user_id, idempotency_key, space_id) \
             VALUES (?1, ?2, ?3)",
            params![owner, key, space_id],
        )?;
        Ok(changed > 0)
    }

    /// The Space an owner's earlier upgrade key named.
    pub fn space_version_key_space(
        &self,
        owner: &str,
        key: &str,
    ) -> Result<Option<String>, OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(conn
            .query_row(
                "SELECT space_id FROM space_version_keys WHERE owner_user_id = ?1 AND idempotency_key = ?2",
                params![owner, key],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The catalog channel (`released`, `draft`, `yanked`) of an agent version, if it exists.
    pub fn agent_version_channel(
        &self,
        urn: &str,
        version: &WorkspaceAgentVersion,
    ) -> Result<Option<String>, OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        if version.is_draft() {
            return Ok(conn
                .query_row(
                    "SELECT channel FROM agents WHERE urn = ?1 AND channel = 'draft'",
                    params![urn],
                    |r| r.get(0),
                )
                .optional()?);
        }
        Ok(conn
            .query_row(
                "SELECT channel FROM agents WHERE urn = ?1 AND major = ?2 AND minor = ?3 \
                 AND patch = ?4 AND prerelease = ?5",
                params![
                    urn,
                    version.major,
                    version.minor,
                    version.patch,
                    version.prerelease
                ],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Withdraws a released version: its channel becomes `yanked`. Yanking a yanked version is a
    /// no-op; a draft cannot be yanked; a missing version is not found.
    pub fn yank_agent_version(
        &self,
        urn: &str,
        version: &WorkspaceAgentVersion,
    ) -> Result<(), OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let changed = conn.execute(
            "UPDATE agents SET channel = 'yanked' WHERE urn = ?1 AND channel = 'released' \
             AND major = ?2 AND minor = ?3 AND patch = ?4 AND prerelease = ?5",
            params![
                urn,
                version.major,
                version.minor,
                version.patch,
                version.prerelease
            ],
        )?;
        if changed > 0 {
            return Ok(());
        }
        let channel: Option<String> = conn
            .query_row(
                "SELECT channel FROM agents WHERE urn = ?1 AND major = ?2 AND minor = ?3 \
                 AND patch = ?4 AND prerelease = ?5",
                params![
                    urn,
                    version.major,
                    version.minor,
                    version.patch,
                    version.prerelease
                ],
                |r| r.get(0),
            )
            .optional()?;
        match channel.as_deref() {
            Some("yanked") => Ok(()),
            Some(_) => Err(OrchestratorError::InvalidContract(
                "a draft cannot be yanked".into(),
            )),
            None => Err(OrchestratorError::NotFound(format!(
                "agent version '{}' not found",
                version.label()
            ))),
        }
    }

    /// The newest released version of an agent that was not yanked.
    pub fn latest_released_agent_version(
        &self,
        urn: &str,
    ) -> Result<Option<WorkspaceAgentVersion>, OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(conn
            .query_row(
                "SELECT major, minor, patch, prerelease FROM agents \
                 WHERE urn = ?1 AND channel = 'released' \
                 ORDER BY major DESC, minor DESC, patch DESC LIMIT 1",
                params![urn],
                |r| {
                    Ok(WorkspaceAgentVersion {
                        major: r.get(0)?,
                        minor: r.get(1)?,
                        patch: r.get(2)?,
                        prerelease: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_round_trip() {
        for label in ["1.2.0", "0.0.0-draft", "10.20.30"] {
            assert_eq!(parse_version_label(label).unwrap().label(), label);
        }
        for bad in ["", "1.2", "1.2.3.4", "a.b.c", "1.2.3-beta"] {
            assert!(parse_version_label(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn newer_compares_numbers() {
        let a = parse_version_label("1.10.0").unwrap();
        let b = parse_version_label("1.9.9").unwrap();
        assert!(is_newer(&a, &b) && !is_newer(&b, &a) && !is_newer(&a, &a));
    }

    #[test]
    fn a_run_start_blocks_a_repin_and_a_repin_blocks_a_start() {
        let id = "sp_test_guard";
        let guard = begin_start(id);
        assert!(while_no_run_starts(id, || ()).is_err());
        drop(guard);
        assert_eq!(while_no_run_starts(id, || 7), Ok(7));
    }

    #[test]
    fn the_pin_backfills_once_and_moves_with_its_previous() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let space = store
            .create_space("u1", Some("urn:agent:a"), "work", "api", None)
            .expect("space");
        assert_eq!(space.agent_version, None);
        store
            .backfill_space_agent_version("u1", &space.space_id, "1.0.0")
            .unwrap();
        store
            .backfill_space_agent_version("u1", &space.space_id, "9.9.9")
            .unwrap();
        let row = store.get_space("u1", &space.space_id).unwrap();
        assert_eq!(
            row.agent_version.as_deref(),
            Some("1.0.0"),
            "a set pin is not backfilled over"
        );
        let row = store
            .set_space_agent_version_row("u1", &space.space_id, "1.0.0", "1.1.0")
            .unwrap();
        assert_eq!(row.agent_version.as_deref(), Some("1.1.0"));
        assert_eq!(row.previous_agent_version.as_deref(), Some("1.0.0"));
        // Another owner cannot move it.
        assert!(store
            .set_space_agent_version_row("u2", &space.space_id, "1.1.0", "2.0.0")
            .is_err());
        assert_eq!(
            store
                .get_space("u1", &space.space_id)
                .unwrap()
                .agent_version
                .as_deref(),
            Some("1.1.0")
        );
    }

    #[test]
    fn upgrade_keys_are_per_owner_and_remember_their_space() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        assert!(store.reserve_space_version_key("u1", "k", "sp_a").unwrap());
        assert!(!store.reserve_space_version_key("u1", "k", "sp_b").unwrap());
        assert_eq!(
            store.space_version_key_space("u1", "k").unwrap().as_deref(),
            Some("sp_a")
        );
        assert_eq!(store.space_version_key_space("u2", "k").unwrap(), None);
    }

    #[test]
    fn the_schema_adds_its_columns_to_a_table_an_older_node_made() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE spaces (space_id TEXT PRIMARY KEY, owner_user_id TEXT);
             CREATE TABLE threads (space_id TEXT, thread_id TEXT);",
        )
        .unwrap();
        // The statements of `initialize_schema` that touch `spaces` and `threads` use IF NOT
        // EXISTS, so only the column guard matters here; running it twice must be safe.
        for _ in 0..2 {
            crate::spaces::add_column_if_missing(&conn, "spaces", "agent_version", "TEXT").unwrap();
            crate::spaces::add_column_if_missing(
                &conn,
                "threads",
                "fresh_start",
                "INTEGER NOT NULL DEFAULT 0",
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO spaces (space_id, owner_user_id, agent_version) VALUES ('a','b','1.0.0')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn a_marked_thread_continues_in_one_linked_thread_and_a_rollback_clears_marks() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let space = store
            .create_space("u1", Some("urn:agent:a"), "work", "api", None)
            .expect("space");
        let old = store
            .create_thread("u1", &space.space_id, "chat", "api")
            .unwrap();
        let marked = store
            .mark_threads_fresh_start("u1", &space.space_id)
            .unwrap();
        assert_eq!(marked, vec![old.thread_id.clone()]);
        assert!(
            store
                .get_thread("u1", &space.space_id, &old.thread_id)
                .unwrap()
                .fresh_start
        );
        let next = store
            .continue_thread_fresh("u1", &space.space_id, &old.thread_id)
            .unwrap();
        assert_eq!(next.parent_thread.as_deref(), Some(old.thread_id.as_str()));
        assert!(!next.fresh_start);
        // A second message to the old thread lands in the same new thread.
        let again = store
            .continue_thread_fresh("u1", &space.space_id, &old.thread_id)
            .unwrap();
        assert_eq!(again.thread_id, next.thread_id);
        // The new thread is never marked for its own parent, and a second upgrade marks nothing
        // that already continues elsewhere.
        let marked = store
            .mark_threads_fresh_start("u1", &space.space_id)
            .unwrap();
        assert_eq!(marked, vec![next.thread_id.clone()]);
        store
            .clear_threads_fresh_start("u1", &space.space_id)
            .unwrap();
        assert!(
            !store
                .get_thread("u1", &space.space_id, &next.thread_id)
                .unwrap()
                .fresh_start
        );
        assert!(
            store
                .get_thread("u1", &space.space_id, &old.thread_id)
                .unwrap()
                .fresh_start
        );
    }

    #[test]
    fn only_threads_that_called_a_changed_tool_or_have_no_record_are_marked() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let space = store
            .create_space("u1", Some("urn:agent:a"), "work", "api", None)
            .expect("space");
        let used = store
            .create_thread("u1", &space.space_id, "used", "api")
            .unwrap();
        let other = store
            .create_thread("u1", &space.space_id, "other", "api")
            .unwrap();
        let unknown = store
            .create_thread("u1", &space.space_id, "unknown", "api")
            .unwrap();
        store.record_thread_tool_use(&used.thread_id, "skill:jira/search");
        store.record_thread_tool_use(&used.thread_id, "builtin:read_file");
        store.record_thread_tool_use(&other.thread_id, "builtin:read_file");
        let changed: std::collections::BTreeSet<String> = ["skill:jira/search".to_string()].into();
        let mut marked = store
            .mark_threads_fresh_start_using("u1", &space.space_id, &changed)
            .unwrap();
        marked.sort();
        let mut expect = vec![used.thread_id.clone(), unknown.thread_id.clone()];
        expect.sort();
        assert_eq!(marked, expect);
        assert!(
            !store
                .get_thread("u1", &space.space_id, &other.thread_id)
                .unwrap()
                .fresh_start
        );
    }
}
