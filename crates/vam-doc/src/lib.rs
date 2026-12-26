//! `vam-doc`: turns a document (PDF, DOCX, PPTX, XLSX, XLS, ODS) into an outline card and
//! Markdown pages, slides, parts or sheet ranges (spec `read-anything/1-read-documents.md`).
//!
//! Without the `parse` feature this crate holds only the document model, the selectors, the
//! renderer and the cache layout, so `vam-runtime` renders `read_file` results with exactly the
//! code the CLI uses (RA-R16) while every parse runs in a limited child process (RA-R10).

pub mod app_page;
pub mod cache;
pub mod error;
pub mod model;
pub mod reason;
pub mod render;
pub mod select;

#[cfg(feature = "parse")]
pub mod parse;

#[cfg(feature = "codec")]
pub mod codec;

pub use error::DocError;
pub use model::{CellRange, Doc, Heading, Kind, Meta, SheetMeta, Source};

/// Parser tag recorded in `.vam/docs/index.json`; bump when output changes.
pub const PARSER: &str = "vam-doc/1";

/// Largest document read, in bytes (RA-R8 `too_large`).
pub const MAX_DOC_BYTES: u64 = 100 * 1024 * 1024;

/// Most pages a PDF may have (RA-R8 `too_large`).
pub const MAX_PAGES: u32 = 2_000;

/// Longest image `view_page` accepts, in bytes (RA-R20).
pub const MAX_IMAGE_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// An image part as the guest's helpers hand it to the runtime: `vam-doc image` and
/// `vam-doc-render` print one [`ImageExport`] on stdout (RA-R19 to R21).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EncodedImage {
    /// `image/png` or `image/jpeg`.
    pub media_type: String,
    pub width: u32,
    pub height: u32,
    /// Standard base64 of the encoded bytes.
    pub data: String,
}

/// Child process hand-off of an image: the part or the typed error.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageExport {
    Ok(EncodedImage),
    Error(DocError),
}

/// Child process hand-off: what `vam-doc export` prints on stdout as one JSON value.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Export {
    Ok(Doc),
    Error(DocError),
}
