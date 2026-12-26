//! Going back to a kept version, and emptying a history (DS-R313 to DS-R315, DS-R323, DS-R324).

use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use super::disk::{self, Step};
use super::error::{At, Kind};
use super::{
    add_empty_version, begin_file, check_id, connect, cut_tail, from_sql, load_newest,
    load_version, newest_number, put_version, read_blocks, to_sql, Content, HistoryError,
    HistoryFile, HistoryStore, Name, Patience, SaveOutcome, Version, VersionDigest, VersionFacts,
};

/// A number above this was never given out: a damaged file gave it.
const MAX_NUMBER: u64 = 1 << 53;

/// What emptying a history did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cleared {
    /// The number of the one, empty version.
    pub version: u64,
    /// The highest number there was, if one could be read.
    pub before: Option<u64>,
    /// It held one empty version already, and nothing was written.
    pub unchanged: bool,
    /// The file could not be emptied, and a new one took its place.
    pub replaced: bool,
}

impl HistoryFile {
    /// Adds a version with exactly the files of the kept version `number`, or answers `Unchanged`
    /// when the newest one has them already. Both are read back in full first. No block is stored
    /// again.
    pub fn go_back(
        &mut self,
        number: u64,
        facts: &VersionFacts,
    ) -> Result<SaveOutcome, HistoryError> {
        const STEP: &str = "go back";
        self.run(|h| {
            let tx = h
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .at(STEP)?;
            let (_, old) = load_version(&tx, number)?;
            for file in old.values() {
                read_blocks(&tx, number, file, &mut |_| Ok(()))?;
            }
            let (newest, now) = load_newest(&tx)?;
            if same_files(&old, &now) {
                tx.rollback().at(STEP)?;
                disk::sync(&h.dir, Step::SyncFolder)?;
                return Ok(SaveOutcome::Unchanged(newest.number));
            }
            let next = newest.number + 1;
            add_old_files(&tx, next, &old, &now, facts)?;
            tx.commit().at(STEP)?;
            Ok(SaveOutcome::Added(next))
        })
    }

    /// Whether both versions are whole and hold the same files, and whether they are kept at all.
    /// What [`go_back`](Self::go_back) would find; writes nothing.
    pub fn check_go_back(&mut self, number: u64) -> Result<SaveOutcome, HistoryError> {
        self.run(|h| {
            let tx = h.conn.transaction().at("read a version")?;
            let (_, old) = load_version(&tx, number)?;
            for file in old.values() {
                read_blocks(&tx, number, file, &mut |_| Ok(()))?;
            }
            let (newest, now) = load_newest(&tx)?;
            Ok(match same_files(&old, &now) {
                true => SaveOutcome::Unchanged(newest.number),
                false => SaveOutcome::Added(newest.number + 1),
            })
        })
    }

    fn empty(&mut self, facts: &VersionFacts) -> Result<Cleared, HistoryError> {
        const STEP: &str = "empty the history";
        self.run(|h| {
            // Also when it is empty already: a delete that was killed may have left its bytes, or
            // a journal that SQLite had only begun. SQLite takes such a journal away at the end of
            // the next write.
            newest_number(&h.conn)?;
            let begun = disk::has_journal(&h.path);
            cut_tail(&mut h.conn, &h.path, begun)?;
            let tx = h
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .at(STEP)?;
            let before = newest_number(&tx)?;
            if is_one_empty_version(&tx)? {
                load_newest(&tx)?;
                tx.rollback().at(STEP)?;
                disk::sync(&h.dir, Step::SyncFolder)?;
                return Ok(Cleared {
                    version: before,
                    before: Some(before),
                    unchanged: true,
                    replaced: false,
                });
            }
            let version = highest(&tx).unwrap_or(before).max(before) + 1;
            // Without a WHERE, SQLite frees whole pages, and wipes them.
            tx.execute_batch(
                "DELETE FROM version; DELETE FROM file; DELETE FROM place; DELETE FROM block;",
            )
            .at(STEP)?;
            add_empty_version(&tx, version, facts)?;
            // A page that no table reaches any more would keep its bytes.
            let sound: String = tx
                .query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))
                .at(STEP)?;
            if sound != "ok" {
                return Err(Kind::damaged(STEP));
            }
            tx.commit().at(STEP)?;
            cut_tail(&mut h.conn, &h.path, true)?;
            Ok(Cleared {
                version,
                before: Some(before),
                unchanged: false,
                replaced: false,
            })
        })
    }
}

impl HistoryStore {
    /// Takes every version out of a history and leaves one empty version with the next number, in
    /// one step. A history that is missing, damaged, too new, or can't be emptied for want of
    /// space gets a new file in its place, whose version has at least the number 2.
    pub fn clear(
        &self,
        id: &str,
        facts: &VersionFacts,
        wait: std::time::Duration,
    ) -> Result<Cleared, HistoryError> {
        let emptied = self.open(id, wait).and_then(|mut h| h.empty(facts));
        match emptied {
            Err(e) if must_be_replaced(&e.kind) => {}
            done => return done,
        }
        self.replace(id, facts, wait)
            .map_err(|kind| HistoryError::new(id, kind))
    }

    fn replace(
        &self,
        id: &str,
        facts: &VersionFacts,
        wait: std::time::Duration,
    ) -> Result<Cleared, Kind> {
        check_id(id)?;
        let patience = Patience::new(wait);
        let path = self.layout.data_set_path(id);
        let before = match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => connect(&path, &patience).ok().and_then(|c| highest(&c)),
            Ok(m) if m.is_dir() => return Err(Kind::damaged("replace the history")),
            _ => None,
        };
        let version = before.unwrap_or(1).max(1) + 1;
        self.make_file(id, &patience, Name::Replace, |conn| {
            begin_file(conn, |tx| add_empty_version(tx, version, facts))
        })?;
        Ok(Cleared {
            version,
            before,
            unchanged: false,
            replaced: true,
        })
    }

    /// Removes a history for good, with its journal and what was set aside. Doing it twice is
    /// fine. The caller makes sure that nobody writes to it.
    pub fn remove(&self, id: &str, wait: std::time::Duration) -> Result<(), HistoryError> {
        let remove = || {
            check_id(id)?;
            disk::remove_history(&self.layout.data_set_path(id))?;
            self.remove_leftovers_inner(id, wait)
        };
        remove().map_err(|kind| HistoryError::new(id, kind))
    }

    /// Removes the histories of this id that were set aside, and unfinished new ones.
    pub fn remove_leftovers(
        &self,
        id: &str,
        wait: std::time::Duration,
    ) -> Result<(), HistoryError> {
        self.remove_leftovers_inner(id, wait)
            .map_err(|kind| HistoryError::new(id, kind))
    }

    fn remove_leftovers_inner(&self, id: &str, wait: std::time::Duration) -> Result<(), Kind> {
        check_id(id)?;
        let dir = self.layout.data_sets_dir();
        if !dir.exists() {
            return Ok(());
        }
        disk::remove_leftovers(&dir, id, &Patience::new(wait))?;
        disk::sync(&dir, Step::SyncFolder)
    }

    /// The size of the history file on disk.
    pub fn file_bytes(&self, id: &str) -> Option<u64> {
        check_id(id).ok()?;
        let meta = std::fs::symlink_metadata(self.layout.data_set_path(id)).ok()?;
        Some(meta.len())
    }
}

fn must_be_replaced(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::NotFound | Kind::NewerFormat { .. } | Kind::Damaged { .. } | Kind::DiskFull { .. }
    )
}

/// The highest number any row names, as far as the file can be read.
fn highest(conn: &Connection) -> Option<u64> {
    let max = |sql: &str| {
        let n: Option<i64> = conn.query_row(sql, [], |r| r.get(0)).ok()?;
        from_sql(n?).ok().filter(|n| *n < MAX_NUMBER)
    };
    [
        "SELECT max(n) FROM version",
        "SELECT max(from_n) FROM file",
        "SELECT max(from_n) FROM place",
    ]
    .into_iter()
    .filter_map(max)
    .max()
}

/// Nothing but one version without files.
fn is_one_empty_version(conn: &Connection) -> Result<bool, Kind> {
    conn.query_row(
        "SELECT (SELECT count(*) FROM version) = 1
            AND NOT EXISTS (SELECT 1 FROM file) AND NOT EXISTS (SELECT 1 FROM place)
            AND NOT EXISTS (SELECT 1 FROM block)",
        [],
        |r| r.get(0),
    )
    .at("empty the history")
}

fn same_files(a: &Content, b: &Content) -> bool {
    let same = |((path_a, a), (path_b, b)): ((&String, &_), (&String, &_))| {
        let (a, b): (&super::FileState, &super::FileState) = (a, b);
        path_a == path_b
            && (a.size, a.mode) == (b.size, b.mode)
            && a.blocks
                .iter()
                .map(|b| b.sha)
                .eq(b.blocks.iter().map(|b| b.sha))
    };
    a.len() == b.len() && a.iter().zip(b).all(same)
}

/// Writes version `number` with the files `old`, on top of the newest ones, `now`.
fn add_old_files(
    tx: &Transaction<'_>,
    number: u64,
    old: &Content,
    now: &Content,
    facts: &VersionFacts,
) -> Result<(), Kind> {
    const STEP: &str = "go back";
    let n = to_sql(number)?;
    let mut put_place = tx
        .prepare("INSERT INTO place(path, idx, from_n, block_id) VALUES (?1, ?2, ?3, ?4)")
        .at(STEP)?;
    let mut put_file = tx
        .prepare("INSERT INTO file(path, from_n, size, mode, gone) VALUES (?1, ?2, ?3, ?4, ?5)")
        .at(STEP)?;
    for (path, file) in old {
        let newest = now.get(path);
        for (idx, block) in file.blocks.iter().enumerate() {
            let there = newest.and_then(|f| f.blocks.get(idx));
            if there.is_none_or(|b| b.sha != block.sha) {
                put_place
                    .execute(params![path, idx as i64, n, block.id])
                    .at(STEP)?;
            }
        }
        if newest.map(|f| (f.size, f.mode)) != Some((file.size, file.mode)) {
            put_file
                .execute(params![path, n, to_sql(file.size)?, file.mode, 0])
                .at(STEP)?;
        }
    }
    for path in now.keys().filter(|path| !old.contains_key(*path)) {
        put_file.execute(params![path, n, 0, 0, 1]).at(STEP)?;
    }
    let version = Version {
        number,
        facts: facts.clone(),
        total_bytes: old.values().map(|f| f.size).sum(),
    };
    put_version(tx, &version, &VersionDigest::of(&version, old))
}
