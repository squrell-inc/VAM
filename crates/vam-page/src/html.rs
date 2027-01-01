//! The HTML walk: checks every node of the parsed tree against the format 1 tables and writes the
//! clean `body` from the nodes it kept. Nothing from the source text is copied: element and
//! attribute names come from the tables, values and text are escaped on the way out.

use crate::asset::{At, UrlUse};
use crate::block;
use crate::css::{self, CssChunk};
use crate::issue::{IssueKind, PageIssue};
use crate::part::{Added, Sending};
use crate::rules::{
    html_element_attrs, is_svg_element, DRAWN_DATA_ATTRS, GLOBAL_ATTRS, REFUSED_ATTRS,
    REFUSED_ELEMENTS, RESERVED_DATA_ATTRS, SVG_ANIMATION, SVG_ATTRS, SVG_URL_ATTRS, VOID_ELEMENTS,
};
use crate::sink::{self, Parsed};
use crate::url::{browser_view, classify, dir_of, resolve, PathError, UrlKind};
use crate::{CleanOptions, CleanPage, Cx, FileSource, ReadError, FORMAT};
use html5ever::{ns, Attribute, QualName};
use markup5ever_rcdom::{Handle, NodeData};

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";
const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";

pub(crate) fn clean_page(
    entry: &str,
    files: &dyn FileSource,
    opts: &CleanOptions,
) -> Result<CleanPage, Vec<PageIssue>> {
    clean_page_as(entry, files, opts, Rules::Page).map(|(page, _)| page)
}

/// [`clean_page`] for the fragment of an `Html` block; with [`Mode::Place`], its CSS apart.
pub(crate) fn clean_block(
    entry: &str,
    files: &dyn FileSource,
    opts: &CleanOptions,
    mode: block::Mode,
) -> Result<(CleanPage, Vec<block::Placed>), Vec<PageIssue>> {
    clean_page_as(entry, files, opts, Rules::Block(mode))
}

/// Which rules hold on top of the page check.
pub(crate) enum Rules<'a, 's> {
    Page,
    /// Those of an app's HTML part; it takes what the fragment sends.
    Part(&'a mut Sending<'s>),
    /// Those of an `Html` block.
    Block(block::Mode),
}

/// [`clean_page`] under `rules`.
pub(crate) fn clean_page_as(
    entry: &str,
    files: &dyn FileSource,
    opts: &CleanOptions,
    rules: Rules<'_, '_>,
) -> Result<(CleanPage, Vec<block::Placed>), Vec<PageIssue>> {
    let (part, block) = match rules {
        Rules::Page => (None, None),
        Rules::Part(sending) => (Some(sending), None),
        Rules::Block(mode) => (None, Some(mode)),
    };
    let limits = opts.effective_limits();
    let entry_path = match resolve("", entry) {
        Ok(p) => p,
        Err(_) => {
            return Err(vec![PageIssue::new(
                IssueKind::OutsideAddress,
                entry,
                1,
                "the entry must be a relative workspace path with no `..`",
                "pass the path of the page's HTML file in the workspace",
            )])
        }
    };
    let html_too_large = |size: u64| {
        vec![PageIssue::new(
            IssueKind::TooLarge,
            &entry_path,
            1,
            format!(
                "the HTML file is {size} bytes, over the {} byte cap",
                limits.html_bytes
            ),
            "split the page or move content out of it",
        )]
    };
    let bytes = match files.read(&entry_path, limits.html_bytes) {
        Ok(b) => b,
        Err(ReadError::Missing) => {
            return Err(vec![PageIssue::new(
                IssueKind::AssetMissing,
                &entry_path,
                1,
                format!("`{entry_path}` is not in the workspace"),
                "write the page's HTML file first",
            )])
        }
        Err(ReadError::TooLarge { bytes }) => return Err(html_too_large(bytes)),
    };
    if bytes.len() > limits.html_bytes {
        return Err(html_too_large(bytes.len() as u64));
    }
    let text = match utf8(&bytes, &entry_path) {
        Ok(t) => t,
        Err(issue) => return Err(vec![issue]),
    };

    let mut cx = Cx {
        drawn: opts.drawn,
        part: part.is_some(),
        stored: opts.stored,
        designed: opts.designed,
        block,
        root: dir_of(&entry_path),
        allowed_fonts: opts.allowed_fonts.clone(),
        ..Cx::new(files, limits)
    };
    let parsed = sink::parse(text, &limits);
    if let Some((kind, line)) = parsed.stopped {
        return Err(vec![cap_issue(kind, &entry_path, line, &limits)]);
    }
    let mut walk = Walker::new(&mut cx, &parsed, entry_path.clone(), Mode::Page);
    walk.sending = part;
    walk.document();
    let done = walk.finish();
    let mut placed = Vec::new();
    let css = if done.css_too_large {
        String::new()
    } else {
        css::sheets(&mut cx, &done.css, &mut placed)
    };
    let fonts = cx.finish_fonts();
    if !cx.issues.is_empty() {
        let mut all = std::mem::take(&mut cx.issues);
        all.append(&mut cx.warnings);
        return Err(all);
    }
    let page = CleanPage {
        format: FORMAT,
        title: done.title.unwrap_or_default(),
        lang: done.lang,
        css,
        body: done.body,
        assets: std::mem::take(&mut cx.assets),
        fonts,
        actions: std::mem::take(&mut cx.actions),
        warnings: std::mem::take(&mut cx.warnings),
    };
    Ok((page, placed))
}

/// The issue for a parse stopped early because the input is far past a cap.
pub(crate) fn cap_issue(
    kind: IssueKind,
    file: &str,
    line: u32,
    limits: &crate::Limits,
) -> PageIssue {
    if kind == IssueKind::TooDeep {
        PageIssue::new(
            kind,
            file,
            line,
            format!("elements are nested more than {} deep", limits.depth),
            "flatten the structure",
        )
    } else {
        PageIssue::new(
            kind,
            file,
            line,
            format!("the page has more than {} elements", limits.elements),
            "make the page shorter or simpler",
        )
    }
}

/// The file as UTF-8, or a `NotUtf8` issue at the line of the first bad byte.
pub(crate) fn utf8<'b>(bytes: &'b [u8], file: &str) -> Result<&'b str, PageIssue> {
    std::str::from_utf8(bytes).map_err(|e| {
        let good = &bytes[..e.valid_up_to()];
        let line = good.iter().filter(|b| **b == b'\n').count() as u32 + 1;
        PageIssue::new(
            IssueKind::NotUtf8,
            file,
            line,
            format!("byte {} is not valid UTF-8", e.valid_up_to()),
            "save the file as UTF-8",
        )
    })
}

/// The one `svg` element of a parsed SVG image file, if the file holds exactly that.
pub(crate) fn single_svg_root(parsed: &Parsed) -> Option<Handle> {
    let body = find_body(&parsed.document)?;
    let mut found = None;
    for child in body.children.borrow().iter() {
        match &child.data {
            NodeData::Element { name, .. } => {
                if found.is_some() || name.ns != ns!(svg) || name.local.as_ref() != "svg" {
                    return None;
                }
                found = Some(child.clone());
            }
            NodeData::Text { contents } if !contents.borrow().trim().is_empty() => return None,
            _ => {}
        }
    }
    found
}

fn find_body(document: &Handle) -> Option<Handle> {
    let html = document
        .children
        .borrow()
        .iter()
        .find(|c| is_element(c, "html"))
        .cloned()?;
    let body = html
        .children
        .borrow()
        .iter()
        .find(|c| is_element(c, "body"))
        .cloned();
    body
}

fn is_element(node: &Handle, local: &str) -> bool {
    matches!(&node.data, NodeData::Element { name, .. } if name.ns == ns!(html) && name.local.as_ref() == local)
}

/// Checks an SVG image file's `svg` element with the SVG rules. Returns whether it passed.
pub(crate) fn check_svg_file(cx: &mut Cx<'_>, parsed: &Parsed, svg: &Handle, file: &str) -> bool {
    let before = cx.issues.len();
    let mut walk = Walker::new(cx, parsed, file.to_string(), Mode::SvgFile);
    walk.node(
        svg,
        Ctx {
            depth: 0,
            parent_svg: false,
            in_body: false,
            in_label: false,
        },
    );
    cx.issues.len() == before
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The page's entry HTML file: the body is written out.
    Page,
    /// An SVG image file: checked only, stored as written.
    SvgFile,
}

#[derive(Clone, Copy)]
struct Ctx {
    depth: usize,
    parent_svg: bool,
    in_body: bool,
    in_label: bool,
}

struct Done {
    body: String,
    css: Vec<CssChunk>,
    css_too_large: bool,
    title: Option<String>,
    lang: Option<String>,
}

struct Walker<'w, 'a, 's> {
    /// Set while an HTML part is checked.
    sending: Option<&'w mut Sending<'s>>,
    cx: &'w mut Cx<'a>,
    parsed: &'w Parsed,
    file: String,
    mode: Mode,
    out: String,
    elements: usize,
    too_many: bool,
    too_deep: bool,
    css: Vec<CssChunk>,
    css_bytes: usize,
    css_too_large: bool,
    title: Option<String>,
    lang: Option<String>,
    label_for: Vec<String>,
    unlabeled: Vec<(Option<String>, u32)>,
    last_heading: u8,
}

impl<'w, 'a, 's> Walker<'w, 'a, 's> {
    fn new(cx: &'w mut Cx<'a>, parsed: &'w Parsed, file: String, mode: Mode) -> Self {
        Walker {
            sending: None,
            cx,
            parsed,
            file,
            mode,
            out: String::new(),
            elements: 0,
            too_many: false,
            too_deep: false,
            css: Vec::new(),
            css_bytes: 0,
            css_too_large: false,
            title: None,
            lang: None,
            label_for: Vec::new(),
            unlabeled: Vec::new(),
            last_heading: 0,
        }
    }

    fn document(&mut self) {
        let children: Vec<Handle> = self.parsed.document.children.borrow().clone();
        for child in &children {
            self.node(
                child,
                Ctx {
                    depth: 0,
                    parent_svg: false,
                    in_body: false,
                    in_label: false,
                },
            );
        }
    }

    fn finish(self) -> Done {
        for (id, line) in &self.unlabeled {
            let labelled = id
                .as_ref()
                .is_some_and(|id| self.label_for.iter().any(|f| f == id));
            if !labelled {
                self.cx.report(PageIssue::new(
                    IssueKind::UnlabeledInput,
                    &self.file,
                    *line,
                    "this field has no label",
                    "wrap it in a <label>, point a <label for> at its id, or add aria-label",
                ));
            }
        }
        Done {
            body: self.out,
            css: self.css,
            css_too_large: self.css_too_large,
            title: self.title,
            lang: self.lang,
        }
    }

    fn issue(
        &mut self,
        kind: IssueKind,
        line: u32,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) {
        let issue = PageIssue::new(kind, &self.file, line, message, fix);
        self.cx.report(issue);
    }

    fn emitting(&self, ctx: Ctx) -> bool {
        self.mode == Mode::Page && ctx.in_body
    }

    fn node(&mut self, node: &Handle, ctx: Ctx) {
        match &node.data {
            NodeData::Text { contents } => {
                if self.emitting(ctx) {
                    escape_text(&mut self.out, &contents.borrow());
                }
            }
            NodeData::Element { name, attrs, .. } => {
                let attrs = attrs.borrow().clone();
                self.element(node, name, &attrs, ctx);
            }
            // Comments, the doctype and processing instructions are never written out.
            _ => {}
        }
    }

    fn children(&mut self, node: &Handle, ctx: Ctx) {
        let children: Vec<Handle> = node.children.borrow().clone();
        for child in &children {
            if self.too_many {
                return;
            }
            self.node(child, ctx);
        }
    }

    fn element(&mut self, node: &Handle, name: &QualName, attrs: &[Attribute], ctx: Ctx) {
        if self.too_many {
            return;
        }
        let line = self.parsed.line(node);
        self.elements += 1;
        if self.elements > self.cx.limits.elements {
            self.too_many = true;
            let cap = self.cx.limits.elements;
            self.issue(
                IssueKind::TooManyElements,
                line,
                format!("the page has more than {cap} elements"),
                "make the page shorter or simpler",
            );
            return;
        }
        let local = name.local.as_ref();
        let is_html = name.ns == ns!(html);
        let is_svg = name.ns == ns!(svg);
        let structural =
            self.mode == Mode::Page && is_html && matches!(local, "html" | "head" | "body");
        let depth = if structural { ctx.depth } else { ctx.depth + 1 };
        if depth > self.cx.limits.depth {
            if !self.too_deep {
                self.too_deep = true;
                let cap = self.cx.limits.depth;
                self.issue(
                    IssueKind::TooDeep,
                    line,
                    format!("elements are nested more than {cap} deep"),
                    "flatten the structure",
                );
            }
            return;
        }
        if local == "script" && (is_html || is_svg) {
            self.issue(
                IssueKind::ScriptNotAllowed,
                line,
                "pages may not hold scripts",
                "remove the script; use data-vam-* attributes (screens, toggle, sort, filter, actions) for behaviour",
            );
            return;
        }
        if self.cx.part && ctx.in_body {
            if let Some((kind, message, fix)) = crate::part::element(local, is_svg) {
                self.issue(kind, line, message, fix);
                return;
            }
        }
        let inner = Ctx {
            depth,
            parent_svg: is_svg,
            in_body: ctx.in_body,
            in_label: ctx.in_label,
        };
        if is_html {
            if ctx.parent_svg || self.mode == Mode::SvgFile {
                self.not_allowed(local, line, "HTML elements may not sit inside SVG");
                return;
            }
            match local {
                "html" | "head" | "body" if structural => {
                    self.structural(local, attrs, line);
                    let in_body = local == "body" || (ctx.in_body && local != "head");
                    self.children(node, Ctx { in_body, ..inner });
                    return;
                }
                "meta" => return self.meta(attrs, line),
                "link" => return self.link(attrs, line),
                "style" => return self.style(node, attrs, line),
                "title" => return self.title(node, attrs, line),
                _ => {}
            }
            let Some(allowed) = html_element_attrs(local) else {
                self.not_allowed(local, line, "");
                return;
            };
            self.kept(node, local, false, allowed, attrs, line, ctx, inner);
        } else if is_svg {
            if !is_svg_element(local) {
                self.not_allowed(local, line, "");
                return;
            }
            self.kept(node, local, true, &[], attrs, line, ctx, inner);
        } else {
            let shown = if name.ns == ns!(mathml) {
                "math"
            } else {
                local
            };
            self.not_allowed(shown, line, "");
        }
    }

    fn not_allowed(&mut self, local: &str, line: u32, why: &str) {
        let fix = match local {
            "iframe" | "frame" | "frameset" | "object" | "embed" | "applet" | "portal" => {
                "remove it; a page cannot embed other pages or plugins"
            }
            "video" | "audio" | "source" | "track" | "canvas" => "use an image instead",
            "base" => "remove it; relative paths are read from the page folder",
            "meta" => "remove it; the app sets the charset and viewport",
            "noscript" | "template" => "remove it and write the content directly",
            "foreignObject" => "draw it with SVG shapes and text, or put HTML outside the svg",
            _ => "use an element from the format 1 list (design 4.1)",
        };
        let message = if !why.is_empty() {
            format!("<{local}>: {why}")
        } else if REFUSED_ELEMENTS.contains(&local) {
            format!("<{local}> is not allowed in a page")
        } else {
            format!("<{local}> is not in the format 1 element list")
        };
        self.issue(IssueKind::ElementNotAllowed, line, message, fix);
    }

    /// An attribute that is not allowed on an element handled outside the tables.
    fn refuse_attr(&mut self, name: &str, element: &str, line: u32) {
        if name.to_ascii_lowercase().starts_with("on") {
            self.event_attr(name, line);
        } else {
            let fix = if element == "body" {
                "put it on a wrapper element inside body"
            } else {
                "remove the attribute"
            };
            self.issue(
                IssueKind::AttributeNotAllowed,
                line,
                format!("`{name}` is not allowed on <{element}>"),
                fix,
            );
        }
    }

    fn event_attr(&mut self, name: &str, line: u32) {
        self.issue(
            IssueKind::EventAttribute,
            line,
            format!("`{name}` runs script"),
            "remove it; use data-vam-* attributes for behaviour",
        );
    }

    fn structural(&mut self, local: &str, attrs: &[Attribute], line: u32) {
        for attr in attrs {
            let name = attr_name(&attr.name);
            let value: &str = &attr.value;
            match (local, name.as_str()) {
                ("html", "lang") => {
                    let v = value.trim();
                    if !v.is_empty() {
                        self.lang = Some(v.to_string());
                    }
                }
                ("html", "xmlns") if value.trim() == XHTML_NS => {}
                _ => self.refuse_attr(&name, local, line),
            }
        }
    }

    fn meta(&mut self, attrs: &[Attribute], line: u32) {
        let refresh = attrs.iter().any(|a| {
            a.name.local.as_ref().eq_ignore_ascii_case("http-equiv")
                && a.value.trim().eq_ignore_ascii_case("refresh")
        });
        if refresh {
            self.issue(
                IssueKind::Redirect,
                line,
                "a meta refresh sends the reader to another page",
                "remove it; link with <a href> instead",
            );
        } else {
            self.not_allowed("meta", line, "");
        }
    }

    fn link(&mut self, attrs: &[Attribute], line: u32) {
        let get = |n: &str| {
            attrs
                .iter()
                .find(|a| a.name.ns == ns!() && a.name.local.as_ref() == n)
                .map(|a| a.value.to_string())
        };
        let rel: Vec<String> = get("rel")
            .unwrap_or_default()
            .split_ascii_whitespace()
            .map(|t| t.to_ascii_lowercase())
            .collect();
        let href = get("href").map(|h| browser_view(&h));
        let local_sheet = rel == ["stylesheet"]
            && href
                .as_deref()
                .is_some_and(|h| classify(h) == UrlKind::Relative);
        let Some(href) = href.filter(|_| local_sheet) else {
            self.issue(
                IssueKind::ElementNotAllowed,
                line,
                "only <link rel=\"stylesheet\"> to a local .css file is allowed",
                "remove the link, or point it at a .css file in the page folder",
            );
            return;
        };
        for attr in attrs {
            let name = attr_name(&attr.name);
            match name.as_str() {
                "rel" | "href" => {}
                "type" if attr.value.trim().eq_ignore_ascii_case("text/css") => {}
                _ => self.refuse_attr(&name, "link", line),
            }
        }
        let path = match resolve("", &href) {
            Ok(p) => p,
            Err(PathError::Outside) => {
                self.issue(
                    IssueKind::OutsideAddress,
                    line,
                    format!("`{href}` points outside the page folder"),
                    "keep the stylesheet in the page folder",
                );
                return;
            }
            Err(PathError::Unsupported(why)) => {
                self.issue(
                    IssueKind::AssetMissing,
                    line,
                    format!("`{href}`: {why}"),
                    "use the plain relative path of the .css file",
                );
                return;
            }
        };
        if !path.to_ascii_lowercase().ends_with(".css") {
            self.issue(
                IssueKind::ElementNotAllowed,
                line,
                format!("a stylesheet link must name a .css file, not `{path}`"),
                "rename the stylesheet to .css",
            );
            return;
        }
        if self.css_too_large {
            // Already refused for size; reading more CSS cannot change the answer.
            return;
        }
        let ws = self.cx.ws_path(&path);
        let room = self.cx.limits.css_bytes.saturating_sub(self.css_bytes);
        let bytes = match self.cx.read(&ws, room) {
            Ok(b) => b,
            Err(ReadError::Missing) => {
                self.issue(
                    IssueKind::AssetMissing,
                    line,
                    format!("`{ws}` is not in the workspace"),
                    "write the stylesheet first",
                );
                return;
            }
            Err(ReadError::TooLarge { bytes }) => {
                let n = usize::try_from(bytes).unwrap_or(usize::MAX);
                self.add_css_bytes(n.max(room.saturating_add(1)), line);
                return;
            }
        };
        if !self.add_css_bytes(bytes.len(), line) {
            return;
        }
        match utf8(&bytes, &ws) {
            Ok(text) => self.css.push(CssChunk {
                file: ws,
                line: 1,
                text: text.to_string(),
                ref_dir: dir_of(&path),
            }),
            Err(issue) => self.cx.report(issue),
        }
    }

    /// Counts CSS bytes toward the cap before any CSS is parsed; false once over it.
    fn add_css_bytes(&mut self, n: usize, line: u32) -> bool {
        self.css_bytes = self.css_bytes.saturating_add(n);
        if self.css_bytes > self.cx.limits.css_bytes {
            if !self.css_too_large {
                self.css_too_large = true;
                let cap = self.cx.limits.css_bytes;
                self.issue(
                    IssueKind::TooLarge,
                    line,
                    format!("the page's CSS is over the {cap} byte cap"),
                    "remove unused CSS",
                );
            }
            return false;
        }
        true
    }

    fn style(&mut self, node: &Handle, attrs: &[Attribute], line: u32) {
        for attr in attrs {
            let name = attr_name(&attr.name);
            if !(name == "type" && attr.value.trim().eq_ignore_ascii_case("text/css")) {
                self.refuse_attr(&name, "style", line);
            }
        }
        let text = text_of(node);
        if self.add_css_bytes(text.len(), line) {
            self.css.push(CssChunk {
                file: self.file.clone(),
                line,
                text,
                ref_dir: String::new(),
            });
        }
    }

    fn title(&mut self, node: &Handle, attrs: &[Attribute], line: u32) {
        for attr in attrs {
            let name = attr_name(&attr.name);
            self.refuse_attr(&name, "title", line);
        }
        if self.title.is_none() {
            let text = text_of(node);
            self.title = Some(text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn kept(
        &mut self,
        node: &Handle,
        local: &str,
        svg: bool,
        allowed: &[&str],
        attrs: &[Attribute],
        line: u32,
        ctx: Ctx,
        inner: Ctx,
    ) {
        let out_attrs = self.attributes(local, svg, allowed, attrs, line);
        if self.cx.part && ctx.in_body {
            self.part_attributes(local, attrs, &out_attrs, line);
        }
        if !svg {
            self.html_warnings(local, attrs, line, ctx);
        }
        let emit = self.emitting(ctx);
        let mut out_attrs = out_attrs;
        let part = emit && self.sending.is_some();
        let added = if part {
            self.press(local, svg, &mut out_attrs, line)
        } else {
            Added::default()
        };
        if emit {
            self.out.push_str(&added.before);
            self.open_tag(local, &out_attrs);
            if matches!(local, "pre" | "textarea") && first_text_starts_with_newline(node) {
                self.out.push('\n');
            }
        }
        if !(emit && !svg && VOID_ELEMENTS.contains(&local)) {
            let inner = Ctx {
                in_label: inner.in_label || (!svg && local == "label"),
                ..inner
            };
            self.children(node, inner);
        }
        let mut added = added;
        if part {
            if let Some(sending) = self.sending.as_deref_mut() {
                sending.leave(local, &mut added);
            }
        }
        if emit && !(!svg && VOID_ELEMENTS.contains(&local)) {
            self.out.push_str(&added.last);
            self.out.push_str("</");
            self.out.push_str(local);
            self.out.push('>');
            self.out.push_str(&added.after);
        }
    }

    fn open_tag(&mut self, local: &str, attrs: &[(String, String)]) {
        self.out.push('<');
        self.out.push_str(local);
        for (name, value) in attrs {
            self.out.push(' ');
            self.out.push_str(name);
            self.out.push_str("=\"");
            escape_attr(&mut self.out, value);
            self.out.push('"');
        }
        self.out.push('>');
    }

    /// What one element of a part sends, what may not send so, and what VAM adds to it.
    fn press(
        &mut self,
        local: &str,
        svg: bool,
        attrs: &mut Vec<(String, String)>,
        line: u32,
    ) -> Added {
        let Some(sending) = self.sending.as_deref_mut() else {
            return Added::default();
        };
        let (added, wrong) = sending.enter(local, svg, attrs, line);
        for (message, fix) in wrong {
            self.issue(IssueKind::AttributeNotAllowed, line, message, fix);
        }
        added
    }

    fn part_attributes(
        &mut self,
        local: &str,
        attrs: &[Attribute],
        out: &[(String, String)],
        line: u32,
    ) {
        let written: Vec<(String, String)> = attrs
            .iter()
            .map(|a| (attr_name(&a.name), a.value.to_string()))
            .collect();
        let style = out.iter().find(|(name, _)| name == "style");
        let style = style.map(|(_, value)| value.as_str());
        for issue in crate::part::attributes(local, &written, style, &self.file, line) {
            self.cx.report(issue);
        }
    }

    fn html_warnings(&mut self, local: &str, attrs: &[Attribute], line: u32, ctx: Ctx) {
        let has = |n: &str| {
            attrs
                .iter()
                .any(|a| a.name.ns == ns!() && a.name.local.as_ref() == n)
        };
        let get = |n: &str| {
            attrs
                .iter()
                .find(|a| a.name.ns == ns!() && a.name.local.as_ref() == n)
                .map(|a| a.value.to_string())
        };
        match local {
            "img" if !has("alt") => self.issue(
                IssueKind::MissingAlt,
                line,
                "this image has no alt text",
                "add alt=\"...\" (alt=\"\" for a decorative image)",
            ),
            "label" => {
                if let Some(id) = get("for") {
                    self.label_for.push(id);
                }
            }
            "input" | "select" | "textarea" => {
                let kind = get("type").unwrap_or_default().to_ascii_lowercase();
                let exempt = local == "input"
                    && matches!(
                        kind.as_str(),
                        "hidden" | "submit" | "button" | "reset" | "image"
                    );
                let labelled =
                    ctx.in_label || has("aria-label") || has("aria-labelledby") || has("title");
                if !exempt && !labelled {
                    self.unlabeled.push((get("id"), line));
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = local.as_bytes()[1] - b'0';
                if self.last_heading > 0 && level > self.last_heading + 1 {
                    let last = self.last_heading;
                    self.issue(
                        IssueKind::HeadingOrder,
                        line,
                        format!("<h{level}> follows <h{last}>, skipping a level"),
                        "use heading levels in order",
                    );
                }
                self.last_heading = level;
            }
            _ => {}
        }
    }

    /// Checks every attribute and returns the ones written out, in source order.
    fn attributes(
        &mut self,
        local: &str,
        svg: bool,
        allowed: &[&str],
        attrs: &[Attribute],
        line: u32,
    ) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let named = |n: &str| attrs.iter().any(|a| attr_name(&a.name) == n);
        let logo = !svg && local == "img" && named("data-vam-logo");
        let has_href = !svg && local == "a" && named("href");
        for attr in attrs {
            let name = attr_name(&attr.name);
            let value = attr.value.to_string();
            let lower = name.to_ascii_lowercase();
            if lower.starts_with("on") {
                self.event_attr(&name, line);
                continue;
            }
            if REFUSED_ATTRS.contains(&lower.as_str()) {
                self.refused_attr(&name, &lower, line);
                continue;
            }
            if attr.name.ns == ns!(xmlns) {
                let ok = svg
                    && local == "svg"
                    && ((name == "xmlns" && value.trim() == SVG_NS)
                        || (name == "xmlns:xlink" && value.trim() == XLINK_NS));
                if ok {
                    out.push((name, value.trim().to_string()));
                } else {
                    self.attr_not_allowed(&name, local, line);
                }
                continue;
            }
            if name == "style" {
                let use_ = if self.mode == Mode::SvgFile {
                    UrlUse::SvgFile
                } else {
                    UrlUse::CssImage
                };
                let file = self.file.clone();
                if let Some(css) = css::style_attr(self.cx, &value, &file, line, "", use_) {
                    out.push((name, css));
                }
                continue;
            }
            if lower.starts_with("data-vam-") {
                if let Some(kept) = self.reserved(&name, &value, has_href, line) {
                    out.push(kept);
                }
                continue;
            }
            if lower.starts_with("data-") {
                if valid_data_name(&name) {
                    out.push((name, value));
                } else {
                    self.attr_not_allowed(&name, local, line);
                }
                continue;
            }
            if lower.starts_with("aria-") {
                if name.len() > 5 && name[5..].bytes().all(|b| b.is_ascii_lowercase()) {
                    out.push((name, value));
                } else {
                    self.attr_not_allowed(&name, local, line);
                }
                continue;
            }
            // VAM makes the pop-ups: a block has none of its own.
            if let Some(mode) = self.cx.block {
                if matches!(
                    lower.as_str(),
                    "popover" | "popovertarget" | "popovertargetaction"
                ) {
                    if mode == block::Mode::Refuse {
                        self.issue(
                            IssueKind::AttributeNotAllowed,
                            line,
                            format!("`{name}` is not allowed in an `Html` block"),
                            "VAM makes the pop-ups, use Dialog or Detail",
                        );
                    }
                    continue;
                }
            }
            // VAM's own ids are `vam-…`: a block takes none and points at none.
            if let Some(mode) = self.cx.block {
                if name == "id" && value.starts_with("vam-") {
                    if mode == block::Mode::Refuse {
                        self.issue(
                            IssueKind::ReservedAttribute,
                            line,
                            format!("`{name}=\"{value}\"`: ids that start with vam- are VAM's"),
                            "use another id",
                        );
                    }
                    continue;
                }
            }
            if GLOBAL_ATTRS.contains(&name.as_str()) {
                out.push((name, value));
                continue;
            }
            if !svg && local == "a" && name == "href" {
                if let Some(kept) = self.link_href(&value, line) {
                    out.push(kept);
                }
                continue;
            }
            if !svg && local == "img" && name == "src" {
                if logo {
                    self.issue(
                        IssueKind::ReservedAttribute,
                        line,
                        "<img data-vam-logo> may not have a src; the app fills it from the theme",
                        "remove src from the logo image",
                    );
                    continue;
                }
                let file = self.file.clone();
                let at = At {
                    file: &file,
                    line,
                    col: None,
                };
                if let Some(path) = self.cx.load_url(&value, UrlUse::ImgSrc, "", &at) {
                    out.push((name, path));
                }
                continue;
            }
            if svg && (name == "href" || name == "xlink:href") {
                if browser_view(&value).starts_with('#') {
                    out.push((name, browser_view(&value)));
                } else {
                    self.issue(
                        IssueKind::OutsideAddress,
                        line,
                        format!("SVG `{name}` may point only at `#id` in the page, not `{value}`"),
                        "define the shape in the page and refer to it by #id",
                    );
                }
                continue;
            }
            if svg && SVG_ATTRS.contains(&name.as_str()) {
                if self.svg_value(local, &name, &value, line) {
                    out.push((name, value));
                }
                continue;
            }
            if !svg && allowed.contains(&name.as_str()) {
                out.push((name, value));
                continue;
            }
            self.attr_not_allowed(&name, local, line);
        }
        if svg && SVG_ANIMATION.contains(&local) {
            for attr in attrs {
                if attr_name(&attr.name) != "attributeName" {
                    continue;
                }
                let target = attr.value.trim().to_ascii_lowercase();
                if target.starts_with("on") {
                    self.issue(
                        IssueKind::EventAttribute,
                        line,
                        format!("<{local}> may not animate the event attribute `{target}`"),
                        "animate a presentation attribute instead",
                    );
                } else if target == "href" || target.ends_with(":href") {
                    self.issue(
                        IssueKind::AttributeNotAllowed,
                        line,
                        format!("<{local}> may not animate `{target}`"),
                        "animate a presentation attribute instead",
                    );
                }
            }
        }
        out
    }

    fn attr_not_allowed(&mut self, name: &str, local: &str, line: u32) {
        self.issue(
            IssueKind::AttributeNotAllowed,
            line,
            format!("`{name}` is not allowed on <{local}>"),
            "remove the attribute",
        );
    }

    fn refused_attr(&mut self, name: &str, lower: &str, line: u32) {
        let fix = match lower {
            "action" | "formaction" => {
                "remove it; a form sends its fields with data-vam-action, never to an address"
            }
            "target" | "formtarget" => "remove it; links open through the app",
            "srcset" => "use one src image",
            "ping" => "remove it",
            "srcdoc" => "remove it; a page cannot embed other pages",
            _ => "remove the attribute",
        };
        self.issue(
            IssueKind::AttributeNotAllowed,
            line,
            format!("`{name}` is not allowed in a page"),
            fix,
        );
    }

    /// `data-vam-*` from design 4.3 only.
    fn reserved(
        &mut self,
        name: &str,
        value: &str,
        has_href: bool,
        line: u32,
    ) -> Option<(String, String)> {
        if DRAWN_DATA_ATTRS.contains(&name) {
            if self.cx.drawn {
                return Some((name.to_string(), value.to_string()));
            }
            self.issue(
                IssueKind::ReservedAttribute,
                line,
                format!("`{name}` works only in an app made from Blocks"),
                if name == "data-vam-approvers" {
                    "remove it; VAM writes it on the buttons that `page.json` marks"
                } else if name.starts_with("data-vam-ask") {
                    "remove it, or make the page an app and use Ask(label, text)"
                } else {
                    "remove it, or make the page an app and use Dialog, Detail or Filter"
                },
            );
            return None;
        }
        // The action of a form that asks first (FA-R320), which only a drawn page has.
        let asks = name == "data-vam-asks" && self.cx.drawn;
        if !asks && !RESERVED_DATA_ATTRS.contains(&name) {
            self.issue(
                IssueKind::ReservedAttribute,
                line,
                format!("`{name}` is reserved and not one of the data-vam-* attributes (design 4.3)"),
                "use data-vam-screen, -go, -toggle, -sort, -filter, -href, -action, -logo or -message, or another data-* name",
            );
            return None;
        }
        match name {
            "data-vam-action" | "data-vam-asks" => {
                if valid_action(value) {
                    self.cx.add_action(value);
                    Some((name.to_string(), value.to_string()))
                } else {
                    self.issue(
                        IssueKind::BadActionName,
                        line,
                        format!("action name `{value}` must match [a-z][a-z0-9_.-]{{0,63}}"),
                        "use a lowercase name such as `invoice.approve`",
                    );
                    None
                }
            }
            "data-vam-href" => {
                if has_href {
                    self.issue(
                        IssueKind::ReservedAttribute,
                        line,
                        "a link may not have both href and data-vam-href",
                        "keep only href; the cleaner writes data-vam-href",
                    );
                    return None;
                }
                let url = browser_view(value);
                match classify(&url) {
                    UrlKind::Http | UrlKind::Mailto => Some((name.to_string(), url)),
                    _ => {
                        self.issue(
                            IssueKind::BadScheme,
                            line,
                            format!("data-vam-href `{url}` is not an http(s): or mailto: link"),
                            "link only to http(s): or mailto: addresses",
                        );
                        None
                    }
                }
            }
            _ => Some((name.to_string(), value.to_string())),
        }
    }

    /// `<a href>`: `#id` kept, http(s) and mailto moved to `data-vam-href`, anything else refused.
    fn link_href(&mut self, value: &str, line: u32) -> Option<(String, String)> {
        let url = browser_view(value);
        match classify(&url) {
            UrlKind::Fragment => Some(("href".to_string(), url)),
            UrlKind::Http | UrlKind::Mailto => Some(("data-vam-href".to_string(), url)),
            UrlKind::OtherScheme(scheme) => {
                self.issue(
                    IssueKind::BadScheme,
                    line,
                    format!("`{scheme}:` links are not allowed"),
                    "link to #id in the page, or to an http(s): or mailto: address",
                );
                None
            }
            UrlKind::Data => {
                self.issue(
                    IssueKind::BadScheme,
                    line,
                    "`data:` links are not allowed",
                    "link to #id in the page, or to an http(s): or mailto: address",
                );
                None
            }
            UrlKind::Empty | UrlKind::Relative | UrlKind::Absolute => {
                self.issue(
                    IssueKind::BadScheme,
                    line,
                    format!("`{url}` links to another page; a page is one document"),
                    "link to #id in the page, or to an http(s): or mailto: address",
                );
                None
            }
        }
    }

    /// SVG attribute values the browser may read as CSS: `url()` only to `#id`, no CSS escapes.
    fn svg_value(&mut self, local: &str, name: &str, value: &str, line: u32) -> bool {
        let css_valued = SVG_URL_ATTRS.contains(&name)
            || (SVG_ANIMATION.contains(&local) && matches!(name, "values" | "from" | "to" | "by"));
        if css_valued && value.contains('\\') {
            self.issue(
                IssueKind::CssParse,
                line,
                format!("`{name}` may not use CSS escapes"),
                "write the value without backslashes",
            );
            return false;
        }
        let lower = value.to_ascii_lowercase();
        if css_valued && lower.contains("attr(") {
            self.issue(
                IssueKind::CssParse,
                line,
                format!("`{name}` may not use `attr()`"),
                "write the value itself",
            );
            return false;
        }
        let mut rest = lower.as_str();
        while let Some(i) = rest.find("url(") {
            let after = rest[i + 4..].trim_start_matches(|c: char| c.is_ascii_whitespace());
            let after = after.trim_start_matches(['"', '\'']);
            if !after.starts_with('#') {
                self.issue(
                    IssueKind::OutsideAddress,
                    line,
                    format!("SVG `{name}` may use url() only to `#id` in the page"),
                    "define the gradient, clip, mask or filter in the page and refer to it by #id",
                );
                return false;
            }
            rest = &rest[i + 4..];
        }
        true
    }
}

/// The attribute's name as written: `xlink:href`, `xml:lang`, `xmlns:xlink` keep their prefix.
fn attr_name(name: &QualName) -> String {
    let local = name.local.as_ref();
    if name.ns == ns!() {
        local.to_string()
    } else if name.ns == ns!(xlink) {
        format!("xlink:{local}")
    } else if name.ns == ns!(xml) {
        format!("xml:{local}")
    } else if name.ns == ns!(xmlns) {
        if local == "xmlns" {
            "xmlns".to_string()
        } else {
            format!("xmlns:{local}")
        }
    } else {
        format!("{}:{local}", name.ns.as_ref())
    }
}

fn valid_data_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("data-") else {
        return false;
    };
    let mut bytes = rest.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

/// `[a-z][a-z0-9_.-]{0,63}` (PP-R37).
pub(crate) fn valid_action(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

fn text_of(node: &Handle) -> String {
    let mut text = String::new();
    for child in node.children.borrow().iter() {
        if let NodeData::Text { contents } = &child.data {
            text.push_str(&contents.borrow());
        }
    }
    text
}

fn first_text_starts_with_newline(node: &Handle) -> bool {
    node.children.borrow().first().is_some_and(
        |c| matches!(&c.data, NodeData::Text { contents } if contents.borrow().starts_with('\n')),
    )
}

fn escape_text(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
}

fn escape_attr(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
}
