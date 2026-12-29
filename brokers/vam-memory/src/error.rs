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
    /// A bad embedding flag (MEB-R3); the text names the flag.
    #[error("{0}")]
    Embedding(String),
    /// Words of a fact that is gone are still on the disk (ME-R108).
    #[error("an earlier removal is not finished")]
    Unfinished,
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

/// A refusal or failure the model or vamd sees: `message` begins `memory_<reason>:` and holds no
/// fact text beyond what the caller sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    pub code: vam_spec::v1::VamErrorCode,
    pub message: String,
}

impl ToolError {
    fn new(code: vam_spec::v1::VamErrorCode, message: String) -> Self {
        Self { code, message }
    }

    /// The locked gate said no (MB-R6, MB-R15).
    pub fn scope_refused(reason: &str) -> Self {
        Self::new(
            vam_spec::v1::VamErrorCode::PermissionDenied,
            format!("memory_scope_refused: {reason}"),
        )
    }

    /// A rule said no (MB-R7, MB-R8).
    pub fn refused(rule: &str) -> Self {
        Self::new(
            vam_spec::v1::VamErrorCode::PermissionDenied,
            format!("memory_refused: {rule}"),
        )
    }

    /// A cap was reached (MB-R10).
    pub fn full(cap: &str) -> Self {
        Self::new(
            vam_spec::v1::VamErrorCode::ResourceExhausted,
            format!("memory_full: {cap}"),
        )
    }

    /// Every unknown, retired or foreign id (MB-R11): one answer for all of them.
    pub fn not_found() -> Self {
        Self::new(
            vam_spec::v1::VamErrorCode::NotFound,
            "memory_not_found: no such fact".to_string(),
        )
    }

    /// A malformed call (MB-R12, MB-R25).
    pub fn bad_request(what: &str) -> Self {
        Self::new(
            vam_spec::v1::VamErrorCode::InvalidArgument,
            format!("memory_bad_request: {what}"),
        )
    }

    /// The store failed. The cause goes to the log (no fact text in it); the caller gets a fixed text.
    pub fn unavailable(cause: &MemoryError) -> Self {
        tracing::error!(error = %cause, "memory store error");
        Self::new(
            vam_spec::v1::VamErrorCode::Unavailable,
            "memory_unavailable: the memory store failed".to_string(),
        )
    }
}

impl ToolError {
    /// The tenant's file is being cleaned (ME-R112).
    pub fn at_work() -> Self {
        Self::new(
            vam_spec::v1::VamErrorCode::Unavailable,
            "memory_unavailable: the memory is being prepared, try again in a moment".to_string(),
        )
    }
}

impl From<MemoryError> for ToolError {
    fn from(e: MemoryError) -> Self {
        Self::unavailable(&e)
    }
}
