//! Whether an app's data lets a press through (DS-R228, DS-R257).

use vam_storage::app_data_state::SessionData;
use vam_storage::{ChunkStore, Drive9Layout, ManifestManager};

use super::moving::through_link;
use super::{histories, overlaps, DataSet, Reason, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// Why a press is refused before its handler runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressBlock {
    /// The app's data can't be used, and why, in a word of the API.
    Unavailable(&'static str),
    /// The machine was started by an older VAM, which ends by its own rules first.
    OldSession,
}

/// The word of the API while a delete that was cut off is not finished (DS-R340).
pub const DELETING: &str = "deleting";

/// The word of the API for a history that can't be read.
pub fn unreadable_word(reason: Option<&str>) -> &'static str {
    match reason {
        Some(reason) if reason == Reason::NewerFormat.as_str() => "newer_format",
        _ => "unreadable",
    }
}

/// Before a machine is started for the press: a history that still can't be read refuses it, so
/// that no machine is started for nothing. One that can be read again is let through, and the
/// start puts it in.
pub fn before_a_start(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    page_id: &str,
    set: Option<&DataSet>,
) -> Result<Option<PressBlock>, Reason> {
    if store.started_removal(page_id)?.is_some() {
        return Ok(Some(PressBlock::Unavailable(DELETING)));
    }
    let Some(set) = set.filter(|set| set.state == super::State::Unreadable) else {
        return Ok(None);
    };
    let read = histories(layout)
        .open(&set.id, HISTORY_WAIT)
        .and_then(|mut history| history.newest());
    match read.map_err(Reason::from) {
        Ok(_) => Ok(None),
        Err(reason) if reason.is_unreadable() => {
            store.tell_about_app_data(&set.id, set.state);
            Ok(Some(PressBlock::Unavailable(unreadable_word(Some(
                reason.as_str(),
            )))))
        }
        Err(reason) => Err(reason),
    }
}

/// With the machine there: what the session holds decides. `folder` is the app's valid data
/// folder, relative to the workspace.
pub fn into_a_session(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    page_id: &str,
    folder: Option<&str>,
    session: &SessionData,
) -> Result<Option<PressBlock>, OrchestratorError> {
    let held = match session {
        SessionData::Old(_) => return Ok(Some(PressBlock::OldSession)),
        SessionData::Held(held) => held,
    };
    let Some(folder) = folder else {
        return Ok(None);
    };
    if store.started_removal(page_id)?.is_some() {
        return Ok(Some(PressBlock::Unavailable(DELETING)));
    }
    if held.get(page_id).is_some_and(|set| set.version.is_some()) {
        return Ok(None);
    }
    if let Some(set) = store.data_set_of_page(page_id)? {
        return Ok(Some(PressBlock::Unavailable(
            if held.get(page_id).is_some() {
                unreadable_word(set.state_reason.as_deref())
            } else {
                // Made while this machine runs, and the machine could not take it over.
                "move_failed"
            },
        )));
    }
    // A background agent's copy has ordinary files only (DS-R250).
    if crate::background::main_space_of_copy(store, space_id).is_some() {
        return Ok(None);
    }
    let sets = store.data_sets_in_space(space_id)?;
    if sets.iter().any(|set| overlaps(&set.folder, folder)) {
        return Ok(Some(PressBlock::Unavailable("overlap")));
    }
    // A folder that is a link was never app data (DS-R215).
    let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let head = manifests
        .read_head(space_id)
        .ok()
        .flatten()
        .and_then(|hash| manifests.get_manifest(space_id, &hash).ok());
    if head.is_some_and(|head| through_link(&head, folder)) {
        return Ok(None);
    }
    Ok(Some(PressBlock::Unavailable("move_failed")))
}
