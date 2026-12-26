//! What VAM knows about its copies: the tables `node_copies_settings`, `data_copy_sets` and
//! `data_copies`.
//!
//! A step on the storage always follows the row that says it will happen, forced to disk, so after
//! a kill the rows say what may be there.

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use vam_storage::copy_format::{FilesPiece, ListedVersion, Piece};

use super::Code;
use crate::data_sets::now_ms;
use crate::data_sets::removals::RemovalKind;
use crate::error::OrchestratorError;
use crate::node_copies::{CopiesSettings, Place};
use crate::workflow::SqliteWorkflowStore;

pub(super) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS node_copies_settings (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        settings_json TEXT NOT NULL,
        -- Today's set. NULL until copies were on for the first time.
        set_name TEXT,
        -- One higher at each change. A round that began with an older one stops.
        generation INTEGER NOT NULL,
        -- Seconds. Each change gets another one.
        updated_at INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('off', 'working', 'failing', 'stopped', 'taken_over')),
        state_since INTEGER NOT NULL,
        last_copy_at INTEGER,
        last_error TEXT,
        failed_rounds INTEGER NOT NULL DEFAULT 0,
        -- How long the storage has failed, on the running clock.
        failing_ms INTEGER NOT NULL DEFAULT 0,
        -- How long ago the notice was sent, on the running clock. NULL: none is open.
        since_notice_ms INTEGER,
        -- 1: today's set was brought back on another machine. Stays while copies are off.
        taken_over INTEGER NOT NULL DEFAULT 0,
        keeps_old_files INTEGER NOT NULL DEFAULT 0,
        -- JSON list: sets in the same folder that no row names.
        unknown_sets TEXT NOT NULL DEFAULT '[]'
    );
    -- One row per set of copies. 'current': today's. 'replaced': VAM is removing it. 'left': VAM
    -- never touches it again.
    CREATE TABLE IF NOT EXISTS data_copy_sets (
        name TEXT PRIMARY KEY NOT NULL,
        endpoint TEXT NOT NULL,
        bucket TEXT NOT NULL,
        folder TEXT NOT NULL,
        recipient TEXT NOT NULL,
        check_name TEXT NOT NULL,
        -- A checksum of the check code, so that another one is noticed.
        check_sum TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('current', 'replaced', 'left')),
        why TEXT,
        state_at INTEGER NOT NULL,
        -- JSON list: people of the set this one replaces. A list without one of them isn't sent.
        must_have_users TEXT NOT NULL DEFAULT '[]',
        seq INTEGER NOT NULL DEFAULT 0,
        confirmed TEXT,
        intended TEXT NOT NULL DEFAULT '[]',
        problem TEXT,
        -- How long `problem` has lasted, on the running clock.
        waiting_ms INTEGER NOT NULL DEFAULT 0,
        looked_at INTEGER
    );
    CREATE UNIQUE INDEX IF NOT EXISTS idx_data_copy_sets_current
        ON data_copy_sets(state) WHERE state = 'current';
    -- One row per set and app.
    CREATE TABLE IF NOT EXISTS data_copies (
        set_name TEXT NOT NULL,
        page_id TEXT NOT NULL,
        -- The app's folder in the set. NULL until it gets one.
        folder TEXT UNIQUE,
        confirmed TEXT,
        intended TEXT NOT NULL DEFAULT '[]',
        -- JSON list: pieces that were sent, or may have been, and that no list names.
        sent TEXT NOT NULL DEFAULT '[]',
        last_full_at INTEGER,
        last_ok_at INTEGER,
        last_try_at INTEGER,
        first_failed_at INTEGER,
        -- How long a change or deletion has waited after a failed try, on the running clock.
        waiting_ms INTEGER NOT NULL DEFAULT 0,
        problem TEXT,
        -- The newest version VAM saw in the history.
        seen_n INTEGER,
        seen_sum TEXT,
        -- A person deleted the data or the app, and the copy doesn't show it yet.
        removal TEXT CHECK (removal IN ('data', 'app')),
        removal_no INTEGER NOT NULL DEFAULT 0,
        -- The deleted app's files are gone. The row stays until late requests can't bring any back.
        files_gone INTEGER NOT NULL DEFAULT 0,
        -- A delete has left the copies here, and the audit log doesn't say so yet.
        leaving INTEGER NOT NULL DEFAULT 0,
        -- When a set list with the folder in `removedApps` was confirmed.
        taken_off_at INTEGER,
        -- For a set this machine was restored from: whether the app came back whole.
        restored_whole INTEGER,
        -- VAM has begun to remove the app from there, because today's set has it.
        going INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (set_name, page_id)
    );
    CREATE INDEX IF NOT EXISTS idx_data_copies_page ON data_copies(page_id);
";

/// How long an unconfirmed write may still arrive.
pub const LATE_MS: i64 = 24 * 60 * 60 * 1000;

/// A list as VAM wrote it, or was about to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Written {
    /// The list id, which the storage shows without the list being read.
    pub id: String,
    pub size: u64,
    pub etag: Option<String>,
    /// When a later write was confirmed.
    pub superseded_at: Option<i64>,
}

/// One write of an app's list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppWrite {
    pub written: Written,
    /// The delete it was built after.
    pub removal_no: i64,
    pub to: u64,
    pub sum: String,
    pub versions: Vec<ListedVersion>,
    pub pieces: Vec<Piece>,
    pub files: Option<FilesPiece>,
    /// The published version `files` holds.
    pub page_version: i64,
    /// A checksum of the facts in the list.
    pub facts: String,
    pub set_seq: u64,
    /// The people it names, as far as VAM's user table had them.
    #[serde(default)]
    pub people: Vec<String>,
    /// The pieces hold everything, and nothing of an earlier list.
    pub full: bool,
    /// The pieces also hold rows of versions that left the history before this list was written,
    /// so nothing in `versions` shows it any more (DS-R620).
    #[serde(default)]
    pub holds_gone: bool,
    /// A look didn't find one of the pieces, so nothing can be added to this list.
    #[serde(default)]
    pub broken: bool,
}

impl AppWrite {
    pub fn piece_names(&self) -> impl Iterator<Item = &str> {
        let history = self.pieces.iter().map(|p| p.name.as_str());
        history.chain(self.files.iter().map(|p| p.name.as_str()))
    }
}

/// One write of a set's list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetWrite {
    pub written: Written,
    pub seq: u64,
    pub users: Vec<String>,
    pub apps: Vec<String>,
    pub removed: Vec<String>,
    pub facts: String,
}

/// Lists that carry their [`Written`] part.
pub trait IsWrite: Clone + Serialize + DeserializeOwned {
    fn written(&self) -> &Written;
    fn written_mut(&mut self) -> &mut Written;
}

impl IsWrite for AppWrite {
    fn written(&self) -> &Written {
        &self.written
    }
    fn written_mut(&mut self) -> &mut Written {
        &mut self.written
    }
}

impl IsWrite for SetWrite {
    fn written(&self) -> &Written {
        &self.written
    }
    fn written_mut(&mut self) -> &mut Written {
        &mut self.written
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetState {
    Current,
    Replaced,
    Left,
}

impl SetState {
    fn parse(text: &str) -> Self {
        match text {
            "current" => Self::Current,
            "replaced" => Self::Replaced,
            _ => Self::Left,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetRow {
    pub name: String,
    pub place: Place,
    pub recipient: String,
    pub check_sum: String,
    pub created_at: i64,
    pub state: SetState,
    pub why: Option<String>,
    pub state_at: i64,
    pub must_have_users: Vec<String>,
    pub seq: u64,
    pub confirmed: Option<SetWrite>,
    pub intended: Vec<SetWrite>,
    pub problem: Option<Code>,
    /// The last look at everything in the set, milliseconds.
    pub looked_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRow {
    pub set_name: String,
    pub page_id: String,
    pub folder: Option<String>,
    pub confirmed: Option<AppWrite>,
    pub intended: Vec<AppWrite>,
    pub sent: Vec<String>,
    pub last_full_at: Option<i64>,
    pub last_try_at: Option<i64>,
    pub first_failed_at: Option<i64>,
    pub waiting_ms: i64,
    pub problem: Option<Code>,
    pub seen: Option<(u64, String)>,
    pub removal: Option<RemovalKind>,
    pub removal_no: i64,
    pub files_gone: bool,
    pub leaving: bool,
    pub taken_off_at: Option<i64>,
    pub restored_whole: Option<bool>,
    pub going: bool,
}

impl SetRow {
    /// This machine was brought back from it, so it has rules of its own (DS-R724, R725).
    pub fn is_restored(&self) -> bool {
        self.why.as_deref() == Some(crate::node_copies::RESTORED)
    }
}

impl CopyRow {
    /// Whether anything of the app is, or may be, in the set.
    pub fn may_be_there(&self) -> bool {
        self.folder.is_some()
            && (self.confirmed.is_some() || !self.intended.is_empty() || !self.sent.is_empty())
    }

    /// The newest version that a list of this app reaches, or reached until it vanished from the
    /// storage.
    pub fn reached(&self) -> u64 {
        let since = |w: &&AppWrite| w.removal_no == self.removal_no;
        let writes = self.intended.iter().filter(since).chain(&self.confirmed);
        writes.map(|w| w.to).max().unwrap_or(0)
    }

    /// Whether the app's list vanished from the storage and nothing took its place. Its pieces may
    /// be the newest bytes there are.
    pub fn list_vanished(&self) -> bool {
        let was =
            |w: &AppWrite| w.written.superseded_at.is_some() && w.removal_no == self.removal_no;
        self.confirmed.is_none() && self.intended.iter().any(was)
    }

    pub fn app_deleted(&self) -> bool {
        self.removal == Some(RemovalKind::App)
    }
}

fn json<T: DeserializeOwned>(r: &Row<'_>, at: usize) -> rusqlite::Result<T> {
    let text: String = r.get(at)?;
    parsed(&text, at)
}

fn maybe_json<T: DeserializeOwned>(r: &Row<'_>, at: usize) -> rusqlite::Result<Option<T>> {
    let text: Option<String> = r.get(at)?;
    text.map(|text| parsed(&text, at)).transpose()
}

fn parsed<T: DeserializeOwned>(text: &str, at: usize) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(at, rusqlite::types::Type::Text, Box::new(e))
    })
}

pub(super) fn from_json<T: DeserializeOwned>(text: &str) -> rusqlite::Result<T> {
    parsed(text, 0)
}

pub(crate) fn to_json<T: Serialize + ?Sized>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

/// Numbers of versions and lists as SQLite keeps them.
pub(crate) fn unsigned(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

pub(crate) fn signed(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

const SET_COLUMNS: &str = "name, endpoint, bucket, folder, recipient, check_sum, created_at, \
    state, why, state_at, must_have_users, seq, confirmed, intended, problem, looked_at";

fn set_row(r: &Row<'_>) -> rusqlite::Result<SetRow> {
    let problem: Option<String> = r.get(14)?;
    Ok(SetRow {
        name: r.get(0)?,
        place: Place {
            endpoint: r.get(1)?,
            bucket: r.get(2)?,
            folder: r.get(3)?,
        },
        recipient: r.get(4)?,
        check_sum: r.get(5)?,
        created_at: r.get(6)?,
        state: SetState::parse(&r.get::<_, String>(7)?),
        why: r.get(8)?,
        state_at: r.get(9)?,
        must_have_users: json(r, 10)?,
        seq: unsigned(r.get(11)?),
        confirmed: maybe_json(r, 12)?,
        intended: json(r, 13)?,
        problem: problem.as_deref().and_then(Code::parse),
        looked_at: r.get(15)?,
    })
}

const COPY_COLUMNS: &str = "set_name, page_id, folder, confirmed, intended, sent, last_full_at, \
    last_try_at, first_failed_at, waiting_ms, problem, seen_n, seen_sum, removal, \
    removal_no, files_gone, taken_off_at, restored_whole, leaving, going";

fn copy_row(r: &Row<'_>) -> rusqlite::Result<CopyRow> {
    let problem: Option<String> = r.get(10)?;
    let seen: (Option<i64>, Option<String>) = (r.get(11)?, r.get(12)?);
    let removal: Option<String> = r.get(13)?;
    Ok(CopyRow {
        set_name: r.get(0)?,
        page_id: r.get(1)?,
        folder: r.get(2)?,
        confirmed: maybe_json(r, 3)?,
        intended: json(r, 4)?,
        sent: json(r, 5)?,
        last_full_at: r.get(6)?,
        last_try_at: r.get(7)?,
        first_failed_at: r.get(8)?,
        waiting_ms: r.get(9)?,
        problem: problem.as_deref().and_then(Code::parse),
        seen: seen.0.map(unsigned).zip(seen.1),
        removal: removal.map(|kind| match kind.as_str() {
            "app" => RemovalKind::App,
            _ => RemovalKind::Data,
        }),
        removal_no: r.get(14)?,
        files_gone: r.get(15)?,
        taken_off_at: r.get(16)?,
        restored_whole: r.get(17)?,
        leaving: r.get(18)?,
        going: r.get(19)?,
    })
}

/// What `node_copies_settings` says besides the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub settings: CopiesSettings,
    pub set_name: Option<String>,
    pub generation: i64,
    /// Seconds.
    pub updated_at: i64,
    pub state: String,
    pub state_since: i64,
    pub last_copy_at: Option<i64>,
    pub last_error: Option<LastError>,
    pub failed_rounds: u32,
    pub failing_ms: i64,
    pub since_notice_ms: Option<i64>,
    /// Today's set was brought back on another machine.
    pub taken_over: bool,
    pub keeps_old_files: bool,
    pub unknown_sets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastError {
    pub code: String,
    /// Milliseconds.
    pub at: i64,
    pub storage_code: Option<String>,
}

pub(crate) fn status_in(conn: &Connection) -> rusqlite::Result<Option<Status>> {
    conn.query_row(
        "SELECT settings_json, set_name, generation, updated_at, state, state_since, last_copy_at,
                last_error, failed_rounds, failing_ms, since_notice_ms, keeps_old_files,
                unknown_sets, taken_over
         FROM node_copies_settings WHERE id = 1",
        [],
        |r| {
            Ok(Status {
                settings: json(r, 0)?,
                set_name: r.get(1)?,
                generation: r.get(2)?,
                updated_at: r.get(3)?,
                state: r.get(4)?,
                state_since: r.get(5)?,
                last_copy_at: r.get(6)?,
                last_error: maybe_json(r, 7)?,
                failed_rounds: r.get(8)?,
                failing_ms: r.get(9)?,
                since_notice_ms: r.get(10)?,
                keeps_old_files: r.get(11)?,
                unknown_sets: json(r, 12)?,
                taken_over: r.get(13)?,
            })
        },
    )
    .optional()
}

pub(crate) fn sets_in(conn: &Connection) -> rusqlite::Result<Vec<SetRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SET_COLUMNS} FROM data_copy_sets ORDER BY created_at, rowid"
    ))?;
    let rows = stmt.query_map([], set_row)?;
    rows.collect()
}

pub(crate) fn copies_in(conn: &Connection, set: &str) -> rusqlite::Result<Vec<CopyRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COPY_COLUMNS} FROM data_copies WHERE set_name = ?1
         ORDER BY last_try_at IS NOT NULL, last_try_at, rowid"
    ))?;
    let rows = stmt.query_map([set], copy_row)?;
    rows.collect()
}

pub(crate) fn copy_in(
    conn: &Connection,
    set: &str,
    page: &str,
) -> rusqlite::Result<Option<CopyRow>> {
    let sql =
        format!("SELECT {COPY_COLUMNS} FROM data_copies WHERE set_name = ?1 AND page_id = ?2");
    conn.query_row(&sql, [set, page], copy_row).optional()
}

/// Notes that a person's delete is done, for the copies (DS-R629). In the transaction that sets
/// the mark to `done`, whether copies are on or off.
pub(crate) fn note_removal_in(
    conn: &Connection,
    page_id: &str,
    kind: RemovalKind,
) -> rusqlite::Result<()> {
    // A deleted app without a folder is in no copy and never will be.
    if kind == RemovalKind::App {
        conn.execute(
            "DELETE FROM data_copies WHERE page_id = ?1 AND folder IS NULL",
            [page_id],
        )?;
    }
    conn.execute(
        "UPDATE data_copies
         SET removal = CASE WHEN removal = 'app' THEN 'app' ELSE ?2 END,
             removal_no = removal_no + 1, problem = NULL
         WHERE page_id = ?1 AND files_gone = 0",
        params![page_id, kind.as_str()],
    )?;
    Ok(())
}

/// Why a write was not made.
#[derive(Debug)]
pub enum Refused {
    /// The settings changed since the round began.
    Changed,
    Database(OrchestratorError),
}

impl From<OrchestratorError> for Refused {
    fn from(e: OrchestratorError) -> Self {
        Self::Database(e)
    }
}

impl SqliteWorkflowStore {
    pub(crate) fn copies_status(&self) -> Result<Option<Status>, OrchestratorError> {
        Ok(status_in(&*self.pages_conn()?)?)
    }

    pub(crate) fn copy_sets(&self) -> Result<Vec<SetRow>, OrchestratorError> {
        Ok(sets_in(&*self.pages_conn()?)?)
    }

    /// The apps of a set, the one that has waited longest since its last try first.
    pub(crate) fn copies_of_set(&self, set: &str) -> Result<Vec<CopyRow>, OrchestratorError> {
        Ok(copies_in(&*self.pages_conn()?, set)?)
    }

    pub(crate) fn copy_of(
        &self,
        set: &str,
        page: &str,
    ) -> Result<Option<CopyRow>, OrchestratorError> {
        Ok(copy_in(&*self.pages_conn()?, set, page)?)
    }

    /// One transaction, forced to disk, and only while the settings are those of `generation`.
    pub(crate) fn copies_write<T>(
        &self,
        generation: i64,
        write: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, Refused> {
        let done = self.durably(|conn| {
            let tx = conn.transaction()?;
            let now: Option<i64> = tx
                .query_row(
                    "SELECT generation FROM node_copies_settings WHERE id = 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            if now != Some(generation) {
                return Ok(None);
            }
            let done = write(&tx)?;
            tx.commit()?;
            Ok(Some(done))
        })?;
        done.ok_or(Refused::Changed)
    }
}

/// `writes` after `confirmed` was found on the storage: the others are noted as superseded, and
/// those that can't arrive any more are forgotten.
pub(crate) fn after_confirm<W: IsWrite>(writes: &[W], confirmed: &str) -> Vec<W> {
    let now = now_ms();
    let mut left = writes.to_vec();
    left.retain(|w| w.written().id != confirmed);
    for w in &mut left {
        w.written_mut().superseded_at.get_or_insert(now);
    }
    left.retain(|w| {
        w.written()
            .superseded_at
            .is_some_and(|at| now - at < LATE_MS)
    });
    left
}
