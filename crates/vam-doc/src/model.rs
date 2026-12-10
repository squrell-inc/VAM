use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::DocError;

/// The document kinds `vam-doc` reads (RA-R1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Pdf,
    Docx,
    Pptx,
    Xlsx,
    Xls,
    Ods,
}

pub const MIME_PDF: &str = "application/pdf";
pub const MIME_DOCX: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
pub const MIME_PPTX: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.presentation";
pub const MIME_XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
pub const MIME_XLS: &str = "application/vnd.ms-excel";
pub const MIME_ODS: &str = "application/vnd.oasis.opendocument.spreadsheet";

impl Kind {
    /// Short name used on the command line and in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Pdf => "pdf",
            Kind::Docx => "docx",
            Kind::Pptx => "pptx",
            Kind::Xlsx => "xlsx",
            Kind::Xls => "xls",
            Kind::Ods => "ods",
        }
    }

    pub fn parse_name(s: &str) -> Option<Kind> {
        match s {
            "pdf" => Some(Kind::Pdf),
            "docx" => Some(Kind::Docx),
            "pptx" => Some(Kind::Pptx),
            "xlsx" => Some(Kind::Xlsx),
            "xls" => Some(Kind::Xls),
            "ods" => Some(Kind::Ods),
            _ => None,
        }
    }

    /// The kind for a sniffed MIME type (`vam-runtime`'s `binary_mime`).
    pub fn from_mime(mime: &str) -> Option<Kind> {
        match mime {
            MIME_PDF => Some(Kind::Pdf),
            MIME_DOCX => Some(Kind::Docx),
            MIME_PPTX => Some(Kind::Pptx),
            MIME_XLSX => Some(Kind::Xlsx),
            MIME_XLS => Some(Kind::Xls),
            MIME_ODS => Some(Kind::Ods),
            _ => None,
        }
    }

    /// Sniff a file the way `read_file` does: magic bytes, with the extension naming the
    /// Office flavour of a zip or OLE container.
    pub fn sniff(bytes: &[u8], path: &str) -> Option<Kind> {
        let ext = Path::new(path)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if bytes.starts_with(b"%PDF-") {
            return Some(Kind::Pdf);
        }
        let zip = bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06");
        let ole = bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        match ext.as_str() {
            "docx" if zip => Some(Kind::Docx),
            "pptx" if zip => Some(Kind::Pptx),
            "xlsx" if zip => Some(Kind::Xlsx),
            "ods" if zip => Some(Kind::Ods),
            "xls" if ole => Some(Kind::Xls),
            _ => None,
        }
    }

    /// The name of the type on the card.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Pdf => "PDF",
            Kind::Docx => "Word document (DOCX)",
            Kind::Pptx => "PowerPoint deck (PPTX)",
            Kind::Xlsx => "Excel workbook (XLSX)",
            Kind::Xls => "Excel 97-2003 workbook (XLS)",
            Kind::Ods => "OpenDocument spreadsheet (ODS)",
        }
    }

    pub fn is_sheet(self) -> bool {
        matches!(self, Kind::Xlsx | Kind::Xls | Kind::Ods)
    }

    /// Singular unit word: page, slide, part or sheet.
    pub fn unit(self) -> &'static str {
        match self {
            Kind::Pdf => "page",
            Kind::Pptx => "slide",
            Kind::Docx => "part",
            Kind::Xlsx | Kind::Xls | Kind::Ods => "sheet",
        }
    }

    /// Heading word of a unit in results: `## Page N`, `## Slide N`, `## Part N`.
    pub fn unit_title(self) -> &'static str {
        match self {
            Kind::Pdf => "Page",
            Kind::Pptx => "Slide",
            Kind::Docx => "Part",
            Kind::Xlsx | Kind::Xls | Kind::Ods => "Sheet",
        }
    }
}

/// A heading with the page, slide or part it is on (1-based).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heading {
    pub title: String,
    pub unit: u32,
}

/// An A1-style cell range, 1-based and inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellRange {
    pub first_row: u32,
    pub first_col: u32,
    pub last_row: u32,
    pub last_col: u32,
}

/// Column letters for a 1-based column number (1 = A, 27 = AA).
pub fn col_letters(mut col: u32) -> String {
    let mut out = Vec::new();
    while col > 0 {
        let rem = (col - 1) % 26;
        out.push(b'A' + rem as u8);
        col = (col - 1) / 26;
    }
    out.reverse();
    String::from_utf8_lossy(&out).into_owned()
}

impl CellRange {
    pub fn rows(&self) -> u32 {
        self.last_row - self.first_row + 1
    }
}

impl fmt::Display for CellRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}:{}{}",
            col_letters(self.first_col),
            self.first_row,
            col_letters(self.last_col),
            self.last_row
        )
    }
}

/// One sheet of a workbook: its name, used range (None when empty) and header row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetMeta {
    pub name: String,
    pub range: Option<CellRange>,
    pub header: Vec<String>,
}

/// Everything the card needs, and how many units there are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub kind: Kind,
    pub bytes: u64,
    pub title: Option<String>,
    /// Pages, slides or parts; for spreadsheets, sheets.
    pub units: u32,
    pub headings: Vec<Heading>,
    /// PDF pages with no text layer (RA-R9).
    pub no_text: Vec<u32>,
    pub sheets: Vec<SheetMeta>,
}

/// A parsed document: the meta, one Markdown chunk per page, slide or part (each starting
/// with its `## Page N` line), and each sheet's used-range rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Doc {
    pub meta: Meta,
    pub units: Vec<String>,
    pub sheets: Vec<Vec<Vec<String>>>,
}

/// Where the renderer reads a document from: memory (the CLI) or the cache (`read_file`).
pub trait Source {
    fn meta(&self) -> &Meta;
    /// The chunk of unit `n` (1-based).
    fn unit(&self, n: u32) -> Result<String, DocError>;
    /// The used-range rows of sheet `idx` (0-based).
    fn sheet_rows(&self, idx: usize) -> Result<Vec<Vec<String>>, DocError>;
}

impl Source for Doc {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn unit(&self, n: u32) -> Result<String, DocError> {
        n.checked_sub(1)
            .and_then(|i| self.units.get(i as usize))
            .cloned()
            .ok_or_else(|| {
                DocError::ParseFailed(format!("{} {n} is missing", self.meta.kind.unit()))
            })
    }

    fn sheet_rows(&self, idx: usize) -> Result<Vec<Vec<String>>, DocError> {
        self.sheets
            .get(idx)
            .cloned()
            .ok_or_else(|| DocError::ParseFailed(format!("sheet {} is missing", idx + 1)))
    }
}

/// The text of the no-text-layer note for a PDF page (RA-R9).
pub fn no_text_note(page: u32) -> String {
    format!(
        "[Page {page} has no text layer: it may be a scan. Reading scans is not supported yet.]"
    )
}

/// Build a unit chunk: `## Page N`, a blank line, the body, a final newline.
pub fn unit_chunk(kind: Kind, n: u32, body: &str) -> String {
    let body = body.trim_end();
    if body.is_empty() {
        format!("## {} {n}\n", kind.unit_title())
    } else {
        format!("## {} {n}\n\n{body}\n", kind.unit_title())
    }
}
