//! Pieces of the shared store and whole files of its cache, and the marks that wait for them
//! (DS-R424 to R430).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use rusqlite::{params, Connection, OpenFlags};
use vam_storage::{
    cached_file_name, piece_time, remove_cached_file, remove_earlier_cached_files,
    remove_noted_pieces, uses_of_all_lists, Drive9Layout, MerkleManifest, NotedPiece, PieceFate,
};

use super::clock::DAY_MS;
use super::evidence::Search;
use super::items::Kind;
use super::{Cleaned, Cleaner, Step};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The files of a list whose pieces belong to a mark.
#[derive(Debug, Clone)]
pub(crate) enum MarkFiles {
    /// Those in these folders, as file lists name them.
    In(i64, Vec<String>),
    /// All of them: the workspace itself was deleted.
    All(i64),
}

/// Notes every piece of lists that are about to go, and the cached files they made up, and answers
/// when the notes are on disk (DS-R424). Only noted pieces are ever looked at again.
pub(crate) fn note_lists(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    lists: &[&MerkleManifest],
    marks: &[MarkFiles],
) -> Result<(), OrchestratorError> {
    let mut notes: BTreeSet<(&'static str, String, i64)> = BTreeSet::new();
    for file in lists.iter().flat_map(|list| &list.files) {
        let mut ids: Vec<i64> = marks
            .iter()
            .filter_map(|mark| match mark {
                MarkFiles::All(id) => Some(*id),
                MarkFiles::In(id, folders) => {
                    vam_storage::at_or_under_any(&file.path, folders).then_some(*id)
                }
            })
            .collect();
        if ids.is_empty() {
            ids.push(0);
        }
        for id in ids {
            let pieces = file.chunks.iter();
            notes.extend(pieces.map(|piece| (Kind::Piece.as_str(), piece.clone(), id)));
            notes.insert((Kind::CachedFile.as_str(), cached_file_name(file), id));
        }
    }
    let mut times: BTreeMap<String, Option<i64>> = BTreeMap::new();
    for (kind, name, _) in &notes {
        if *kind == Kind::Piece.as_str() && !times.contains_key(name) {
            // A name that is none, in a damaged list, has no piece.
            times.insert(name.clone(), piece_time(layout, name).unwrap_or(None));
        }
    }
    store.durably(|conn| {
        let tx = conn.transaction()?;
        {
            let mut insert = tx.prepare(
                "INSERT OR IGNORE INTO cleanup_items
                    (kind, space_id, name, mark_id, first_seen_ms, file_time)
                 VALUES (?1, '', ?2, ?3,
                         COALESCE((SELECT counted_ms FROM cleanup_clock WHERE id = 1), 0), ?4)",
            )?;
            for (kind, name, mark) in &notes {
                let time = match times.get(name) {
                    Some(None) => continue,
                    Some(time) => *time,
                    None => None,
                };
                insert.execute(params![kind, name, mark, time])?;
            }
        }
        tx.commit()
    })
}

struct Noted {
    name: String,
    file_time: Option<i64>,
    unused_since_ms: Option<i64>,
}

impl Cleaner<'_> {
    /// Removes the noted pieces that two passes found unused, and the cached files that no list
    /// has (DS-R425).
    pub(super) fn clean_pieces(&self, done: &mut Cleaned) -> Result<(), OrchestratorError> {
        match remove_earlier_cached_files(self.layout) {
            Ok((files, bytes)) => {
                done.bytes += bytes;
                done.removed("cached_files", files);
            }
            Err(e) => {
                tracing::error!("an earlier cache folder was not removed: {e}");
                done.kept("failed");
            }
        }
        let pieces = self.noted(Kind::Piece)?;
        let files = self.noted(Kind::CachedFile)?;
        if pieces.is_empty() && files.is_empty() {
            return Ok(());
        }
        // Every list is read before any record, and nothing that this takes is held (DS-R410).
        let uses = match uses_of_all_lists(self.layout) {
            Ok(uses) => uses,
            Err(e) => {
                tracing::error!("a saved file list can't be read, so no piece is removed: {e}");
                done.kept("list_unreadable");
                return Ok(());
            }
        };
        for file in files {
            if uses.cached_files.contains(&file.name) {
                self.is_used(Kind::CachedFile, &file.name)?;
                done.kept("cached_file_used");
                continue;
            }
            match remove_cached_file(self.layout, &file.name) {
                Ok(bytes) => {
                    done.bytes += bytes.unwrap_or(0);
                    done.removed("cached_files", u64::from(bytes.is_some()));
                    self.forget(Kind::CachedFile, &file.name)?;
                    (self.watch)(Step::CachedFileRemoved);
                }
                Err(e) => {
                    tracing::error!("a cached file was not removed: {e}");
                    done.kept("failed");
                }
            }
        }
        if pieces.is_empty() {
            return Ok(());
        }
        let wanted: HashSet<String> = pieces.iter().map(|piece| piece.name.clone()).collect();
        let recorded = match self.in_records(&wanted) {
            Ok(recorded) => recorded,
            Err(e) => {
                tracing::error!("a record of a run can't be read, so no piece is removed: {e}");
                done.kept("record_unreadable");
                return Ok(());
            }
        };
        for piece in pieces {
            // Records of runs stay, and so does what they name.
            if recorded.contains(&piece.name) {
                self.forget(Kind::Piece, &piece.name)?;
                done.kept("in_a_record");
                continue;
            }
            if uses.pieces.contains(&piece.name) {
                self.is_used(Kind::Piece, &piece.name)?;
                done.kept("piece_used");
                continue;
            }
            if let Err(e) = self.unused(&piece, done) {
                tracing::error!("a piece was not removed: {e}");
                done.kept("failed");
            }
        }
        Ok(())
    }

    /// Nothing uses the piece now. It goes when a pass a day ago found the same and nobody has
    /// stored it since.
    fn unused(&self, piece: &Noted, done: &mut Cleaned) -> Result<(), OrchestratorError> {
        let failed = |e: vam_storage::Drive9Error| OrchestratorError::Core(e.to_string());
        let Some(time) = piece_time(self.layout, &piece.name).map_err(failed)? else {
            return self.forget(Kind::Piece, &piece.name);
        };
        let since = piece
            .unused_since_ms
            .filter(|_| piece.file_time == Some(time));
        let Some(since) = since else {
            self.store.pages_conn()?.execute(
                "UPDATE cleanup_items SET file_time = ?2, unused_since_ms = ?3
                 WHERE kind = 'piece' AND name = ?1",
                params![piece.name, time, self.counted.ms],
            )?;
            done.kept("piece_unused_once");
            return Ok(());
        };
        if self.counted.ms - since < DAY_MS {
            done.kept("piece_unused_once");
            return Ok(());
        }
        let noted = NotedPiece {
            hash: piece.name.clone(),
            file_time: time,
        };
        for fate in remove_noted_pieces(self.layout, &[noted]).map_err(failed)? {
            match fate {
                PieceFate::Removed(bytes) => {
                    done.bytes += bytes;
                    done.removed("pieces", 1);
                }
                PieceFate::Missing => {}
                // The next pass counts anew from its new time.
                PieceFate::StoredAgain => return Ok(()),
            }
        }
        self.forget(Kind::Piece, &piece.name)?;
        (self.watch)(Step::PieceRemoved);
        Ok(())
    }

    /// A list has it: the count starts again, and no mark waits for it (DS-R430). A list with the
    /// mark's own files notes it for the mark again when it goes.
    fn is_used(&self, kind: Kind, name: &str) -> Result<(), OrchestratorError> {
        let conn = self.store.pages_conn()?;
        let tx = conn.unchecked_transaction()?;
        for sql in [
            "INSERT OR IGNORE INTO cleanup_items
                (kind, space_id, name, mark_id, first_seen_ms, file_time)
             SELECT kind, space_id, name, 0, first_seen_ms, file_time FROM cleanup_items
             WHERE kind = ?1 AND name = ?2 LIMIT 1",
            "DELETE FROM cleanup_items WHERE kind = ?1 AND name = ?2 AND mark_id <> 0",
            "UPDATE cleanup_items SET unused_since_ms = NULL WHERE kind = ?1 AND name = ?2",
        ] {
            tx.execute(sql, [kind.as_str(), name])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn noted(&self, kind: Kind) -> Result<Vec<Noted>, OrchestratorError> {
        let conn = self.store.pages_conn()?;
        // One piece can belong to more than one mark. The youngest look at it counts.
        let mut stmt = conn.prepare(
            "SELECT name, MAX(file_time),
                    CASE WHEN COUNT(*) = COUNT(unused_since_ms) THEN MAX(unused_since_ms) END
             FROM cleanup_items WHERE kind = ?1 GROUP BY name",
        )?;
        let rows = stmt.query_map([kind.as_str()], |r| {
            Ok(Noted {
                name: r.get(0)?,
                file_time: r.get(1)?,
                unused_since_ms: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn forget(&self, kind: Kind, name: &str) -> Result<(), OrchestratorError> {
        super::items::forget(self.store, kind, "", name)
    }

    /// Those of `wanted` that a run's events, receipts or telemetry files name (DS-R426).
    fn in_records(
        &self,
        wanted: &HashSet<String>,
    ) -> Result<HashSet<String>, Box<dyn std::error::Error>> {
        let mut search = Search {
            wanted,
            found: HashSet::new(),
        };
        let path = {
            let conn = self.store.pages_conn()?;
            conn.path().filter(|p| !p.is_empty()).map(str::to_string)
        };
        match path {
            Some(path) => {
                let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                let conn = Connection::open_with_flags(Path::new(&path), flags)?;
                conn.busy_timeout(std::time::Duration::from_secs(10))?;
                look_in_tables(&conn, &mut search)?;
            }
            // A database in memory has no second reader. Only tests have one here.
            None => look_in_tables(&*self.store.pages_conn()?, &mut search)?,
        }
        search.look_in_files(&self.places.spool)?;
        Ok(search.found)
    }

    /// Takes the marks out whose places are all empty and whose pieces are gone (DS-R430).
    pub(super) fn remove_marks(
        &self,
        clear: &BTreeSet<i64>,
        done: &mut Cleaned,
    ) -> Result<(), OrchestratorError> {
        for id in clear {
            let gone = self.store.durably(|conn| {
                conn.execute(
                    "DELETE FROM data_removals WHERE id = ?1 AND state = 'done'
                       AND NOT EXISTS (SELECT 1 FROM cleanup_items WHERE mark_id = ?1)",
                    [id],
                )
            })?;
            if gone > 0 {
                done.removed("marks", 1);
                (self.watch)(Step::MarkRemoved);
            } else {
                done.kept("mark_waits_for_pieces");
            }
        }
        Ok(())
    }
}

fn look_in_tables(conn: &Connection, search: &mut Search<'_>) -> rusqlite::Result<()> {
    for sql in [
        "SELECT payload FROM workflow_outbox",
        "SELECT document FROM run_receipts",
    ] {
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            match row.get_ref(0)? {
                rusqlite::types::ValueRef::Text(bytes) | rusqlite::types::ValueRef::Blob(bytes) => {
                    search.look_in(bytes);
                }
                other => {
                    let kind = other.data_type();
                    return Err(rusqlite::Error::InvalidColumnType(0, sql.into(), kind));
                }
            }
        }
    }
    Ok(())
}
