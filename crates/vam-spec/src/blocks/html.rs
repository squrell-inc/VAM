//! `Html(...)` blocks: the fragment is wrapped in a document and goes through the page cleaner,
//! so the same rules apply as for a hand-written page, and its CSS stays inside its block
//! (BK-R61). At publishing the cleaner refuses; a drawing of an older page leaves out.

use vam_page::{check_block, clean, place_block, Block, CleanOptions, FileSource, ReadError};

const ENTRY: &str = "blocks-html.html";

/// One finding about an `Html` block.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HtmlProblem {
    pub warning: bool,
    /// The cleaner's kind, or `fragment` / `runtime_hook` for the compiler's own rules.
    pub kind: String,
    pub message: String,
    pub fix: String,
    /// Line inside the fragment, 1-based.
    pub line: u32,
}

struct Mem<'a> {
    html: Vec<u8>,
    others: Option<&'a dyn FileSource>,
}

impl FileSource for Mem<'_> {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        if path == ENTRY {
            return Ok(self.html.clone());
        }
        match self.others {
            Some(f) => f.read(path, max_bytes),
            None => Err(ReadError::Missing),
        }
    }
}

fn line_of(text: &str, needle: &str) -> u32 {
    let low = text.to_lowercase();
    low.find(needle)
        .map(|i| low[..i].matches('\n').count() as u32 + 1)
        .unwrap_or(1)
}

/// The fragment as the document that the cleaner reads.
fn document(fragment: &str) -> Vec<u8> {
    format!(
        "<!doctype html><html lang=\"en\"><head><title>block</title></head><body>{fragment}</body></html>"
    )
    .into_bytes()
}

/// How a stored page is read again. `designed` when it wears an app's design.
fn stored_options(designed: bool) -> CleanOptions {
    CleanOptions {
        stored: true,
        designed,
        ..CleanOptions::default()
    }
}

/// The fragment as it goes into the drawn page, or the cleaner's first refusal.
pub(crate) fn place_html(
    fragment: &str,
    files: &dyn FileSource,
    designed: bool,
) -> Result<Block, String> {
    let mem = Mem {
        html: document(fragment),
        others: Some(files),
    };
    place_block(ENTRY, &mem, &stored_options(designed)).map_err(|issues| {
        issues
            .iter()
            .find(|i| !i.kind.is_warning())
            .map_or_else(|| "refused".to_string(), |i| i.message.clone())
    })
}

/// What is wrong in a fragment. `stored` when its page was published before, `designed` when
/// its app has a design.
pub(crate) fn check_html(
    fragment: &str,
    files: Option<&dyn FileSource>,
    stored: bool,
    designed: bool,
) -> Vec<HtmlProblem> {
    let mut out = Vec::new();
    let low = fragment.to_lowercase();
    for tag in ["<html", "<head", "<body", "</body", "<title"] {
        if low.contains(tag) {
            out.push(HtmlProblem {
                warning: false,
                kind: "fragment".into(),
                message: format!("Html is a fragment; '{tag}' is not allowed in it"),
                fix: "write only the elements and one <style>, not a whole document".into(),
                line: line_of(fragment, tag),
            });
        }
    }
    if low.contains("data-vam-") {
        out.push(HtmlProblem {
            warning: false,
            kind: "runtime_hook".into(),
            message: "Html cannot hold data-vam-action or other data-vam-* attributes".into(),
            fix: "Html is static; use Form or Button components for actions".into(),
            line: line_of(fragment, "data-vam-"),
        });
    }
    let mem = Mem {
        html: document(fragment),
        others: files,
    };
    let checked = if stored {
        clean(ENTRY, &mem, &stored_options(designed))
    } else {
        let options = CleanOptions {
            designed,
            ..CleanOptions::default()
        };
        check_block(ENTRY, &mem, &options)
    };
    match checked {
        Ok(page) => {
            for w in page.warnings {
                out.push(HtmlProblem {
                    warning: true,
                    kind: w.kind.as_str().into(),
                    message: w.message,
                    fix: w.fix,
                    line: w.line,
                });
            }
        }
        Err(issues) => {
            for i in issues {
                out.push(HtmlProblem {
                    warning: i.kind.is_warning(),
                    kind: i.kind.as_str().into(),
                    message: i.message,
                    fix: i.fix,
                    line: i.line,
                });
            }
        }
    }
    out
}
