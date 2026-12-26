//! Everything that leaves the storage, each for a reason in the table of DS-R630.
//!
//! Every reason to delete an app is a row that a person's delete wrote (`removal`), or a new key
//! whose set has the app. A row, a file or an app that is missing here is never one.

use std::collections::{BTreeMap, HashSet};

use rusqlite::params;

use super::line::Looked;
use super::records::{copy_in, to_json, AppWrite, CopyRow, SetRow, SetState};
use super::round::{Fail, Round, Stop, DAY_MS};
use super::sending::{superseded, Here};
use super::set_list::{is_it, SetHere};
use super::storage::{join, Listed};
use super::{Code, Step};
use crate::data_sets::now_ms;
use crate::data_sets::removals::RemovalKind;
use crate::error::OrchestratorError;

pub const AUDIT_REMOVED: &str = "vam.v1.node.copies_removed";
/// Who the audit log names for what the sender does by itself.
const SYSTEM: &str = "system";

impl Round<'_> {
    /// Carries out every delete that a person asked for, in every set VAM still works on
    /// (DS-R627, R628). Runs before each app, because a first copy can take hours.
    pub(super) fn deletions(&self) -> Result<(), Stop> {
        for set in self.live_sets()? {
            for row in self.store().copies_of_set(&set.name)? {
                if !row.leaving && row.removal.is_none() {
                    continue;
                }
                // Another delete, or the copy of an app before it, may have done this one.
                let Some(row) = self.store().copy_of(&set.name, &row.page_id)? else {
                    continue;
                };
                let mark = (set.name.clone(), row.page_id.clone(), row.removal_no);
                if self.failed_deletes.borrow().contains(&mark)
                    || self.under_way.borrow().contains(&row.page_id)
                {
                    continue;
                }
                if row.leaving && (row.files_gone || row.removal.is_none()) {
                    let done = self.after_delete(&set, &row);
                    if done.is_err() {
                        self.failed_deletes.borrow_mut().insert(mark.clone());
                    }
                    // In today's set the app's own turn says whether all is well again.
                    if done.is_err() || set.state != SetState::Current {
                        self.note_try(&set.name, &row.page_id, done)?;
                    }
                }
                if row.removal.is_none() || row.files_gone {
                    continue;
                }
                if self.store().started_removal(&row.page_id)?.is_some() {
                    continue;
                }
                let done = self.delete_for_a_person(&set, &row);
                if done.is_err() {
                    self.failed_deletes.borrow_mut().insert(mark);
                }
                self.note_try(&set.name, &row.page_id, done)?;
            }
            if set.state != SetState::Current {
                self.name_what_left(&set.name)?;
            }
        }
        Ok(())
    }

    /// The list of a replaced set still names a deleted app when it couldn't be written with the
    /// delete. It follows once it can, and is tried once a round (DS-R628).
    fn name_what_left(&self, name: &str) -> Result<(), Stop> {
        let mark = (name.to_string(), String::new(), 0);
        if self.failed_deletes.borrow().contains(&mark) {
            return Ok(());
        }
        let Some(list) = self.set(name)?.confirmed else {
            return Ok(());
        };
        let rows = self.store().copies_of_set(name)?;
        let still_named = rows.iter().any(|row| {
            let folder = row.folder.as_ref();
            row.app_deleted() && row.files_gone && folder.is_some_and(|f| list.apps.contains(f))
        });
        if still_named {
            self.failed_deletes.borrow_mut().insert(mark);
            match self.write_set_list(name) {
                // Today's copies don't need it.
                Ok(_) | Err(Stop::Failed(_)) => {}
                Err(stop) => return Err(stop),
            }
        }
        Ok(())
    }

    /// Pieces that a finished delete left behind, and its line in the audit log.
    fn after_delete(&self, set: &SetRow, row: &CopyRow) -> Result<(), Fail> {
        match row.files_gone {
            true => Ok(self.has_left(&set.name, &row.page_id)?),
            false => self.delete_unnamed(&set.name, &row.page_id),
        }
    }

    /// Deletes one file. If the storage only refuses this one, that is the app's own problem and
    /// not the storage's (DS-R639).
    fn remove(&self, key: &str) -> Result<(), Fail> {
        let Err(e) = self.try_ask(self.storage.delete(key))? else {
            return Ok(());
        };
        Err(match self.whose_fault(e) {
            Fail::Own(_) => Fail::Own(Code::CantDelete),
            fail => fail,
        })
    }

    /// `delete_unnamed` before or between uploads: a file that can't be deleted holds up nothing.
    pub(super) fn tidy_up(&self, set: &str, page: &str) -> Result<(), Fail> {
        match self.delete_unnamed(set, page) {
            Err(Fail::Own(Code::CantDelete)) => Ok(()),
            done => done,
        }
    }

    fn delete_for_a_person(&self, set: &SetRow, row: &CopyRow) -> Result<(), Fail> {
        let (name, page) = (set.name.as_str(), row.page_id.as_str());
        if row.app_deleted() {
            if row.may_be_there() {
                // The list first: an app without one can't be brought back.
                self.delete_list(name, page)?;
            }
            // Then its folder's name. If that can't be done, the files go all the same.
            let renamed = match self.write_set_list(name) {
                // The list of a replaced set follows (`name_what_left`). Today's copies go on.
                Err(Stop::Failed(_)) if set.state != SetState::Current => Ok(()),
                Err(stop @ Stop::Failed(_)) => Err(Fail::Stop(stop)),
                done => {
                    done?;
                    Ok(())
                }
            };
            if row.may_be_there() {
                self.empty_folder(name, page)?;
            }
            self.folder_is_gone(name, page)?;
            return renamed;
        }
        if set.state == SetState::Current {
            return self.copy_app(page);
        }
        if row.may_be_there() {
            self.empty_folder(name, page)?;
        }
        self.folder_is_gone(name, page)
    }

    /// Deletes an app's list if it is one VAM wrote.
    fn delete_list(&self, set: &str, page: &str) -> Result<(), Fail> {
        self.check_note(set)?;
        if let Here::Ours { .. } = self.app_list(set, page)? {
            let row = self.copy(set, page)?;
            let list = join(&self.folder_path(set, &row)?, "list");
            self.remove(&list)?;
            self.did(Step::AppListDeleted);
        }
        Ok(())
    }

    /// Deletes everything in an app's folder, the list first. The caller has the reason.
    pub(super) fn empty_folder(&self, set: &str, page: &str) -> Result<(), Fail> {
        self.delete_list(set, page)?;
        let row = self.copy(set, page)?;
        let inside = format!("{}/", self.folder_path(set, &row)?);
        let mut done = Ok(());
        for file in self.ask(self.storage.list(&inside))? {
            // Another machine's list may have come since the look, and with it its pieces.
            if file.key == format!("{inside}list") {
                return Err(Fail::Later);
            }
            match self.remove(&file.key) {
                Ok(()) => self.did(Step::FileDeleted),
                Err(Fail::Stop(stop)) => return Err(Fail::Stop(stop)),
                // The others go all the same.
                refused => done = refused,
            }
        }
        done
    }

    /// Notes that nothing of an app is in a set any more. What VAM ever wrote there stays known,
    /// so that a request that arrives late is recognized.
    fn folder_is_gone(&self, set: &str, page: &str) -> Result<(), Fail> {
        self.write(|tx| {
            let Some(row) = copy_in(tx, set, page)? else {
                return Ok(());
            };
            let known: Vec<AppWrite> = row.intended.into_iter().chain(row.confirmed).collect();
            let known: Vec<AppWrite> = known.into_iter().map(superseded).collect();
            tx.execute(
                "UPDATE data_copies SET files_gone = 1, leaving = leaving OR removal IS NOT NULL,
                    confirmed = NULL, intended = ?3, sent = '[]', problem = NULL,
                    removal = CASE WHEN removal = 'app' THEN 'app' ELSE NULL END,
                    taken_off_at = CASE WHEN removal = 'app' THEN taken_off_at ELSE ?4 END
                 WHERE set_name = ?1 AND page_id = ?2",
                params![set, page, to_json(&known)?, now_ms()],
            )?;
            Ok(())
        })?;
        self.did(Step::FolderGone);
        Ok(self.has_left(set, page)?)
    }

    /// Notes that an app's deleted data is out of today's set, although no new list could be
    /// written. The app is copied again when it can be read.
    pub(super) fn data_is_gone(&self, set: &str, page: &str, removal_no: i64) -> Result<(), Fail> {
        let done = self.write(|tx| {
            let Some(row) = copy_in(tx, set, page)? else {
                return Ok(false);
            };
            if row.removal != Some(RemovalKind::Data) || row.removal_no != removal_no {
                return Ok(false);
            }
            let known: Vec<AppWrite> = row.intended.into_iter().chain(row.confirmed).collect();
            let known: Vec<AppWrite> = known.into_iter().map(superseded).collect();
            tx.execute(
                "UPDATE data_copies SET confirmed = NULL, intended = ?3, sent = '[]',
                    removal = NULL, seen_n = NULL, seen_sum = NULL, leaving = 1
                 WHERE set_name = ?1 AND page_id = ?2",
                params![set, page, to_json(&known)?],
            )?;
            Ok(true)
        })?;
        self.did(Step::FolderGone);
        if done {
            self.has_left(set, page)?;
        }
        Ok(())
    }

    /// The data was deleted before any of it was sent.
    pub(super) fn nothing_was_there(
        &self,
        set: &str,
        page: &str,
        removal_no: i64,
    ) -> Result<(), Fail> {
        self.write(|tx| {
            tx.execute(
                "UPDATE data_copies SET removal = NULL, seen_n = NULL, seen_sum = NULL
                 WHERE set_name = ?1 AND page_id = ?2 AND removal = 'data' AND removal_no = ?3",
                params![set, page, removal_no],
            )
        })?;
        Ok(())
    }

    /// Step 7: deletes the pieces that were sent and that no list names, by name (DS-R626).
    pub(super) fn delete_unnamed(&self, set: &str, page: &str) -> Result<(), Fail> {
        let unnamed = |row: &CopyRow| {
            let named = pieces_that_count(row);
            let sent = row
                .sent
                .iter()
                .filter(|name| !named.contains(name.as_str()));
            sent.cloned().collect::<Vec<_>>()
        };
        let row = self.copy(set, page)?;
        if !unnamed(&row).is_empty() {
            self.check_note(set)?;
            self.app_list(set, page)?;
            // The look may have confirmed a list, and with it pieces.
            let row = self.copy(set, page)?;
            let path = self.folder_path(set, &row)?;
            let mut done = Ok(());
            for name in unnamed(&row) {
                match self.remove(&join(&path, &name)) {
                    Ok(()) => self.did(Step::PieceDeleted),
                    Err(Fail::Stop(stop)) => return Err(Fail::Stop(stop)),
                    refused => {
                        done = refused;
                        continue;
                    }
                }
                self.write(|tx| {
                    let Some(mut row) = copy_in(tx, set, page)? else {
                        return Ok(0);
                    };
                    row.sent.retain(|sent| *sent != name);
                    tx.execute(
                        "UPDATE data_copies SET sent = ?3 WHERE set_name = ?1 AND page_id = ?2",
                        params![set, page, to_json(&row.sent)?],
                    )
                })?;
            }
            done?;
        }
        let row = self.copy(set, page)?;
        if row.leaving && unnamed(&row).is_empty() {
            self.has_left(set, page)?;
        }
        Ok(())
    }

    /// Writes the end of a delete to the audit log once no set VAM works on has any of it
    /// (DS-R643).
    fn has_left(&self, set: &str, page: &str) -> Result<(), Stop> {
        let Some(row) = self.store().copy_of(set, page)? else {
            return Ok(());
        };
        if !row.leaving {
            return Ok(());
        }
        let mut elsewhere = false;
        for other in self.live_sets()?.iter().filter(|other| other.name != set) {
            let row = self.store().copy_of(&other.name, page)?;
            elsewhere |= row.is_some_and(|row| {
                row.leaving || row.removal.is_some() && !row.files_gone && row.may_be_there()
            });
        }
        if !elsewhere {
            let facts = serde_json::json!({ "pageId": page }).to_string();
            let store = self.store();
            store.record_identity_audit_event(SYSTEM, AUDIT_REMOVED, facts.as_bytes())?;
            tracing::info!(page, "copies: deleted app data has left the copies");
        }
        self.write(|tx| {
            tx.execute(
                "UPDATE data_copies SET leaving = 0 WHERE set_name = ?1 AND page_id = ?2",
                [set, page],
            )
        })?;
        Ok(())
    }

    // ---- a set that a new key replaced ----

    /// Removes the sets that a new key replaced, app by app, once today's set has the app
    /// (DS-R635).
    pub(super) fn retire_sets(&self) -> Result<(), Stop> {
        for set in self.live_sets()? {
            if set.is_restored() {
                self.retire_restored(&set)?;
                continue;
            }
            let new_key = set.why.as_deref() == Some(crate::node_copies::NEW_KEY);
            if set.state != SetState::Replaced || !new_key {
                continue;
            }
            for row in self.store().copies_of_set(&set.name)? {
                if row.files_gone || row.removal.is_some() || row.folder.is_none() {
                    continue;
                }
                let new = self.store().copy_of(&self.current, &row.page_id)?;
                let reaches = new
                    .filter(|new| new.removal.is_none() && !new.files_gone)
                    .and_then(|new| new.confirmed)
                    .filter(|new| !new.broken)
                    .map(|new| new.to);
                if reaches.is_none_or(|to| to < row.reached()) {
                    continue;
                }
                let done = match row.may_be_there() {
                    true => self.empty_folder(&set.name, &row.page_id),
                    false => Ok(()),
                };
                let done = done.and_then(|()| self.folder_is_gone(&set.name, &row.page_id));
                self.note_try(&set.name, &row.page_id, done)?;
            }
            self.retire_list(&set.name)?;
        }
        Ok(())
    }

    /// Removes the apps that came back whole from the set this machine was restored from, but none
    /// before today's set has them all (DS-R724). What didn't come back whole stays (DS-R725).
    fn retire_restored(&self, set: &SetRow) -> Result<(), Stop> {
        let rows = self.store().copies_of_set(&set.name)?;
        let whole = rows.iter().filter(|row| {
            row.restored_whole == Some(true) && !row.files_gone && row.removal.is_none()
        });
        let whole: Vec<&CopyRow> = whole.collect();
        let complete = self.has_all_of(&whole)?;
        for row in whole {
            // One that was begun goes on, also when a new key has made today's set empty again.
            if !row.going && !complete {
                continue;
            }
            let page = row.page_id.as_str();
            if !row.going && !self.begin_to_go(set, row)? {
                continue;
            }
            let done = self.empty_folder(&set.name, page);
            let done = done.and_then(|()| self.folder_is_gone(&set.name, page));
            self.note_try(&set.name, page, done)?;
        }
        if complete {
            self.retire_list(&set.name)?;
        }
        Ok(())
    }

    /// Whether today's set is whole on the storage and reaches at least as far as these copies of
    /// an older one.
    fn has_all_of(&self, older: &[&CopyRow]) -> Result<bool, Stop> {
        let today = self.set(&self.current)?;
        if !self.store().set_list_is_current(&today)? {
            return Ok(false);
        }
        for old in older {
            let new = self.store().copy_of(&self.current, &old.page_id)?;
            let new = new.filter(|new| new.removal.is_none() && !new.files_gone);
            let list = new.and_then(|new| new.confirmed);
            let to = old.confirmed.as_ref().map_or(0, |old| old.to);
            if list.is_none_or(|list| list.broken || list.to < to) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Notes that an app goes, if its list is still the one that was restored. From then on a
    /// missing list means that the rest has to go too.
    fn begin_to_go(&self, set: &SetRow, row: &CopyRow) -> Result<bool, Stop> {
        let page = row.page_id.as_str();
        let Some(folder) = &row.folder else {
            return Ok(false);
        };
        let list = join(&join(&set.path(), folder), "list");
        let look = self.ask(self.storage.look(&list))?;
        let restored = |write: &AppWrite| look.as_ref().is_some_and(|l| is_it(l, &write.written));
        let same = row.confirmed.as_ref().is_some_and(restored);
        // Somebody else changed it since: then it stays, as every copy that isn't VAM's own.
        let column = if same {
            "going = 1"
        } else {
            "restored_whole = 0"
        };
        self.write(|tx| {
            tx.execute(
                &format!("UPDATE data_copies SET {column} WHERE set_name = ?1 AND page_id = ?2"),
                [&set.name, page],
            )
        })?;
        if same {
            self.did(Step::OldAppGoing);
        }
        Ok(same)
    }

    /// Deletes the list of a replaced set after its last app folder.
    fn retire_list(&self, name: &str) -> Result<(), Stop> {
        let set = self.set(name)?;
        let written = set.confirmed.is_some() || set.intended.iter().any(is_open);
        let rows = self.store().copies_of_set(name)?;
        let left = rows
            .iter()
            .any(|row| row.folder.is_some() && !row.files_gone);
        if !written || left {
            return Ok(());
        }
        let known = {
            let conn = self.store().pages_conn()?;
            self.all_known_in(&conn, &set)
                .map_err(OrchestratorError::from)?
        };
        if !known {
            return Ok(());
        }
        self.check_note(name)?;
        let inside = format!("{}/", set.path());
        let list = format!("{inside}list");
        let note = format!("{inside}taken-over");
        let files = self.ask(self.storage.list(&inside))?;
        if files.iter().any(|f| f.key != list && f.key != note) {
            return Ok(());
        }
        // One that isn't there was deleted here, and the answer or the note of it got lost.
        let here = match files.iter().any(|f| f.key == list) {
            true => self.set_list(name)?,
            false => SetHere::Nothing,
        };
        match here {
            SetHere::NotOurs => return Ok(()),
            SetHere::Nothing => {}
            SetHere::Ours { .. } => {
                self.ask(self.storage.delete(&list))?;
                self.did(Step::SetListDeleted);
            }
        }
        self.write(|tx| {
            tx.execute(
                "UPDATE data_copy_sets SET confirmed = NULL, intended = '[]', problem = NULL,
                    state_at = ?2 WHERE name = ?1",
                params![name, now_ms()],
            )
        })?;
        Ok(())
    }

    // ---- the look at everything ----

    /// Lists a set: are all folders known, and is there a file that no list names (DS-R626, R628,
    /// R645)? At a start of vamd and once a day.
    pub(super) fn look_at_set(&self, name: &str) -> Result<(), Stop> {
        let set = self.set(name)?;
        let inside = format!("{}/", set.path());
        let mut folders: BTreeMap<String, Vec<Listed>> = BTreeMap::new();
        for file in self.ask(self.storage.list(&inside))? {
            let rest = file.key.strip_prefix(&inside).unwrap_or_default();
            if let Some((folder, _)) = rest.split_once('/') {
                folders.entry(folder.to_string()).or_default().push(file);
            }
        }
        let rows = self.store().copies_of_set(name)?;
        let of_row = |folder: &String| rows.iter().any(|row| row.folder.as_ref() == Some(folder));
        let unknown = folders.keys().any(|folder| !of_row(folder));
        let seen = match unknown {
            true => Looked::Unknown,
            false => Looked::AllKnown,
        };
        self.line().note_look(name, seen);
        if set.state == SetState::Current {
            self.note_unknown_sets(&set)?;
        }

        for row in &rows {
            let Some(folder) = &row.folder else { continue };
            let files = folders.get(folder).map(Vec::as_slice).unwrap_or_default();
            let done = match row.files_gone {
                true => self.look_at_empty(name, row, files),
                false => self.look_at_app(name, row, files),
            };
            match done {
                Err(Fail::Stop(stop)) => return Err(stop),
                // An old file nobody asked to delete. No change waits for it.
                Err(Fail::Own(Code::CantDelete)) if !row.leaving => {
                    let page = row.page_id.as_str();
                    tracing::warn!(
                        page,
                        "copies: the storage doesn't delete an old file of an app"
                    );
                }
                Err(Fail::Own(code)) if row.removal.is_none() => {
                    self.note_try(name, &row.page_id, Err(Fail::Own(code)))?;
                }
                _ => {}
            }
        }
        let gone = set.state == SetState::Replaced
            && set.confirmed.is_none()
            && !set.intended.iter().any(is_open)
            && folders.is_empty()
            && now_ms() - set.state_at >= DAY_MS
            && rows
                .iter()
                .all(|row| row.files_gone || row.folder.is_none());
        self.write(|tx| {
            if gone {
                tx.execute("DELETE FROM data_copies WHERE set_name = ?1", [name])?;
                tx.execute("DELETE FROM data_copy_sets WHERE name = ?1", [name])?;
                return Ok(());
            }
            tx.execute(
                "UPDATE data_copy_sets SET looked_at = ?2 WHERE name = ?1",
                params![name, now_ms()],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    /// Sets in the same folder that no row names. They may be another VAM's.
    fn note_unknown_sets(&self, set: &SetRow) -> Result<(), Stop> {
        let folder = super::storage::inside(&set.place.folder);
        let own = self.store().copy_sets()?;
        // The note stays there for good, and with it the folder.
        let old = {
            let conn = self.store().pages_conn()?;
            let row = super::restored::restore_in(&conn).map_err(OrchestratorError::from)?;
            row.map(|row| row.old_set)
        };
        let found = self.ask(self.storage.folders(&folder))?;
        let mut unknown: Vec<String> = found
            .iter()
            .filter_map(|path| path.strip_prefix(&folder)?.strip_suffix('/'))
            .filter(|name| vam_storage::copy_format::valid_name(name))
            .filter(|name| !own.iter().any(|set| set.name == *name))
            .filter(|name| old.as_deref() != Some(*name))
            .map(str::to_string)
            .collect();
        unknown.sort();
        self.write(|tx| {
            tx.execute(
                "UPDATE node_copies_settings SET unknown_sets = ?1 WHERE id = 1",
                [to_json(&unknown)?],
            )
        })?;
        Ok(())
    }

    /// An app's folder in the daily look. Files that no list names go when they are a day old: a
    /// request that was cut off may have stored them late.
    fn look_at_app(&self, set: &str, row: &CopyRow, files: &[Listed]) -> Result<(), Fail> {
        let page = row.page_id.as_str();
        // What lies in a set that this machine was restored from stays as it is (DS-R724, R725).
        if !row.may_be_there() && files.is_empty() || row.restored_whole.is_some() {
            return Ok(());
        }
        let here = self.app_list(set, page)?;
        let row = self.copy(set, page)?;
        let path = self.folder_path(set, &row)?;
        let named: HashSet<String> = pieces_that_count(&row)
            .into_iter()
            .map(|name| join(&path, name))
            .collect();
        if let Some(confirmed) = &row.confirmed {
            let there = |name: &str| files.iter().any(|f| f.key == join(&path, name));
            if !confirmed.piece_names().all(there) {
                self.list_is_broken(set, page)?;
            }
        }
        let own_list = matches!(here, Here::Ours { goes_on: true, .. });
        let nothing = row.confirmed.is_none() && matches!(here, Here::Nothing);
        if !own_list && !nothing {
            return Ok(());
        }
        let list = join(&path, "list");
        let old = |f: &&Listed| {
            f.key != list && !named.contains(&f.key) && now_ms() - f.modified >= DAY_MS
        };
        let old: Vec<&Listed> = files.iter().filter(old).collect();
        if !old.is_empty() {
            self.check_note(set)?;
            let mut done = Ok(());
            for file in old {
                match self.remove(&file.key) {
                    Ok(()) => self.did(Step::FileDeleted),
                    Err(Fail::Stop(stop)) => return Err(Fail::Stop(stop)),
                    refused => done = refused,
                }
            }
            return done;
        }
        Ok(())
    }

    /// A folder that VAM emptied. It is forgotten a day after the set's list says so.
    fn look_at_empty(&self, set: &str, row: &CopyRow, files: &[Listed]) -> Result<(), Fail> {
        if !files.is_empty() {
            return self.empty_folder(set, &row.page_id);
        }
        let done = row.app_deleted()
            && row.taken_off_at.is_some_and(|at| now_ms() - at >= DAY_MS)
            && !row.leaving;
        if done {
            self.write(|tx| {
                tx.execute(
                    "DELETE FROM data_copies WHERE set_name = ?1 AND page_id = ?2",
                    [set, &row.page_id],
                )
            })?;
        }
        Ok(())
    }
}

/// The pieces that a list names, or named until it vanished from the storage. While nothing took
/// its place, those may be the newest bytes there are. After a delete they don't count.
fn pieces_that_count(row: &CopyRow) -> HashSet<&str> {
    let vanished = row.confirmed.is_none() && row.removal.is_none() && !row.files_gone;
    let counts = |w: &&AppWrite| {
        w.written.superseded_at.is_none() || vanished && w.removal_no == row.removal_no
    };
    let intended = row.intended.iter().filter(counts);
    let writes = intended.chain(&row.confirmed);
    writes.flat_map(AppWrite::piece_names).collect()
}

fn is_open(write: &super::records::SetWrite) -> bool {
    write.written.superseded_at.is_none()
}
