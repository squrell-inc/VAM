//! App data in its own history: the register `data_sets`, the move out of a workspace's saved
//! files ([`moving`]) and the saves of a session ([`saving`]).
//!
//! Once a page has a row here, its data is what the history file `data-sets/<page id>.db` holds,
//! whatever an old HEAD, manifest or disk image says (DS-R202). A row whose page is gone counts
//! for nothing: every read here joins `pages` (DS-R203).
//!
//! Nothing here names a file of an app or a byte of its data in an event, a log line or an error
//! (DS-R256).
//!
//! Spec: `spec/features/data-sets/2-data-moves-in.md`.

pub mod copying;
pub mod daily;
pub mod moving;
pub mod pressing;
pub mod publishing;
pub mod reading;
pub mod removals;
pub mod saving;
pub mod sleeping;
pub mod starting;

#[cfg(test)]
mod kill_tests;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
pub(crate) mod test_node;
#[cfg(test)]
pub(crate) mod tests;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Row};
use vam_storage::{Drive9Error, Drive9Layout, HistoryError, HistoryErrorKind, HistoryStore};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// How long a call on a history waits for another user of the file.
pub const HISTORY_WAIT: Duration = Duration::from_secs(10);

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        -- One row per app whose data lives in a history file of its own. The id is the page id,
        -- so a history that lost its row can be matched to its page (DS-R201).
        CREATE TABLE IF NOT EXISTS data_sets (
            data_set_id TEXT PRIMARY KEY NOT NULL,
            page_id TEXT NOT NULL UNIQUE,
            owner_user_id TEXT NOT NULL,
            space_id TEXT NOT NULL,
            folder TEXT NOT NULL,
            state TEXT NOT NULL CHECK (state IN ('safe', 'not_saved', 'unreadable')),
            state_reason TEXT,
            state_since INTEGER NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_data_sets_space ON data_sets(space_id);
        -- When the daily job last finished (DS-R258). UTC, milliseconds.
        CREATE TABLE IF NOT EXISTS data_set_daily_job (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            finished_at INTEGER NOT NULL
        );
        ",
    )?;
    // Goes up with each change to the data, so that an open app can ask for news (team-apps
    // TA-R54).
    crate::spaces::add_column_if_missing(
        connection,
        "data_sets",
        "change_no",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    connection.execute_batch(removals::SCHEMA)?;
    Ok(())
}

/// Whether an app's data is safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Safe,
    /// The newest change is not in the history. The next good save makes it `Safe` again.
    NotSaved,
    /// The history is damaged, missing, or written by a newer VAM.
    Unreadable,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Safe => "safe",
            State::NotSaved => "not_saved",
            State::Unreadable => "unreadable",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "safe" => State::Safe,
            "not_saved" => State::NotSaved,
            _ => State::Unreadable,
        }
    }
}

/// Why data was not moved, not saved or can't be read. The words are part of the API and the
/// events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    OverBytes,
    OverEntries,
    Timeout,
    ReadFailed,
    DiskFull,
    VersionMoved,
    FolderMissing,
    /// A link or a file stands where the folder should be.
    FolderReplaced,
    Damaged,
    NewerFormat,
    HistoryMissing,
    /// Two apps' data folders overlap, and the other one has the data set.
    Overlap,
    /// Version 1 was not what HEAD holds.
    NotEqual,
    Busy,
    StorageFailed,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::OverBytes => "over_bytes",
            Reason::OverEntries => "over_entries",
            Reason::Timeout => "timeout",
            Reason::ReadFailed => "read_failed",
            Reason::DiskFull => "disk_full",
            Reason::VersionMoved => "version_moved",
            Reason::FolderMissing | Reason::FolderReplaced => "folder_missing",
            Reason::Damaged => "damaged",
            Reason::NewerFormat => "newer_format",
            Reason::HistoryMissing => "history_missing",
            Reason::Overlap => "overlap",
            Reason::NotEqual => "not_equal",
            Reason::Busy => "busy",
            Reason::StorageFailed => "storage_failed",
        }
    }

    /// Whether the history itself can't be used, as opposed to this one call having failed.
    pub fn is_unreadable(self) -> bool {
        matches!(
            self,
            Reason::Damaged | Reason::NewerFormat | Reason::HistoryMissing
        )
    }
}

impl From<&HistoryErrorKind> for Reason {
    fn from(kind: &HistoryErrorKind) -> Self {
        use HistoryErrorKind as K;
        match kind {
            K::OverBytes { .. } => Reason::OverBytes,
            K::OverEntries { .. } => Reason::OverEntries,
            K::GivenUp => Reason::Timeout,
            K::InputUnreadable { .. } => Reason::ReadFailed,
            K::InputMissing => Reason::FolderMissing,
            K::InputReplaced => Reason::FolderReplaced,
            K::DiskFull { .. } => Reason::DiskFull,
            K::Moved { .. } => Reason::VersionMoved,
            K::Damaged { .. } | K::VersionGone { .. } => Reason::Damaged,
            K::NewerFormat { .. } => Reason::NewerFormat,
            K::NotFound => Reason::HistoryMissing,
            K::Busy { .. } => Reason::Busy,
            K::BadId | K::AlreadyExists | K::TargetExists | K::Io { .. } => Reason::StorageFailed,
        }
    }
}

impl From<HistoryError> for Reason {
    fn from(e: HistoryError) -> Self {
        (&e.kind).into()
    }
}

/// A storage error as a reason. Its own message can name a path, so it is not passed on.
impl From<Drive9Error> for Reason {
    fn from(e: Drive9Error) -> Self {
        let io = match &e {
            Drive9Error::Io(e) => e,
            Drive9Error::IoAt { source, .. } => source,
            _ => return Reason::ReadFailed,
        };
        io.into()
    }
}

impl From<&std::io::Error> for Reason {
    fn from(e: &std::io::Error) -> Self {
        match e.raw_os_error() {
            Some(libc::ENOSPC | libc::EDQUOT) => Reason::DiskFull,
            _ if e.kind() == std::io::ErrorKind::NotFound => Reason::ReadFailed,
            _ => Reason::StorageFailed,
        }
    }
}

impl From<std::io::Error> for Reason {
    fn from(e: std::io::Error) -> Self {
        (&e).into()
    }
}

impl From<OrchestratorError> for Reason {
    fn from(_: OrchestratorError) -> Self {
        Reason::StorageFailed
    }
}

/// One row of the register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSet {
    /// Also the page id and the name of the history file.
    pub id: String,
    pub owner_user_id: String,
    pub space_id: String,
    /// Relative to the workspace, such as `apps/bills/data`.
    pub folder: String,
    pub state: State,
    pub state_reason: Option<String>,
    /// UTC, milliseconds.
    pub state_since: i64,
}

impl DataSet {
    /// The folder as manifests and disk images name it.
    pub fn saved_folder(&self) -> String {
        saved_folder(&self.folder)
    }
}

pub use vam_storage::app_data_state::saved_folder;

/// An app page and the version it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPage {
    pub page_id: String,
    pub owner_user_id: String,
    pub space_id: String,
    /// The entry path, such as `apps/bills/page.json`.
    pub path: String,
    pub version: i64,
    pub manifest_hash: String,
}

/// Whether two folders are the same or one lies in the other.
pub fn overlaps(a: &str, b: &str) -> bool {
    let inside = |outer: &str, inner: &str| {
        inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    inside(a, b) || inside(b, a)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

const COLUMNS: &str = "d.data_set_id, d.owner_user_id, d.space_id, d.folder, d.state, \
                       d.state_reason, d.state_since";

fn data_set_row(r: &Row<'_>) -> rusqlite::Result<DataSet> {
    Ok(DataSet {
        id: r.get(0)?,
        owner_user_id: r.get(1)?,
        space_id: r.get(2)?,
        folder: r.get(3)?,
        state: State::parse(&r.get::<_, String>(4)?),
        state_reason: r.get(5)?,
        state_since: r.get(6)?,
    })
}

/// The locks that let the moves, saves and publishes of one Space go one after the other
/// (DS-R227). Every caller takes it for one short piece of work, never across an await.
#[derive(Debug, Default)]
pub struct SpaceLocks(Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>);

impl SpaceLocks {
    pub fn with<R>(&self, space_id: &str, body: impl FnOnce() -> R) -> R {
        let lock = {
            let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
            map.retain(|_, lock| Arc::strong_count(lock) > 1);
            Arc::clone(map.entry(space_id.to_string()).or_default())
        };
        let _held = lock.lock().unwrap_or_else(|p| p.into_inner());
        body()
    }
}

impl SqliteWorkflowStore {
    /// vamd could not open its database and runs on an empty one: an empty register then says
    /// nothing about the histories on disk (DS-R214).
    pub fn set_degraded(&self) {
        self.degraded
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn is_degraded(&self) -> bool {
        self.degraded.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The data sets of a Space whose page still exists, oldest first.
    pub fn data_sets_in_space(&self, space_id: &str) -> Result<Vec<DataSet>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM data_sets d JOIN pages p ON p.page_id = d.page_id
             WHERE d.space_id = ?1 ORDER BY d.created_at, d.rowid"
        ))?;
        let rows = stmt.query_map([space_id], data_set_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The data set of a page that still exists.
    pub fn data_set_of_page(&self, page_id: &str) -> Result<Option<DataSet>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let sql = format!(
            "SELECT {COLUMNS} FROM data_sets d JOIN pages p ON p.page_id = d.page_id
             WHERE d.page_id = ?1"
        );
        Ok(conn.query_row(&sql, [page_id], data_set_row).optional()?)
    }

    /// The version of a page that is shown now.
    pub(crate) fn current_page_version(
        &self,
        page_id: &str,
    ) -> Result<Option<i64>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let sql = "SELECT current_version FROM pages WHERE page_id = ?1";
        Ok(conn.query_row(sql, [page_id], |r| r.get(0)).optional()?)
    }

    /// Adds a row and answers only when it is forced to disk (DS-R208).
    pub(crate) fn add_data_set(
        &self,
        page: &AppPage,
        folder: &str,
        state: State,
        reason: Option<Reason>,
    ) -> Result<(), OrchestratorError> {
        let now = now_ms();
        self.durably(|conn| {
            conn.execute(
                "INSERT INTO data_sets (data_set_id, page_id, owner_user_id, space_id, folder,
                    state, state_reason, state_since, created_at)
                 VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    page.page_id,
                    page.owner_user_id,
                    page.space_id,
                    folder,
                    state.as_str(),
                    reason.map(Reason::as_str),
                    now
                ],
            )
        })?;
        Ok(())
    }

    /// Runs one write and answers only when it is forced to disk. The database runs with
    /// `synchronous = NORMAL`, which lets a power cut take back the newest transactions.
    pub(crate) fn durably<T>(
        &self,
        write: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> Result<T, OrchestratorError> {
        let mut conn = self.pages_conn()?;
        conn.execute_batch("PRAGMA synchronous = FULL")?;
        let done = write(&mut conn);
        conn.execute_batch("PRAGMA synchronous = NORMAL")?;
        let done = done?;
        // The entries of a database and a log file that are new themselves.
        if let Some(dir) = conn.path().map(Path::new).and_then(Path::parent) {
            if !dir.as_os_str().is_empty() {
                std::fs::File::open(dir)
                    .and_then(|d| d.sync_all())
                    .map_err(|_| OrchestratorError::StorageUnavailable)?;
            }
        }
        Ok(done)
    }

    /// Notes how an app's data is doing. The time changes only when the state or reason does.
    pub fn set_data_set_state(
        &self,
        id: &str,
        state: State,
        reason: Option<Reason>,
    ) -> Result<(), OrchestratorError> {
        let conn = self.pages_conn()?;
        conn.execute(
            "UPDATE data_sets SET state = ?2, state_reason = ?3, state_since = ?4
             WHERE data_set_id = ?1 AND (state <> ?2 OR state_reason IS NOT ?3)",
            params![id, state.as_str(), reason.map(Reason::as_str), now_ms()],
        )?;
        Ok(())
    }

    /// The number of the newest change to an app's data, 0 for an app without any.
    pub(crate) fn change_no(&self, page_id: &str) -> Result<i64, OrchestratorError> {
        let conn = self.pages_conn()?;
        let sql = "SELECT change_no FROM data_sets WHERE page_id = ?1";
        let number = conn.query_row(sql, [page_id], |r| r.get(0)).optional()?;
        Ok(number.unwrap_or(0))
    }

    /// Counts one change to an app's data, after its history has it (team-apps TA-R54). The change
    /// stands when this can't be written, also on the second try.
    pub(crate) fn raise_change_no(&self, id: &str) {
        let raise = || {
            self.durably(|conn| {
                conn.execute(
                    "UPDATE data_sets SET change_no = change_no + 1 WHERE data_set_id = ?1",
                    [id],
                )
            })
        };
        if let Err(e) = raise().or_else(|_| raise()) {
            tracing::error!(page = id, "a change to an app's data was not counted: {e}");
        }
    }

    /// One up for each app with data when VAM starts: a stop between a save and its number could
    /// hide the change (team-apps TA-R54).
    pub(crate) fn raise_every_change_no(&self) -> Result<(), OrchestratorError> {
        self.durably(|conn| conn.execute("UPDATE data_sets SET change_no = change_no + 1", []))?;
        Ok(())
    }

    /// Changes the folder an app's data is put into (DS-R246).
    pub(crate) fn set_data_set_folder(
        &self,
        id: &str,
        folder: &str,
    ) -> Result<(), OrchestratorError> {
        self.durably(|conn| {
            conn.execute(
                "UPDATE data_sets SET folder = ?2 WHERE data_set_id = ?1",
                params![id, folder],
            )
        })?;
        Ok(())
    }

    /// The app pages of a Space with the version they show, oldest page first.
    pub fn apps_in_space(&self, space_id: &str) -> Result<Vec<AppPage>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(
            "SELECT p.page_id, p.owner_user_id, p.space_id, p.path, v.version, v.manifest_hash
             FROM pages p JOIN page_versions v
               ON v.page_id = p.page_id AND v.version = p.current_version
             WHERE p.space_id = ?1 AND p.kind = 'app' ORDER BY p.created_at, p.rowid",
        )?;
        let rows = stmt.query_map([space_id], |r| {
            Ok(AppPage {
                page_id: r.get(0)?,
                owner_user_id: r.get(1)?,
                space_id: r.get(2)?,
                path: r.get(3)?,
                version: r.get(4)?,
                manifest_hash: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// The data folder a page version names, relative to the workspace. `None` when it names none, or
/// one that today's rule refuses: that one stays ordinary files (DS-R215).
pub fn page_folder(layout: &Drive9Layout, page: &AppPage) -> Result<Option<String>, Reason> {
    let raw = crate::page_publish::read_app_file(
        layout,
        &page.space_id,
        &page.manifest_hash,
        crate::app_manifest::MANIFEST_FILE,
    )
    .map_err(|_| Reason::ReadFailed)?;
    let value: Option<serde_json::Value> = raw.and_then(|raw| serde_json::from_slice(&raw).ok());
    let folder = value
        .as_ref()
        .and_then(|v| v.get("dataFolder")?.as_str())
        .and_then(|folder| crate::app_data::validate_data_folder(folder).ok());
    Ok(folder.map(|folder| in_app(&page.path, &folder)))
}

/// `folder` of the app whose entry file is `entry`, relative to the workspace.
pub fn in_app(entry: &str, folder: &str) -> String {
    match entry.rsplit_once('/') {
        Some((app, _)) => format!("{app}/{folder}"),
        None => folder.to_string(),
    }
}

/// The histories of this node.
pub fn histories(layout: &Drive9Layout) -> HistoryStore {
    HistoryStore::new(layout.clone())
}
