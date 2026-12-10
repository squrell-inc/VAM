//! The parsed-copy layout under `.vam/docs/<sha256>/` (RA-R11): `card.md`, one `pNNNN.md` per
//! page, slide or part, or one `sNNNN.md` per sheet, and `meta.json` for the renderer.
//! Files are written 0644 and folders 0755 (RA-R12); ownership is the caller's.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::DocError;
use crate::model::{Doc, Meta, Source};
use crate::render;

pub const CARD_FILE: &str = "card.md";
pub const META_FILE: &str = "meta.json";

/// File name of unit `n` (1-based): `p0001.md`.
pub fn unit_file(n: u32) -> String {
    format!("p{n:04}.md")
}

/// File name of sheet `idx` (0-based): `s0001.md`.
pub fn sheet_file(idx: usize) -> String {
    format!("s{:04}.md", idx + 1)
}

fn io_err(what: &str, e: std::io::Error) -> DocError {
    DocError::ParseFailed(format!("could not write the parsed copy ({what}: {e})"))
}

fn write_file(path: &Path, data: &[u8]) -> Result<(), DocError> {
    let name = path.display().to_string();
    let mut f = fs::File::create(path).map_err(|e| io_err(&name, e))?;
    f.write_all(data).map_err(|e| io_err(&name, e))?;
    set_mode(path, 0o644).map_err(|e| io_err(&name, e))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Write a parsed document into `dir` (created 0755 if missing). Deterministic: the same
/// document gives byte-equal files.
pub fn write_entry(dir: &Path, doc: &Doc) -> Result<(), DocError> {
    fs::create_dir_all(dir).map_err(|e| io_err("folder", e))?;
    set_mode(dir, 0o755).map_err(|e| io_err("folder", e))?;
    let meta = serde_json::to_vec_pretty(&doc.meta)
        .map_err(|e| DocError::ParseFailed(format!("could not encode the parsed copy ({e})")))?;
    write_file(&dir.join(META_FILE), &meta)?;
    write_file(
        &dir.join(CARD_FILE),
        render::card_body(&doc.meta).as_bytes(),
    )?;
    if doc.meta.kind.is_sheet() {
        for (i, s) in doc.meta.sheets.iter().enumerate() {
            let rows = doc.sheets.get(i).map(Vec::as_slice).unwrap_or(&[]);
            write_file(
                &dir.join(sheet_file(i)),
                render::sheet_file(s, rows).as_bytes(),
            )?;
        }
    } else {
        for (i, chunk) in doc.units.iter().enumerate() {
            write_file(&dir.join(unit_file(i as u32 + 1)), chunk.as_bytes())?;
        }
    }
    Ok(())
}

/// A cached parsed copy, read lazily file by file.
pub struct CacheSource {
    dir: PathBuf,
    meta: Meta,
}

fn read_err(e: std::io::Error) -> DocError {
    DocError::ParseFailed(format!("the parsed copy could not be read ({e})"))
}

impl CacheSource {
    pub fn open(dir: &Path) -> Result<CacheSource, DocError> {
        let raw = fs::read(dir.join(META_FILE)).map_err(read_err)?;
        let meta: Meta = serde_json::from_slice(&raw)
            .map_err(|e| DocError::ParseFailed(format!("the parsed copy is damaged ({e})")))?;
        Ok(CacheSource {
            dir: dir.to_path_buf(),
            meta,
        })
    }

    /// The cached card body (`card.md`).
    pub fn card_body(&self) -> Result<String, DocError> {
        fs::read_to_string(self.dir.join(CARD_FILE)).map_err(read_err)
    }
}

impl Source for CacheSource {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn unit(&self, n: u32) -> Result<String, DocError> {
        fs::read_to_string(self.dir.join(unit_file(n))).map_err(read_err)
    }

    fn sheet_rows(&self, idx: usize) -> Result<Vec<Vec<String>>, DocError> {
        let text = fs::read_to_string(self.dir.join(sheet_file(idx))).map_err(read_err)?;
        Ok(render::parse_sheet_file(&text))
    }
}
