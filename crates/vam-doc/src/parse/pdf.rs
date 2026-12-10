//! PDF through lopdf: text per page, headings from the outline (bookmarks) only, pages with no
//! text layer, and a missing page or content object reported as `parse_failed`.

use lopdf::{Document, Object};

use crate::error::DocError;
use crate::model::{no_text_note, unit_chunk, Doc, Heading, Kind, Meta};
use crate::MAX_PAGES;

/// Most decompressed content per page (guards against compression bombs).
const MAX_PAGE_CONTENT: usize = 64 * 1024 * 1024;

pub(super) fn parse(bytes: &[u8]) -> Result<Doc, DocError> {
    let mut doc = Document::load_mem(bytes)
        .map_err(|e| DocError::ParseFailed(format!("the PDF could not be opened ({e})")))?;
    // An empty user password opens without asking: read it like any PDF.
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        return Err(DocError::Encrypted);
    }
    let pages = doc.get_pages();
    if pages.len() as u64 > MAX_PAGES as u64 {
        return Err(DocError::TooLarge(format!(
            "the PDF has {} pages",
            pages.len()
        )));
    }
    if pages.is_empty() {
        return Err(DocError::ParseFailed(
            "the PDF has no readable pages".to_string(),
        ));
    }
    let count = pages.len() as u32;
    let mut units = Vec::with_capacity(pages.len());
    let mut no_text = Vec::new();
    for (i, (num, id)) in pages.iter().enumerate() {
        let n = i as u32 + 1;
        // A truncated or damaged file can name a page or content stream it does not hold.
        let missing = doc.get_dictionary(*id).is_err()
            || doc
                .get_page_contents(*id)
                .iter()
                .any(|c| doc.get_object(*c).is_err());
        if missing {
            return Err(DocError::ParseFailed(format!(
                "page {n} is missing from the file (it may be cut short)"
            )));
        }
        let text = doc
            .extract_text_with_limit(&[*num], MAX_PAGE_CONTENT)
            .map_err(|e| DocError::ParseFailed(format!("page {n} could not be read ({e})")))?;
        let body = clean(&text);
        if body.is_empty() {
            no_text.push(n);
            units.push(unit_chunk(Kind::Pdf, n, &no_text_note(n)));
        } else {
            units.push(unit_chunk(Kind::Pdf, n, &body));
        }
    }
    let headings = match doc.get_toc() {
        Ok(toc) => toc
            .toc
            .into_iter()
            .filter(|t| t.page >= 1 && t.page as u32 <= count)
            .map(|t| Heading {
                title: super::tidy(&t.title),
                unit: t.page as u32,
            })
            .filter(|h| !h.title.is_empty())
            .collect(),
        Err(_) => Vec::new(),
    };
    Ok(Doc {
        meta: Meta {
            kind: Kind::Pdf,
            bytes: bytes.len() as u64,
            title: info_title(&doc),
            units: count,
            headings,
            no_text,
            sheets: Vec::new(),
        },
        units,
        sheets: Vec::new(),
    })
}

/// Trim line ends and keep at most one blank line in a row.
fn clean(text: &str) -> String {
    let mut out = Vec::new();
    let mut blank = false;
    for line in text.lines() {
        let l = line.trim_end();
        if l.trim().is_empty() {
            if !blank && !out.is_empty() {
                out.push(String::new());
            }
            blank = true;
        } else {
            out.push(l.to_string());
            blank = false;
        }
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

fn decode_text(b: &[u8]) -> String {
    if b.len() >= 2 && b[0] == 0xFE && b[1] == 0xFF {
        let units: Vec<u16> = b[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&b[3..]).into_owned()
    } else {
        b.iter().map(|&c| c as char).collect()
    }
}

fn resolve<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok(),
        o => Some(o),
    }
}

fn info_title(doc: &Document) -> Option<String> {
    let info = resolve(doc, doc.trailer.get(b"Info").ok()?)?
        .as_dict()
        .ok()?;
    let title = resolve(doc, info.get(b"Title").ok()?)?;
    let t = super::tidy(&decode_text(title.as_str().ok()?));
    (!t.is_empty()).then_some(t)
}
