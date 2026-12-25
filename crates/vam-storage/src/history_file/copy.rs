//! Reads a history for a copy elsewhere, in short steps (DS-R619, DS-R621, DS-R633).
//!
//! A big history takes seconds to read, and a save waits while anybody reads. So every step here
//! holds the file for a moment only. In between, someone may add versions, which doesn't matter,
//! or take some away, which ends the reading with [`CopyReadError::Changed`].
//!
//! Nothing here writes to the history.
//!
//! Spec: `spec/features/data-sets/6-copies-elsewhere.md`.

use std::collections::{HashMap, HashSet};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

use super::error::{self, At, Kind};
use super::thin::{FileRow, PlaceRow, Rows};
use super::{
    from_sql, sha256, to_sql, version_rows, HistoryError, HistoryFile, Sha, Version, VersionDigest,
    BLOCK_BYTES,
};

/// How long one step reads before it lets the file go. The rule is 100 ms.
const STEP_TIME: Duration = Duration::from_millis(25);
/// The pause between two steps, in which a waiting save gets the file.
const PAUSE: Duration = Duration::from_millis(1);
const STEP: &str = "read for a copy";

/// A kept version and its checksum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummedVersion {
    pub version: Version,
    pub checksum: [u8; 32],
}

/// Takes the records of a piece, in the order they have in it.
pub trait CopySink {
    fn version(&mut self, version: &SummedVersion) -> io::Result<()>;
    /// `state` is size and rights, or `None` for "gone from this version on".
    fn file(&mut self, path: &str, from: u64, state: Option<(u64, u32)>) -> io::Result<()>;
    /// `block` is the checksum of the block that sits at `idx` from version `from` on.
    fn place(&mut self, path: &str, idx: u64, from: u64, block: &[u8; 32]) -> io::Result<()>;
    /// The bytes of a block that a later `place` names and no earlier piece holds.
    fn block(&mut self, bytes: &[u8]) -> io::Result<()>;
}

#[derive(Debug, Error)]
pub enum CopyReadError {
    #[error(transparent)]
    History(#[from] HistoryError),
    /// Versions up to the copied one went away meanwhile. Reading again later helps.
    #[error("the history changed while it was read")]
    Changed,
    #[error("the piece could not be written")]
    Sink(#[source] io::Error),
}

/// How large pieces get.
#[derive(Debug, Clone, Copy)]
pub struct PieceLimits {
    /// A new piece starts at the next version after so many bytes.
    pub piece_bytes: u64,
    /// A version with more new bytes than this isn't copied.
    pub version_bytes: u64,
}

impl Default for PieceLimits {
    fn default() -> Self {
        Self {
            piece_bytes: 1 << 30,
            version_bytes: 4 << 30,
        }
    }
}

/// What to send next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Everything after version `from`, up to `to`.
    Piece {
        from: u64,
        to: u64,
    },
    /// The next version is too large. So many versions stay behind.
    TooLarge {
        left: u64,
    },
    Done,
}

/// What a copy that reaches a version needs next (DS-R619).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Nothing,
    /// The versions after the copied one.
    Newer,
    /// Everything: there is no copy, or the copied version left the history, and with it perhaps
    /// the row that says a file is gone.
    Full,
    /// The history is older than the copy, or another one. The copy must stay as it is.
    WentBack,
}

/// `copied` is the version that the copy reaches, with its checksum. `kept` are all versions of
/// the history, lowest number first.
pub fn due(copied: Option<(u64, [u8; 32])>, kept: &[SummedVersion]) -> Due {
    let Some((to, checksum)) = copied else {
        return Due::Full;
    };
    let newest = kept.last().map_or(0, |v| v.version.number);
    match kept.iter().find(|v| v.version.number == to) {
        Some(v) if v.checksum != checksum => Due::WentBack,
        Some(_) if newest == to => Due::Nothing,
        Some(_) => Due::Newer,
        None if newest > to => Due::Full,
        None => Due::WentBack,
    }
}

/// The versions after a given one, read and checked, to be written as pieces.
pub struct CopySource<'h> {
    history: &'h mut HistoryFile,
    /// All kept versions up to the newest one when the reading began.
    versions: Vec<SummedVersion>,
    /// What `versions` and the file itself were, looked at again in each step.
    was: Seal,
    rows: Rows,
    /// Places in `rows.files` and `rows.places`, by version.
    files: Vec<usize>,
    places: Vec<usize>,
    /// The version that the last piece reached.
    at: u64,
    /// The blocks that earlier pieces hold.
    sent: HashSet<i64>,
    limits: PieceLimits,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seal {
    file: (u64, u64),
    to: u64,
    versions: Sha,
}

impl Seal {
    fn of(conn: &Connection, path: &std::path::Path, to: u64) -> Result<Self, Kind> {
        let file = std::fs::metadata(path).map_err(|e| Kind::io(STEP, &e))?;
        let mut stmt = conn
            .prepare_cached("SELECT n, checksum FROM version WHERE n <= ?1 ORDER BY n")
            .at(STEP)?;
        let mut rows = stmt.query([to_sql(to)?]).at(STEP)?;
        let mut versions = Sha256::new();
        while let Some(r) = rows.next().at(STEP)? {
            versions.update(r.get::<_, i64>(0).at(STEP)?.to_be_bytes());
            versions.update(r.get::<_, Sha>(1).at(STEP)?);
        }
        Ok(Self {
            file: (file.dev(), file.ino()),
            to,
            versions: versions.finalize().into(),
        })
    }
}

impl HistoryFile {
    /// Every kept version with its checksum, lowest number first. Reads no block.
    pub fn sums(&mut self) -> Result<Vec<SummedVersion>, HistoryError> {
        self.run(|h| {
            let rows = version_rows(&h.conn)?;
            let summed = |(version, checksum)| SummedVersion { version, checksum };
            Ok(rows.into_iter().map(summed).collect())
        })
    }

    /// The newest version's number and checksum.
    pub fn newest_sum(&mut self) -> Result<(u64, [u8; 32]), HistoryError> {
        self.run(|h| {
            let row = h
                .conn
                .query_row(
                    "SELECT n, checksum FROM version ORDER BY n DESC LIMIT 1",
                    [],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Sha>(1)?)),
                )
                .optional()
                .at(STEP)?
                .ok_or_else(|| Kind::damaged(STEP))?;
            Ok((from_sql(row.0)?, row.1))
        })
    }

    /// Reads and checks everything after version `from`, or the whole history for 0. The caller
    /// has seen to it that version `from` is still there with the checksum it was copied with.
    pub fn copy_after(
        &mut self,
        from: u64,
        limits: PieceLimits,
    ) -> Result<CopySource<'_>, CopyReadError> {
        let versions = self.sums()?;
        let to = versions.last().map_or(0, |v| v.version.number);
        let was = self.run(|h| Seal::of(&h.conn, &h.path, to))?;
        let rows = read_rows(self, &was)?;

        let new: Vec<(Version, Sha)> = versions
            .iter()
            .filter(|v| v.version.number > from)
            .map(|v| (v.version.clone(), v.checksum))
            .collect();
        if !new.is_empty() {
            self.run(|_| rows.check(&new))?;
        }

        let mut files: Vec<usize> = (0..rows.files.len())
            .filter(|i| rows.files[*i].from > from)
            .collect();
        files.sort_by_key(|i| rows.files[*i].from);
        let mut places: Vec<usize> = (0..rows.places.len())
            .filter(|i| rows.places[*i].from > from)
            .collect();
        places.sort_by_key(|i| rows.places[*i].from);
        // Rows of a version are made with it and never later, so what these name was in the
        // history when version `from` was copied, and went with it.
        let sent = rows
            .places
            .iter()
            .filter(|r| r.from <= from)
            .map(|r| r.block)
            .collect();
        Ok(CopySource {
            history: self,
            versions,
            was,
            rows,
            files,
            places,
            at: from,
            sent,
            limits,
        })
    }
}

impl CopySource<'_> {
    pub fn versions(&self) -> &[SummedVersion] {
        &self.versions
    }

    /// The version that the pieces written so far reach.
    pub fn reached(&self) -> u64 {
        self.at
    }

    pub fn next(&self) -> Next {
        let mut left = self
            .versions
            .iter()
            .map(|v| v.version.number)
            .filter(|n| *n > self.at);
        let mut bytes = 0u64;
        let mut to = None;
        let mut named: HashSet<i64> = HashSet::new();
        let mut place = self.first_place();
        for n in left.by_ref() {
            let mut own = 0u64;
            while let Some(r) = self.places.get(place).map(|i| &self.rows.places[*i]) {
                if r.from > n {
                    break;
                }
                if !self.sent.contains(&r.block) && named.insert(r.block) {
                    own = own.saturating_add(BLOCK_BYTES as u64);
                }
                place += 1;
            }
            if own > self.limits.version_bytes {
                return match to {
                    Some(to) => Next::Piece { from: self.at, to },
                    None => Next::TooLarge {
                        left: 1 + left.count() as u64,
                    },
                };
            }
            to = Some(n);
            bytes = bytes.saturating_add(own);
            if bytes >= self.limits.piece_bytes {
                break;
            }
        }
        match to {
            Some(to) => Next::Piece { from: self.at, to },
            None => Next::Done,
        }
    }

    fn first_place(&self) -> usize {
        self.places
            .partition_point(|i| self.rows.places[*i].from <= self.at)
    }

    /// Writes the records of everything after the last piece, up to version `to`, which
    /// [`next`](Self::next) named.
    pub fn write(&mut self, to: u64, sink: &mut dyn CopySink) -> Result<(), CopyReadError> {
        let from = self.at;
        for v in &self.versions {
            if v.version.number > from && v.version.number <= to {
                sink.version(v).map_err(CopyReadError::Sink)?;
            }
        }
        for r in self.files.iter().map(|i| &self.rows.files[*i]) {
            if r.from > from && r.from <= to {
                sink.file(&self.rows.paths[r.path], r.from, r.state)
                    .map_err(CopyReadError::Sink)?;
            }
        }
        let mut at = self.first_place();
        let end = self
            .places
            .partition_point(|i| self.rows.places[*i].from <= to);
        while at < end {
            // Blocks are read in one step and written after it, so that a slow disk never holds
            // the history.
            let (rows, shas) = (&self.rows, &self.rows.shas);
            let (places, sent) = (&self.places[..end], &mut self.sent);
            let batch = step(self.history, &self.was, |conn, over| {
                let mut read = conn
                    .prepare_cached("SELECT bytes FROM block WHERE id = ?1")
                    .at(STEP)?;
                let mut batch: Vec<(usize, Option<Vec<u8>>)> = Vec::new();
                for i in &places[at..] {
                    let row = &rows.places[*i];
                    let bytes = if sent.contains(&row.block) {
                        None
                    } else {
                        let bytes: Option<Vec<u8>> = read
                            .query_row([row.block], |r| r.get(0))
                            .optional()
                            .at(STEP)?;
                        let good = bytes
                            .filter(|b| b.len() <= BLOCK_BYTES)
                            .filter(|b| shas.get(&row.block) == Some(&sha256(b)));
                        sent.insert(row.block);
                        Some(good.ok_or_else(|| Kind::damaged_version(row.from, STEP))?)
                    };
                    batch.push((*i, bytes));
                    // 8 MiB at most in memory.
                    if over() || batch.len() >= 2048 {
                        break;
                    }
                }
                Ok(batch)
            })?;
            at += batch.len();
            for (i, bytes) in batch {
                if let Some(bytes) = bytes {
                    sink.block(&bytes).map_err(CopyReadError::Sink)?;
                }
                let r = &rows.places[i];
                let sha = shas
                    .get(&r.block)
                    .ok_or_else(|| damaged(&self.history.id, r.from))?;
                sink.place(&rows.paths[r.path], r.idx, r.from, sha)
                    .map_err(CopyReadError::Sink)?;
            }
        }
        self.at = to;
        Ok(())
    }
}

fn damaged(id: &str, version: u64) -> CopyReadError {
    CopyReadError::History(HistoryError::new(id, Kind::damaged_version(version, STEP)))
}

/// One short look into the file. `body` is told by `over()` when its time is used up, and then
/// answers with what it has.
fn step<T>(
    history: &mut HistoryFile,
    was: &Seal,
    body: impl FnOnce(&Connection, &dyn Fn() -> bool) -> Result<T, Kind>,
) -> Result<T, CopyReadError> {
    std::thread::sleep(PAUSE);
    let done = history.run(|h| {
        let path = h.path.clone();
        let tx = h.conn.transaction().at(STEP)?;
        let began = Instant::now();
        if Seal::of(&tx, &path, was.to)? != *was {
            return Ok(None);
        }
        match body(&tx, &|| began.elapsed() >= STEP_TIME) {
            Ok(done) => Ok(Some(done)),
            Err(kind) => Err(error::refine(&tx, kind)),
        }
    })?;
    done.ok_or(CopyReadError::Changed)
}

/// Every row up to version `was.to`, sorted as in the file.
fn read_rows(history: &mut HistoryFile, was: &Seal) -> Result<Rows, CopyReadError> {
    let to = to_sql(was.to).map_err(|kind| HistoryError::new(&history.id, kind))?;
    let mut paths: Vec<String> = Vec::new();
    let mut by_path: HashMap<String, usize> = HashMap::new();
    let mut files: Vec<FileRow> = Vec::new();
    let mut more = true;
    while more {
        let last = files.last().map(|r| (paths[r.path].clone(), r.from));
        more = step(history, was, |conn, over| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT path, from_n, size, mode, gone FROM file
                     WHERE (path, from_n) > (?1, ?2) AND from_n <= ?3 ORDER BY path, from_n",
                )
                .at(STEP)?;
            let (path, from) = last.unwrap_or_default();
            let mut found = stmt.query(params![path, to_sql(from)?, to]).at(STEP)?;
            while let Some(r) = found.next().at(STEP)? {
                let path: String = r.get(0).at(STEP)?;
                if paths.last() != Some(&path) {
                    by_path.insert(path.clone(), paths.len());
                    paths.push(path);
                }
                let gone: i64 = r.get(4).at(STEP)?;
                let state = (from_sql(r.get(2).at(STEP)?)?, r.get(3).at(STEP)?);
                files.push(FileRow {
                    path: paths.len() - 1,
                    from: from_sql(r.get(1).at(STEP)?)?,
                    state: (gone == 0).then_some(state),
                });
                if over() {
                    return Ok(true);
                }
            }
            Ok(false)
        })?;
    }

    let mut places: Vec<PlaceRow> = Vec::new();
    let mut more = true;
    while more {
        let last = places.last().map(|r| (r.path, r.idx, r.from));
        more = step(history, was, |conn, over| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT path, idx, from_n, block_id FROM place
                     WHERE (path, idx, from_n) > (?1, ?2, ?3) AND from_n <= ?4
                     ORDER BY path, idx, from_n",
                )
                .at(STEP)?;
            let (path, idx, from) = last.map_or(("", 0, 0), |(p, i, n)| (paths[p].as_str(), i, n));
            let mut found = stmt
                .query(params![path, to_sql(idx)?, to_sql(from)?, to])
                .at(STEP)?;
            while let Some(r) = found.next().at(STEP)? {
                let name = r.get_ref(0).at(STEP)?.as_str();
                let name = name.map_err(|_| Kind::damaged(STEP))?;
                let path = match places.last() {
                    Some(last) if paths[last.path] == name => last.path,
                    _ => *by_path.get(name).ok_or_else(|| Kind::damaged(STEP))?,
                };
                places.push(PlaceRow {
                    path,
                    idx: from_sql(r.get(1).at(STEP)?)?,
                    from: from_sql(r.get(2).at(STEP)?)?,
                    block: r.get(3).at(STEP)?,
                });
                if over() {
                    return Ok(true);
                }
            }
            Ok(false)
        })?;
    }

    let mut shas: HashMap<i64, Sha> = HashMap::new();
    let mut last = i64::MIN;
    let mut more = true;
    while more {
        more = step(history, was, |conn, over| {
            let mut stmt = conn
                .prepare_cached("SELECT id, sha FROM block WHERE id > ?1 ORDER BY id")
                .at(STEP)?;
            let mut found = stmt.query([last]).at(STEP)?;
            while let Some(r) = found.next().at(STEP)? {
                last = r.get(0).at(STEP)?;
                shas.insert(last, r.get(1).at(STEP)?);
                if over() {
                    return Ok(true);
                }
            }
            Ok(false)
        })?;
    }
    Ok(Rows {
        paths,
        files,
        places,
        shas,
    })
}

/// The checksum of a version with these files, each with the checksums of its blocks, in path
/// order. What a rebuilt version is compared with.
pub(crate) fn checksum_of<'a>(
    version: &Version,
    files: impl Iterator<Item = (&'a str, u64, u32, &'a [Sha])>,
) -> Sha {
    let mut digest = VersionDigest::new(version);
    for (path, size, mode, blocks) in files {
        digest.file(path, size, mode);
        blocks.iter().for_each(|sha| digest.block(sha));
    }
    digest.finish()
}
