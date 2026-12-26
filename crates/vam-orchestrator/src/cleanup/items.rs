//! The things that wait, table `cleanup_items`.

use rusqlite::{params, Connection, OptionalExtension};

use super::DataSet;
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

pub(super) const SCHEMA: &str = "
    -- What the clean-up has noted and not removed yet. mark_id is the row of data_removals it
    -- belongs to, 0 for none. Times are counted ones.
    CREATE TABLE IF NOT EXISTS cleanup_items (
        kind TEXT NOT NULL,
        space_id TEXT NOT NULL,
        name TEXT NOT NULL,
        mark_id INTEGER NOT NULL DEFAULT 0,
        first_seen_ms INTEGER NOT NULL,
        -- A piece's file time when it was noted. Another time later: somebody stored it again.
        file_time INTEGER,
        -- The pass that first found a piece unused.
        unused_since_ms INTEGER,
        PRIMARY KEY (kind, space_id, name, mark_id)
    );
    CREATE INDEX IF NOT EXISTS idx_cleanup_items_mark ON cleanup_items(mark_id);
";

/// What an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    /// A saved file list with app data.
    List,
    DiskCopy,
    Kept,
    /// The folder of an ended session that its end didn't remove.
    Session,
    Aside,
    /// A work folder that no page is known for.
    Work,
    /// Something nothing points to. Its event is written.
    Orphan,
    Piece,
    CachedFile,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::List => "list",
            Kind::DiskCopy => "disk_copy",
            Kind::Kept => "kept",
            Kind::Session => "session",
            Kind::Aside => "aside",
            Kind::Work => "work",
            Kind::Orphan => "orphan",
            Kind::Piece => "piece",
            Kind::CachedFile => "cached_file",
        }
    }
}

/// Whether the table can be read.
pub(super) fn check(store: &SqliteWorkflowStore) -> Result<(), OrchestratorError> {
    let conn = store.pages_conn()?;
    let mut stmt = conn.prepare(
        "SELECT kind, space_id, name, mark_id, first_seen_ms, file_time, unused_since_ms
         FROM cleanup_items",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let _: (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let _: (i64, i64) = (row.get(3)?, row.get(4)?);
        let _: (Option<i64>, Option<i64>) = (row.get(5)?, row.get(6)?);
    }
    let mut stmt = conn.prepare("SELECT DISTINCT data_set_id FROM cleanup_passes")?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in ids {
        super::thinning::read_notes(&conn, &id)?;
    }
    Ok(())
}

/// The workspaces with something that waits.
pub(super) fn spaces(store: &SqliteWorkflowStore) -> Result<Vec<String>, OrchestratorError> {
    let conn = store.pages_conn()?;
    let mut stmt = conn.prepare(
        "SELECT DISTINCT space_id FROM cleanup_items WHERE kind IN ('list', 'disk_copy')",
    )?;
    let rows = stmt.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// When a thing was first seen; `now` when it is seen for the first time, which is noted.
pub(super) fn first_seen(
    store: &SqliteWorkflowStore,
    kind: Kind,
    space_id: &str,
    name: &str,
    now: i64,
) -> Result<i64, OrchestratorError> {
    let conn = store.pages_conn()?;
    note_in(&conn, kind, space_id, name, now)?;
    Ok(seen(&conn, kind, space_id, name)?.unwrap_or(now))
}

pub(super) fn note_in(
    conn: &Connection,
    kind: Kind,
    space_id: &str,
    name: &str,
    first_seen_ms: i64,
) -> rusqlite::Result<bool> {
    let new = conn.execute(
        "INSERT OR IGNORE INTO cleanup_items (kind, space_id, name, first_seen_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![kind.as_str(), space_id, name, first_seen_ms],
    )?;
    Ok(new > 0)
}

pub(super) fn seen(
    conn: &Connection,
    kind: Kind,
    space_id: &str,
    name: &str,
) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT first_seen_ms FROM cleanup_items
         WHERE kind = ?1 AND space_id = ?2 AND name = ?3 AND mark_id = 0",
        params![kind.as_str(), space_id, name],
        |r| r.get(0),
    )
    .optional()
}

/// The names of one kind that are noted for a workspace.
pub(super) fn names(
    store: &SqliteWorkflowStore,
    kind: Kind,
    space_id: &str,
) -> Result<Vec<String>, OrchestratorError> {
    let conn = store.pages_conn()?;
    let mut stmt =
        conn.prepare("SELECT name FROM cleanup_items WHERE kind = ?1 AND space_id = ?2")?;
    let rows = stmt.query_map([kind.as_str(), space_id], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn forget(
    store: &SqliteWorkflowStore,
    kind: Kind,
    space_id: &str,
    name: &str,
) -> Result<(), OrchestratorError> {
    store.pages_conn()?.execute(
        "DELETE FROM cleanup_items WHERE kind = ?1 AND space_id = ?2 AND name = ?3",
        params![kind.as_str(), space_id, name],
    )?;
    Ok(())
}

/// Forgets the noted things of one kind that are not there any more.
pub(super) fn forget_gone(
    store: &SqliteWorkflowStore,
    kind: Kind,
    space_id: &str,
    there: &[String],
) -> Result<(), OrchestratorError> {
    for name in names(store, kind, space_id)? {
        if !there.contains(&name) {
            forget(store, kind, space_id, &name)?;
        }
    }
    Ok(())
}

impl SqliteWorkflowStore {
    /// Every row of the register whose page exists.
    pub(super) fn all_data_sets(&self) -> Result<Vec<DataSet>, OrchestratorError> {
        let spaces: Vec<String> = {
            let conn = self.pages_conn()?;
            let mut stmt =
                conn.prepare("SELECT DISTINCT space_id FROM data_sets ORDER BY space_id")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut sets = Vec::new();
        for space in spaces {
            sets.extend(self.data_sets_in_space(&space)?);
        }
        Ok(sets)
    }
}
