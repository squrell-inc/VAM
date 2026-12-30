//! An app's own place goes once its app is gone (team-apps TA-R15): the folders of its sessions,
//! which may hold the app's data, its saved files, and its rows. The row of the place goes last,
//! so a stop at any point leaves something that the next look finds again and takes.
//!
//! The link of the old folder stays: old saves there may still hold the data, and the clean-up
//! finds them by it (TA-R18).

use rusqlite::params;
use vam_storage::{names_in, remove_session_files, Drive9Layout};

use super::page_of_place_in;
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// Removes `space_id` if it is the place of an app that is gone and nothing of the app's delete is
/// left to do. The caller holds the workspace, so no machine starts there meanwhile. Answers
/// whether the place went.
pub(crate) fn remove_if_dead(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
) -> Result<bool, OrchestratorError> {
    if !is_dead(store, space_id)? || store.live_session_on_workspace(space_id)?.is_some() {
        return Ok(false);
    }
    remove_session_folders(store, layout, space_id)?;
    crate::app_retention::remove_tree(store, layout, space_id, None)?;
    store.durably(|conn| {
        let tx = conn.transaction()?;
        for sql in [
            "DELETE FROM snapshots WHERE workspace_id = ?1",
            "DELETE FROM workspace_kept WHERE workspace_id = ?1",
            "DELETE FROM session_tool_catalog WHERE session_id IN
                 (SELECT session_id FROM sessions WHERE workspace_id = ?1)",
            // Without the row of the place nothing would keep them out of the lists (TA-R21).
            "DELETE FROM sessions WHERE workspace_id = ?1",
        ] {
            tx.execute(sql, params![space_id])?;
        }
        let erased = crate::app_retention::erase_space_rows(&tx, space_id);
        if erased.is_ok() {
            tx.commit()?;
        }
        Ok(erased)
    })??;
    Ok(true)
}

/// Whether `space_id` is a place whose app is gone, with no delete of it that is not finished.
fn is_dead(store: &SqliteWorkflowStore, space_id: &str) -> Result<bool, OrchestratorError> {
    let page = page_of_place_in(&*store.spaces_conn()?, space_id)?;
    let Some(page) = page else {
        return Ok(false);
    };
    Ok(store.get_page_any_owner(&page)?.is_none() && store.started_removal(&page)?.is_none())
}

/// The folders under `sessions/` and `kept/` of the sessions of a place.
fn remove_session_folders(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
) -> Result<(), OrchestratorError> {
    let strings = |sql: &str| -> Result<Vec<String>, OrchestratorError> {
        let conn = store.pages_conn()?;
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params![space_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    let sessions = strings("SELECT session_id FROM sessions WHERE workspace_id = ?1")?;
    let mut kept = strings("SELECT kept_id FROM workspace_kept WHERE workspace_id = ?1")?;
    // A second try to keep a session has the session's id with a number behind it.
    let there = names_in(&layout.kept_dir())
        .map_err(|e| OrchestratorError::Core(format!("a folder can't be read: {e}")))?;
    kept.extend(there.into_iter().filter(|name| {
        let session = name.rsplit_once('-').map_or("", |(session, _)| session);
        sessions.iter().any(|id| id == name || id == session)
    }));
    let folders = sessions.iter().map(|id| layout.session_dir(id));
    let folders = folders.chain(kept.iter().map(|id| layout.kept_session_dir(id)));
    for folder in folders {
        if folder.is_dir() {
            remove_session_files(&folder)?;
        }
    }
    Ok(())
}

impl SqliteWorkflowStore {
    /// The places whose app is gone.
    pub(crate) fn dead_places(&self) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(
            "SELECT space_id FROM spaces WHERE app_place_of IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM pages WHERE page_id = app_place_of)
             ORDER BY space_id",
        )?;
        let places = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(places)
    }
}
