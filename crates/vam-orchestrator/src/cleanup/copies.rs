//! One workspace: its old saved file lists, disk images, disk copies and set-aside histories
//! (DS-R413, DS-R417 to R421, DS-R423, DS-R430).

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use vam_storage::app_data_state::saved_folder;
use vam_storage::{
    lists_of, names_in, ChunkStore, HeadLock, ManifestFile, ManifestManager, MerkleManifest,
    TEMPLATE_SUFFIX,
};

use super::items::{self, Kind};
use super::moved::{Moved, View};
use super::pieces::MarkFiles;
use super::{evidence, note_lists, sync, Cleaned, Cleaner, Step, WAIT_MS};
use crate::data_sets::removals::{older_folders, Removal};
use crate::data_sets::{histories, page_folder, Reason, State, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::page_data::turn::{hold_if_free, Held};

/// Whether an app's newest version can be relied on, so that older copies may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Health {
    Good,
    /// The old copy may be the only good one.
    Bad,
    /// It could not be looked at now.
    Unknown,
}

/// An app of the workspace and every folder its data was ever in, as file lists name them.
pub(super) struct App {
    pub page_id: String,
    /// The folder of its register row and the one its published version names.
    pub current: Vec<String>,
    pub folders: Vec<String>,
    pub has_row: bool,
    pub unreadable: bool,
    /// Somebody deleted its data: its old copies are not wanted (DS-R413).
    pub marked: bool,
    /// Unix seconds.
    pub created_at: i64,
    pub health: RefCell<Option<Health>>,
}

/// A workspace, or a background agent's copy of it, that nobody else works in.
struct Tree {
    space_id: String,
    _held: Held,
    lock: HeadLock,
    /// HEAD, which was read under its lock and has its list.
    head: String,
    /// When it was made, for a background copy.
    copied_at: Option<i64>,
}

/// What becomes of a list.
enum Fate {
    Remove,
    /// Another one with only these files takes its place.
    Replace(MerkleManifest),
}

fn is_in(file: &ManifestFile, folders: &[String]) -> bool {
    vam_storage::at_or_under_any(&file.path, folders)
}

pub(super) fn has_any(list: &MerkleManifest, folders: &[String]) -> bool {
    list.files.iter().any(|file| is_in(file, folders))
}

pub(super) fn unreadable_list(e: vam_storage::Drive9Error) -> OrchestratorError {
    OrchestratorError::Core(format!("a workspace's files can't be read: {e}"))
}

impl Cleaner<'_> {
    /// Cleans one workspace with its background copies. What fails is logged and tried again. A
    /// mark whose places are all empty is added to `clear`.
    pub(super) fn clean_space(
        &self,
        space_id: &str,
        done: &mut Cleaned,
        clear: &mut BTreeSet<i64>,
    ) {
        match self.clean_space_or_fail(space_id, done, clear) {
            Ok(true) => {}
            Ok(false) => {
                done.kept("in_use");
                done.in_use.insert(space_id.to_string());
            }
            Err(e) => {
                tracing::error!(space_id, "a workspace was not cleaned up: {e}");
                done.kept("failed");
                done.in_use.insert(space_id.to_string());
            }
        }
    }

    /// Answers false when the workspace is in use.
    fn clean_space_or_fail(
        &self,
        space_id: &str,
        done: &mut Cleaned,
        clear: &mut BTreeSet<i64>,
    ) -> Result<bool, OrchestratorError> {
        let store = self.store;
        // Holding a workspace would make its folder again.
        let exists = self.layout.workspace_dir(space_id).exists();
        let held = match exists {
            true => hold_if_free(store, self.layout, self.queues, space_id)?,
            false => None,
        };
        // An app's own place has no HEAD before its first press: nothing is wrong with it.
        let bare = exists && self.is_bare_place(space_id)?;
        // A machine that sleeps was made from the files of its time (DS-R259).
        if exists && (held.is_none() || crate::suspend::sleeps_in(store, space_id)?) {
            return Ok(false);
        }
        // Read again now that nobody can begin one: a delete that has begun is finished first, by
        // those who finish deletes (DS-R443).
        let marks = store.removals_in_space(space_id)?;
        let space_marks = store.space_marks_of(space_id)?;
        if marks.iter().any(|m| !m.done) || space_marks.iter().any(|m| !m.done) {
            done.kept("deleting");
            return Ok(true);
        }
        let deleted = space_marks.iter().any(|m| m.is_workspace());
        let apps = self.apps(space_id, &marks)?;
        let moved = self.moved_apps(space_id, &marks)?;
        let moved_deleted = moved.iter().any(|m| m.deleted);

        let copies: Vec<String> = {
            let conn = store.pages_conn()?;
            crate::background::copies_of(&conn, space_id)?
        };
        let copies: Vec<String> = copies
            .into_iter()
            .filter(|copy| self.layout.workspace_dir(copy).exists())
            .collect();

        let mut trees = Vec::new();
        let mut all_held = true;
        // Held to the end also when there is no tree of files to look at.
        let mut kept_hold = None;
        let tree = match held {
            Some(held) if bare => {
                kept_hold = Some(held);
                None
            }
            held => held.map(|held| self.tree(space_id, held)).transpose()?,
        };
        match tree {
            Some(Ok(tree)) => trees.push(tree),
            // Nothing saved: what else a place keeps is cleaned as in any workspace.
            None if bare => {
                self.clean_images(space_id, "", true, done)?;
            }
            none => {
                // Without a good HEAD nobody knows what to keep (DS-R419).
                if exists {
                    done.kept("no_head");
                } else {
                    items::forget_gone(store, Kind::List, space_id, &[])?;
                }
                self.clean_copies_of_disk(space_id, &marks, &moved, deleted, done)?;
                // A copy's files could still be written back.
                if copies.is_empty() && !self.anything_left(space_id, &[], &marks, &apps, &moved)? {
                    clear.extend(marks.iter().map(|m| m.id));
                    if !exists {
                        let whole = space_marks.iter().filter(|m| m.is_workspace());
                        clear.extend(whole.map(|m| m.id));
                    }
                }
                if !exists {
                    self.drop_links(space_id)?;
                }
                drop(none);
                return Ok(true);
            }
        }
        for copy in &copies {
            let held = hold_if_free(store, self.layout, self.queues, copy)?;
            match held.map(|held| self.tree(copy, held)).transpose()? {
                Some(Ok(mut tree)) => {
                    tree.copied_at = self.copied_at(copy)?;
                    trees.push(tree);
                }
                _ => all_held = false,
            }
        }
        if !all_held {
            done.kept("copy_in_use");
        }

        self.clean_lists(&trees, &marks, &apps, &moved, done)?;
        let all_images =
            !marks.is_empty() || moved_deleted || moved.iter().any(|m| !m.marks.is_empty());
        for tree in &trees {
            self.clean_images(&tree.space_id, &tree.head, all_images, done)?;
        }
        self.clean_copies_of_disk(space_id, &marks, &moved, false, done)?;
        self.clean_set_aside(&apps, done)?;
        self.clean_work(space_id, &apps, &copies);
        if all_held && !self.anything_left(space_id, &copies, &marks, &apps, &moved)? {
            clear.extend(marks.iter().map(|m| m.id));
        }
        self.drop_links(space_id)?;
        drop(kept_hold);
        Ok(true)
    }

    fn is_bare_place(&self, space_id: &str) -> Result<bool, OrchestratorError> {
        let head = self.manifests().read_head(space_id);
        Ok(self.store.is_app_place(space_id)? && head.map_err(unreadable_list)?.is_none())
    }

    /// The workspace with `HEAD.lock` and a HEAD whose list can be read. The hold comes back when
    /// there is none.
    fn tree(&self, space_id: &str, held: Held) -> Result<Result<Tree, Held>, OrchestratorError> {
        let manifests = self.manifests();
        let lock = manifests.lock_head(space_id).map_err(unreadable_list)?;
        let head = manifests.read_head(space_id).ok().flatten();
        let head = head.filter(|head| manifests.get_manifest(space_id, head).is_ok());
        Ok(match head {
            Some(head) => Ok(Tree {
                space_id: space_id.to_string(),
                _held: held,
                lock,
                head,
                copied_at: None,
            }),
            None => {
                tracing::warn!(space_id, "a workspace without a good HEAD is left alone");
                Err(held)
            }
        })
    }

    pub(super) fn manifests(&self) -> ManifestManager {
        ManifestManager::new(self.layout.clone(), ChunkStore::new(self.layout.clone()))
    }

    fn apps(&self, space_id: &str, marks: &[Removal]) -> Result<Vec<App>, OrchestratorError> {
        let sets = self.store.data_sets_in_space(space_id)?;
        let mut apps = Vec::new();
        for page in self.store.apps_in_space(space_id)? {
            let set = sets.iter().find(|set| set.id == page.page_id);
            // Without knowing its folder, everything of the app may be its data.
            let published = page_folder(self.layout, &page)
                .unwrap_or_else(|_| page.path.rsplit_once('/').map(|(app, _)| app.to_string()));
            let mut current: Vec<String> = published.into_iter().collect();
            current.extend(set.map(|set| set.folder.clone()));
            let row = self.store.get_page_any_owner(&page.page_id)?;
            let mut folders = current.clone();
            if let Some(row) = &row {
                folders.extend(older_folders(self.store, self.layout, row, ""));
            }
            apps.push(App {
                marked: marks.iter().any(|mark| mark.page_id == page.page_id),
                created_at: row.map_or(0, |row| row.created_at),
                current: as_saved(current),
                folders: as_saved(folders),
                has_row: set.is_some(),
                unreadable: set.is_some_and(|set| set.state == State::Unreadable),
                health: RefCell::new(None),
                page_id: page.page_id,
            });
        }
        Ok(apps)
    }

    /// Whether an app's history can stand in for old copies. The newest version's blocks are all
    /// read, once in a pass (DS-R417).
    fn health(&self, app: &App) -> Health {
        *app.health
            .borrow_mut()
            .get_or_insert_with(|| self.look_at_health(app))
    }

    fn look_at_health(&self, app: &App) -> Health {
        if app.marked {
            return Health::Good;
        }
        // Not moved, its move failed, or it overlaps another app (DS-R413).
        if !app.has_row || app.unreadable {
            return Health::Bad;
        }
        let look = || -> Result<bool, Reason> {
            let mut history = histories(self.layout).open(&app.page_id, HISTORY_WAIT)?;
            history.check_newest()?;
            for version in history.versions()? {
                if !history.files(version.number)?.1.is_empty() {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        match look() {
            Ok(true) => Health::Good,
            // It never had a file, and the caller has found some of it in a list.
            Ok(false) => Health::Bad,
            Err(reason) => {
                self.note_unreadable(&app.page_id, reason);
                match reason.is_unreadable() {
                    true => Health::Bad,
                    false => Health::Unknown,
                }
            }
        }
    }

    // ---- file lists ----------------------------------------------------------------------------

    fn clean_lists(
        &self,
        trees: &[Tree],
        marks: &[Removal],
        apps: &[App],
        moved: &[Moved],
        done: &mut Cleaned,
    ) -> Result<(), OrchestratorError> {
        let in_use = self.lists_in_use()?;
        for tree in trees {
            let space = tree.space_id.as_str();
            let mut due: Vec<(String, MerkleManifest, Fate)> = Vec::new();
            let all = lists_of(self.layout, space).map_err(unreadable_list)?;
            let names: Vec<String> = all.iter().map(|(name, _)| name.clone()).collect();
            items::forget_gone(self.store, Kind::List, space, &names)?;
            let noted: HashSet<String> = items::names(self.store, Kind::List, space)?
                .into_iter()
                .collect();
            for (name, list) in all {
                // A published page's list goes with its version.
                if name.starts_with(crate::page_publish::MANIFEST_PREFIX) || name == tree.head {
                    continue;
                }
                let view = View::new(apps, marks, moved, |at| match tree.copied_at {
                    Some(copied) => copied <= at,
                    None => list.made_not_after(at),
                });
                let known = view.known();
                // It stays noted when the name of its folder is no longer known.
                if !has_any(&list, &known) && !noted.contains(&name) {
                    continue;
                }
                let now = self.counted.ms;
                let since = items::first_seen(self.store, Kind::List, space, &name, now)?;
                if in_use.contains(&name) {
                    done.kept("list_in_use");
                    continue;
                }
                if view.is_being_deleted(&list) {
                    done.kept("deleting");
                    continue;
                }
                if !view.has_deleted(&list) && now - since < WAIT_MS {
                    done.kept("waiting");
                    continue;
                }
                if let Some(fate) = self.fate(&list, &view.apps, &known, done) {
                    due.push((name, list, fate));
                }
            }
            if !due.is_empty() {
                let since_the_move = moved.iter().flat_map(|m| &m.marks);
                let marks: Vec<&Removal> = marks.iter().chain(since_the_move).collect();
                self.remove_lists(tree, &marks, due, done)?;
            }
        }
        Ok(())
    }

    /// What to do with a list that is due. `None`: it stays for now.
    fn fate(
        &self,
        list: &MerkleManifest,
        apps: &[&App],
        known: &[String],
        done: &mut Cleaned,
    ) -> Option<Fate> {
        let mut only_copy: Vec<String> = Vec::new();
        for app in apps.iter().filter(|app| has_any(list, &app.folders)) {
            match self.health(app) {
                Health::Good => {}
                Health::Bad => only_copy.extend(app.folders.clone()),
                Health::Unknown => {
                    done.kept("not_checked");
                    return None;
                }
            }
        }
        if only_copy.is_empty() {
            return Some(Fate::Remove);
        }
        done.kept("only_copy");
        let is_due = |file: &ManifestFile| is_in(file, known) && !is_in(file, &only_copy);
        if !list.files.iter().any(is_due) {
            return None;
        }
        let mut rest = list.clone();
        rest.files.retain(|file| is_in(file, &only_copy));
        Some(Fate::Replace(rest))
    }

    /// Removes lists in an order that loses nothing when it is cut: what stays is on disk before
    /// anything goes (DS-R419, DS-R424).
    fn remove_lists(
        &self,
        tree: &Tree,
        marks: &[&Removal],
        due: Vec<(String, MerkleManifest, Fate)>,
        done: &mut Cleaned,
    ) -> Result<(), OrchestratorError> {
        let space = tree.space_id.as_str();
        let lists: Vec<&MerkleManifest> = due.iter().map(|(_, list, _)| list).collect();
        let marks: Vec<MarkFiles> = marks
            .iter()
            .map(|mark| MarkFiles::In(mark.id, folders_of(mark)))
            .collect();
        note_lists(self.store, self.layout, &lists, &marks)?;
        (self.watch)(Step::Noted);
        for (name, _, fate) in &due {
            if let Fate::Replace(rest) = fate {
                let since = self.first_seen_of_list(space, name)?;
                let new = write_list(self.layout, rest)?;
                let conn = self.store.pages_conn()?;
                items::note_in(&conn, Kind::List, space, &new, since)?;
                drop(conn);
                (self.watch)(Step::Replaced);
            }
        }
        let manifests = self.manifests();
        manifests
            .set_head_durably(&tree.lock, &tree.head)
            .map_err(unreadable_list)?;
        (self.watch)(Step::HeadOnDisk);
        self.store.point_newest_snapshot_at(space, &tree.head)?;
        (self.watch)(Step::SnapshotPointed);
        for (name, _, _) in &due {
            std::fs::remove_file(self.layout.manifest_path(space, name))?;
            done.removed("lists", 1);
            (self.watch)(Step::ListRemoved);
        }
        sync(&self.layout.manifests_dir(space))?;
        for (name, _, _) in &due {
            items::forget(self.store, Kind::List, space, name)?;
        }
        Ok(())
    }

    fn first_seen_of_list(&self, space: &str, name: &str) -> Result<i64, OrchestratorError> {
        items::first_seen(self.store, Kind::List, space, name, self.counted.ms)
    }

    /// The lists that something other than HEAD needs (DS-R418). Whatever looks like the name of
    /// one counts, in a run that isn't over, a background job, a sleeping machine or a session.
    fn lists_in_use(&self) -> Result<HashSet<String>, OrchestratorError> {
        let mut in_use = HashSet::new();
        let over = serde_json::json!(crate::receipt::TERMINAL_STATES).to_string();
        let sessions = {
            let conn = self.store.pages_conn()?;
            let mut stmt = conn.prepare("SELECT session_id FROM sessions")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            let rows: Vec<String> = rows.collect::<rusqlite::Result<_>>()?;
            for sql in [
                "SELECT tc.manifest_hash FROM turn_commits tc
                 LEFT JOIN runs r ON r.run_id = tc.run_id
                 WHERE r.state IS NULL OR r.state NOT IN (SELECT value FROM json_each(?1))",
                "SELECT workspace_head FROM run_suspend WHERE ?1 <> ''",
                "SELECT active_manifest_hash FROM sessions
                 WHERE active_manifest_hash IS NOT NULL
                   AND observed_state NOT IN ('TERMINATED', 'FAILED') AND ?1 <> ''",
            ] {
                let mut stmt = conn.prepare(sql)?;
                let names = stmt.query_map([&over], |r| r.get::<_, String>(0))?;
                for name in names {
                    evidence::hex_names(name?.as_bytes(), &mut |name| {
                        in_use.insert(name.to_string());
                    });
                }
            }
            let mut stmt = conn.prepare(
                "SELECT copy_space_id, state, base_manifest, COALESCE(changed_files, ''),
                        COALESCE(conflicts, '') FROM background_jobs",
            )?;
            let mut rows_of_jobs = stmt.query([])?;
            while let Some(row) = rows_of_jobs.next()? {
                let (copy, state): (String, String) = (row.get(0)?, row.get(1)?);
                let open = ["running", "review", "applying", "failed"].contains(&state.as_str());
                if !open && !self.layout.workspace_dir(&copy).exists() {
                    continue;
                }
                for column in 2..5 {
                    let text: String = row.get(column)?;
                    evidence::hex_names(text.as_bytes(), &mut |name| {
                        in_use.insert(name.to_string());
                    });
                }
            }
            rows
        };
        for session in sessions {
            let state = self.layout.session_dir(&session).join("app-data.json");
            match std::fs::read(state) {
                Ok(bytes) => evidence::hex_names(&bytes, &mut |name| {
                    in_use.insert(name.to_string());
                }),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(in_use)
    }

    // ---- disk images, disk copies and set-aside histories --------------------------------------

    /// Removes disk images that no start would use for today's HEAD, or all of them (DS-R420).
    fn clean_images(
        &self,
        space_id: &str,
        head: &str,
        all: bool,
        done: &mut Cleaned,
    ) -> Result<(), OrchestratorError> {
        let dir = self.layout.workspace_templates_dir(space_id);
        let of_head = format!("{head}_");
        for name in names_in(&dir).map_err(unreadable_list)? {
            let usable = name.starts_with(&of_head) && name.ends_with(TEMPLATE_SUFFIX);
            if all || !usable {
                done.bytes += remove_file(&dir.join(name))?.unwrap_or(0);
                done.removed("disk_images", 1);
                (self.watch)(Step::ImageRemoved);
            }
        }
        Ok(())
    }

    /// The disk copies of snapshots made through the API. Their `meta.json` stays: it is all that
    /// a restore reads (DS-R421). A deleted app that moved out takes only those from before its
    /// move without the wait (team-apps TA-R18).
    fn clean_copies_of_disk(
        &self,
        space_id: &str,
        marks: &[Removal],
        moved: &[Moved],
        deleted: bool,
        done: &mut Cleaned,
    ) -> Result<(), OrchestratorError> {
        let there = self.disk_copies(space_id)?;
        let names: Vec<String> = there.iter().map(|(name, _)| name.clone()).collect();
        items::forget_gone(self.store, Kind::DiskCopy, space_id, &names)?;
        for (name, path) in there {
            let now = self.counted.ms;
            let since = items::first_seen(self.store, Kind::DiskCopy, space_id, &name, now)?;
            let of_deleted_app = moved
                .iter()
                .any(|m| m.deleted && self.disk_copy_is_from_before(&name, m.link.made_at));
            if marks.is_empty() && !deleted && !of_deleted_app && now - since < WAIT_MS {
                done.kept("waiting");
                continue;
            }
            done.bytes += remove_file(&path)?.unwrap_or(0);
            items::forget(self.store, Kind::DiskCopy, space_id, &name)?;
            done.removed("disk_copies", 1);
            (self.watch)(Step::DiskCopyRemoved);
        }
        Ok(())
    }

    /// Whether a disk copy was made at or before this second. In doubt it was.
    pub(super) fn disk_copy_is_from_before(&self, id: &str, second: i64) -> bool {
        #[derive(serde::Deserialize)]
        struct Meta {
            created_at: i64,
        }
        let meta = std::fs::read(self.places.snapshots.join(id).join("meta.json")).ok();
        let meta: Option<Meta> = meta.and_then(|m| serde_json::from_slice(&m).ok());
        meta.is_none_or(|meta| meta.created_at <= second)
    }

    pub(super) fn disk_copies(
        &self,
        space_id: &str,
    ) -> Result<Vec<(String, PathBuf)>, OrchestratorError> {
        #[derive(serde::Deserialize)]
        struct Meta {
            workspace_id: String,
        }
        let mut found = Vec::new();
        for id in names_in(&self.places.snapshots).map_err(unreadable_list)? {
            let dir = self.places.snapshots.join(&id);
            let disk = dir.join("disk.ext4");
            if !disk.exists() {
                continue;
            }
            // One whose workspace isn't known stays.
            let meta = std::fs::read(dir.join("meta.json")).ok();
            let meta: Option<Meta> = meta.and_then(|m| serde_json::from_slice(&m).ok());
            if meta.is_some_and(|meta| meta.workspace_id == space_id) {
                found.push((id, disk));
            }
        }
        Ok(found)
    }

    /// Histories that were set aside, once the app's own history is known to be good (DS-R423).
    fn clean_set_aside(&self, apps: &[App], done: &mut Cleaned) -> Result<(), OrchestratorError> {
        let dir = self.layout.data_sets_dir();
        let all = names_in(&dir).map_err(unreadable_list)?;
        for app in apps {
            let prefix = format!("{}.aside-", app.page_id);
            let there: Vec<String> = all
                .iter()
                .filter(|name| name.starts_with(&prefix))
                .cloned()
                .collect();
            items::forget_gone(self.store, Kind::Aside, &app.page_id, &there)?;
            for name in there {
                let now = self.counted.ms;
                let since = items::first_seen(self.store, Kind::Aside, &app.page_id, &name, now)?;
                if now - since < WAIT_MS {
                    done.kept("waiting");
                    continue;
                }
                if !self.newest_is_good(app) {
                    done.kept("only_copy");
                    continue;
                }
                done.bytes += remove_file(&dir.join(&name))?.unwrap_or(0);
                sync(&dir)?;
                items::forget(self.store, Kind::Aside, &app.page_id, &name)?;
                done.removed("set_aside", 1);
                (self.watch)(Step::AsideRemoved);
            }
        }
        Ok(())
    }

    fn newest_is_good(&self, app: &App) -> bool {
        if !app.has_row || app.unreadable {
            return false;
        }
        let checked = histories(self.layout)
            .open(&app.page_id, HISTORY_WAIT)
            .and_then(|mut history| history.check_newest());
        match checked {
            Ok(_) => true,
            Err(e) => {
                self.note_unreadable(&app.page_id, e.into());
                false
            }
        }
    }

    /// What a killed move or copy left: nobody else works here now.
    fn clean_work(&self, space_id: &str, apps: &[App], copies: &[String]) {
        let work = self.layout.data_sets_dir().join("work");
        let names = apps.iter().map(|app| &app.page_id).chain(copies);
        for name in names {
            match std::fs::remove_dir_all(work.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!(space_id, "a work folder was not removed: {e}");
                }
                _ => {}
            }
        }
    }

    // ---- marks ---------------------------------------------------------------------------------

    /// Whether a place still has, or could write back, what the marks name (DS-R430). HEAD doesn't
    /// count, nor a list under a folder that another app has now.
    fn anything_left(
        &self,
        space_id: &str,
        copies: &[String],
        marks: &[Removal],
        apps: &[App],
        moved: &[Moved],
    ) -> Result<bool, OrchestratorError> {
        let mut spaces = vec![space_id.to_string()];
        spaces.extend(copies.iter().cloned());
        let head = self.manifests().read_head(space_id).ok().flatten();
        for space in &spaces {
            let copied_at = match space == space_id {
                true => None,
                false => self.copied_at(space)?,
            };
            let images = self.layout.workspace_templates_dir(space);
            if !names_in(&images).map_err(unreadable_list)?.is_empty() {
                return Ok(true);
            }
            for (name, list) in lists_of(self.layout, space).map_err(unreadable_list)? {
                let is_head = space == space_id && Some(&name) == head.as_ref();
                if is_head || name.starts_with(crate::page_publish::MANIFEST_PREFIX) {
                    continue;
                }
                let view = View::new(apps, marks, moved, |at| match copied_at {
                    Some(copied) => copied <= at,
                    None => list.made_not_after(at),
                });
                let holds = |m: &&Removal| has_any(&list, &folders_of(m)) && !view.is_taken_over(m);
                if view.marks.iter().any(holds) {
                    return Ok(true);
                }
            }
        }
        if !self.disk_copies(space_id)?.is_empty() {
            return Ok(true);
        }
        let conn = self.store.pages_conn()?;
        let mut stmt = conn.prepare("SELECT session_id FROM sessions WHERE workspace_id = ?1")?;
        for space in &spaces {
            let ids = stmt.query_map([space], |r| r.get::<_, String>(0))?;
            for id in ids {
                if self.layout.session_dir(&id?).exists() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// Writes a list and forces it, its pieces and their folders to disk.
pub(crate) fn write_list(
    layout: &vam_storage::Drive9Layout,
    list: &MerkleManifest,
) -> Result<String, OrchestratorError> {
    let name = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()))
        .commit_manifest(list)
        .map_err(unreadable_list)?;
    let mut folders = BTreeSet::new();
    for piece in list.files.iter().flat_map(|file| &file.chunks) {
        let path = layout.chunk_path(piece);
        match sync(&path) {
            // It was damaged before. The rest is kept all the same.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            synced => synced?,
        }
        folders.extend(path.parent().map(PathBuf::from));
    }
    let path = layout.manifest_path(&list.workspace_id, &name);
    sync(&path)?;
    folders.extend(path.parent().map(PathBuf::from));
    for folder in folders.iter().filter(|folder| folder.exists()) {
        sync(folder)?;
    }
    Ok(name)
}

fn as_saved(mut folders: Vec<String>) -> Vec<String> {
    folders.retain(|folder| !folder.is_empty());
    folders.sort();
    folders.dedup();
    folders.iter().map(|folder| saved_folder(folder)).collect()
}

/// Every folder the deleted data was in, as file lists name them.
pub(crate) fn folders_of(mark: &Removal) -> Vec<String> {
    let mut folders = mark.older_folders.clone();
    folders.push(mark.folder.clone());
    as_saved(folders)
}

/// Removes a file and answers its size. `None` when it was gone.
pub(super) fn remove_file(path: &std::path::Path) -> std::io::Result<Option<u64>> {
    let gone = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(e),
    };
    let bytes = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta.len(),
        Err(e) => return gone(e),
    };
    std::fs::remove_file(path).map_or_else(gone, |()| Ok(Some(bytes)))
}
