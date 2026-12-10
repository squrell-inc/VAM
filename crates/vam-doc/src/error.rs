use serde::{Deserialize, Serialize};
use thiserror::Error;

/// One typed error per way a document can fail to read, each with one next step (RA-R8, RA-R6).
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "code", content = "detail")]
pub enum DocError {
    #[error("encrypted: the document is password protected. Ask the person for an unlocked copy.")]
    Encrypted,
    #[error("too_large: {0}. The limits are 100 MiB and 2,000 pages; ask the person for a smaller copy.")]
    TooLarge(String),
    #[error("parse_timeout: reading the document took longer than 20 s. Try a smaller page range, or ask the person for another copy.")]
    ParseTimeout,
    #[error("parse_failed: {0}. Try a smaller page range, or ask the person for another copy.")]
    ParseFailed(String),
    #[error("unsupported_type: {0}")]
    UnsupportedType(String),
    #[error("bad_selector: {0}")]
    BadSelector(String),
    /// A page or image could not be turned into an image part (read-anything RA-R21, R22).
    #[error("render_failed: {0}")]
    RenderFailed(String),
}

impl DocError {
    /// The stable error code the model sees first.
    pub fn code(&self) -> &'static str {
        match self {
            DocError::Encrypted => "encrypted",
            DocError::TooLarge(_) => "too_large",
            DocError::ParseTimeout => "parse_timeout",
            DocError::ParseFailed(_) => "parse_failed",
            DocError::UnsupportedType(_) => "unsupported_type",
            DocError::BadSelector(_) => "bad_selector",
            DocError::RenderFailed(_) => "render_failed",
        }
    }

    /// The error as `read_file` returns it: the code, the path, then the reason and next step.
    pub fn for_path(&self, path: &str) -> String {
        let text = self.to_string();
        let rest = text
            .strip_prefix(self.code())
            .and_then(|r| r.strip_prefix(": "))
            .unwrap_or(&text);
        format!("{} ({}): {}", self.code(), path, rest)
    }
}
