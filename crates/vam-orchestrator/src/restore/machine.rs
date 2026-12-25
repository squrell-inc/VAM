//! What a restore finds on this machine: a VAM that runs, data, or the marker of a restore that
//! was cut off (DS-R700 to R703).

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use vam_storage::Drive9Layout;

use crate::copies::random_name;
use crate::page_share::is_nameable_user_id;

pub const LOCK_FILE: &str = "vamd.lock";
pub const MARKER_FILE: &str = "restore.json";
/// Where a restore builds, in VAM's own data folder.
pub const WORK_DIR: &str = "restore-work";

/// The tables whose rows a start of VAM writes itself.
const OF_A_START: &[&str] = &[
    "session_tokens",
    "node_operator_settings",
    "notification_migrations",
    "receipt_effects_marker",
    "thread_tool_use_since",
    "cleanup_clock",
    "cleanup_passes",
];

/// Where VAM keeps its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub db: PathBuf,
    /// The data folder, `drive9`.
    pub root: PathBuf,
}

/// Held until the process ends.
#[derive(Debug)]
pub struct Lock(#[allow(dead_code)] File);

/// Another process uses the folder.
#[derive(Debug)]
pub enum LockError {
    Running,
    Io(io::Error),
}

impl From<io::Error> for LockError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// What is there that a fresh VAM doesn't have, in words. Empty means the machine is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found(pub Vec<String>);

impl Found {
    pub fn nothing(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    id: String,
}

/// What the marker says.
#[derive(Debug, PartialEq, Eq)]
pub enum Begun {
    No,
    /// A restore was cut off before its switch.
    CutOff,
    /// It switched, and only the marker and the work folder are left.
    Switched,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

impl Machine {
    pub fn new(db: &Path, root: &Path) -> Self {
        Self {
            db: db.to_path_buf(),
            root: root.to_path_buf(),
        }
    }

    pub fn layout(&self) -> Drive9Layout {
        Drive9Layout::new(self.root.clone())
    }

    /// The folder of the database.
    pub fn state_dir(&self) -> PathBuf {
        let parent = self.db.parent().filter(|p| !p.as_os_str().is_empty());
        parent.map_or_else(|| PathBuf::from("."), Path::to_path_buf)
    }

    pub fn work_dir(&self) -> PathBuf {
        self.root.join(WORK_DIR)
    }

    fn marker(&self) -> PathBuf {
        self.state_dir().join(MARKER_FILE)
    }

    // ---- is VAM running? ----

    /// Takes the lock, and makes the folder of the database when there is none (DS-R702).
    pub fn lock(&self) -> Result<Lock, LockError> {
        let dir = self.state_dir();
        if !dir.exists() {
            std::fs::create_dir_all(&dir)?;
            std::fs::set_permissions(&dir, Permissions::from_mode(0o700))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(dir.join(LOCK_FILE))?;
        match file.try_lock() {
            Ok(()) => Ok(Lock(file)),
            Err(std::fs::TryLockError::WouldBlock) => Err(LockError::Running),
            Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    /// Whether another process holds the lock, or has the database open: an older vamd knows no
    /// lock. Changes nothing. Call it before this process opens the database, because closing a
    /// file gives up every lock that SQLite holds on it.
    pub fn is_in_use(&self) -> io::Result<bool> {
        match File::open(self.state_dir().join(LOCK_FILE)) {
            Ok(file) => match file.try_lock_shared() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Ok(true),
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        // Where SQLite puts its locks: 512 bytes at 1 GiB of the database, and the bytes 120 to
        // 128 of the shared memory file.
        Ok(is_locked(&self.db, 0x4000_0000, 512)?
            || is_locked(&with_suffix(&self.db, "-shm"), 120, 9)?)
    }

    // ---- is it empty? ----

    /// What is there that a start of VAM doesn't write itself (DS-R700). Changes nothing.
    pub fn look(&self) -> Result<Found, String> {
        let mut found = self.look_at_folders().map_err(|e| e.to_string())?;
        found.0.extend(self.look_at_database()?.0);
        Ok(found)
    }

    fn look_at_folders(&self) -> io::Result<Found> {
        let layout = self.layout();
        let folders = [
            (layout.data_sets_dir(), "histories of app data"),
            (layout.workspaces_dir(), "workspaces"),
            (layout.sessions_dir(), "sessions"),
            (layout.kept_dir(), "kept sessions"),
        ];
        let mut found = Found::default();
        for (folder, what) in folders {
            let count = match std::fs::read_dir(&folder) {
                Ok(entries) => {
                    let mut count = 0;
                    for entry in entries {
                        count += usize::from(!is_empty_work_dir(&entry?)?);
                    }
                    count
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
                Err(e) => return Err(e),
            };
            if count > 0 {
                found.0.push(format!("{count} files or folders of {what}"));
            }
        }
        Ok(found)
    }

    /// The database half of [`look`](Self::look). A database that can't be read is an error.
    pub fn look_at_database(&self) -> Result<Found, String> {
        self.read_database(|conn| Ok(Found(rows_of_people(conn)?)))
            .map(Option::unwrap_or_default)
    }

    /// Reads the database without changing a byte beside it. `None` when there is none.
    pub(super) fn read_database<T>(
        &self,
        read: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<Option<T>, String> {
        let exists = |path: &Path| path.try_exists().map_err(|e| e.to_string());
        if !exists(&self.db)? {
            return Ok(None);
        }
        if std::fs::metadata(&self.db).is_ok_and(|m| m.len() == 0) {
            return Ok(None);
        }
        let shm = with_suffix(&self.db, "-shm");
        let had_shm = exists(&shm)?;
        let wal = with_suffix(&self.db, "-wal");
        let in_wal = std::fs::metadata(wal).is_ok_and(|m| m.len() > 0);
        // Without anything in the log, the file alone is the database, and it is read as it is.
        let how = if in_wal { "mode=ro" } else { "immutable=1" };
        let path = percent_encoding::utf8_percent_encode(
            &self.db.to_string_lossy(),
            percent_encoding::NON_ALPHANUMERIC,
        )
        .to_string();
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        let done = Connection::open_with_flags(format!("file:{path}?{how}"), flags)
            .and_then(|conn| read(&conn));
        if !had_shm {
            let _ = std::fs::remove_file(&shm);
        }
        done.map(Some).map_err(|e| e.to_string())
    }

    // ---- the marker ----

    /// Notes that a restore begins, and answers its id. On disk before it returns.
    pub fn mark(&self) -> io::Result<String> {
        let marker = Marker { id: random_name() };
        let path = self.marker();
        let new = with_suffix(&path, ".new");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(&serde_json::to_vec(&marker)?)?;
        file.sync_all()?;
        std::fs::rename(&new, &path)?;
        sync_dir(&self.state_dir())?;
        Ok(marker.id)
    }

    pub fn has_marker(&self) -> io::Result<bool> {
        self.marker().try_exists()
    }

    /// Whether a restore was begun here and how far it got (DS-R703).
    pub fn begun(&self) -> Result<Begun, String> {
        let mut text = String::new();
        match File::open(self.marker()) {
            Ok(mut file) => file.read_to_string(&mut text).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Begun::No),
            Err(e) => return Err(e.to_string()),
        };
        // A marker that can't be read names no restore that the database could hold.
        let id = serde_json::from_str::<Marker>(&text).map(|marker| marker.id);
        let holds = self.read_database(|conn| {
            if !knows_restores(conn)? {
                return Ok(false);
            }
            let sql = "SELECT EXISTS (SELECT 1 FROM node_restores WHERE id = ?1)";
            conn.query_row(sql, [id.unwrap_or_default()], |r| r.get(0))
        });
        // A database that can't be read is no reason to start: that needs a person.
        Ok(match holds {
            Ok(Some(true)) => Begun::Switched,
            _ => Begun::CutOff,
        })
    }

    /// Whether a restore finished here and nobody has seen its result and the admin key yet.
    pub fn has_to_tell(&self) -> Result<bool, String> {
        let told = self.read_database(|conn| {
            if !knows_restores(conn)? {
                return Ok(false);
            }
            Ok(crate::copies::restored::report_in(conn)?.is_some())
        });
        Ok(told?.unwrap_or_default())
    }

    /// Step 8: removes the work folder, then the marker.
    pub fn finish(&self) -> io::Result<()> {
        self.remove_work()?;
        self.unmark()
    }

    pub(super) fn remove_work(&self) -> io::Result<()> {
        remove_dir(&self.work_dir())
    }

    pub(super) fn unmark(&self) -> io::Result<()> {
        match std::fs::remove_file(self.marker()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        sync_dir(&self.state_dir())
    }

    /// Clears up after a restore that was cut off. The folders were empty before its marker, so
    /// what lies there is its own. The caller has just seen that the database is empty.
    pub fn clear(&self) -> io::Result<()> {
        let layout = self.layout();
        for dir in [layout.data_sets_dir(), layout.workspaces_dir()] {
            remove_dir(&dir)?;
        }
        self.finish()
    }
}

/// A folder that a start of VAM makes beside the histories, with nothing in it.
fn is_empty_work_dir(entry: &std::fs::DirEntry) -> io::Result<bool> {
    let name = entry.file_name();
    let is_work = ["work", "copies-work"].iter().any(|work| name == *work);
    Ok(is_work && entry.file_type()?.is_dir() && {
        std::fs::read_dir(entry.path())?.next().is_none()
    })
}

fn knows_restores(conn: &Connection) -> rusqlite::Result<bool> {
    let known = "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'node_restores')";
    conn.query_row(known, [], |r| r.get(0))
}

fn remove_dir(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => sync_dir(dir.parent().unwrap_or(Path::new("/"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether another process has a lock on these bytes of a file.
fn is_locked(path: &Path, start: i64, len: i64) -> io::Result<bool> {
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    // SAFETY: `flock` is plain numbers, and zero is a value for each of them.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    lock.l_start = start as _;
    lock.l_len = len as _;
    // SAFETY: the descriptor is open, and `lock` outlives the call that fills it in.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(i32::from(lock.l_type) != libc::F_UNLCK as i32)
}

/// The rows that no start of VAM writes, in words (DS-R700).
pub(super) fn rows_of_people(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let tables: Vec<String> = {
        let sql = "SELECT name FROM sqlite_master
                   WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name";
        let mut stmt = conn.prepare(sql)?;
        let names = stmt.query_map([], |r| r.get(0))?;
        names.collect::<rusqlite::Result<_>>()?
    };
    let mut found = Vec::new();
    for table in tables {
        let quoted = table.replace('"', "\"\"");
        let count = |which: &str| -> rusqlite::Result<i64> {
            let sql = format!("SELECT count(*) FROM \"{quoted}\" {which}");
            conn.query_row(&sql, [], |r| r.get(0))
        };
        let more = match table.as_str() {
            name if OF_A_START.contains(&name) => 0,
            "users" => {
                let people = own_people(conn)?.len();
                // The one admin that was set up here.
                if people > 1 {
                    people as i64
                } else {
                    0
                }
            }
            "api_keys" => count("WHERE key_id <> 'bootstrap'")?,
            "models" => count("WHERE source <> 'builtin'")?,
            "node_marketplaces" => count("WHERE NOT preconfigured")?,
            _ => count("")?,
        };
        if more > 0 {
            found.push(in_words(&table, more));
        }
    }
    Ok(found)
}

/// The ids of the people on this machine, without VAM's built-in users.
pub(super) fn own_people(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    // A database that was cut off while it was made has no tables yet.
    let known = "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'users')";
    if !conn.query_row(known, [], |r| r.get(0))? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare("SELECT user_id FROM users ORDER BY user_id")?;
    let ids = stmt.query_map([], |r| r.get(0))?;
    let mut ids = ids.collect::<rusqlite::Result<Vec<String>>>()?;
    ids.retain(|id| is_nameable_user_id(id));
    Ok(ids)
}

fn in_words(table: &str, rows: i64) -> String {
    let named = [
        ("pages", "page", "pages or apps"),
        ("users", "person", "people"),
        ("api_keys", "API key", "API keys"),
        ("agents", "agent", "agents"),
        ("spaces", "workspace", "workspaces"),
        ("apps", "shared app", "shared apps"),
        ("runs", "run", "runs"),
        ("models", "model", "models"),
        ("brokers", "broker", "brokers"),
        ("host_secrets", "stored password", "stored passwords"),
        ("node_restores", "finished restore", "finished restores"),
    ];
    match named.iter().find(|(name, ..)| *name == table) {
        Some((_, one, _)) if rows == 1 => format!("1 {one}"),
        Some((_, _, many)) => format!("{rows} {many}"),
        None => format!("{rows} in the table {table}"),
    }
}
