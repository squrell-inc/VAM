//! The history file: every kept version of one app's data, in one SQLite file.
//!
//! `data-sets/<id>.db` holds the versions of one data set. A save reads the app's data
//! folder, cuts each file into 4 KiB blocks and stores the blocks that differ from the
//! newest version at the same path and position. VAM never opens the app's own database.
//!
//! What a caller may rely on:
//!
//! 1. **A version reported as saved is on disk.** Every change is one SQLite transaction,
//!    and success is answered only after the file, the removal of its journal and the folder
//!    entries are forced to disk (`synchronous=EXTRA`).
//! 2. **Nothing damaged is passed on.** Each block and each version has a checksum. A
//!    rebuild gives the exact files or an error, never a partial folder, and a damaged
//!    history is neither saved over nor thinned.
//! 3. **Removed means gone.** Thinning and emptying wipe removed bytes and names and shrink the
//!    file in the same transaction. The journal mode is not WAL because a WAL file would keep them.
//! 4. **A number is never used twice.** Emptying a history adds an empty version with the next
//!    number, so a machine that slept with deleted data can't be taken for one with the newest.
//!
//! **Never open a history file except through SQLite.** Closing any other handle on it drops
//! the locks SQLite holds for this process. `stat`, `chmod` and syncing the folder are safe.
//!
//! Errors name the data set id, version, step, limit and system error code only, never a byte,
//! a file name or a path from the app's data.
//!
//! Spec: `spec/features/data-sets/1-history-file.md`, and `3-history-and-going-back.md` for going
//! back and emptying.

pub mod build;
mod clear;
pub mod copy;
mod disk;
mod error;
mod input;
mod thin;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use sha2::{Digest as _, Sha256};

use crate::config::Drive9Layout;
use crate::image_read::valid_component;
use crate::manifest::{DataLimits, DataUsage};

use disk::{Step, Unfinished};
use error::{At, Kind};

pub use clear::Cleared;
pub use error::{HistoryError, HistoryErrorKind};
pub use input::{DataInput, LeftOut};
pub use thin::{kept_versions, ThinReport};

/// "VAMH" in the SQLite header's application id: this is a VAM history file.
const APPLICATION_ID: i64 = 0x5641_4d48;
/// The format this build writes, in the header's user version.
const FORMAT: i64 = 1;
const BLOCK_BYTES: usize = 4096;
/// Longest data set id.
const MAX_ID_LEN: usize = 64;

/// SQLite wipes a page that it frees, but when it moves rows between pages it can leave stale
/// copies of them in the unused part of a page, even with `secure_delete=ON`. Two rules keep
/// removed data out of the file all the same:
///
/// - A `block` row keeps only `lead`, which is zeros, in the page that SQLite moves rows in. With
///   this page size and the padding of [`pad_len`], everything after it is on pages of its own,
///   which are wiped when the block goes.
/// - A thinning clears the other tables, whose rows are small, and writes the kept rows anew.
const PAGE_BYTES: usize = 512;
/// The bytes of a long row that SQLite keeps with its neighbours, and of each further page.
const LOCAL_BYTES: usize = (PAGE_BYTES - 12) * 32 / 255 - 23;
const OVERFLOW_BYTES: usize = PAGE_BYTES - 4;
/// Fills the local bytes, less the shortest row header there is.
const LEAD_BYTES: usize = LOCAL_BYTES - 6;

/// `file.gone = 1` says "not in the data from this version on". `place` says which block sits
/// at a position from a version on, and may name a block that an earlier version stored.
const SCHEMA: &str = "
CREATE TABLE version(
  n INTEGER PRIMARY KEY, at_ms INTEGER NOT NULL, cause TEXT NOT NULL, who TEXT NOT NULL,
  press TEXT, app_version TEXT, total_bytes INTEGER NOT NULL, checksum BLOB NOT NULL
) STRICT;
CREATE TABLE block(
  id INTEGER PRIMARY KEY, lead BLOB NOT NULL, sha BLOB NOT NULL, bytes BLOB NOT NULL,
  pad BLOB NOT NULL
) STRICT;
CREATE TABLE place(
  path TEXT NOT NULL, idx INTEGER NOT NULL, from_n INTEGER NOT NULL, block_id INTEGER NOT NULL,
  PRIMARY KEY(path, idx, from_n)
) STRICT, WITHOUT ROWID;
CREATE TABLE file(
  path TEXT NOT NULL, from_n INTEGER NOT NULL, size INTEGER NOT NULL, mode INTEGER NOT NULL,
  gone INTEGER NOT NULL, PRIMARY KEY(path, from_n)
) STRICT, WITHOUT ROWID;
";

/// What made a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Press,
    FailedPress,
    AgentEdit,
    WentBack,
    MovedIn,
    NewApp,
    /// A prepare ran change files on the data (full-apps FA-R76).
    TablesChanged,
}

impl Cause {
    const ALL: [Cause; 7] = [
        Cause::Press,
        Cause::FailedPress,
        Cause::AgentEdit,
        Cause::WentBack,
        Cause::MovedIn,
        Cause::NewApp,
        Cause::TablesChanged,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Cause::Press => "press",
            Cause::FailedPress => "failed_press",
            Cause::AgentEdit => "agent_edit",
            Cause::WentBack => "went_back",
            Cause::MovedIn => "moved_in",
            Cause::NewApp => "new_app",
            Cause::TablesChanged => "tables_changed",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == text)
    }
}

/// What the caller knows about a new version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionFacts {
    /// UTC, milliseconds since 1970.
    pub at_ms: i64,
    pub cause: Cause,
    pub who: String,
    pub press: Option<String>,
    pub app_version: Option<String>,
}

/// One kept version's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub number: u64,
    pub facts: VersionFacts,
    /// The sizes of its files together.
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    /// A new version with this number is on disk.
    Added(u64),
    /// The data equals the newest version, which has this number and is on disk.
    Unchanged(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveReport {
    pub outcome: SaveOutcome,
    pub left_out: LeftOut,
    /// What the data folder held, against the caller's limits.
    pub read: DataUsage,
}

/// What a caller asks of a save besides the data itself.
#[derive(Default)]
pub struct SaveRules<'a> {
    /// The version the data was made from. When another one is the newest by now, nothing is
    /// saved and the answer is `Moved`.
    pub base: Option<u64>,
    /// Asked once with the new number, when everything is written and only the commit is left.
    /// `false` takes the version back and answers `GivenUp`. Not asked when nothing changed.
    pub last_question: Option<&'a mut dyn FnMut(u64) -> bool>,
}

/// One file of a kept version. `path` is relative to the data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionFile {
    pub path: String,
    pub size: u64,
    /// `0o644` or `0o755`.
    pub mode: u32,
}

type Sha = [u8; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BlockRef {
    id: i64,
    sha: Sha,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileState {
    size: u64,
    mode: u32,
    blocks: Vec<BlockRef>,
}

/// A version's files by path.
type Content = BTreeMap<String, FileState>;

fn block_count(size: u64) -> u64 {
    size.div_ceil(BLOCK_BYTES as u64)
}

/// How much padding makes a block's row fill its further pages exactly, so that SQLite keeps no
/// more than [`LOCAL_BYTES`] of it with its neighbours.
fn pad_len(len: usize) -> usize {
    // SQLite writes a blob's length in the row header in one byte up to 57 bytes, else in two.
    let length_bytes = |len: usize| if len < 58 { 1 } else { 2 };
    let row = |pad: usize| {
        let header = 4 + length_bytes(len) + length_bytes(pad);
        header + LEAD_BYTES + 32 + len + pad
    };
    let fills = |pad: &usize| row(*pad) % OVERFLOW_BYTES == LOCAL_BYTES;
    // Within two pages one length always fits; the fallback is never used.
    (0..2 * OVERFLOW_BYTES).find(fills).unwrap_or_default()
}

fn sha256(bytes: &[u8]) -> Sha {
    Sha256::digest(bytes).into()
}

/// The checksum of one version: its record, then every file in path order.
struct VersionDigest(Sha256);

impl VersionDigest {
    fn new(v: &Version) -> Self {
        let mut d = Self(Sha256::new());
        d.text("vam-history-1");
        d.number(v.number);
        d.0.update(v.facts.at_ms.to_be_bytes());
        d.text(v.facts.cause.as_str());
        d.text(&v.facts.who);
        for optional in [&v.facts.press, &v.facts.app_version] {
            d.number(u64::from(optional.is_some()));
            d.text(optional.as_deref().unwrap_or_default());
        }
        d.number(v.total_bytes);
        d
    }

    fn number(&mut self, n: u64) {
        self.0.update(n.to_be_bytes());
    }

    fn text(&mut self, s: &str) {
        self.number(s.len() as u64);
        self.0.update(s.as_bytes());
    }

    /// The caller then adds the file's `block_count(size)` block checksums.
    fn file(&mut self, path: &str, size: u64, mode: u32) {
        self.text(path);
        self.number(size);
        self.number(u64::from(mode));
    }

    fn block(&mut self, sha: &Sha) {
        self.0.update(sha);
    }

    fn finish(self) -> Sha {
        self.0.finalize().into()
    }

    fn of(v: &Version, content: &Content) -> Sha {
        let mut d = Self::new(v);
        for (path, f) in content {
            d.file(path, f.size, f.mode);
            for b in &f.blocks {
                d.block(&b.sha);
            }
        }
        d.finish()
    }
}

/// How long one call has waited for other users of the file, against what the caller allows.
#[derive(Debug)]
struct Patience {
    limit: Duration,
    waited_us: AtomicU64,
}

impl Patience {
    fn new(limit: Duration) -> Arc<Self> {
        Arc::new(Self {
            limit,
            waited_us: AtomicU64::new(0),
        })
    }

    fn restart(&self) {
        self.waited_us.store(0, Ordering::Relaxed);
    }

    /// Waits a little, or answers `false` when the time is used up.
    fn wait(&self) -> bool {
        let waited = Duration::from_micros(self.waited_us.load(Ordering::Relaxed));
        let Some(left) = self.limit.checked_sub(waited).filter(|d| !d.is_zero()) else {
            return false;
        };
        let nap = (Duration::from_millis(1) + waited / 8)
            .min(Duration::from_millis(20))
            .min(left);
        std::thread::sleep(nap);
        let nap = u64::try_from(nap.as_micros()).unwrap_or(u64::MAX).max(1);
        self.waited_us.fetch_add(nap, Ordering::Relaxed);
        true
    }
}

/// What a new history file does about one that has its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Name {
    Free,
    Replace,
}

/// The folder of history files on this node.
#[derive(Debug, Clone)]
pub struct HistoryStore {
    layout: Drive9Layout,
}

impl HistoryStore {
    pub fn new(layout: Drive9Layout) -> Self {
        Self { layout }
    }

    #[cfg(test)]
    pub(crate) fn layout_for_tests(&self) -> &Drive9Layout {
        &self.layout
    }

    /// Makes the history of a new data set with the given files as version 1. `AlreadyExists`
    /// when it has one. `wait` bounds the wait for other creators.
    pub fn create(
        &self,
        id: &str,
        input: &DataInput<'_>,
        limits: &DataLimits,
        facts: &VersionFacts,
        wait: Duration,
    ) -> Result<SaveReport, HistoryError> {
        self.create_inner(id, input, limits, facts, wait)
            .map_err(|kind| HistoryError::new(id, kind))
    }

    fn create_inner(
        &self,
        id: &str,
        input: &DataInput<'_>,
        limits: &DataLimits,
        facts: &VersionFacts,
        wait: Duration,
    ) -> Result<SaveReport, Kind> {
        check_id(id)?;
        let patience = Patience::new(wait);
        let (left_out, read) = self.make_file(id, &patience, Name::Free, |conn| {
            write_first_version(conn, input, limits, facts)
        })?;
        Ok(SaveReport {
            outcome: SaveOutcome::Added(1),
            left_out,
            read,
        })
    }

    /// Writes a new history in a work folder and gives it its name when it is whole and on disk.
    fn make_file<T>(
        &self,
        id: &str,
        patience: &Arc<Patience>,
        name: Name,
        write: impl FnOnce(&mut Connection) -> Result<T, Kind>,
    ) -> Result<T, Kind> {
        let dir = self.layout.data_sets_dir();
        let path = self.layout.data_set_path(id);
        disk::make_private_dir(&dir)?;
        // The new file grows in a locked folder of its own and gets its name only when whole.
        let unfinished = disk::begin_create(&dir, id, patience)?;
        if name == Name::Free && std::fs::symlink_metadata(&path).is_ok() {
            return Err(Kind::AlreadyExists);
        }
        let new = unfinished.path().join("history.db");
        disk::make_private_file(&new)?;
        let written = {
            let mut conn = connect(&new, patience)?;
            let result = write(&mut conn);
            let result = result.map_err(|kind| error::refine(&conn, kind));
            conn.close()
                .map_err(|(_, e)| e)
                .at("close the new history")?;
            result?
        };
        disk::sync(&new, Step::SyncFile)?;
        if let Some(parent) = dir.parent() {
            disk::sync(parent, Step::SyncParent)?;
        }
        if name == Name::Replace {
            // SQLite would play a journal that is left into the new file.
            disk::remove_journals(&path)?;
            disk::sync(&dir, Step::SyncFolder)?;
            std::fs::rename(&new, &path).map_err(|e| Kind::io("rename", &e))?;
            drop(unfinished);
            disk::sync(&dir, Step::SyncFolder)?;
            return Ok(written);
        }
        disk::rename_new(&new, &path, Kind::AlreadyExists)?;
        // Removes the empty work folder. A kill before this leaves it to the next create.
        drop(unfinished);
        if let Err(kind) = disk::sync(&dir, Step::SyncFolder) {
            // The name may not be on disk, so this history was not made.
            let _ = std::fs::remove_file(&path);
            return Err(kind);
        }
        Ok(written)
    }

    /// Whether something has the name of this history file, sound or not.
    pub fn exists(&self, id: &str) -> bool {
        check_id(id).is_ok() && std::fs::symlink_metadata(self.layout.data_set_path(id)).is_ok()
    }

    /// Whether `data-sets/` holds any history. A folder that can't be read counts as yes.
    pub fn any(&self) -> bool {
        match std::fs::read_dir(self.layout.data_sets_dir()) {
            Ok(entries) => entries
                .into_iter()
                .any(|e| e.map_or(true, |e| e.path().extension().is_some_and(|x| x == "db"))),
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        }
    }

    /// Gives a sound history the name `<id>.aside-<now_ms>` and answers its path, so that the id is
    /// free for a new one. Nothing is removed. The caller makes sure nobody saves to it meanwhile.
    pub fn set_aside(
        &self,
        id: &str,
        now_ms: i64,
        wait: Duration,
    ) -> Result<PathBuf, HistoryError> {
        // Opening it lets SQLite finish or undo what a killed writer left in the journal, which
        // is found by the file's name.
        let mut history = self.open(id, wait)?;
        history.versions()?;
        drop(history);
        let rename = || -> Result<PathBuf, Kind> {
            let dir = self.layout.data_sets_dir();
            let aside = dir.join(format!("{id}.aside-{now_ms}"));
            disk::rename_new(&self.layout.data_set_path(id), &aside, Kind::AlreadyExists)?;
            disk::sync(&dir, Step::SyncFolder)?;
            Ok(aside)
        };
        rename().map_err(|kind| HistoryError::new(id, kind))
    }

    /// Opens a history. `wait` is how long each later call may wait for other users of the file
    /// before it answers `Busy`.
    pub fn open(&self, id: &str, wait: Duration) -> Result<HistoryFile, HistoryError> {
        self.open_inner(id, wait)
            .map_err(|kind| HistoryError::new(id, kind))
    }

    fn open_inner(&self, id: &str, wait: Duration) -> Result<HistoryFile, Kind> {
        check_id(id)?;
        let path = self.layout.data_set_path(id);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Err(Kind::damaged("open")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Kind::NotFound),
            Err(e) => return Err(Kind::io("open", &e)),
        }
        let patience = Patience::new(wait);
        let mut conn = connect(&path, &patience)?;
        check_header(&mut conn, &path).map_err(|kind| error::refine(&conn, kind))?;
        safe_settings(&conn)?;
        Ok(HistoryFile {
            id: id.to_string(),
            dir: self.layout.data_sets_dir(),
            path,
            conn,
            patience,
        })
    }
}

fn check_id(id: &str) -> Result<(), Kind> {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if id.is_empty() || id.len() > MAX_ID_LEN || !id.bytes().all(allowed) {
        return Err(Kind::BadId);
    }
    Ok(())
}

/// Opens an existing file and changes nothing in it.
fn connect(path: &Path, patience: &Arc<Patience>) -> Result<Connection, Kind> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut conn = Connection::open_with_flags(path, flags).at("open")?;
    let patience = Arc::clone(patience);
    conn.busy_handler(Some(move |_| patience.wait()))
        .at("open")?;
    Ok(conn)
}

/// The settings every write relies on. The spec's section "The file" says why each is needed.
fn safe_settings(conn: &Connection) -> Result<(), Kind> {
    let mode: String = conn
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .at("set up")?;
    conn.execute_batch(
        "PRAGMA synchronous=EXTRA; PRAGMA secure_delete=ON; PRAGMA temp_store=MEMORY;",
    )
    .at("set up")?;
    let vacuum = pragma(conn, "auto_vacuum")?;
    if mode != "delete" || vacuum != 1 {
        return Err(Kind::damaged("set up"));
    }
    Ok(())
}

/// SQLite cuts a file that got smaller only after the commit, and doesn't force that to disk. A
/// process killed in between leaves the removed bytes behind the end of the database. This takes
/// them away: `now` for a cut that was just made, which the next commit forces to disk.
fn cut_tail(conn: &mut Connection, path: &Path, now: bool) -> Result<(), Kind> {
    const STEP: &str = "cut the file";
    let mut more = now;
    for _ in 0..3 {
        let used = pragma(conn, "page_count")? as u64 * PAGE_BYTES as u64;
        let len = std::fs::metadata(path)
            .map_err(|e| Kind::io(STEP, &e))?
            .len();
        if !more && len <= used {
            return Ok(());
        }
        // A commit cuts the file only when it frees a page.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .at(STEP)?;
        tx.execute_batch("CREATE TABLE tail(x); DROP TABLE tail;")
            .at(STEP)?;
        tx.commit().at(STEP)?;
        more = false;
    }
    Err(Kind::Io {
        step: STEP,
        code: None,
    })
}

fn pragma(conn: &Connection, name: &str) -> Result<i64, Kind> {
    conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
        .at("read the header")
}

/// Refuses a file this build must not touch. Writes nothing.
fn check_header(conn: &mut Connection, path: &Path) -> Result<(), Kind> {
    const STEP: &str = "read the header";
    // One read transaction, so that no writer changes the size between the two looks at it.
    let tx = conn.transaction().at(STEP)?;
    if pragma(&tx, "application_id")? != APPLICATION_ID {
        return Err(Kind::damaged(STEP));
    }
    let format = pragma(&tx, "user_version")?;
    if format > FORMAT {
        return Err(Kind::NewerFormat { format });
    }
    if format != FORMAT {
        return Err(Kind::damaged(STEP));
    }
    newest_number(&tx)?;
    let says = pragma(&tx, "page_count")?.saturating_mul(pragma(&tx, "page_size")?);
    let has = std::fs::metadata(path)
        .map_err(|e| Kind::io(STEP, &e))?
        .len();
    if u64::try_from(says).map_or(true, |says| has < says) {
        return Err(Kind::damaged(STEP));
    }
    Ok(())
}

fn write_first_version(
    conn: &mut Connection,
    input: &DataInput<'_>,
    limits: &DataLimits,
    facts: &VersionFacts,
) -> Result<(LeftOut, DataUsage), Kind> {
    begin_file(conn, |tx| {
        let (_, left_out, read) = add_version(tx, 1, &Content::new(), input, limits, facts)?;
        Ok((left_out, read))
    })
}

/// Sets a new file up and writes its first version, in one transaction.
fn begin_file<T>(
    conn: &mut Connection,
    first: impl FnOnce(&Transaction<'_>) -> Result<T, Kind>,
) -> Result<T, Kind> {
    const STEP: &str = "make the history";
    conn.execute_batch(&format!(
        "PRAGMA page_size={PAGE_BYTES}; PRAGMA auto_vacuum=FULL;"
    ))
    .at(STEP)?;
    safe_settings(conn)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .at(STEP)?;
    tx.execute_batch(&format!(
        "PRAGMA application_id={APPLICATION_ID}; PRAGMA user_version={FORMAT}; {SCHEMA}"
    ))
    .at(STEP)?;
    let written = first(&tx)?;
    tx.commit().at(STEP)?;
    Ok(written)
}

/// Reads the input into version `number`, storing what differs from `base`. Answers whether
/// anything did; when nothing did, no row is written, except for version 1.
fn add_version(
    tx: &Transaction<'_>,
    number: u64,
    base: &Content,
    input: &DataInput<'_>,
    limits: &DataLimits,
    facts: &VersionFacts,
) -> Result<(bool, LeftOut, DataUsage), Kind> {
    const STEP: &str = "save";
    let n = to_sql(number)?;
    let mut new = Content::new();
    let mut total_bytes = 0u64;
    let mut changed = number == 1;
    let mut put_block = tx
        .prepare("INSERT INTO block(lead, sha, bytes, pad) VALUES (?1, ?2, ?3, zeroblob(?4))")
        .at(STEP)?;
    let mut put_place = tx
        .prepare("INSERT INTO place(path, idx, from_n, block_id) VALUES (?1, ?2, ?3, ?4)")
        .at(STEP)?;
    let mut put_file = tx
        .prepare("INSERT INTO file(path, from_n, size, mode, gone) VALUES (?1, ?2, ?3, ?4, ?5)")
        .at(STEP)?;

    let (left_out, read) = input.read(limits, &mut |file, content| {
        if new.contains_key(file.path) {
            return Err(Kind::unreadable("read the data", None));
        }
        let old = base.get(file.path);
        let mut blocks = Vec::new();
        let mut buf = [0u8; BLOCK_BYTES];
        let mut size = 0u64;
        loop {
            let len = fill(content, &mut buf)?;
            size += len as u64;
            if size > file.size {
                return Err(Kind::unreadable("read a file that changed size", None));
            }
            if len == 0 {
                break;
            }
            let sha = sha256(&buf[..len]);
            let idx = blocks.len();
            let same = old.and_then(|o| o.blocks.get(idx)).filter(|b| b.sha == sha);
            let block = match same {
                Some(b) => *b,
                None => {
                    let pad = pad_len(len) as i64;
                    put_block
                        .execute(params![[0u8; LEAD_BYTES], sha, &buf[..len], pad])
                        .at(STEP)?;
                    let id = tx.last_insert_rowid();
                    put_place
                        .execute(params![file.path, idx as i64, n, id])
                        .at(STEP)?;
                    changed = true;
                    BlockRef { id, sha }
                }
            };
            blocks.push(block);
            if len < BLOCK_BYTES {
                break;
            }
        }
        if size != file.size {
            return Err(Kind::unreadable("read a file that changed size", None));
        }
        if old.map(|o| (o.size, o.mode)) != Some((size, file.mode)) {
            put_file
                .execute(params![file.path, n, to_sql(size)?, file.mode, 0])
                .at(STEP)?;
            changed = true;
        }
        total_bytes += size;
        let state = FileState {
            size,
            mode: file.mode,
            blocks,
        };
        new.insert(file.path.to_string(), state);
        Ok(())
    })?;

    for path in base.keys().filter(|p| !new.contains_key(*p)) {
        put_file.execute(params![path, n, 0, 0, 1]).at(STEP)?;
        changed = true;
    }
    if changed {
        let version = Version {
            number,
            facts: facts.clone(),
            total_bytes,
        };
        put_version(tx, &version, &VersionDigest::of(&version, &new))?;
    }
    Ok((changed, left_out, read))
}

fn put_version(tx: &Transaction<'_>, version: &Version, checksum: &Sha) -> Result<(), Kind> {
    const STEP: &str = "write a version";
    let facts = &version.facts;
    tx.prepare_cached(
        "INSERT INTO version(n, at_ms, cause, who, press, app_version, total_bytes, checksum)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .at(STEP)?
    .execute(params![
        to_sql(version.number)?,
        facts.at_ms,
        facts.cause.as_str(),
        facts.who,
        facts.press,
        facts.app_version,
        to_sql(version.total_bytes)?,
        checksum
    ])
    .at(STEP)?;
    Ok(())
}

/// Writes a version that has no files into a history that has none either.
fn add_empty_version(tx: &Transaction<'_>, number: u64, facts: &VersionFacts) -> Result<(), Kind> {
    let version = Version {
        number,
        facts: facts.clone(),
        total_bytes: 0,
    };
    put_version(tx, &version, &VersionDigest::of(&version, &Content::new()))
}

/// Fills `buf` as far as the content goes, whatever piece sizes the reader hands out.
fn fill(content: &mut dyn Read, buf: &mut [u8]) -> Result<usize, Kind> {
    let mut len = 0;
    while len < buf.len() {
        match content.read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Kind::unreadable("read a file", e.raw_os_error())),
        }
    }
    Ok(len)
}

fn to_sql(n: u64) -> Result<i64, Kind> {
    i64::try_from(n).map_err(|_| Kind::damaged("count"))
}

fn from_sql(n: i64) -> Result<u64, Kind> {
    u64::try_from(n).map_err(|_| Kind::damaged("count"))
}

fn newest_number(conn: &Connection) -> Result<u64, Kind> {
    let newest: Option<i64> = conn
        .query_row("SELECT max(n) FROM version", [], |r| r.get(0))
        .at("find the newest version")?;
    from_sql(newest.ok_or_else(|| Kind::damaged("find the newest version"))?)
}

const VERSION_COLUMNS: &str = "n, at_ms, cause, who, press, app_version, total_bytes, checksum";

fn version_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Option<(Version, Sha)>> {
    let (n, total): (i64, i64) = (r.get(0)?, r.get(6)?);
    let cause = Cause::parse(&r.get::<_, String>(2)?);
    let (Ok(number), Ok(total_bytes), Some(cause)) = (n.try_into(), total.try_into(), cause) else {
        return Ok(None);
    };
    let version = Version {
        number,
        facts: VersionFacts {
            at_ms: r.get(1)?,
            cause,
            who: r.get(3)?,
            press: r.get(4)?,
            app_version: r.get(5)?,
        },
        total_bytes,
    };
    Ok(Some((version, r.get(7)?)))
}

/// Every kept version's record and checksum, lowest number first.
fn version_rows(conn: &Connection) -> Result<Vec<(Version, Sha)>, Kind> {
    const STEP: &str = "list the versions";
    let sql = format!("SELECT {VERSION_COLUMNS} FROM version ORDER BY n");
    let mut stmt = conn.prepare(&sql).at(STEP)?;
    let rows = stmt.query_map([], version_row).at(STEP)?;
    rows.map(|row| row.at(STEP)?.ok_or_else(|| Kind::damaged(STEP)))
        .collect()
}

/// One version's files, checked against its checksum. The blocks' bytes are not read yet.
fn load_version(conn: &Connection, number: u64) -> Result<(Version, Content), Kind> {
    const STEP: &str = "read a version";
    let damaged = || Kind::damaged_version(number, STEP);
    // A number that SQLite can't hold is not kept either.
    let n = i64::try_from(number).map_err(|_| Kind::VersionGone { version: number })?;
    let sql = format!("SELECT {VERSION_COLUMNS} FROM version WHERE n = ?1");
    let (version, checksum) = conn
        .query_row(&sql, [n], version_row)
        .optional()
        .at(STEP)
        .map_err(|k| k.in_version(number))?
        .ok_or(Kind::VersionGone { version: number })?
        .ok_or_else(damaged)?;

    let read = || -> Result<Content, Kind> {
        let mut files = conn
            .prepare(
                "SELECT path, size, mode FROM file AS f WHERE gone = 0 AND from_n =
                 (SELECT max(from_n) FROM file WHERE path = f.path AND from_n <= ?1)",
            )
            .at(STEP)?;
        // In SQLite the plain columns come from the row that has the max().
        let mut places = conn
            .prepare(
                "SELECT p.idx, max(p.from_n), p.block_id, b.sha
                 FROM place AS p LEFT JOIN block AS b ON b.id = p.block_id
                 WHERE p.path = ?1 AND p.from_n <= ?2 AND p.idx < ?3
                 GROUP BY p.idx ORDER BY p.idx",
            )
            .at(STEP)?;
        let mut content = Content::new();
        let mut rows = files.query([n]).at(STEP)?;
        while let Some(r) = rows.next().at(STEP)? {
            let path: String = r.get(0).at(STEP)?;
            let size = from_sql(r.get(1).at(STEP)?)?;
            let mode: u32 = r.get(2).at(STEP)?;
            let count = block_count(size);
            let mut blocks = Vec::new();
            let mut found = places.query(params![path, n, to_sql(count)?]).at(STEP)?;
            while let Some(b) = found.next().at(STEP)? {
                if b.get::<_, i64>(0).at(STEP)? != blocks.len() as i64 {
                    return Err(damaged());
                }
                blocks.push(BlockRef {
                    id: b.get(2).at(STEP)?,
                    sha: b.get(3).at(STEP)?,
                });
            }
            let good = blocks.len() as u64 == count
                && matches!(mode, 0o644 | 0o755)
                && path.split('/').all(valid_component);
            if !good {
                return Err(damaged());
            }
            content.insert(path, FileState { size, mode, blocks });
        }
        Ok(content)
    };
    let content = read().map_err(|k| k.in_version(number))?;
    let total: u64 = content.values().map(|f| f.size).sum();
    if total != version.total_bytes || VersionDigest::of(&version, &content) != checksum {
        return Err(damaged());
    }
    // No path may be both a file and a folder.
    let clash = |path: &String| {
        path.match_indices('/')
            .any(|(at, _)| content.contains_key(&path[..at]))
    };
    if content.keys().any(clash) {
        return Err(damaged());
    }
    Ok((version, content))
}

/// Hands every block of a file to `take`, each checked against its checksum and length.
fn read_blocks(
    conn: &Connection,
    number: u64,
    file: &FileState,
    take: &mut dyn FnMut(&[u8]) -> Result<(), Kind>,
) -> Result<(), Kind> {
    const STEP: &str = "read a block";
    let mut stmt = conn
        .prepare_cached("SELECT bytes FROM block WHERE id = ?1")
        .at(STEP)?;
    let mut left = file.size;
    for block in &file.blocks {
        let want = left.min(BLOCK_BYTES as u64);
        let mut rows = stmt.query([block.id]).at(STEP)?;
        let row = rows.next().at(STEP).map_err(|k| k.in_version(number))?;
        let bytes = row.and_then(|r| r.get_ref(0).ok()?.as_blob().ok());
        match bytes {
            Some(b) if b.len() as u64 == want && sha256(b) == block.sha => take(b)?,
            _ => return Err(Kind::damaged_version(number, STEP)),
        }
        left -= want;
    }
    Ok(())
}

/// The newest version, with every row and every block's bytes checked.
fn load_newest(conn: &Connection) -> Result<(Version, Content), Kind> {
    const STEP: &str = "check the newest version";
    let number = newest_number(conn)?;
    // Rows of a later version whose record is lost would mix into the next one.
    let later: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM file WHERE from_n > ?1)
                 OR EXISTS(SELECT 1 FROM place WHERE from_n > ?1)",
            [to_sql(number)?],
            |r| r.get(0),
        )
        .at(STEP)?;
    if later {
        return Err(Kind::damaged(STEP));
    }
    let (version, content) = load_version(conn, number)?;
    for file in content.values() {
        read_blocks(conn, number, file, &mut |_| Ok(()))?;
    }
    Ok((version, content))
}

/// An open history. Several may be open on one file, in one process or in several: writers go
/// one after the other, and a reader sees one whole version.
#[derive(Debug)]
pub struct HistoryFile {
    id: String,
    dir: PathBuf,
    path: PathBuf,
    conn: Connection,
    patience: Arc<Patience>,
}

impl HistoryFile {
    pub fn id(&self) -> &str {
        &self.id
    }

    fn run<T>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<T, Kind>,
    ) -> Result<T, HistoryError> {
        self.patience.restart();
        body(self).map_err(|kind| HistoryError::new(&self.id, error::refine(&self.conn, kind)))
    }

    /// Adds the given files as a new version, or answers `Unchanged` when they equal the newest
    /// one. The newest version is read back in full first: over a damaged one nothing is saved.
    pub fn save(
        &mut self,
        input: &DataInput<'_>,
        limits: &DataLimits,
        facts: &VersionFacts,
    ) -> Result<SaveReport, HistoryError> {
        self.save_with(SaveRules::default(), input, limits, facts)
    }

    /// [`save`](Self::save) under the caller's [`SaveRules`].
    pub fn save_with(
        &mut self,
        rules: SaveRules<'_>,
        input: &DataInput<'_>,
        limits: &DataLimits,
        facts: &VersionFacts,
    ) -> Result<SaveReport, HistoryError> {
        self.run(|h| {
            let tx = h
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .at("save")?;
            let newest = newest_number(&tx)?;
            if rules.base.is_some_and(|base| base != newest) {
                return Err(Kind::Moved { newest });
            }
            let (newest, base) = load_newest(&tx)?;
            let number = newest.number + 1;
            let (changed, left_out, read) = add_version(&tx, number, &base, input, limits, facts)?;
            let outcome = if changed {
                // Dropping the transaction takes the version back.
                if !rules.last_question.is_none_or(|ask| ask(number)) {
                    return Err(Kind::GivenUp);
                }
                tx.commit().at("save")?;
                SaveOutcome::Added(number)
            } else {
                tx.rollback().at("save")?;
                // A killed save may have left the removal of its journal unforced.
                disk::sync(&h.dir, Step::SyncFolder)?;
                SaveOutcome::Unchanged(newest.number)
            };
            Ok(SaveReport {
                outcome,
                left_out,
                read,
            })
        })
    }

    /// Every kept version's record, highest number first. Reads no block.
    pub fn versions(&mut self) -> Result<Vec<Version>, HistoryError> {
        self.run(|h| {
            let rows = version_rows(&h.conn)?;
            Ok(rows.into_iter().rev().map(|(version, _)| version).collect())
        })
    }

    /// The newest version's record. Reads no block.
    pub fn newest(&mut self) -> Result<Version, HistoryError> {
        self.run(|h| {
            let tx = h.conn.transaction().at("read a version")?;
            let number = newest_number(&tx)?;
            let sql = format!("SELECT {VERSION_COLUMNS} FROM version WHERE n = ?1");
            let row = tx
                .query_row(&sql, [to_sql(number)?], version_row)
                .at("read a version")?;
            let (version, _) = row.ok_or_else(|| Kind::damaged("read a version"))?;
            Ok(version)
        })
    }

    /// A kept version's record and its files in path order, checked against the version's
    /// checksum. Reads no block.
    pub fn files(&mut self, number: u64) -> Result<(Version, Vec<VersionFile>), HistoryError> {
        self.run(|h| {
            let tx = h.conn.transaction().at("read a version")?;
            let (version, content) = load_version(&tx, number)?;
            let files = content.into_iter().map(|(path, f)| VersionFile {
                path,
                size: f.size,
                mode: f.mode,
            });
            Ok((version, files.collect()))
        })
    }

    /// One file of a kept version, every block checked. `None` when that version has no such
    /// file, `OverBytes` when it is larger than `max_bytes`.
    pub fn read_file(
        &mut self,
        number: u64,
        path: &str,
        max_bytes: u64,
    ) -> Result<Option<Vec<u8>>, HistoryError> {
        self.run(|h| {
            let tx = h.conn.transaction().at("read a version")?;
            let (_, content) = load_version(&tx, number)?;
            let Some(file) = content.get(path) else {
                return Ok(None);
            };
            if file.size > max_bytes {
                return Err(Kind::OverBytes { limit: max_bytes });
            }
            let mut out = Vec::with_capacity(usize::try_from(file.size).unwrap_or_default());
            read_blocks(&tx, number, file, &mut |bytes| {
                out.extend_from_slice(bytes);
                Ok(())
            })?;
            Ok(Some(out))
        })
    }

    /// Writes the files of a kept version to `target`, which must not exist yet and appears only
    /// when the version is complete and checked.
    pub fn rebuild(&mut self, number: u64, target: &Path) -> Result<Version, HistoryError> {
        self.run(|h| {
            if std::fs::symlink_metadata(target).is_ok() {
                return Err(Kind::TargetExists);
            }
            let tx = h.conn.transaction().at("read a version")?;
            let (version, content) = load_version(&tx, number)?;
            let unfinished = Unfinished::beside(target)?;
            let mut writer = disk::TargetWriter::new(unfinished.path())?;
            for (path, file) in &content {
                let mut out = writer.create(path, file.mode)?;
                read_blocks(&tx, number, file, &mut |bytes| {
                    disk::step(Step::WriteTarget)
                        .and_then(|()| out.write_all(bytes))
                        .map_err(|e| Kind::io("write a rebuilt file", &e))
                })?;
            }
            unfinished.publish(target)?;
            Ok(version)
        })
    }

    /// Removes the versions that [`kept_versions`] does not choose at `now_ms`, then the oldest
    /// ones until the file is at most `max_bytes`. The newest version always stays, and the size
    /// limit leaves the newest two.
    ///
    /// It trusts `now_ms`: a clock that is wrong removes versions too early. The daily clean-up
    /// uses [`thin_listed`](Self::thin_listed).
    pub fn thin(&mut self, now_ms: i64, max_bytes: u64) -> Result<ThinReport, HistoryError> {
        self.thin_by(|conn| {
            let rules = thin::Rules {
                now_ms,
                may_go: None,
                max_bytes,
            };
            thin::thin(conn, &rules)
        })
    }

    /// [`thin`](Self::thin) that removes by age only versions on the caller's list. One that is
    /// not on it, or was saved since the list was made, stays. The size limit ignores the list.
    pub fn thin_listed(
        &mut self,
        now_ms: i64,
        max_bytes: u64,
        may_go: &BTreeSet<u64>,
    ) -> Result<ThinReport, HistoryError> {
        self.thin_by(|conn| {
            let rules = thin::Rules {
                now_ms,
                may_go: Some(may_go),
                max_bytes,
            };
            thin::thin(conn, &rules)
        })
    }

    /// Removes the oldest versions of a history that is over `limit` until it is at most `aim`.
    /// When that can't be reached it stops as soon as the file fits `limit`, or only the newest
    /// two are left. No version goes because of its age.
    pub fn trim(&mut self, limit: u64, aim: u64) -> Result<ThinReport, HistoryError> {
        self.thin_by(|conn| thin::trim(conn, limit, aim))
    }

    fn thin_by(
        &mut self,
        thin: impl FnOnce(&mut Connection) -> Result<Vec<u64>, Kind>,
    ) -> Result<ThinReport, HistoryError> {
        self.run(|h| {
            let removed = thin(&mut h.conn)?;
            cut_tail(&mut h.conn, &h.path, !removed.is_empty())?;
            if removed.is_empty() {
                disk::sync(&h.dir, Step::SyncFolder)?;
            }
            let file_bytes = std::fs::metadata(&h.path)
                .map_err(|e| Kind::io("measure", &e))?
                .len();
            Ok(ThinReport {
                removed,
                file_bytes,
            })
        })
    }

    /// Reads every block of the newest version and checks it.
    pub fn check_newest(&mut self) -> Result<Version, HistoryError> {
        self.run(|h| {
            let tx = h.conn.transaction().at("check the newest version")?;
            Ok(load_newest(&tx)?.0)
        })
    }
}
