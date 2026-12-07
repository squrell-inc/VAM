//! The broker's error type.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("another vam-memory-broker already uses {}", path.display())]
    Locked { path: PathBuf },
    /// A bad rules file (MB-R19): the file and the line, no fallback to the defaults.
    #[error("{}:{line}: {message}", file.display())]
    Rules {
        file: PathBuf,
        line: usize,
        message: String,
    },
    #[error("invalid tenant id: must be 1 to 64 ASCII letters, digits, '-' or '_'")]
    BadTenant,
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("migration {version} failed: {message}")]
    Migration { version: u32, message: String },
    #[error("database is version {found}, this broker supports up to {supported}")]
    StoreTooNew { found: u32, supported: u32 },
    #[error("internal error: {0}")]
    Internal(String),
}

impl MemoryError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
