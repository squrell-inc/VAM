//! App data on its way into a machine (DS-R216 to R219, R229).

use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::sync::Arc;

use vam_storage::app_data_state::{saved_folder, write_held_data, HeldData, HeldSet};
use vam_storage::{DataIn, WorkspaceManager};

use super::moving::{Mover, Outcome};
use super::saving::DataSession;
use super::{histories, DataSet, Reason, State, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::events::{
    TYPE_WORKSPACE_APP_DATA_MOVED, TYPE_WORKSPACE_APP_DATA_MOVE_FAILED,
    TYPE_WORKSPACE_APP_DATA_UNREADABLE,
};
use crate::workflow::SqliteWorkflowStore;

/// The only file in the folder of an app whose history can't be read.
pub const NOTE_FILE: &str = "DATA_UNAVAILABLE.txt";
const NOTE: &str = "This app has data, but VAM can't read it right now.\n\
    The data is not lost and it is not here. Do not make a new database or new files in this \
    folder: nothing written here is kept.\n\
    Tell the person that the app's data can't be read and that an administrator has to look at \
    it.\n";

/// Tells the workspace manager which folders are app data, so that no saved file list holds them
/// (DS-R235). Every way into a session's files calls it first.
pub fn bind(store: &Arc<SqliteWorkflowStore>, wm: &WorkspaceManager) {
    let gone = || vam_storage::Drive9Error::Layout("the register is not there".to_string());
    let weak = Arc::downgrade(store);
    wm.set_data_folders(Arc::new(move |space_id| {
        let store = weak.upgrade().ok_or_else(gone)?;
        store.folders_outside_head(space_id).map_err(|_| gone())
    }));
    let weak = Arc::downgrade(store);
    wm.set_moved_folders(Arc::new(move |space_id| {
        let store = weak.upgrade().ok_or_else(gone)?;
        store.moved_data_folders(space_id).map_err(|_| gone())
    }));
}

/// VAM runs without its database, and there are histories it knows nothing about: no machine may
/// start, because the data would look as if it never existed (DS-R214).
pub fn refuse_without_register(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
) -> Result<(), OrchestratorError> {
    if store.is_degraded() && histories(layout).any() {
        return Err(OrchestratorError::Core(
            "VAM could not open its database, and apps' data is kept outside the workspace files. \
             No machine is started until the database is back, so that no app starts without its \
             data"
                .to_string(),
        ));
    }
    Ok(())
}

fn emit(store: &SqliteWorkflowStore, run_id: Option<&str>, kind: &str, payload: serde_json::Value) {
    let Some(run_id) = run_id else { return };
    if store
        .append_outbox_event(run_id, kind, &payload.to_string())
        .is_err()
    {
        tracing::error!(kind, "an event about app data was not written");
    }
}

/// Logs what a move did and writes its events on the run, if there is one.
pub fn report_moves(store: &SqliteWorkflowStore, run_id: Option<&str>, apps: &[Outcome]) {
    for app in apps {
        let (page, folder) = (app.page_id.as_str(), app.folder.as_str());
        store.note_move(page, app.result.is_err());
        match app.result {
            Ok(version) => {
                tracing::info!(page, folder, version, "app data moved into its history");
                let payload = serde_json::json!({
                    "pageId": page, "dir": folder, "version": version,
                });
                emit(store, run_id, TYPE_WORKSPACE_APP_DATA_MOVED, payload);
            }
            // It has a data set. The start that finds it unreadable says so.
            Err(reason) if reason.is_unreadable() => {}
            Err(reason) => {
                let reason = reason.as_str();
                tracing::warn!(page, folder, reason, "app data could not be moved");
                let payload = serde_json::json!({
                    "pageId": page, "dir": folder, "reason": reason,
                });
                emit(store, run_id, TYPE_WORKSPACE_APP_DATA_MOVE_FAILED, payload);
            }
        }
    }
}

impl DataSession<'_> {
    fn run_id(&self) -> Option<String> {
        self.store
            .find_run_id_for_session(self.session_id)
            .ok()
            .flatten()
    }

    /// Before the workspace's files are laid out: moves what is left to move. The caller holds the
    /// workspace's write lock for this session. A copy for a background job gets no data set of
    /// its own (DS-R250).
    pub fn move_before_start(&self) -> Result<(), OrchestratorError> {
        refuse_without_register(self.store, self.wm.layout())?;
        self.store.refuse_if_space_is_going(self.space_id)?;
        if self.store.is_degraded()
            || crate::background::main_space_of_copy(self.store, self.space_id).is_some()
        {
            return Ok(());
        }
        // A delete that was cut off is finished before the machine gets any data (DS-R340).
        crate::page_data::finish_in_space(self.store, self.wm.layout(), self.space_id);
        match Mover::new(self.store, self.wm.layout()).move_space(self.space_id) {
            Ok(moved) => report_moves(self.store, self.run_id().as_deref(), &moved.apps),
            // The register decides what a start puts in, so the start can go on.
            Err(reason) => tracing::warn!(
                space = self.space_id,
                reason = reason.as_str(),
                "the apps of a workspace were not looked through before its start"
            ),
        }
        Ok(())
    }

    /// After the workspace's files are laid out and before the machine runs: puts the newest
    /// version of every data set in and notes the numbers in `app-data.json`.
    pub fn put_in(&self, quota_bytes: u64) -> Result<(), OrchestratorError> {
        let failed = |folder: &str, reason: Reason| {
            OrchestratorError::Core(format!(
                "the app data in `{folder}` could not be put into the machine: {}",
                reason.as_str()
            ))
        };
        let sets = self.store.data_sets_in_space(self.space_id)?;
        let dir = self.wm.data_in_dir(self.session_id);
        let mut held = HeldData::default();
        let mut folders = Vec::new();
        for (n, set) in sets.iter().enumerate() {
            let source = dir.join(n.to_string());
            let version = self.alone(|| self.lay_out(set, &source));
            let version = version.map_err(|reason| failed(&set.folder, reason))?;
            folders.push(DataIn {
                folder: set.saved_folder(),
                source,
            });
            held.sets.push(HeldSet {
                id: set.id.clone(),
                folder: set.folder.clone(),
                version,
                last_save: None,
                saving: None,
            });
        }
        if !folders.is_empty() {
            self.wm
                .put_app_data(self.session_id, &folders, quota_bytes)
                .map_err(|e| {
                    let names: Vec<_> = sets.iter().map(|s| s.folder.as_str()).collect();
                    failed(&names.join("`, `"), Reason::from(e))
                })?;
        }
        write_held_data(self.wm.layout(), self.session_id, &held)
            .map_err(|_| failed("app-data.json", Reason::StorageFailed))
    }

    /// Writes the newest version of a data set to `target`, or the note when its history can't be
    /// read. Answers the version.
    fn lay_out(&self, set: &DataSet, target: &Path) -> Result<Option<u64>, Reason> {
        // A delete that could not be finished: neither the old data nor new data goes in.
        if self.store.started_removal(&set.id)?.is_some() {
            write_note(target)?;
            return Ok(None);
        }
        match newest_into(self.wm.layout(), &set.id, target) {
            Ok(version) => {
                if set.state == State::Unreadable {
                    self.note(&set.id, None);
                }
                Ok(Some(version))
            }
            Err(reason) if reason.is_unreadable() => {
                self.note(&set.id, Some(reason));
                write_note(target)?;
                tracing::error!(
                    page = %set.id, folder = %set.folder, reason = reason.as_str(),
                    "an app's data can't be read"
                );
                let payload = serde_json::json!({
                    "pageId": set.id, "dir": saved_folder(&set.folder), "reason": reason.as_str(),
                });
                let run = self.run_id();
                emit(
                    self.store,
                    run.as_deref(),
                    TYPE_WORKSPACE_APP_DATA_UNREADABLE,
                    payload,
                );
                Ok(None)
            }
            Err(reason) => Err(reason),
        }
    }
}

/// Rebuilds the newest version of a history at `target`.
pub(crate) fn newest_into(
    layout: &vam_storage::Drive9Layout,
    id: &str,
    target: &Path,
) -> Result<u64, Reason> {
    make_parent(target)?;
    match fs::remove_dir_all(target) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut history = histories(layout).open(id, HISTORY_WAIT)?;
    let version = history.newest()?.number;
    history.rebuild(version, target)?;
    Ok(version)
}

fn make_parent(target: &Path) -> Result<(), Reason> {
    if let Some(parent) = target.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    Ok(())
}

/// Makes `target` a folder with only the note for the agent.
pub(crate) fn write_note(target: &Path) -> Result<(), Reason> {
    fs::create_dir_all(target)?;
    fs::write(target.join(NOTE_FILE), NOTE)?;
    Ok(())
}
