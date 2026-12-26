//! What a publish does to an app's data: a new app gets its data set from the commit it was
//! published from, and a changed `dataFolder` keeps the history (DS-R243 to R248).

use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use vam_storage::app_data_state::{
    read_session_data, saved_folder, write_held_data, HeldSet, LastSave, SessionData,
};
use vam_storage::{Drive9Layout, HistoryErrorKind};

use super::moving::{Mover, Outcome, TurnFiles};
use super::starting::report_moves;
use super::{histories, overlaps, page_folder, Reason, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// Why a `dataFolder` can't be published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderRefusal {
    Overlap,
    /// The app has data, and the new folder is empty.
    MoveFirst,
}

impl FolderRefusal {
    pub fn text(self) -> &'static str {
        match self {
            FolderRefusal::Overlap => {
                "another app of this workspace keeps its data in this folder, in a folder inside \
                 it, or in one around it; choose a folder of this app's own"
            }
            FolderRefusal::MoveFirst => {
                "this app already has data in another folder and the new one is empty; move the \
                 app's data there first"
            }
        }
    }
}

/// Checks the data folder of a version that is about to be published. `folder` is relative to the
/// workspace, and `has_files` says whether the commit has a file in it.
pub fn check_folder(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    page_id: Option<&str>,
    folder: &str,
    has_files: bool,
) -> Result<Option<FolderRefusal>, OrchestratorError> {
    let sets = store.data_sets_in_space(space_id)?;
    let own = sets.iter().find(|set| Some(set.id.as_str()) == page_id);
    let others = sets.iter().filter(|set| Some(set.id.as_str()) != page_id);
    if others.into_iter().any(|set| overlaps(&set.folder, folder)) {
        return Ok(Some(FolderRefusal::Overlap));
    }
    let Some(own) = own.filter(|own| own.folder != folder && !has_files) else {
        return Ok(None);
    };
    let empty = histories(layout)
        .open(&own.id, HISTORY_WAIT)
        .and_then(|mut history| {
            let newest = history.newest()?.number;
            Ok(history.files(newest)?.1.is_empty())
        });
    // A history that can't be read may hold files.
    Ok((!empty.unwrap_or(false)).then_some(FolderRefusal::MoveFirst))
}

/// A version of an app that was just published.
pub struct Published<'a> {
    pub store: &'a SqliteWorkflowStore,
    pub layout: &'a Drive9Layout,
    pub space_id: &'a str,
    pub session_id: &'a str,
    pub run_id: &'a str,
    pub page_id: &'a str,
    /// Whether the app was published before.
    pub known: bool,
    /// The files of the session's newest complete turn commit, or those it started with.
    pub files: TurnFiles,
    /// That turn commit.
    pub at: Option<LastSave>,
}

impl Published<'_> {
    /// Gives the app its data set, or its data set the new folder, and lets the running session
    /// use it at once. Never fails the publish: the next start tries again (DS-R245).
    pub fn settle(&self) {
        if self.store.is_degraded()
            || crate::background::main_space_of_copy(self.store, self.space_id).is_some()
        {
            return;
        }
        let mut folder = String::new();
        let result = self
            .store
            .data_set_locks
            .with(self.space_id, || self.settle_locked(&mut folder));
        let result = match result {
            // A new app has nothing that was moved.
            Ok(None) => return,
            Ok(Some(_)) if !self.known => return,
            Ok(Some(version)) => Ok(version),
            Err(reason) => Err(reason),
        };
        let outcome = Outcome {
            page_id: self.page_id.to_string(),
            folder,
            result,
        };
        report_moves(self.store, Some(self.run_id), &[outcome]);
    }

    /// The version a data set was made with, if one was made.
    fn settle_locked(&self, folder: &mut String) -> Result<Option<u64>, Reason> {
        // A session of an older VAM ends by its own rules, and its apps move at the next start.
        let SessionData::Held(mut held) = read_session_data(self.layout, self.session_id)? else {
            return Ok(None);
        };
        let pages = self.store.apps_in_space(self.space_id)?;
        let page = pages.into_iter().find(|p| p.page_id == self.page_id);
        let Some(page) = page else { return Ok(None) };
        let Some(named) = page_folder(self.layout, &page)? else {
            return Ok(None);
        };
        *folder = named.clone();
        if let Some(set) = self.store.data_set_of_page(self.page_id)? {
            if set.folder != named {
                let marked = self.is_marked(&named)?;
                self.store.set_data_set_folder(self.page_id, &named)?;
                if let Some(set) = held.get_mut(self.page_id) {
                    set.folder = named.clone();
                }
                // First the session's own note: without it the next save looks in the old folder.
                write_held_data(self.layout, self.session_id, &held)?;
                self.fill_turn_copies(&named, marked);
            }
            return Ok(None);
        }
        // Its data is being deleted (DS-R340).
        if self.store.started_removal(self.page_id)?.is_some() {
            return Ok(None);
        }
        let mover = Mover::new(self.store, self.layout);
        let marked = self.is_marked(&named)?;
        if marked {
            self.fill_turn_copies(&named, true);
        }
        let copy = match (&self.files, &self.at) {
            (TurnFiles::Manifest(_), Some(at)) if marked => Some(TurnFiles::Copy(
                self.layout.session_turn_data_dir(self.session_id, at.round),
            )),
            _ => None,
        };
        let files = copy.as_ref().unwrap_or(&self.files);
        let Some(made) = mover.from_a_turn(&page, &named, files, self.known)? else {
            return Ok(None);
        };
        held.sets.push(HeldSet {
            id: self.page_id.to_string(),
            folder: named.clone(),
            version: made.ok(),
            last_save: self.at.clone(),
            saving: None,
        });
        write_held_data(self.layout, self.session_id, &held)?;
        if !marked {
            self.fill_turn_copies(&named, false);
        }
        made.map(Some)
    }

    /// Whether data was deleted in this folder and nothing has taken the place yet: the lists of
    /// the turn commits leave it out, and their copies have it already.
    fn is_marked(&self, folder: &str) -> Result<bool, Reason> {
        let marked = self.store.marked_folders(self.space_id)?;
        Ok(marked.iter().any(|m| overlaps(m, folder)))
    }

    /// On the process backend the lists of the newest turn commits still name the folder's files,
    /// and their copies of the data folders don't have it. A later save reads the copies; one that
    /// could not be filled counts as a folder that isn't there, and the newest version stays.
    /// A `marked` folder is in the copies already, except files outside the part that was marked.
    fn fill_turn_copies(&self, folder: &str, marked: bool) {
        if let Err(reason) = self.fill_each_turn_copy(folder, marked) {
            let (page, reason) = (self.page_id, reason.as_str());
            tracing::warn!(
                page,
                folder,
                reason,
                "a turn's copy of app data was not filled"
            );
        }
    }

    fn fill_each_turn_copy(&self, folder: &str, marked: bool) -> Result<(), Reason> {
        let at = self.at.as_ref().filter(|at| at.run == self.run_id);
        let from = at.map_or(0, |at| at.round);
        let mover = Mover::new(self.store, self.layout);
        for row in self.store.turn_commit_rows(self.run_id, self.session_id)? {
            let image = crate::turn_commit::parse_image_token(&row.manifest_hash).is_some();
            if row.round < from || image || row.manifest_hash.is_empty() {
                continue;
            }
            let copy = self
                .layout
                .session_turn_data_dir(self.session_id, row.round);
            match marked {
                true => mover.add_missing(self.space_id, &row.manifest_hash, folder, &copy)?,
                false => mover.copy_folder(self.space_id, &row.manifest_hash, folder, &copy)?,
            }
        }
        Ok(())
    }
}

/// The app data of one turn commit whose list leaves it out, for a reader of single files.
#[derive(Debug, Clone, Default)]
pub struct TurnData {
    /// The commit's copy of the data folders, while its session is there.
    copy: PathBuf,
    /// Data set id and folder, as manifests name it. A folder without an id had its data deleted.
    folders: Vec<(Option<String>, String)>,
    layout: Option<Drive9Layout>,
}

impl TurnData {
    pub fn new(
        store: &SqliteWorkflowStore,
        layout: &Drive9Layout,
        space_id: &str,
        session_id: &str,
        round: u32,
    ) -> Result<Self, OrchestratorError> {
        let sets = store.data_sets_in_space(space_id)?.into_iter();
        let marked = store.marked_folders(space_id)?.into_iter();
        Ok(Self {
            copy: layout.session_turn_data_dir(session_id, round),
            folders: sets
                .map(|set| (Some(set.id), saved_folder(&set.folder)))
                .chain(marked.map(|folder| (None, saved_folder(&folder))))
                .collect(),
            layout: Some(layout.clone()),
        })
    }

    /// Whether a path, as manifests name it, is in a data folder.
    pub fn holds(&self, path: &str) -> bool {
        let inside = |folder: &str| path.strip_prefix(folder)?.strip_prefix('/');
        self.folders.iter().any(|(_, f)| inside(f).is_some())
    }

    /// Whether the commit has a file in this folder, relative to the workspace, that its list
    /// leaves out.
    pub fn has_files(&self, folder: &str) -> bool {
        fn any_file(dir: &std::path::Path) -> bool {
            fs::read_dir(dir).is_ok_and(|entries| {
                entries.flatten().any(|entry| match entry.file_type() {
                    Ok(kind) if kind.is_dir() => any_file(&entry.path()),
                    Ok(kind) => kind.is_file(),
                    Err(_) => false,
                })
            })
        }
        self.layout.is_some() && any_file(&self.copy.join(saved_folder(folder)))
    }

    /// A file of a data folder, `path` as manifests name it. `Err` with its size when it is over
    /// `max_bytes`.
    pub fn read(&self, path: &str, max_bytes: u64) -> Result<Option<Vec<u8>>, u64> {
        let inside = |folder: &str| path.strip_prefix(folder)?.strip_prefix('/');
        let found = self
            .folders
            .iter()
            .find_map(|(id, folder)| Some((id, inside(folder)?)));
        let (Some((id, rel)), Some(layout)) = (found, &self.layout) else {
            return Ok(None);
        };
        if self.copy.is_dir() {
            let file = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(self.copy.join(path));
            let Ok(file) = file else { return Ok(None) };
            let Some(meta) = file.metadata().ok().filter(|m| m.is_file()) else {
                return Ok(None);
            };
            if meta.len() > max_bytes {
                return Err(meta.len());
            }
            let mut bytes = Vec::new();
            let read = file.take(max_bytes).read_to_end(&mut bytes);
            return Ok(read.is_ok().then_some(bytes));
        }
        let Some(id) = id else { return Ok(None) };
        let read = histories(layout)
            .open(id, HISTORY_WAIT)
            .and_then(|mut history| {
                let newest = history.newest()?.number;
                history.read_file(newest, rel, max_bytes)
            });
        match read {
            Ok(bytes) => Ok(bytes),
            Err(e) if matches!(e.kind, HistoryErrorKind::OverBytes { .. }) => Err(max_bytes + 1),
            Err(_) => Ok(None),
        }
    }
}
