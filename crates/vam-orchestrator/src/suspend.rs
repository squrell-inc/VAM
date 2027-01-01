//! Suspend store: the `run_suspend` rows and snapshot folders of parked runs (SU-R3, R4, R12, R13).
//!
//! A run that parks with `VAMD_SUSPEND` on may keep its machine's memory file on disk, so the
//! resume can start where it stopped. This module owns what lives on the host:
//!
//! - one `run_suspend` row per run (the primary key is the run id), with a state of `WRITING`,
//!   `SUSPENDED` or `RESUMING`;
//! - one folder `<drive9 root>/suspend/<run hash>/`, mode 0700, created by vamd (so owned by
//!   vamd's uid, never a jail uid). `<run hash>` is the hex SHA-256 of the run id;
//! - the memory file, encrypted in chunks with AES-256-GCM under a per-snapshot key,
//!   HKDF-SHA256(node master key, salt = run hash). The plaintext is removed once the encrypted
//!   file is in place.
//!
//! The park (`manager::sweep_keep_warm_with`, SU-R2) writes a snapshot with these helpers when
//! `VAMD_SUSPEND` is on and the run is eligible ([`check_eligible`], SU-R5). Nothing changes while
//! the switch is off. Nothing here is called from resume yet.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::FileExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use hmac::{Hmac, Mac};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::error::OrchestratorError;
use crate::SqliteWorkflowStore;

/// Name of the folder under the drive9 root that holds every snapshot folder.
pub const SUSPEND_DIR: &str = "suspend";
/// Name of the encrypted memory file inside a snapshot folder.
pub const MEMORY_ENC_FILE: &str = "vm_mem.bin.enc";
/// Name of the plaintext memory file the VMM writes (removed once encrypted).
pub const MEMORY_FILE: &str = "vm_mem.bin";
/// Name of the encrypted VM state file inside a snapshot folder.
pub const STATE_ENC_FILE: &str = "vm_state.bin.enc";
/// Name of the plaintext VM state file the VMM writes (removed once encrypted).
pub const STATE_FILE: &str = "vm_state.bin";
/// Name of the encrypted copy of the session's own data disk image inside a snapshot folder.
pub const DISK_ENC_FILE: &str = "disk.ext4.enc";
/// Name of the session's own data disk image as the park moves it in (removed once encrypted)
/// and as a resume decrypts it.
pub const DISK_FILE: &str = "disk.ext4";

const ENV_ENABLED: &str = "VAMD_SUSPEND";
const ENV_BETWEEN_RUNS: &str = "VAMD_SUSPEND_BETWEEN_RUNS";
const ENV_TTL: &str = "VAMD_SUSPEND_TTL_SECS";
const ENV_MAX_BYTES: &str = "VAMD_SUSPEND_MAX_BYTES";
const DEFAULT_TTL_SECS: i64 = 86_400;
const DEFAULT_MAX_BYTES: u64 = 20 * 1024 * 1024 * 1024;

/// Version 3 (SU-R28): only the data regions of a file are sealed. The header records the file's
/// length, and every chunk carries its offset in the file, which is bound into its associated
/// data with the file's role (SU-R16) and the length. Version 4 has the same layout. Files of
/// earlier versions are simply refused, so the resume falls back; there is no migration,
/// because suspend is unreleased and off by default.
const MAGIC: &[u8; 8] = b"VAMSUS4\0";
/// Plaintext bytes per encrypted chunk.
const CHUNK_BYTES: usize = 1024 * 1024;
const TAG_BYTES: usize = 16;
/// Magic, the file's salt and the file's length.
const HEADER_BYTES: usize = 8 + FILE_SALT_BYTES + 8;
/// Before each chunk: its offset in the file (u64) and its sealed length (u32), big endian.
const CHUNK_HEADER_BYTES: usize = 8 + 4;

type HmacSha256 = Hmac<Sha256>;

// ---- settings --------------------------------------------------------------------------------

/// The operator's suspend settings, read once from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    /// `VAMD_SUSPEND_BETWEEN_RUNS` (SU2): a run that ends cleanly keeps its machine for the next
    /// run of the thread. Only read together with `enabled`.
    pub between_runs: bool,
    pub ttl_secs: i64,
    pub max_bytes: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            between_runs: false,
            ttl_secs: DEFAULT_TTL_SECS,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

impl Settings {
    /// `VAMD_SUSPEND` and `VAMD_SUSPEND_BETWEEN_RUNS` (each off unless `1`, `true`, `yes` or
    /// `on`), `VAMD_SUSPEND_TTL_SECS` (default 86400) and `VAMD_SUSPEND_MAX_BYTES` (default
    /// 20 GiB). An unparsable number keeps its default.
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let defaults = Self::default();
        let switch = |name: &str| {
            get(name)
                .map(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                })
                .unwrap_or(false)
        };
        Self {
            enabled: switch(ENV_ENABLED),
            between_runs: switch(ENV_BETWEEN_RUNS),
            ttl_secs: get(ENV_TTL)
                .and_then(|v| v.trim().parse::<i64>().ok())
                .filter(|v| *v > 0)
                .unwrap_or(defaults.ttl_secs),
            max_bytes: get(ENV_MAX_BYTES)
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(defaults.max_bytes),
        }
    }

    /// Both switches are on: a run's end may keep its machine for the thread's next run (SU-R17).
    pub fn between_runs_on(&self) -> bool {
        self.enabled && self.between_runs
    }

    /// `min(park time + TTL, reservation expiry)`; the reservation clamp applies when it is known.
    pub fn expires_at(&self, parked_at: i64, reservation_expires_at: Option<i64>) -> i64 {
        let by_ttl = parked_at.saturating_add(self.ttl_secs);
        match reservation_expires_at {
            Some(reservation) => by_ttl.min(reservation),
            None => by_ttl,
        }
    }
}

// ---- row and paths ---------------------------------------------------------------------------

/// The state of a snapshot row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Writing,
    Suspended,
    Resuming,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Writing => "WRITING",
            State::Suspended => "SUSPENDED",
            State::Resuming => "RESUMING",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "WRITING" => Some(State::Writing),
            "SUSPENDED" => Some(State::Suspended),
            "RESUMING" => Some(State::Resuming),
            _ => None,
        }
    }
}

/// What a snapshot is for (SU-R20).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A run parked on a person (SU1): it goes with the run's end.
    Parked,
    /// A machine kept for the thread's next run (SU2): it outlives its run.
    BetweenRuns,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Parked => "parked",
            Kind::BetweenRuns => "between_runs",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "parked" => Some(Kind::Parked),
            "between_runs" => Some(Kind::BetweenRuns),
            _ => None,
        }
    }
}

/// Whose a between-runs snapshot is: the thread it continues, and who may use it (SU-R20). An
/// empty string for a parked snapshot, which belongs to its run alone.
#[derive(Debug, Clone, Copy)]
pub struct BetweenRuns<'a> {
    pub thread_ref: &'a str,
    pub agent_id: &'a str,
    pub workspace_id: &'a str,
    pub person_id: &'a str,
}

/// One `run_suspend` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuspendRow {
    pub run_id: String,
    pub state: State,
    pub kind: Kind,
    pub thread_ref: String,
    pub agent_id: String,
    pub workspace_id: String,
    pub person_id: String,
    pub golden_key: String,
    pub workspace_head: String,
    pub vm_size: String,
    pub dir: String,
    pub bytes: i64,
    pub expires_at: i64,
    pub created_at: i64,
    /// Set when the memory file is a `Diff` snapshot (SU-R27): the golden key of the golden
    /// snapshot whose memory it is a diff of. `None` for a full snapshot.
    pub diff_base: Option<String>,
    /// The versions of the apps' data on the kept disk, as `app-data.json` had them after the
    /// settle (DS-R240). `None` in a row of an older VAM, and when some data was not saved.
    pub app_data: Option<String>,
}

/// What a caller gives to open a snapshot (`created_at` is the call's `now`).
#[derive(Debug, Clone)]
pub struct NewSnapshot<'a> {
    pub run_id: &'a str,
    /// `Some` for a between-runs snapshot (SU2); `None` for a parked one.
    pub between_runs: Option<BetweenRuns<'a>>,
    pub golden_key: &'a str,
    pub workspace_head: &'a str,
    pub vm_size: &'a str,
    pub expires_at: i64,
}

/// The columns SU2 added to `run_suspend` (SU-R20): a table SU1 made gets them by `ALTER TABLE`.
const SU2_COLUMNS: [(&str, &str); 5] = [
    (
        "kind",
        "TEXT NOT NULL DEFAULT 'parked' CHECK (kind IN ('parked','between_runs'))",
    ),
    ("thread_ref", "TEXT NOT NULL DEFAULT ''"),
    ("agent_id", "TEXT NOT NULL DEFAULT ''"),
    ("workspace_id", "TEXT NOT NULL DEFAULT ''"),
    ("person_id", "TEXT NOT NULL DEFAULT ''"),
];

/// The column SU3 added to `run_suspend` (SU-R27): the golden key a diff snapshot is a diff of,
/// `NULL` for a full one. A table SU1 or SU2 made gets it by `ALTER TABLE`.
const SU3_COLUMNS: [(&str, &str); 1] = [("diff_base", "TEXT")];

/// The column for the versions of the apps' data on the kept disk (DS-R240).
const APP_DATA_COLUMNS: [(&str, &str); 1] = [("app_data", "TEXT")];

/// The column for the session a run was parked on, `''` in every other row.
const PARKED_SESSION_COLUMNS: [(&str, &str); 1] = [("parked_session", "TEXT NOT NULL DEFAULT ''")];

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_suspend (
            run_id TEXT PRIMARY KEY NOT NULL,
            state TEXT NOT NULL CHECK (state IN ('WRITING','SUSPENDED','RESUMING')),
            golden_key TEXT NOT NULL,
            workspace_head TEXT NOT NULL,
            vm_size TEXT NOT NULL,
            dir TEXT NOT NULL,
            bytes INTEGER NOT NULL DEFAULT 0,
            expires_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS run_suspend_note (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            run_id TEXT NOT NULL,
            line TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS run_suspend_note_run ON run_suspend_note (run_id, id);",
    )?;
    // A table SU1 made has none of the SU2 columns; one made now gets them here as well, so the
    // two paths end the same. Safe to run again.
    let mut have = std::collections::HashSet::new();
    {
        let mut statement =
            connection.prepare("SELECT name FROM pragma_table_info('run_suspend')")?;
        for name in statement.query_map([], |row| row.get::<_, String>(0))? {
            have.insert(name?);
        }
    }
    for (name, definition) in SU2_COLUMNS
        .into_iter()
        .chain(SU3_COLUMNS)
        .chain(APP_DATA_COLUMNS)
        .chain(PARKED_SESSION_COLUMNS)
    {
        if !have.contains(name) {
            connection.execute(
                &format!("ALTER TABLE run_suspend ADD COLUMN {name} {definition}"),
                [],
            )?;
        }
    }
    // One between-runs snapshot per thread (a thread is its Space's `thread_ref`).
    connection.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS run_suspend_one_between_runs_per_thread
            ON run_suspend (workspace_id, thread_ref) WHERE kind = 'between_runs';",
    )?;
    Ok(())
}

/// The hex SHA-256 of the run id: the folder name and the HKDF salt.
pub fn run_hash(run_id: &str) -> String {
    Sha256::digest(run_id.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The node's drive9 root (the same one the workspaces live under).
pub fn node_root() -> PathBuf {
    crate::manager::drive9_root()
}

/// `<drive9 root>/suspend`.
pub fn suspend_root(drive9_root: &Path) -> PathBuf {
    drive9_root.join(SUSPEND_DIR)
}

/// `<drive9 root>/suspend/<run hash>`.
pub fn snapshot_dir(drive9_root: &Path, run_id: &str) -> PathBuf {
    suspend_root(drive9_root).join(run_hash(run_id))
}

fn create_private_dir(path: &Path) -> Result<(), OrchestratorError> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    // The umask can only remove bits, but an existing folder may have looser ones.
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn row_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<(SuspendRow, String, String)> {
    let state: String = row.get(1)?;
    let kind: String = row.get(9)?;
    Ok((
        SuspendRow {
            run_id: row.get(0)?,
            state: State::Writing,
            kind: Kind::Parked,
            thread_ref: row.get(10)?,
            agent_id: row.get(11)?,
            workspace_id: row.get(12)?,
            person_id: row.get(13)?,
            golden_key: row.get(2)?,
            workspace_head: row.get(3)?,
            vm_size: row.get(4)?,
            dir: row.get(5)?,
            bytes: row.get(6)?,
            expires_at: row.get(7)?,
            created_at: row.get(8)?,
            diff_base: row.get(14)?,
            app_data: row.get(15)?,
        },
        state,
        kind,
    ))
}

const ROW_COLUMNS: &str = "run_id, state, golden_key, workspace_head, vm_size, dir, bytes, \
     expires_at, created_at, kind, thread_ref, agent_id, workspace_id, person_id, diff_base, \
     app_data";

fn lock(
    store: &SqliteWorkflowStore,
) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
    store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)
}

/// The run's row, when it has one.
pub fn get(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Result<Option<SuspendRow>, OrchestratorError> {
    let connection = lock(store)?;
    let found = connection
        .query_row(
            &format!("SELECT {ROW_COLUMNS} FROM run_suspend WHERE run_id = ?1"),
            params![run_id],
            row_from,
        )
        .optional()?;
    match found {
        None => Ok(None),
        Some((mut row, state, kind)) => {
            row.state = State::parse(&state)
                .ok_or_else(|| OrchestratorError::CorruptState(format!("run_suspend {state}")))?;
            row.kind = Kind::parse(&kind)
                .ok_or_else(|| OrchestratorError::CorruptState(format!("run_suspend {kind}")))?;
            Ok(Some(row))
        }
    }
}

/// Opens the run's snapshot: one `WRITING` row and its folder (mode 0700). A run never holds more
/// than one snapshot, so a second call for the same run is refused with `Conflict` and creates
/// nothing. A between-runs snapshot (SU-R20) also deletes the thread's older one first, row and
/// folder, unless a resume holds it (`Conflict`: the run then ends without a snapshot). Returns
/// the folder path.
pub fn begin_write(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    snapshot: &NewSnapshot<'_>,
    now: i64,
) -> Result<PathBuf, OrchestratorError> {
    begin_write_checked(store, drive9_root, snapshot, now, None)
}

/// The session that the run of this row was parked on. `None` when the row names none or can't be
/// read.
pub(crate) fn parked_session(store: &SqliteWorkflowStore, run_id: &str) -> Option<String> {
    let found: String = lock(store)
        .ok()?
        .query_row(
            "SELECT parked_session FROM run_suspend WHERE run_id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .ok()?;
    (!found.is_empty()).then_some(found)
}

/// The `expected` of the error [`begin_park_write`] returns when the park is no longer due.
pub const PARK_NOT_DUE: &str = "a parked run whose approval is still undecided";

/// [`begin_write`] for the park of a run on session `session_id` (SU-R2). The run must still be
/// parked on that session, waiting on an undecided approval, when the row is written, checked in
/// the same lock as the insert: a decision that came first is never followed by a pause of the VM
/// it resumes into (the error is `InvalidState` with `expected` [`PARK_NOT_DUE`]), and a decision
/// that comes after finds the `WRITING` row and waits for it.
pub fn begin_park_write(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    snapshot: &NewSnapshot<'_>,
    now: i64,
    session_id: &str,
) -> Result<PathBuf, OrchestratorError> {
    begin_write_checked(store, drive9_root, snapshot, now, Some(session_id))
}

/// The park-in-progress marker of a park that goes the old way while the suspend switch is on
/// (SU-R2, SU-R8): a `WRITING` row with no snapshot in it (no golden key, an empty folder),
/// written under the same approval check as [`begin_park_write`]. A decision that comes while the
/// old park takes the VM down finds the row and waits for it, as for a snapshot write, so it never
/// resumes into the VM being torn down; the sweeper deletes the row ([`delete`]) once the
/// teardown is over. A decision that came first gets `InvalidState` with `expected`
/// [`PARK_NOT_DUE`] (the VM is left alone); a run that already has a row gets `Conflict`.
pub fn begin_park_claim(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    run_id: &str,
    session_id: &str,
    now: i64,
) -> Result<PathBuf, OrchestratorError> {
    let marker = NewSnapshot {
        run_id,
        between_runs: None,
        golden_key: "",
        workspace_head: "",
        vm_size: "",
        expires_at: i64::MAX,
    };
    begin_write_checked(store, drive9_root, &marker, now, Some(session_id))
}

/// Whether `row` is a park-in-progress marker ([`begin_park_claim`], [`into_park_marker`]): a
/// parked run's `WRITING` row that names no golden key and no VM size, so no snapshot.
pub fn is_park_marker(row: &SuspendRow) -> bool {
    row.state == State::Writing
        && row.kind == Kind::Parked
        && row.golden_key.is_empty()
        && row.vm_size.is_empty()
}

/// A park write that failed: deletes the files of the run's snapshot folder and turns its
/// `WRITING` row into a park-in-progress marker ([`begin_park_claim`]), kept until the old
/// teardown is over. No partial memory file is left meanwhile. False when the run has no
/// `WRITING` row.
pub fn into_park_marker(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    run_id: &str,
) -> Result<bool, OrchestratorError> {
    let connection = lock(store)?;
    remove_dir_quietly(&snapshot_dir(drive9_root, run_id));
    let changed = connection.execute(
        "UPDATE run_suspend SET golden_key = '', vm_size = '', diff_base = NULL
         WHERE run_id = ?1 AND state = 'WRITING' AND kind = 'parked'",
        params![run_id],
    )?;
    Ok(changed == 1)
}

fn begin_write_checked(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    snapshot: &NewSnapshot<'_>,
    now: i64,
    parked_on: Option<&str>,
) -> Result<PathBuf, OrchestratorError> {
    let dir = snapshot_dir(drive9_root, snapshot.run_id);
    // The connection lock is held across the folder creation so a sweep never sees the folder
    // without its row.
    let connection = lock(store)?;
    if let Some(session_id) = parked_on {
        let due: bool = connection.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM runs r INNER JOIN approvals a ON a.run_id = r.run_id
                WHERE r.run_id = ?1 AND r.state = 'PAUSED' AND a.decision IS NULL
                  AND a.published = 1 AND a.session_id = ?2)",
            params![snapshot.run_id, session_id],
            |row| row.get(0),
        )?;
        if !due {
            return Err(OrchestratorError::InvalidState {
                expected: PARK_NOT_DUE,
                actual: "decided".to_string(),
            });
        }
    }
    let (kind, owner) = match snapshot.between_runs {
        Some(owner) => (Kind::BetweenRuns, owner),
        None => (
            Kind::Parked,
            BetweenRuns {
                thread_ref: "",
                agent_id: "",
                workspace_id: "",
                person_id: "",
            },
        ),
    };
    if kind == Kind::BetweenRuns {
        let mut statement = connection.prepare(
            "SELECT run_id, state FROM run_suspend
             WHERE kind = 'between_runs' AND workspace_id = ?1 AND thread_ref = ?2 AND run_id != ?3",
        )?;
        let older: Vec<(String, String)> = statement
            .query_map(
                params![owner.workspace_id, owner.thread_ref, snapshot.run_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<Result<_, _>>()?;
        drop(statement);
        if let Some((held, _)) = older.iter().find(|(_, state)| state == "RESUMING") {
            return Err(OrchestratorError::Conflict(format!(
                "the snapshot of run {held} is being resumed"
            )));
        }
        let older: Vec<String> = older.into_iter().map(|(run_id, _)| run_id).collect();
        drop_rows(&connection, drive9_root, &older)?;
    }
    let inserted = connection.execute(
        "INSERT OR IGNORE INTO run_suspend
            (run_id, state, golden_key, workspace_head, vm_size, dir, bytes, expires_at, created_at,
             kind, thread_ref, agent_id, workspace_id, person_id, parked_session)
         VALUES (?1, 'WRITING', ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            snapshot.run_id,
            snapshot.golden_key,
            snapshot.workspace_head,
            snapshot.vm_size,
            dir.to_string_lossy(),
            snapshot.expires_at,
            now,
            kind.as_str(),
            owner.thread_ref,
            owner.agent_id,
            owner.workspace_id,
            owner.person_id,
            parked_on.unwrap_or_default()
        ],
    )?;
    if inserted == 0 {
        return Err(OrchestratorError::Conflict(format!(
            "run {} already has a suspend snapshot",
            snapshot.run_id
        )));
    }
    let made =
        create_private_dir(&suspend_root(drive9_root)).and_then(|()| create_private_dir(&dir));
    if let Err(e) = made {
        let _ = connection.execute(
            "DELETE FROM run_suspend WHERE run_id = ?1",
            params![snapshot.run_id],
        );
        return Err(e);
    }
    Ok(dir)
}

/// SU-R27: records on a row still being written that its memory file is a `Diff` snapshot of the
/// golden snapshot of `golden_key`. False when the run has no `WRITING` row.
pub fn record_diff_base(
    store: &SqliteWorkflowStore,
    run_id: &str,
    golden_key: &str,
) -> Result<bool, OrchestratorError> {
    let connection = lock(store)?;
    let changed = connection.execute(
        "UPDATE run_suspend SET diff_base = ?2 WHERE run_id = ?1 AND state = 'WRITING'",
        params![run_id, golden_key],
    )?;
    Ok(changed == 1)
}

/// `WRITING` to `SUSPENDED`, with the size of what was kept. False when the run has no `WRITING` row.
pub fn mark_suspended(
    store: &SqliteWorkflowStore,
    run_id: &str,
    bytes: u64,
) -> Result<bool, OrchestratorError> {
    let connection = lock(store)?;
    let changed = connection.execute(
        "UPDATE run_suspend SET state = 'SUSPENDED', bytes = ?2
         WHERE run_id = ?1 AND state = 'WRITING'",
        params![run_id, i64::try_from(bytes).unwrap_or(i64::MAX)],
    )?;
    Ok(changed == 1)
}

/// `SUSPENDED` to `RESUMING`. False when the run has no `SUSPENDED` row (so one resume at a time).
pub fn mark_resuming(store: &SqliteWorkflowStore, run_id: &str) -> Result<bool, OrchestratorError> {
    let connection = lock(store)?;
    let changed = connection.execute(
        "UPDATE run_suspend SET state = 'RESUMING' WHERE run_id = ?1 AND state = 'SUSPENDED'",
        params![run_id],
    )?;
    Ok(changed == 1)
}

fn remove_dir_quietly(dir: &Path) {
    if let Err(e) = fs::remove_dir_all(dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("[suspend] could not remove {}: {e}", dir.display());
        }
    }
}

/// Deletes the run's folder and row. Safe to call for a run with neither.
pub fn delete(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    run_id: &str,
) -> Result<(), OrchestratorError> {
    let connection = lock(store)?;
    remove_dir_quietly(&snapshot_dir(drive9_root, run_id));
    connection.execute("DELETE FROM run_suspend WHERE run_id = ?1", params![run_id])?;
    Ok(())
}

/// Deletes the folders of a set of rows and the rows.
fn drop_rows(
    connection: &Connection,
    drive9_root: &Path,
    run_ids: &[String],
) -> Result<usize, OrchestratorError> {
    for run_id in run_ids {
        remove_dir_quietly(&snapshot_dir(drive9_root, run_id));
        connection.execute("DELETE FROM run_suspend WHERE run_id = ?1", params![run_id])?;
    }
    Ok(run_ids.len())
}

fn run_ids_where(
    connection: &Connection,
    clause: &str,
    bind: i64,
) -> rusqlite::Result<Vec<String>> {
    let mut statement =
        connection.prepare(&format!("SELECT run_id FROM run_suspend WHERE {clause}"))?;
    let rows = statement.query_map(params![bind], |row| row.get::<_, String>(0))?;
    rows.collect()
}

/// Deletes every folder under `suspend/` that no row names. Returns how many went.
fn sweep_orphan_folders(
    connection: &Connection,
    drive9_root: &Path,
) -> Result<usize, OrchestratorError> {
    let root = suspend_root(drive9_root);
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    let mut known = std::collections::HashSet::new();
    let mut statement = connection.prepare("SELECT run_id FROM run_suspend")?;
    for run_id in statement.query_map([], |row| row.get::<_, String>(0))? {
        known.insert(run_hash(&run_id?));
    }
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if known.contains(&name) {
            continue;
        }
        let path = entry.path();
        let result = if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        match result {
            Ok(()) => removed += 1,
            Err(e) => tracing::warn!("[suspend] could not remove {}: {e}", path.display()),
        }
    }
    Ok(removed)
}

/// At vamd start: deletes the files and rows of `WRITING` and `RESUMING` snapshots (a run whose
/// resume was cut short is taken by the crash resume as today), keeps `SUSPENDED` ones, and
/// deletes folders with no row. Returns how many rows and folders went.
pub fn startup_cleanup(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
) -> Result<usize, OrchestratorError> {
    // First, so a store error below never leaves decrypted memory behind.
    let plain = remove_decrypted_leftovers(drive9_root);
    let connection = lock(store)?;
    let mut statement = connection
        .prepare("SELECT run_id FROM run_suspend WHERE state IN ('WRITING','RESUMING')")?;
    let half_done: Vec<String> = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    drop(statement);
    let rows = drop_rows(&connection, drive9_root, &half_done)?;
    let ended = drop_finished_runs(&connection)?;
    Ok(plain + rows + ended + sweep_orphan_folders(&connection, drive9_root)?)
}

/// [`startup_cleanup`] for a vamd whose database did not open and that runs on an empty in-memory
/// store instead: only the decrypted leftovers go. Every snapshot folder would look like an orphan
/// to an empty store, so no folder or row is deleted by what the store lacks. Returns how many
/// leftovers went.
pub fn startup_cleanup_degraded(drive9_root: &Path) -> usize {
    remove_decrypted_leftovers(drive9_root)
}

/// The folder a resume decrypts the memory, state and disk files into, inside the new session's
/// folder (SU-R16).
pub const RESUME_MEMORY_DIR: &str = "suspend-resume";

/// Deletes every `suspend-resume` folder under `sessions/*` and `kept/*`: a decrypted memory
/// file, state file or disk a crashed resume left there must not outlive the restart (it runs before the dead
/// session trees are settled, so a failed settle never keeps one under `kept/`).
fn remove_decrypted_leftovers(drive9_root: &Path) -> usize {
    let mut removed = 0;
    for parent in [drive9_root.join("sessions"), drive9_root.join("kept")] {
        let Ok(entries) = fs::read_dir(&parent) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path().join(RESUME_MEMORY_DIR);
            if dir.is_dir() {
                match fs::remove_dir_all(&dir) {
                    Ok(()) => removed += 1,
                    Err(e) => tracing::warn!(
                        "[suspend] could not delete decrypted leftovers {}: {e}",
                        dir.display()
                    ),
                }
            }
        }
    }
    removed
}

/// In each sweeper pass: deletes snapshots past `expires_at` (row and folder) and folders with no
/// row. Returns how many went. A run whose snapshot is gone resumes the old way.
pub fn sweep(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    now: i64,
) -> Result<usize, OrchestratorError> {
    sweep_rows(store, drive9_root, now, true)
}

/// [`sweep`] for a vamd running on an empty in-memory store because its database did not open:
/// the snapshots this store's own rows name still expire, but no folder is deleted for having no
/// row (the real rows are in the database that did not open).
pub fn sweep_degraded(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    now: i64,
) -> Result<usize, OrchestratorError> {
    sweep_rows(store, drive9_root, now, false)
}

fn sweep_rows(
    store: &SqliteWorkflowStore,
    drive9_root: &Path,
    now: i64,
    orphans: bool,
) -> Result<usize, OrchestratorError> {
    let connection = lock(store)?;
    // Only kept snapshots expire here: a `WRITING` or `RESUMING` row belongs to a park or resume
    // in progress, which deletes its own files; a crash leaves it to the startup cleanup.
    let expired = run_ids_where(&connection, "state = 'SUSPENDED' AND expires_at <= ?1", now)?;
    let rows = drop_rows(&connection, drive9_root, &expired)?;
    let ended = drop_finished_runs(&connection)?;
    let orphaned = if orphans {
        sweep_orphan_folders(&connection, drive9_root)?
    } else {
        0
    };
    Ok(rows + ended + orphaned)
}

// ---- park: eligibility and bookkeeping (SU-R2, R5) ------------------------------------------

/// Why a run parks the old way instead of being suspended (SU-R5). `Display` is the reason text:
/// it is logged at info level, and the receipt line is `suspend skipped: <reason>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skip {
    ProcessMode,
    AppSession,
    StorageProfile(String),
    BackgroundWork,
    /// The node's snapshots plus this one would pass `VAMD_SUSPEND_MAX_BYTES`.
    NodeFull {
        used: u64,
        estimate: u64,
        limit: u64,
    },
    /// Something the write needs is missing (the image, the golden key, the master key).
    Unavailable(String),
    /// The run took the most turn commits a run may take (SU-R18), so its last files may not be
    /// in a commit.
    CommitLimit,
    /// The workspace image holds something the run's newest turn commit does not (SU-R18).
    FilesChanged,
    /// The approval was decided before the park's snapshot row was written: the decision resumes
    /// the run on its VM, and the park leaves that VM alone (nothing is written or shut down).
    Decided,
}

impl std::fmt::Display for Skip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Skip::ProcessMode => write!(f, "process mode"),
            Skip::AppSession => write!(f, "app session"),
            Skip::StorageProfile(profile) => {
                write!(f, "storage profile {profile} (only default suspends)")
            }
            Skip::BackgroundWork => write!(f, "a background process or worker is running"),
            Skip::NodeFull {
                used,
                estimate,
                limit,
            } => write!(
                f,
                "node snapshot limit (VAMD_SUSPEND_MAX_BYTES {limit}; {used} used, about {estimate} more)"
            ),
            Skip::Unavailable(what) => write!(f, "{what}"),
            Skip::CommitLimit => write!(f, "commit limit reached"),
            Skip::FilesChanged => write!(f, "files changed after the last commit"),
            Skip::Decided => write!(f, "the approval was decided"),
        }
    }
}

/// What the eligibility check looks at.
#[derive(Debug, Clone)]
pub struct ParkFacts<'a> {
    /// The node runs process guests, not microVMs.
    pub process_mode: bool,
    /// `sessions.origin` of the parked session.
    pub origin: &'a str,
    pub storage_profile: &'a str,
    /// A background process or worker is running in the guest.
    pub background_work: bool,
    /// Bytes the node's snapshots already hold.
    pub node_bytes: u64,
    /// What this snapshot would add (guest memory plus the disk image).
    pub estimate_bytes: u64,
}

/// SU-R5: `Ok` when the run may be suspended, otherwise the first reason it may not.
pub fn check_eligible(settings: &Settings, facts: &ParkFacts<'_>) -> Result<(), Skip> {
    if facts.process_mode {
        return Err(Skip::ProcessMode);
    }
    if facts.origin == "app" {
        return Err(Skip::AppSession);
    }
    if facts.storage_profile != "default" {
        return Err(Skip::StorageProfile(facts.storage_profile.to_string()));
    }
    if facts.background_work {
        return Err(Skip::BackgroundWork);
    }
    if facts.node_bytes.saturating_add(facts.estimate_bytes) > settings.max_bytes {
        return Err(Skip::NodeFull {
            used: facts.node_bytes,
            estimate: facts.estimate_bytes,
            limit: settings.max_bytes,
        });
    }
    Ok(())
}

/// The vm size as the row keeps it: `<vcpu>x<memory MiB>`, as `VAMD_VM_SIZES` writes a class.
pub fn vm_size_text(vcpu: u8, mem_mib: usize) -> String {
    format!("{vcpu}x{mem_mib}")
}

/// The bytes the node's snapshot rows hold.
pub fn total_bytes(store: &SqliteWorkflowStore) -> Result<u64, OrchestratorError> {
    let connection = lock(store)?;
    let total: i64 = connection.query_row(
        "SELECT COALESCE(SUM(bytes), 0) FROM run_suspend",
        [],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(total).unwrap_or(0))
}

/// Sets the `workspace_head` of a row still being written (the head is known only after the
/// settle). False when the run has no `WRITING` row.
pub fn record_head(
    store: &SqliteWorkflowStore,
    run_id: &str,
    workspace_head: &str,
) -> Result<bool, OrchestratorError> {
    let connection = lock(store)?;
    let changed = connection.execute(
        "UPDATE run_suspend SET workspace_head = ?2 WHERE run_id = ?1 AND state = 'WRITING'",
        params![run_id, workspace_head],
    )?;
    Ok(changed == 1)
}

/// Notes the versions of the apps' data with a snapshot that is being written, if the run has one
/// (DS-R240).
pub fn record_app_data(
    store: &SqliteWorkflowStore,
    run_id: &str,
    held: &vam_storage::app_data_state::HeldData,
) -> Result<bool, OrchestratorError> {
    let held = serde_json::to_string(held).map_err(|e| OrchestratorError::Core(e.to_string()))?;
    let connection = lock(store)?;
    let changed = connection.execute(
        "UPDATE run_suspend SET app_data = ?2 WHERE run_id = ?1 AND state = 'WRITING'",
        params![run_id, held],
    )?;
    Ok(changed == 1)
}

/// The end of a between-runs write (SU-R18): records the workspace HEAD the run's end left and
/// marks the row `SUSPENDED` with the size of what was kept. False when the run has no `WRITING`
/// row (it was dropped meanwhile).
pub fn finish_between_runs(
    store: &SqliteWorkflowStore,
    run_id: &str,
    workspace_head: &str,
    bytes: u64,
) -> Result<bool, OrchestratorError> {
    Ok(record_head(store, run_id, workspace_head)? && mark_suspended(store, run_id, bytes)?)
}

/// The size of the files directly inside a snapshot folder.
pub fn dir_bytes(dir: &Path) -> Result<u64, OrchestratorError> {
    let mut total = 0u64;
    for entry in fs::read_dir(dir)? {
        let meta = entry?.metadata()?;
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

/// What the keep-warm sweep needs to write snapshots: the operator's settings and the node's
/// secrets master key (the key the memory file's key derives from, SU-R3).
#[derive(Clone)]
pub struct ParkConfig {
    pub settings: Settings,
    pub master_key: [u8; 32],
}

impl std::fmt::Debug for ParkConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParkConfig")
            .field("settings", &self.settings)
            .field("master_key", &"<redacted>")
            .finish()
    }
}

// ---- receipt lines (SU-R5, R8, R9) -----------------------------------------------------------

/// The receipt line of a run that resumed from its snapshot (SU-R9).
pub fn note_resumed(age_secs: i64) -> String {
    format!("resumed from suspend (snapshot age {} s)", age_secs.max(0))
}

/// The receipt line of a run whose snapshot could not be used (SU-R8).
pub fn note_fell_back(reason: &Refusal) -> String {
    format!("suspend fell back: {reason}")
}

/// The receipt line of a run that was not suspended at its park or its end (SU-R5, SU-R19).
pub fn note_skipped(reason: &Skip) -> String {
    format!("suspend skipped: {reason}")
}

/// The receipt line of a run whose machine was kept for the next run (SU-R19).
pub const NOTE_KEPT_FOR_NEXT_RUN: &str = "suspended for the next run";

/// Adds one line to the run's receipt notes. The lines carry no user content, so they stay
/// with the run row (a Space erase keeps the run rows too) and the receipt reads them when it
/// is issued.
pub fn add_note(
    store: &SqliteWorkflowStore,
    run_id: &str,
    line: &str,
    now: i64,
) -> Result<(), OrchestratorError> {
    let connection = lock(store)?;
    connection.execute(
        "INSERT INTO run_suspend_note (run_id, line, created_at) VALUES (?1, ?2, ?3)",
        params![run_id, line, now],
    )?;
    Ok(())
}

/// [`add_note`], logging a failure: a note is a receipt line, never a reason to fail a park or a
/// resume.
pub fn add_note_logged(store: &SqliteWorkflowStore, run_id: &str, line: &str) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    if let Err(e) = add_note(store, run_id, line, now) {
        tracing::warn!("[suspend] could not record the receipt line of run '{run_id}': {e}");
    }
}

/// The run's receipt lines, oldest first.
pub fn notes(store: &SqliteWorkflowStore, run_id: &str) -> Result<Vec<String>, OrchestratorError> {
    let connection = lock(store)?;
    let mut statement =
        connection.prepare("SELECT line FROM run_suspend_note WHERE run_id = ?1 ORDER BY id")?;
    let rows = statement.query_map(params![run_id], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

// ---- resume (SU-R6, R8) ----------------------------------------------------------------------

/// Why a snapshot is not used at resume (SU-R8). `Display` is the reason text: the receipt line
/// is `suspend fell back: <reason>`. Never a host path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The row is not `SUSPENDED` (still being written, or a resume already holds it).
    NotReady(&'static str),
    Expired,
    GoldenKeyChanged,
    HeadMoved,
    /// The kept disk does not have the newest version of every app's data (DS-R240).
    AppDataMoved,
    FileMissing(&'static str),
    /// Wrong key (the node's master key changed) or a damaged file.
    CannotDecrypt,
    /// The kept disk image could not be put in the new session's place.
    DiskNotPlaced,
    /// The VMM refused the snapshot.
    LoadFailed,
    /// A between-runs snapshot was written by another agent than the one the new run uses
    /// (SU-R22).
    DifferentAgent,
    /// A between-runs snapshot belongs to another workspace than the new run's (SU-R22).
    DifferentWorkspace,
    /// A between-runs snapshot holds other skills than the new run's session (KT-R427).
    DifferentSkills,
    /// The snapshot is a diff against a golden snapshot that is no longer on the node, or is
    /// another bake of the same key (SU-R29): a diff memory file is never loaded without its base.
    GoldenBaseGone,
    /// The guest did not accept the reseed (`timed_out` when it did not answer in time).
    ReseedFailed {
        timed_out: bool,
    },
    /// The session's boot ended before it could load the snapshot (no free slot, say).
    BootFailed,
    /// The image the run's machine was pinned to is no longer held by the node: the run resumes
    /// on the image today's resume picks.
    ImageGone,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::NotReady(why) => write!(f, "the snapshot is not ready ({why})"),
            Refusal::Expired => write!(f, "the snapshot expired"),
            Refusal::GoldenKeyChanged => write!(
                f,
                "the node's image, kernel or VM size changed since the park (golden key differs)"
            ),
            Refusal::HeadMoved => write!(f, "the workspace moved since the park (HEAD differs)"),
            Refusal::AppDataMoved => write!(
                f,
                "the kept disk does not have the newest data of the workspace's apps"
            ),
            Refusal::FileMissing(name) => write!(f, "snapshot file missing ({name})"),
            Refusal::CannotDecrypt => write!(
                f,
                "a snapshot file could not be decrypted (node key changed, file damaged or swapped)"
            ),
            Refusal::DiskNotPlaced => write!(f, "the kept disk image could not be put in place"),
            Refusal::LoadFailed => write!(f, "the VMM could not load the snapshot"),
            Refusal::DifferentAgent => {
                write!(f, "the snapshot was kept by a different agent")
            }
            Refusal::DifferentWorkspace => {
                write!(f, "the snapshot was kept for a different workspace")
            }
            Refusal::DifferentSkills => {
                write!(f, "the agent's skills changed since the snapshot was kept")
            }
            Refusal::GoldenBaseGone => write!(f, "the golden base is gone"),
            Refusal::ReseedFailed { timed_out: true } => write!(
                f,
                "the restored guest did not answer the reseed within the boot timeout"
            ),
            Refusal::ReseedFailed { timed_out: false } => {
                write!(f, "the restored guest refused the reseed")
            }
            Refusal::BootFailed => write!(f, "the session did not boot"),
            Refusal::ImageGone => write!(f, "the run's image is no longer on the node"),
        }
    }
}

/// What the resume compares the row against: the node's golden key for the run's image and size,
/// the workspace HEAD now, and the clock.
#[derive(Debug, Clone, Copy)]
pub struct ResumeChecks<'a> {
    pub golden_key: &'a str,
    pub workspace_head: &'a str,
    /// The workspace the run works in.
    pub workspace_id: &'a str,
    pub now: i64,
}

/// Whether a machine of this workspace sleeps between two runs.
pub fn sleeps_in(
    store: &SqliteWorkflowStore,
    workspace_id: &str,
) -> Result<bool, OrchestratorError> {
    let conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let sql = "SELECT EXISTS (SELECT 1 FROM run_suspend WHERE workspace_id = ?1)";
    Ok(conn.query_row(sql, [workspace_id], |row| row.get(0))?)
}

/// A snapshot that passed the checks: its row is `RESUMING` and its three files are decrypted
/// into the resume folder.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub row: SuspendRow,
    /// The decrypted memory file, in the folder the caller named.
    pub memory: PathBuf,
    /// The decrypted VM state file, in the same folder.
    pub state: PathBuf,
    /// The decrypted disk image, in the same folder: the caller renames it into the session's
    /// image path (same filesystem), so it does not stay behind.
    pub disk: PathBuf,
    /// Seconds between the park and now.
    pub age_secs: i64,
}

/// SU-R6, SU-R16: checks the run's snapshot, marks it `RESUMING` and decrypts its memory, state
/// and disk files into `resume_dir` (created mode 0700; every file 0600: a jailed VMM gets them
/// owned by its jail uid when they are staged, `Vmm::stage_suspended_restore`, so no file is ever
/// readable by another user, also through its link in the jail). `Ok(None)` when the run has no
/// snapshot. An `Err` leaves the row and the snapshot as they are, and removes any decrypted
/// file it wrote: the caller deletes the rest ([`delete`]) and the run resumes on a fresh VM
/// (SU-R8).
pub fn prepare_resume(
    store: &SqliteWorkflowStore,
    master_key: &[u8; 32],
    drive9_root: &Path,
    run_id: &str,
    checks: ResumeChecks<'_>,
    resume_dir: &Path,
) -> Result<Option<Prepared>, Refusal> {
    let row = match get(store, run_id) {
        Ok(Some(row)) => row,
        Ok(None) => return Ok(None),
        Err(e) => {
            tracing::warn!("[suspend] run '{run_id}': the snapshot row is unreadable: {e}");
            return Ok(None);
        }
    };
    match row.state {
        State::Suspended => {}
        State::Writing => return Err(Refusal::NotReady("still being written")),
        State::Resuming => return Err(Refusal::NotReady("a resume already holds it")),
    }
    if checks.now >= row.expires_at {
        return Err(Refusal::Expired);
    }
    if row.golden_key != checks.golden_key {
        return Err(Refusal::GoldenKeyChanged);
    }
    if row.workspace_head != checks.workspace_head {
        return Err(Refusal::HeadMoved);
    }
    let layout = vam_storage::Drive9Layout::new(drive9_root.to_path_buf());
    let recorded = row.app_data.as_deref();
    if !crate::data_sets::sleeping::may_wake(store, &layout, checks.workspace_id, recorded) {
        return Err(Refusal::AppDataMoved);
    }
    let dir = snapshot_dir(drive9_root, run_id);
    for role in FileRole::ALL {
        if !dir.join(role.sealed_name()).is_file() {
            return Err(Refusal::FileMissing(role.sealed_name()));
        }
    }
    // SU-R29: a diff memory file is only the pages the session changed; its base must be there.
    let golden_base = match row.diff_base.as_deref() {
        Some(base) => Some(golden_base_paths(drive9_root, base)?),
        None => None,
    };
    match mark_resuming(store, run_id) {
        Ok(true) => {}
        Ok(false) => return Err(Refusal::NotReady("a resume already holds it")),
        Err(e) => {
            tracing::warn!("[suspend] run '{run_id}': could not mark the snapshot RESUMING: {e}");
            return Err(Refusal::NotReady("its row could not be updated"));
        }
    }
    let out = |role: FileRole| resume_dir.join(role.plain_name());
    let decrypted = create_private_dir(resume_dir)
        .map_err(ResumeBuildError::from)
        .and_then(|()| {
            FileRole::ALL.into_iter().try_for_each(|role| {
                let (enc, plain) = (dir.join(role.sealed_name()), out(role));
                match (&golden_base, role) {
                    (Some((paths, identity)), FileRole::Memory) => {
                        copy_golden_memory(paths, identity, &plain)?;
                        decrypt_snapshot_file_into(master_key, run_id, role, &enc, &plain)?;
                    }
                    _ => {
                        decrypt_snapshot_file(master_key, run_id, role, &enc, &plain)?;
                    }
                }
                Ok::<(), ResumeBuildError>(())
            })
        });
    if let Err(e) = decrypted {
        tracing::warn!("[suspend] run '{run_id}': the snapshot did not decrypt: {e}");
        for role in FileRole::ALL {
            let _ = fs::remove_file(out(role));
        }
        // A golden base that went while the memory was built is its own reason.
        return Err(match e {
            ResumeBuildError::BaseGone => Refusal::GoldenBaseGone,
            ResumeBuildError::Other(_) => Refusal::CannotDecrypt,
        });
    }
    Ok(Some(Prepared {
        age_secs: (checks.now - row.created_at).max(0),
        row,
        memory: out(FileRole::Memory),
        state: out(FileRole::State),
        disk: out(FileRole::Disk),
    }))
}

/// SU-R21: the highest lease generation the guest of run `run_id`'s machine has been given: the
/// generation of its last session and of every lease issued for the run. The guest fences its
/// lease generation and never lowers it on a reseed, so a machine kept for the thread's next run
/// is reseeded above this (a lease below it would be stale). `None` when nothing is recorded.
pub fn retained_lease_generation(store: &SqliteWorkflowStore, run_id: &str) -> Option<i64> {
    let from_leases: Option<i64> = {
        let connection = lock(store).ok()?;
        connection
            .query_row(
                "SELECT MAX(lifecycle_generation) FROM attempts WHERE run_id = ?1",
                params![run_id],
                |row| row.get(0),
            )
            .ok()
            .flatten()
    };
    let from_session = store
        .get_run_session_id(run_id)
        .ok()
        .flatten()
        .and_then(|session| store.load_session(&session).ok())
        .map(|session| session.lifecycle_generation);
    from_leases.into_iter().chain(from_session).max()
}

/// SU-R21: the thread's between-runs row, in any state.
pub fn between_runs_row(
    store: &SqliteWorkflowStore,
    workspace_id: &str,
    thread_ref: &str,
) -> Result<Option<SuspendRow>, OrchestratorError> {
    let connection = lock(store)?;
    let found = connection
        .query_row(
            &format!(
                "SELECT {ROW_COLUMNS} FROM run_suspend
                 WHERE kind = 'between_runs' AND workspace_id = ?1 AND thread_ref = ?2"
            ),
            params![workspace_id, thread_ref],
            row_from,
        )
        .optional()?;
    match found {
        None => Ok(None),
        Some((mut row, state, kind)) => {
            row.state = State::parse(&state)
                .ok_or_else(|| OrchestratorError::CorruptState(format!("run_suspend {state}")))?;
            row.kind = Kind::parse(&kind)
                .ok_or_else(|| OrchestratorError::CorruptState(format!("run_suspend {kind}")))?;
            Ok(Some(row))
        }
    }
}

/// SU-R21, SU-R22: whether a new run may boot on a between-runs snapshot as far as who it
/// belongs to is concerned: the same agent and the same workspace. (The HEAD, the keys and the
/// files are checked by [`prepare_resume`].)
pub fn check_follow_up(
    row: &SuspendRow,
    workspace_id: &str,
    agent_id: &str,
) -> Result<(), Refusal> {
    if row.workspace_id != workspace_id {
        return Err(Refusal::DifferentWorkspace);
    }
    if row.agent_id != agent_id {
        return Err(Refusal::DifferentAgent);
    }
    Ok(())
}

/// KT-R427: a kept machine still has the skills it booted with. A session that has others boots its
/// own machine, so that what the session notes about its tools is true of the machine it runs on.
/// The same for the company's rules for apps, which stand in a skill (FA-R207).
pub(crate) fn check_kept_skills(
    store: &SqliteWorkflowStore,
    kept_run: &str,
    session_id: &str,
) -> Result<(), Refusal> {
    // Every tool that a skill runs, and the skill of each one that reaches a service.
    let skills_of = |session: &str| -> Result<_, OrchestratorError> {
        let catalog = store.get_tool_catalog(session)?;
        let code: std::collections::BTreeSet<_> = catalog
            .into_iter()
            .filter(|t| !matches!(t.command.as_str(), "builtin" | "host"))
            .map(|t| (t.tool_name, t.command, t.entrypoint, t.digest))
            .collect();
        Ok((
            code,
            store.tool_skills(session)?,
            store.noted_app_rules(session)?,
        ))
    };
    let kept = store
        .get_run_session_id(kept_run)
        .and_then(|kept| skills_of(kept.as_deref().unwrap_or_default()));
    match (kept, skills_of(session_id)) {
        (Ok(kept), Ok(new)) if kept == new => Ok(()),
        _ => Err(Refusal::DifferentSkills),
    }
}

/// How long a decision waits for a park that is still writing its snapshot.
pub const PARK_WRITE_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// A decision on a run whose park is mid-write (SU-R6, row `WRITING`, the VM paused for the
/// snapshot): waits, polling the row, until the write ends. Returns `Ok(true)` when it was
/// writing and has ended (the row is `SUSPENDED`, or it is gone because the write failed and the
/// run parked the old way), `Ok(false)` when no write was in progress, and `Err(())` when it was
/// still writing after `limit`. The decision must never resume into the paused VM.
pub async fn wait_for_park_write(
    store: &SqliteWorkflowStore,
    run_id: &str,
    limit: std::time::Duration,
) -> Result<bool, ()> {
    let writing = |store: &SqliteWorkflowStore| matches!(get(store, run_id), Ok(Some(row)) if row.state == State::Writing);
    if !writing(store) {
        return Ok(false);
    }
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        if !writing(store) {
            return Ok(true);
        }
    }
    Err(())
}

// ---- drops (SU-R10, R11) ---------------------------------------------------------------------

/// Deletes the folders the rows of `run_ids` name, and the rows. The folder is the row's own
/// `dir`, so a caller needs no drive9 root; one that does not sit directly under a folder named
/// `suspend` is left alone (a damaged row never points a delete elsewhere).
fn drop_stored(connection: &Connection, run_ids: &[String]) -> Result<usize, OrchestratorError> {
    let mut dropped = 0;
    for run_id in run_ids {
        let Some(dir) = take_row(connection, run_id)? else {
            continue;
        };
        dropped += 1;
        remove_taken(&dir);
    }
    Ok(dropped)
}

/// Deletes the row of one run and answers its folder, `None` without a row.
fn take_row(connection: &Connection, run_id: &str) -> Result<Option<PathBuf>, OrchestratorError> {
    let dir: Option<String> = connection
        .query_row(
            "SELECT dir FROM run_suspend WHERE run_id = ?1",
            params![run_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(dir) = dir else { return Ok(None) };
    connection.execute("DELETE FROM run_suspend WHERE run_id = ?1", params![run_id])?;
    let dir = PathBuf::from(dir);
    let under_suspend = dir
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == SUSPEND_DIR);
    if !under_suspend {
        tracing::warn!(
            "[suspend] run '{run_id}': the row names {}, not under a {SUSPEND_DIR} folder; its row goes, the folder stays",
            dir.display()
        );
    }
    Ok(Some(dir))
}

/// Deletes the folder of a row that [`take_row`] took, when it is one of ours.
pub(crate) fn remove_taken(dir: &Path) {
    let under_suspend = dir
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == SUSPEND_DIR);
    if under_suspend {
        remove_dir_quietly(dir);
    }
}

fn run_ids_by(
    connection: &Connection,
    sql: &str,
    bind: &str,
) -> Result<Vec<String>, OrchestratorError> {
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map(params![bind], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Deletes the run's folder and row on `connection`: for the end of a run, which holds the
/// store's connection already (a call that locks it again would wait forever). Nothing happens
/// for a run with no snapshot, and a between-runs snapshot stays (SU-R20: it is for the next
/// run of the thread, not this one).
pub(crate) fn drop_run_on(connection: &Connection, run_id: &str) -> Result<(), OrchestratorError> {
    let parked = run_ids_by(
        connection,
        "SELECT run_id FROM run_suspend WHERE kind = 'parked' AND run_id = ?1",
        run_id,
    )?;
    drop_stored(connection, &parked).map(|_| ())
}

/// Deletes the snapshots of every run in a Space (same transaction as the Space's other rows).
pub(crate) fn drop_rows_of_space(
    connection: &Connection,
    space_id: &str,
) -> Result<usize, OrchestratorError> {
    drop_stored(connection, &runs_of_space(connection, space_id)?)
}

/// The rows of [`drop_rows_of_space`] alone, for a transaction that may still fail: the folders
/// are answered, and [`remove_taken`] deletes them after the commit. A stop between leaves folders
/// without a row, which the next start removes (SU-R13).
pub(crate) fn take_rows_of_space(
    connection: &Connection,
    space_id: &str,
) -> Result<Vec<PathBuf>, OrchestratorError> {
    let mut dirs = Vec::new();
    for run_id in runs_of_space(connection, space_id)? {
        dirs.extend(take_row(connection, &run_id)?);
    }
    Ok(dirs)
}

fn runs_of_space(
    connection: &Connection,
    space_id: &str,
) -> Result<Vec<String>, OrchestratorError> {
    run_ids_by(
        connection,
        "SELECT run_id FROM run_suspend
         WHERE run_id IN (SELECT run_id FROM runs WHERE space_id = ?1)
            OR (kind = 'between_runs' AND workspace_id = ?1)",
        space_id,
    )
}

/// SU-R23: deletes the thread's between-runs snapshot (the thread was deleted).
pub(crate) fn drop_between_runs_of_thread(
    connection: &Connection,
    workspace_id: &str,
    thread_ref: &str,
) -> Result<usize, OrchestratorError> {
    let mut statement = connection.prepare(
        "SELECT run_id FROM run_suspend
         WHERE kind = 'between_runs' AND workspace_id = ?1 AND thread_ref = ?2",
    )?;
    let run_ids: Vec<String> = statement
        .query_map(params![workspace_id, thread_ref], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<Result<_, _>>()?;
    drop(statement);
    drop_stored(connection, &run_ids)
}

/// SU-R23: deletes the between-runs snapshots an agent kept for `person` (the agent was deleted
/// or the person's access to it revoked).
pub(crate) fn drop_between_runs_of_agent(
    connection: &Connection,
    agent_id: &str,
    person: &str,
) -> Result<usize, OrchestratorError> {
    let mut statement = connection.prepare(
        "SELECT run_id FROM run_suspend
         WHERE kind = 'between_runs' AND agent_id = ?1 AND person_id = ?2",
    )?;
    let run_ids: Vec<String> = statement
        .query_map(params![agent_id, person], |row| row.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    drop(statement);
    drop_stored(connection, &run_ids)
}

/// Deletes the snapshots of every run of `person` (SU-R11: a memory forget was answered for
/// them). Returns how many went.
pub fn drop_for_person(
    store: &SqliteWorkflowStore,
    person: &str,
) -> Result<usize, OrchestratorError> {
    let connection = lock(store)?;
    let run_ids = run_ids_by(
        &connection,
        "SELECT run_id FROM run_suspend
         WHERE run_id IN (SELECT run_id FROM runs WHERE owner_user_id = ?1)
            OR (kind = 'between_runs' AND person_id = ?1)",
        person,
    )?;
    drop_stored(&connection, &run_ids)
}

/// Deletes the snapshots of runs that ended by a path that never reached [`drop_run_on`] (a
/// safety net, run by [`sweep`] and at start).
fn drop_finished_runs(connection: &Connection) -> Result<usize, OrchestratorError> {
    let ended = crate::receipt::TERMINAL_STATES
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(",");
    let mut statement = connection.prepare(&format!(
        "SELECT run_id FROM run_suspend
         WHERE kind = 'parked' AND run_id IN (SELECT run_id FROM runs WHERE state IN ({ended}))"
    ))?;
    let run_ids: Vec<String> = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    drop(statement);
    drop_stored(connection, &run_ids)
}

impl SqliteWorkflowStore {
    /// Sets the suspend settings and the master key a resume decrypts with. `vamd` calls it once
    /// at start, with the key whenever it is readable, so a snapshot written before the switch
    /// went off can still be resumed or deleted.
    pub fn set_suspend_config(&self, config: ParkConfig) {
        if let Ok(mut slot) = self.suspend_config.write() {
            *slot = Some(config);
        }
    }

    /// SU-R26: remembers that the session was restored from the golden snapshot of `golden_key`
    /// with dirty-page tracking on, so its park can write a diff against it.
    pub fn note_dirty_tracking(&self, session_id: &str, golden_key: &str) {
        if let Ok(mut tracked) = self.dirty_tracked.lock() {
            tracked.insert(session_id.to_string(), golden_key.to_string());
        }
    }

    /// The golden key a session was restored from with tracking on, if it was (and vamd has not
    /// restarted since).
    pub fn dirty_tracking_base(&self, session_id: &str) -> Option<String> {
        self.dirty_tracked.lock().ok()?.get(session_id).cloned()
    }

    /// Forgets a session's tracking (the session ended).
    pub fn forget_dirty_tracking(&self, session_id: &str) {
        if let Ok(mut tracked) = self.dirty_tracked.lock() {
            tracked.remove(session_id);
        }
    }

    /// The config [`Self::set_suspend_config`] set, if any.
    pub fn suspend_config(&self) -> Option<ParkConfig> {
        self.suspend_config.read().ok().and_then(|c| c.clone())
    }
}

// ---- encryption ------------------------------------------------------------------------------

fn hmac(key: &[u8], parts: &[&[u8]]) -> Result<[u8; 32], OrchestratorError> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key)
        .map_err(|e| OrchestratorError::SecretsMasterKey(e.to_string()))?;
    for part in parts {
        mac.update(part);
    }
    Ok(mac.finalize().into_bytes().into())
}

/// HKDF-SHA256 (RFC 5869) filling `out`, which holds at most 255 * 32 bytes.
fn hkdf_sha256(
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    out: &mut [u8],
) -> Result<(), OrchestratorError> {
    if out.len() > 255 * 32 {
        return Err(OrchestratorError::SecretsMasterKey(
            "hkdf output too long".into(),
        ));
    }
    let prk = hmac(salt, &[ikm])?;
    let mut previous: Vec<u8> = Vec::new();
    for (index, block) in out.chunks_mut(32).enumerate() {
        let counter = [(index + 1) as u8];
        let t = hmac(&prk, &[&previous, info, &counter])?;
        block.copy_from_slice(&t[..block.len()]);
        previous = t.to_vec();
    }
    Ok(())
}

/// Random bytes written after the magic of every encrypted file and mixed into its key.
const FILE_SALT_BYTES: usize = 32;

/// Which of a snapshot's three files a sealed file is. The role is bound into the key and every
/// chunk's associated data, so a sealed file cannot be passed off as another role's (SU-R16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRole {
    Memory,
    State,
    Disk,
}

impl FileRole {
    /// Every role, in the order a park seals them and a resume opens them.
    pub const ALL: [FileRole; 3] = [FileRole::Memory, FileRole::State, FileRole::Disk];

    fn byte(self) -> u8 {
        match self {
            FileRole::Memory => 1,
            FileRole::State => 2,
            FileRole::Disk => 3,
        }
    }

    fn label(self) -> &'static str {
        match self {
            FileRole::Memory => "memory",
            FileRole::State => "state",
            FileRole::Disk => "disk",
        }
    }

    /// The plaintext name inside a snapshot folder (park) or a resume folder (resume).
    pub fn plain_name(self) -> &'static str {
        match self {
            FileRole::Memory => MEMORY_FILE,
            FileRole::State => STATE_FILE,
            FileRole::Disk => DISK_FILE,
        }
    }

    /// The sealed name inside a snapshot folder.
    pub fn sealed_name(self) -> &'static str {
        match self {
            FileRole::Memory => MEMORY_ENC_FILE,
            FileRole::State => STATE_ENC_FILE,
            FileRole::Disk => DISK_ENC_FILE,
        }
    }
}

/// The per-file key: HKDF-SHA256(master key, salt = run hash || the file's random salt,
/// info = a fixed label || the file's role). The random salt makes every file's key unique, even
/// when one run is suspended more than once, so the counter nonces are never reused under one
/// key; the run hash and the role tie the key to one run and one role.
pub fn snapshot_key(
    master_key: &[u8; 32],
    run_id: &str,
    role: FileRole,
    file_salt: &[u8; FILE_SALT_BYTES],
) -> Result<[u8; 32], OrchestratorError> {
    let mut salt = run_hash(run_id).into_bytes();
    salt.extend_from_slice(file_salt);
    let info = format!("vam suspend snapshot v3 {}", role.label());
    let mut key = [0u8; 32];
    hkdf_sha256(master_key, &salt, info.as_bytes(), &mut key)?;
    Ok(key)
}

fn chunk_nonce(index: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(&index.to_be_bytes());
    nonce
}

/// The file's role, the chunk's index, whether it is the last one, the chunk's offset in the
/// file and the file's length are bound in, so a dropped, reordered, moved or truncated chunk, a
/// changed length, or a file used under another role, fails to decrypt (SU-R16, SU-R28).
fn chunk_aad(role: FileRole, index: u64, last: bool, offset: u64, file_len: u64) -> [u8; 26] {
    let mut aad = [0u8; 26];
    aad[0] = role.byte();
    aad[1..9].copy_from_slice(&index.to_be_bytes());
    aad[9] = u8::from(last);
    aad[10..18].copy_from_slice(&offset.to_be_bytes());
    aad[18..26].copy_from_slice(&file_len.to_be_bytes());
    aad
}

/// AES-256-GCM through `ring`, whose core is assembly: the same format as any AES-GCM
/// (ciphertext then the 16-byte tag), and fast in debug builds too, where a pure Rust cipher ran
/// at about 5 MB/s and a test node took minutes to park a 512 MiB VM.
fn chunk_cipher(key: &[u8]) -> Result<LessSafeKey, OrchestratorError> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| OrchestratorError::SecretsMasterKey("bad snapshot key length".to_string()))
}

fn crypto_error(what: &str) -> OrchestratorError {
    OrchestratorError::SecretDecryptFailed(format!("suspend snapshot: {what}"))
}

fn read_full(reader: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = reader.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

/// Encrypts the role's plaintext file in `dir` (for example `vm_mem.bin`) to its sealed name (for
/// example `vm_mem.bin.enc`; mode 0600, written under a temporary name and renamed) and removes
/// the plaintext, on success and on failure. Returns the size of the sealed file.
pub fn encrypt_snapshot_file(
    master_key: &[u8; 32],
    run_id: &str,
    role: FileRole,
    dir: &Path,
) -> Result<u64, OrchestratorError> {
    encrypt_snapshot_file_as(master_key, run_id, role, dir, Holes::WholeIfUnknown)
}

/// How the data regions of a file are found when it is sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holes {
    /// A full snapshot holds all its memory: a filesystem that cannot report holes seals the
    /// file whole, which is still the file.
    WholeIfUnknown,
    /// A diff memory file (SU-R28, R29) is written over the golden copy at resume, so a clean
    /// page sealed as data (zeros) would overwrite golden memory. The holes must be reported:
    /// with no hole detection, or a file that reports none, the diff is refused.
    Required,
}

fn encrypt_snapshot_file_as(
    master_key: &[u8; 32],
    run_id: &str,
    role: FileRole,
    dir: &Path,
    holes: Holes,
) -> Result<u64, OrchestratorError> {
    let plain = dir.join(role.plain_name());
    let result = encrypt_file(
        master_key,
        run_id,
        role,
        &plain,
        &dir.join(role.sealed_name()),
        holes,
    );
    let _ = fs::remove_file(&plain);
    result
}

/// SU-R16: seals the memory, state and disk files of a snapshot folder. On any failure every
/// plaintext and sealed file in the folder is removed, so a failed park leaves nothing readable.
/// Returns the folder's size once all three are sealed.
///
/// `diff` says the memory file is a `Diff` snapshot (SU-R27): it is sealed only when the
/// filesystem reports its holes, so no clean page is ever sealed as data (a diff whose holes
/// cannot be told is refused, and the run parks or ends the old way, SU-R14).
pub fn seal_snapshot(
    master_key: &[u8; 32],
    run_id: &str,
    dir: &Path,
    diff: bool,
) -> Result<u64, OrchestratorError> {
    let sealed = FileRole::ALL.into_iter().try_for_each(|role| {
        let holes = if diff && role == FileRole::Memory {
            Holes::Required
        } else {
            Holes::WholeIfUnknown
        };
        encrypt_snapshot_file_as(master_key, run_id, role, dir, holes).map(|_| ())
    });
    if let Err(e) = sealed {
        for role in FileRole::ALL {
            let _ = fs::remove_file(dir.join(role.plain_name()));
            let _ = fs::remove_file(dir.join(role.sealed_name()));
        }
        return Err(e);
    }
    dir_bytes(dir)
}

fn encrypt_file(
    master_key: &[u8; 32],
    run_id: &str,
    role: FileRole,
    plain: &Path,
    enc: &Path,
    holes: Holes,
) -> Result<u64, OrchestratorError> {
    let mut file_salt = [0u8; FILE_SALT_BYTES];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut file_salt);
    let key = snapshot_key(master_key, run_id, role, &file_salt)?;
    let cipher = chunk_cipher(&key)?;
    let tmp = enc.with_extension("enc.tmp");
    let outcome = (|| -> Result<u64, OrchestratorError> {
        let input = fs::File::open(plain)?;
        let file_len = input.metadata()?.len();
        let regions = match holes {
            Holes::WholeIfUnknown => data_regions(&input, file_len)?,
            Holes::Required => diff_regions(&input, file_len)?,
        };
        let chunks = chunk_plan(&regions);
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        output.write_all(MAGIC)?;
        output.write_all(&file_salt)?;
        output.write_all(&file_len.to_be_bytes())?;
        let mut written = HEADER_BYTES as u64;
        let mut buf = Vec::with_capacity(CHUNK_BYTES + TAG_BYTES);
        for (index, &(offset, len)) in chunks.iter().enumerate() {
            let last = index + 1 == chunks.len();
            buf.clear();
            buf.resize(len as usize, 0);
            input.read_exact_at(&mut buf, offset)?;
            cipher
                .seal_in_place_append_tag(
                    Nonce::assume_unique_for_key(chunk_nonce(index as u64)),
                    Aad::from(chunk_aad(role, index as u64, last, offset, file_len)),
                    &mut buf,
                )
                .map_err(|_| crypto_error("encrypt failed"))?;
            output.write_all(&offset.to_be_bytes())?;
            output.write_all(&(buf.len() as u32).to_be_bytes())?;
            output.write_all(&buf)?;
            written += CHUNK_HEADER_BYTES as u64 + buf.len() as u64;
        }
        output.sync_all()?;
        Ok(written)
    })();
    match outcome {
        Ok(size) => {
            fs::rename(&tmp, enc)?;
            Ok(size)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// The `(offset, length)` of every stretch of `file` that holds data, found with `SEEK_DATA` and
/// `SEEK_HOLE` (SU-R28): a diff snapshot's memory file is sparse, and only the pages it wrote
/// are sealed. A filesystem that does not support the seeks, or a file with no holes, is one
/// region of the whole file. The regions are in order and never overlap.
fn data_regions(file: &fs::File, len: u64) -> std::io::Result<Vec<(u64, u64)>> {
    Ok(seek_regions(file, len)?.unwrap_or_else(|| whole_region(len)))
}

fn whole_region(len: u64) -> Vec<(u64, u64)> {
    if len == 0 {
        Vec::new()
    } else {
        vec![(0, len)]
    }
}

/// The data regions of a diff memory file (SU-R28, R29). Refused (an error) when the filesystem
/// cannot report holes, or reports none for a file that has data: its clean pages would then be
/// sealed as zeros and written over the golden memory at resume, and AES-GCM would accept them.
fn diff_regions(file: &fs::File, len: u64) -> std::io::Result<Vec<(u64, u64)>> {
    match seek_regions(file, len)? {
        None => Err(std::io::Error::other(
            "the filesystem reports no holes: a diff snapshot cannot be sealed",
        )),
        Some(regions) if len > 0 && regions == whole_region(len) => Err(std::io::Error::other(
            "the diff memory file reports no holes: a diff snapshot is refused",
        )),
        Some(regions) => Ok(regions),
    }
}

/// [`data_regions`] as the filesystem reports them; `None` when it cannot (no `SEEK_DATA` or
/// `SEEK_HOLE`, or an answer that makes no sense).
fn seek_regions(file: &fs::File, len: u64) -> std::io::Result<Option<Vec<(u64, u64)>>> {
    use std::os::unix::io::AsRawFd;
    let fd = file.as_raw_fd();
    let mut regions = Vec::new();
    let mut pos = 0u64;
    while pos < len {
        // SAFETY: `fd` is open for the whole call and `lseek` reads no memory of ours.
        let data = unsafe { libc::lseek(fd, pos as libc::off_t, libc::SEEK_DATA) };
        if data < 0 {
            return match std::io::Error::last_os_error().raw_os_error() {
                // Nothing but a hole to the end of the file.
                Some(libc::ENXIO) => Ok(Some(regions)),
                // The filesystem has no SEEK_DATA.
                _ => Ok(None),
            };
        }
        let data = data as u64;
        // SAFETY: as above.
        let hole = unsafe { libc::lseek(fd, data as libc::off_t, libc::SEEK_HOLE) };
        if hole < 0 {
            return Ok(None);
        }
        let end = (hole as u64).min(len);
        if end <= data {
            return Ok(None);
        }
        regions.push((data, end - data));
        pos = end;
    }
    Ok(Some(regions))
}

/// Splits data regions into chunks of at most [`CHUNK_BYTES`]. A file with no data (empty, or all
/// hole) is one empty chunk at offset 0, so a sealed file always holds a last chunk to check.
fn chunk_plan(regions: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut chunks = Vec::new();
    for &(start, len) in regions {
        let mut done = 0u64;
        while done < len {
            let take = (len - done).min(CHUNK_BYTES as u64);
            chunks.push((start + done, take));
            done += take;
        }
    }
    if chunks.is_empty() {
        chunks.push((0, 0));
    }
    chunks
}

/// Why the files of a resume could not be built.
enum ResumeBuildError {
    /// The golden memory file changed or went while it was copied.
    BaseGone,
    Other(String),
}

impl From<OrchestratorError> for ResumeBuildError {
    fn from(e: OrchestratorError) -> Self {
        ResumeBuildError::Other(e.to_string())
    }
}

impl From<std::io::Error> for ResumeBuildError {
    fn from(e: std::io::Error) -> Self {
        ResumeBuildError::Other(e.to_string())
    }
}

impl std::fmt::Display for ResumeBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResumeBuildError::BaseGone => write!(f, "the golden base changed"),
            ResumeBuildError::Other(why) => write!(f, "{why}"),
        }
    }
}

/// The `diff_base` text of a row: the golden key and, after an `@`, which memory file of it the
/// session was loaded from ([`crate::golden::memory_identity`]).
pub fn diff_base_text(key: &str, identity: &str) -> String {
    format!("{key}@{identity}")
}

/// SU-R29: the golden snapshot a diff row was taken against, and the memory identity it recorded.
/// The snapshot must be complete on the node and its memory file must be the one the session
/// loaded (the key is a hash of the inputs, so a re-bake of an evicted snapshot has the same key
/// and a different memory file). Anything else is [`Refusal::GoldenBaseGone`].
fn golden_base_paths(
    drive9_root: &Path,
    diff_base: &str,
) -> Result<(crate::golden::GoldenSnapshotPaths, String), Refusal> {
    let (key, identity) = diff_base.rsplit_once('@').ok_or(Refusal::GoldenBaseGone)?;
    let paths = crate::golden::golden_paths_for_key(&crate::golden::golden_root(drive9_root), key);
    if identity.is_empty()
        || !crate::golden::golden_files_valid(&paths, key)
        || crate::golden::memory_identity(&paths).as_deref() != Some(identity)
    {
        return Err(Refusal::GoldenBaseGone);
    }
    Ok((paths, identity.to_string()))
}

/// FICLONE, `_IOW(0x94, 9, int)`: make the destination share the source's extents.
const FICLONE: u64 = 0x4004_9409;

/// SU-R29: builds `out` (mode 0600) as a copy of the golden memory file: a reflink where the
/// filesystem allows, else a sparse copy (only the data regions are read and written). The
/// golden file's identity is checked again after the copy, so a re-bake that raced the copy is
/// caught. A failed copy leaves no `out`.
fn copy_golden_memory(
    golden: &crate::golden::GoldenSnapshotPaths,
    identity: &str,
    out: &Path,
) -> Result<(), ResumeBuildError> {
    let copied = copy_sparse_or_reflink(&golden.vm_mem, out);
    let still_there = crate::golden::memory_identity(golden).as_deref() == Some(identity);
    match copied {
        Ok(()) if still_there => Ok(()),
        Ok(()) => {
            let _ = fs::remove_file(out);
            Err(ResumeBuildError::BaseGone)
        }
        Err(e) => {
            let _ = fs::remove_file(out);
            if still_there {
                Err(e.into())
            } else {
                Err(ResumeBuildError::BaseGone)
            }
        }
    }
}

fn copy_sparse_or_reflink(src: &Path, out: &Path) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let input = fs::File::open(src)?;
    let len = input.metadata()?.len();
    let output = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(out)?;
    // SAFETY: both descriptors are open for the whole call; FICLONE reads no memory of ours.
    let cloned = unsafe { libc::ioctl(output.as_raw_fd(), FICLONE as _, input.as_raw_fd()) } == 0;
    if cloned {
        return Ok(());
    }
    output.set_len(len)?;
    let mut buf = vec![0u8; 1 << 20];
    for (start, region) in data_regions(&input, len)? {
        let mut done = 0u64;
        while done < region {
            let take = (region - done).min(buf.len() as u64) as usize;
            input.read_exact_at(&mut buf[..take], start + done)?;
            output.write_all_at(&buf[..take], start + done)?;
            done += take as u64;
        }
    }
    output.sync_all()
}

/// Decrypts the sealed file `enc` of the given role to `out` (mode 0600), a file of the recorded
/// length with each chunk written at its offset, so holes stay holes. A wrong key, another run's
/// file, a file of another role, a changed byte, a moved, dropped or reordered chunk, a file of
/// an older format or a truncated file is an error and leaves no `out` behind. Returns the bytes
/// of data written.
pub fn decrypt_snapshot_file(
    master_key: &[u8; 32],
    run_id: &str,
    role: FileRole,
    enc: &Path,
    out: &Path,
) -> Result<u64, OrchestratorError> {
    let result = decrypt_file(master_key, run_id, role, enc, out, false);
    if result.is_err() {
        let _ = fs::remove_file(out);
    }
    result
}

/// SU-R29: [`decrypt_snapshot_file`] into a file that already holds the golden memory: the
/// chunks are written at their offsets over it, so what the diff does not cover keeps the golden
/// bytes. The file is opened without truncating; its length must equal the recorded one (a diff
/// of another golden memory is refused before a byte is written), and it is never resized. On any
/// error `out` is removed.
pub fn decrypt_snapshot_file_into(
    master_key: &[u8; 32],
    run_id: &str,
    role: FileRole,
    enc: &Path,
    out: &Path,
) -> Result<u64, OrchestratorError> {
    let result = decrypt_file(master_key, run_id, role, enc, out, true);
    if result.is_err() {
        let _ = fs::remove_file(out);
    }
    result
}

fn decrypt_file(
    master_key: &[u8; 32],
    run_id: &str,
    role: FileRole,
    enc: &Path,
    out: &Path,
    existing: bool,
) -> Result<u64, OrchestratorError> {
    let mut input = fs::File::open(enc)?;
    let mut magic = [0u8; 8];
    if read_full(&mut input, &mut magic)? != magic.len() || &magic != MAGIC {
        return Err(crypto_error("not a snapshot file"));
    }
    let mut file_salt = [0u8; FILE_SALT_BYTES];
    if read_full(&mut input, &mut file_salt)? != FILE_SALT_BYTES {
        return Err(crypto_error("truncated"));
    }
    let mut len_bytes = [0u8; 8];
    if read_full(&mut input, &mut len_bytes)? != len_bytes.len() {
        return Err(crypto_error("truncated"));
    }
    let file_len = u64::from_be_bytes(len_bytes);
    let key = snapshot_key(master_key, run_id, role, &file_salt)?;
    let cipher = chunk_cipher(&key)?;
    let output = if existing {
        let output = fs::OpenOptions::new().write(true).open(out)?;
        if output.metadata()?.len() != file_len {
            return Err(crypto_error("the file to decrypt into has another length"));
        }
        output
    } else {
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(out)?
    };
    let mut total = 0u64;
    let mut index = 0u64;
    // The end of the data written so far: chunks come in file order and never overlap.
    let mut covered = 0u64;
    let mut sealed = vec![0u8; CHUNK_BYTES + TAG_BYTES];
    // The header of the chunk to read next; the file must hold at least one chunk.
    let mut header = [0u8; CHUNK_HEADER_BYTES];
    if read_full(&mut input, &mut header)? != CHUNK_HEADER_BYTES {
        return Err(crypto_error("truncated"));
    }
    loop {
        let [o0, o1, o2, o3, o4, o5, o6, o7, l0, l1, l2, l3] = header;
        let offset = u64::from_be_bytes([o0, o1, o2, o3, o4, o5, o6, o7]);
        let len = u32::from_be_bytes([l0, l1, l2, l3]) as usize;
        if !(TAG_BYTES..=CHUNK_BYTES + TAG_BYTES).contains(&len) {
            return Err(crypto_error("bad chunk length"));
        }
        let plain_len = (len - TAG_BYTES) as u64;
        if offset < covered
            || offset
                .checked_add(plain_len)
                .is_none_or(|end| end > file_len)
        {
            return Err(crypto_error("chunk outside the file"));
        }
        if read_full(&mut input, &mut sealed[..len])? != len {
            return Err(crypto_error("truncated"));
        }
        // A chunk is the last one when the file ends right after it.
        let last = match read_full(&mut input, &mut header)? {
            0 => true,
            CHUNK_HEADER_BYTES => false,
            _ => return Err(crypto_error("truncated")),
        };
        let plain = cipher
            .open_in_place(
                Nonce::assume_unique_for_key(chunk_nonce(index)),
                Aad::from(chunk_aad(role, index, last, offset, file_len)),
                &mut sealed[..len],
            )
            .map_err(|_| crypto_error("decrypt failed"))?;
        output.write_all_at(plain, offset)?;
        covered = offset + plain_len;
        total += plain_len;
        if last {
            break;
        }
        index += 1;
    }
    // The recorded length last, once every chunk (each binds it) has opened: what no chunk
    // covers stays a hole, and a tampered header never sizes the file.
    if !existing {
        output.set_len(file_len)?;
    }
    output.sync_all()?;
    Ok(total)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use vam_storage::app_data_state::HeldData;

    const MARKER: &[u8] = b"PLAINTEXT-MARKER-0123456789-abcdefghij";

    fn store() -> SqliteWorkflowStore {
        SqliteWorkflowStore::in_memory().unwrap()
    }

    fn snapshot<'a>(run_id: &'a str, expires_at: i64) -> NewSnapshot<'a> {
        NewSnapshot {
            run_id,
            between_runs: None,
            golden_key: "golden-1",
            workspace_head: "head-1",
            vm_size: "2x1024",
            expires_at,
        }
    }

    /// Three full chunks and a bit, with the marker repeated through it.
    fn memory_bytes() -> Vec<u8> {
        let mut bytes = Vec::new();
        while bytes.len() < 3 * CHUNK_BYTES + 777 {
            bytes.extend_from_slice(MARKER);
        }
        bytes
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    fn facts<'a>() -> ParkFacts<'a> {
        ParkFacts {
            process_mode: false,
            origin: "run",
            storage_profile: "default",
            background_work: false,
            node_bytes: 0,
            estimate_bytes: 1024,
        }
    }

    fn on(max_bytes: u64) -> Settings {
        Settings {
            enabled: true,
            between_runs: false,
            ttl_secs: 60,
            max_bytes,
        }
    }

    #[test]
    fn each_ineligible_reason_is_named() {
        assert_eq!(check_eligible(&on(1024), &facts()), Ok(()));
        let cases: [(ParkFacts<'_>, Skip, &str); 5] = [
            (
                ParkFacts {
                    process_mode: true,
                    ..facts()
                },
                Skip::ProcessMode,
                "process mode",
            ),
            (
                ParkFacts {
                    origin: "app",
                    ..facts()
                },
                Skip::AppSession,
                "app session",
            ),
            (
                ParkFacts {
                    storage_profile: "fast",
                    ..facts()
                },
                Skip::StorageProfile("fast".into()),
                "storage profile fast (only default suspends)",
            ),
            (
                ParkFacts {
                    background_work: true,
                    ..facts()
                },
                Skip::BackgroundWork,
                "a background process or worker is running",
            ),
            (
                ParkFacts {
                    node_bytes: 1,
                    ..facts()
                },
                Skip::NodeFull {
                    used: 1,
                    estimate: 1024,
                    limit: 1024,
                },
                "node snapshot limit (VAMD_SUSPEND_MAX_BYTES 1024; 1 used, about 1024 more)",
            ),
        ];
        for (facts, skip, text) in cases {
            let got = check_eligible(&on(1024), &facts).unwrap_err();
            assert_eq!(got, skip);
            assert_eq!(got.to_string(), text);
        }
    }

    #[test]
    fn park_bookkeeping_counts_and_records_head() {
        let store = store();
        let dir = tempfile::tempdir().unwrap();
        let begin = |run: &str| begin_write(&store, dir.path(), &snapshot(run, 99), 5).unwrap();
        let one = begin("run-a");
        fs::write(one.join(DISK_FILE), [0u8; 100]).unwrap();
        assert!(record_head(&store, "run-a", "head-2").unwrap());
        record_app_data(&store, "run-a", &HeldData::default()).unwrap();
        assert!(mark_suspended(&store, "run-a", dir_bytes(&one).unwrap()).unwrap());
        assert_eq!(total_bytes(&store).unwrap(), 100);
        assert_eq!(
            get(&store, "run-a").unwrap().unwrap().workspace_head,
            "head-2"
        );
        // The head of a run that is not being written is not changed.
        assert!(!record_head(&store, "run-a", "head-3").unwrap());
        assert!(!record_head(&store, "run-b", "head-3").unwrap());
        assert_eq!(vm_size_text(2, 512), "2x512");
    }

    #[test]
    fn hkdf_matches_rfc_5869_case_1() {
        let ikm = [0x0b; 22];
        let salt: Vec<u8> = (0x00..=0x0c).collect();
        let info: Vec<u8> = (0xf0..=0xf9).collect();
        let mut okm = [0u8; 42];
        hkdf_sha256(&ikm, &salt, &info, &mut okm).unwrap();
        let expected =
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865";
        let got: String = okm.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn snapshot_memory_is_encrypted_at_rest() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let master = [7u8; 32];
        let dir = begin_write(&store, root.path(), &snapshot("run-1", 10), 1).unwrap();

        // The folder is private and vamd's own.
        let meta = fs::metadata(&dir).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        assert_eq!(meta.uid(), unsafe { libc::geteuid() });
        assert_eq!(
            fs::metadata(suspend_root(root.path()))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(dir, snapshot_dir(root.path(), "run-1"));

        let plain = memory_bytes();
        fs::write(dir.join(MEMORY_FILE), &plain).unwrap();
        let size = encrypt_snapshot_file(&master, "run-1", FileRole::Memory, &dir).unwrap();

        // No plaintext file, and the ciphertext holds no trace of the marker.
        assert!(!dir.join(MEMORY_FILE).exists());
        let enc = fs::read(dir.join(MEMORY_ENC_FILE)).unwrap();
        assert_eq!(enc.len() as u64, size);
        assert!(!contains(&enc, MARKER));
        assert_eq!(
            fs::metadata(dir.join(MEMORY_ENC_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![MEMORY_ENC_FILE.to_string()]);

        // The right key round-trips; a wrong master key or another run's key fails.
        let out = dir.join("round-trip");
        assert_eq!(
            decrypt_snapshot_file(
                &master,
                "run-1",
                FileRole::Memory,
                &dir.join(MEMORY_ENC_FILE),
                &out
            )
            .unwrap(),
            plain.len() as u64
        );
        assert_eq!(fs::read(&out).unwrap(), plain);
        fs::remove_file(&out).unwrap();
        for (key, run) in [([8u8; 32], "run-1"), (master, "run-2")] {
            assert!(decrypt_snapshot_file(
                &key,
                run,
                FileRole::Memory,
                &dir.join(MEMORY_ENC_FILE),
                &out
            )
            .is_err());
            assert!(!out.exists(), "a failed decrypt leaves no output");
        }

        // A changed byte and a truncated file fail too.
        let mut tampered = enc.clone();
        tampered[enc.len() / 2] ^= 1;
        fs::write(dir.join("tampered"), &tampered).unwrap();
        assert!(decrypt_snapshot_file(
            &master,
            "run-1",
            FileRole::Memory,
            &dir.join("tampered"),
            &out
        )
        .is_err());
        let first_chunk_end = HEADER_BYTES + CHUNK_HEADER_BYTES + CHUNK_BYTES + TAG_BYTES;
        fs::write(dir.join("short"), &enc[..first_chunk_end]).unwrap();
        assert!(decrypt_snapshot_file(
            &master,
            "run-1",
            FileRole::Memory,
            &dir.join("short"),
            &out
        )
        .is_err());
    }

    #[test]
    fn a_sealed_file_only_opens_under_its_role_and_run() {
        let root = tempfile::tempdir().unwrap();
        let master = [3u8; 32];
        let dir = root.path().join("d");
        fs::create_dir(&dir).unwrap();
        for role in FileRole::ALL {
            fs::write(dir.join(role.plain_name()), MARKER).unwrap();
        }
        let size = seal_snapshot(&master, "run-a", &dir, false).unwrap();
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![DISK_ENC_FILE, MEMORY_ENC_FILE, STATE_ENC_FILE],
            "only the sealed files remain"
        );
        assert_eq!(
            size,
            FileRole::ALL
                .iter()
                .map(|r| fs::metadata(dir.join(r.sealed_name())).unwrap().len())
                .sum::<u64>()
        );
        let out = dir.join("out");
        for role in FileRole::ALL {
            let enc = dir.join(role.sealed_name());
            decrypt_snapshot_file(&master, "run-a", role, &enc, &out).unwrap();
            assert_eq!(fs::read(&out).unwrap(), MARKER);
            fs::remove_file(&out).unwrap();
            // Another role's name for the same bytes, and another run, both fail.
            for other in FileRole::ALL.into_iter().filter(|o| *o != role) {
                assert!(decrypt_snapshot_file(&master, "run-a", other, &enc, &out).is_err());
            }
            assert!(decrypt_snapshot_file(&master, "run-b", role, &enc, &out).is_err());
            assert!(!out.exists());
        }
    }

    #[test]
    fn a_failed_seal_leaves_nothing_readable() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("d");
        fs::create_dir(&dir).unwrap();
        // The state file is missing: the memory is sealed first, then the seal fails.
        fs::write(dir.join(MEMORY_FILE), MARKER).unwrap();
        fs::write(dir.join(DISK_FILE), MARKER).unwrap();
        assert!(seal_snapshot(&[3u8; 32], "run", &dir, false).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn empty_and_exact_chunk_files_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let master = [3u8; 32];
        for len in [0usize, 1, CHUNK_BYTES, 2 * CHUNK_BYTES] {
            let dir = root.path().join(format!("d{len}"));
            fs::create_dir(&dir).unwrap();
            let plain = vec![0xA5u8; len];
            fs::write(dir.join(MEMORY_FILE), &plain).unwrap();
            encrypt_snapshot_file(&master, "run", FileRole::Memory, &dir).unwrap();
            let out = dir.join("out");
            decrypt_snapshot_file(
                &master,
                "run",
                FileRole::Memory,
                &dir.join(MEMORY_ENC_FILE),
                &out,
            )
            .unwrap();
            assert_eq!(fs::read(&out).unwrap(), plain, "length {len}");
        }
    }

    /// A file of `len` bytes with data only at the given `(offset, byte)` runs of 8 KiB; the rest
    /// is a hole (when the filesystem has them).
    fn sparse_file(path: &Path, len: u64, runs: &[(u64, u8)]) {
        let file = fs::File::create(path).unwrap();
        file.set_len(len).unwrap();
        for &(offset, byte) in runs {
            file.write_all_at(&vec![byte; 8192], offset).unwrap();
        }
    }

    /// A fake golden snapshot of `key` under `root`, its memory a file of `len` bytes of `byte`.
    fn fake_golden(
        root: &Path,
        key: &str,
        len: u64,
        byte: u8,
    ) -> crate::golden::GoldenSnapshotPaths {
        let paths = crate::golden::golden_paths_for_key(&crate::golden::golden_root(root), key);
        fs::create_dir_all(&paths.dir).unwrap();
        fs::write(&paths.vm_mem, vec![byte; len as usize]).unwrap();
        fs::write(&paths.vm_state, b"golden-state").unwrap();
        fs::write(&paths.companion_disk, b"golden-disk").unwrap();
        let meta = crate::golden::GoldenKeyMeta {
            key: key.to_string(),
            kernel_hash: String::new(),
            rootfs_hash: String::new(),
            vcpu_count: 2,
            mem_mib: 512,
            guest_cid: 3,
        };
        fs::write(&paths.key_json, serde_json::to_string(&meta).unwrap()).unwrap();
        paths
    }

    /// Parks a diff row of run `run` against `base` whose memory is a sparse file of `len` bytes
    /// holding only `runs`.
    fn park_diff(
        store: &SqliteWorkflowStore,
        root: &Path,
        master: &[u8; 32],
        run: &str,
        base: &str,
        len: u64,
        runs: &[(u64, u8)],
    ) {
        let dir = begin_write(store, root, &snapshot(run, 10_000), 100).unwrap();
        assert!(record_diff_base(store, run, base).unwrap());
        sparse_file(&dir.join(MEMORY_FILE), len, runs);
        fs::write(dir.join(STATE_FILE), b"diff-state").unwrap();
        fs::write(dir.join(DISK_FILE), b"diff-disk").unwrap();
        let bytes = seal_snapshot(master, run, &dir, true).unwrap();
        record_app_data(store, run, &HeldData::default()).unwrap();
        assert!(mark_suspended(store, run, bytes).unwrap());
    }

    fn checks() -> ResumeChecks<'static> {
        ResumeChecks {
            golden_key: "golden-1",
            workspace_head: "head-1",
            workspace_id: "ws-1",
            now: 200,
        }
    }

    /// A machine put to sleep holding `held` of a node's workspace.
    fn asleep(node: &crate::data_sets::test_node::Node, run: &str, held: &HeldData) {
        let (store, root) = (&node.store, node.root.path().join("drive9"));
        let dir = begin_write(store, &root, &snapshot(run, 10_000), 100).unwrap();
        for file in [MEMORY_FILE, STATE_FILE, DISK_FILE] {
            fs::write(dir.join(file), MARKER).unwrap();
        }
        let bytes = seal_snapshot(&[9; 32], run, &dir, false).unwrap();
        record_app_data(store, run, held).unwrap();
        assert!(mark_suspended(store, run, bytes).unwrap());
    }

    fn wake(
        node: &crate::data_sets::test_node::Node,
        run: &str,
    ) -> Result<Option<Prepared>, Refusal> {
        let checks = ResumeChecks {
            workspace_id: crate::data_sets::tests::SPACE,
            ..checks()
        };
        let out = node.root.path().join(format!("resume-{run}"));
        let root = node.root.path().join("drive9");
        prepare_resume(&node.store, &[9; 32], &root, run, checks, &out)
    }

    #[test]
    fn a_machine_with_older_data_is_not_woken() {
        let (node, page) = crate::data_sets::test_node::Node::with_bills(&[("a.txt", b"one")]);
        node.start("s-1", Some("run-1"));
        let held = node.held("s-1");
        for run in ["same", "older"] {
            asleep(&node, run, &held);
        }
        assert!(matches!(wake(&node, "same"), Ok(Some(_))));

        node.add_version(
            &page,
            &crate::data_sets::tests::files(&[("a.txt", b"pressed")]),
        );
        assert_eq!(wake(&node, "older").unwrap_err(), Refusal::AppDataMoved);

        // The same for an app that came after the machine slept, and for unreadable data.
        let held = {
            let mut held = held;
            held.sets[0].version = Some(2);
            held
        };
        for run in ["fits", "new-app", "damaged"] {
            asleep(&node, run, &held);
        }
        assert!(matches!(wake(&node, "fits"), Ok(Some(_))));
        node.publish("notes", Some("data"));
        node.move_all();
        assert_eq!(wake(&node, "new-app").unwrap_err(), Refusal::AppDataMoved);
        node.damage(&page);
        assert_eq!(wake(&node, "damaged").unwrap_err(), Refusal::AppDataMoved);
    }

    #[test]
    fn a_record_without_versions_is_not_woken() {
        let (node, _) = crate::data_sets::test_node::Node::with_bills(&[("a.txt", b"one")]);
        node.start("s-1", Some("run-1"));
        asleep(&node, "old", &node.held("s-1"));
        let conn = node.store.connection.lock().unwrap();
        conn.execute("UPDATE run_suspend SET app_data = NULL", [])
            .unwrap();
        drop(conn);
        assert_eq!(wake(&node, "old").unwrap_err(), Refusal::AppDataMoved);
    }

    /// SU-R29: a diff resume builds the memory as the golden file with the diff's data written at
    /// its offsets: golden bytes where the diff has holes, diff bytes where it has data.
    #[test]
    fn a_diff_resume_builds_memory_as_golden_plus_diff() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let master = [9u8; 32];
        let len = 8 * CHUNK_BYTES as u64;
        let golden = fake_golden(root.path(), "gk", len, 0x11);
        let identity = crate::golden::memory_identity(&golden).unwrap();
        let runs = [(0u64, 0xA1u8), (3 * CHUNK_BYTES as u64 + 4096, 0xB2)];
        park_diff(
            &store,
            root.path(),
            &master,
            "run-d",
            &diff_base_text("gk", &identity),
            len,
            &runs,
        );
        let resume = root.path().join("resume");
        let prepared = prepare_resume(&store, &master, root.path(), "run-d", checks(), &resume)
            .unwrap()
            .expect("prepared");

        let mut want = vec![0x11u8; len as usize];
        for &(offset, byte) in &runs {
            want[offset as usize..offset as usize + 8192].fill(byte);
        }
        assert_eq!(fs::read(&prepared.memory).unwrap(), want);
        assert_eq!(fs::read(&prepared.state).unwrap(), b"diff-state");
        assert_eq!(fs::read(&prepared.disk).unwrap(), b"diff-disk");
        assert_eq!(
            fs::metadata(&prepared.memory).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // The golden file itself is untouched.
        assert_eq!(
            fs::read(&golden.vm_mem).unwrap(),
            vec![0x11u8; len as usize]
        );
    }

    /// SU-R28: a diff memory file on a filesystem whose seeks report no holes (here: its clean
    /// pages are written out as zeros, so there are none). Sealed whole, its zeros land on the
    /// golden copy at resume and AES-GCM accepts them; so a diff is refused instead, and nothing
    /// of it is left.
    #[test]
    fn a_diff_with_no_reported_holes_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let master = [9u8; 32];
        let len = 4 * CHUNK_BYTES as u64;
        let golden = fake_golden(root.path(), "gk", len, 0x11);
        let identity = crate::golden::memory_identity(&golden).unwrap();
        let page = (CHUNK_BYTES as u64, 0xA1u8);
        let no_holes = |path: &Path| {
            let mut bytes = vec![0u8; len as usize];
            bytes[page.0 as usize..page.0 as usize + 8192].fill(page.1);
            fs::write(path, bytes).unwrap();
        };

        // The hazard: sealed whole, every byte outside the data page comes back as zero.
        let dir = begin_write(&store, root.path(), &snapshot("run-whole", 10_000), 100).unwrap();
        assert!(record_diff_base(&store, "run-whole", &diff_base_text("gk", &identity)).unwrap());
        no_holes(&dir.join(MEMORY_FILE));
        fs::write(dir.join(STATE_FILE), b"s").unwrap();
        fs::write(dir.join(DISK_FILE), b"d").unwrap();
        let bytes = seal_snapshot(&master, "run-whole", &dir, false).unwrap();
        record_app_data(&store, "run-whole", &HeldData::default()).unwrap();
        assert!(mark_suspended(&store, "run-whole", bytes).unwrap());
        let resume = root.path().join("resume-whole");
        let prepared = prepare_resume(&store, &master, root.path(), "run-whole", checks(), &resume)
            .unwrap()
            .expect("prepared");
        let memory = fs::read(&prepared.memory).unwrap();
        assert_eq!(memory[0], 0, "golden byte overwritten by a clean page");
        assert_eq!(memory[len as usize - 1], 0);

        // The policy: a diff whose holes are not reported is not sealed, and no file is left.
        let dir = begin_write(&store, root.path(), &snapshot("run-diff", 10_000), 100).unwrap();
        assert!(record_diff_base(&store, "run-diff", &diff_base_text("gk", &identity)).unwrap());
        no_holes(&dir.join(MEMORY_FILE));
        fs::write(dir.join(STATE_FILE), b"s").unwrap();
        fs::write(dir.join(DISK_FILE), b"d").unwrap();
        assert!(seal_snapshot(&master, "run-diff", &dir, true).is_err());
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            0,
            "nothing of the diff is left"
        );

        // A sparse diff (the holes reported) still seals only its data.
        let file = root.path().join("sparse");
        sparse_file(&file, len, &[page]);
        let opened = fs::File::open(&file).unwrap();
        assert_eq!(
            diff_regions(&opened, len).unwrap(),
            vec![(page.0, 8192)],
            "this test needs a filesystem with SEEK_HOLE"
        );
        let full = root.path().join("full");
        no_holes(&full);
        assert!(diff_regions(&fs::File::open(&full).unwrap(), len).is_err());
    }

    /// SU-R29: a missing golden snapshot, or another bake of the same key, is "the golden base is
    /// gone" and the row stays as it was; a diff of another length fails and leaves no file.
    #[test]
    fn a_diff_resume_refuses_without_its_golden_base() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let master = [9u8; 32];
        let len = 2 * CHUNK_BYTES as u64;
        let golden = fake_golden(root.path(), "gk", len, 0x11);
        let identity = crate::golden::memory_identity(&golden).unwrap();
        park_diff(
            &store,
            root.path(),
            &master,
            "run-d",
            &diff_base_text("gk", &identity),
            len,
            &[(0, 0xA1)],
        );
        let resume = root.path().join("resume");
        let try_resume =
            || prepare_resume(&store, &master, root.path(), "run-d", checks(), &resume);

        // Re-baked: the same key, a memory file of another length (and time).
        fs::write(&golden.vm_mem, vec![0x22u8; len as usize + 4096]).unwrap();
        assert_eq!(try_resume().unwrap_err(), Refusal::GoldenBaseGone);
        // Evicted.
        fs::remove_dir_all(&golden.dir).unwrap();
        let why = try_resume().unwrap_err();
        assert_eq!(why, Refusal::GoldenBaseGone);
        assert_eq!(why.to_string(), "the golden base is gone");
        assert!(!resume.join(MEMORY_FILE).exists());
        assert_eq!(
            get(&store, "run-d").unwrap().unwrap().state,
            State::Suspended
        );

        // A base recorded without an identity cannot be told from another bake.
        let golden = fake_golden(root.path(), "gk", len, 0x11);
        let _ = golden;
        let connection = lock(&store).unwrap();
        connection
            .execute(
                "UPDATE run_suspend SET diff_base = 'gk' WHERE run_id = 'run-d'",
                [],
            )
            .unwrap();
        drop(connection);
        assert_eq!(try_resume().unwrap_err(), Refusal::GoldenBaseGone);
    }

    /// SU-R29: decrypting into an existing file keeps its other bytes, refuses a file of another
    /// length before writing, and removes the file on failure.
    #[test]
    fn decrypt_into_checks_the_length_and_removes_the_file_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let master = [5u8; 32];
        let dir = root.path().join("d");
        fs::create_dir(&dir).unwrap();
        let len = 4 * CHUNK_BYTES as u64;
        sparse_file(&dir.join(MEMORY_FILE), len, &[(4096, 0xC3)]);
        encrypt_snapshot_file(&master, "run", FileRole::Memory, &dir).unwrap();
        let enc = dir.join(MEMORY_ENC_FILE);

        let out = dir.join("out");
        fs::write(&out, vec![0x77u8; len as usize]).unwrap();
        decrypt_snapshot_file_into(&master, "run", FileRole::Memory, &enc, &out).unwrap();
        let built = fs::read(&out).unwrap();
        assert_eq!(built.len() as u64, len);
        assert!(built[4096..4096 + 8192].iter().all(|&b| b == 0xC3));
        assert!(built[..4096].iter().all(|&b| b == 0x77));
        assert!(built[4096 + 8192..].iter().all(|&b| b == 0x77));

        fs::write(&out, vec![0x77u8; len as usize - 1]).unwrap();
        assert!(decrypt_snapshot_file_into(&master, "run", FileRole::Memory, &enc, &out).is_err());
        assert!(!out.exists(), "the built file is removed");
    }

    /// SU-R28: a sparse file seals only its data regions and decrypts to the same length, the same
    /// bytes, and holes where it had them.
    #[test]
    fn sealing_keeps_holes() {
        use std::os::unix::fs::MetadataExt;
        let root = tempfile::tempdir().unwrap();
        let master = [5u8; 32];
        let dir = root.path().join("d");
        fs::create_dir(&dir).unwrap();
        let len = 64 * CHUNK_BYTES as u64;
        let plain = dir.join(MEMORY_FILE);
        sparse_file(
            &plain,
            len,
            &[
                (0, 0xA1),
                (7 * CHUNK_BYTES as u64 + 4096, 0xB2),
                (len - 8192, 0xC3),
            ],
        );
        let original = fs::read(&plain).unwrap();
        let source_is_sparse = fs::metadata(&plain).unwrap().blocks() * 512 < len / 4;

        let sealed_len = encrypt_snapshot_file(&master, "run", FileRole::Memory, &dir).unwrap();
        // Three small regions: nowhere near the 64 MiB of the file.
        if source_is_sparse {
            assert!(
                sealed_len < 4 * 1024 * 1024,
                "only the data regions are sealed: {sealed_len} bytes"
            );
        }
        let enc = dir.join(MEMORY_ENC_FILE);
        assert_eq!(fs::metadata(&enc).unwrap().len(), sealed_len);

        let out = dir.join("out");
        let data = decrypt_snapshot_file(&master, "run", FileRole::Memory, &enc, &out).unwrap();
        assert_eq!(
            fs::metadata(&out).unwrap().len(),
            len,
            "the recorded length"
        );
        assert_eq!(
            fs::read(&out).unwrap(),
            original,
            "the same bytes, zeros in the holes"
        );
        if source_is_sparse {
            assert!(data < len / 4, "{data} bytes of data written");
            assert!(
                fs::metadata(&out).unwrap().blocks() * 512 < len / 4,
                "the holes stayed holes"
            );
        }

        // An empty file and an all-hole file round-trip as well.
        for (name, len) in [("empty", 0u64), ("hole", 3 * CHUNK_BYTES as u64)] {
            let d = root.path().join(name);
            fs::create_dir(&d).unwrap();
            sparse_file(&d.join(MEMORY_FILE), len, &[]);
            encrypt_snapshot_file(&master, "run", FileRole::Memory, &d).unwrap();
            let o = d.join("out");
            decrypt_snapshot_file(
                &master,
                "run",
                FileRole::Memory,
                &d.join(MEMORY_ENC_FILE),
                &o,
            )
            .unwrap();
            assert_eq!(fs::read(&o).unwrap(), vec![0u8; len as usize], "{name}");
        }
    }

    /// The regions of a file with no `SEEK_DATA` support (here a file without holes) are one.
    #[test]
    fn a_dense_file_is_one_data_region() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("f");
        fs::write(&path, vec![1u8; 3 * CHUNK_BYTES + 5]).unwrap();
        let file = fs::File::open(&path).unwrap();
        let len = file.metadata().unwrap().len();
        let regions = data_regions(&file, len).unwrap();
        assert_eq!(regions, vec![(0, len)]);
        assert_eq!(chunk_plan(&regions).len(), 4);
        assert_eq!(chunk_plan(&[]), vec![(0, 0)]);
    }

    /// SU-R28: a chunk moved to another offset, a dropped chunk, reordered chunks and a file of
    /// the old format all fail to decrypt, and leave no output.
    #[test]
    fn a_moved_chunk_fails_to_decrypt() {
        let root = tempfile::tempdir().unwrap();
        let master = [5u8; 32];
        let dir = root.path().join("d");
        fs::create_dir(&dir).unwrap();
        let len = 8 * CHUNK_BYTES as u64;
        // Data only at the start of chunk-sized stretches 0 and 4, so two data chunks (or two
        // chunks of one region when the filesystem has no holes, which tests the same checks).
        let plain = dir.join(MEMORY_FILE);
        sparse_file(&plain, len, &[(0, 0xA1), (4 * CHUNK_BYTES as u64, 0xB2)]);
        encrypt_snapshot_file(&master, "run", FileRole::Memory, &dir).unwrap();
        let enc = fs::read(dir.join(MEMORY_ENC_FILE)).unwrap();
        let out = dir.join("out");
        let opens = |bytes: &[u8]| {
            let path = dir.join("candidate");
            fs::write(&path, bytes).unwrap();
            let result = decrypt_snapshot_file(&master, "run", FileRole::Memory, &path, &out);
            assert!(result.is_err() || out.exists());
            if result.is_err() {
                assert!(!out.exists(), "a failed decrypt leaves no output");
            }
            let _ = fs::remove_file(&out);
            result.is_ok()
        };
        assert!(opens(&enc), "the untouched file opens");

        // The chunk records: (start in the file, end).
        let mut records = Vec::new();
        let mut at = HEADER_BYTES;
        while at < enc.len() {
            let sealed = u32::from_be_bytes(enc[at + 8..at + 12].try_into().unwrap()) as usize;
            records.push((at, at + CHUNK_HEADER_BYTES + sealed));
            at += CHUNK_HEADER_BYTES + sealed;
        }
        assert!(records.len() >= 2, "{} chunks", records.len());

        // A chunk moved: its offset field names another place that still fits in the file.
        let mut moved = enc.clone();
        let (start, _) = records[0];
        let offset = u64::from_be_bytes(moved[start..start + 8].try_into().unwrap());
        moved[start..start + 8].copy_from_slice(&(offset + 4096).to_be_bytes());
        assert!(!opens(&moved), "a moved chunk");

        // The first chunk dropped.
        let mut dropped = enc[..HEADER_BYTES].to_vec();
        dropped.extend_from_slice(&enc[records[0].1..]);
        assert!(!opens(&dropped), "a dropped chunk");

        // The first two chunks swapped.
        let mut swapped = enc[..HEADER_BYTES].to_vec();
        swapped.extend_from_slice(&enc[records[1].0..records[1].1]);
        swapped.extend_from_slice(&enc[records[0].0..records[0].1]);
        swapped.extend_from_slice(&enc[records[1].1..]);
        assert!(!opens(&swapped), "reordered chunks");

        // The recorded length changed.
        let mut longer = enc.clone();
        let length_at = 8 + FILE_SALT_BYTES;
        longer[length_at..length_at + 8].copy_from_slice(&(len + 4096).to_be_bytes());
        assert!(!opens(&longer), "a changed file length");

        // A file of the previous format is refused.
        let mut old = enc.clone();
        for earlier in [b"VAMSUS2\0", b"VAMSUS3\0"] {
            old[..8].copy_from_slice(earlier);
            assert!(!opens(&old), "an old-version file");
        }
    }

    #[test]
    fn a_run_has_one_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        begin_write(&store, root.path(), &snapshot("run-1", 10), 1).unwrap();
        let second = begin_write(&store, root.path(), &snapshot("run-1", 99), 2);
        assert!(matches!(second, Err(OrchestratorError::Conflict(_))));
        let row = get(&store, "run-1").unwrap().unwrap();
        assert_eq!(row.state, State::Writing);
        assert_eq!(row.expires_at, 10);
        assert_eq!(row.created_at, 1);
        assert_eq!(row.golden_key, "golden-1");
        assert_eq!(row.workspace_head, "head-1");
        assert_eq!(row.vm_size, "2x1024");
        assert_eq!(fs::read_dir(suspend_root(root.path())).unwrap().count(), 1);

        assert!(mark_suspended(&store, "run-1", 4096).unwrap());
        assert!(!mark_suspended(&store, "run-1", 1).unwrap());
        assert_eq!(get(&store, "run-1").unwrap().unwrap().bytes, 4096);
        assert!(mark_resuming(&store, "run-1").unwrap());
        assert!(!mark_resuming(&store, "run-1").unwrap());

        // The table itself refuses a state outside the three.
        let connection = store.connection.lock().unwrap();
        let bad = connection.execute(
            "INSERT INTO run_suspend VALUES ('x','DONE','g','h','v','d',0,0,0)",
            [],
        );
        assert!(bad.is_err());
    }

    #[test]
    fn delete_removes_the_row_and_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let dir = begin_write(&store, root.path(), &snapshot("run-1", 10), 1).unwrap();
        fs::write(dir.join(MEMORY_ENC_FILE), b"x").unwrap();
        delete(&store, root.path(), "run-1").unwrap();
        assert!(!dir.exists());
        assert!(get(&store, "run-1").unwrap().is_none());
        delete(&store, root.path(), "run-1").unwrap();
    }

    #[test]
    fn settings_read_the_environment() {
        let none = Settings::from_lookup(|_| None);
        assert_eq!(none, Settings::default());
        assert!(!none.enabled);
        assert_eq!(none.ttl_secs, 86_400);
        assert_eq!(none.max_bytes, 20 * 1024 * 1024 * 1024);
        let set = Settings::from_lookup(|name| match name {
            ENV_ENABLED => Some("1".into()),
            ENV_TTL => Some("60".into()),
            ENV_MAX_BYTES => Some("1000".into()),
            _ => None,
        });
        assert!(set.enabled);
        assert_eq!((set.ttl_secs, set.max_bytes), (60, 1000));
        // SU-R17: the between-runs switch is its own, off by default, and counts only with the first.
        assert!(!set.between_runs && !set.between_runs_on());
        let both = Settings::from_lookup(|name| match name {
            ENV_ENABLED | ENV_BETWEEN_RUNS => Some("on".into()),
            _ => None,
        });
        assert!(both.between_runs_on());
        let only_between =
            Settings::from_lookup(|name| (name == ENV_BETWEEN_RUNS).then(|| "1".into()));
        assert!(only_between.between_runs && !only_between.between_runs_on());
        let bad = Settings::from_lookup(|_| Some("junk".into()));
        assert!(!bad.enabled);
        assert_eq!(bad.ttl_secs, 86_400);
    }

    #[test]
    fn expired_snapshots_are_swept() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let settings = Settings::from_lookup(|name| (name == ENV_TTL).then(|| "100".into()));

        // TTL alone, and the reservation clamp when the reservation ends first.
        assert_eq!(settings.expires_at(1000, None), 1100);
        assert_eq!(settings.expires_at(1000, Some(5000)), 1100);
        assert_eq!(settings.expires_at(1000, Some(1050)), 1050);

        let old = begin_write(
            &store,
            root.path(),
            &snapshot("old", settings.expires_at(1000, None)),
            1000,
        )
        .unwrap();
        let clamped = begin_write(
            &store,
            root.path(),
            &snapshot("clamped", settings.expires_at(1000, Some(1050))),
            1000,
        )
        .unwrap();
        let fresh = begin_write(&store, root.path(), &snapshot("fresh", 5000), 1000).unwrap();
        for dir in [&old, &clamped, &fresh] {
            fs::write(dir.join(MEMORY_ENC_FILE), b"x").unwrap();
        }
        for run in ["old", "clamped", "fresh"] {
            record_app_data(&store, run, &HeldData::default()).unwrap();
            mark_suspended(&store, run, 1).unwrap();
        }

        assert_eq!(sweep(&store, root.path(), 1049).unwrap(), 0);
        assert!(clamped.exists());
        assert_eq!(sweep(&store, root.path(), 1050).unwrap(), 1);
        assert!(!clamped.exists() && get(&store, "clamped").unwrap().is_none());
        assert_eq!(sweep(&store, root.path(), 1100).unwrap(), 1);
        assert!(!old.exists() && get(&store, "old").unwrap().is_none());
        assert!(fresh.exists() && get(&store, "fresh").unwrap().is_some());

        // A folder with no row goes in the same sweep.
        let orphan = suspend_root(root.path()).join("orphan");
        fs::create_dir(&orphan).unwrap();
        assert_eq!(sweep(&store, root.path(), 1101).unwrap(), 1);
        assert!(!orphan.exists() && fresh.exists());
    }

    #[test]
    fn startup_cleans_half_written_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let writing = begin_write(&store, root.path(), &snapshot("writing", 9999), 1).unwrap();
        fs::write(writing.join(MEMORY_FILE), MARKER).unwrap();
        let resuming = begin_write(&store, root.path(), &snapshot("resuming", 9999), 1).unwrap();
        fs::write(resuming.join(MEMORY_ENC_FILE), b"x").unwrap();
        let kept = begin_write(&store, root.path(), &snapshot("kept", 9999), 1).unwrap();
        fs::write(kept.join(MEMORY_ENC_FILE), b"x").unwrap();
        record_app_data(&store, "resuming", &HeldData::default()).unwrap();
        mark_suspended(&store, "resuming", 1).unwrap();
        mark_resuming(&store, "resuming").unwrap();
        record_app_data(&store, "kept", &HeldData::default()).unwrap();
        mark_suspended(&store, "kept", 1).unwrap();
        let orphan = suspend_root(root.path()).join("orphan");
        fs::create_dir(&orphan).unwrap();
        fs::write(orphan.join(MEMORY_FILE), MARKER).unwrap();

        assert_eq!(startup_cleanup(&store, root.path()).unwrap(), 3);
        assert!(!writing.exists() && get(&store, "writing").unwrap().is_none());
        assert!(!resuming.exists() && get(&store, "resuming").unwrap().is_none());
        assert!(!orphan.exists());
        assert!(kept.join(MEMORY_ENC_FILE).exists());
        assert_eq!(
            get(&store, "kept").unwrap().unwrap().state,
            State::Suspended
        );
        // Nothing to do on a second start.
        assert_eq!(startup_cleanup(&store, root.path()).unwrap(), 0);
    }

    /// A vamd on the in-memory fallback store (its database did not open) deletes no snapshot
    /// folder for having no row in that empty store, at start or in its sweeps; decrypted
    /// leftovers still go, and the snapshots its own rows name still expire.
    #[test]
    fn a_degraded_store_deletes_no_snapshot_folder_as_an_orphan() {
        let root = tempfile::tempdir().unwrap();
        // A real snapshot, whose row is in the database that did not open.
        let real = suspend_root(root.path()).join("real");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join(MEMORY_ENC_FILE), b"x").unwrap();
        let leftover = root.path().join("sessions/s1").join(RESUME_MEMORY_DIR);
        fs::create_dir_all(&leftover).unwrap();
        fs::write(leftover.join(MEMORY_FILE), MARKER).unwrap();

        let empty = store();
        assert_eq!(startup_cleanup_degraded(root.path()), 1);
        assert!(!leftover.exists(), "decrypted leftovers go");
        assert!(real.join(MEMORY_ENC_FILE).exists(), "the snapshot stays");

        let own = begin_write(&empty, root.path(), &snapshot("own", 100), 1).unwrap();
        record_app_data(&empty, "own", &HeldData::default()).unwrap();
        mark_suspended(&empty, "own", 1).unwrap();
        assert_eq!(sweep_degraded(&empty, root.path(), 101).unwrap(), 1);
        assert!(!own.exists(), "its own expired snapshot goes");
        assert!(real.join(MEMORY_ENC_FILE).exists(), "the snapshot stays");
        // The healthy sweep would have taken it.
        assert_eq!(sweep(&empty, root.path(), 101).unwrap(), 1);
        assert!(!real.exists());
    }

    #[test]
    fn suspending_one_run_twice_uses_two_keys() {
        let dir = tempfile::tempdir().unwrap();
        let master = [7u8; 32];
        let mut sealed = Vec::new();
        for _ in 0..2 {
            fs::write(dir.path().join(MEMORY_FILE), MARKER).unwrap();
            encrypt_snapshot_file(&master, "run-twice", FileRole::Memory, dir.path()).unwrap();
            sealed.push(fs::read(dir.path().join(MEMORY_ENC_FILE)).unwrap());
        }
        assert_ne!(
            sealed[0], sealed[1],
            "same run, same plaintext: ciphertexts must differ"
        );
        let out = dir.path().join("plain.out");
        decrypt_snapshot_file(
            &master,
            "run-twice",
            FileRole::Memory,
            &dir.path().join(MEMORY_ENC_FILE),
            &out,
        )
        .unwrap();
        assert_eq!(fs::read(&out).unwrap(), MARKER);
    }

    // ---- wave 4: drops (SU-R10, R11) ----

    fn run(store: &SqliteWorkflowStore, id: &str) {
        sql(
            store,
            &format!(
                "INSERT INTO runs (run_id, state, revision, owner_user_id, created_at)
                 VALUES ('{id}', 'RUNNING', 0, 'local', 0)"
            ),
        );
    }

    fn sql(store: &SqliteWorkflowStore, statement: &str) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(statement, [])
            .unwrap();
    }

    /// A kept snapshot for `run_id` under `root`; returns its folder.
    fn kept(store: &SqliteWorkflowStore, root: &Path, run_id: &str) -> PathBuf {
        let dir = begin_write(store, root, &snapshot(run_id, 9999), 1).unwrap();
        fs::write(dir.join(MEMORY_ENC_FILE), b"x").unwrap();
        fs::write(dir.join(DISK_FILE), b"d").unwrap();
        record_app_data(store, run_id, &HeldData::default()).unwrap();
        mark_suspended(store, run_id, 2).unwrap();
        dir
    }

    #[test]
    fn run_end_and_space_erase_drop_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let ids = [
            "run-stop",
            "run-fail",
            "run-direct",
            "run-in",
            "run-out",
            "run-live",
        ];
        for id in ids {
            run(&store, id);
        }
        let dirs: Vec<PathBuf> = ids.iter().map(|id| kept(&store, root.path(), id)).collect();
        let gone = |id: &str| get(&store, id).unwrap().is_none();
        sql(&store, "UPDATE runs SET state = 'PAUSED'");

        // A run that ends drops its snapshot in the transaction that records the end: through
        // `update_run_state` (a stop, an expiry) and through the result of a run.
        store.update_run_state("run-stop", "CANCELLED").unwrap();
        assert!(gone("run-stop") && !dirs[0].exists());
        store
            .complete_run_with_result("run-fail", "FAILED", "{}")
            .unwrap();
        assert!(gone("run-fail") && !dirs[1].exists());
        // A state in between is no end.
        store.update_run_state("run-live", "RUNNING").unwrap();
        assert!(!gone("run-live") && dirs[5].exists());

        // An end written by a path that bypasses both is caught by the sweep.
        sql(
            &store,
            "UPDATE runs SET state = 'TIMED_OUT' WHERE run_id = 'run-direct'",
        );
        assert!(!gone("run-direct"));
        assert_eq!(sweep(&store, root.path(), 10).unwrap(), 1);
        assert!(gone("run-direct") && !dirs[2].exists());

        // A Space erase drops the snapshots of the Space's runs and no other.
        sql(
            &store,
            "UPDATE runs SET space_id = 'sp_1' WHERE run_id = 'run-in'",
        );
        sql(
            &store,
            "UPDATE runs SET space_id = 'sp_2' WHERE run_id IN ('run-out', 'run-live')",
        );
        {
            let conn = store.connection.lock().unwrap();
            crate::app_retention::erase_space_rows(&conn, "sp_1").unwrap();
        }
        assert!(gone("run-in") && !dirs[3].exists());
        assert!(!gone("run-out") && dirs[4].exists());
        assert!(!gone("run-live") && dirs[5].exists());
        // The folder of every run that is left is still the only thing under `suspend/`.
        assert_eq!(fs::read_dir(suspend_root(root.path())).unwrap().count(), 2);
    }

    #[test]
    fn a_row_pointing_outside_suspend_never_deletes_that_folder() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        run(&store, "run-bad");
        kept(&store, root.path(), "run-bad");
        let precious = root.path().join("precious");
        fs::create_dir(&precious).unwrap();
        sql(
            &store,
            &format!(
                "UPDATE run_suspend SET dir = '{}' WHERE run_id = 'run-bad'",
                precious.display()
            ),
        );
        store.update_run_state("run-bad", "FAILED").unwrap();
        assert!(get(&store, "run-bad").unwrap().is_none());
        assert!(precious.exists());
    }

    /// A `remember` call of `person` is answered with `answer`: how many snapshots went.
    fn forget_answered(store: &SqliteWorkflowStore, person: &str, answer: &str) -> i64 {
        let kept = || -> i64 {
            let connection = lock(store).unwrap();
            connection
                .query_row("SELECT COUNT(*) FROM run_suspend", [], |row| row.get(0))
                .unwrap()
        };
        let before = kept();
        let args = prost_types::Struct::default();
        crate::suggested_memories::removal_starts(store, person, &args).answered(answer);
        before - kept()
    }

    #[test]
    fn forget_drops_the_persons_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        let ids = ["run-a1", "run-a2", "run-b1"];
        // The two people need no user rows for what this proves.
        sql(&store, "PRAGMA foreign_keys = OFF");
        for id in ids {
            run(&store, id);
        }
        sql(
            &store,
            "UPDATE runs SET owner_user_id = 'alice' WHERE run_id IN ('run-a1', 'run-a2')",
        );
        sql(
            &store,
            "UPDATE runs SET owner_user_id = 'bob' WHERE run_id = 'run-b1'",
        );
        let dirs: Vec<PathBuf> = ids.iter().map(|id| kept(&store, root.path(), id)).collect();

        // A save is not a forget: nothing goes.
        let saved = "Remembered f_01ARZ3NDEKTSV4RRFFQ69G5FAV (personal)";
        assert_eq!(forget_answered(&store, "alice", saved), 0);
        // A refused forget is not an answered one.
        assert_eq!(
            forget_answered(&store, "alice", "memory_not_found: no such fact"),
            0
        );
        assert!(dirs.iter().all(|d| d.exists()));

        // The broker answers a forget for alice: every snapshot of her runs goes, bob's stays.
        let forgot = "{\"text\":\"Forgot f_01ARZ3NDEKTSV4RRFFQ69G5FAV (personal)\"}";
        assert_eq!(forget_answered(&store, "alice", forgot), 2);
        assert!(get(&store, "run-a1").unwrap().is_none() && !dirs[0].exists());
        assert!(get(&store, "run-a2").unwrap().is_none() && !dirs[1].exists());
        assert!(get(&store, "run-b1").unwrap().is_some() && dirs[2].exists());
        assert_eq!(drop_for_person(&store, "alice").unwrap(), 0);
    }

    /// A store with one waiting run of alice and one of bob, each with its snapshot.
    pub(crate) fn waiting_runs(root: &Path) -> (SqliteWorkflowStore, Vec<PathBuf>) {
        let store = store();
        sql(&store, "PRAGMA foreign_keys = OFF");
        let mut dirs = Vec::new();
        for (id, owner) in [("run-a", "alice"), ("run-b", "bob")] {
            run(&store, id);
            sql(
                &store,
                &format!("UPDATE runs SET owner_user_id = '{owner}' WHERE run_id = '{id}'"),
            );
            dirs.push(kept(&store, root, id));
        }
        (store, dirs)
    }

    #[test]
    fn a_route_that_removes_drops_the_persons_snapshots() {
        use crate::suggested_memories::{
            finish_removals, minute_ends, route_removal_starts, RouteCall, RouteRemoval, Unfinished,
        };
        const ID: &str = "f_01ARZ3NDEKTSV4RRFFQ69G5FAV";
        const NEW: &str = "f_01ARZ3NDEKTSV4RRFFQ69G5FAW";
        fn change(new_text: bool, new_scope: bool) -> RouteCall<'static> {
            RouteCall::Change {
                id: ID,
                new_text: new_text.then_some("Something new"),
                new_scope,
            }
        }
        type End = fn(RouteRemoval<'_>);
        fn answered(removal: RouteRemoval<'_>, words: Option<&str>) {
            assert_eq!(removal.answered(words), Ok(()));
        }
        let lost: End = |r| drop(r);
        let unfinished: End = |r| r.failed("memory_unavailable: the memory store failed");
        let not_found: End = |r| r.failed("memory_not_found: no such fact");
        let not_sent: End = |r| r.nothing_went();
        let cases: [(RouteCall<'static>, End, bool); 13] = [
            (
                RouteCall::Delete { id: ID },
                |r| answered(r, Some("Forgot f_01ARZ3NDEKTSV4RRFFQ69G5FAV (personal)")),
                true,
            ),
            (RouteCall::Delete { id: ID }, lost, true),
            (RouteCall::Delete { id: ID }, unfinished, true),
            (RouteCall::Delete { id: ID }, not_found, false),
            (RouteCall::Delete { id: ID }, not_sent, false),
            (RouteCall::DeleteList, |r| answered(r, None), true),
            (RouteCall::DeleteList, lost, true),
            (RouteCall::DeleteList, not_sent, false),
            (change(true, false), lost, true),
            (
                change(false, true),
                |r| {
                    let words = format!("Remembered {NEW} (about_you), replaced {ID} (personal)");
                    answered(r, Some(&words));
                },
                true,
            ),
            // The words were saved already and nothing went.
            (
                change(true, false),
                |r| {
                    answered(
                        r,
                        Some(&format!("Remembered {ID} (personal, already saved)")),
                    )
                },
                false,
            ),
            // A change of the pin alone, answered or lost.
            (
                change(false, false),
                |r| answered(r, Some(&format!("Pinned {ID} (personal)"))),
                false,
            ),
            (change(false, false), lost, false),
        ];
        for (at, (call, end, dropped)) in cases.into_iter().enumerate() {
            let root = tempfile::tempdir().unwrap();
            let (store, dirs) = waiting_runs(root.path());
            let removal = route_removal_starts(&store, "alice", call).unwrap();
            assert!(dirs.iter().all(|d| d.exists()), "{at}: not at the start");
            end(removal);
            assert_eq!(dirs[0].exists(), !dropped, "{at}");
            assert_eq!(get(&store, "run-a").unwrap().is_none(), dropped, "{at}");
            assert!(
                dirs[1].exists() && get(&store, "run-b").unwrap().is_some(),
                "{at}"
            );
        }

        // vamd dies between the send and the answer, of a route or of a run: the start drops them.
        type Cut = fn(&SqliteWorkflowStore);
        let cuts: [Cut; 3] = [
            |s| {
                let call = RouteCall::Delete { id: ID };
                std::mem::forget(route_removal_starts(s, "alice", call).unwrap())
            },
            |s| std::mem::forget(route_removal_starts(s, "alice", RouteCall::DeleteList).unwrap()),
            |s| {
                let kind = Some(prost_types::value::Kind::StringValue(ID.into()));
                let args = prost_types::Struct {
                    fields: [("forget".to_string(), prost_types::Value { kind })].into(),
                };
                std::mem::forget(crate::suggested_memories::removal_starts(s, "alice", &args));
            },
        ];
        for cut in cuts {
            let root = tempfile::tempdir().unwrap();
            let (store, dirs) = waiting_runs(root.path());
            cut(&store);
            assert!(dirs.iter().all(|d| d.exists()));
            assert_eq!(finish_removals(&store).unwrap(), 1);
            assert!(!dirs[0].exists() && dirs[1].exists());
            minute_ends(&store);
            assert_eq!(finish_removals(&store).unwrap(), 0);
        }

        // A machine that could not be dropped keeps the record, for the next start.
        let root = tempfile::tempdir().unwrap();
        let (store, _dirs) = waiting_runs(root.path());
        sql(
            &store,
            "CREATE TRIGGER stuck BEFORE DELETE ON run_suspend \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        );
        // The route is told, and the record stays for the next start.
        let again = || {
            let call = RouteCall::DeleteList;
            let removal = route_removal_starts(&store, "alice", call).unwrap();
            removal.answered(None)
        };
        assert_eq!(again(), Err(Unfinished::Machines));
        assert_eq!(finish_removals(&store).unwrap(), 0);
        assert!(get(&store, "run-a").unwrap().is_some());
        sql(&store, "DROP TRIGGER stuck");
        assert_eq!(finish_removals(&store).unwrap(), 1);
        assert!(get(&store, "run-a").unwrap().is_none());

        // Or the same request again finishes it.
        let root = tempfile::tempdir().unwrap();
        let (store, dirs) = waiting_runs(root.path());
        let words = "Forgot f_01ARZ3NDEKTSV4RRFFQ69G5FAV (personal)";
        let delete = || {
            let call = RouteCall::Delete { id: ID };
            let removal = route_removal_starts(&store, "alice", call).unwrap();
            removal.answered(Some(words))
        };
        sql(
            &store,
            "CREATE TRIGGER stuck BEFORE DELETE ON run_suspend \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        );
        assert_eq!(delete(), Err(Unfinished::Machines));
        sql(&store, "DROP TRIGGER stuck");
        assert_eq!(delete(), Ok(()));
        assert!(!dirs[0].exists() && dirs[1].exists());
    }

    /// A chat's forget: a cancelled call drops the machines too, and while they can't be dropped
    /// the record stays for the next start.
    #[test]
    fn a_forget_keeps_its_record_until_the_snapshots_went() {
        use crate::suggested_memories::{finish_removals, removal_starts, Removal};
        const ID: &str = "f_01ARZ3NDEKTSV4RRFFQ69G5FAV";
        let kind = Some(prost_types::value::Kind::StringValue(ID.into()));
        let args = prost_types::Struct {
            fields: [("forget".to_string(), prost_types::Value { kind })].into(),
        };
        type End = fn(Removal<'_>);
        let cancelled: End = |r| drop(r);
        let answered: End = |r| r.answered("Forgot f_01ARZ3NDEKTSV4RRFFQ69G5FAV (personal)");
        for end in [cancelled, answered] {
            let root = tempfile::tempdir().unwrap();
            let (store, dirs) = waiting_runs(root.path());
            end(removal_starts(&store, "alice", &args));
            assert!(!dirs[0].exists() && dirs[1].exists());

            let root = tempfile::tempdir().unwrap();
            let (store, _dirs) = waiting_runs(root.path());
            sql(
                &store,
                "CREATE TRIGGER stuck BEFORE DELETE ON run_suspend \
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            );
            end(removal_starts(&store, "alice", &args));
            assert!(get(&store, "run-a").unwrap().is_some());
            sql(&store, "DROP TRIGGER stuck");
            assert_eq!(finish_removals(&store).unwrap(), 1);
            assert!(get(&store, "run-a").unwrap().is_none());
        }
    }

    #[test]
    fn a_replace_drops_the_persons_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let (store, dirs) = waiting_runs(root.path());
        let similar = "memory_similar: not saved yet\n- f_01ARZ3NDEKTSV4RRFFQ69G5FAV \"x\"";
        assert_eq!(forget_answered(&store, "alice", similar), 0);
        let replaced = "{\"result\":\"Remembered f_01ARZ3NDEKTSV4RRFFQ69G5FAW (space), \
             replaced f_01ARZ3NDEKTSV4RRFFQ69G5FAV (space)\"}";
        assert_eq!(forget_answered(&store, "alice", replaced), 1);
        assert!(!dirs[0].exists() && dirs[1].exists());
    }

    #[test]
    fn an_unfinished_forget_drops_the_persons_snapshots() {
        let text = |name: &str| {
            let kind = Some(prost_types::value::Kind::StringValue("f_1".into()));
            prost_types::Struct {
                fields: [(name.to_string(), prost_types::Value { kind })].into(),
            }
        };
        let unfinished = "memory_unavailable: try again";
        for (name, error, gone) in [
            ("forget", Some(unfinished), true),
            ("replaces", Some(unfinished), true),
            ("text", Some(unfinished), false),
            ("forget", Some("memory_not_found: no such fact"), false),
            ("forget", None, true),
            ("text", None, false),
        ] {
            let root = tempfile::tempdir().unwrap();
            let (store, dirs) = waiting_runs(root.path());
            let args = text(name);
            let removal = crate::suggested_memories::removal_starts(&store, "alice", &args);
            match error {
                Some(error) => removal.failed(error),
                None => removal.lost(),
            }
            assert_eq!(dirs[0].exists(), !gone, "{name} {error:?}");
            assert!(dirs[1].exists());
        }
    }

    /// A kept between-runs snapshot of `thread` in `workspace`, for `agent` and `person`.
    fn kept_for_thread(
        store: &SqliteWorkflowStore,
        root: &Path,
        run_id: &str,
        (workspace, thread): (&str, &str),
        (agent, person): (&str, &str),
        expires_at: i64,
    ) -> PathBuf {
        let dir = begin_write(
            store,
            root,
            &NewSnapshot {
                between_runs: Some(BetweenRuns {
                    thread_ref: thread,
                    agent_id: agent,
                    workspace_id: workspace,
                    person_id: person,
                }),
                ..snapshot(run_id, expires_at)
            },
            1,
        )
        .unwrap();
        fs::write(dir.join(MEMORY_ENC_FILE), b"xxxx").unwrap();
        fs::write(dir.join(DISK_FILE), b"d").unwrap();
        record_app_data(store, run_id, &HeldData::default()).unwrap();
        mark_suspended(store, run_id, 5).unwrap();
        dir
    }

    #[test]
    fn between_runs_snapshots_are_dropped() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        // The runs that wrote them are over and their rows are gone or kept: a between-runs
        // snapshot is found by its own columns, never through its run.
        let rows = [
            ("run-thread", ("sp_1", "t1"), ("agent-a", "alice")),
            ("run-agent", ("sp_2", "t1"), ("agent-x", "bob")),
            ("run-agent-other", ("sp_3", "t1"), ("agent-x", "carol")),
            ("run-space", ("sp_4", "t1"), ("agent-a", "dave")),
            ("run-forget", ("sp_5", "t1"), ("agent-a", "erin")),
            ("run-forget-other", ("sp_5", "t2"), ("agent-a", "frank")),
            ("run-old", ("sp_6", "t1"), ("agent-a", "gina")),
        ];
        let dirs: Vec<PathBuf> = rows
            .iter()
            .map(|(id, thread, who)| {
                let expires = if *id == "run-old" { 50 } else { 9999 };
                kept_for_thread(&store, root.path(), id, *thread, *who, expires)
            })
            .collect();
        let gone = |id: &str| get(&store, id).unwrap().is_none();
        let at = |id: &str| rows.iter().position(|r| r.0 == id).unwrap();

        // The thread is deleted: its snapshot goes and no other.
        {
            let conn = store.connection.lock().unwrap();
            assert_eq!(drop_between_runs_of_thread(&conn, "sp_1", "t1").unwrap(), 1);
            assert_eq!(drop_between_runs_of_thread(&conn, "sp_1", "t1").unwrap(), 0);
        }
        assert!(gone("run-thread") && !dirs[at("run-thread")].exists());
        assert!(!gone("run-agent") && dirs[at("run-agent")].exists());

        // The agent's access is revoked for bob: his snapshot goes, carol's stays.
        {
            let conn = store.connection.lock().unwrap();
            assert_eq!(
                drop_between_runs_of_agent(&conn, "agent-x", "bob").unwrap(),
                1
            );
        }
        assert!(gone("run-agent") && !dirs[at("run-agent")].exists());
        assert!(!gone("run-agent-other"));

        // The Space is erased (no run row names it): the snapshot of its thread goes.
        {
            let conn = store.connection.lock().unwrap();
            crate::app_retention::erase_space_rows(&conn, "sp_4").unwrap();
        }
        assert!(gone("run-space") && !dirs[at("run-space")].exists());
        assert!(!gone("run-forget"));

        // A memory forget is answered for erin: every between-runs snapshot of hers goes.
        sql(&store, "PRAGMA foreign_keys = OFF");
        let forgot = "{\"text\":\"Forgot f_01ARZ3NDEKTSV4RRFFQ69G5FAV (personal)\"}";
        assert_eq!(forget_answered(&store, "erin", forgot), 1);
        assert!(gone("run-forget") && !dirs[at("run-forget")].exists());
        assert!(!gone("run-forget-other") && dirs[at("run-forget-other")].exists());

        // Expiry deletes it like any snapshot, and a folder with no row goes with it.
        let orphan = suspend_root(root.path()).join("no-row");
        fs::create_dir_all(&orphan).unwrap();
        assert_eq!(sweep(&store, root.path(), 100).unwrap(), 2);
        assert!(gone("run-old") && !dirs[at("run-old")].exists() && !orphan.exists());

        // The node cap counts it: 4 bytes of memory and 1 of disk are 5 per snapshot kept.
        assert_eq!(total_bytes(&store).unwrap(), 10);
        let settings = Settings {
            max_bytes: 12,
            ..Settings::default()
        };
        let facts = |estimate_bytes| ParkFacts {
            process_mode: false,
            origin: "run",
            storage_profile: "default",
            background_work: false,
            node_bytes: total_bytes(&store).unwrap(),
            estimate_bytes,
        };
        assert!(check_eligible(&settings, &facts(2)).is_ok());
        assert!(matches!(
            check_eligible(&settings, &facts(3)),
            Err(Skip::NodeFull { used: 10, .. })
        ));

        // Start cleans a half-written one and leaves a kept one.
        let dir = begin_write(
            &store,
            root.path(),
            &NewSnapshot {
                between_runs: Some(BetweenRuns {
                    thread_ref: "t9",
                    agent_id: "agent-a",
                    workspace_id: "sp_9",
                    person_id: "hank",
                }),
                ..snapshot("run-half", 9999)
            },
            1,
        )
        .unwrap();
        assert_eq!(startup_cleanup(&store, root.path()).unwrap(), 1);
        assert!(gone("run-half") && !dir.exists());
        assert!(!gone("run-agent-other") && !gone("run-forget-other"));
    }

    #[test]
    fn a_follow_up_belongs_to_its_agent_and_workspace() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        kept_for_thread(
            &store,
            root.path(),
            "run-prev",
            ("sp_1", "main"),
            ("agent-a", "alice"),
            9999,
        );
        let row = between_runs_row(&store, "sp_1", "main").unwrap().unwrap();
        assert_eq!(check_follow_up(&row, "sp_1", "agent-a"), Ok(()));
        assert_eq!(
            check_follow_up(&row, "sp_1", "agent-b"),
            Err(Refusal::DifferentAgent)
        );
        assert_eq!(
            check_follow_up(&row, "sp_2", "agent-a"),
            Err(Refusal::DifferentWorkspace)
        );
        // Another thread of the Space, or another Space, has no row.
        assert!(between_runs_row(&store, "sp_1", "side").unwrap().is_none());
        assert!(between_runs_row(&store, "sp_2", "main").unwrap().is_none());
    }

    #[test]
    fn a_kept_machine_with_other_skills_is_not_used() {
        let store = store();
        store
            .create_session("s-prev", None, "vm", "ws", "storage-default")
            .unwrap();
        store
            .persist_run_spec_with_owner("run-prev", "{}", Some("s-prev"), "a", None, "", "")
            .unwrap();
        let mount = |session: &str, skill: &str| {
            let tool = crate::connection_egress::ToolEgressRow {
                tool: "find".into(),
                requires_connector: None,
                shapes: Vec::new(),
                effect_class: None,
            };
            store
                .record_tool_egress(session, std::slice::from_ref(&tool))
                .unwrap();
            let skills = [("notes".to_string(), skill.to_string())].into();
            store
                .record_tool_skills(session, &[("notes".to_string(), tool)], &skills)
                .unwrap();
        };
        store
            .create_session("s-same", None, "vm-2", "ws-2", "storage-default")
            .unwrap();
        mount("s-prev", "notes@1.0.0");
        mount("s-same", "notes@1.0.0");
        mount("s-new", "notes@2.0.0");
        let check = |session| check_kept_skills(&store, "run-prev", session);
        assert_eq!(check("s-same"), Ok(()));
        assert_eq!(check("s-new"), Err(Refusal::DifferentSkills));
        assert_eq!(check("s-none"), Err(Refusal::DifferentSkills));
        // One more skill, whose tool reaches no service.
        let more = crate::session::ToolCatalogEntry {
            tool_name: "sort".into(),
            command: "bun".into(),
            entrypoint: "sort.js".into(),
            digest: "d".into(),
            side_effect: 1,
            skill_name: "sorter".into(),
            approval_required: false,
            brings_outside_words: false,
        };
        store.record_tool_catalog("s-same", &[more]).unwrap();
        assert_eq!(check("s-same"), Err(Refusal::DifferentSkills));
        // Neither has a tool of a skill.
        assert_eq!(check_kept_skills(&store, "run-gone", "s-none"), Ok(()));
    }

    #[test]
    fn a_kept_machine_with_other_rules_for_apps_is_not_used() {
        let store = store();
        for (session, vm) in [("s-prev", "vm"), ("s-new", "vm-2")] {
            store
                .create_session(session, None, vm, vm, "storage-default")
                .unwrap();
        }
        store
            .persist_run_spec_with_owner("run-prev", "{}", Some("s-prev"), "a", None, "", "")
            .unwrap();
        let note = |session: &str, rules: &str| store.note_app_rules(session, rules).unwrap();
        let check = || check_kept_skills(&store, "run-prev", "s-new");
        // None on either side.
        assert_eq!(check(), Ok(()));
        for (kept, new, same) in [
            ("Euros only.", "Euros only.", true),
            ("Euros only.", "Rupees only.", false),
            ("Euros only.", "", false),
            ("", "Euros only.", false),
            ("", "", true),
        ] {
            note("s-prev", kept);
            note("s-new", new);
            let want = if same {
                Ok(())
            } else {
                Err(Refusal::DifferentSkills)
            };
            assert_eq!(check(), want, "{kept:?} then {new:?}");
        }
    }

    #[test]
    fn the_receipt_lines_keep_their_order() {
        let store = store();
        add_note(&store, "run-n", &note_skipped(&Skip::AppSession), 1).unwrap();
        add_note(&store, "run-n", &note_fell_back(&Refusal::Expired), 2).unwrap();
        add_note(&store, "run-n", &note_resumed(-3), 3).unwrap();
        add_note(&store, "run-other", "x", 4).unwrap();
        assert_eq!(
            notes(&store, "run-n").unwrap(),
            vec![
                "suspend skipped: app session".to_string(),
                "suspend fell back: the snapshot expired".to_string(),
                "resumed from suspend (snapshot age 0 s)".to_string(),
            ]
        );
    }

    // ---- SU2: between-runs rows (SU-R20) ----

    fn between<'a>(run_id: &'a str, thread_ref: &'a str, workspace_id: &'a str) -> NewSnapshot<'a> {
        NewSnapshot {
            between_runs: Some(BetweenRuns {
                thread_ref,
                agent_id: "urn:vam:agent:local.vam.dev/acme/a",
                workspace_id,
                person_id: "local",
            }),
            ..snapshot(run_id, 9999)
        }
    }

    fn kept_between(
        store: &SqliteWorkflowStore,
        root: &Path,
        run_id: &str,
        thread_ref: &str,
        workspace_id: &str,
    ) -> PathBuf {
        let dir = begin_write(store, root, &between(run_id, thread_ref, workspace_id), 1).unwrap();
        fs::write(dir.join(MEMORY_ENC_FILE), b"x").unwrap();
        assert!(finish_between_runs(store, run_id, "head-after", 2).unwrap());
        dir
    }

    #[test]
    fn one_between_runs_snapshot_per_thread() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        for id in ["run-1", "run-2", "run-3", "run-4", "run-park"] {
            run(&store, id);
        }
        let first = kept_between(&store, root.path(), "run-1", "main", "ws-a");
        let row = get(&store, "run-1").unwrap().unwrap();
        assert_eq!(row.kind, Kind::BetweenRuns);
        assert_eq!(
            (
                row.thread_ref.as_str(),
                row.agent_id.as_str(),
                row.workspace_id.as_str(),
                row.person_id.as_str(),
                row.workspace_head.as_str(),
            ),
            (
                "main",
                "urn:vam:agent:local.vam.dev/acme/a",
                "ws-a",
                "local",
                "head-after"
            )
        );

        // Another thread of the same Space, and the same name in another Space, are not touched.
        let other_thread = kept_between(&store, root.path(), "run-3", "side", "ws-a");
        let other_space = kept_between(&store, root.path(), "run-4", "main", "ws-b");
        // The thread's next snapshot replaces its older one, row and folder.
        let second = kept_between(&store, root.path(), "run-2", "main", "ws-a");
        assert!(get(&store, "run-1").unwrap().is_none() && !first.exists());
        assert!(get(&store, "run-2").unwrap().is_some() && second.exists());
        assert!(other_thread.exists() && other_space.exists());
        assert_eq!(
            fs::read_dir(suspend_root(root.path())).unwrap().count(),
            3,
            "one folder per thread"
        );
        // The index is the guard under the replace: a second row for the thread is refused.
        let clash = store.connection.lock().unwrap().execute(
            "INSERT INTO run_suspend (run_id, state, golden_key, workspace_head, vm_size, dir,
                expires_at, created_at, kind, thread_ref, workspace_id)
             VALUES ('run-x', 'SUSPENDED', 'k', 'h', 's', 'd', 1, 1, 'between_runs', 'main', 'ws-a')",
            [],
        );
        assert!(clash.is_err());
        // A resume holding the older one is not replaced: the write is refused.
        assert!(mark_resuming(&store, "run-2").unwrap());
        assert!(matches!(
            begin_write(&store, root.path(), &between("run-5", "main", "ws-a"), 2),
            Err(OrchestratorError::Conflict(_))
        ));
        assert!(second.exists());

        // SU1's terminal-state drop is for parked rows: a between-runs row outlives its run, a
        // parked row does not.
        let parked = kept(&store, root.path(), "run-park");
        sql(&store, "UPDATE runs SET state = 'RUNNING'");
        store.update_run_state("run-3", "SUCCEEDED").unwrap();
        store.update_run_state("run-park", "SUCCEEDED").unwrap();
        assert!(get(&store, "run-3").unwrap().is_some() && other_thread.exists());
        assert!(get(&store, "run-park").unwrap().is_none() && !parked.exists());
        sql(&store, "UPDATE runs SET state = 'FAILED'");
        // The sweep's safety net spares it too, until it expires.
        sweep(&store, root.path(), 10).unwrap();
        assert!(get(&store, "run-3").unwrap().is_some());
        sweep(&store, root.path(), 10_000).unwrap();
        assert!(get(&store, "run-3").unwrap().is_none() && !other_thread.exists());
    }

    #[test]
    fn a_table_made_by_su1_is_migrated_in_place() {
        // The table as SU1 created it, with a parked row in it.
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE run_suspend (
                    run_id TEXT PRIMARY KEY NOT NULL,
                    state TEXT NOT NULL CHECK (state IN ('WRITING','SUSPENDED','RESUMING')),
                    golden_key TEXT NOT NULL,
                    workspace_head TEXT NOT NULL,
                    vm_size TEXT NOT NULL,
                    dir TEXT NOT NULL,
                    bytes INTEGER NOT NULL DEFAULT 0,
                    expires_at INTEGER NOT NULL,
                    created_at INTEGER NOT NULL
                );
                INSERT INTO run_suspend VALUES ('old', 'SUSPENDED', 'k', 'h', '2x512', '/d/old', 5, 9, 1);",
            )
            .unwrap();
        // Safe to run twice (vamd runs it at every start).
        initialize_schema(&connection).unwrap();
        initialize_schema(&connection).unwrap();
        let (kind, thread, agent, workspace, person): (String, String, String, String, String) =
            connection
                .query_row(
                    "SELECT kind, thread_ref, agent_id, workspace_id, person_id FROM run_suspend WHERE run_id = 'old'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .unwrap();
        assert_eq!(
            (
                kind.as_str(),
                thread.as_str(),
                agent.as_str(),
                workspace.as_str(),
                person.as_str()
            ),
            ("parked", "", "", "", "")
        );
        // The kind is checked, and the index is in place.
        assert!(connection
            .execute("UPDATE run_suspend SET kind = 'other'", [])
            .is_err());
        let indexes: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM pragma_index_list('run_suspend') WHERE name = 'run_suspend_one_between_runs_per_thread'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 1);
        // SU3's column is there too, `NULL` for the old row (a full snapshot).
        let diff_base: Option<String> = connection
            .query_row(
                "SELECT diff_base FROM run_suspend WHERE run_id = 'old'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(diff_base, None);
        // Two parked rows share the empty thread: the index covers between-runs rows only.
        connection
            .execute(
                "INSERT INTO run_suspend (run_id, state, golden_key, workspace_head, vm_size, dir, expires_at, created_at)
                 VALUES ('old-2', 'SUSPENDED', 'k', 'h', 's', '/d/o2', 9, 1)",
                [],
            )
            .unwrap();
    }

    #[test]
    fn startup_cleanup_removes_decrypted_memory_left_by_a_crashed_resume() {
        let root = tempfile::tempdir().unwrap();
        let store = store();
        for parent in ["sessions/s1", "kept/k1"] {
            let dir = root.path().join(parent).join(RESUME_MEMORY_DIR);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(MEMORY_FILE), MARKER).unwrap();
        }
        fs::write(root.path().join("sessions/s1/drive9.ext4"), b"disk").unwrap();
        startup_cleanup(&store, root.path()).unwrap();
        assert!(!root
            .path()
            .join("sessions/s1")
            .join(RESUME_MEMORY_DIR)
            .exists());
        assert!(!root.path().join("kept/k1").join(RESUME_MEMORY_DIR).exists());
        assert!(root.path().join("sessions/s1/drive9.ext4").exists());
    }
}
