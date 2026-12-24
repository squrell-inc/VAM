//! An app's own print style (`printCss` in `page.json`, CO-R205 to CO-R210).
//!
//! The file goes through the page cleaner by itself first, so what comes out is printed from the
//! parsed CSS: it is whole, holds no markup and names only files of the app folder. Only that text
//! is put inside `@media print`, so nothing in the file can close the wrapper and reach the screen.

use super::render::{mini_page, Mem, ENTRY};
use super::template as t;
use vam_page::{clean, CleanOptions, FileSource, PageIssue, ReadError};

/// The print style file, in bytes. It leaves most of the page CSS cap to the page itself.
pub const MAX_PRINT_CSS_BYTES: usize = 32 * 1024;

/// Why a print style was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrintCssError {
    /// The app folder does not hold the file.
    Missing,
    /// The file breaks a rule; the text names the file and, where there is one, the line.
    Refused(String),
}

impl std::fmt::Display for PrintCssError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrintCssError::Missing => f.write_str("the file is not in the app folder"),
            PrintCssError::Refused(text) => f.write_str(text),
        }
    }
}

/// Reads and checks the print style `file` and returns the CSS to add to the page, applied only on
/// paper.
pub fn print_css(file: &str, files: &dyn FileSource) -> Result<String, PrintCssError> {
    let refused = |line: Option<usize>, why: &str| {
        PrintCssError::Refused(match line {
            Some(n) => format!("{file}:{n}: {why}"),
            None => format!("{file}: {why}"),
        })
    };
    let too_large = |bytes: u64| {
        refused(
            None,
            &format!("the file is {bytes} bytes; a print style is at most {MAX_PRINT_CSS_BYTES}"),
        )
    };
    let bytes = files.read(file, MAX_PRINT_CSS_BYTES).map_err(|e| match e {
        ReadError::Missing => PrintCssError::Missing,
        ReadError::TooLarge { bytes } => too_large(bytes),
    })?;
    if bytes.len() > MAX_PRINT_CSS_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| refused(None, "the file is not UTF-8"))?;
    if let Some(at) = text.to_ascii_lowercase().find("</style") {
        let line = text[..at].matches('\n').count() + 1;
        return Err(refused(Some(line), "CSS may not contain `</style`"));
    }
    if let Some(line) = unbalanced(text) {
        return Err(refused(Some(line), "a `{` or `}` has no partner"));
    }
    let link = format!("<link rel=\"stylesheet\" href=\"{}\">", t::esc(file));
    let own = checked(&link, files).map_err(PrintCssError::Refused)?;
    let wrapped = format!("@media print {{\n{own}\n}}");
    // Some at-rules may not sit inside `@media`: say so now, not when the page is opened.
    checked(&format!("<style>{wrapped}</style>"), files)
        .map_err(|e| PrintCssError::Refused(format!("{file}: inside @media print: {e}")))
}

/// The CSS of a page whose head is `head`, or the cleaner's first refusal.
fn checked(head: &str, files: &dyn FileSource) -> Result<String, String> {
    let mem = Mem {
        html: mini_page(head).into_bytes(),
        others: files,
    };
    clean(ENTRY, &mem, &CleanOptions::default())
        .map(|p| p.css)
        .map_err(|issues| {
            issues
                .iter()
                .find(|i| !i.kind.is_warning())
                .map_or_else(|| "refused".to_string(), issue_text)
        })
}

fn issue_text(i: &PageIssue) -> String {
    format!("{}:{}: {} ({})", i.file, i.line, i.message, i.fix)
}

/// The line of the first brace without a partner, comments and strings left out. The CSS parser
/// would close an open block at the end of the file by itself, which hides the mistake.
fn unbalanced(css: &str) -> Option<usize> {
    let mut chars = css.chars().peekable();
    let mut line = 1;
    let mut open = Vec::new();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                if chars.next() == Some('\n') {
                    line += 1;
                }
            }
            (_, '\n') => {
                line += 1;
                quote = None;
            }
            (Some(q), c) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '/') if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        line += 1;
                    }
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            (None, '{') => open.push(line),
            (None, '}') if open.pop().is_none() => return Some(line),
            _ => {}
        }
    }
    open.first().copied()
}
