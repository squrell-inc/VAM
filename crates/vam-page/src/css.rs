//! Page CSS, parsed and re-printed with lightningcss (design 4.1 "CSS", PP-R5, R6, R64 to R66).
//!
//! Each `<style>` block, linked `.css` file and `style` attribute is parsed with error recovery
//! off (a parse error refuses the page), checked by a visitor that also rewrites asset URLs to
//! their page-relative path, and printed back from the parsed tree. A second pass tokenises the
//! source and refuses any URL the visitor did not judge, so a value lightningcss keeps in a form
//! the visitor does not reach still cannot load anything.
//!
//! Before any of that, a token pre-pass ([`prescan`]) refuses CSS nested deeper than
//! [`NESTING_CAP`] (the parser recurses per block, and a stack overflow aborts the process rather
//! than panicking), cascade layers named `vam` or `vam.*` (PP-R78: they would outrank
//! `vam.locked`, PP-R17) and `attr()` (it can build a URL from an attribute, PP-R6).

use crate::asset::{At, UrlUse};
use crate::block::{self, Placed};
use crate::issue::{IssueKind, PageIssue};
use crate::url::browser_view;
use crate::Cx;
use lightningcss::error::ParserError;
use lightningcss::properties::custom::{Function, Token, TokenOrValue};
use lightningcss::properties::font::FontFamily;
use lightningcss::properties::Property;
use lightningcss::rules::font_face::{FontFaceProperty, Source};
use lightningcss::rules::CssRule;
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleAttribute, StyleSheet};
use lightningcss::traits::ToCss;
use lightningcss::values::image::Image;
use lightningcss::values::url::Url;
use lightningcss::visitor::{Visit, VisitTypes, Visitor};
use std::collections::HashSet;
use std::convert::Infallible;

/// One piece of page CSS in source order: a `<style>` block or a linked file.
pub(crate) struct CssChunk {
    /// Workspace path, for issues.
    pub(crate) file: String,
    /// The 1-based line the CSS text starts on.
    pub(crate) line: u32,
    pub(crate) text: String,
    /// Page-relative folder URLs in this CSS are read from.
    pub(crate) ref_dir: String,
}

/// Functions whose string arguments are URLs that load something.
const URL_FUNCTIONS: &[&str] = &[
    "url",
    "src",
    "image-set",
    "-webkit-image-set",
    "image",
    "-webkit-image",
    "cross-fade",
    "-webkit-cross-fade",
    "element",
    "-moz-element",
];

/// Properties that bind script in old engines; refused whatever their value.
const SCRIPT_PROPERTIES: &[&str] = &["behavior", "-moz-binding"];

const CHROMIUM_ONLY: &[&str] = &["field-sizing", "interpolate-size"];

/// Checks and prints every chunk; returns the page CSS (empty when any chunk was refused). The
/// CSS of an `Html` block that is drawn goes into `placed` instead.
pub(crate) fn sheets(cx: &mut Cx<'_>, chunks: &[CssChunk], placed: &mut Vec<Placed>) -> String {
    let mut out = Vec::new();
    for chunk in chunks {
        if let Some(css) = sheet(cx, chunk, placed) {
            out.push(css);
        }
    }
    out.join(if cx.drawn { "" } else { "\n" })
}

fn sheet(cx: &mut Cx<'_>, chunk: &CssChunk, placed: &mut Vec<Placed>) -> Option<String> {
    if !prescan(cx, &chunk.text, &chunk.file, chunk.line) {
        return None;
    }
    let options = ParserOptions {
        filename: chunk.file.clone(),
        error_recovery: false,
        ..ParserOptions::default()
    };
    let mut parsed = match StyleSheet::parse(&chunk.text, options) {
        Ok(s) => s,
        Err(e) => {
            let kind = match e.kind {
                ParserError::UnexpectedImportRule | ParserError::UnexpectedNamespaceRule => {
                    IssueKind::CssImport
                }
                _ => IssueKind::CssParse,
            };
            let (line0, col) = e.loc.map(|l| (l.line, l.column)).unwrap_or((0, 1));
            cx.report(css_issue(
                kind,
                &chunk.file,
                chunk.line + line0,
                col,
                &e.kind.to_string(),
            ));
            return None;
        }
    };
    let before = cx.issues.len();
    let mut check = Check::new(
        cx,
        &chunk.file,
        chunk.line,
        &chunk.ref_dir,
        UrlUse::CssImage,
    );
    let _ = parsed.visit(&mut check);
    check.gate(&chunk.text);
    if let Some(mode) = cx.block {
        let mut held = Vec::new();
        let block = block::place(&mut parsed, cx.designed, &mut held);
        match mode {
            block::Mode::Refuse => {
                for held in held {
                    let (line0, col) = held.at;
                    let issue = PageIssue::new(
                        IssueKind::CssParse,
                        &chunk.file,
                        chunk.line + line0,
                        held.why,
                        "style only what stands in the block, with names of your own",
                    );
                    cx.report(issue.at_col(col));
                }
            }
            block::Mode::Place => placed.extend(block.filter(|_| cx.issues.len() == before)),
        }
        return None;
    }
    let printer = PrinterOptions {
        minify: cx.drawn,
        ..PrinterOptions::default()
    };
    let printed = match parsed.to_css(printer) {
        Ok(r) => r.code,
        Err(e) => {
            cx.report(css_issue(
                IssueKind::CssParse,
                &chunk.file,
                chunk.line,
                1,
                &e.to_string(),
            ));
            return None;
        }
    };
    if contains_style_end(&printed) {
        cx.report(css_issue(
            IssueKind::CssParse,
            &chunk.file,
            chunk.line,
            1,
            "CSS may not contain `</style`",
        ));
        return None;
    }
    (cx.issues.len() == before).then_some(printed)
}

/// Checks a `style` attribute and returns its declarations printed from the parsed tree.
pub(crate) fn style_attr(
    cx: &mut Cx<'_>,
    value: &str,
    file: &str,
    line: u32,
    ref_dir: &str,
    use_: UrlUse,
) -> Option<String> {
    if !prescan(cx, value, file, line) {
        return None;
    }
    let options = ParserOptions {
        filename: file.to_string(),
        error_recovery: false,
        ..ParserOptions::default()
    };
    let mut attr = match StyleAttribute::parse(value, options) {
        Ok(a) => a,
        Err(e) => {
            let (line0, col) = e.loc.map(|l| (l.line, l.column)).unwrap_or((0, 1));
            cx.report(css_issue(
                IssueKind::CssParse,
                file,
                line + line0,
                col,
                &format!("style attribute: {}", e.kind),
            ));
            return None;
        }
    };
    let before = cx.issues.len();
    if !attr.declarations.important_declarations.is_empty() {
        cx.report(css_issue(
            IssueKind::CssParse,
            file,
            line,
            1,
            "`!important` is not allowed in a style attribute",
        ));
    }
    let mut check = Check::new(cx, file, line, ref_dir, use_);
    let _ = attr.visit(&mut check);
    check.gate(value);
    let printed = match attr.to_css(PrinterOptions::default()) {
        Ok(r) => r.code,
        Err(e) => {
            cx.report(css_issue(
                IssueKind::CssParse,
                file,
                line,
                1,
                &e.to_string(),
            ));
            return None;
        }
    };
    (cx.issues.len() == before).then_some(printed)
}

fn css_issue(kind: IssueKind, file: &str, line: u32, col: u32, message: &str) -> PageIssue {
    let fix = match kind {
        IssueKind::CssImport => {
            "put the CSS in the page or link a local .css file with <link rel=\"stylesheet\">"
        }
        IssueKind::TooDeep => {
            "flatten the CSS: fewer rules, blocks and functions inside one another"
        }
        IssueKind::ReservedLayer => {
            "name the layer something other than `vam`, or leave the CSS unlayered"
        }
        _ => "fix the CSS so it parses, without the refused feature",
    };
    PageIssue::new(kind, file, line, message, fix).at_col(col)
}

/// How deep CSS blocks (`{}`, `()`, `[]` and functions) may sit inside one another.
pub(crate) const NESTING_CAP: usize = 32;

/// What the pre-pass found, as (0-based line, column) positions.
#[derive(Default)]
struct Prescan {
    too_deep: Option<(u32, u32)>,
    vam_layers: Vec<(u32, u32)>,
    attr: Vec<(u32, u32)>,
}

/// The token pre-pass, run on every piece of page CSS before it is parsed. Returns false (with the
/// issues recorded) when the CSS is refused.
///
/// It tokenises with cssparser, the tokenizer lightningcss parses with, so strings, comments,
/// escapes and `url()` split exactly as the parse will see them. It enters a block only while it
/// is at most [`NESTING_CAP`] deep, so its own recursion is bounded; a block it does not enter is
/// skipped by cssparser without recursion.
pub(crate) fn prescan(cx: &mut Cx<'_>, text: &str, file: &str, line: u32) -> bool {
    let mut found = Prescan::default();
    let mut input = cssparser::ParserInput::new(text);
    let mut parser = cssparser::Parser::new(&mut input);
    prescan_level(&mut parser, 0, &mut found);
    let issue = |kind, (line0, col): (u32, u32), message: String| {
        css_issue(kind, file, line + line0, col, &message)
    };
    if let Some(at) = found.too_deep {
        cx.report(issue(
            IssueKind::TooDeep,
            at,
            format!("CSS blocks are nested more than {NESTING_CAP} deep"),
        ));
        return false;
    }
    let refused = !found.vam_layers.is_empty() || !found.attr.is_empty();
    for at in found.vam_layers {
        cx.report(issue(
            IssueKind::ReservedLayer,
            at,
            "the `vam` cascade layer belongs to the theme and the locked rules".to_string(),
        ));
    }
    for at in found.attr {
        cx.report(issue(
            IssueKind::CssParse,
            at,
            "`attr()` is not allowed".to_string(),
        ));
    }
    !refused
}

fn prescan_level<'i>(parser: &mut cssparser::Parser<'i, '_>, depth: usize, found: &mut Prescan) {
    // In an `@layer` prelude: whether the next identifier starts a layer name.
    let mut layer_name_start: Option<bool> = None;
    loop {
        if found.too_deep.is_some() {
            return;
        }
        let loc = parser.current_source_location();
        let at = (loc.line, loc.column);
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(t) => t.clone(),
            Err(_) => return,
        };
        use cssparser::Token as T;
        let mut opens_layer_fn = false;
        match &token {
            T::WhiteSpace(_) | T::Comment(_) => continue,
            T::AtKeyword(name) => {
                layer_name_start = name.eq_ignore_ascii_case("layer").then_some(true);
            }
            T::Ident(name) => {
                if layer_name_start == Some(true) && is_vam_layer(name) {
                    found.vam_layers.push(at);
                }
                if layer_name_start.is_some() {
                    layer_name_start = Some(false);
                }
            }
            T::Comma if layer_name_start.is_some() => layer_name_start = Some(true),
            T::Semicolon => layer_name_start = None,
            T::Function(name) => {
                if name.eq_ignore_ascii_case("attr") {
                    found.attr.push(at);
                }
                opens_layer_fn = name.eq_ignore_ascii_case("layer");
            }
            _ => {}
        }
        let opens = matches!(
            token,
            T::Function(_) | T::ParenthesisBlock | T::SquareBracketBlock | T::CurlyBracketBlock
        );
        if matches!(token, T::CurlyBracketBlock) {
            layer_name_start = None;
        }
        if !opens {
            continue;
        }
        if depth >= NESTING_CAP {
            found.too_deep = Some(at);
            return;
        }
        let _ = parser.parse_nested_block(|p| {
            if opens_layer_fn {
                layer_fn(p, depth + 1, found);
            } else {
                prescan_level(p, depth + 1, found);
            }
            Ok::<(), cssparser::ParseError<'i, ()>>(())
        });
    }
}

/// A layer name's first identifier that names `vam`. An identifier holding an escaped `.`
/// (`vam\.x`) is a different, single-part name in a browser; it is refused too, to be safe.
fn is_vam_layer(ident: &str) -> bool {
    ident.eq_ignore_ascii_case("vam")
        || ident
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("vam."))
}

/// The inside of `layer(...)`: its first identifier is a layer name.
fn layer_fn<'i>(parser: &mut cssparser::Parser<'i, '_>, depth: usize, found: &mut Prescan) {
    let state = parser.state();
    parser.skip_whitespace();
    let loc = parser.current_source_location();
    if let Ok(cssparser::Token::Ident(name)) = parser.next() {
        if is_vam_layer(name) {
            found.vam_layers.push((loc.line, loc.column));
        }
    }
    parser.reset(&state);
    prescan_level(parser, depth, found);
}

fn contains_style_end(css: &str) -> bool {
    css.to_ascii_lowercase().contains("</style")
}

struct Check<'v, 'a> {
    cx: &'v mut Cx<'a>,
    file: &'v str,
    /// The 1-based line of the CSS text's first line.
    line: u32,
    ref_dir: &'v str,
    use_: UrlUse,
    in_font_face: bool,
    /// Every URL string the visitor judged (allowed or refused), as written.
    judged: HashSet<String>,
    /// Position of the rule being visited: (0-based line, column).
    loc: (u32, u32),
    /// Where `@import` / `@namespace` was already refused: (0-based line, column).
    imports: HashSet<(u32, u32)>,
}

impl<'v, 'a> Check<'v, 'a> {
    fn new(cx: &'v mut Cx<'a>, file: &'v str, line: u32, ref_dir: &'v str, use_: UrlUse) -> Self {
        Check {
            cx,
            file,
            line,
            ref_dir,
            use_,
            in_font_face: false,
            judged: HashSet::new(),
            loc: (0, 1),
            imports: HashSet::new(),
        }
    }

    /// Whether an agent's CSS is being written now, not drawn and not read again. A block says
    /// these names in `block.rs`.
    fn writing(&self) -> bool {
        !self.cx.drawn && !self.cx.stored && self.cx.block.is_none()
    }

    fn refuse_import(&mut self, what: &str, line0: u32, col: u32) {
        if self.imports.insert((line0, col)) {
            self.report(
                IssueKind::CssImport,
                line0,
                col,
                format!("`@{what}` is not allowed"),
            );
        }
    }

    fn report(&mut self, kind: IssueKind, line0: u32, col: u32, message: impl Into<String>) {
        let message = message.into();
        let issue = css_issue(kind, self.file, self.line + line0, col, &message);
        self.cx.report(issue);
    }

    /// Judges one URL; returns the replacement when allowed.
    fn url_text(&mut self, raw: &str, line0: u32, col: u32) -> Option<String> {
        self.judged.insert(raw.to_string());
        let use_ = if self.in_font_face && self.use_ == UrlUse::CssImage {
            UrlUse::Font
        } else {
            self.use_
        };
        let at = At {
            file: self.file,
            line: self.line + line0,
            col: Some(col),
        };
        let ref_dir = self.ref_dir.to_string();
        self.cx.load_url(raw, use_, &ref_dir, &at)
    }

    fn url(&mut self, url: &mut Url<'_>) {
        // `Url::loc` lines are 1-based.
        let raw = url.url.to_string();
        if let Some(replacement) =
            self.url_text(&raw, url.loc.line.saturating_sub(1), url.loc.column)
        {
            if replacement != raw {
                url.url = replacement.into();
            }
        }
    }

    fn families(&mut self, families: &[FontFamily<'_>]) {
        for family in families {
            if let FontFamily::FamilyName(name) = family {
                if let Ok(text) = name.to_css_string(PrinterOptions::default()) {
                    let (line0, col) = self.loc;
                    let file = self.file.to_string();
                    self.cx
                        .name_font(&unquote(&text), &file, self.line + line0, Some(col));
                }
            }
        }
    }

    fn font_face(&mut self, props: &mut [FontFaceProperty<'_>]) {
        self.in_font_face = true;
        for prop in props.iter_mut() {
            match prop {
                FontFaceProperty::FontFamily(FontFamily::FamilyName(name)) => {
                    if let Ok(text) = name.to_css_string(PrinterOptions::default()) {
                        self.cx.declared_fonts.push(unquote(&text).to_lowercase());
                    }
                }
                FontFaceProperty::Source(sources) => {
                    for source in sources.iter_mut() {
                        if let Source::Url(u) = source {
                            self.url(&mut u.url);
                        }
                    }
                }
                FontFaceProperty::Custom(c) => {
                    let _ = c.visit_children(self);
                }
                _ => {}
            }
        }
        self.in_font_face = false;
    }

    /// Tokenises the source and refuses any loading URL the visitor did not judge.
    fn gate(&mut self, text: &str) {
        let mut input = cssparser::ParserInput::new(text);
        let mut parser = cssparser::Parser::new(&mut input);
        self.scan(&mut parser, None);
    }

    fn scan<'i, 't>(&mut self, parser: &mut cssparser::Parser<'i, 't>, function: Option<&str>) {
        loop {
            let loc = parser.current_source_location();
            let token = match parser.next_including_whitespace_and_comments() {
                Ok(t) => t.clone(),
                Err(_) => return,
            };
            match token {
                cssparser::Token::AtKeyword(name)
                    if name.eq_ignore_ascii_case("import")
                        || name.eq_ignore_ascii_case("namespace") =>
                {
                    // Nested or misplaced, lightningcss may keep it as an unknown rule.
                    let what = name.to_ascii_lowercase();
                    self.refuse_import(&what, loc.line, loc.column);
                }
                cssparser::Token::UnquotedUrl(u) => self.gate_url(&u, loc),
                cssparser::Token::QuotedString(s) if function.is_some_and(is_url_function) => {
                    self.gate_url(&s, loc)
                }
                cssparser::Token::Function(name) => {
                    let name = name.to_ascii_lowercase();
                    let _ = parser.parse_nested_block(|p| {
                        self.scan(p, Some(&name));
                        Ok::<(), cssparser::ParseError<'i, ()>>(())
                    });
                }
                cssparser::Token::ParenthesisBlock => {
                    let _ = parser.parse_nested_block(|p| {
                        self.scan(p, function);
                        Ok::<(), cssparser::ParseError<'i, ()>>(())
                    });
                }
                cssparser::Token::SquareBracketBlock | cssparser::Token::CurlyBracketBlock => {
                    let _ = parser.parse_nested_block(|p| {
                        self.scan(p, None);
                        Ok::<(), cssparser::ParseError<'i, ()>>(())
                    });
                }
                _ => {}
            }
        }
    }

    fn gate_url(&mut self, raw: &str, loc: cssparser::SourceLocation) {
        if browser_view(raw).starts_with('#') || self.judged.contains(raw) {
            return;
        }
        self.judged.insert(raw.to_string());
        self.report(
            IssueKind::OutsideAddress,
            loc.line,
            loc.column,
            format!("`{raw}` is loaded from a place in the CSS the cleaner does not allow"),
        );
    }
}

fn is_url_function(name: &str) -> bool {
    URL_FUNCTIONS.contains(&name)
}

fn unquote(text: &str) -> String {
    let t = text.trim();
    if t.len() >= 2
        && (t.starts_with('"') && t.ends_with('"') || t.starts_with('\'') && t.ends_with('\''))
    {
        let inner = &t[1..t.len() - 1];
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        t.to_string()
    }
}

fn rule_loc(rule: &CssRule<'_>) -> Option<(u32, u32)> {
    let loc = match rule {
        CssRule::Style(r) => r.loc,
        CssRule::Media(r) => r.loc,
        CssRule::Import(r) => r.loc,
        CssRule::Namespace(r) => r.loc,
        CssRule::FontFace(r) => r.loc,
        CssRule::Page(r) => r.loc,
        CssRule::Property(r) => r.loc,
        CssRule::Keyframes(r) => r.loc,
        CssRule::Supports(r) => r.loc,
        CssRule::LayerBlock(r) => r.loc,
        CssRule::Container(r) => r.loc,
        CssRule::Nesting(r) => r.loc,
        CssRule::Unknown(r) => r.loc,
        _ => return None,
    };
    Some((loc.line, loc.column))
}

impl<'i> Visitor<'i> for Check<'_, '_> {
    type Error = Infallible;

    fn visit_types(&self) -> VisitTypes {
        VisitTypes::RULES
            | VisitTypes::PROPERTIES
            | VisitTypes::URLS
            | VisitTypes::IMAGES
            | VisitTypes::FUNCTIONS
    }

    fn visit_rule(&mut self, rule: &mut CssRule<'i>) -> Result<(), Self::Error> {
        if let Some(loc) = rule_loc(rule) {
            self.loc = loc;
        }
        let (line0, col) = self.loc;
        match rule {
            CssRule::Import(r) => {
                self.judged.insert(r.url.to_string());
                self.refuse_import("import", line0, col);
                Ok(())
            }
            CssRule::Namespace(r) => {
                self.judged.insert(r.url.to_string());
                self.refuse_import("namespace", line0, col);
                Ok(())
            }
            CssRule::FontFace(r) => {
                self.font_face(&mut r.properties);
                Ok(())
            }
            CssRule::Property(r) => {
                if self.writing() && block::reserved_property(&r.name.0) {
                    let name = r.name.0.to_string();
                    self.report(
                        IssueKind::ReservedVariable,
                        line0,
                        col,
                        format!("`@property {name}`: VAM keeps this name"),
                    );
                }
                if r.name.0.to_ascii_lowercase().starts_with("--vam-") {
                    let name = r.name.0.to_string();
                    self.report(
                        IssueKind::ReservedVariable,
                        line0,
                        col,
                        format!("`@property {name}`: --vam-* properties belong to the theme"),
                    );
                }
                Ok(())
            }
            CssRule::Keyframes(r) => {
                let name = block::keyframes_name(&r.name);
                if self.writing() && block::reserved_keyframes(name) {
                    let message = format!("`@keyframes {name}`: VAM keeps this name");
                    self.report(IssueKind::ReservedVariable, line0, col, message);
                }
                rule.visit_children(self)
            }
            CssRule::Page(r) => {
                if !r.rules.is_empty() {
                    let file = self.file.to_string();
                    self.cx
                        .chromium_only("@page margin boxes", &file, self.line + line0, col);
                }
                rule.visit_children(self)
            }
            _ => rule.visit_children(self),
        }
    }

    fn visit_property(&mut self, property: &mut Property<'i>) -> Result<(), Self::Error> {
        let name = property.property_id().name().to_ascii_lowercase();
        let (line0, col) = self.loc;
        if name.starts_with("--vam-") {
            self.report(
                IssueKind::ReservedVariable,
                line0,
                col,
                format!("`{name}` belongs to the theme; read it with var(), do not set it"),
            );
        }
        if SCRIPT_PROPERTIES.contains(&name.as_str()) {
            self.report(
                IssueKind::CssParse,
                line0,
                col,
                format!("`{name}` is not allowed"),
            );
        }
        if CHROMIUM_ONLY.contains(&name.as_str()) {
            let file = self.file.to_string();
            self.cx.chromium_only(&name, &file, self.line + line0, col);
        }
        match property {
            Property::FontFamily(families) => {
                let families = families.clone();
                self.families(&families);
            }
            Property::Font(font) => {
                let families = font.family.clone();
                self.families(&families);
            }
            _ => {}
        }
        property.visit_children(self)
    }

    fn visit_url(&mut self, url: &mut Url<'i>) -> Result<(), Self::Error> {
        self.url(url);
        Ok(())
    }

    fn visit_image(&mut self, image: &mut Image<'i>) -> Result<(), Self::Error> {
        if let Image::ImageSet(set) = image {
            // lightningcss skips image-set options when visiting; judge them here.
            for option in set.options.iter_mut() {
                if let Image::Url(u) = &mut option.image {
                    self.url(u);
                }
            }
            return Ok(());
        }
        image.visit_children(self)
    }

    fn visit_function(&mut self, function: &mut Function<'i>) -> Result<(), Self::Error> {
        let name = function.name.0.to_ascii_lowercase();
        let (line0, col) = self.loc;
        if name == "expression" {
            self.report(
                IssueKind::CssParse,
                line0,
                col,
                "`expression()` is not allowed",
            );
        }
        if is_url_function(&name) {
            for token in function.arguments.0.iter_mut() {
                if let TokenOrValue::Token(Token::String(s)) = token {
                    let raw = s.to_string();
                    if let Some(replacement) = self.url_text(&raw, line0, col) {
                        if replacement != raw {
                            *s = replacement.into();
                        }
                    }
                }
            }
        }
        function.visit_children(self)
    }
}
