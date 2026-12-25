//! The move of an app's data out of a workspace's saved files (HEAD) into its own history.
//!
//! The order is what makes a move that is cut off anywhere lose nothing: the history is made and
//! compared with HEAD, then the register row is forced to disk, and only then HEAD is written
//! without the folder. Until the row is on disk, HEAD and everything it names is untouched
//! (DS-R208).

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use vam_storage::{
    valid_component, Cause, ChunkStore, DataInput, DataLimits, Drive9Layout, E2fsImageIo, HeadLock,
    HistoryFile, HistoryStore, ImageLimits, ManifestFile, ManifestManager, MerkleManifest,
    VersionFacts,
};

use super::{histories, now_ms, overlaps, page_folder, saved_folder, AppPage, Reason, State};
use crate::workflow::SqliteWorkflowStore;

/// How often a move starts again because HEAD changed under it.
const MAX_TRIES: usize = 5;
/// The mode bits of a link in a manifest.
const LINK: u32 = 0o120_000;
const KIND: u32 = 0o170_000;

/// The moments a test can watch, or kill a move at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// What an earlier move left is cleared.
    Cleared,
    /// The folder's files are copied out of HEAD.
    Copied,
    /// The history has version 1.
    Created,
    /// Version 1 equals HEAD's files.
    Compared,
    /// `HEAD.lock` is held and HEAD is still the one that was copied.
    Locked,
    /// The row is forced to disk.
    Registered,
    /// HEAD without the folder is forced to disk.
    Cut,
}

impl Step {
    pub const ALL: [Step; 7] = [
        Step::Cleared,
        Step::Copied,
        Step::Created,
        Step::Compared,
        Step::Locked,
        Step::Registered,
        Step::Cut,
    ];
}

/// What happened to one app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub page_id: String,
    /// Relative to the workspace. Empty when the page could not be read.
    pub folder: String,
    /// The version it has now, or why it has no data set, or one that can't be read.
    pub result: Result<u64, Reason>,
}

/// What a move of a Space did. An app that already had its data set is not in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moved {
    pub apps: Vec<Outcome>,
}

/// The files a new app's data is taken from at a publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnFiles {
    /// A list of saved files.
    Manifest(String),
    /// A microVM turn commit's copy of the disk image.
    Image(PathBuf),
    /// A turn commit's copy of the data folders, for a folder that its list leaves out because an
    /// app's data was deleted there (DS-R334).
    Copy(PathBuf),
    /// The session has nothing saved.
    Nothing,
}

/// What HEAD has at a data folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InHead {
    /// The folder or one above it is a link.
    pub link: bool,
    pub files: bool,
}

/// Moves the data of a Space's apps. The caller holds the Space's write lock, and no machine works
/// in the Space (DS-R205).
pub struct Mover<'a> {
    store: &'a SqliteWorkflowStore,
    layout: &'a Drive9Layout,
    histories: HistoryStore,
    manifests: ManifestManager,
    chunks: ChunkStore,
    watch: &'a dyn Fn(Step),
}

/// The files of one folder in a manifest, by their path inside the folder.
type FolderFiles<'a> = BTreeMap<&'a str, &'a ManifestFile>;

fn is_link(file: &ManifestFile) -> bool {
    file.mode_permissions & KIND == LINK
}

/// What a version can hold of a folder: no links, no names that can't be plain file names (DS-R8).
fn folder_files<'a>(head: &'a MerkleManifest, folder: &str) -> FolderFiles<'a> {
    let prefix = format!("{}/", saved_folder(folder));
    head.files
        .iter()
        .filter(|f| !is_link(f))
        .filter_map(|f| Some((f.path.strip_prefix(&prefix)?, f)))
        .filter(|(rel, _)| rel.split('/').all(valid_component))
        .collect()
}

fn has_folder(head: &MerkleManifest, folder: &str) -> bool {
    let prefix = format!("{}/", saved_folder(folder));
    head.files.iter().any(|f| f.path.starts_with(&prefix))
}

/// Whether the folder or a folder above it is a link: no data set then (DS-R215).
pub(super) fn through_link(head: &MerkleManifest, folder: &str) -> bool {
    let folder = format!("{}/", saved_folder(folder));
    head.files
        .iter()
        .any(|f| is_link(f) && folder.starts_with(&format!("{}/", f.path)))
}

fn mode(file: &ManifestFile) -> u32 {
    match file.mode_permissions & 0o111 {
        0 => 0o644,
        _ => 0o755,
    }
}

/// Takes everything at or under one of `folders` (as the register names them) out of the manifest.
/// Answers whether there was something.
pub fn leave_out(manifest: &mut MerkleManifest, folders: &[String]) -> bool {
    let folders: Vec<String> = folders.iter().map(|f| saved_folder(f)).collect();
    manifest.leave_out(&folders)
}

impl<'a> Mover<'a> {
    pub fn new(store: &'a SqliteWorkflowStore, layout: &'a Drive9Layout) -> Self {
        Self::watched(store, layout, &|_| {})
    }

    /// A mover that tells `watch` about each step it has done.
    pub fn watched(
        store: &'a SqliteWorkflowStore,
        layout: &'a Drive9Layout,
        watch: &'a dyn Fn(Step),
    ) -> Self {
        let chunks = ChunkStore::new(layout.clone());
        Self {
            store,
            layout,
            histories: histories(layout),
            manifests: ManifestManager::new(layout.clone(), chunks.clone()),
            chunks,
            watch,
        }
    }

    /// Gives every published app with a data folder its data set, and takes the folders of all
    /// data sets out of HEAD. One app that can't be moved does not stop the others: its files
    /// stay in HEAD as they are (DS-R213).
    pub fn move_space(&self, space_id: &str) -> Result<Moved, Reason> {
        if self.store.is_degraded() {
            return Err(Reason::StorageFailed);
        }
        self.store
            .data_set_locks
            .with(space_id, || self.move_space_locked(space_id))
    }

    fn move_space_locked(&self, space_id: &str) -> Result<Moved, Reason> {
        self.finish_renames(space_id)?;
        self.finish_cuts(space_id)?;
        let mut moved = Moved::default();
        let mut taken: Vec<String> = self.folders(space_id)?;
        let with_row: Vec<String> = self
            .store
            .data_sets_in_space(space_id)?
            .into_iter()
            .map(|d| d.id)
            .collect();
        for page in self.store.apps_in_space(space_id)? {
            // Data that is being deleted is never moved first (DS-R325).
            if with_row.contains(&page.page_id)
                || self.store.started_removal(&page.page_id)?.is_some()
            {
                continue;
            }
            let folder = match page_folder(self.layout, &page) {
                Ok(Some(folder)) => folder,
                Ok(None) => continue,
                Err(reason) => {
                    moved.apps.push(Outcome {
                        page_id: page.page_id,
                        folder: String::new(),
                        result: Err(reason),
                    });
                    continue;
                }
            };
            let result = if taken.iter().any(|t| overlaps(t, &folder)) {
                Err(Reason::Overlap)
            } else {
                match self.move_app(&page, &folder) {
                    Ok(Some(version)) => Ok(version),
                    // A link: these stay ordinary files, as before.
                    Ok(None) => continue,
                    Err(reason) => Err(reason),
                }
            };
            // An unreadable history has its row all the same.
            if self.store.data_set_of_page(&page.page_id)?.is_some() {
                taken.push(folder.clone());
            }
            moved.apps.push(Outcome {
                page_id: page.page_id,
                folder,
                result,
            });
        }
        Ok(moved)
    }

    /// A publish writes the new version first and the new folder into the register second. When it
    /// was cut between the two, the row still has the old folder (DS-R246).
    fn finish_renames(&self, space_id: &str) -> Result<(), Reason> {
        let sets = self.store.data_sets_in_space(space_id)?;
        for page in self.store.apps_in_space(space_id)? {
            let Some(set) = sets.iter().find(|set| set.id == page.page_id) else {
                continue;
            };
            let Ok(Some(folder)) = page_folder(self.layout, &page) else {
                continue;
            };
            let mut others = sets.iter().filter(|other| other.id != set.id);
            if folder != set.folder && !others.any(|other| overlaps(&other.folder, &folder)) {
                self.store.set_data_set_folder(&set.id, &folder)?;
            }
        }
        Ok(())
    }

    fn folders(&self, space_id: &str) -> Result<Vec<String>, Reason> {
        let sets = self.store.data_sets_in_space(space_id)?;
        Ok(sets.into_iter().map(|d| d.folder).collect())
    }

    /// Takes the folders of the register and of deleted data out of HEAD, where a killed move or
    /// delete left one (DS-R211, DS-R334).
    pub fn finish_cuts(&self, space_id: &str) -> Result<(), Reason> {
        let mut folders = self.folders(space_id)?;
        folders.extend(self.store.marked_folders(space_id)?);
        if folders.is_empty() {
            return Ok(());
        }
        let lock = self.manifests.lock_head(space_id)?;
        let Some((hash, head)) = self.head(space_id)? else {
            return Ok(());
        };
        self.cut(&lock, &hash, head, &folders)
    }

    /// What HEAD has at a data folder.
    pub fn in_head(&self, space_id: &str, folder: &str) -> Result<InHead, Reason> {
        let head = self.head(space_id)?;
        let there =
            |has: &dyn Fn(&MerkleManifest) -> bool| head.as_ref().is_some_and(|(_, h)| has(h));
        Ok(InHead {
            link: there(&|head| through_link(head, folder)),
            files: there(&|head| has_folder(head, folder)),
        })
    }

    fn head(&self, space_id: &str) -> Result<Option<(String, MerkleManifest)>, Reason> {
        let Some(hash) = self.manifests.read_head(space_id)? else {
            return Ok(None);
        };
        let head = self.manifests.get_manifest(space_id, &hash)?;
        Ok(Some((hash, head)))
    }

    /// Step 7. The old list stays on disk with everything it names (DS-R212).
    fn cut(
        &self,
        lock: &HeadLock,
        hash: &str,
        mut head: MerkleManifest,
        folders: &[String],
    ) -> Result<(), Reason> {
        if leave_out(&mut head, folders) {
            head.parent_manifest_hash = Some(hash.to_string());
            let new = self.manifests.commit_manifest(&head)?;
            self.manifests.set_head_durably(lock, &new)?;
        }
        Ok(())
    }

    /// `None` when the folder is a link in HEAD.
    fn move_app(&self, page: &AppPage, folder: &str) -> Result<Option<u64>, Reason> {
        for _ in 0..MAX_TRIES {
            let head = self.head(&page.space_id)?;
            if head.as_ref().is_some_and(|(_, h)| through_link(h, folder)) {
                return Ok(None);
            }
            let hash = head.as_ref().map(|(hash, _)| hash.clone());
            let empty = MerkleManifest::new(page.space_id.clone(), None);
            let list = head.as_ref().map_or(&empty, |(_, h)| h);
            let ready = self.ready_history(page, folder, list, Cause::MovedIn)?;
            // From here to the end no upload can change HEAD (DS-R207).
            let lock = self.manifests.lock_head(&page.space_id)?;
            if self.manifests.read_head(&page.space_id)? != hash {
                continue;
            }
            (self.watch)(Step::Locked);
            let (state, reason) = match ready {
                Ok(_) => (State::Safe, None),
                Err(reason) => (State::Unreadable, Some(reason)),
            };
            self.store.add_data_set(page, folder, state, reason)?;
            self.tell_if_unreadable(page, state);
            (self.watch)(Step::Registered);
            if let Some((hash, head)) = head {
                // The row is on disk, so the next start finishes a cut that fails.
                if let Err(reason) = self.cut(&lock, &hash, head, &[folder.to_string()]) {
                    tracing::warn!(
                        page = %page.page_id,
                        reason = reason.as_str(),
                        "app data moved, its old copy is taken out at the next start"
                    );
                }
            }
            (self.watch)(Step::Cut);
            return ready.map(Some);
        }
        Err(Reason::Busy)
    }

    /// Makes sure the history of a page without a row holds what it must (DS-R210), and answers
    /// its newest version, or that it can't be read. An `Err` leaves everything as it was.
    fn ready_history(
        &self,
        page: &AppPage,
        folder: &str,
        head: &MerkleManifest,
        cause: Cause,
    ) -> Result<Result<u64, Reason>, Reason> {
        let work = Work::new(self.layout, &page.page_id)?;
        (self.watch)(Step::Cleared);
        let files = folder_files(head, folder);
        if self.histories.exists(&page.page_id) {
            match self.look_at(
                &page.page_id,
                &work,
                has_folder(head, folder).then_some(&files),
            ) {
                Ok(Found::Keep(version)) => return Ok(Ok(version)),
                Ok(Found::Older) => {
                    self.histories
                        .set_aside(&page.page_id, now_ms(), super::HISTORY_WAIT)?;
                }
                // An admin decides: it may hold newer data than HEAD.
                Err(reason) if reason.is_unreadable() => return Ok(Err(reason)),
                Err(reason) => return Err(reason),
            }
        }
        self.create(page, folder, head, cause, &work)?;
        Ok(Ok(1))
    }

    fn look_at(
        &self,
        id: &str,
        work: &Work,
        head: Option<&FolderFiles<'_>>,
    ) -> Result<Found, Reason> {
        let mut history = self.histories.open(id, super::HISTORY_WAIT)?;
        let versions = history.versions()?;
        let newest = versions.first().ok_or(Reason::Damaged)?.number;
        let target = work.path.join("found");
        history.rebuild(newest, &target)?;
        let equal = match head {
            // It may be the first version of a move that was cut off after HEAD was written.
            None => true,
            Some(files) if newest == 1 => self.equals(&mut history, &target, files)?,
            Some(_) => true,
        };
        let _ = fs::remove_dir_all(&target);
        Ok(if newest > 1 || equal {
            Found::Keep(newest)
        } else {
            Found::Older
        })
    }

    /// Gives an app that was just published its data set from the files it was published with
    /// (DS-R243). HEAD still holds what the session started with; the start after this one takes
    /// the folder out. The caller holds the Space's data lock. `None` when the folder is a link.
    pub fn from_a_turn(
        &self,
        page: &AppPage,
        folder: &str,
        files: &TurnFiles,
        known: bool,
    ) -> Result<Option<Result<u64, Reason>>, Reason> {
        if self
            .folders(&page.space_id)?
            .iter()
            .any(|other| overlaps(other, folder))
        {
            return Err(Reason::Overlap);
        }
        let cause = match known {
            true => Cause::MovedIn,
            false => Cause::NewApp,
        };
        let ready = match files {
            TurnFiles::Image(_) | TurnFiles::Copy(_) => {
                match self.ready_from_commit(page, folder, files, cause) {
                    Err(Reason::FolderReplaced) => return Ok(None),
                    ready => ready?,
                }
            }
            TurnFiles::Manifest(_) | TurnFiles::Nothing => {
                let list = match files {
                    TurnFiles::Manifest(hash) => {
                        self.manifests.get_manifest(&page.space_id, hash)?
                    }
                    _ => MerkleManifest::new(page.space_id.clone(), None),
                };
                if through_link(&list, folder) {
                    return Ok(None);
                }
                self.ready_history(page, folder, &list, cause)?
            }
        };
        let (state, reason) = match ready {
            Ok(_) => (State::Safe, None),
            Err(reason) => (State::Unreadable, Some(reason)),
        };
        // An upload looks at the register under the same lock (DS-R207).
        let _lock = self.manifests.lock_head(&page.space_id)?;
        self.store.add_data_set(page, folder, state, reason)?;
        self.tell_if_unreadable(page, state);
        Ok(Some(ready))
    }

    /// Presses are refused from now on, before any session could say so (DS-R336).
    fn tell_if_unreadable(&self, page: &AppPage, state: State) {
        if state == State::Unreadable {
            self.store.tell_about_app_data(&page.page_id, state);
        }
    }

    /// [`Mover::ready_history`] for a publish from a machine's image or a turn's copy. A lone
    /// version 1 is what an attempt before this one left; it is set aside and made again.
    fn ready_from_commit(
        &self,
        page: &AppPage,
        folder: &str,
        files: &TurnFiles,
        cause: Cause,
    ) -> Result<Result<u64, Reason>, Reason> {
        let id = &page.page_id;
        if self.histories.exists(id) {
            let mut history = match self.histories.open(id, super::HISTORY_WAIT) {
                Ok(history) => history,
                Err(e) => {
                    let reason = Reason::from(e);
                    return reason.is_unreadable().then_some(Err(reason)).ok_or(reason);
                }
            };
            match history.newest().map_err(Reason::from) {
                Ok(newest) if newest.number > 1 => return Ok(Ok(newest.number)),
                Ok(_) => {}
                Err(reason) if reason.is_unreadable() => return Ok(Err(reason)),
                Err(reason) => return Err(reason),
            }
            drop(history);
            self.histories
                .set_aside(id, now_ms(), super::HISTORY_WAIT)?;
        }
        self.create_from_commit(page, folder, files, cause)?;
        Ok(Ok(1))
    }

    fn create_from_commit(
        &self,
        page: &AppPage,
        folder: &str,
        files: &TurnFiles,
        cause: Cause,
    ) -> Result<(), Reason> {
        let io = E2fsImageIo::new();
        let limits = ImageLimits::from_env();
        let folder = saved_folder(folder);
        let input = match files {
            TurnFiles::Image(image) => DataInput::Image {
                io: &io,
                image,
                limits: &limits,
                folder: &folder,
            },
            TurnFiles::Copy(copy) if copy.is_dir() => DataInput::Folder {
                workspace: copy,
                folder: &folder,
            },
            _ => DataInput::Empty,
        };
        let create = |input: &DataInput<'_>, cause| {
            let facts = first_version(page, cause);
            self.histories
                .create(
                    &page.page_id,
                    input,
                    &NO_LIMITS,
                    &facts,
                    super::HISTORY_WAIT,
                )
                .map_err(Reason::from)
        };
        match create(&input, cause) {
            Err(Reason::FolderMissing) => create(&DataInput::Empty, Cause::NewApp)?,
            made => made?,
        };
        Ok(())
    }

    /// Writes the files a saved list has in `folder` under `to`, in place of what is there. The
    /// folder appears whole or not at all: a save may read it after a crash (DS-R246).
    pub fn copy_folder(
        &self,
        space_id: &str,
        manifest: &str,
        folder: &str,
        to: &Path,
    ) -> Result<(), Reason> {
        let list = self.manifests.get_manifest(space_id, manifest)?;
        let target = to.join(saved_folder(folder));
        let work = to.with_extension("filling");
        let missing_is_fine = |done: std::io::Result<()>| match done {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
        missing_is_fine(fs::remove_dir_all(&work))?;
        let (new, old) = (work.join("new"), work.join("old"));
        make_dir(&new)?;
        for (rel, file) in folder_files(&list, folder) {
            self.copy_file(file, &new.join(rel))?;
        }
        if let Some(parent) = target.parent() {
            make_dir(parent)?;
        }
        missing_is_fine(fs::rename(&target, &old))?;
        fs::rename(&new, &target)?;
        let _ = fs::remove_dir_all(&work);
        Ok(())
    }

    /// Writes the files a saved list has in `folder` under `to`, beside what is there.
    pub fn add_missing(
        &self,
        space_id: &str,
        manifest: &str,
        folder: &str,
        to: &Path,
    ) -> Result<(), Reason> {
        let list = self.manifests.get_manifest(space_id, manifest)?;
        let target = to.join(saved_folder(folder));
        for (rel, file) in folder_files(&list, folder) {
            let to = target.join(rel);
            if fs::symlink_metadata(&to).is_err() {
                self.copy_file(file, &to)?;
            }
        }
        Ok(())
    }

    /// Steps 2 to 4.
    fn create(
        &self,
        page: &AppPage,
        folder: &str,
        head: &MerkleManifest,
        cause: Cause,
        work: &Work,
    ) -> Result<(), Reason> {
        let files = folder_files(head, folder);
        let workspace = work.path.join("copy");
        let (input, facts) = if has_folder(head, folder) {
            let target = workspace.join(folder);
            make_dir(&target)?;
            for (rel, file) in &files {
                self.copy_file(file, &target.join(rel))?;
            }
            let input = DataInput::Folder {
                workspace: &workspace,
                folder,
            };
            (input, first_version(page, cause))
        } else {
            (DataInput::Empty, first_version(page, Cause::NewApp))
        };
        (self.watch)(Step::Copied);
        // The limits bind presses only (DS-R239).
        self.histories.create(
            &page.page_id,
            &input,
            &NO_LIMITS,
            &facts,
            super::HISTORY_WAIT,
        )?;
        (self.watch)(Step::Created);
        let mut history = self.histories.open(&page.page_id, super::HISTORY_WAIT)?;
        let target = work.path.join("check");
        history.rebuild(1, &target)?;
        if !self.equals(&mut history, &target, &files)? {
            return Err(Reason::NotEqual);
        }
        (self.watch)(Step::Compared);
        Ok(())
    }

    /// Writes one file of HEAD to `to`. Every chunk is checked against its name.
    fn copy_file(&self, file: &ManifestFile, to: &Path) -> Result<(), Reason> {
        if let Some(parent) = to.parent() {
            make_dir(parent)?;
        }
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)?;
        let mut size = 0u64;
        for chunk in &file.chunks {
            let bytes = self.chunks.get_chunk(chunk)?;
            size += bytes.len() as u64;
            out.write_all(&bytes)?;
        }
        if size != file.size_bytes {
            return Err(Reason::ReadFailed);
        }
        out.set_permissions(fs::Permissions::from_mode(mode(file)))?;
        Ok(())
    }

    /// Whether version 1, rebuilt at `rebuilt`, has exactly HEAD's names, rights, sizes and bytes
    /// (DS-R206).
    fn equals(
        &self,
        history: &mut HistoryFile,
        rebuilt: &Path,
        files: &FolderFiles<'_>,
    ) -> Result<bool, Reason> {
        let (_, has) = history.files(1)?;
        let same_list = has.len() == files.len()
            && has
                .iter()
                .zip(files)
                .all(|(h, (rel, f))| h.path == *rel && h.size == f.size_bytes && h.mode == mode(f));
        if !same_list {
            return Ok(false);
        }
        for (rel, file) in files {
            let mut content = fs::File::open(rebuilt.join(rel))?;
            let mut have = Vec::new();
            for chunk in &file.chunks {
                let want = self.chunks.get_chunk(chunk)?;
                have.resize(want.len(), 0);
                match content.read_exact(&mut have) {
                    Ok(()) if have == want => {}
                    Ok(()) => return Ok(false),
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                    Err(e) => return Err(e.into()),
                }
            }
            if content.read(&mut [0])? != 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn first_version(page: &AppPage, cause: Cause) -> VersionFacts {
    VersionFacts {
        at_ms: now_ms(),
        cause,
        who: "vam".to_string(),
        press: None,
        app_version: Some(page.version.to_string()),
    }
}

/// What a history without a row turned out to be.
enum Found {
    /// It holds the app's data. Its newest version.
    Keep(u64),
    /// Only version 1, and HEAD has other data: HEAD went on after a move that was cut off.
    Older,
}

pub(crate) const NO_LIMITS: DataLimits = DataLimits {
    max_bytes: u64::MAX,
    max_entries: u64::MAX,
};

/// A folder of our own under `data-sets/work/`. Dropping it removes it; a killed move leaves it to
/// the next one of the same page.
struct Work {
    path: PathBuf,
}

impl Work {
    fn new(layout: &Drive9Layout, page_id: &str) -> Result<Self, Reason> {
        let path = layout.data_sets_dir().join("work").join(page_id);
        match fs::remove_dir_all(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        make_dir(&path)?;
        Ok(Self { path })
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_dir(path: &Path) -> Result<(), Reason> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    Ok(())
}
