//! One app in one round: what is new, locked and sent piece by piece, then the list that names it
//! (the steps of the spec's table "One app in one round").

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use md5::Md5;
use rusqlite::params;
use sha2::{Digest, Sha256};
use vam_storage::copy_format::{
    hex, unhex, AppList, FilesPiece, HistoryFacts, ListedVersion, LockKey, Piece, PieceWriter,
    PublishedFiles, FORMAT,
};
use vam_storage::history_file::copy::{due, CopyReadError, Due, Next, SummedVersion};
use vam_storage::{HistoryError, HistoryErrorKind};

use super::facts::{digest, of_app, only_this_app, people_in, AppFacts};
use super::records::{after_confirm, copy_in, signed, to_json, AppWrite, CopyRow, Written};
use super::round::{Fail, Round, Stop, DAY_MS};
use super::set_list::{is_it, SetHere};
use super::storage::{join, Condition, StorageError};
use super::{random_name, rfc3339, Code, Step};
use crate::data_sets::removals::RemovalKind;
use crate::data_sets::{histories, now_ms, Reason, State, HISTORY_WAIT};
use crate::error::OrchestratorError;

/// How often the free disk space is looked at while a piece is written.
const LOOK_AT_DISK: u64 = 16 * 1024 * 1024;

/// What lies where an app's list belongs.
pub(super) enum Here {
    Nothing,
    /// VAM wrote it. `goes_on` when it is the confirmed one and more can be added to it.
    Ours {
        etag: String,
        goes_on: bool,
    },
}

/// Whether the history is older than what was seen of it, or another one (DS-R632).
pub(super) fn went_back(seen: Option<&(u64, String)>, kept: &[SummedVersion]) -> bool {
    let Some((n, sum)) = seen else {
        return false;
    };
    let newest = kept.last().map_or(0, |v| v.version.number);
    let same = kept.iter().find(|v| v.version.number == *n);
    newest < *n || same.is_some_and(|v| hex(&v.checksum) != *sum)
}

/// What has to be sent of an app.
struct Plan {
    row: CopyRow,
    facts: AppFacts,
    facts_sum: String,
    people: Vec<String>,
    /// The write that the next one adds to. `None`: everything is sent.
    base: Option<AppWrite>,
    history: bool,
    files: bool,
    kept: Vec<SummedVersion>,
}

impl Plan {
    fn nothing_due(&self) -> bool {
        let same = |w: &AppWrite| w.facts == self.facts_sum;
        !self.history && !self.files && self.base.as_ref().is_some_and(same)
    }
}

/// A history that can't be read now, or not at all.
fn unread(e: &HistoryError) -> Fail {
    match e.kind {
        HistoryErrorKind::Busy { .. } | HistoryErrorKind::GivenUp => Fail::Later,
        _ => Fail::Own(Code::DataUnreadable),
    }
}

/// Whether the history still has every one of these versions.
fn all_in(listed: &[ListedVersion], kept: &[SummedVersion]) -> bool {
    listed.iter().all(|old| {
        kept.iter()
            .any(|v| v.version.number == old.n && hex(&v.checksum) == old.checksum)
    })
}

/// Whether what a new list would hold differs from the confirmed one, apart from its data.
pub(super) fn due_since(
    write: &AppWrite,
    kept: &[SummedVersion],
    last_full_at: Option<i64>,
) -> Due {
    let copied = unhex::<32>(&write.sum).map(|sum| (write.to, sum));
    match due(copied, kept) {
        // Rows of versions that left the history are still in the pieces. Once a day that is a
        // reason to send everything again (DS-R620).
        Due::Nothing | Due::Newer
            if (write.holds_gone || !all_in(&write.versions, kept))
                && last_full_at.is_none_or(|at| (now_ms() - at).abs() >= DAY_MS) =>
        {
            Due::Full
        }
        other => other,
    }
}

impl Round<'_> {
    /// Brings the copy of one app in today's set up to date.
    pub(super) fn copy_app(&self, page: &str) -> Result<(), Fail> {
        let set = self.current.as_str();
        let row = self.copy(set, page)?;
        if row.app_deleted() || row.files_gone {
            return Ok(());
        }
        // Nothing of an app goes out while a person's delete is under way (DS-R629).
        if self.store().started_removal(page)?.is_some() {
            return Err(Fail::Later);
        }
        let (removal, no) = (row.removal.is_some(), row.removal_no);
        if removal && !row.may_be_there() {
            self.nothing_was_there(set, page, row.removal_no)?;
            return self.copy_app(page);
        }
        self.under_way.borrow_mut().push(page.to_string());
        let done = self.copy_app_now(page);
        self.under_way.borrow_mut().pop();
        // The delete may be done although a later version couldn't be sent.
        let waits = |row: CopyRow| row.removal.is_some() && row.removal_no == no;
        match done {
            // A person asked for it: what can't be replaced is deleted all the same (DS-R627).
            Err(Fail::Own(code))
                if removal && code != Code::ListChanged && waits(self.copy(set, page)?) =>
            {
                self.empty_folder(set, page)?;
                self.data_is_gone(set, page, row.removal_no)?;
                Err(Fail::Own(code))
            }
            done => done,
        }
    }

    fn copy_app_now(&self, page: &str) -> Result<(), Fail> {
        let set = self.current.as_str();
        let plan = self.plan(page, None)?;
        let foreign = plan.row.problem == Some(Code::ListChanged);
        if plan.nothing_due() && !foreign {
            // Pieces of an older publish or of a try that was cut off.
            return self.delete_unnamed(set, page);
        }
        let folder = plan.row.folder.clone().ok_or(Fail::Later)?;
        // People and folder names come first (DS-R617).
        let listed = self.set(set)?.confirmed;
        if !listed.is_some_and(|list| list.apps.contains(&folder)) {
            return Err(Fail::Later);
        }
        if self.code(set).is_none() {
            return Err(Fail::Own(Code::CheckCodeChanged));
        }
        let here = self.app_list(set, page)?;
        let plan = self.plan(page, Some(&here))?;
        if plan.nothing_due() {
            return self.delete_unnamed(set, page);
        }
        // What an earlier try left, or tries that keep failing would fill the storage.
        self.tidy_up(set, page)?;
        self.send(plan, here)?;
        self.delete_unnamed(set, page)
    }

    /// Works out what is due. `here` is what a look at the list has shown, once there was one.
    fn plan(&self, page: &str, here: Option<&Here>) -> Result<Plan, Fail> {
        let row = self.copy(&self.current, page)?;
        let removal = row.removal.is_some();
        if row.problem == Some(Code::DataWentBack) && !removal {
            return Err(Fail::Own(Code::DataWentBack));
        }
        let facts = of_app(self.store(), page).or_else(only_this_app)?;
        let facts = facts.ok_or(Fail::Own(Code::RecordsMissing))?;
        let people = people_in(&*self.store().pages_conn()?).map_err(OrchestratorError::from)?;
        let is_there = |id: &String| people.iter().any(|person| person.user_id == *id);
        let named = row.confirmed.iter().flat_map(|w| &w.people);
        // A list without someone who was lost here would take the app away from them.
        if !removal && !named.into_iter().all(is_there) {
            return Err(Fail::Own(Code::RecordsMissing));
        }
        let kept = self.kept(page)?;
        if !removal && went_back(row.seen.as_ref(), &kept) {
            return Err(Fail::Own(Code::DataWentBack));
        }
        let goes_on = match here {
            Some(here) => matches!(here, Here::Ours { goes_on: true, .. }),
            None => row
                .confirmed
                .as_ref()
                .is_some_and(|w| w.removal_no == row.removal_no && !w.broken),
        };
        let confirmed = row.confirmed.clone().filter(|_| goes_on);
        let history = confirmed
            .as_ref()
            .map_or(Due::Full, |w| due_since(w, &kept, row.last_full_at));
        if history == Due::WentBack {
            return Err(Fail::Own(Code::DataWentBack));
        }
        let base = confirmed.filter(|_| history != Due::Full);
        let files = !base
            .as_ref()
            .is_some_and(|w| w.files.is_some() && w.page_version == facts.page.version);
        Ok(Plan {
            row,
            facts_sum: digest(&facts)?,
            people: facts.people(&people),
            facts,
            base,
            history: history != Due::Nothing,
            files,
            kept,
        })
    }

    /// The versions of an app's history. One that can't be read is marked for its owner too.
    fn kept(&self, page: &str) -> Result<Vec<SummedVersion>, Fail> {
        let read = histories(&self.sender.layout)
            .open(page, HISTORY_WAIT)
            .and_then(|mut history| history.sums());
        read.map_err(|e| self.bad_history(page, &e))
    }

    fn bad_history(&self, page: &str, e: &HistoryError) -> Fail {
        let fail = unread(e);
        let reason = Reason::from(&e.kind);
        if matches!(fail, Fail::Own(_)) && reason.is_unreadable() {
            let store = self.store();
            match store.set_data_set_state(page, State::Unreadable, Some(reason)) {
                Ok(()) => store.tell_about_app_data(page, State::Unreadable),
                Err(e) => tracing::error!(page, "the state of app data isn't noted: {e}"),
            }
        }
        fail
    }

    fn read_failed(&self, page: &str, e: CopyReadError) -> Fail {
        match e {
            CopyReadError::History(e) => self.bad_history(page, &e),
            CopyReadError::Changed => Fail::Later,
            CopyReadError::Sink(e) => disk_failed(&e),
        }
    }

    /// Looks at an app's list. One that VAM was about to write counts as written from now on.
    pub(super) fn app_list(&self, set: &str, page: &str) -> Result<Here, Fail> {
        let row = self.copy(set, page)?;
        let path = self.folder_path(set, &row)?;
        let look = self.ask(self.storage.look(&join(&path, "list")))?;
        self.did(Step::ListSeen);
        let Some(look) = look else {
            let Some(confirmed) = row
                .confirmed
                .filter(|_| row.removal.is_none() && !row.going)
            else {
                return Ok(Here::Nothing);
            };
            // There was one. Either somebody emptied the folder, or this is no longer VAM's set.
            self.check_note(set)?;
            if !matches!(self.set_list(set)?, SetHere::Ours { .. }) {
                return Err(Fail::Own(Code::ListChanged));
            }
            self.write(|tx| {
                let mut sent = row.sent.clone();
                sent.extend(confirmed.piece_names().map(str::to_string));
                let mut intended = row.intended.clone();
                intended.push(superseded(confirmed.clone()));
                tx.execute(
                    "UPDATE data_copies SET confirmed = NULL, sent = ?3, intended = ?4
                     WHERE set_name = ?1 AND page_id = ?2",
                    params![set, page, to_json(&sent)?, to_json(&intended)?],
                )
            })?;
            return Ok(Here::Nothing);
        };
        let no_etag = || Stop::Failed(StorageError::of(Code::StorageError));
        let etag = look.etag.clone().ok_or_else(no_etag)?;
        if let Some(confirmed) = row.confirmed.as_ref().filter(|w| is_it(&look, &w.written)) {
            let goes_on = confirmed.removal_no == row.removal_no && !confirmed.broken;
            return Ok(Here::Ours { etag, goes_on });
        }
        let Some(found) = row.intended.iter().find(|w| is_it(&look, &w.written)) else {
            return Err(Fail::Own(Code::ListChanged));
        };
        // One from before a delete, or one that lost its pieces since, is VAM's own, and nothing
        // is added to it.
        let late = found.written.superseded_at.is_some() || found.removal_no != row.removal_no;
        if late || row.app_deleted() {
            return Ok(Here::Ours {
                etag,
                goes_on: false,
            });
        }
        self.confirm_list(set, page, &found.written.id, &etag)?;
        Ok(Here::Ours {
            etag,
            goes_on: true,
        })
    }

    /// The folder of an app in the bucket.
    pub(super) fn folder_path(&self, set: &str, row: &CopyRow) -> Result<String, Fail> {
        let folder = row.folder.as_deref().ok_or(Fail::Later)?;
        Ok(join(&self.set(set)?.path(), folder))
    }

    /// Step 6: the list is there, so it is the one that counts now.
    fn confirm_list(&self, set: &str, page: &str, id: &str, etag: &str) -> Result<(), Fail> {
        let now = now_ms();
        self.write(|tx| {
            let Some(row) = copy_in(tx, set, page)? else {
                return Ok(());
            };
            let Some(mut write) = row.intended.iter().find(|w| w.written.id == id).cloned() else {
                return Ok(());
            };
            write.written.etag = Some(etag.to_string());
            let named: HashSet<&str> = write.piece_names().collect();
            let older = row.confirmed.iter().chain(&row.intended);
            let older = older.flat_map(AppWrite::piece_names).map(str::to_string);
            let mut sent: Vec<String> = row.sent.iter().cloned().chain(older).collect();
            sent.retain(|name| !named.contains(name.as_str()));
            sent.sort();
            sent.dedup();
            // The delete is done when a list built after it is there, and never by an older one.
            let ends = row.removal == Some(RemovalKind::Data) && write.removal_no == row.removal_no;
            let seen = if ends {
                Some((write.to, write.sum.clone()))
            } else {
                row.seen.clone()
            };
            tx.execute(
                "UPDATE data_copies SET confirmed = ?3, intended = ?4, sent = ?5,
                    last_full_at = CASE WHEN ?6 THEN ?7 ELSE last_full_at END, last_ok_at = ?7,
                    removal = CASE WHEN ?8 THEN NULL ELSE removal END, leaving = leaving OR ?8,
                    seen_n = ?9, seen_sum = ?10
                 WHERE set_name = ?1 AND page_id = ?2",
                params![
                    set,
                    page,
                    to_json(&write)?,
                    to_json(&after_confirm(&row.intended, id))?,
                    to_json(&sent)?,
                    write.full,
                    now,
                    ends,
                    seen.as_ref().map(|seen| signed(seen.0)),
                    seen.as_ref().map(|seen| seen.1.as_str())
                ],
            )?;
            Ok(())
        })?;
        self.did(Step::ListConfirmed);
        Ok(())
    }

    // ---- sending ----

    /// Steps 3 to 7.
    fn send(&self, plan: Plan, here: Here) -> Result<(), Fail> {
        let page = plan.row.page_id.clone();
        let base = plan.base.clone().unwrap_or_default();
        let full = plan.base.is_none();
        // A full copy that takes the place of another one shows up in one step.
        let one_step = full && (matches!(here, Here::Ours { .. }) || plan.row.list_vanished());
        let had = match &plan.row.confirmed {
            Some(confirmed) => confirmed.to,
            None => plan.row.reached(),
        };
        let mut next = AppWrite {
            removal_no: plan.row.removal_no,
            facts: plan.facts_sum.clone(),
            people: plan.people.clone(),
            page_version: plan.facts.page.version,
            full,
            written: Written::default(),
            ..base
        };
        let mut condition = match here {
            Here::Nothing => Condition::New,
            Here::Ours { etag, .. } => Condition::Still(etag),
        };
        let mut left = 0;
        let mut listed = false;
        let mut new_pieces = false;
        if plan.files {
            next.files = Some(self.send_files(&plan)?);
        }
        if plan.history {
            let limits = self.sender.limits;
            let mut history = histories(&self.sender.layout)
                .open(&page, HISTORY_WAIT)
                .map_err(|e| self.bad_history(&page, &e))?;
            let mut source = history
                .copy_after(next.to, limits)
                .map_err(|e| self.read_failed(&page, e))?;
            // The version the copy reaches is the one that `plan` saw.
            let base_sum = |v: &&SummedVersion| v.version.number == next.to;
            let still = source.versions().iter().find(base_sum);
            if next.to > 0 && still.is_none_or(|v| hex(&v.checksum) != next.sum) {
                return Err(Fail::Later);
            }
            loop {
                let to = match source.next() {
                    Next::Done => break,
                    Next::TooLarge { left: behind } => {
                        left = behind;
                        break;
                    }
                    Next::Piece { to, .. } => to,
                };
                // What people delete meanwhile doesn't wait for all pieces of a big app. A copy
                // that is itself part of a delete looks for no others.
                if self.under_way.borrow().len() == 1 {
                    self.deletions()?;
                }
                self.still_wanted(&page, next.removal_no)?;
                let from = next.to;
                let key = self.key(&self.current)?;
                let locked = self.write_piece(|out| {
                    let mut piece =
                        PieceWriter::history(&key, out, from, to).map_err(CopyReadError::Sink)?;
                    source.write(to, &mut piece)?;
                    piece.finish().map_err(CopyReadError::Sink)
                });
                let locked = locked.map_err(|e| self.read_failed(&page, e))?;
                self.still_wanted(&page, next.removal_no)?;
                self.send_piece(&page, &locked)?;
                next.pieces.push(Piece {
                    name: locked.name.clone(),
                    bytes: locked.bytes,
                    sha256: locked.sha256.clone(),
                    from,
                    to,
                });
                drop(locked);
                reach(&mut next, to, source.versions());
                new_pieces = true;
                if !one_step {
                    condition = self.replace_list(&plan, &mut next, &condition)?;
                    listed = true;
                }
            }
            if !new_pieces {
                let to = next.to;
                reach(&mut next, to, source.versions());
            }
        } else {
            let to = next.to;
            reach(&mut next, to, &plan.kept);
        }
        if next.to == 0 && left == 0 {
            return Err(Fail::Later);
        }
        let same = |w: &AppWrite| w.facts == next.facts && w.to == next.to;
        let nothing_new = !new_pieces && !plan.files && plan.base.as_ref().is_some_and(same);
        let less = next.to < had && plan.row.removal.is_none();
        if left > 0 && (next.to == 0 || less || nothing_new) {
            // Nothing to show, less than the copy that is there, or the same.
            return Err(Fail::Own(Code::TooLarge));
        }
        if !listed {
            self.replace_list(&plan, &mut next, &condition)?;
        }
        if left > 0 {
            return Err(Fail::Own(Code::TooLarge));
        }
        Ok(())
    }

    fn key(&self, set: &str) -> Result<LockKey, Fail> {
        let key = LockKey::parse(&self.set(set)?.recipient);
        key.ok_or(Fail::Own(Code::RecordsMissing))
    }

    /// Ends the try when a person's delete began, or was done, since it was planned.
    fn still_wanted(&self, page: &str, removal_no: i64) -> Result<(), Fail> {
        let same = self.copy(&self.current, page)?.removal_no == removal_no;
        if same && self.store().started_removal(page)?.is_none() {
            return Ok(());
        }
        Err(Fail::Later)
    }

    /// The published files of the app, as one piece.
    fn send_files(&self, plan: &Plan) -> Result<FilesPiece, Fail> {
        let page = &plan.facts.page.page_id;
        let missing = |_| Fail::Own(Code::RecordsMissing);
        let (layout, space) = (&self.sender.layout, &plan.facts.workspace.space_id);
        let hash = &plan.facts.manifest_hash;
        let files = crate::page_publish::read_app_files(layout, space, hash).map_err(missing)?;
        if files.is_empty() {
            return Err(Fail::Own(Code::RecordsMissing));
        }
        let mut contents = Vec::new();
        for (path, _) in files {
            let bytes = crate::page_publish::read_app_file(layout, space, hash, &path);
            let bytes = bytes
                .map_err(missing)?
                .ok_or(Fail::Own(Code::RecordsMissing))?;
            contents.push((path, bytes));
        }
        let key = self.key(&self.current)?;
        let write = |out| -> io::Result<Tally> {
            let mut piece = PieceWriter::files(&key, out)?;
            for (path, bytes) in &contents {
                piece.whole_file(path, 0o644, bytes)?;
            }
            piece.finish()
        };
        let locked = self.write_piece(|out| write(out).map_err(CopyReadError::Sink));
        let locked = locked.map_err(|e| self.read_failed(page, e))?;
        self.still_wanted(page, plan.row.removal_no)?;
        self.send_piece(page, &locked)?;
        Ok(FilesPiece {
            name: locked.name.clone(),
            bytes: locked.bytes,
            sha256: locked.sha256.clone(),
        })
    }

    /// Step 3: a locked piece in the work folder. Only locked bytes ever reach that folder.
    fn write_piece(
        &self,
        fill: impl FnOnce(Tally) -> Result<Tally, CopyReadError>,
    ) -> Result<LockedPiece, CopyReadError> {
        let name = random_name();
        let dir = self.sender.work_dir();
        make_work_dir(&dir).map_err(CopyReadError::Sink)?;
        let path = OnDisk(dir.join(&name));
        let out = Tally::new(&path.0, self.sender.keep_free).map_err(CopyReadError::Sink)?;
        let (bytes, sha256, md5) = fill(out)?.finish().map_err(CopyReadError::Sink)?;
        self.did(Step::PieceWritten);
        Ok(LockedPiece {
            name,
            path,
            bytes,
            sha256,
            md5,
        })
    }

    /// Step 4: its name on disk first, then the piece on the storage.
    fn send_piece(&self, page: &str, piece: &LockedPiece) -> Result<(), Fail> {
        let set = self.current.as_str();
        let row = self.write(|tx| {
            let Some(mut row) = copy_in(tx, set, page)? else {
                return Ok(None);
            };
            row.sent.push(piece.name.clone());
            tx.execute(
                "UPDATE data_copies SET sent = ?3 WHERE set_name = ?1 AND page_id = ?2",
                params![set, page, to_json(&row.sent)?],
            )?;
            Ok(Some(row))
        })?;
        let row = row.ok_or(Fail::Own(Code::RecordsMissing))?;
        self.did(Step::PieceNoted);
        let key = join(&self.folder_path(set, &row)?, &piece.name);
        let sent = self
            .storage
            .put_file(&key, &piece.path.0, piece.bytes, &piece.md5);
        if let Err(e) = self.try_ask(sent)? {
            return Err(self.whose_fault(e));
        }
        self.did(Step::PieceSent);
        match self.ask(self.storage.look(&key))? {
            Some(look) if look.size == piece.bytes => Ok(()),
            _ => Err(Fail::Own(Code::StorageError)),
        }
    }

    /// After a failed upload one small one decides: if that works, the failure is this app's own
    /// (DS-R639).
    pub(super) fn whose_fault(&self, e: StorageError) -> Fail {
        let folder = match self.set(&self.current) {
            Ok(set) => set.place.folder,
            Err(stop) => return Fail::Stop(stop),
        };
        match self.try_ask(self.storage.takes_files(&folder)) {
            Err(stop) => Fail::Stop(stop),
            Ok(Ok(())) => Fail::Own(e.code),
            Ok(Err(_)) => Fail::Stop(Stop::Failed(e)),
        }
    }

    /// Step 5 to 7: replaces the list, on the condition that it is still the one that was looked
    /// at. Answers the condition for the next one.
    fn replace_list(
        &self,
        plan: &Plan,
        next: &mut AppWrite,
        condition: &Condition,
    ) -> Result<Condition, Fail> {
        let set = self.current.as_str();
        let page = plan.row.page_id.as_str();
        let removal = plan.row.removal.is_some();
        // Once more, right before: is this history still the newest that was ever seen?
        let kept = self.kept(page)?;
        let row = self.copy(set, page)?;
        if !removal && went_back(row.seen.as_ref(), &kept) {
            return Err(Fail::Own(Code::DataWentBack));
        }
        let reached = kept.iter().find(|v| v.version.number == next.to);
        if reached.is_none_or(|v| hex(&v.checksum) != next.sum) {
            return Err(Fail::Later);
        }
        self.check_note(set)?;
        let path = self.folder_path(set, &row)?;
        let sizes = next.pieces.iter().map(|p| (&p.name, p.bytes));
        for (name, bytes) in sizes.chain(next.files.iter().map(|p| (&p.name, p.bytes))) {
            let look = self.ask(self.storage.look(&join(&path, name)))?;
            if look.is_none_or(|look| look.size != bytes) {
                self.list_is_broken(set, page)?;
                return Err(Fail::Later);
            }
        }
        let set_row = self.set(set)?;
        let set_seq = set_row.confirmed.as_ref().map(|list| list.seq);
        let (Some(set_seq), Some(code), Some(files), Some(folder)) =
            (set_seq, self.code(set), next.files.clone(), row.folder)
        else {
            return Err(Fail::Later);
        };
        next.set_seq = set_seq;
        let facts = &plan.facts;
        let list = AppList {
            format: FORMAT,
            vam_version: env!("CARGO_PKG_VERSION").to_string(),
            set: set.to_string(),
            app: folder,
            list_id: random_name(),
            written_at: rfc3339(now_ms()),
            set_seq,
            page: facts.page.clone(),
            workspace: facts.workspace.clone(),
            agent: facts.agent.clone(),
            data_set: facts.data_set.clone(),
            history: HistoryFacts {
                to: next.to,
                versions: next.versions.clone(),
                pieces: next.pieces.clone(),
            },
            files: PublishedFiles {
                page_version: next.page_version,
                piece: files,
            },
        };
        let not_locked = |e| Stop::Store(OrchestratorError::Io(e));
        let bytes = list.make(&self.key(set)?, code).map_err(not_locked)?;
        next.written = Written {
            id: list.list_id,
            size: bytes.len() as u64,
            ..Written::default()
        };
        self.intend_list(page, next)?;
        self.did(Step::ListNoted);
        let id = Some(next.written.id.as_str());
        let key = join(&path, "list");
        let put = self.storage.put(&key, &bytes, id, condition);
        match self.try_ask(put)? {
            Ok(_) => {}
            Err(e) if e.condition => {}
            Err(e) => return Err(self.whose_fault(e)),
        }
        self.did(Step::ListSent);
        // Only a look counts: it confirms ours, or shows who came first.
        let Here::Ours { etag, .. } = self.app_list(set, page)? else {
            return Err(Fail::Later);
        };
        let confirmed = self.copy(set, page)?.confirmed;
        if confirmed.is_none_or(|w| w.written.id != next.written.id) {
            return Err(Fail::Later);
        }
        // From the second piece on this is no longer a list that starts everything anew.
        next.full = false;
        self.tidy_up(set, page)?;
        Ok(Condition::Still(etag))
    }

    /// Writes down the next list, unless a delete came in between, and with it that its newest
    /// version was seen (DS-R632).
    fn intend_list(&self, page: &str, next: &AppWrite) -> Result<(), Fail> {
        let set = self.current.as_str();
        let done = self.write(|tx| {
            let Some(row) = copy_in(tx, set, page)? else {
                return Ok(false);
            };
            let started: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM data_removals
                    WHERE page_id = ?1 AND state = 'started' AND kind IN ('data', 'app'))",
                [page],
                |r| r.get(0),
            )?;
            if started || row.removal_no != next.removal_no {
                return Ok(false);
            }
            let mut intended = row.intended;
            intended.push(next.clone());
            let higher = row.seen.as_ref().is_none_or(|seen| seen.0 < next.to);
            let seen = if row.removal.is_none() && higher {
                Some((next.to, next.sum.clone()))
            } else {
                row.seen
            };
            tx.execute(
                "UPDATE data_copies SET intended = ?3, seen_n = ?4, seen_sum = ?5
                 WHERE set_name = ?1 AND page_id = ?2",
                params![
                    set,
                    page,
                    to_json(&intended)?,
                    seen.as_ref().map(|seen| signed(seen.0)),
                    seen.as_ref().map(|seen| seen.1.as_str())
                ],
            )?;
            Ok(true)
        })?;
        if done {
            return Ok(());
        }
        Err(Fail::Later)
    }

    /// A piece of the confirmed list is gone from the storage: the next try sends everything.
    pub(super) fn list_is_broken(&self, set: &str, page: &str) -> Result<(), Fail> {
        self.write(|tx| {
            let Some(row) = copy_in(tx, set, page)? else {
                return Ok(());
            };
            let Some(mut confirmed) = row.confirmed else {
                return Ok(());
            };
            confirmed.broken = true;
            tx.execute(
                "UPDATE data_copies SET confirmed = ?3 WHERE set_name = ?1 AND page_id = ?2",
                params![set, page, to_json(&confirmed)?],
            )?;
            Ok(())
        })?;
        Ok(())
    }
}

/// `next` reaches version `to`, and names every kept version up to it.
fn reach(next: &mut AppWrite, to: u64, kept: &[SummedVersion]) {
    next.holds_gone |= !all_in(&next.versions, kept);
    let up_to = kept.iter().filter(|v| v.version.number <= to);
    next.versions = up_to
        .map(|v| ListedVersion {
            n: v.version.number,
            checksum: hex(&v.checksum),
        })
        .collect();
    next.to = to;
    next.sum = next
        .versions
        .last()
        .map(|v| v.checksum.clone())
        .unwrap_or_default();
}

pub(super) fn superseded(mut write: AppWrite) -> AppWrite {
    write.written.superseded_at.get_or_insert(now_ms());
    write
}

fn disk_failed(e: &io::Error) -> Fail {
    match Reason::from(e) {
        Reason::DiskFull => Fail::Own(Code::DiskFull),
        _ => Fail::Stop(Stop::Store(OrchestratorError::StorageUnavailable)),
    }
}

/// Makes the work folder, readable for VAM alone.
pub(super) fn make_work_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// A file that goes when this is dropped. A kill leaves it, and the next start removes it.
struct OnDisk(PathBuf);

impl Drop for OnDisk {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct LockedPiece {
    name: String,
    path: OnDisk,
    bytes: u64,
    sha256: String,
    /// As the storage wants it.
    md5: String,
}

/// Writes a locked file and sums it up, and stops before the disk is full (DS-R622).
struct Tally {
    out: BufWriter<File>,
    dir: PathBuf,
    keep_free: u64,
    sha256: Sha256,
    md5: Md5,
    bytes: u64,
    look_at: u64,
}

/// Whether the next bytes fit without eating into what stays free.
fn has_room(dir: &Path, keep_free: u64) -> io::Result<()> {
    let free = vam_storage::image_snapshot::free_bytes(dir)?;
    if free < keep_free.saturating_add(LOOK_AT_DISK) {
        return Err(io::Error::from_raw_os_error(libc::ENOSPC));
    }
    Ok(())
}

impl Tally {
    fn new(path: &Path, keep_free: u64) -> io::Result<Self> {
        let dir = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        // Before the first byte, because the locking hides what error its header meets.
        has_room(&dir, keep_free)?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        Ok(Self {
            out: BufWriter::with_capacity(256 * 1024, file),
            dir,
            keep_free,
            sha256: Sha256::new(),
            md5: Md5::default(),
            bytes: 0,
            look_at: LOOK_AT_DISK,
        })
    }

    fn finish(mut self) -> io::Result<(u64, String, String)> {
        self.out.flush()?;
        let md5 = base64::engine::general_purpose::STANDARD.encode(md5::Digest::finalize(self.md5));
        Ok((self.bytes, hex(&self.sha256.finalize()), md5))
    }
}

impl Write for Tally {
    fn write(&mut self, part: &[u8]) -> io::Result<usize> {
        if self.bytes >= self.look_at {
            has_room(&self.dir, self.keep_free)?;
            self.look_at = self.bytes + LOOK_AT_DISK;
        }
        let written = self.out.write(part)?;
        self.sha256.update(&part[..written]);
        md5::Digest::update(&mut self.md5, &part[..written]);
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
