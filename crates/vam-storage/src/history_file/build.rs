//! Makes a history out of rows and blocks that came from elsewhere: the restore of a copy
//! (DS-R709, DS-R710).
//!
//! Only the rows that a listed version needs are kept, by the rule of a thinning, so what was
//! thinned out of the source doesn't come back. Then the file is read back in full: every block
//! and every version's checksum. Without that it never gets its name.
//!
//! Spec: `spec/features/data-sets/7-bringing-back.md`.

use std::collections::HashMap;

use rusqlite::{params, Transaction};

use super::copy::SummedVersion;
use super::error::At;
use super::thin::{FileRow, PlaceRow, Rows};
use super::{
    begin_file, load_newest, pad_len, sha256, version_rows, HistoryError, HistoryStore, Kind, Name,
    Patience, Sha, LEAD_BYTES,
};

const STEP: &str = "build a history";

pub type SizeAndRights = (u64, u32);

/// The versions a new history gets, and the rows they are made of. Rows that no version needs may
/// be among them.
#[derive(Debug, Default)]
pub struct NewHistory {
    /// Lowest number first.
    pub versions: Vec<SummedVersion>,
    /// Path, the version it holds from, and size and rights or `None` for "gone".
    pub files: Vec<(String, u64, Option<SizeAndRights>)>,
    /// Path, position, the version it holds from, and the block's checksum.
    pub places: Vec<(String, u64, u64, Sha)>,
}

/// Takes the blocks of a new history as they come.
pub struct BlockWriter<'t> {
    tx: &'t Transaction<'t>,
    ids: HashMap<Sha, i64>,
}

impl BlockWriter<'_> {
    /// Stores a block, once.
    pub fn put(&mut self, sha: &Sha, bytes: &[u8]) -> Result<(), rusqlite::Error> {
        if self.ids.contains_key(sha) {
            return Ok(());
        }
        let mut put = self.tx.prepare_cached(
            "INSERT INTO block(lead, sha, bytes, pad) VALUES (?1, ?2, ?3, zeroblob(?4))",
        )?;
        let pad = i64::try_from(pad_len(bytes.len())).unwrap_or_default();
        put.execute(params![[0u8; LEAD_BYTES], sha, bytes, pad])?;
        self.ids.insert(*sha, self.tx.last_insert_rowid());
        Ok(())
    }
}

/// Why a history could not be built.
#[derive(Debug)]
pub enum BuildError<E> {
    /// What the caller's own reading said.
    Source(E),
    /// Writing here failed, or what was written doesn't read back as it should.
    History(HistoryError),
}

impl HistoryStore {
    /// Makes the history `id`. `fill` hands over the blocks and answers the rest. Nothing has the
    /// name of a history until all of it was read back.
    pub fn build<E>(
        &self,
        id: &str,
        fill: impl FnOnce(&mut BlockWriter<'_>) -> Result<NewHistory, E>,
    ) -> Result<(), BuildError<E>> {
        super::check_id(id).map_err(|kind| BuildError::History(HistoryError::new(id, kind)))?;
        let mut source = None;
        let patience = Patience::new(std::time::Duration::from_secs(5));
        let made = self.make_file(id, &patience, Name::Free, |conn| {
            begin_file(conn, |tx| {
                let mut blocks = BlockWriter {
                    tx,
                    ids: HashMap::new(),
                };
                let new = match fill(&mut blocks) {
                    Ok(new) => new,
                    Err(e) => {
                        source = Some(e);
                        return Err(Kind::GivenUp);
                    }
                };
                write_rows(tx, new, &blocks.ids)
            })?;
            let tx = conn.transaction().at(STEP)?;
            check_all(&tx)
        });
        match (made, source) {
            (_, Some(e)) => Err(BuildError::Source(e)),
            (Err(kind), None) => Err(BuildError::History(HistoryError::new(id, kind))),
            (Ok(()), None) => Ok(()),
        }
    }
}

fn write_rows(tx: &Transaction<'_>, new: NewHistory, ids: &HashMap<Sha, i64>) -> Result<(), Kind> {
    let damaged = || Kind::damaged(STEP);
    let kept: Vec<u64> = new.versions.iter().map(|v| v.version.number).collect();
    let newest = *kept.last().ok_or_else(damaged)?;
    // What comes after the last version that came back is not a part of it.
    let mut files = new.files;
    files.retain(|row| row.1 <= newest);
    files.sort_unstable_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    let mut places = new.places;
    places.retain(|row| row.2 <= newest);
    places.sort_unstable_by(|a, b| (&a.0, a.1, a.2).cmp(&(&b.0, b.1, b.2)));

    let mut paths: Vec<String> = files.iter().map(|row| row.0.clone()).collect();
    paths.dedup();
    let path_of = |path: &str| {
        let at = paths.binary_search_by(|p| p.as_str().cmp(path));
        at.map_err(|_| damaged())
    };
    let mut rows = Rows {
        files: Vec::with_capacity(files.len()),
        places: Vec::with_capacity(places.len()),
        shas: ids.iter().map(|(sha, id)| (*id, *sha)).collect(),
        paths: Vec::new(),
    };
    for (path, from, state) in &files {
        let path = path_of(path)?;
        rows.files.push(FileRow {
            path,
            from: *from,
            state: *state,
        });
    }
    for (path, idx, from, block) in &places {
        rows.places.push(PlaceRow {
            path: path_of(path)?,
            idx: *idx,
            from: *from,
            block: *ids.get(block).ok_or_else(damaged)?,
        });
    }
    rows.paths = paths;

    let versions: Vec<_> = new
        .versions
        .into_iter()
        .map(|v| (v.version, v.checksum))
        .collect();
    rows.write_new(tx, &versions, &kept)
}

/// Reads everything back: each block against its checksum, each version against its own.
fn check_all(tx: &Transaction<'_>) -> Result<(), Kind> {
    {
        let mut stmt = tx.prepare("SELECT sha, bytes FROM block").at(STEP)?;
        let mut rows = stmt.query([]).at(STEP)?;
        while let Some(r) = rows.next().at(STEP)? {
            let sha: Sha = r.get(0).at(STEP)?;
            let bytes = r.get_ref(1).at(STEP)?;
            let bytes = bytes.as_blob().map_err(|_| Kind::damaged(STEP))?;
            if sha256(bytes) != sha {
                return Err(Kind::damaged(STEP));
            }
        }
    }
    Rows::load(tx)?.check(&version_rows(tx)?)?;
    load_newest(tx).map(|_| ())
}

impl super::HistoryFile {
    /// Checks every kept version and every block, and answers the versions with their checksums,
    /// lowest number first.
    pub fn check_all(&mut self) -> Result<Vec<SummedVersion>, HistoryError> {
        self.run(|h| {
            let tx = h.conn.transaction().at(STEP)?;
            check_all(&tx)?;
            let summed = |(version, checksum)| SummedVersion { version, checksum };
            Ok(version_rows(&tx)?.into_iter().map(summed).collect())
        })
    }
}
