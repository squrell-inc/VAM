//! The old saves of apps that moved into their own place (team-apps TA-R18).
//!
//! The workspace that an app left, and the background copies made there before, may still hold its
//! data in saved file lists. The register names them no more, so the link in `app_copies` does.
//! For a list from before the move the app counts as one of the workspace's; for one from after
//! it, what lies in its old `data/` is an ordinary file.
//!
//! A list is from before the move when it was made at or before the second of the move. A copy is
//! judged as a whole, by when it was made: its later lists hold what it got at its start.

use std::cell::RefCell;
use std::collections::BTreeSet;

use rusqlite::{params, OptionalExtension};
use vam_storage::{lists_of, MerkleManifest};

use super::copies::{folders_of, has_any, unreadable_list, App};
use super::Cleaner;
use crate::app_place::Link;
use crate::data_sets::removals::Removal;
use crate::data_sets::{overlaps, saved_folder, State};
use crate::error::OrchestratorError;

#[cfg(test)]
mod tests;

/// An app that moved out of the workspace that is being cleaned.
pub(super) struct Moved {
    pub link: Link,
    /// The app as if it were still here: its history, and the one folder its data was in.
    pub app: App,
    /// The app or its data was deleted: its old saves go now.
    pub deleted: bool,
    /// A delete of it is not finished, and may still be taken back.
    pub deleting: bool,
    /// The marks of deletes of this app since the move. They are the place's, and the pieces of
    /// old saves wait for them too.
    pub marks: Vec<Removal>,
    /// Marks of this workspace that are older than the move and name the app's folder: an app
    /// that was there before it. A list from after the move is not theirs.
    before: BTreeSet<i64>,
}

/// What one saved list is judged by.
pub(super) struct View<'a> {
    pub apps: Vec<&'a App>,
    pub marks: Vec<&'a Removal>,
    /// Those that moved after the list was made.
    pub moved: Vec<&'a Moved>,
}

impl<'a> View<'a> {
    /// The view of a list that is older than the move of an app where `is_old` says so of the
    /// second of that move.
    pub fn new(
        apps: &'a [App],
        marks: &'a [Removal],
        moved: &'a [Moved],
        is_old: impl Fn(i64) -> bool,
    ) -> Self {
        let (old, new): (Vec<_>, Vec<_>) = moved.iter().partition(|m| is_old(m.link.made_at));
        // An app that came to the folder after the move has nothing in a list from before it.
        let came_later = |app: &&App| {
            old.iter().any(|m| {
                app.created_at >= m.link.made_at
                    && app
                        .current
                        .iter()
                        .any(|a| m.app.current.iter().any(|b| overlaps(a, b)))
            })
        };
        let mut all: Vec<&App> = apps.iter().filter(|app| !came_later(app)).collect();
        all.extend(old.iter().map(|m| &m.app));
        let marks = marks
            .iter()
            .filter(|mark| {
                !new.iter()
                    .any(|m| m.app.page_id == mark.page_id || m.before.contains(&mark.id))
            })
            .collect();
        Self {
            apps: all,
            marks,
            moved: old,
        }
    }

    /// Every folder that app data is known to have been in.
    pub fn known(&self) -> Vec<String> {
        let apps = self.apps.iter().flat_map(|app| app.folders.clone());
        apps.chain(self.marks.iter().flat_map(|m| folders_of(m)))
            .collect()
    }

    /// Whether another app has the place of deleted data now: its old copies may be that app's,
    /// and wait their 30 days (DS-R417).
    pub fn is_taken_over(&self, mark: &Removal) -> bool {
        let folders = folders_of(mark);
        self.apps
            .iter()
            .filter(|app| app.page_id != mark.page_id)
            .flat_map(|app| &app.current)
            .any(|current| folders.iter().any(|folder| overlaps(current, folder)))
    }

    /// Whether the list holds data that somebody deleted, or that of a deleted app.
    pub fn has_deleted(&self, list: &MerkleManifest) -> bool {
        self.marks
            .iter()
            .any(|mark| has_any(list, &folders_of(mark)) && !self.is_taken_over(mark))
            || self
                .moved
                .iter()
                .any(|m| m.deleted && has_any(list, &m.app.folders))
    }

    /// Whether the list holds the data of an app whose delete is not finished.
    pub fn is_being_deleted(&self, list: &MerkleManifest) -> bool {
        self.moved
            .iter()
            .any(|m| m.deleting && has_any(list, &m.app.folders))
    }
}

impl Cleaner<'_> {
    /// The apps that moved out of `space_id`. `marks` are the marks of that workspace.
    pub(super) fn moved_apps(
        &self,
        space_id: &str,
        marks: &[Removal],
    ) -> Result<Vec<Moved>, OrchestratorError> {
        let store = self.store;
        let mut moved = Vec::new();
        for link in store.links_of_space(space_id)? {
            let id = link.page_id.as_str();
            let deleted = store.data_deleted_since(id, link.made_at)?;
            let set = store.data_set_of_page(id)?;
            let folder = saved_folder(&link.data_folder());
            let app = App {
                page_id: link.page_id.clone(),
                current: vec![folder.clone()],
                folders: vec![folder],
                has_row: set.is_some(),
                unreadable: set.is_some_and(|set| set.state == State::Unreadable),
                marked: deleted || marks.iter().any(|mark| mark.page_id == id),
                created_at: link.made_at,
                health: RefCell::new(None),
            };
            let mut since = store.removals_of_page(id)?;
            since.retain(|mark| mark.space_id != space_id);
            let data = link.data_folder();
            let before = store.marks_before(space_id, link.made_at)?.into_iter();
            let before = before.filter(|(_, folder)| overlaps(&data, folder));
            moved.push(Moved {
                deleted,
                deleting: store.started_removal(id)?.is_some(),
                marks: since,
                before: before.map(|(id, _)| id).collect(),
                app,
                link,
            });
        }
        Ok(moved)
    }

    /// When a background copy was made, in unix seconds.
    pub(super) fn copied_at(&self, copy: &str) -> Result<Option<i64>, OrchestratorError> {
        Ok(self
            .store
            .pages_conn()?
            .query_row(
                "SELECT created_at FROM background_jobs WHERE copy_space_id = ?1",
                [copy],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Whether a save that may hold the data of a moved app from before its move is left: a saved
    /// list of the old workspace or of a copy made before, a disk copy, or the folder of a session.
    fn has_old_saves(&self, link: &Link) -> Result<bool, OrchestratorError> {
        let old = link.space_id.as_str();
        let data = [saved_folder(&link.data_folder())];
        let copies = {
            let conn = self.store.pages_conn()?;
            crate::background::copies_of(&conn, old)?
        };
        let mut spaces = vec![old.to_string()];
        for copy in copies {
            if self.copied_at(&copy)?.is_none_or(|at| at <= link.made_at) {
                spaces.push(copy);
            }
        }
        for space in &spaces {
            if !self.layout.workspace_dir(space).exists() {
                continue;
            }
            let is_old_workspace = space == old;
            // The move took the data out of HEAD.
            let head = match is_old_workspace {
                true => self.manifests().read_head(space).map_err(unreadable_list)?,
                false => None,
            };
            for (name, list) in lists_of(self.layout, space).map_err(unreadable_list)? {
                if name.starts_with(crate::page_publish::MANIFEST_PREFIX)
                    || Some(&name) == head.as_ref()
                    || (is_old_workspace && !list.made_not_after(link.made_at))
                {
                    continue;
                }
                if has_any(&list, &data) {
                    return Ok(true);
                }
            }
        }
        let disks = self.disk_copies(old)?;
        if disks
            .iter()
            .any(|(id, _)| self.disk_copy_is_from_before(id, link.made_at))
        {
            return Ok(true);
        }
        let conn = self.store.pages_conn()?;
        let mut stmt = conn.prepare(
            "SELECT session_id FROM sessions WHERE workspace_id = ?1 AND created_at <= ?2",
        )?;
        for space in &spaces {
            let ids = stmt.query_map(params![space, link.made_at], |r| r.get::<_, String>(0))?;
            for id in ids {
                if self.layout.session_dir(&id?).exists() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Takes out the links that nothing needs any more. The caller has cleaned the workspace and
    /// holds it when it is there.
    ///
    /// A link stays while the app and its old folder are both there: by it the folder is known as
    /// the app's old one. Once the app is deleted, or the workspace is deleted or emptied, it
    /// goes with the last old save.
    pub(super) fn drop_links(&self, space_id: &str) -> Result<(), OrchestratorError> {
        for link in self.store.links_of_space(space_id)? {
            let id = link.page_id.as_str();
            if self.store.started_removal(id)?.is_some() {
                continue;
            }
            let folder_is_over = self.store.get_page_any_owner(id)?.is_none()
                || self.is_over(space_id, link.made_at)?;
            if !folder_is_over || self.has_old_saves(&link)? {
                continue;
            }
            // Without the link nothing would look for the version lists that the move left.
            crate::app_move::remove_unused_lists(self.store, self.layout, space_id);
            self.store.pages_conn()?.execute(
                "DELETE FROM app_copies WHERE space_id = ?1 AND path = ?2 AND page_id = ?3",
                params![link.space_id, link.path, link.page_id],
            )?;
        }
        Ok(())
    }

    /// Whether the workspace was deleted, or emptied after `since`.
    fn is_over(&self, space_id: &str, since: i64) -> Result<bool, OrchestratorError> {
        Ok(self.store.pages_conn()?.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM spaces WHERE space_id = ?1)
                 OR EXISTS (SELECT 1 FROM data_removals WHERE space_id = ?1 AND kind = 'emptied'
                     AND state = 'done' AND created_at >= ?2 * 1000)",
            params![space_id, since],
            |r| r.get(0),
        )?)
    }

    /// Keeps the mark of a delete in an app's own place while the old folder of the app has a save
    /// with its data: the mark is what says that this data was deleted.
    pub(super) fn keep_marks_of_moved(
        &self,
        clear: &mut BTreeSet<i64>,
    ) -> Result<(), OrchestratorError> {
        for id in clear.clone() {
            let mark: Option<(String, String)> = self
                .store
                .pages_conn()?
                .query_row(
                    "SELECT page_id, space_id FROM data_removals WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((page_id, space_id)) = mark else {
                continue;
            };
            let Some(link) = self.store.link_of_page(&page_id)? else {
                continue;
            };
            if link.space_id != space_id && self.has_old_saves(&link)? {
                clear.remove(&id);
            }
        }
        Ok(())
    }
}
