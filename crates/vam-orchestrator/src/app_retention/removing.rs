//! Emptying and deleting a workspace that may have apps with data (DS-R431 to R437, DS-R442,
//! DS-R444).
//!
//! Both write a mark into `data_removals` before the first change, so one that is cut off is
//! finished later. The first of the new HEAD, a row or a folder that goes is the point of no
//! return: a failure before it takes the mark back, and nothing happens later.
//!
//! [`Remover`] has the steps and blocks. Its caller holds the workspace ([`Held`]) and gives it
//! back afterwards; [`super::reaping`] and the delete route do that.
//!
//! [`Held`]: crate::page_data::turn::Held

use std::cell::Cell;
use std::collections::BTreeSet;

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use vam_storage::{
    lists_of, names_in, ChunkStore, Drive9Layout, ManifestFile, ManifestManager, MerkleManifest,
};

use super::{erase_space_rows, erase_space_rows_except, remove_tree, space_blocked_in};
use crate::cleanup::{note_lists, write_list};
use crate::data_sets::moving::Mover;
use crate::data_sets::pressing::{unreadable_word, DELETING};
use crate::data_sets::removals::{
    begin_space_in, set_space_facts_in, space_marks_in, Asker, RemovalKind, SpaceFacts, SpaceMark,
    SpaceRemovalKind,
};
use crate::data_sets::{
    histories, overlaps, page_folder, AppPage, DataSet, Reason, State, HISTORY_WAIT,
};
use crate::error::OrchestratorError;
use crate::page_data::{Changer, Refusal};
use crate::page_publish::MANIFEST_PREFIX;
use crate::workflow::SqliteWorkflowStore;

/// The moments a test can watch, or cut a removal at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// The mark is on disk.
    Marked,
    /// One app is deleted.
    AppDeleted,
    /// The list of the emptied workspace is on disk, and the mark names it.
    ListWritten,
    /// HEAD is that list.
    HeadReplaced,
    SnapshotPointed,
    RowsGone,
    /// The files of one background copy are gone.
    CopyGone,
    /// The pieces of the old lists are noted.
    Noted,
    /// One old list is gone.
    ListGone,
    ImagesGone,
    /// The workspace's folder is gone.
    FolderGone,
    Finished,
}

impl Step {
    pub const DELETING: [Step; 6] = [
        Step::Marked,
        Step::AppDeleted,
        Step::RowsGone,
        Step::CopyGone,
        Step::FolderGone,
        Step::Finished,
    ];
    pub const EMPTYING: [Step; 11] = [
        Step::Marked,
        Step::AppDeleted,
        Step::ListWritten,
        Step::HeadReplaced,
        Step::SnapshotPointed,
        Step::RowsGone,
        Step::CopyGone,
        Step::Noted,
        Step::ListGone,
        Step::ImagesGone,
        Step::Finished,
    ];
}

/// What became of a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removed {
    Deleted,
    Emptied { apps_kept: usize },
}

/// Why a removal stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// One app's data could not be deleted.
    App { page_id: String, refusal: Refusal },
    /// An app that should stay can't be moved or read, and why, in a word of the API.
    CannotKeep {
        page_id: String,
        reason: &'static str,
    },
    /// The workspace's own rows or files could not be read or written.
    Workspace(Refusal),
    /// A run came to the workspace meanwhile.
    InUse,
}

/// A removal that did not come to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    pub why: Why,
    /// The mark stays, and the removal is finished later. Otherwise only the apps in `deleted` are
    /// gone, and nothing else happens.
    pub late: bool,
    pub deleted: Vec<String>,
}

impl From<OrchestratorError> for Why {
    fn from(e: OrchestratorError) -> Self {
        tracing::error!("a workspace could not be removed: {e}");
        Why::Workspace(e.into())
    }
}

impl From<std::io::Error> for Why {
    fn from(e: std::io::Error) -> Self {
        Why::from(Reason::from(e))
    }
}

impl From<vam_storage::Drive9Error> for Why {
    fn from(e: vam_storage::Drive9Error) -> Self {
        Why::from(Reason::from(e))
    }
}

impl From<Reason> for Why {
    fn from(reason: Reason) -> Self {
        Why::Workspace(Refusal::NotSaved(reason.as_str()))
    }
}

impl From<rusqlite::Error> for Why {
    fn from(e: rusqlite::Error) -> Self {
        OrchestratorError::from(e).into()
    }
}

/// A published app of a workspace.
pub(crate) struct SpaceApp {
    pub page: AppPage,
    set: Option<DataSet>,
    /// It counts as an app with data (DS-R431).
    pub with_data: bool,
    /// A register row, a history or a set-aside file: a delete must go through [`Changer`].
    has_history: bool,
    /// Its data folder, relative to the workspace.
    folder: Option<String>,
}

/// What an emptied workspace keeps.
struct Kept {
    pages: Vec<String>,
    /// The names of the lists of their versions.
    lists: BTreeSet<String>,
    head: MerkleManifest,
}

/// Empties and deletes workspaces. The caller holds the workspace.
pub struct Remover<'a> {
    store: &'a SqliteWorkflowStore,
    layout: &'a Drive9Layout,
    watch: &'a dyn Fn(Step),
    /// The point of no return is behind us.
    passed: Cell<bool>,
}

impl<'a> Remover<'a> {
    pub fn new(store: &'a SqliteWorkflowStore, layout: &'a Drive9Layout) -> Self {
        Self::watched(store, layout, &|_| {})
    }

    /// One that tells `watch` about each step it has done.
    pub fn watched(
        store: &'a SqliteWorkflowStore,
        layout: &'a Drive9Layout,
        watch: &'a dyn Fn(Step),
    ) -> Self {
        Self {
            store,
            layout,
            watch,
            passed: Cell::new(false),
        }
    }

    // ---- what a workspace has ------------------------------------------------------------------

    /// The published apps, oldest first. What can't be read counts as data.
    pub(crate) fn apps(&self, space_id: &str) -> Result<Vec<SpaceApp>, OrchestratorError> {
        let sets = self.store.data_sets_in_space(space_id)?;
        let files = names_in(&self.layout.data_sets_dir())
            .map_err(|e| OrchestratorError::Core(e.to_string()))?;
        let mut apps = Vec::new();
        for page in self.store.apps_in_space(space_id)? {
            let id = page.page_id.as_str();
            let set = sets.iter().find(|set| set.id == id).cloned();
            let aside = format!("{id}.aside-");
            let has_file = histories(self.layout).exists(id)
                || files.iter().any(|name| name.starts_with(&aside));
            let with_data = match &set {
                Some(set) => set.state == State::NotSaved || !self.is_one_empty_version(id),
                None => {
                    has_file || self.has_unmoved_files(&page) || self.is_in_another(&page, &sets)
                }
            };
            let folder = match &set {
                Some(set) => Some(set.folder.clone()),
                None => page_folder(self.layout, &page).unwrap_or(None),
            };
            apps.push(SpaceApp {
                folder,
                with_data,
                has_history: set.is_some() || has_file,
                set,
                page,
            });
        }
        Ok(apps)
    }

    /// How many apps with data a workspace has.
    pub fn apps_with_data(&self, space_id: &str) -> Result<usize, OrchestratorError> {
        Ok(self.apps(space_id)?.iter().filter(|a| a.with_data).count())
    }

    fn is_one_empty_version(&self, id: &str) -> bool {
        let look = || {
            let mut history = histories(self.layout).open(id, HISTORY_WAIT)?;
            let versions = history.versions()?;
            Ok::<_, vam_storage::HistoryError>(match versions.as_slice() {
                [only] => history.files(only.number)?.1.is_empty(),
                _ => false,
            })
        };
        look().unwrap_or(false)
    }

    /// Whether another app's history holds files of this one, whose folder is inside its folder.
    fn is_in_another(&self, page: &AppPage, sets: &[DataSet]) -> bool {
        let Ok(Some(folder)) = page_folder(self.layout, page) else {
            return false;
        };
        let holds = |set: &DataSet| {
            let mut history = histories(self.layout).open(&set.id, HISTORY_WAIT)?;
            let Some(newest) = history.versions()?.into_iter().map(|v| v.number).max() else {
                return Ok(false);
            };
            let files = history.files(newest)?.1;
            Ok::<_, vam_storage::HistoryError>(files.iter().any(|file| {
                let path = format!("{}/{}", set.folder, file.path);
                vam_storage::at_or_under_any(&path, std::slice::from_ref(&folder))
            }))
        };
        sets.iter()
            .filter(|set| vam_storage::at_or_under_any(&folder, std::slice::from_ref(&set.folder)))
            .any(|set| holds(set).unwrap_or(true))
    }

    fn has_unmoved_files(&self, page: &AppPage) -> bool {
        match page_folder(self.layout, page) {
            Ok(None) => false,
            Ok(Some(folder)) => Mover::new(self.store, self.layout)
                .in_head(&page.space_id, &folder)
                .map_or(true, |there| there.files && !there.link),
            Err(_) => true,
        }
    }

    // ---- beginning -----------------------------------------------------------------------------

    /// Deletes a workspace with all its apps.
    pub fn delete(
        &self,
        space_id: &str,
        owner: &str,
        asker: &Asker,
        reason: &str,
    ) -> Result<Removed, Stopped> {
        self.begin(space_id, owner, asker, reason, SpaceRemovalKind::Workspace)
    }

    /// Removes everything from a workspace but its apps with data.
    pub fn empty(
        &self,
        space_id: &str,
        owner: &str,
        asker: &Asker,
        reason: &str,
    ) -> Result<Removed, Stopped> {
        self.begin(space_id, owner, asker, reason, SpaceRemovalKind::Emptied)
    }

    fn begin(
        &self,
        space_id: &str,
        owner: &str,
        asker: &Asker,
        reason: &str,
        kind: SpaceRemovalKind,
    ) -> Result<Removed, Stopped> {
        self.passed.set(false);
        let early = |why| Stopped {
            why,
            late: false,
            deleted: Vec::new(),
        };
        self.finish_app_deletes(space_id).map_err(early)?;
        if kind == SpaceRemovalKind::Emptied {
            self.kept(space_id).map_err(early)?;
        }
        let mut mark = SpaceMark {
            id: 0,
            space_id: space_id.to_string(),
            owner_user_id: owner.to_string(),
            kind,
            done: false,
            asker: asker.clone(),
            failed_tries: 0,
            last_notice_at: None,
            facts: SpaceFacts {
                reason: reason.to_string(),
                ..SpaceFacts::default()
            },
        };
        self.write_mark(&mut mark).map_err(early)?;
        (self.watch)(Step::Marked);
        let done = self.carry_out(&mut mark);
        done.map_err(|why| {
            let late = self.passed.get();
            if !late {
                if let Err(e) = self.store.take_back_removal(mark.id) {
                    tracing::error!(space_id, "a mark was not taken back: {e}");
                    return self.stopped(why, true, &mark);
                }
            }
            self.stopped(why, late, &mark)
        })
    }

    fn stopped(&self, why: Why, late: bool, mark: &SpaceMark) -> Stopped {
        Stopped {
            why,
            late,
            deleted: self.deleted_apps(mark),
        }
    }

    /// The apps that a removal has deleted. One that was cut off right after an app may not have
    /// noted it, but that app has its own mark.
    pub(crate) fn deleted_apps(&self, mark: &SpaceMark) -> Vec<String> {
        let mut ids = mark.facts.deleted_page_ids.clone();
        let marks = self.store.removals_in_space(&mark.space_id);
        for app in marks.unwrap_or_default() {
            let by_this = app.id > mark.id && app.done && app.kind == RemovalKind::App;
            if by_this && !ids.contains(&app.page_id) {
                ids.push(app.page_id);
            }
        }
        ids
    }

    /// The deletes of single apps that were cut off come first (DS-R340).
    fn finish_app_deletes(&self, space_id: &str) -> Result<(), Why> {
        for mark in self.store.removals_in_space(space_id)? {
            if !mark.done {
                self.changer().finish(&mark).map_err(|refusal| Why::App {
                    page_id: mark.page_id.clone(),
                    refusal,
                })?;
            }
        }
        Ok(())
    }

    fn changer(&self) -> Changer<'_> {
        Changer::new(self.store, self.layout)
    }

    /// Looks once more that nobody works there, and writes the mark, in one transaction.
    fn write_mark(&self, mark: &mut SpaceMark) -> Result<(), Why> {
        self.durable_tx(|tx| {
            if space_blocked_in(tx, &mark.space_id)? {
                return Err(Why::InUse);
            }
            let row: Option<(Option<String>, Option<String>, i64)> = tx
                .query_row(
                    "SELECT app_id, agent_urn, last_active_at FROM spaces WHERE space_id = ?1",
                    [&mark.space_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((app_id, agent_urn, last_active_at)) = row else {
                return Err(Why::Workspace(Refusal::NotFound));
            };
            mark.facts.app_id = app_id.unwrap_or_default();
            mark.facts.agent_urn = agent_urn.unwrap_or_default();
            mark.facts.last_active_at = last_active_at;
            mark.facts.copies = crate::background::copies_of(tx, &mark.space_id)?;
            mark.id = begin_space_in(tx, mark)?;
            Ok(())
        })
    }

    /// Runs `write` in one transaction and answers when it is forced to disk.
    fn durable_tx(
        &self,
        write: impl FnOnce(&Transaction<'_>) -> Result<(), Why>,
    ) -> Result<(), Why> {
        self.store.durably(|conn| {
            let tx = conn.transaction()?;
            let done = write(&tx);
            if done.is_ok() {
                tx.commit()?;
            }
            Ok(done)
        })?
    }

    // ---- finishing -----------------------------------------------------------------------------

    /// Finishes a removal that was cut off or failed late. A failure is counted, and the owner and
    /// the admins are told of the third one (DS-R445).
    pub fn finish(&self, space_id: &str) -> Result<Option<Removed>, Stopped> {
        let read = self.store.started_space_mark(space_id);
        // Someone may have finished it by now.
        let mut mark = match read.map_err(|e| Stopped {
            why: e.into(),
            late: true,
            deleted: Vec::new(),
        })? {
            Some(mark) => mark,
            None => return Ok(None),
        };
        let done = self
            .finish_app_deletes(space_id)
            .and_then(|()| self.carry_out(&mut mark));
        done.map(Some).map_err(|why| {
            let page = match &why {
                Why::App { page_id, .. } | Why::CannotKeep { page_id, .. } => Some(page_id),
                _ => None,
            };
            tracing::error!(space_id, "a removal could not be finished: {why:?}");
            let page = page.map(String::as_str);
            if let Err(e) = self.store.count_failed_removal(mark.id) {
                tracing::error!(space_id, "a failed try was not counted: {e}");
            }
            self.store.tell_of_stuck_removal(space_id, page, why.word());
            self.stopped(why, true, &mark)
        })
    }

    /// Everything after the mark. Each step can be done again.
    fn carry_out(&self, mark: &mut SpaceMark) -> Result<Removed, Why> {
        let removed = match mark.kind {
            SpaceRemovalKind::Workspace => self.delete_all(mark)?,
            SpaceRemovalKind::Emptied => self.keep_apps_only(mark)?,
        };
        self.store.finish_space_removal(mark)?;
        (self.watch)(Step::Finished);
        self.store.resolve_stuck_removal(&mark.space_id);
        self.store.empty_log();
        Ok(removed)
    }

    fn delete_all(&self, mark: &mut SpaceMark) -> Result<Removed, Why> {
        // An app is refused as long as another one's folder overlaps its own, also when that one
        // has no data itself.
        let folders: Vec<String> = self
            .apps(&mark.space_id)?
            .into_iter()
            .filter_map(|app| app.folder)
            .collect();
        let shares = |folder: &String| folders.iter().filter(|f| overlaps(f, folder)).count() > 1;
        self.delete_apps(mark, |app| {
            app.with_data || app.has_history || app.folder.as_ref().is_some_and(shares)
        })?;
        let space = mark.space_id.clone();
        let erased = self.durable_tx(|tx| {
            crate::memory_erase::note(tx, &space)?;
            Ok(erase_space_rows(tx, &space)?)
        });
        // It may have failed only after the rows were gone.
        self.passed.set(erased.is_ok() || !self.has_row(&space));
        erased?;
        crate::memory_erase::wake();
        (self.watch)(Step::RowsGone);
        self.remove_copies(mark)?;
        // An upload that asked before the mark was there ends first.
        let lock = match self.layout.workspace_dir(&space).exists() {
            true => Some(self.manifests().lock_head(&space)?),
            false => None,
        };
        remove_tree(self.store, self.layout, &space, Some(mark))?;
        drop(lock);
        (self.watch)(Step::FolderGone);
        Ok(Removed::Deleted)
    }

    fn has_row(&self, space_id: &str) -> bool {
        let look = || {
            let conn = self.store.spaces_conn()?;
            let sql = "SELECT EXISTS (SELECT 1 FROM spaces WHERE space_id = ?1)";
            Ok::<bool, OrchestratorError>(conn.query_row(sql, [space_id], |r| r.get(0))?)
        };
        look().unwrap_or(false)
    }

    /// Deletes the chosen apps with DS3's function, of two with overlapping folders the newer one
    /// first: one without a row can only go before the one that has it (DS-R343, DS-R434).
    fn delete_apps(
        &self,
        mark: &mut SpaceMark,
        choose: impl Fn(&SpaceApp) -> bool,
    ) -> Result<(), Why> {
        let mut apps = self.apps(&mark.space_id)?;
        apps.reverse();
        apps.sort_by_key(|app| app.set.is_some());
        for app in apps.iter().filter(|app| choose(app)) {
            let id = app.page.page_id.as_str();
            let failed = |refusal| Why::App {
                page_id: id.to_string(),
                refusal,
            };
            self.changer()
                .delete(id, RemovalKind::App, &mark.asker)
                .map_err(failed)?;
            // A history without a row, which that delete doesn't know.
            histories(self.layout)
                .remove(id, HISTORY_WAIT)
                .map_err(|e| failed(Refusal::NotSaved(Reason::from(e).as_str())))?;
            if !mark.facts.deleted_page_ids.iter().any(|done| done == id) {
                mark.facts.deleted_page_ids.push(id.to_string());
                self.note_facts(mark)?;
            }
            (self.watch)(Step::AppDeleted);
        }
        Ok(())
    }

    fn note_facts(&self, mark: &SpaceMark) -> Result<(), Why> {
        self.store
            .durably(|conn| set_space_facts_in(conn, mark.id, &mark.facts))?;
        Ok(())
    }

    fn remove_copies(&self, mark: &SpaceMark) -> Result<(), Why> {
        for copy in &mark.facts.copies {
            remove_tree(self.store, self.layout, copy, Some(mark))?;
            (self.watch)(Step::CopyGone);
        }
        Ok(())
    }

    // ---- emptying ------------------------------------------------------------------------------

    /// Moves what is not moved yet, and reads all that has to stay (DS-R437).
    fn kept(&self, space_id: &str) -> Result<Kept, Why> {
        let cannot = |page_id: &str, reason: &'static str| Why::CannotKeep {
            page_id: page_id.to_string(),
            reason,
        };
        let moved = Mover::new(self.store, self.layout).move_space(space_id)?;
        let apps = self.apps(space_id)?;
        let with_data = |id: &str| apps.iter().any(|a| a.with_data && a.page.page_id == id);
        for app in &moved.apps {
            if let Err(reason) = app.result {
                // One without data goes, whatever stopped its move.
                if !with_data(&app.page_id) {
                    continue;
                }
                let reason = match reason.is_unreadable() {
                    true => unreadable_word(Some(reason.as_str())),
                    false if reason == Reason::Overlap => "overlap",
                    false => "move_failed",
                };
                return Err(cannot(&app.page_id, reason));
            }
        }
        let manifests = self.manifests();
        let chunks = ChunkStore::new(self.layout.clone());
        let mut kept = Kept {
            pages: Vec::new(),
            lists: BTreeSet::new(),
            head: MerkleManifest::new(space_id.to_string(), None),
        };
        for app in apps.iter().filter(|a| a.with_data) {
            let id = app.page.page_id.as_str();
            let mut history = histories(self.layout)
                .open(id, HISTORY_WAIT)
                .map_err(|e| cannot(id, unreadable_word(Some(Reason::from(e).as_str()))))?;
            history
                .check_newest()
                .map_err(|e| cannot(id, unreadable_word(Some(Reason::from(e).as_str()))))?;
            for version in self.store.list_page_versions(id)? {
                let name = format!("{MANIFEST_PREFIX}{}", version.manifest_hash);
                // Once for each list, but the shown version's files are needed in any case.
                let list = manifests
                    .get_manifest(space_id, &name)
                    .map_err(|_| cannot(id, "unreadable"))?;
                let mut pieces = list.files.iter().flat_map(|file| &file.chunks);
                if pieces.any(|piece| chunks.get_chunk(piece).is_err()) {
                    return Err(cannot(id, "unreadable"));
                }
                if version.version == app.page.version {
                    let root = app.page.path.rsplit_once('/').map(|(root, _)| root);
                    let in_workspace = list.files.into_iter().filter(|file| {
                        !crate::page_publish::stays_out_of_workspace(&app.page.path, &file.path)
                    });
                    let files = in_workspace.map(|file| ManifestFile {
                        path: match root {
                            Some(root) => format!("workspace/{root}/{}", file.path),
                            None => format!("workspace/{}", file.path),
                        },
                        ..file
                    });
                    kept.head.files.extend(files);
                }
                kept.lists.insert(name);
            }
            kept.pages.push(id.to_string());
        }
        kept.head.files.sort_by(|a, b| a.path.cmp(&b.path));
        kept.head.files.dedup_by(|a, b| a.path == b.path);
        Ok(kept)
    }

    fn manifests(&self) -> ManifestManager {
        ManifestManager::new(self.layout.clone(), ChunkStore::new(self.layout.clone()))
    }

    fn keep_apps_only(&self, mark: &mut SpaceMark) -> Result<Removed, Why> {
        let space = mark.space_id.clone();
        self.delete_apps(mark, |app| !app.with_data && app.has_history)?;
        let kept = self.kept(&space)?;
        let manifests = self.manifests();
        let head = {
            let now = manifests.read_head(&space)?;
            match mark
                .facts
                .new_head
                .clone()
                .filter(|new| Some(new) == now.as_ref())
            {
                // It was cut off after this.
                Some(head) => {
                    self.passed.set(true);
                    head
                }
                None => {
                    let head = write_list(self.layout, &kept.head)?;
                    mark.facts.new_head = Some(head.clone());
                    mark.facts.apps_kept = kept.pages.len();
                    self.note_facts(mark)?;
                    (self.watch)(Step::ListWritten);
                    let lock = manifests.lock_head(&space)?;
                    let replaced = manifests.set_head_durably(&lock, &head);
                    let as_before = manifests.read_head(&space).is_ok_and(|is| is == now);
                    self.passed.set(replaced.is_ok() || !as_before);
                    replaced?;
                    (self.watch)(Step::HeadReplaced);
                    head
                }
            }
        };
        self.store.point_newest_snapshot_at(&space, &head)?;
        (self.watch)(Step::SnapshotPointed);
        self.durable_tx(|tx| {
            crate::memory_erase::note(tx, &space)?;
            Ok(erase_space_rows_except(tx, &space, &kept.pages)?)
        })?;
        crate::memory_erase::wake();
        (self.watch)(Step::RowsGone);
        self.remove_copies(mark)?;
        self.remove_old_lists(mark, &head, &kept.lists)?;
        remove_folder(&self.layout.workspace_templates_dir(&space))?;
        (self.watch)(Step::ImagesGone);
        Ok(Removed::Emptied {
            apps_kept: kept.pages.len(),
        })
    }

    fn remove_old_lists(
        &self,
        mark: &SpaceMark,
        head: &str,
        kept: &BTreeSet<String>,
    ) -> Result<(), Why> {
        let space = mark.space_id.as_str();
        let old: Vec<(String, MerkleManifest)> = lists_of(self.layout, space)?
            .into_iter()
            .filter(|(name, _)| name != head && !kept.contains(name))
            .collect();
        if old.is_empty() {
            return Ok(());
        }
        let lists: Vec<&MerkleManifest> = old.iter().map(|(_, list)| list).collect();
        let marks = super::marks_of_lists(self.store, space, Some(mark))?;
        note_lists(self.store, self.layout, &lists, &marks)?;
        (self.watch)(Step::Noted);
        for (name, _) in &old {
            std::fs::remove_file(self.layout.manifest_path(space, name))?;
            (self.watch)(Step::ListGone);
        }
        std::fs::File::open(self.layout.manifests_dir(space))?.sync_all()?;
        Ok(())
    }
}

fn remove_folder(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl Why {
    /// Why, in a word of the API.
    pub fn word(&self) -> &'static str {
        match self {
            Why::App { refusal, .. } | Why::Workspace(refusal) => match refusal {
                Refusal::NotSaved(reason) | Refusal::Unavailable(reason) => reason,
                Refusal::Busy | Refusal::InUse(_) => "busy",
                _ => Reason::StorageFailed.as_str(),
            },
            Why::CannotKeep { reason, .. } => reason,
            Why::InUse => "busy",
        }
    }
}

impl SqliteWorkflowStore {
    /// Whether a workspace is being emptied or deleted, or that was cut off: nothing may start,
    /// be published or be uploaded there (DS-R444).
    pub fn space_is_going(&self, space_id: &str) -> Result<bool, OrchestratorError> {
        Ok(space_is_going_in(&*self.pages_conn()?, space_id)?)
    }

    /// [`Self::space_is_going`] as an error that every route answers with 409.
    pub fn refuse_if_space_is_going(&self, space_id: &str) -> Result<(), OrchestratorError> {
        match self.space_is_going(space_id)? {
            true => Err(space_is_going_error()),
            false => Ok(()),
        }
    }

    /// 404 for a workspace that was deleted. Without its mark any more, its row is missing too.
    pub fn refuse_if_space_is_gone(&self, space_id: &str) -> Result<(), OrchestratorError> {
        let gone: bool = self.pages_conn()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM data_removals
                 WHERE space_id = ?1 AND kind = 'workspace' AND state = 'done')",
            [space_id],
            |r| r.get(0),
        )?;
        match gone {
            true => Err(OrchestratorError::NotFound("space not found".into())),
            false => Ok(()),
        }
    }

    /// The last step of a removal. An older mark of an emptying has done its work then.
    fn finish_space_removal(&self, mark: &SpaceMark) -> Result<(), OrchestratorError> {
        self.durably(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM data_removals
                 WHERE space_id = ?1 AND kind = 'emptied' AND state = 'done'",
                [&mark.space_id],
            )?;
            tx.execute(
                "UPDATE data_removals SET state = 'done' WHERE id = ?1",
                [mark.id],
            )?;
            tx.commit()
        })
    }

    /// Whether a workspace was emptied and not used since (DS-R438).
    pub(crate) fn is_emptied(
        &self,
        space_id: &str,
        last_active_at: i64,
    ) -> Result<bool, OrchestratorError> {
        let marks = space_marks_in(&*self.pages_conn()?, "space_id = ?1", space_id)?;
        Ok(marks.iter().any(|mark| {
            mark.done && !mark.is_workspace() && mark.facts.last_active_at >= last_active_at
        }))
    }
}

pub(crate) fn space_is_going_in(conn: &Connection, space_id: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM data_removals WHERE space_id = ?1 AND state = 'started'
             AND kind IN ('workspace', 'emptied'))",
        params![space_id],
        |r| r.get(0),
    )
}

pub(crate) fn space_is_going_error() -> OrchestratorError {
    OrchestratorError::Conflict(
        "this workspace is being emptied or deleted; nothing can start in it until that is done"
            .into(),
    )
}

/// What a press and the data routes answer then: 503 with the word [`DELETING`].
pub(crate) fn refuse_data_of(store: &SqliteWorkflowStore, space_id: &str) -> Result<(), Refusal> {
    match store.space_is_going(space_id)? {
        true => Err(Refusal::Unavailable(DELETING)),
        false => Ok(()),
    }
}
