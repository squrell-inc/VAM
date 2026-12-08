//! Images and fonts: where they may come from, their types by magic bytes, and their caps
//! (design 4.1 "Images and fonts", PP-R5, PP-R8).

use crate::issue::{IssueKind, PageIssue};
use crate::url::{browser_view, classify, resolve, PathError, UrlKind};
use crate::{html, sink, Asset, Cx, ReadError};
use base64::Engine;
use sha2::{Digest, Sha256};

pub(crate) const PNG: &str = "image/png";
pub(crate) const JPEG: &str = "image/jpeg";
pub(crate) const WEBP: &str = "image/webp";
pub(crate) const GIF: &str = "image/gif";
pub(crate) const AVIF: &str = "image/avif";
pub(crate) const SVG: &str = "image/svg+xml";
pub(crate) const WOFF2: &str = "font/woff2";

/// What the URL loads, which decides the types and places allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UrlUse {
    /// `<img src>`: a workspace image or a `data:image` URL.
    ImgSrc,
    /// CSS `url()` in page CSS: as `ImgSrc`, plus `#id` (an SVG paint server, clip or mask).
    CssImage,
    /// `@font-face src`: a WOFF2 file in the workspace.
    Font,
    /// A `url()` inside an SVG image file: only `#id`, so an image never loads another file.
    SvgFile,
}

/// Why an asset file was refused once it was looked up, kept so a later use of the same path is
/// refused without reading the file again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    Missing,
    /// Its size and the cap it is over.
    TooLarge(u64, usize),
    /// Not one of the allowed types by its first bytes.
    NotAType,
    /// An allowed type, but not for the use it was first found in.
    Type(&'static str),
    /// An SVG image that failed the SVG rules.
    Svg,
}

/// Where a URL was written, for the issue.
pub(crate) struct At<'s> {
    pub(crate) file: &'s str,
    pub(crate) line: u32,
    pub(crate) col: Option<u32>,
}

impl At<'_> {
    pub(crate) fn issue(
        &self,
        kind: IssueKind,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) -> PageIssue {
        let issue = PageIssue::new(kind, self.file, self.line, message, fix);
        match self.col {
            Some(c) => issue.at_col(c),
            None => issue,
        }
    }
}

const FIX_LOCAL: &str = "save the file in the page folder and use a relative path";

/// The type of a file by its first bytes: PNG, JPEG, WebP, GIF, AVIF, SVG or WOFF2.
pub(crate) fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(PNG);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(JPEG);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(GIF);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(WEBP);
    }
    if bytes.starts_with(b"wOF2") {
        return Some(WOFF2);
    }
    if is_avif(bytes) {
        return Some(AVIF);
    }
    if is_svg(bytes) {
        return Some(SVG);
    }
    None
}

/// An ISO-BMFF `ftyp` box whose major or a compatible brand is `avif` or `avis`.
fn is_avif(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = size.clamp(16, bytes.len());
    let brand = |b: &[u8]| b == b"avif" || b == b"avis";
    if brand(&bytes[8..12]) {
        return true;
    }
    bytes[16..end].chunks_exact(4).any(brand)
}

/// UTF-8 text whose first element, after an XML declaration, comments and white space, is `<svg`.
fn is_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if rest.starts_with("<?") {
            match rest.find("?>") {
                Some(i) => rest = rest[i + 2..].trim_start(),
                None => return false,
            }
        } else if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(i) => rest = rest[i + 3..].trim_start(),
                None => return false,
            }
        } else if rest.len() >= 9 && rest[..9].eq_ignore_ascii_case("<!doctype") {
            match rest.find('>') {
                Some(i) => rest = rest[i + 1..].trim_start(),
                None => return false,
            }
        } else {
            break;
        }
    }
    rest.starts_with("<svg")
        && rest[4..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_whitespace() || c == '>' || c == '/')
}

fn fits(use_: UrlUse, mime: &str) -> bool {
    match use_ {
        UrlUse::Font => mime == WOFF2,
        _ => mime != WOFF2,
    }
}

fn wrong_type(use_: UrlUse, mime: &str) -> String {
    match use_ {
        UrlUse::Font => format!("a font must be WOFF2, this file is {mime}"),
        _ => format!("an image must be PNG, JPEG, WebP, GIF, AVIF or SVG, this file is {mime}"),
    }
}

impl<'a> Cx<'a> {
    /// Checks a URL that loads an image or a font. Returns the text to write in its place (the
    /// page-relative path for a workspace file), or `None` when refused (the issue is recorded).
    pub(crate) fn load_url(
        &mut self,
        raw: &str,
        use_: UrlUse,
        ref_dir: &str,
        at: &At<'_>,
    ) -> Option<String> {
        let url = browser_view(raw);
        match classify(&url) {
            UrlKind::Fragment => {
                if matches!(use_, UrlUse::CssImage | UrlUse::SvgFile) {
                    Some(url)
                } else {
                    self.report(at.issue(
                        IssueKind::OutsideAddress,
                        format!("`{url}` names no file"),
                        FIX_LOCAL,
                    ));
                    None
                }
            }
            UrlKind::Data if use_ != UrlUse::SvgFile => self.data_url(url, use_, at),
            UrlKind::Relative if use_ != UrlUse::SvgFile => match resolve(ref_dir, &url) {
                Ok(path) => self.workspace_file(path, use_, at),
                Err(PathError::Outside) => {
                    self.report(at.issue(
                        IssueKind::OutsideAddress,
                        format!("`{url}` points outside the page folder"),
                        FIX_LOCAL,
                    ));
                    None
                }
                Err(PathError::Unsupported(why)) => {
                    self.report(at.issue(
                        IssueKind::AssetMissing,
                        format!("`{url}`: {why}"),
                        "use the plain relative path of a file in the page folder",
                    ));
                    None
                }
            },
            _ if use_ == UrlUse::SvgFile => {
                self.report(at.issue(
                    IssueKind::OutsideAddress,
                    format!("an SVG image may refer only to `#id` in itself, not `{url}`"),
                    "draw the shape inside the SVG file",
                ));
                None
            }
            _ => {
                self.report(at.issue(
                    IssueKind::OutsideAddress,
                    format!("`{url}` is not a workspace file or a small data:image URL"),
                    FIX_LOCAL,
                ));
                None
            }
        }
    }

    fn data_url(&mut self, url: String, use_: UrlUse, at: &At<'_>) -> Option<String> {
        if url.len() > self.limits.data_url_bytes {
            self.report(at.issue(
                IssueKind::AssetTooLarge,
                format!(
                    "a data: URL of {} bytes is over the {} byte cap",
                    url.len(),
                    self.limits.data_url_bytes
                ),
                FIX_LOCAL,
            ));
            return None;
        }
        if use_ == UrlUse::Font {
            self.report(at.issue(
                IssueKind::AssetType,
                "a font must be a WOFF2 file in the workspace, not a data: URL",
                FIX_LOCAL,
            ));
            return None;
        }
        let Some((declared, bytes)) = decode_data_url(&url) else {
            self.report(at.issue(
                IssueKind::AssetType,
                "the data: URL cannot be decoded",
                "use base64 or a file in the page folder",
            ));
            return None;
        };
        if !declared.starts_with("image/") {
            self.report(at.issue(
                IssueKind::AssetType,
                format!("only data:image URLs are allowed, not data:{declared}"),
                FIX_LOCAL,
            ));
            return None;
        }
        match sniff(&bytes) {
            Some(mime) if mime == declared && mime != WOFF2 => {
                if mime == SVG {
                    let label = at.file.to_string();
                    if !self.check_svg_file(&bytes, &label, at.line) {
                        return None;
                    }
                }
                Some(url)
            }
            found => {
                self.report(at.issue(
                    IssueKind::AssetType,
                    format!(
                        "the data: URL says {declared} but its bytes are {}",
                        found.unwrap_or("not an allowed type")
                    ),
                    "use PNG, JPEG, WebP, GIF, AVIF or SVG with the matching type",
                ));
                None
            }
        }
    }

    fn workspace_file(&mut self, path: String, use_: UrlUse, at: &At<'_>) -> Option<String> {
        if let Some(known) = self.assets.iter().find(|a| a.path == path) {
            if fits(use_, &known.mime) {
                return Some(path);
            }
            let msg = wrong_type(use_, &known.mime);
            self.report(at.issue(IssueKind::AssetType, msg, FIX_LOCAL));
            return None;
        }
        let ws = self.ws_path(&path);
        if let Some(&refused) = self.refused_assets.get(&path) {
            // Read once already and refused: say so again here without reading it again. A file
            // of the wrong type for its first use may still fit this one, so that one is re-read.
            if !matches!(refused, Refused::Type(mime) if fits(use_, mime)) {
                self.report_refused(&ws, refused, use_, at);
                return None;
            }
        }
        if self.assets.len() >= self.limits.assets {
            if !self.assets_capped {
                self.assets_capped = true;
                let cap = self.limits.assets;
                self.report(at.issue(
                    IssueKind::TooManyAssets,
                    format!("the page uses more than {cap} files"),
                    "use fewer images and fonts",
                ));
            }
            return None;
        }
        let max = self.limits.asset_bytes();
        let bytes = match self.read(&ws, max) {
            Ok(b) => b,
            Err(ReadError::Missing) => {
                return self.refuse_asset(path, &ws, Refused::Missing, use_, at);
            }
            Err(ReadError::TooLarge { bytes }) => {
                return self.refuse_asset(path, &ws, Refused::TooLarge(bytes, max), use_, at);
            }
        };
        let Some(mime) = sniff(&bytes) else {
            return self.refuse_asset(path, &ws, Refused::NotAType, use_, at);
        };
        if !fits(use_, mime) {
            return self.refuse_asset(path, &ws, Refused::Type(mime), use_, at);
        }
        let cap = if mime == WOFF2 {
            self.limits.font_bytes
        } else {
            self.limits.image_bytes
        };
        if bytes.len() > cap {
            let refused = Refused::TooLarge(bytes.len() as u64, cap);
            return self.refuse_asset(path, &ws, refused, use_, at);
        }
        if self.asset_total + bytes.len() > self.limits.asset_total_bytes {
            if !self.assets_capped {
                self.assets_capped = true;
                let cap = self.limits.asset_total_bytes;
                self.report(at.issue(
                    IssueKind::TooManyAssets,
                    format!("the page's files are over {cap} bytes together"),
                    "use fewer or smaller images and fonts",
                ));
            }
            return None;
        }
        if mime == SVG && !self.check_svg_file(&bytes, &ws, 1) {
            self.refused_assets.insert(path, Refused::Svg);
            return None;
        }
        self.asset_total += bytes.len();
        self.assets.push(Asset {
            path: path.clone(),
            digest: hex(&Sha256::digest(&bytes)),
            mime: mime.to_string(),
            bytes: bytes.len() as u64,
        });
        Some(path)
    }

    fn refuse_asset(
        &mut self,
        path: String,
        ws: &str,
        refused: Refused,
        use_: UrlUse,
        at: &At<'_>,
    ) -> Option<String> {
        self.report_refused(ws, refused, use_, at);
        self.refused_assets.insert(path, refused);
        None
    }

    fn report_refused(&mut self, ws: &str, refused: Refused, use_: UrlUse, at: &At<'_>) {
        let issue = match refused {
            Refused::Missing => at.issue(
                IssueKind::AssetMissing,
                format!("`{ws}` is not in the workspace"),
                FIX_LOCAL,
            ),
            Refused::TooLarge(bytes, cap) => at.issue(
                IssueKind::AssetTooLarge,
                format!("`{ws}` is {bytes} bytes, over the {cap} byte cap"),
                "make the file smaller",
            ),
            Refused::NotAType => at.issue(
                IssueKind::AssetType,
                format!("`{ws}` is not PNG, JPEG, WebP, GIF, AVIF, SVG or WOFF2 (checked by its first bytes)"),
                "convert it to one of those types",
            ),
            Refused::Type(mime) => at.issue(IssueKind::AssetType, wrong_type(use_, mime), FIX_LOCAL),
            Refused::Svg => at.issue(
                IssueKind::AssetType,
                format!("the SVG image `{ws}` was refused; see its issues"),
                "save a plain SVG with one svg element and no scripts or external references",
            ),
        };
        self.report(issue);
    }

    /// Cleans an SVG image with the SVG rules (design 4.1). Its bytes are stored as written, so
    /// anything an XML parser would read differently from the HTML parser (a DOCTYPE, entities,
    /// processing instructions) is refused. Returns whether it passed.
    pub(crate) fn check_svg_file(&mut self, bytes: &[u8], file: &str, line: u32) -> bool {
        let refuse = |cx: &mut Cx<'_>, why: &str| {
            cx.report(PageIssue::new(
                IssueKind::AssetType,
                file,
                line,
                format!("SVG image: {why}"),
                "save a plain SVG with one svg element and no scripts or external references",
            ));
            false
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return refuse(self, "not UTF-8");
        };
        let lower = text.to_ascii_lowercase();
        if lower.contains("<!doctype") || lower.contains("<!entity") {
            return refuse(self, "a DOCTYPE or entity declaration is not allowed");
        }
        let body = text.trim_start_matches('\u{feff}').trim_start();
        let pis = lower.matches("<?").count();
        let leading_decl = body.starts_with("<?xml ") || body.starts_with("<?xml?");
        if pis > usize::from(leading_decl) {
            return refuse(self, "processing instructions are not allowed");
        }
        let parsed = sink::parse(text, &self.limits);
        if let Some((kind, at)) = parsed.stopped {
            let limits = self.limits;
            self.report(html::cap_issue(kind, file, at, &limits));
            return false;
        }
        match html::single_svg_root(&parsed) {
            Some(svg) => html::check_svg_file(self, &parsed, &svg, file),
            None => refuse(self, "the file must hold exactly one svg element"),
        }
    }
}

/// `data:[<type>][;params][;base64],<data>` as (lowercased type, decoded bytes).
fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let rest = url.get(5..)?;
    let comma = rest.find(',')?;
    let (meta, payload) = (&rest[..comma], &rest[comma + 1..]);
    let mut parts = meta.split(';');
    let mut mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    if mime == "image/jpg" {
        mime = JPEG.to_string();
    }
    let base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    let raw = percent_decode(payload)?;
    let bytes = if base64 {
        let compact: Vec<u8> = raw
            .into_iter()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
        base64::engine::general_purpose::GeneralPurpose::new(
            &base64::alphabet::STANDARD,
            base64::engine::GeneralPurposeConfig::new()
                .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
        )
        .decode(compact)
        .ok()?
    } else {
        raw
    };
    Some((mime, bytes))
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = (*bytes.get(i + 1)? as char).to_digit(16)?;
            let lo = (*bytes.get(i + 2)? as char).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
