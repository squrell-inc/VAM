//! One round of the sender: deletions, the set's list, the apps, and the sets that a new key
//! replaced (DS-R615, and the table "One app in one round" of the spec).
//!
//! A round runs on a thread of its own and makes one request at a time. Each request waits for
//! its turn, so a change of the settings gets in between, and the round then stops.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use vam_storage::copy_format::{CheckCode, LockKey, TakeOver};
use vam_storage::history_file::copy::PieceLimits;
use vam_storage::Drive9Layout;

use super::line::Looked;
use super::records::{CopyRow, Refused, SetRow, SetState};
use super::storage::{Storage, StorageError};
use super::{Code, Step};
use crate::data_sets::now_ms;
use crate::error::OrchestratorError;
use crate::node_copies::StorageSettings;
use crate::secrets::copies::CopiesSecretError;
use crate::secrets::SecretsVault;
use crate::workflow::SqliteWorkflowStore;

pub(super) const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Everything the sender works with.
#[derive(Clone)]
pub struct Sender {
    pub store: Arc<SqliteWorkflowStore>,
    pub vault: Arc<SecretsVault>,
    pub layout: Drive9Layout,
    pub limits: PieceLimits,
    /// How much of the disk stays free.
    pub keep_free: u64,
    /// Told after each step, for tests that watch or stop the sender there.
    pub watch: Arc<dyn Fn(Step) + Send + Sync>,
}

/// Why a round ends before its end.
#[derive(Debug)]
pub enum Stop {
    /// The settings changed.
    Changed,
    /// Another machine makes these copies now.
    TakenOver,
    /// The storage can't be used, or something else that every app needs is missing.
    Failed(StorageError),
    Store(OrchestratorError),
}

/// Why one app, or one set, wasn't brought up to date.
#[derive(Debug)]
pub enum Fail {
    /// Nothing else can go on either.
    Stop(Stop),
    /// A reason of its own.
    Own(Code),
    /// Something changed meanwhile, or is in use. The next round tries again.
    Later,
}

impl From<OrchestratorError> for Stop {
    fn from(e: OrchestratorError) -> Self {
        Self::Store(e)
    }
}

impl From<Refused> for Stop {
    fn from(e: Refused) -> Self {
        match e {
            Refused::Changed => Self::Changed,
            Refused::Database(e) => Self::Store(e),
        }
    }
}

impl<E: Into<Stop>> From<E> for Fail {
    fn from(e: E) -> Self {
        Self::Stop(e.into())
    }
}

/// How a round ended.
#[derive(Debug)]
pub enum Ended {
    /// Copies are off, or another machine makes them.
    Idle,
    Done,
    Failed(StorageError),
    /// The settings changed. The next round comes at once.
    Changed,
    TakenOver,
    /// VAM's own database failed.
    Broken,
}

pub(super) struct Round<'s> {
    pub(super) sender: &'s Sender,
    rt: tokio::runtime::Handle,
    pub(super) generation: i64,
    pub(super) storage: Storage,
    /// Today's set.
    pub(super) current: String,
    /// The check code of each live set, or `None` when it isn't the one of the set's row.
    codes: HashMap<String, Option<CheckCode>>,
    /// Deletions that failed in this round, so they aren't tried before every app again.
    pub(super) failed_deletes: RefCell<HashSet<(String, String, i64)>>,
    /// Apps that are being copied right now.
    pub(super) under_way: RefCell<Vec<String>>,
}

impl Sender {
    pub fn new(
        store: Arc<SqliteWorkflowStore>,
        vault: Arc<SecretsVault>,
        layout: Drive9Layout,
    ) -> Self {
        Self {
            store,
            vault,
            layout,
            limits: PieceLimits::default(),
            keep_free: 1 << 30,
            watch: Arc::new(|_| ()),
        }
    }

    /// Where locked files wait to be sent.
    pub fn work_dir(&self) -> PathBuf {
        self.layout.data_sets_dir().join("copies-work")
    }

    /// Runs one round and writes down how it ended. Blocks: never call it on a thread of `rt`.
    pub fn round(&self, rt: &tokio::runtime::Handle) -> Ended {
        // An empty stand-in database says nothing about what is on the storage (DS-R642).
        if self.store.is_degraded() {
            return Ended::Idle;
        }
        let _alone = {
            let round = &self.store.copies_line.round;
            round.lock().unwrap_or_else(|p| p.into_inner())
        };
        let status = match self.store.copies_status() {
            Ok(Some(status)) if status.settings.enabled && status.state != "taken_over" => status,
            Ok(_) => return Ended::Idle,
            Err(e) => {
                tracing::error!("the copies can't be read: {e}");
                return Ended::Broken;
            }
        };
        let began = std::time::Instant::now();
        let known = &self.store.copies_line.needs;
        known.lock().unwrap_or_else(|p| p.into_inner()).clear();
        let mut keeps_old_files = false;
        let done = Round::begin(self, rt, status.generation, &status).and_then(|round| {
            let done = round.run();
            keeps_old_files = round.storage.keeps_old_files();
            done
        });
        let (ended, problem) = match done {
            Ok(None) => (Ended::Done, None),
            Ok(Some(code)) => {
                let e = StorageError::of(code);
                (Ended::Failed(e.clone()), Some(e))
            }
            Err(Stop::Failed(e)) => (Ended::Failed(e.clone()), Some(e)),
            Err(Stop::Changed) => return Ended::Changed,
            Err(Stop::TakenOver) => {
                self.taken_over(status.generation);
                return Ended::TakenOver;
            }
            Err(Stop::Store(e)) => {
                tracing::error!("a round of the copies stopped: {e}");
                return Ended::Broken;
            }
        };
        if let Err(e) = self.finish(status.generation, problem.as_ref(), keeps_old_files) {
            match e {
                Refused::Changed => return Ended::Changed,
                Refused::Database(e) => {
                    tracing::error!("a round of the copies isn't noted: {e}");
                    return Ended::Broken;
                }
            }
        }
        match &problem {
            None => tracing::debug!(
                ms = began.elapsed().as_millis() as u64,
                "copies: round done"
            ),
            Some(e) => tracing::warn!(
                code = e.code.as_str(),
                storage_code = e.storage_code.as_deref().unwrap_or_default(),
                "copies: round failed"
            ),
        }
        ended
    }

    pub(super) fn taken_over(&self, generation: i64) {
        let done = self.store.copies_write(generation, |tx| {
            tx.execute(
                "UPDATE node_copies_settings SET state = 'taken_over', state_since = ?1,
                    taken_over = 1, since_notice_ms = NULL
                 WHERE id = 1 AND state <> 'taken_over'",
                [now_ms()],
            )
        });
        match done {
            Ok(_) => tracing::warn!("copies: another machine was restored from them, so they stop"),
            Err(e) => tracing::error!("copies: the take-over isn't noted: {e:?}"),
        }
        super::notice::look(&self.store, 0);
    }

    /// Writes down how a round went (DS-R625, R638).
    fn finish(
        &self,
        generation: i64,
        problem: Option<&StorageError>,
        keeps_old_files: bool,
    ) -> Result<(), Refused> {
        let numbers = super::view::numbers(&self.store, &self.layout)?;
        let error = problem.map(|e| super::records::LastError {
            code: e.code.as_str().to_string(),
            at: now_ms(),
            storage_code: e.storage_code.clone(),
        });
        self.store.copies_write(generation, |tx| {
            let error = error.as_ref().map(super::records::to_json).transpose()?;
            tx.execute(
                "UPDATE node_copies_settings SET last_error = ?1,
                    failed_rounds = CASE WHEN ?1 IS NULL THEN 0 ELSE failed_rounds + 1 END,
                    failing_ms = CASE WHEN ?1 IS NULL THEN 0 ELSE failing_ms END,
                    last_copy_at = CASE WHEN ?1 IS NULL AND ?2 THEN ?3 ELSE last_copy_at END,
                    keeps_old_files = keeps_old_files OR ?4
                 WHERE id = 1",
                rusqlite::params![error, numbers.nothing_waits(), now_ms(), keeps_old_files],
            )
        })?;
        super::notice::look(&self.store, 0);
        Ok(())
    }
}

/// Everything of a set that VAM still works on.
pub(super) fn is_live(set: &SetRow) -> bool {
    set.state != SetState::Left
}

impl<'s> Round<'s> {
    pub(super) fn begin(
        sender: &'s Sender,
        rt: &tokio::runtime::Handle,
        generation: i64,
        status: &super::records::Status,
    ) -> Result<Self, Stop> {
        let failed = |code| Stop::Failed(StorageError::of(code));
        let settings: &StorageSettings = status
            .settings
            .storage
            .as_ref()
            .ok_or_else(|| failed(Code::StorageError))?;
        let sets = sender.store.copy_sets()?;
        // Without the row of today's set nothing is known of what is there (DS-R645).
        let current = sets
            .iter()
            .find(|set| set.state == SetState::Current)
            .filter(|set| status.set_name.as_ref() == Some(&set.name))
            .ok_or_else(|| failed(Code::RecordsMissing))?;
        let storage = match crate::node_copies::open_storage(&sender.vault, settings) {
            Ok(storage) => storage.map_err(Stop::Failed)?,
            Err(CopiesSecretError::Vault(
                e @ (OrchestratorError::StorageUnavailable | OrchestratorError::Database(_)),
            )) => return Err(e.into()),
            Err(_) => return Err(failed(Code::PasswordMissing)),
        };
        let mut codes = HashMap::new();
        for set in sets.iter().filter(|set| is_live(set)) {
            let key = LockKey::parse(&set.recipient);
            let code = key.and_then(|key| sender.vault.copies_check_code(&key).ok());
            let code = code.filter(|code| code.checksum() == set.check_sum);
            codes.insert(set.name.clone(), code);
        }
        Ok(Self {
            sender,
            rt: rt.clone(),
            generation,
            storage,
            current: current.name.clone(),
            codes,
            failed_deletes: RefCell::default(),
            under_way: RefCell::default(),
        })
    }

    /// Answers a reason that isn't the storage's when the set couldn't be brought up to date.
    fn run(&self) -> Result<Option<Code>, Stop> {
        // Before anything else: the old machine has to stop first (DS-R722).
        self.after_restore()?;
        let sets = self.live_sets()?;
        for set in &sets {
            self.check_note(&set.name)?;
        }
        for set in &sets {
            let looked = self.line().looked(&set.name);
            let today = set
                .looked_at
                .is_some_and(|at| (now_ms() - at).abs() < DAY_MS);
            if looked.is_none() || !today {
                self.look_at_set(&set.name)?;
            }
        }
        self.deletions()?;
        self.assign_folders()?;
        self.write_set_list(&self.current)?;
        for page in self.apps_in_turn()? {
            self.deletions()?;
            self.try_app(&page)?;
        }
        self.retire_sets()?;
        let signed = |set: &SetRow| self.code(&set.name).is_some();
        let unsigned = self.live_sets()?.iter().any(|set| !signed(set));
        Ok(unsigned.then_some(Code::CheckCodeChanged))
    }

    fn apps_in_turn(&self) -> Result<Vec<String>, Stop> {
        let rows = self.store().copies_of_set(&self.current)?;
        let wanted = rows
            .into_iter()
            .filter(|row| row.folder.is_some() && !row.app_deleted());
        Ok(wanted.map(|row| row.page_id).collect())
    }

    /// One app, and how it went.
    fn try_app(&self, page: &str) -> Result<(), Stop> {
        let done = self.copy_app(page);
        self.note_try(&self.current, page, done)
    }

    /// Writes down how a try of one app went, and passes on what stops the round.
    pub(super) fn note_try(
        &self,
        set: &str,
        page: &str,
        done: Result<(), Fail>,
    ) -> Result<(), Stop> {
        let problem = match done {
            Err(Fail::Stop(stop)) => {
                if let Stop::Failed(_) = &stop {
                    self.write(|tx| Self::tried(tx, set, page, false, None))?;
                }
                return Err(stop);
            }
            Ok(()) => return Ok(self.write(|tx| Self::tried(tx, set, page, true, None))?),
            Err(Fail::Later) => None,
            Err(Fail::Own(Code::CantDelete)) if self.nobody_waits(set, page)? => {
                // Everything is copied, and an old file stays that nobody asked to delete.
                tracing::warn!(
                    page,
                    "copies: the storage doesn't delete an old file of an app"
                );
                let left = Some(Code::CantDelete);
                return Ok(self.write(|tx| Self::tried(tx, set, page, true, left))?);
            }
            Err(Fail::Own(code)) => Some(code),
        };
        if let Some(code) = problem {
            tracing::warn!(page, code = code.as_str(), "copies: an app isn't copied");
        }
        Ok(self.write(|tx| Self::tried(tx, set, page, false, problem))?)
    }

    fn nobody_waits(&self, set: &str, page: &str) -> Result<bool, Stop> {
        let row = self.store().copy_of(set, page)?;
        Ok(row.is_some_and(|row| !row.leaving && row.removal.is_none()))
    }

    fn tried(
        tx: &rusqlite::Transaction<'_>,
        set: &str,
        page: &str,
        good: bool,
        problem: Option<Code>,
    ) -> rusqlite::Result<()> {
        let now = now_ms();
        let sql = if good {
            "UPDATE data_copies SET last_try_at = ?3, last_ok_at = ?3, first_failed_at = NULL,
                waiting_ms = 0, problem = ?4
             WHERE set_name = ?1 AND page_id = ?2"
        } else {
            // A copy that went back stays marked, whatever else goes wrong.
            "UPDATE data_copies SET last_try_at = ?3,
                first_failed_at = coalesce(first_failed_at, ?3),
                problem = CASE WHEN problem = 'data_went_back' AND removal IS NULL THEN problem
                               ELSE coalesce(?4, problem) END
             WHERE set_name = ?1 AND page_id = ?2"
        };
        tx.execute(
            sql,
            rusqlite::params![set, page, now, problem.map(Code::as_str)],
        )?;
        Ok(())
    }

    // ---- what every step uses ----

    pub(super) fn store(&self) -> &SqliteWorkflowStore {
        &self.sender.store
    }

    pub(super) fn line(&self) -> &super::line::Line {
        &self.sender.store.copies_line
    }

    pub(super) fn did(&self, step: Step) {
        (self.sender.watch)(step);
    }

    pub(super) fn code(&self, set: &str) -> Option<&CheckCode> {
        self.codes.get(set)?.as_ref()
    }

    pub(super) fn write<T>(
        &self,
        write: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, Refused> {
        self.store().copies_write(self.generation, write)
    }

    pub(super) fn live_sets(&self) -> Result<Vec<SetRow>, Stop> {
        let mut sets = self.store().copy_sets()?;
        sets.retain(is_live);
        Ok(sets)
    }

    /// The row of a live set. One that isn't there any more ends the round.
    pub(super) fn set(&self, name: &str) -> Result<SetRow, Stop> {
        let sets = self.live_sets()?;
        let set = sets.into_iter().find(|set| set.name == name);
        set.ok_or_else(|| Stop::Failed(StorageError::of(Code::RecordsMissing)))
    }

    pub(super) fn copy(&self, set: &str, page: &str) -> Result<CopyRow, Fail> {
        let row = self.store().copy_of(set, page)?;
        row.ok_or(Fail::Own(Code::RecordsMissing))
    }

    /// One request, when it is its turn and the settings are still those of this round.
    pub(super) fn try_ask<T>(
        &self,
        request: impl Future<Output = Result<T, StorageError>>,
    ) -> Result<Result<T, StorageError>, Stop> {
        self.rt.block_on(async {
            let _turn = self.line().turn.lock().await;
            let status = self.store().copies_status()?;
            if status.map(|status| status.generation) != Some(self.generation) {
                return Err(Stop::Changed);
            }
            Ok(request.await)
        })
    }

    pub(super) fn ask<T>(
        &self,
        request: impl Future<Output = Result<T, StorageError>>,
    ) -> Result<T, Stop> {
        self.try_ask(request)?.map_err(Stop::Failed)
    }

    /// Stops everything when a signed note says that another machine makes these copies now
    /// (DS-R637).
    pub(super) fn check_note(&self, set: &str) -> Result<(), Stop> {
        let key = super::storage::join(&self.set(set)?.path(), "taken-over");
        let Some(note) = self.ask(self.storage.read_small(&key))? else {
            return Ok(());
        };
        let Some(code) = self.code(set) else {
            // It may be a good one, and nobody can tell.
            return Err(Stop::Failed(StorageError::of(Code::CheckCodeChanged)));
        };
        match TakeOver::read(&note, set, code) {
            None => {
                tracing::warn!("copies: a take-over note with a wrong signature is ignored");
                Ok(())
            }
            Some(note) => {
                if self.is_own_set(&note.by)? {
                    Ok(())
                } else {
                    Err(Stop::TakenOver)
                }
            }
        }
    }

    /// Whether every folder of a set is known: a look since vamd started found none without a row,
    /// and every one in its confirmed list has one (DS-R645).
    pub(super) fn all_known_in(
        &self,
        conn: &rusqlite::Connection,
        set: &SetRow,
    ) -> rusqlite::Result<bool> {
        if self.line().looked(&set.name) != Some(Looked::AllKnown) {
            return Ok(false);
        }
        let rows = super::records::copies_in(conn, &set.name)?;
        let known: HashSet<&str> = rows
            .iter()
            .filter_map(|row| row.folder.as_deref())
            .collect();
        let listed = set.confirmed.iter().flat_map(|list| &list.apps);
        Ok(listed.into_iter().all(|app| known.contains(app.as_str())))
    }
}
