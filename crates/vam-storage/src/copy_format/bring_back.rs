//! Puts one app's history together from its pieces, and checks it: one reader with two ends, so
//! that a rehearsal finds the same damage as a restore (DS-R709, DS-R710, DS-R729).

use std::io::{self, Read, Seek};

use super::lists::{HistoryFacts, Piece};
use super::lock::RecoveryKey;
use super::piece::HistoryReader;
use super::CopyError;
use crate::history_file::build::{BuildError, NewHistory};
use crate::history_file::copy::SummedVersion;
use crate::history_file::HistoryError;
use crate::HistoryStore;

/// Gives a piece as it is stored, or `None` when it isn't there. The error is the caller's own.
pub type Fetch<'f, R, E> = dyn FnMut(&Piece) -> Result<Option<R>, E> + 'f;

/// What came back of a history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameBack {
    /// The versions that are good, up to the first one that isn't. Lowest number first.
    pub versions: Vec<SummedVersion>,
    /// Every version that the list names is among them.
    pub whole: bool,
}

/// Why nothing can be said about a history. Damage in the copy is no error: it is in
/// [`CameBack`].
#[derive(Debug)]
pub enum BringBackError<E> {
    Fetch(E),
    /// Reading or writing on this machine failed.
    Io(io::Error),
    History(HistoryError),
}

/// Reads and checks every version that the list names. With `build`, a history with that id is
/// made of the good ones; when there is none, nothing is made.
pub fn bring_back<R: Read + Seek, E>(
    facts: &HistoryFacts,
    key: &RecoveryKey,
    fetch: &mut Fetch<'_, R, E>,
    build: Option<(&HistoryStore, &str)>,
) -> Result<CameBack, BringBackError<E>> {
    let done = |versions: Vec<SummedVersion>| CameBack {
        whole: !versions.is_empty() && versions.len() == facts.versions.len(),
        versions,
    };
    let Some((store, id)) = build else {
        let reader = read_pieces(facts, key, fetch, &mut |_, _| Ok(()))?;
        return Ok(done(reader.good_versions(&facts.versions)));
    };
    /// Ends the building when there is nothing to build.
    enum Not<E> {
        Nothing,
        Failed(BringBackError<E>),
    }
    let mut back = Vec::new();
    let built = store.build(id, |blocks| {
        let reader = read_pieces(facts, key, fetch, &mut |sha, bytes| {
            blocks.put(sha, bytes).map_err(as_io)
        })
        .map_err(Not::Failed)?;
        back = reader.good_versions(&facts.versions);
        if back.is_empty() {
            return Err(Not::Nothing);
        }
        Ok::<NewHistory, _>(reader.into_history(back.clone()))
    });
    match built {
        Ok(()) => Ok(done(back)),
        Err(BuildError::Source(Not::Nothing)) => Ok(done(Vec::new())),
        Err(BuildError::Source(Not::Failed(e))) => Err(e),
        Err(BuildError::History(e)) => Err(BringBackError::History(e)),
    }
}

fn as_io(e: rusqlite::Error) -> io::Error {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DiskFull) => io::ErrorKind::StorageFull.into(),
        _ => io::Error::other(e),
    }
}

/// Reads piece after piece until one is missing or damaged. What the earlier ones hold is good.
fn read_pieces<R: Read + Seek, E>(
    facts: &HistoryFacts,
    key: &RecoveryKey,
    fetch: &mut Fetch<'_, R, E>,
    on_block: &mut super::piece::OnBlock<'_>,
) -> Result<HistoryReader, BringBackError<E>> {
    let mut reader = HistoryReader::new();
    for piece in &facts.pieces {
        let Some(locked) = fetch(piece).map_err(BringBackError::Fetch)? else {
            break;
        };
        match reader.add(piece, locked, key, on_block) {
            Ok(()) => {}
            Err(CopyError::Io(e)) => return Err(BringBackError::Io(e)),
            Err(_) => break,
        }
    }
    Ok(reader)
}
