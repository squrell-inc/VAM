//! The marks of deleted app data, table `data_removals` (DS-R334, DS-R340).
//!
//! A mark is forced to disk as `started` before anything is deleted, and set to `done` after the
//! last step. A `started` one is finished later, whatever happened to vamd. A `done` one keeps the
//! folder out of every saved file list until the last old copies are cleaned up, which also
//! removes it.

use std::collections::BTreeSet;

use rusqlite::{params, Connection, OptionalExtension, Row};
use vam_storage::Drive9Layout;

use super::{now_ms, overlaps, saved_folder, SqliteWorkflowStore};
use crate::error::OrchestratorError;

pub(super) const SCHEMA: &str = "
    -- One row per delete of app data. Kinds 'workspace' and 'emptied' belong to the clean-up of
    -- workspaces: page_id and folder are empty then, and facts holds what their rows said. They
    -- block no folder.
    CREATE TABLE IF NOT EXISTS data_removals (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        space_id TEXT NOT NULL,
        page_id TEXT NOT NULL DEFAULT '',
        owner_user_id TEXT NOT NULL,
        folder TEXT NOT NULL DEFAULT '',
        -- JSON list: earlier data folders of the page. They block nothing.
        older_folders TEXT NOT NULL DEFAULT '[]',
        kind TEXT NOT NULL CHECK (kind IN ('data', 'app', 'workspace', 'emptied')),
        state TEXT NOT NULL CHECK (state IN ('started', 'done')),
        who TEXT NOT NULL,
        as_admin INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        failed_tries INTEGER NOT NULL DEFAULT 0,
        last_notice_at INTEGER,
        facts TEXT
    );
    CREATE INDEX IF NOT EXISTS idx_data_removals_space ON data_removals(space_id);
    CREATE INDEX IF NOT EXISTS idx_data_removals_page ON data_removals(page_id);
";

/// What a person asked to delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalKind {
    /// The data. The app stays.
    Data,
    /// The app with its data.
    App,
}

impl RemovalKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RemovalKind::Data => "data",
            RemovalKind::App => "app",
        }
    }
}

/// Who asked for a delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    pub user_id: String,
    /// Not the owner, but someone who may manage the node's users.
    pub as_admin: bool,
}

/// A mark of kind `data` or `app`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub id: i64,
    pub space_id: String,
    pub page_id: String,
    pub owner_user_id: String,
    /// Relative to the workspace.
    pub folder: String,
    pub older_folders: Vec<String>,
    pub kind: RemovalKind,
    pub done: bool,
    pub asker: Asker,
    pub failed_tries: i64,
    /// The newest version before the delete, for the audit record.
    pub newest_before: Option<u64>,
}

const COLUMNS: &str = "id, space_id, page_id, owner_user_id, folder, older_folders, kind, state, \
                       who, as_admin, failed_tries, facts";

fn removal_row(r: &Row<'_>) -> rusqlite::Result<Removal> {
    let older: String = r.get(5)?;
    Ok(Removal {
        id: r.get(0)?,
        space_id: r.get(1)?,
        page_id: r.get(2)?,
        owner_user_id: r.get(3)?,
        folder: r.get(4)?,
        older_folders: serde_json::from_str(&older).unwrap_or_default(),
        kind: match r.get::<_, String>(6)?.as_str() {
            "app" => RemovalKind::App,
            _ => RemovalKind::Data,
        },
        done: r.get::<_, String>(7)? == "done",
        asker: Asker {
            user_id: r.get(8)?,
            as_admin: r.get(9)?,
        },
        failed_tries: r.get(10)?,
        newest_before: r
            .get::<_, Option<String>>(11)?
            .and_then(|facts| serde_json::from_str::<serde_json::Value>(&facts).ok())
            .and_then(|facts| facts["newestBefore"].as_u64()),
    })
}

/// Writes a mark in state `started` in the caller's transaction and answers its id.
pub(crate) fn begin_in(conn: &Connection, mark: &Removal) -> rusqlite::Result<i64> {
    let older = serde_json::Value::from(mark.older_folders.clone()).to_string();
    let facts = serde_json::json!({ "newestBefore": mark.newest_before }).to_string();
    conn.execute(
        "INSERT INTO data_removals (space_id, page_id, owner_user_id, folder, older_folders, kind,
            state, who, as_admin, created_at, facts)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'started', ?7, ?8, ?9, ?10)",
        params![
            mark.space_id,
            mark.page_id,
            mark.owner_user_id,
            mark.folder,
            older,
            mark.kind.as_str(),
            mark.asker.user_id,
            mark.asker.as_admin,
            now_ms(),
            facts
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

impl SqliteWorkflowStore {
    fn removals(&self, which: &str, value: &str) -> Result<Vec<Removal>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM data_removals
             WHERE kind IN ('data', 'app') AND {which} ORDER BY id"
        ))?;
        let rows = stmt.query_map([value], removal_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The marks of a Space's apps, oldest first.
    pub fn removals_in_space(&self, space_id: &str) -> Result<Vec<Removal>, OrchestratorError> {
        self.removals("space_id = ?1", space_id)
    }

    /// Every mark of an app's data.
    pub(crate) fn all_marks(&self) -> Result<Vec<Removal>, OrchestratorError> {
        self.removals("state <> ?1", "")
    }

    /// The workspaces that were deleted and still have their mark.
    pub(crate) fn deleted_spaces(&self) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(
            "SELECT space_id FROM data_removals WHERE kind = 'workspace' AND state = 'done'",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every delete that has begun and is not finished.
    pub fn started_removals(&self) -> Result<Vec<Removal>, OrchestratorError> {
        self.removals("state = ?1", "started")
    }

    /// The delete of a page's data that has begun and is not finished.
    pub fn started_removal(&self, page_id: &str) -> Result<Option<Removal>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let sql = format!(
            "SELECT {COLUMNS} FROM data_removals
             WHERE page_id = ?1 AND state = 'started' AND kind IN ('data', 'app')
             ORDER BY id LIMIT 1"
        );
        Ok(conn.query_row(&sql, [page_id], removal_row).optional()?)
    }

    /// Whether the page is gone, or a delete of its data has begun since `since` (seconds).
    pub(crate) fn data_deleted_since(
        &self,
        page_id: &str,
        since: i64,
    ) -> Result<bool, OrchestratorError> {
        Ok(self.pages_conn()?.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM pages WHERE page_id = ?1)
                 OR EXISTS (SELECT 1 FROM data_removals
                    WHERE page_id = ?1 AND kind IN ('data', 'app') AND created_at >= ?2 * 1000)",
            params![page_id, since],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn finish_removal(&self, id: i64) -> Result<(), OrchestratorError> {
        self.durably(|conn| {
            let tx = conn.transaction()?;
            let begun: Option<(String, String)> = tx
                .query_row(
                    "SELECT page_id, kind FROM data_removals WHERE id = ?1 AND state = 'started'",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            // The copies elsewhere learn of it in the same step, or never (DS-R629).
            if let Some((page_id, kind)) = begun {
                let kind = match kind.as_str() {
                    "data" => Some(RemovalKind::Data),
                    "app" => Some(RemovalKind::App),
                    _ => None,
                };
                if let Some(kind) = kind {
                    crate::copies::records::note_removal_in(&tx, &page_id, kind)?;
                }
            }
            tx.execute(
                "UPDATE data_removals SET state = 'done' WHERE id = ?1",
                [id],
            )?;
            tx.commit()
        })?;
        Ok(())
    }

    /// Takes a mark back: its delete has changed nothing.
    pub(crate) fn take_back_removal(&self, id: i64) -> Result<(), OrchestratorError> {
        self.durably(|conn| {
            let tx = conn.transaction()?;
            // Its line in the activity list goes with it (team-apps TA-R186).
            crate::app_events::delete_of_removal_in(&tx, id)?;
            tx.execute("DELETE FROM data_removals WHERE id = ?1", [id])?;
            tx.commit()
        })?;
        Ok(())
    }

    pub(crate) fn count_failed_removal(&self, id: i64) -> Result<(), OrchestratorError> {
        self.pages_conn()?.execute(
            "UPDATE data_removals SET failed_tries = failed_tries + 1 WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// The folders of marks that still count: no data set of the Space has taken the place
    /// (DS-R334). An app whose data alone was deleted lives on, and its data set says which folder
    /// it uses, so its mark counts only until the delete is done. Relative to the workspace.
    ///
    /// An app that moved out took its data set with it. A mark from before its move would wake
    /// then and cut what an agent writes there afterwards, so for its folder that mark counts no
    /// more (team-apps TA-R17).
    pub fn marked_folders(&self, space_id: &str) -> Result<Vec<String>, OrchestratorError> {
        let sets = self.data_sets_in_space(space_id)?;
        let mut before_a_move = BTreeSet::new();
        for link in self.links_of_space(space_id)? {
            let data = link.data_folder();
            let marks = self.marks_before(space_id, link.made_at)?;
            before_a_move.extend(
                marks
                    .into_iter()
                    .filter_map(|(id, folder)| overlaps(&data, &folder).then_some(id)),
            );
        }
        let mut folders: Vec<String> = self
            .removals_in_space(space_id)?
            .into_iter()
            .filter(|mark| !mark.done || mark.kind == RemovalKind::App)
            .filter(|mark| !mark.done || !before_a_move.contains(&mark.id))
            .map(|mark| mark.folder)
            .filter(|folder| !folder.is_empty())
            .filter(|folder| !sets.iter().any(|set| overlaps(&set.folder, folder)))
            .collect();
        folders.sort();
        folders.dedup();
        Ok(folders)
    }

    /// The marks of a Space's apps that were written at or before this second, with their folder.
    pub(crate) fn marks_before(
        &self,
        space_id: &str,
        at: i64,
    ) -> Result<Vec<(i64, String)>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, folder FROM data_removals
             WHERE kind IN ('data', 'app') AND space_id = ?1 AND created_at < (?2 + 1) * 1000",
        )?;
        let rows = stmt.query_map(params![space_id, at], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The marks of one app's data, in whatever Space they were written.
    pub(crate) fn removals_of_page(
        &self,
        page_id: &str,
    ) -> Result<Vec<Removal>, OrchestratorError> {
        self.removals("page_id = ?1", page_id)
    }

    /// The folders whose data was deleted since `since` (seconds): a copy of the Space made before
    /// may still hold it, also when the app uses another folder now. As manifests name them.
    pub fn folders_deleted_since(
        &self,
        space_id: &str,
        since: i64,
    ) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(
            "SELECT folder FROM data_removals
             WHERE kind IN ('data', 'app') AND folder <> '' AND space_id = ?1
               AND created_at >= ?2 * 1000",
        )?;
        let rows = stmt.query_map(params![space_id, since], |r| r.get::<_, String>(0))?;
        let folders = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(folders.iter().map(|folder| saved_folder(folder)).collect())
    }

    /// The folders that no saved file list of the Space may hold: those of its data sets, and
    /// those whose data was deleted (DS-R235, DS-R334). As manifests name them.
    pub fn folders_outside_head(&self, space_id: &str) -> Result<Vec<String>, OrchestratorError> {
        let sets = self.data_sets_in_space(space_id)?;
        let mut folders: Vec<String> = sets.iter().map(|set| set.saved_folder()).collect();
        let marked = self.marked_folders(space_id)?;
        folders.extend(marked.iter().map(|folder| saved_folder(folder)));
        Ok(folders)
    }
}

/// What was done to a whole workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceRemovalKind {
    /// Deleted, with all its apps.
    Workspace,
    /// Everything went except its apps with data.
    Emptied,
}

impl SpaceRemovalKind {
    fn as_str(self) -> &'static str {
        match self {
            SpaceRemovalKind::Workspace => "workspace",
            SpaceRemovalKind::Emptied => "emptied",
        }
    }
}

/// What a mark of a whole workspace remembers, because its rows may be gone (DS-R444).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SpaceFacts {
    /// The shared app it belongs to.
    pub app_id: String,
    pub agent_urn: String,
    pub last_active_at: i64,
    /// Background copies whose files go too.
    pub copies: Vec<String>,
    /// Pages of apps with data that are deleted already.
    pub deleted_page_ids: Vec<String>,
    /// Apps with data that stay.
    pub apps_kept: usize,
    /// Why the reaper did it. Empty for a person.
    pub reason: String,
    /// The new HEAD, once it is written.
    pub new_head: Option<String>,
}

/// A mark of kind `workspace` or `emptied`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceMark {
    pub id: i64,
    pub space_id: String,
    pub owner_user_id: String,
    pub kind: SpaceRemovalKind,
    pub done: bool,
    pub asker: Asker,
    pub failed_tries: i64,
    /// UTC, milliseconds.
    pub last_notice_at: Option<i64>,
    pub facts: SpaceFacts,
}

impl SpaceMark {
    /// What the audit record of a finished removal needs.
    pub(crate) fn for_audit(space_id: &str, owner: &str, app_id: &str, reason: &str) -> Self {
        Self {
            id: 0,
            space_id: space_id.to_string(),
            owner_user_id: owner.to_string(),
            kind: SpaceRemovalKind::Workspace,
            done: true,
            asker: Asker {
                user_id: String::new(),
                as_admin: false,
            },
            failed_tries: 0,
            last_notice_at: None,
            facts: SpaceFacts {
                app_id: app_id.to_string(),
                reason: reason.to_string(),
                ..SpaceFacts::default()
            },
        }
    }

    pub fn is_workspace(&self) -> bool {
        self.kind == SpaceRemovalKind::Workspace
    }
}

const SPACE_COLUMNS: &str = "id, space_id, owner_user_id, kind, state, who, as_admin, \
                             failed_tries, last_notice_at, facts";

fn space_mark_row(r: &Row<'_>) -> rusqlite::Result<SpaceMark> {
    let facts: Option<String> = r.get(9)?;
    let facts = facts.map(|facts| serde_json::from_str(&facts)).transpose();
    let not_json =
        |e| rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(e));
    Ok(SpaceMark {
        id: r.get(0)?,
        space_id: r.get(1)?,
        owner_user_id: r.get(2)?,
        kind: match r.get::<_, String>(3)?.as_str() {
            "workspace" => SpaceRemovalKind::Workspace,
            _ => SpaceRemovalKind::Emptied,
        },
        done: r.get::<_, String>(4)? == "done",
        asker: Asker {
            user_id: r.get(5)?,
            as_admin: r.get(6)?,
        },
        failed_tries: r.get(7)?,
        last_notice_at: r.get(8)?,
        facts: facts.map_err(not_json)?.unwrap_or_default(),
    })
}

/// The marks of whole workspaces that `which` chooses, oldest first.
pub(crate) fn space_marks_in(
    conn: &Connection,
    which: &str,
    value: &str,
) -> rusqlite::Result<Vec<SpaceMark>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SPACE_COLUMNS} FROM data_removals
         WHERE kind IN ('workspace', 'emptied') AND {which} ORDER BY id"
    ))?;
    let rows = stmt.query_map([value], space_mark_row)?;
    rows.collect()
}

/// Writes a mark of a whole workspace as `started` and answers its id.
pub(crate) fn begin_space_in(conn: &Connection, mark: &SpaceMark) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO data_removals (space_id, owner_user_id, kind, state, who, as_admin,
            created_at, facts)
         VALUES (?1, ?2, ?3, 'started', ?4, ?5, ?6, ?7)",
        params![
            mark.space_id,
            mark.owner_user_id,
            mark.kind.as_str(),
            mark.asker.user_id,
            mark.asker.as_admin,
            now_ms(),
            facts_text(&mark.facts)
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Replaces what a mark remembers.
pub(crate) fn set_space_facts_in(
    conn: &Connection,
    id: i64,
    facts: &SpaceFacts,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE data_removals SET facts = ?2 WHERE id = ?1",
        params![id, facts_text(facts)],
    )?;
    Ok(())
}

fn facts_text(facts: &SpaceFacts) -> String {
    serde_json::json!(facts).to_string()
}

impl SqliteWorkflowStore {
    /// The marks of a whole workspace, oldest first.
    pub fn space_marks_of(&self, space_id: &str) -> Result<Vec<SpaceMark>, OrchestratorError> {
        let conn = self.pages_conn()?;
        Ok(space_marks_in(&conn, "space_id = ?1", space_id)?)
    }

    /// Every emptying and deleting of a workspace that has begun and is not finished.
    pub fn started_space_marks(&self) -> Result<Vec<SpaceMark>, OrchestratorError> {
        let conn = self.pages_conn()?;
        Ok(space_marks_in(&conn, "state = ?1", "started")?)
    }

    /// The emptying or deleting of this workspace that has begun and is not finished.
    pub fn started_space_mark(
        &self,
        space_id: &str,
    ) -> Result<Option<SpaceMark>, OrchestratorError> {
        let marks = self.space_marks_of(space_id)?;
        Ok(marks.into_iter().find(|mark| !mark.done))
    }
}

/// The data folders that earlier versions of a page named, other than `folder`. A version that
/// can't be read is left out.
pub(crate) fn older_folders(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    page: &crate::pages::PageRow,
    folder: &str,
) -> Vec<String> {
    let mut older: Vec<String> = store
        .list_page_versions(&page.page_id)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|version| {
            let version = super::AppPage {
                page_id: page.page_id.clone(),
                owner_user_id: page.owner_user_id.clone(),
                space_id: page.space_id.clone(),
                path: page.path.clone(),
                version: version.version,
                manifest_hash: version.manifest_hash,
            };
            super::page_folder(layout, &version).ok()?
        })
        .filter(|older| older != folder)
        .collect();
    older.sort();
    older.dedup();
    older
}
