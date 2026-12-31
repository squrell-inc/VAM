//! Going back to an older version of an app's data, and deleting it (data-sets DS3).
//!
//! Both change the history file in one commit. A delete first writes a mark (`data_removals`), so
//! one that is cut off anywhere is finished later and never undone or forgotten (DS-R340). What
//! can show the old data (the kept picture, stored answers, sleeping machines, waiting outside
//! actions) goes before that commit, so nothing shows it afterwards.
//!
//! [`Changer`] has the steps and blocks. Its caller holds the Space's turn and write lock and has
//! checked that no agent works there; [`turn`] does that for the routes.
//!
//! Spec: `spec/features/data-sets/3-history-and-going-back.md`.

pub mod looking;
pub mod turn;

#[cfg(test)]
mod tests;

use std::os::unix::fs::MetadataExt;
use std::sync::atomic::Ordering;

use rusqlite::Transaction;
use serde_json::json;
use vam_storage::{Cause, Drive9Layout, HistoryError, SaveOutcome, VersionFacts};

use crate::data_sets::moving::Mover;
use crate::data_sets::pressing::{unreadable_word, DELETING};
use crate::data_sets::removals::{begin_in, older_folders, Asker, Removal, RemovalKind};
use crate::data_sets::{
    histories, now_ms, overlaps, page_folder, AppPage, Reason, State, HISTORY_WAIT,
};
use crate::error::OrchestratorError;
use crate::page_calls::Reply;
use crate::pages::PageRow;
use crate::workflow::SqliteWorkflowStore;

pub const AUDIT_RESTORED: &str = "app_data.restored";
pub const AUDIT_DELETED: &str = "app_data.deleted";

/// What `Retry-After` says when the app is busy.
const BUSY_RETRY_SECS: u64 = 10;

/// The one answer for a page that doesn't exist, isn't the caller's, or has no data.
pub fn page_not_found() -> Reply {
    Reply::error(404, "NotFound", "page_not_found", "page not found")
}

/// Why going back or a delete was not done. Nothing has changed then, except as DS-R342 says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No such page, or an app without data.
    NotFound,
    /// The version asked for is not kept.
    VersionGone,
    /// An agent has the workspace.
    InUse(turn::InUse),
    /// Something else had the workspace for too long.
    Busy,
    /// The data can't be used, and why, in a word of the API.
    Unavailable(&'static str),
    /// Something could not be written, and why, in a word of the API.
    NotSaved(&'static str),
    /// VAM's own database or files could not be read.
    Storage,
}

impl Refusal {
    /// A history that could not be read or written.
    pub(crate) fn of_history(e: HistoryError) -> Self {
        if matches!(e.kind, vam_storage::HistoryErrorKind::VersionGone { .. }) {
            return Refusal::VersionGone;
        }
        match Reason::from(e) {
            Reason::Busy => Refusal::Busy,
            reason if reason.is_unreadable() => {
                Refusal::Unavailable(unreadable_word(Some(reason.as_str())))
            }
            reason => Refusal::NotSaved(reason.as_str()),
        }
    }

    /// The answer of the routes. `caller` learns the run that is in the way only if it is theirs
    /// (DS-R344).
    pub fn reply(&self, store: &SqliteWorkflowStore, caller: &str) -> Reply {
        match self {
            Refusal::NotFound => page_not_found(),
            Refusal::VersionGone => Reply::error(
                404,
                "NotFound",
                "data_version_gone",
                "this version of the app's data is not kept any more",
            ),
            Refusal::InUse(in_use) => {
                let reply = Reply::error(409, "Aborted", "app_in_use", in_use.text());
                let own = in_use.run_id.as_ref();
                match own.filter(|run| store.require_run_owner(run, caller).is_ok()) {
                    Some(run) => reply.with("runId", json!(run)),
                    None => reply,
                }
            }
            Refusal::Busy => Reply::error(
                409,
                "Aborted",
                "app_busy",
                "the app is busy; nothing was changed, try again in a moment",
            )
            .with("retryable", json!(true))
            .retry_after(BUSY_RETRY_SECS),
            Refusal::Unavailable(reason) => Reply::error(
                503,
                "Unavailable",
                "app_data_unavailable",
                "the app's data can't be used right now",
            )
            .with("reason", json!(reason)),
            Refusal::NotSaved(reason) => Reply::error(
                503,
                "Unavailable",
                "app_data_not_saved",
                "the app's data could not be saved",
            )
            .with("reason", json!(reason)),
            Refusal::Storage => crate::app_call::storage_unavailable(),
        }
    }

    fn not_saved(reason: Reason) -> Self {
        Refusal::NotSaved(reason.as_str())
    }
}

impl From<OrchestratorError> for Refusal {
    fn from(e: OrchestratorError) -> Self {
        match e {
            OrchestratorError::Database(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DiskFull =>
            {
                Refusal::not_saved(Reason::DiskFull)
            }
            _ => Refusal::Storage,
        }
    }
}

/// The moments a test can watch, or kill a change at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// The picture and the stored answers are gone.
    Forgotten,
    /// The old folder is not in HEAD.
    OutOfHead,
    /// The history has the new version.
    WentBack,
    /// The sleeping machines are gone.
    Woken,
    /// The mark is on disk, and in the same step the picture and the answers are gone.
    Marked,
    /// The history has only an empty version.
    Emptied,
    /// The data set has its row.
    Registered,
    /// What was set aside is gone.
    Swept,
    /// The app's page and row are gone.
    Unregistered,
    /// Its history file is gone.
    Removed,
    /// The mark is done.
    Finished,
    /// The database's log is empty.
    LogEmptied,
}

impl Step {
    pub const GOING_BACK: [Step; 3] = [Step::Forgotten, Step::OutOfHead, Step::WentBack];
    pub const DELETING_DATA: [Step; 8] = [
        Step::Woken,
        Step::Marked,
        Step::Emptied,
        Step::Registered,
        Step::OutOfHead,
        Step::Swept,
        Step::Finished,
        Step::LogEmptied,
    ];
    pub const DELETING_AN_APP: [Step; 10] = [
        Step::Woken,
        Step::Marked,
        Step::Emptied,
        Step::Registered,
        Step::OutOfHead,
        Step::Swept,
        Step::Unregistered,
        Step::Removed,
        Step::Finished,
        Step::LogEmptied,
    ];
}

/// What going back did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restored {
    /// The newest version now.
    pub version: u64,
    /// False when the data was the same already.
    pub changed: bool,
}

/// What a delete has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The page has no data of its own: only its rows go (DS-R333).
    PageOnly,
    /// The data in this folder goes too.
    Data { folder: String },
}

/// Runs `write` in one transaction and answers when it is forced to disk.
fn durable_tx<T>(
    store: &SqliteWorkflowStore,
    write: impl FnOnce(&Transaction<'_>) -> Result<T, OrchestratorError>,
) -> Result<T, OrchestratorError> {
    store.durably(|conn| {
        let tx = conn.transaction()?;
        let done = write(&tx);
        if done.is_ok() {
            tx.commit()?;
        }
        Ok(done)
    })?
}

/// Goes back and deletes. The caller holds the Space's turn and write lock, and no machine works
/// there. It takes neither and gives neither back (DS-R331).
pub struct Changer<'a> {
    store: &'a SqliteWorkflowStore,
    layout: &'a Drive9Layout,
    watch: &'a dyn Fn(Step),
}

impl<'a> Changer<'a> {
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
        }
    }

    fn alone<R>(&self, space_id: &str, body: impl FnOnce() -> R) -> R {
        self.store.data_set_locks.with(space_id, body)
    }

    // ---- going back ----------------------------------------------------------------------------

    /// Whether going back can be asked for at all: the app has data and the version is kept.
    pub fn can_go_back(&self, page: &PageRow, number: u64) -> Result<(), Refusal> {
        self.check_readable(page)?;
        let versions = histories(self.layout)
            .open(&page.page_id, HISTORY_WAIT)
            .and_then(|mut history| history.versions())
            .map_err(Refusal::of_history)?;
        match versions.iter().any(|v| v.number == number) {
            true => Ok(()),
            false => Err(Refusal::VersionGone),
        }
    }

    /// Refuses an app whose data has no row, or is being deleted (DS-R305, DS-R340).
    pub fn check_readable(&self, page: &PageRow) -> Result<(), Refusal> {
        crate::app_retention::removing::refuse_data_of(self.store, &page.space_id)?;
        if self.store.started_removal(&page.page_id)?.is_some() {
            return Err(Refusal::Unavailable(DELETING));
        }
        match self.store.data_set_of_page(&page.page_id)? {
            Some(_) => Ok(()),
            None => Err(self.why_no_row(page)?),
        }
    }

    /// Adds a version with the files of `number` (DS-R313).
    pub fn go_back(&self, page: &PageRow, number: u64, who: &str) -> Result<Restored, Refusal> {
        self.alone(&page.space_id, || self.go_back_locked(page, number, who))
    }

    fn go_back_locked(&self, page: &PageRow, number: u64, who: &str) -> Result<Restored, Refusal> {
        self.check_readable(page)?;
        let id = page.page_id.as_str();
        let mut history = histories(self.layout)
            .open(id, HISTORY_WAIT)
            .map_err(Refusal::of_history)?;
        let restored = match history.check_go_back(number).map_err(Refusal::of_history)? {
            SaveOutcome::Unchanged(version) => Restored {
                version,
                changed: false,
            },
            SaveOutcome::Added(_) => {
                durable_tx(self.store, |tx| {
                    forget_picture(tx, id)?;
                    crate::page_calls::forget_answers_in(tx, id)?;
                    Ok(())
                })?;
                (self.watch)(Step::Forgotten);
                Mover::new(self.store, self.layout)
                    .finish_cuts(&page.space_id)
                    .map_err(Refusal::not_saved)?;
                (self.watch)(Step::OutOfHead);
                let facts = self.facts(id, Cause::WentBack, who)?;
                let before = history.newest().map(|newest| newest.number).ok();
                let done = history.go_back(number, &facts).map_err(|e| {
                    // The history may have the version all the same.
                    let after = history.newest().map(|newest| newest.number).ok();
                    if after.is_none() || after != before {
                        self.store.raise_change_no(id);
                        self.store.note_data_went_back(id, who);
                    }
                    Refusal::of_history(e)
                })?;
                if matches!(done, SaveOutcome::Added(_)) {
                    self.store.raise_change_no(id);
                    self.store.note_data_went_back(id, who);
                }
                (self.watch)(Step::WentBack);
                let (SaveOutcome::Added(version) | SaveOutcome::Unchanged(version)) = done;
                Restored {
                    version,
                    changed: true,
                }
            }
        };
        self.note_safe(id);
        if restored.changed {
            let set = self.store.data_set_of_page(id).ok().flatten();
            let facts = json!({
                "pageId": id,
                "workspaceId": page.space_id,
                "folder": set.map(|set| set.folder),
                "asAdmin": false,
                "restoredFrom": number,
                "version": restored.version,
            });
            self.audit(who, AUDIT_RESTORED, &facts);
        }
        Ok(restored)
    }

    fn facts(&self, id: &str, cause: Cause, who: &str) -> Result<VersionFacts, OrchestratorError> {
        let version = self.store.current_page_version(id)?;
        Ok(VersionFacts {
            at_ms: now_ms(),
            cause,
            who: who.to_string(),
            press: None,
            app_version: version.map(|v| v.to_string()),
        })
    }

    /// The change itself stands when this can't be written.
    fn note_safe(&self, id: &str) {
        if let Err(e) = self.store.set_data_set_state(id, State::Safe, None) {
            tracing::error!(page = id, "the state of an app's data was not noted: {e}");
        }
        self.store.tell_about_app_data(id, State::Safe);
    }

    fn audit(&self, who: &str, event: &str, facts: &serde_json::Value) {
        // An app's own place is named to nobody (team-apps TA-R21): the page id stays.
        let mut facts = facts.clone();
        let place = facts["workspaceId"]
            .as_str()
            .is_some_and(|id| !matches!(self.store.is_app_place(id), Ok(false)));
        if let (true, Some(map)) = (place, facts.as_object_mut()) {
            map.retain(|key, _| key != "workspaceId");
        }
        let written =
            self.store
                .record_identity_audit_event(who, event, facts.to_string().as_bytes());
        if let Err(e) = written {
            tracing::error!(
                event,
                "a change to an app's data is not in the audit log: {e}"
            );
        }
    }

    // ---- what an app has -----------------------------------------------------------------------

    /// The data folders of the other apps of the Space that overlap `folder`, and whether each app
    /// comes before `page`: it has its data set already, or it is older.
    fn overlapping(&self, page: &PageRow, folder: &str) -> Result<Vec<bool>, Refusal> {
        let sets = self.store.data_sets_in_space(&page.space_id)?;
        let mut before = true;
        let mut found = Vec::new();
        for app in self.store.apps_in_space(&page.space_id)? {
            if app.page_id == page.page_id {
                before = false;
                continue;
            }
            let set = sets.iter().find(|set| set.id == app.page_id);
            let other = match set {
                Some(set) => Some(set.folder.clone()),
                None => page_folder(self.layout, &app).unwrap_or_else(|_| {
                    tracing::warn!(page = %app.page_id, "the data folder of an app is not known");
                    None
                }),
            };
            if other.is_some_and(|other| overlaps(&other, folder)) {
                found.push(set.is_some() || before);
            }
        }
        Ok(found)
    }

    fn app_page(&self, page: &PageRow) -> Result<Option<AppPage>, Refusal> {
        let apps = self.store.apps_in_space(&page.space_id)?;
        Ok(apps.into_iter().find(|app| app.page_id == page.page_id))
    }

    /// The folder an app without a row has its data in. `None` when it has none.
    fn unmoved_folder(&self, page: &PageRow) -> Result<Option<String>, Refusal> {
        let Some(app) = self.app_page(page)? else {
            return Ok(None);
        };
        let Some(folder) = page_folder(self.layout, &app).map_err(|_| Refusal::Storage)? else {
            return Ok(None);
        };
        // Files behind a link are ordinary ones (DS-R215).
        let there = Mover::new(self.store, self.layout)
            .in_head(&page.space_id, &folder)
            .map_err(|_| Refusal::Storage)?;
        Ok((!there.link).then_some(folder))
    }

    pub(crate) fn why_no_row(&self, page: &PageRow) -> Result<Refusal, Refusal> {
        let Some(folder) = self.unmoved_folder(page)? else {
            return Ok(Refusal::NotFound);
        };
        if !self.overlapping(page, &folder)?.is_empty() {
            return Ok(Refusal::Unavailable("overlap"));
        }
        Ok(Refusal::Unavailable(
            match self.store.move_has_failed(&page.page_id) {
                true => "move_failed",
                false => "not_moved",
            },
        ))
    }

    /// What deleting `kind` of this page means (DS-R325, DS-R331, DS-R333, DS-R343).
    pub fn target(&self, page: &PageRow, kind: RemovalKind) -> Result<Target, Refusal> {
        let set = self.store.data_set_of_page(&page.page_id)?;
        let has_row = set.is_some();
        let folder = match set {
            Some(set) => Some(set.folder),
            None => self.unmoved_folder(page)?,
        };
        let Some(folder) = folder else {
            return match kind {
                RemovalKind::Data => Err(Refusal::NotFound),
                RemovalKind::App => Ok(Target::PageOnly),
            };
        };
        let others = self.overlapping(page, &folder)?;
        if !others.is_empty() {
            let is_newer = !has_row && others.contains(&true);
            return match kind {
                RemovalKind::App if is_newer => Ok(Target::PageOnly),
                _ => Err(Refusal::Unavailable("overlap")),
            };
        }
        if kind == RemovalKind::App && !has_row {
            let files = Mover::new(self.store, self.layout)
                .in_head(&page.space_id, &folder)
                .map_err(|_| Refusal::Storage)?
                .files;
            if !files && !histories(self.layout).exists(&page.page_id) {
                return Ok(Target::PageOnly);
            }
        }
        Ok(Target::Data { folder })
    }

    // ---- deleting ------------------------------------------------------------------------------

    /// Deletes an app's data, or the app with its data. Doing it again is fine: a delete that was
    /// cut off is finished, and one that is done has nothing left to do.
    pub fn delete(&self, page_id: &str, kind: RemovalKind, asker: &Asker) -> Result<(), Refusal> {
        let Some(page) = self.store.get_page_any_owner(page_id)? else {
            return match self.store.started_removal(page_id)? {
                Some(mark) => self.finish(&mark),
                None => Ok(()),
            };
        };
        self.alone(&page.space_id, || self.delete_locked(&page, kind, asker))?;
        self.remove_dead_place(&page.space_id);
        Ok(())
    }

    /// After an app is deleted, its own place goes too (team-apps TA-R15). What can't be removed
    /// now goes in the next clean-up: the delete itself is done.
    fn remove_dead_place(&self, space_id: &str) {
        let removed = crate::app_place::removal::remove_if_dead(self.store, self.layout, space_id);
        if let Err(e) = removed {
            tracing::error!("the own place of a deleted app was not removed: {e}");
        }
    }

    fn delete_locked(
        &self,
        page: &PageRow,
        kind: RemovalKind,
        asker: &Asker,
    ) -> Result<(), Refusal> {
        if let Some(mark) = self.store.started_removal(&page.page_id)? {
            self.finish_locked(&mark)?;
            if mark.kind == RemovalKind::App || kind == RemovalKind::Data {
                return Ok(());
            }
        }
        let folder = match self.target(page, kind)? {
            Target::Data { folder } => folder,
            Target::PageOnly => return self.delete_page_only(&page.page_id),
        };
        {
            let conn = self.store.pages_conn()?;
            crate::suspend::drop_rows_of_space(&conn, &page.space_id)?;
        }
        (self.watch)(Step::Woken);
        let mut mark = Removal {
            id: 0,
            space_id: page.space_id.clone(),
            page_id: page.page_id.clone(),
            owner_user_id: page.owner_user_id.clone(),
            older_folders: older_folders(self.store, self.layout, page, &folder),
            folder,
            kind,
            done: false,
            asker: asker.clone(),
            failed_tries: 0,
            newest_before: self.history_state(&page.page_id).1,
        };
        let forgotten = durable_tx(self.store, |tx| {
            forget_picture(tx, &page.page_id)?;
            let forgotten = crate::page_calls::forget_calls_in(tx, &page.page_id)?;
            mark.id = begin_in(tx, &mark)?;
            if kind == RemovalKind::Data {
                let mut detail = json!({ crate::app_events::REMOVAL: mark.id });
                if asker.as_admin {
                    detail["asAdmin"] = json!(true);
                }
                crate::app_events::add_event_in(
                    tx,
                    &page.page_id,
                    &asker.user_id,
                    crate::app_events::DATA_DELETED,
                    &detail,
                )?;
            }
            Ok(forgotten)
        })?;
        (self.watch)(Step::Marked);
        for confirm_id in &forgotten.confirm_ids {
            crate::outside_action::forget_args(confirm_id);
        }
        for run_id in &forgotten.run_ids {
            crate::outside_action_confirm::end_system_run(self.store, run_id, false);
        }
        self.carry_out(&mark, true)
    }

    fn delete_page_only(&self, page_id: &str) -> Result<(), Refusal> {
        let Some(page) = self.store.get_page_any_owner(page_id)? else {
            return Ok(());
        };
        let gone = self.store.delete_page(&page.owner_user_id, &page.page_id)?;
        if let Some((space, hashes)) = gone {
            self.remove_manifests(&space, &hashes)?;
        }
        Ok(())
    }

    /// Finishes a delete that was cut off or failed (DS-R340). A failure is counted.
    pub fn finish(&self, mark: &Removal) -> Result<(), Refusal> {
        self.alone(&mark.space_id, || self.finish_locked(mark))?;
        self.remove_dead_place(&mark.space_id);
        Ok(())
    }

    fn finish_locked(&self, mark: &Removal) -> Result<(), Refusal> {
        // Someone may have finished it by now.
        let open = self.store.started_removal(&mark.page_id)?;
        if open.is_none_or(|open| open.id != mark.id) {
            return Ok(());
        }
        let done = self.carry_out(mark, false);
        if done.is_err() {
            self.store.count_failed_removal(mark.id)?;
            let word = match &done {
                Err(Refusal::NotSaved(reason) | Refusal::Unavailable(reason)) => reason,
                _ => Reason::StorageFailed.as_str(),
            };
            self.store
                .tell_of_stuck_removal(&mark.space_id, Some(&mark.page_id), word);
            tracing::error!(
                page = %mark.page_id,
                space = %mark.space_id,
                tries = mark.failed_tries + 1,
                "a delete of app data could not be finished: {done:?}"
            );
        }
        done
    }

    /// Which file the history is, and its newest number.
    fn history_state(&self, id: &str) -> (Option<u64>, Option<u64>) {
        let file = std::fs::symlink_metadata(self.layout.data_set_path(id));
        let newest = histories(self.layout)
            .open(id, HISTORY_WAIT)
            .and_then(|mut history| history.newest());
        (
            file.ok().map(|meta| meta.ino()),
            newest.ok().map(|newest| newest.number),
        )
    }

    /// Everything after the mark. Each step can be done again.
    fn carry_out(&self, mark: &Removal, fresh: bool) -> Result<(), Refusal> {
        let id = mark.page_id.as_str();
        let page = self.store.get_page_any_owner(id)?;
        let history = histories(self.layout);
        let mut left = None;
        // Without its page only the file of the app is left.
        if let Some(page) = &page {
            let before = self.history_state(id);
            let facts = self.facts(id, Cause::NewApp, &mark.asker.user_id)?;
            match history.clear(id, &facts, HISTORY_WAIT) {
                Ok(cleared) => {
                    // Already empty: a delete that was cut off has counted it, or the start has.
                    if !cleared.unchanged {
                        self.store.raise_change_no(id);
                    }
                    left = Some(cleared.version);
                }
                Err(e) => {
                    // Nothing is deleted yet: the person gets a no, and nothing happens later.
                    let changed = self.history_state(id) != before;
                    if changed {
                        self.store.raise_change_no(id);
                    } else if fresh {
                        self.store.take_back_removal(mark.id)?;
                    }
                    return Err(match Reason::from(e) {
                        Reason::Busy => Refusal::Busy,
                        reason => Refusal::not_saved(reason),
                    });
                }
            }
            (self.watch)(Step::Emptied);
            if self.store.data_set_of_page(id)?.is_none() {
                let app = self.app_page(page)?.ok_or(Refusal::Storage)?;
                self.store
                    .add_data_set(&app, &mark.folder, State::Safe, None)?;
            }
            (self.watch)(Step::Registered);
        }
        Mover::new(self.store, self.layout)
            .finish_cuts(&mark.space_id)
            .map_err(Refusal::not_saved)?;
        (self.watch)(Step::OutOfHead);
        history
            .remove_leftovers(id, HISTORY_WAIT)
            .map_err(|e| Refusal::not_saved(e.into()))?;
        let work = self.layout.data_sets_dir().join("work").join(id);
        match std::fs::remove_dir_all(work) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(Refusal::not_saved(e.into()))
            }
            _ => {}
        }
        (self.watch)(Step::Swept);
        match mark.kind {
            RemovalKind::Data => self
                .store
                .set_data_set_state(id, State::Safe, None)
                .map_err(Refusal::from)?,
            RemovalKind::App => {
                // The files of the versions go first: only the rows say which they are.
                for version in self.store.list_page_versions(id)? {
                    let hash = &version.manifest_hash;
                    if !self.store.manifest_of_another_page(hash, id)? {
                        crate::page_publish::delete_manifest(
                            self.store,
                            self.layout,
                            &mark.space_id,
                            hash,
                        );
                    }
                }
                durable_tx(self.store, |tx| {
                    crate::pages::delete_page_rows(tx, id)?;
                    tx.execute("DELETE FROM data_sets WHERE data_set_id = ?1", [id])?;
                    Ok(())
                })?;
                (self.watch)(Step::Unregistered);
                history
                    .remove(id, HISTORY_WAIT)
                    .map_err(|e| Refusal::not_saved(e.into()))?;
                (self.watch)(Step::Removed);
            }
        }
        self.store.clear_app_data_notice(id);
        let facts = json!({
            "pageId": id,
            "workspaceId": mark.space_id,
            "folder": mark.folder,
            "asAdmin": mark.asker.as_admin,
            "newestBefore": mark.newest_before,
            "version": left.filter(|_| mark.kind == RemovalKind::Data),
            "appDeleted": mark.kind == RemovalKind::App,
        });
        self.audit(&mark.asker.user_id, AUDIT_DELETED, &facts);
        self.store.finish_removal(mark.id)?;
        self.store.resolve_stuck_removal(&mark.space_id);
        (self.watch)(Step::Finished);
        self.store.empty_log();
        (self.watch)(Step::LogEmptied);
        Ok(())
    }

    fn remove_manifests(&self, space_id: &str, hashes: &[String]) -> Result<(), Refusal> {
        for hash in hashes {
            // Another version (or page) may share the same manifest bytes: keep the file then.
            if !self.store.page_manifest_in_use(hash)? {
                crate::page_publish::delete_manifest(self.store, self.layout, space_id, hash);
            }
        }
        Ok(())
    }
}

fn forget_picture(tx: &Transaction<'_>, page_id: &str) -> rusqlite::Result<usize> {
    tx.execute(
        "UPDATE pages SET snapshot_manifest = NULL, snapshot_at = NULL WHERE page_id = ?1",
        [page_id],
    )
}

impl SqliteWorkflowStore {
    /// Remembers whether an app's move failed, for as long as vamd runs (DS-R305).
    pub(crate) fn note_move(&self, page_id: &str, failed: bool) {
        let mut moves = self.failed_moves.lock().unwrap_or_else(|p| p.into_inner());
        match failed {
            true => moves.insert(page_id.to_string()),
            false => moves.remove(page_id),
        };
    }

    fn move_has_failed(&self, page_id: &str) -> bool {
        let moves = self.failed_moves.lock().unwrap_or_else(|p| p.into_inner());
        moves.contains(page_id)
    }

    /// Empties the database's log file, which may hold what was deleted. When another reader holds
    /// it, the next look tries again (DS-R327).
    pub fn empty_log(&self) {
        let emptied = self.pages_conn().ok().and_then(|conn| {
            let sql = "PRAGMA wal_checkpoint(TRUNCATE)";
            conn.query_row(sql, [], |r| r.get::<_, i64>(0)).ok()
        });
        self.log_to_empty
            .store(emptied != Some(0), Ordering::Relaxed);
    }
}

/// Finishes the deletes of a Space that were cut off. The caller holds the Space's write lock. A
/// failure is counted and logged, and the app's data stays out of use.
pub(crate) fn finish_in_space(store: &SqliteWorkflowStore, layout: &Drive9Layout, space_id: &str) {
    let marks = store.removals_in_space(space_id).unwrap_or_else(|e| {
        tracing::error!(space_id, "the deletes of app data were not read: {e}");
        Vec::new()
    });
    for mark in marks.iter().filter(|mark| !mark.done) {
        let _ = Changer::new(store, layout).finish(mark);
    }
}
