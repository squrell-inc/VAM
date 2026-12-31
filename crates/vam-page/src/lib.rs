//! `vam-page`: the Page cleaner (design `page-protocol.md` section 4.2).
//!
//! [`clean`] checks an agent's HTML page (one entry file plus the CSS, images and fonts under its
//! folder) against the format 1 rules and returns either a [`CleanPage`] or every [`PageIssue`]
//! found. It refuses, it never strips: a page that breaks a rule is not stored at all, so the
//! stored page is what the agent wrote. The clean `body` and `css` are still re-serialised from
//! the parsed, allowlisted tree, never copied from the source text.
//!
//! The crate is pure: no I/O, no async. Files come through [`FileSource`].

mod asset;
mod block;
mod css;
mod design;
mod house;
mod html;
mod issue;
mod moves;
mod part;
mod rules;
mod sink;
mod url;

pub use design::{
    check_design, design_classes, Design, DesignClass, DesignFile, DesignNames, Motion,
    MAX_DESIGN_BYTES, MAX_DESIGN_PRINT_BYTES,
};
pub use house::{HOUSE_COLOURS, HOUSE_SIZES, READABLE_PAIRS};
pub use issue::{IssueKind, PageIssue, Severity};
pub use moves::{moves, Moved};
pub use part::{
    clean_part, part_class_allowed, part_class_places, part_holds_pressed, part_presses,
    part_style_property, send_part, style_value_fault, Press, Sends, PART_CLASS_PREFIXES,
    PART_EFFECTS,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Every page issue list handed back to an agent starts with this text.
pub const INVALID_PAGE_PREFIX: &str = "invalid page: ";

/// The page format this cleaner writes.
pub const FORMAT: u32 = 1;

/// Why a [`FileSource`] gave no bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// The file does not exist, or the source will not read it.
    Missing,
    /// The file is over the `max_bytes` the cleaner asked for; `bytes` is its size.
    TooLarge { bytes: u64 },
}

/// Where the cleaner reads the page's files. Paths are workspace paths: the entry as given to
/// [`clean`], and other files joined onto the entry's folder.
pub trait FileSource {
    /// The file's bytes. A file over `max_bytes` should be refused with
    /// [`ReadError::TooLarge`] without reading it; the cleaner checks the length again anyway.
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError>;
}

/// Caps from design 4.1. A caller may pass smaller caps; larger ones are lowered to the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The entry HTML file, in bytes.
    pub html_bytes: usize,
    /// All page CSS (`<style>` blocks and linked files), in bytes.
    pub css_bytes: usize,
    /// Elements in the page, inline SVG included.
    pub elements: usize,
    /// Element nesting depth below `body`.
    pub depth: usize,
    /// Distinct asset files.
    pub assets: usize,
    /// All asset files together, in bytes.
    pub asset_total_bytes: usize,
    /// One image file, in bytes.
    pub image_bytes: usize,
    /// One font file, in bytes.
    pub font_bytes: usize,
    /// One inline `data:` URL, in bytes.
    pub data_url_bytes: usize,
}

const KIB: usize = 1024;
const MIB: usize = 1024 * 1024;

impl Default for Limits {
    fn default() -> Self {
        Limits {
            html_bytes: 512 * KIB,
            css_bytes: 128 * KIB,
            elements: 5_000,
            depth: 32,
            assets: 40,
            asset_total_bytes: 20 * MIB,
            image_bytes: 5 * MIB,
            font_bytes: 2 * MIB,
            data_url_bytes: 32 * KIB,
        }
    }
}

impl Limits {
    /// The caps in force: each one the smaller of the caller's and the default.
    pub fn effective(&self) -> Limits {
        self.at_most(Limits::default())
    }

    fn at_most(&self, d: Limits) -> Limits {
        Limits {
            html_bytes: self.html_bytes.min(d.html_bytes),
            css_bytes: self.css_bytes.min(d.css_bytes),
            elements: self.elements.min(d.elements),
            depth: self.depth.min(d.depth),
            assets: self.assets.min(d.assets),
            asset_total_bytes: self.asset_total_bytes.min(d.asset_total_bytes),
            image_bytes: self.image_bytes.min(d.image_bytes),
            font_bytes: self.font_bytes.min(d.font_bytes),
            data_url_bytes: self.data_url_bytes.min(d.data_url_bytes),
        }
    }

    /// The largest single image or font file: the read cap for an asset, whose type is known only
    /// once it is read.
    pub(crate) fn asset_bytes(&self) -> usize {
        self.image_bytes.max(self.font_bytes)
    }
}

/// The most elements of a page that VAM draws itself from Blocks (AL-R111). A page an agent wrote
/// keeps the default.
pub const MAX_DRAWN_ELEMENTS: usize = 15_000;

/// The most CSS of a page drawn with an app's design, which stands beside VAM's own
/// (full-apps FA-R343).
pub const MAX_DESIGNED_CSS_BYTES: usize = 192 * KIB;

/// See [`CleanOptions::whole`].
pub const WHOLE_TIMES: usize = 8;

/// Options for one [`clean`] call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanOptions {
    pub limits: Limits,
    /// Font families the page may name without a warning: the bundled and uploaded fonts.
    pub allowed_fonts: Vec<String>,
    /// VAM drew this page from Blocks: `limits.elements` may go up to [`MAX_DRAWN_ELEMENTS`], and
    /// the page CSS is printed without line breaks and extra spaces (AL-R204).
    /// Never set it for HTML that an agent wrote.
    pub drawn: bool,
    /// The CSS was published before and is read again to be drawn: a name that only the writing of
    /// a page refuses passes (`@property --b-*` and `--h-*`, keyframes `vam-*` and `h-*`).
    pub stored: bool,
    /// Only to learn which files a drawn page uses with all its rows: `limits.elements` and
    /// `limits.html_bytes` may go up to [`WHOLE_TIMES`] those of a drawn page. The result is
    /// never stored or shown.
    pub whole: bool,
    /// The page is drawn with an app's design: an `Html` block registers no property.
    pub designed: bool,
}

impl CleanOptions {
    /// The caps in force for this call.
    fn effective_limits(&self) -> Limits {
        let mut most = Limits::default();
        if self.drawn {
            most.elements = MAX_DRAWN_ELEMENTS;
            most.css_bytes = MAX_DESIGNED_CSS_BYTES;
            if self.whole {
                most.elements *= WHOLE_TIMES;
                most.html_bytes *= WHOLE_TIMES;
            }
        }
        self.limits.at_most(most)
    }
}

/// One file the page uses, checked by its magic bytes. `path` is relative to the entry's folder
/// and is exactly the text the clean `body` and `css` use to refer to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub path: String,
    /// sha256, lowercase hex.
    pub digest: String,
    pub mime: String,
    pub bytes: u64,
}

/// A page that passed every rule (design section 3). Lane 2 stores it as is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanPage {
    pub format: u32,
    /// From `<title>`; empty when the page has none.
    pub title: String,
    /// From `<html lang>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    /// All page CSS in source order, re-serialised by the CSS parser.
    pub css: String,
    /// The children of `body`, re-serialised from the allowlisted tree.
    pub body: String,
    pub assets: Vec<Asset>,
    /// Font families the page names (not generic families), in first-use order.
    pub fonts: Vec<String>,
    /// `data-vam-action` names, in first-use order.
    pub actions: Vec<String>,
    /// Lint, never blocking.
    pub warnings: Vec<PageIssue>,
}

/// Checks the page whose entry HTML file is `entry` (a workspace path) and returns a clean page,
/// or all issues found (errors first, then warnings). Does no I/O beyond `files`.
pub fn clean(
    entry: &str,
    files: &dyn FileSource,
    opts: &CleanOptions,
) -> Result<CleanPage, Vec<PageIssue>> {
    html::clean_page(entry, files, opts)
}

/// [`clean`] for the fragment of one `Html` block that is being written: every rule of its CSS
/// stays inside the block, and it takes no name of VAM (BK-R61).
pub fn check_block(
    entry: &str,
    files: &dyn FileSource,
    opts: &CleanOptions,
) -> Result<CleanPage, Vec<PageIssue>> {
    html::clean_block(entry, files, opts, block::Mode::Refuse).map(|(page, _)| page)
}

/// The fragment of one `Html` block of a page that is drawn: what [`check_block`] refuses is left
/// out, and the rest is written anew.
#[derive(Debug, Clone)]
pub struct Block {
    /// The elements, without any `<style>`.
    pub body: String,
    css: Vec<block::Placed>,
}

impl Block {
    /// The block's CSS with every rule under `.wrap`, the class of the box that holds the body.
    /// Empty when there is none.
    pub fn css(&self, wrap: &str) -> String {
        let chunks = self.css.iter();
        chunks
            .filter_map(|c| block::wrapped(&c.free, &c.nested, wrap))
            .collect()
    }
}

/// Reads the fragment of one `Html` block, as it stands in the document `entry`, to draw it.
pub fn place_block(
    entry: &str,
    files: &dyn FileSource,
    opts: &CleanOptions,
) -> Result<Block, Vec<PageIssue>> {
    let (page, css) = html::clean_block(entry, files, opts, block::Mode::Place)?;
    Ok(Block {
        body: page.body,
        css,
    })
}

/// Shared state for one `clean` call.
pub(crate) struct Cx<'a> {
    pub(crate) files: &'a dyn FileSource,
    pub(crate) limits: Limits,
    /// The page comes from Blocks: its CSS is printed tight, and it may have `DRAWN_DATA_ATTRS`.
    pub(crate) drawn: bool,
    /// One filling of an app's HTML part: the rules of `part.rs` hold too.
    pub(crate) part: bool,
    /// See [`CleanOptions::stored`].
    pub(crate) stored: bool,
    /// The fragment of an `Html` block: the rules of `block.rs` hold too.
    pub(crate) block: Option<block::Mode>,
    /// See [`CleanOptions::designed`].
    pub(crate) designed: bool,
    /// The entry's workspace folder, empty or ending in `/`.
    pub(crate) root: String,
    pub(crate) issues: Vec<PageIssue>,
    pub(crate) warnings: Vec<PageIssue>,
    pub(crate) assets: Vec<Asset>,
    pub(crate) asset_total: usize,
    pub(crate) assets_capped: bool,
    /// Families named in the page: (family, file, line, col).
    pub(crate) named_fonts: Vec<(String, String, u32, Option<u32>)>,
    /// Families the page declares with `@font-face`, lowercased.
    pub(crate) declared_fonts: Vec<String>,
    pub(crate) allowed_fonts: Vec<String>,
    pub(crate) actions: Vec<String>,
    pub(crate) chromium_warned: Vec<String>,
    /// Reads that failed, by workspace path, so each distinct path is read at most once.
    pub(crate) failed_reads: HashMap<String, ReadError>,
    /// Asset files read once and refused, by page-relative path: the refusal, reported again at
    /// each later use without reading the file again.
    pub(crate) refused_assets: HashMap<String, asset::Refused>,
}

impl<'a> Cx<'a> {
    /// The state of a call that has found nothing yet, under the rules of a page as it is written.
    pub(crate) fn new(files: &'a dyn FileSource, limits: Limits) -> Self {
        Cx {
            files,
            limits,
            drawn: false,
            part: false,
            stored: false,
            block: None,
            designed: false,
            root: String::new(),
            issues: Vec::new(),
            warnings: Vec::new(),
            assets: Vec::new(),
            asset_total: 0,
            assets_capped: false,
            named_fonts: Vec::new(),
            declared_fonts: Vec::new(),
            allowed_fonts: Vec::new(),
            actions: Vec::new(),
            chromium_warned: Vec::new(),
            failed_reads: Default::default(),
            refused_assets: Default::default(),
        }
    }

    /// Reads a workspace file through the source, at most once per path when the read fails.
    pub(crate) fn read(&mut self, ws: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        match self.failed_reads.get(ws) {
            Some(ReadError::Missing) => return Err(ReadError::Missing),
            Some(&ReadError::TooLarge { bytes }) if bytes > max_bytes as u64 => {
                return Err(ReadError::TooLarge { bytes })
            }
            _ => {}
        }
        let result = self.files.read(ws, max_bytes);
        if let Err(e) = result {
            self.failed_reads.insert(ws.to_string(), e);
        }
        result
    }

    pub(crate) fn report(&mut self, issue: PageIssue) {
        if issue.kind.is_warning() {
            self.warnings.push(issue);
        } else {
            self.issues.push(issue);
        }
    }

    /// The workspace path of a page-relative path.
    pub(crate) fn ws_path(&self, page_rel: &str) -> String {
        format!("{}{}", self.root, page_rel)
    }

    pub(crate) fn name_font(&mut self, family: &str, file: &str, line: u32, col: Option<u32>) {
        let family = family.trim();
        if family.is_empty() {
            return;
        }
        self.named_fonts
            .push((family.to_string(), file.to_string(), line, col));
    }

    pub(crate) fn add_action(&mut self, name: &str) {
        if !self.actions.iter().any(|a| a == name) {
            self.actions.push(name.to_string());
        }
    }

    pub(crate) fn chromium_only(&mut self, feature: &str, file: &str, line: u32, col: u32) {
        if self.chromium_warned.iter().any(|f| f == feature) {
            return;
        }
        self.chromium_warned.push(feature.to_string());
        self.report(
            PageIssue::new(
                IssueKind::ChromiumOnly,
                file,
                line,
                format!("`{feature}` works only in Chromium; Safari and Firefox ignore it"),
                "keep the page readable without it",
            )
            .at_col(col),
        );
    }

    /// Distinct named families, and an `UnknownFont` warning for each one that is neither allowed
    /// nor declared by the page.
    pub(crate) fn finish_fonts(&mut self) -> Vec<String> {
        let mut fonts: Vec<String> = Vec::new();
        let named = std::mem::take(&mut self.named_fonts);
        for (family, file, line, col) in named {
            let lower = family.to_lowercase();
            if fonts.iter().any(|f| f.to_lowercase() == lower) {
                continue;
            }
            fonts.push(family.clone());
            let known = self.allowed_fonts.iter().any(|f| f.to_lowercase() == lower)
                || self.declared_fonts.contains(&lower);
            if !known {
                let mut issue = PageIssue::new(
                    IssueKind::UnknownFont,
                    &file,
                    line,
                    format!("font `{family}` is not bundled, uploaded or declared in the page"),
                    "use a bundled font, an uploaded brand font, or an @font-face with a WOFF2 file in the workspace",
                );
                if let Some(c) = col {
                    issue = issue.at_col(c);
                }
                self.report(issue);
            }
        }
        fonts
    }
}

#[cfg(test)]
mod tests;
