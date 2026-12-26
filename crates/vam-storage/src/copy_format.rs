//! The format of the copies that leave the machine: locked pieces and signed lists.
//!
//! VAM writes them with the public half of the recovery key ([`lock`]) and can't read them back.
//! The other half of this module reads them with the recovery key, for the restore and for tests.
//! What it returns was checked against the list, and the list against its signature.
//!
//! No error names a path, a title or a byte of what was read.
//!
//! Spec: `spec/features/data-sets/6-copies-elsewhere.md`, "On the storage".

mod bring_back;
pub mod lists;
pub mod lock;
pub mod piece;

#[cfg(test)]
mod tests;

use std::io;

use thiserror::Error;

pub use bring_back::{bring_back, BringBackError, CameBack, Fetch};
pub use lists::{
    AgentFacts, AppList, DataSetFacts, FilesPiece, HistoryFacts, ListedVersion, Needs, PageFacts,
    Person, Piece, PublishedFiles, SetList, SharedApp, Stored, TakeOver, WorkspaceFacts,
    LIST_ID_HEADER,
};
pub use lock::{CheckCode, LockKey, RecoveryKey, RECOVERY_KEY_PREFIX};
pub use piece::{read_files, CopiedFile, CopiedVersionFile, HistoryReader, PieceWriter};

/// The format this build writes. It reads this and every older one.
pub const FORMAT: u32 = 1;

/// Why a copy could not be read.
#[derive(Debug, Error)]
pub enum CopyError {
    #[error("wrong key")]
    WrongKey,
    #[error("it opens, but wasn't signed with this key")]
    NotSigned,
    /// A list of another set or app, or not the one its header names.
    #[error("it belongs to another place")]
    WrongPlace,
    #[error("the list of people is older than the app's list")]
    OlderPeople,
    #[error("the app was deleted")]
    RemovedApp,
    #[error("it has format {format}, written by VAM {vam_version}, which is newer than this one")]
    NewerFormat { format: u32, vam_version: String },
    #[error("it names a path that can't be used")]
    BadPath,
    #[error("it is damaged (step: {0})")]
    Damaged(&'static str),
    #[error("version {0} is damaged")]
    DamagedVersion(u64),
    #[error("it could not be read")]
    Io(#[from] io::Error),
}

/// Whether this is the name of a set, an app folder or a piece: 32 lower-case hex characters.
pub fn valid_name(name: &str) -> bool {
    unhex::<16>(name).is_some()
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// Exactly `N` bytes from lower-case hex.
pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let text = text.as_bytes();
    if text.len() != 2 * N {
        return None;
    }
    let mut out = [0u8; N];
    for (to, pair) in out.iter_mut().zip(text.as_chunks::<2>().0) {
        *to = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}
