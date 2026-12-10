//! The parsers (feature `parse`). Each returns a whole [`Doc`] or one typed [`DocError`].

mod docx;
mod pdf;
mod pptx;
mod sheet;
mod xml;

use std::io::{Cursor, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::error::DocError;
use crate::model::{Doc, Kind};
use crate::MAX_DOC_BYTES;

/// Largest uncompressed part read from a zip container (guards against zip bombs).
const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;

/// Parse a document of a known kind. A panic inside a parser becomes `parse_failed`.
pub fn parse(bytes: &[u8], kind: Kind) -> Result<Doc, DocError> {
    if bytes.len() as u64 > MAX_DOC_BYTES {
        return Err(DocError::TooLarge(format!(
            "the file is {} bytes",
            bytes.len()
        )));
    }
    let run = || match kind {
        Kind::Pdf => pdf::parse(bytes),
        Kind::Docx => docx::parse(bytes),
        Kind::Pptx => pptx::parse(bytes),
        Kind::Xlsx | Kind::Xls | Kind::Ods => sheet::parse(bytes, kind),
    };
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(r) => r,
        Err(_) => Err(DocError::ParseFailed(
            "the parser stopped on this file".to_string(),
        )),
    }
}

pub(crate) struct Zip<'a> {
    archive: zip::ZipArchive<Cursor<&'a [u8]>>,
}

impl<'a> Zip<'a> {
    pub(crate) fn open(bytes: &'a [u8]) -> Result<Zip<'a>, DocError> {
        let archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| DocError::ParseFailed(format!("the file is not a readable zip ({e})")))?;
        Ok(Zip { archive })
    }

    /// Read one part, or `None` when it is absent.
    pub(crate) fn part(&mut self, name: &str) -> Result<Option<Vec<u8>>, DocError> {
        let name = name.trim_start_matches('/');
        let mut f = match self.archive.by_name(name) {
            Ok(f) => f,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => {
                return Err(DocError::ParseFailed(format!(
                    "part {name} could not be read ({e})"
                )))
            }
        };
        if f.encrypted() {
            return Err(DocError::Encrypted);
        }
        let mut out = Vec::new();
        (&mut f)
            .take(MAX_PART_BYTES + 1)
            .read_to_end(&mut out)
            .map_err(|e| DocError::ParseFailed(format!("part {name} could not be read ({e})")))?;
        if out.len() as u64 > MAX_PART_BYTES {
            return Err(DocError::TooLarge(format!(
                "part {name} is over 64 MiB unpacked"
            )));
        }
        Ok(Some(out))
    }

    pub(crate) fn xml(&mut self, name: &str) -> Result<Option<xml::El>, DocError> {
        match self.part(name)? {
            Some(b) => xml::parse(&b).map(Some),
            None => Ok(None),
        }
    }

    /// The relationships of a part: id to (type, resolved target path).
    pub(crate) fn rels(&mut self, part: &str) -> Result<Vec<(String, String, String)>, DocError> {
        let (dir, file) = match part.rsplit_once('/') {
            Some((d, f)) => (d.to_string(), f.to_string()),
            None => (String::new(), part.to_string()),
        };
        let rels_name = if dir.is_empty() {
            format!("_rels/{file}.rels")
        } else {
            format!("{dir}/_rels/{file}.rels")
        };
        let Some(root) = self.xml(&rels_name)? else {
            return Ok(Vec::new());
        };
        let mut all = Vec::new();
        root.find_all("Relationship", &mut all);
        Ok(all
            .into_iter()
            .filter_map(|r| {
                let id = r.attr("Id")?.to_string();
                let ty = r.attr("Type").unwrap_or_default().to_string();
                let target = r.attr("Target")?;
                if r.attr("TargetMode") == Some("External") {
                    return None;
                }
                Some((id, ty, resolve(&dir, target)))
            })
            .collect())
    }
}

/// Resolve a relationship target against the folder of its source part.
fn resolve(dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// `dc:title` from an Office core-properties part, if any.
pub(crate) fn core_title(z: &mut Zip<'_>, part: &str) -> Option<String> {
    let root = z.xml(part).ok()??;
    let t = root.find("title")?.text();
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Collapse runs of spaces inside a line and trim it.
pub(crate) fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A Markdown table; the first row is the header.
pub(crate) fn md_table(rows: &[Vec<String>]) -> String {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }
    let cell = |s: &str| tidy(s).replace('|', "\\|");
    let line = |r: &Vec<String>| {
        let mut l = String::from("|");
        for i in 0..width {
            l.push_str(&format!(
                " {} |",
                cell(r.get(i).map(String::as_str).unwrap_or(""))
            ));
        }
        l
    };
    let mut out = vec![line(&rows[0])];
    out.push(format!("|{}", " --- |".repeat(width)));
    for r in &rows[1..] {
        out.push(line(r));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_targets() {
        assert_eq!(resolve("ppt", "slides/slide1.xml"), "ppt/slides/slide1.xml");
        assert_eq!(
            resolve("ppt/slides", "../notesSlides/n1.xml"),
            "ppt/notesSlides/n1.xml"
        );
        assert_eq!(resolve("word", "/word/x.xml"), "word/x.xml");
    }
}
