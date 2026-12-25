//! Which versions stay, and removing the others with everything only they used.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use super::error::{At, Kind};
use super::{
    block_count, from_sql, load_newest, pragma, put_version, to_sql, version_rows, Sha, Version,
    VersionDigest,
};

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
const STEP: &str = "thin";

/// What a thinning did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinReport {
    /// The numbers of the removed versions, lowest first.
    pub removed: Vec<u64>,
    /// The size of the history file afterwards.
    pub file_bytes: u64,
}

/// The versions that stay at `now_ms`, from pairs of number and time (UTC, milliseconds).
///
/// Up to 24 hours old, or from the future: all. Up to 7 days: the last of each clock hour. Up to
/// 30 days: the last of each clock day. The newest always. "Last" and "newest" go by number, never
/// by time, and an hour or day counts all its versions, whatever their age.
pub fn kept_versions(versions: &[(u64, i64)], now_ms: i64) -> BTreeSet<u64> {
    let last_of = |span: i64| {
        let mut last = BTreeMap::new();
        for &(n, at) in versions {
            let slot = last.entry(at.div_euclid(span)).or_insert(n);
            *slot = n.max(*slot);
        }
        last.into_values().collect::<BTreeSet<u64>>()
    };
    let (of_hour, of_day) = (last_of(HOUR_MS), last_of(DAY_MS));
    let newest = versions.iter().map(|v| v.0).max();
    versions
        .iter()
        .filter(|&&(n, at)| {
            let age = now_ms.saturating_sub(at);
            Some(n) == newest
                || age <= DAY_MS
                || (age <= 7 * DAY_MS && of_hour.contains(&n))
                || (age <= 30 * DAY_MS && of_day.contains(&n))
        })
        .map(|v| v.0)
        .collect()
}

/// How many versions the size limit never touches: a huge bad save must not cost the good version
/// before it (DS-R22).
const ALWAYS_KEPT: usize = 2;

/// What a thinning may take.
pub(super) struct Rules<'a> {
    pub now_ms: i64,
    /// The versions that may go because of their age, on top of what [`kept_versions`] says.
    /// `None` for all of them.
    pub may_go: Option<&'a BTreeSet<u64>>,
    pub max_bytes: u64,
}

/// Thins in one transaction and answers the removed numbers.
pub(super) fn thin(conn: &mut Connection, rules: &Rules<'_>) -> Result<Vec<u64>, Kind> {
    let tx = begin(conn)?;
    let removed = thin_in(&tx, rules)?;
    end(tx, removed)
}

/// Removes the oldest versions of a history over `limit` until it is at most `aim`, or, when that
/// can't be reached, only until it fits `limit` (DS-R416). Looks at no version's age.
pub(super) fn trim(conn: &mut Connection, limit: u64, aim: u64) -> Result<Vec<u64>, Kind> {
    let none = BTreeSet::new();
    let rules = |max_bytes| Rules {
        now_ms: 0,
        may_go: Some(&none),
        max_bytes,
    };
    {
        let tx = begin(conn)?;
        if file_bytes_after_commit(&tx)? <= limit {
            return end(tx, Vec::new());
        }
        let removed = thin_in(&tx, &rules(aim))?;
        if file_bytes_after_commit(&tx)? <= aim {
            return end(tx, removed);
        }
        tx.rollback().at(STEP)?;
    }
    thin(conn, &rules(limit))
}

fn begin(conn: &mut Connection) -> Result<Transaction<'_>, Kind> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .at(STEP)
}

fn end(tx: Transaction<'_>, mut removed: Vec<u64>) -> Result<Vec<u64>, Kind> {
    if removed.is_empty() {
        tx.rollback().at(STEP)?;
    } else {
        tx.commit().at(STEP)?;
    }
    removed.sort_unstable();
    Ok(removed)
}

fn thin_in(tx: &Transaction<'_>, rules: &Rules<'_>) -> Result<Vec<u64>, Kind> {
    load_newest(tx)?;
    let versions = version_rows(tx)?;
    let rows = Rows::load(tx)?;
    rows.check(&versions)?;

    let times: Vec<(u64, i64)> = versions
        .iter()
        .map(|(v, _)| (v.number, v.facts.at_ms))
        .collect();
    let by_table = kept_versions(&times, rules.now_ms);
    let stays =
        |n: &u64| by_table.contains(n) || rules.may_go.is_some_and(|list| !list.contains(n));
    let (kept, mut removed): (Vec<u64>, Vec<u64>) = times.iter().map(|t| t.0).partition(stays);

    for n in &removed {
        delete_version(tx, *n)?;
    }
    let mut uses = rows.last_uses(&kept);
    rows.delete(tx, &uses.remove(&None).unwrap_or_default())?;
    if !removed.is_empty() {
        rows.write_anew(tx, &uses, &versions, &kept)?;
    }
    // Now the size limit: the oldest go first.
    let may_go = kept.len().saturating_sub(ALWAYS_KEPT);
    let mut oldest = 0;
    let mut written = 0;
    while oldest < may_go || written < oldest {
        if file_bytes_after_commit(tx)? <= rules.max_bytes || oldest == may_go {
            if written == oldest {
                break;
            }
            // Writing the rows anew can change the size a little, so look again.
            rows.write_anew(tx, &uses, &versions, &kept[oldest..])?;
            written = oldest;
            continue;
        }
        let n = kept[oldest];
        delete_version(tx, n)?;
        rows.delete(tx, &uses.remove(&Some(n)).unwrap_or_default())?;
        removed.push(n);
        oldest += 1;
    }
    Ok(removed)
}

fn delete_version(tx: &Transaction<'_>, number: u64) -> Result<(), Kind> {
    tx.execute("DELETE FROM version WHERE n = ?1", [to_sql(number)?])
        .at(STEP)?;
    Ok(())
}

pub(super) struct FileRow {
    pub path: usize,
    pub from: u64,
    /// Size and rights, or `None` for "gone from this version on".
    pub state: Option<(u64, u32)>,
}

pub(super) struct PlaceRow {
    pub path: usize,
    pub idx: u64,
    pub from: u64,
    pub block: i64,
}

/// Every row that says what a version holds, sorted as in the file: by path, position, version.
pub(super) struct Rows {
    pub paths: Vec<String>,
    pub files: Vec<FileRow>,
    pub places: Vec<PlaceRow>,
    pub shas: HashMap<i64, Sha>,
}

impl Rows {
    /// Writes a new history: the rows that `kept` need, and nothing else.
    pub(super) fn write_new(
        &self,
        tx: &Transaction<'_>,
        versions: &[(Version, Sha)],
        kept: &[u64],
    ) -> Result<(), Kind> {
        let mut uses = self.last_uses(kept);
        self.delete(tx, &uses.remove(&None).unwrap_or_default())?;
        self.write_anew(tx, &uses, versions, kept)
    }

    pub(super) fn load(tx: &Transaction<'_>) -> Result<Self, Kind> {
        let mut paths: Vec<String> = Vec::new();
        let mut files = Vec::new();
        let mut stmt = tx
            .prepare("SELECT path, from_n, size, mode, gone FROM file ORDER BY path, from_n")
            .at(STEP)?;
        let mut found = stmt.query([]).at(STEP)?;
        while let Some(r) = found.next().at(STEP)? {
            let path: String = r.get(0).at(STEP)?;
            if paths.last() != Some(&path) {
                paths.push(path);
            }
            let gone: i64 = r.get(4).at(STEP)?;
            let state = (from_sql(r.get(2).at(STEP)?)?, r.get(3).at(STEP)?);
            files.push(FileRow {
                path: paths.len() - 1,
                from: from_sql(r.get(1).at(STEP)?)?,
                state: (gone == 0).then_some(state),
            });
        }

        let mut places: Vec<PlaceRow> = Vec::new();
        let mut stmt = tx
            .prepare("SELECT path, idx, from_n, block_id FROM place ORDER BY path, idx, from_n")
            .at(STEP)?;
        let mut found = stmt.query([]).at(STEP)?;
        while let Some(r) = found.next().at(STEP)? {
            let name = r.get_ref(0).at(STEP)?.as_str();
            let name = name.map_err(|_| Kind::damaged(STEP))?;
            let path = match places.last() {
                Some(last) if paths[last.path] == name => last.path,
                _ => paths
                    .binary_search_by(|p| p.as_str().cmp(name))
                    .map_err(|_| Kind::damaged(STEP))?,
            };
            places.push(PlaceRow {
                path,
                idx: from_sql(r.get(1).at(STEP)?)?,
                from: from_sql(r.get(2).at(STEP)?)?,
                block: r.get(3).at(STEP)?,
            });
        }

        let mut stmt = tx.prepare("SELECT id, sha FROM block").at(STEP)?;
        let shas = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .at(STEP)?
            .collect::<rusqlite::Result<_>>()
            .at(STEP)?;
        Ok(Self {
            paths,
            files,
            places,
            shas,
        })
    }

    /// Checks every version's checksum, so that no wrong time or row decides what goes. Plays the
    /// rows back version by version instead of asking SQLite for each version anew.
    pub(super) fn check(&self, versions: &[(Version, Sha)]) -> Result<(), Kind> {
        let mut files: Vec<&FileRow> = self.files.iter().collect();
        let mut places: Vec<&PlaceRow> = self.places.iter().collect();
        files.sort_by_key(|r| r.from);
        places.sort_by_key(|r| r.from);
        let (mut files, mut places) = (files.into_iter().peekable(), places.into_iter().peekable());

        // A sound file has a row for every position below its highest one, so a position past the
        // number of rows is damage. This also bounds the memory that a wrong number can take.
        let mut place_rows = vec![0u64; self.paths.len()];
        for r in &self.places {
            place_rows[r.path] += 1;
        }
        let mut state: Vec<Option<(u64, u32)>> = vec![None; self.paths.len()];
        let mut blocks: Vec<Vec<Option<&Sha>>> = vec![Vec::new(); self.paths.len()];
        for (version, checksum) in versions {
            let n = version.number;
            let damaged = || Kind::damaged_version(n, STEP);
            while let Some(r) = files.next_if(|r| r.from <= n) {
                state[r.path] = r.state;
            }
            while let Some(r) = places.next_if(|r| r.from <= n) {
                if r.idx >= place_rows[r.path] {
                    return Err(damaged());
                }
                let at = r.idx as usize;
                let list = &mut blocks[r.path];
                if list.len() <= at {
                    list.resize(at + 1, None);
                }
                list[at] = self.shas.get(&r.block);
            }
            let mut digest = VersionDigest::new(version);
            for (path, state) in state.iter().enumerate() {
                let Some((size, mode)) = *state else { continue };
                digest.file(&self.paths[path], size, mode);
                let count = usize::try_from(block_count(size)).map_err(|_| damaged())?;
                let used = blocks[path].get(..count).ok_or_else(damaged)?;
                for sha in used {
                    digest.block(sha.ok_or_else(damaged)?);
                }
            }
            if digest.finish() != *checksum {
                return Err(damaged());
            }
        }
        // A row from a version that never was.
        if files.next().is_some() || places.next().is_some() {
            return Err(Kind::damaged(STEP));
        }
        Ok(())
    }

    /// For every row, the highest kept version that needs it, or `None` when none does.
    fn last_uses(&self, kept: &[u64]) -> LastUses {
        // The highest kept version in `from..to`.
        let last_in = |from: u64, to: u64| {
            let at = kept.partition_point(|n| *n < to);
            at.checked_sub(1).map(|i| kept[i]).filter(|n| *n >= from)
        };
        let mut uses = LastUses::default();

        let mut rows_of: Vec<std::ops::Range<usize>> = vec![0..0; self.paths.len()];
        let mut at = 0;
        for rows in self.files.chunk_by(|a, b| a.path == b.path) {
            rows_of[rows[0].path] = at..at + rows.len();
            at += rows.len();
            // The highest version that needs an older row with content.
            let mut older: Option<u64> = None;
            for (i, r) in rows.iter().enumerate() {
                let to = rows.get(i + 1).map_or(u64::MAX, |next| next.from);
                let own = last_in(r.from, to);
                let last = if r.state.is_some() {
                    older = older.max(own);
                    own
                } else {
                    // "Gone" matters only while an older row would otherwise show through.
                    own.min(older)
                };
                uses.entry(last)
                    .or_default()
                    .files
                    .push(at - rows.len() + i);
            }
        }

        // In order of id, so that the same history always thins to the same file.
        let mut blocks: BTreeMap<i64, Option<u64>> =
            self.shas.keys().map(|id| (*id, None)).collect();
        let mut at = 0;
        for rows in self
            .places
            .chunk_by(|a, b| a.path == b.path && a.idx == b.idx)
        {
            let files = &self.files[rows_of[rows[0].path].clone()];
            for (i, r) in rows.iter().enumerate() {
                let to = rows.get(i + 1).map_or(u64::MAX, |next| next.from);
                // The file's states while this block was in place, latest first.
                let mut last = None;
                let end = files.partition_point(|f| f.from < to);
                for (j, f) in files[..end].iter().enumerate().rev() {
                    let until = files.get(j + 1).map_or(u64::MAX, |next| next.from);
                    if until <= r.from {
                        break;
                    }
                    if f.state.is_some_and(|(size, _)| r.idx < block_count(size)) {
                        last = last_in(f.from.max(r.from), until.min(to));
                        if last.is_some() {
                            break;
                        }
                    }
                }
                let block = blocks.entry(r.block).or_default();
                *block = (*block).max(last);
                uses.entry(last).or_default().places.push(at + i);
            }
            at += rows.len();
        }
        for (id, last) in blocks {
            uses.entry(last).or_default().blocks.push(id);
        }
        uses
    }

    fn delete(&self, tx: &Transaction<'_>, useless: &RowSet) -> Result<(), Kind> {
        let prepare = |sql| tx.prepare_cached(sql).at(STEP);
        let mut file = prepare("DELETE FROM file WHERE path = ?1 AND from_n = ?2")?;
        let mut place = prepare("DELETE FROM place WHERE path = ?1 AND idx = ?2 AND from_n = ?3")?;
        let mut block = prepare("DELETE FROM block WHERE id = ?1")?;
        for r in useless.files.iter().map(|i| &self.files[*i]) {
            file.execute(params![self.paths[r.path], to_sql(r.from)?])
                .at(STEP)?;
        }
        for r in useless.places.iter().map(|i| &self.places[*i]) {
            place
                .execute(params![self.paths[r.path], to_sql(r.idx)?, to_sql(r.from)?])
                .at(STEP)?;
        }
        for id in &useless.blocks {
            block.execute([id]).at(STEP)?;
        }
        Ok(())
    }

    /// Clears the tables of small rows and writes the rows that kept versions need again, in
    /// order. SQLite wipes the old pages, and with them every stale copy of a removed row.
    fn write_anew(
        &self,
        tx: &Transaction<'_>,
        uses: &LastUses,
        versions: &[(Version, Sha)],
        kept: &[u64],
    ) -> Result<(), Kind> {
        // Without a WHERE, SQLite frees whole pages instead of taking out row by row.
        tx.execute_batch("DELETE FROM version; DELETE FROM file; DELETE FROM place;")
            .at(STEP)?;
        for (version, checksum) in versions {
            if kept.binary_search(&version.number).is_ok() {
                put_version(tx, version, checksum)?;
            }
        }
        let sorted = |rows_of: fn(&RowSet) -> &Vec<usize>| {
            let mut all: Vec<usize> = uses.values().flat_map(rows_of).copied().collect();
            all.sort_unstable();
            all
        };
        let mut file = tx
            .prepare_cached(
                "INSERT INTO file(path, from_n, size, mode, gone) VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .at(STEP)?;
        for r in sorted(|s| &s.files).into_iter().map(|i| &self.files[i]) {
            let (size, mode) = r.state.unwrap_or_default();
            let gone = i64::from(r.state.is_none());
            file.execute(params![
                self.paths[r.path],
                to_sql(r.from)?,
                to_sql(size)?,
                mode,
                gone
            ])
            .at(STEP)?;
        }
        let mut place = tx
            .prepare_cached(
                "INSERT INTO place(path, idx, from_n, block_id) VALUES (?1, ?2, ?3, ?4)",
            )
            .at(STEP)?;
        for r in sorted(|s| &s.places).into_iter().map(|i| &self.places[i]) {
            place
                .execute(params![
                    self.paths[r.path],
                    to_sql(r.idx)?,
                    to_sql(r.from)?,
                    r.block
                ])
                .at(STEP)?;
        }
        Ok(())
    }
}

/// Rows by the version whose removal makes them useless; `None` holds those that already are.
type LastUses = BTreeMap<Option<u64>, RowSet>;

/// Rows, as their place in [`Rows::files`] and [`Rows::places`], and blocks by id.
#[derive(Default)]
struct RowSet {
    files: Vec<usize>,
    places: Vec<usize>,
    blocks: Vec<i64>,
}

/// The size the file will have when this transaction commits. With `auto_vacuum=FULL` SQLite drops
/// the free pages, and the map pages they needed, only at the commit (`finalDbSize` in btree.c).
pub(super) fn file_bytes_after_commit(tx: &Transaction<'_>) -> Result<u64, Kind> {
    let pages = pragma(tx, "page_count")?;
    let free = pragma(tx, "freelist_count")?;
    let page_size = pragma(tx, "page_size")?;
    // One map page describes the `per_map` pages after it; the first is page 2. The page at 1 GiB,
    // where SQLite takes its locks, is never used.
    let per_map = page_size / 5;
    let lock_page = (1i64 << 30) / page_size + 1;
    let map_page_of = |page: i64| {
        let map = (page - 2) / (per_map + 1) * (per_map + 1) + 2;
        map + i64::from(map == lock_page)
    };
    let mut last = pages;
    if free > 0 {
        let maps = (free - pages + map_page_of(pages) + per_map) / per_map;
        last = pages - free - maps;
        if pages > lock_page && last < lock_page {
            last -= 1;
        }
        while last > 1 && (map_page_of(last) == last || last == lock_page) {
            last -= 1;
        }
    }
    from_sql(last.saturating_mul(page_size))
}
