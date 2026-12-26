//! Typed errors that name no app data, file name or path.

use std::io;

use rusqlite::{ffi, Connection, ErrorCode};
use thiserror::Error;

/// Why a call on a history failed.
#[derive(Debug, Error)]
#[error("app data history {id}: {kind}")]
pub struct HistoryError {
    /// The data set id, or a placeholder when the id itself was refused.
    pub id: String,
    pub kind: HistoryErrorKind,
}

impl HistoryError {
    pub(super) fn new(id: &str, kind: HistoryErrorKind) -> Self {
        let id = match kind {
            HistoryErrorKind::BadId => "(refused id)",
            _ => id,
        };
        Self {
            id: id.to_string(),
            kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HistoryErrorKind {
    #[error("a data set id is 1 to 64 letters, digits, '-' or '_'")]
    BadId,
    #[error("it already exists")]
    AlreadyExists,
    #[error("it does not exist")]
    NotFound,
    #[error("it has format {format}, which is newer than this node can read")]
    NewerFormat { format: i64 },
    /// `version` when the damage was met while one version was read.
    #[error("it is damaged (step: {step}, version: {version:?})")]
    Damaged {
        version: Option<u64>,
        step: &'static str,
    },
    /// The data folder, or one above it, is not there.
    #[error("the app's data folder is missing")]
    InputMissing,
    /// A link or a file stands where the data folder, or one above it, should be.
    #[error("the app's data folder is not a plain folder")]
    InputReplaced,
    #[error("the app's data is larger than {limit} bytes")]
    OverBytes { limit: u64 },
    #[error("the app's data has more than {limit} entries")]
    OverEntries { limit: u64 },
    #[error("the app's data could not be read (step: {step}, system error: {code:?})")]
    InputUnreadable {
        step: &'static str,
        code: Option<i32>,
    },
    #[error("the disk is full (step: {step})")]
    DiskFull { step: &'static str },
    #[error("it is in use and the wait is over (step: {step})")]
    Busy { step: &'static str },
    #[error("version {version} is not kept")]
    VersionGone { version: u64 },
    /// The save was made from a version that is no longer the newest one.
    #[error("version {newest} is the newest by now")]
    Moved { newest: u64 },
    #[error("the caller gave the save up")]
    GivenUp,
    #[error("the target folder already exists")]
    TargetExists,
    #[error("storage failed (step: {step}, system error: {code:?})")]
    Io {
        step: &'static str,
        code: Option<i32>,
    },
}

pub(super) use HistoryErrorKind as Kind;

impl Kind {
    pub(super) fn damaged(step: &'static str) -> Self {
        Kind::Damaged {
            version: None,
            step,
        }
    }

    pub(super) fn damaged_version(version: u64, step: &'static str) -> Self {
        Kind::Damaged {
            version: Some(version),
            step,
        }
    }

    pub(super) fn unreadable(step: &'static str, code: Option<i32>) -> Self {
        Kind::InputUnreadable { step, code }
    }

    pub(super) fn io(step: &'static str, e: &io::Error) -> Self {
        Self::from_code(step, e.raw_os_error())
    }

    fn from_code(step: &'static str, code: Option<i32>) -> Self {
        match code {
            Some(libc::ENOSPC | libc::EDQUOT) => Kind::DiskFull { step },
            _ => Kind::Io { step, code },
        }
    }

    /// Names the version that was being read when damage was met.
    pub(super) fn in_version(self, number: u64) -> Self {
        match self {
            Kind::Damaged { step, .. } => Kind::damaged_version(number, step),
            other => other,
        }
    }
}

/// `result.at("step")`: a SQLite result as a typed error that names the step.
pub(super) trait At<T> {
    fn at(self, step: &'static str) -> Result<T, Kind>;
}

impl<T> At<T> for rusqlite::Result<T> {
    fn at(self, step: &'static str) -> Result<T, Kind> {
        self.map_err(|e| match e.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => Kind::DiskFull { step },
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Kind::Busy { step },
            Some(
                ErrorCode::SystemIoFailure
                | ErrorCode::CannotOpen
                | ErrorCode::PermissionDenied
                | ErrorCode::ReadOnly
                | ErrorCode::OutOfMemory
                | ErrorCode::FileLockingProtocolFailed
                | ErrorCode::OperationInterrupted,
            ) => Kind::Io { step, code: None },
            // Not a database, a missing table or column, a row that breaks a rule, or a value
            // of the wrong type: this build's own statements fit every sound file.
            _ => Kind::damaged(step),
        })
    }
}

/// Adds the system error code that SQLite kept for a failed read or write.
pub(super) fn refine(conn: &Connection, kind: Kind) -> Kind {
    match kind {
        Kind::Io { step, code: None } => {
            // SAFETY: the handle belongs to `conn`, which outlives this call; the function only
            // reads a number from it.
            let code = unsafe { ffi::sqlite3_system_errno(conn.handle()) };
            Kind::from_code(step, Some(code).filter(|c| *c != 0))
        }
        other => other,
    }
}
