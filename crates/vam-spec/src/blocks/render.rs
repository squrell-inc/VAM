//! `render`: a checked program and a snapshot become a clean Page (BK-R32).
//!
//! The HTML is written only from the host templates in `spec/page/blocks/templates/` and styled
//! only by the host CSS `spec/page/blocks/blocks.css` (BK-R15). Every piece of text is escaped;
//! the output goes through `vam_page::clean` and its `CleanPage` is returned (BK-R18). The module
//! does no I/O: files come through the caller's file source, the time from `Theme::now`.

use super::catalog::{catalog, Catalog, Component};
use super::format::{self, Locale, DASH};
use super::issue::{Code, Issue, Severity};
use super::model::{Call, Expr, ExprKind, PathRoot};
use super::parse::parse_inner;
use super::style::style_of;
use super::svg;
use super::template::{self as t, fill, h, Slot};
use super::{Checked, TONES};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use vam_page::{
    clean, CleanOptions, CleanPage, FileSource, IssueKind, Limits, PageIssue, ReadError,
    MAX_DRAWN_ELEMENTS,
};

/// The host CSS, emitted as the page CSS.
pub const HOST_CSS: &str = include_str!("../../../../spec/page/blocks/blocks.css");

pub(super) const ENTRY: &str = "blocks-page.html";
const MAX_DEPTH: usize = 40;

/// What the host tells `render` about the org and the moment: the node theme's `locale` and
/// `currency` (defaults `en`, `EUR`) and the time in seconds since the epoch (UTC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub locale: String,
    pub currency: String,
    pub now: i64,
}

impl Theme {
    pub fn new(locale: &str, currency: &str, now: i64) -> Self {
        Theme {
            locale: locale.to_string(),
            currency: currency.to_string(),
            now,
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme::new("en", "EUR", 0)
    }
}

#[derive(Clone, Copy)]
struct Scope<'a> {
    item: Option<&'a Value>,
}

struct Args<'a> {
    call: &'a Call,
    pos: &'a [String],
}

impl<'a> Args<'a> {
    fn get(&self, name: &str) -> Option<&'a Expr> {
        if let Some(i) = self.pos.iter().position(|p| p == name) {
            if let Some(e) = self.call.pos.get(i) {
                return Some(e);
            }
        }
        self.call
            .named
            .iter()
            .find(|n| n.name == name)
            .map(|n| &n.value)
    }
}

struct R<'a> {
    cat: &'static Catalog,
    stmts: HashMap<&'a str, &'a Expr>,
    data: &'a Value,
    loc: &'static Locale,
    currency: String,
    now: i64,
    uid: u32,
    html_n: u32,
    issues: Vec<Issue>,
    inner: HashMap<String, Option<Expr>>,
    depth: usize,
    cur: String,
    /// The most rows each `Table` and `List` shows, when the page is too big without it.
    row_limit: usize,
    /// The most rows a `Table` or `List` of the page shows.
    longest: usize,
}

fn issue(code: Code, path: &str, e: &Expr, message: String, fix: &str) -> Issue {
    Issue::new(Severity::Error, code, path, e.line, e.col, message, fix)
}

fn safe_url(u: &str) -> bool {
    let low = u.to_lowercase();
    (low.starts_with("https://") || low.starts_with("mailto:"))
        && u.chars().all(|c| !c.is_control() && !c.is_whitespace())
}

fn safe_asset(v: &str) -> bool {
    !(v.is_empty()
        || v.contains("://")
        || v.starts_with('/')
        || v.contains('\\')
        || v.split('/').any(|s| s == ".." || s.is_empty())
        || v.split_once(':')
            .is_some_and(|(head, _)| head.chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
        || v.chars().any(char::is_control))
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn eq(a: &Value, b: &Value) -> bool {
    match (format::as_number(a), format::as_number(b), a, b) {
        (Some(x), Some(y), Value::Number(_), Value::Number(_)) => x == y,
        _ => a == b,
    }
}

fn get_path<'v>(v: &'v Value, parts: &[String]) -> Option<&'v Value> {
    let mut cur = v;
    for p in parts {
        cur = cur.get(p.as_str())?;
    }
    (!cur.is_null()).then_some(cur)
}

pub(super) struct Mem<'a> {
    pub(super) html: Vec<u8>,
    pub(super) others: &'a dyn FileSource,
}

impl FileSource for Mem<'_> {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        if path == ENTRY {
            return Ok(self.html.clone());
        }
        self.others.read(path, max_bytes)
    }
}

/// Renders a checked program with the snapshot into a clean Page. Returns the issues when a
/// data-bound value must not reach the page (`bad_url`), an `Html` block breaks its rules, or the
/// cleaner refuses the output.
pub fn render(
    checked: &Checked,
    snapshot: &Value,
    theme: &Theme,
    files: &dyn FileSource,
) -> Result<CleanPage, Vec<Issue>> {
    render_with_print(checked, snapshot, theme, files, None)
}

/// The highest `limit` a program can set, so the most rows one list ever shows.
const MAX_ROWS: usize = 200;

/// A page as drawn.
#[derive(Debug)]
pub struct Drawn {
    pub page: CleanPage,
    /// The most rows each `Table` and `List` shows, when the page was too big with all of them
    /// (AL-R110).
    pub row_limit: Option<usize>,
}

/// Why one drawing gave no page.
#[derive(Debug)]
pub enum Refused {
    /// Over the element or the size cap, which fewer rows can help. `longest` is the most rows a
    /// list of the page showed.
    TooBig {
        issues: Vec<Issue>,
        longest: usize,
        /// The tags of its images, as HTML, for [`checked_images`].
        images: String,
    },
    Other(Vec<Issue>),
}

impl Refused {
    pub fn into_issues(self) -> Vec<Issue> {
        match self {
            Refused::TooBig { issues, .. } | Refused::Other(issues) => issues,
        }
    }
}

/// Draws the page. One that is too big gets one shared limit for all its lists: the largest with
/// which it fits, found in at most 8 more drawings (AL-R110). One that is too big with a single
/// row in each list is refused with the first reason (AL-R112).
pub fn draw(
    checked: &Checked,
    snapshot: &Value,
    theme: &Theme,
    files: &dyn FileSource,
    print_css: Option<&str>,
) -> Result<Drawn, Vec<Issue>> {
    let once = |limit| draw_once(checked, snapshot, theme, files, print_css, limit);
    let (first, longest) = match once(None) {
        Ok(page) => {
            return Ok(Drawn {
                page,
                row_limit: None,
            })
        }
        Err(Refused::TooBig {
            issues, longest, ..
        }) => (issues, longest),
        Err(Refused::Other(issues)) => return Err(issues),
    };
    // Every limit below `low` fits, and none from `high` on.
    let (mut low, mut high) = (1, longest);
    let mut best = None;
    while low < high {
        let limit = low + (high - low) / 2;
        match once(Some(limit)) {
            Ok(page) => {
                best = Some(Drawn {
                    page,
                    row_limit: Some(limit),
                });
                low = limit + 1;
            }
            Err(Refused::TooBig { .. }) => high = limit,
            Err(Refused::Other(issues)) => return Err(issues),
        }
    }
    best.ok_or(first)
}

/// A page with nothing but `head`: how a piece of CSS is put through the cleaner by itself.
pub(super) fn mini_page(head: &str) -> String {
    format!("<!doctype html><html lang=\"en\"><head><title>x</title>{head}</head><body><p>x</p></body></html>")
}

/// [`render`] with an app's own print style, as [`super::print_css`] returned it. It comes after
/// all other page CSS, so it wins over the host default and any `Html` block (CO-R207, CO-R208).
pub fn render_with_print(
    checked: &Checked,
    snapshot: &Value,
    theme: &Theme,
    files: &dyn FileSource,
    print_css: Option<&str>,
) -> Result<CleanPage, Vec<Issue>> {
    draw(checked, snapshot, theme, files, print_css).map(|drawn| drawn.page)
}

/// Draws the page one time, with at most `row_limit` rows in each `Table` and `List`.
pub fn draw_once(
    checked: &Checked,
    snapshot: &Value,
    theme: &Theme,
    files: &dyn FileSource,
    print_css: Option<&str>,
    row_limit: Option<usize>,
) -> Result<CleanPage, Refused> {
    let cat = catalog().map_err(|e| {
        Refused::Other(vec![Issue::new(
            Severity::Error,
            Code::Syntax,
            "/",
            0,
            0,
            format!("the catalog file is not readable: {e}"),
            "",
        )])
    })?;
    let mut stmts: HashMap<&str, &Expr> = HashMap::new();
    for s in &checked.program.stmts {
        stmts.insert(s.name.as_str(), &s.expr);
    }
    let currency =
        if theme.currency.len() == 3 && theme.currency.chars().all(|c| c.is_ascii_alphabetic()) {
            theme.currency.to_ascii_uppercase()
        } else {
            "EUR".to_string()
        };
    let mut r = R {
        cat,
        stmts,
        data: snapshot,
        loc: format::locale(&theme.locale),
        currency,
        now: theme.now,
        uid: 0,
        html_n: 0,
        issues: Vec::new(),
        inner: HashMap::new(),
        depth: 0,
        cur: "root".into(),
        row_limit: row_limit.unwrap_or(MAX_ROWS),
        longest: 0,
    };
    let Some(root) = r.stmts.get("root").copied() else {
        return Err(Refused::Other(vec![Issue::new(
            Severity::Error,
            Code::NoRoot,
            "/",
            0,
            0,
            "no root statement",
            "write root = Page(...)",
        )]));
    };
    let (title, body) = r.page(root);
    if !r.issues.is_empty() {
        return Err(Refused::Other(r.issues));
    }
    let lang = r.loc.lang;
    let print = print_css.map_or_else(String::new, |css| format!("<style>{css}</style>"));
    let doc = format!(
        "<!doctype html><html lang=\"{lang}\"><head><title>{}</title><style>{}</style></head><body>{body}{print}</body></html>",
        t::esc(&title),
        style_of(&checked.program)
    );
    let mem = Mem {
        html: doc.into_bytes(),
        others: files,
    };
    let opts = CleanOptions {
        limits: Limits {
            elements: MAX_DRAWN_ELEMENTS,
            ..Limits::default()
        },
        drawn: true,
        ..CleanOptions::default()
    };
    let list: Vec<_> = match clean(ENTRY, &mem, &opts) {
        Ok(page) => return Ok(page),
        Err(list) => list.into_iter().filter(|i| !i.kind.is_warning()).collect(),
    };
    // The cap on CSS is a `TooLarge` too, and fewer rows don't help there.
    let html_too_large =
        |i: &PageIssue| i.kind == IssueKind::TooLarge && mem.html.len() > opts.limits.html_bytes;
    let too_big = !list.is_empty()
        && list
            .iter()
            .all(|i| i.kind == IssueKind::TooManyElements || html_too_large(i));
    let issues = cleaner_issues(list);
    Err(if too_big {
        Refused::TooBig {
            issues,
            longest: r.longest,
            images: image_tags(&body),
        }
    } else {
        Refused::Other(issues)
    })
}

/// What the cleaner refused, in the form Blocks reports.
fn cleaner_issues(list: Vec<PageIssue>) -> Vec<Issue> {
    list.into_iter()
        .filter(|i| !i.kind.is_warning())
        .map(|i| {
            let code = match i.kind {
                IssueKind::AssetMissing
                | IssueKind::AssetType
                | IssueKind::AssetTooLarge
                | IssueKind::TooManyAssets => Code::BadAsset,
                IssueKind::TooLarge | IssueKind::TooManyElements | IssueKind::TooDeep => {
                    Code::TooMany
                }
                _ => Code::HtmlInvalid,
            };
            Issue::new(
                Severity::Error,
                code,
                "/",
                0,
                0,
                format!("the cleaner refused the page ({}): {}", i.kind, i.message),
                i.fix,
            )
        })
        .collect()
}

/// The different `<img ...>` tags of a drawn body, one after the other.
fn image_tags(body: &str) -> String {
    let mut seen = HashSet::new();
    let mut out = String::new();
    for (at, _) in body.match_indices("<img ") {
        let mut quoted = false;
        let end = body[at..].find(|c| {
            quoted ^= c == '"';
            c == '>' && !quoted
        });
        let Some(end) = end else { break };
        let tag = &body[at..=at + end];
        if seen.insert(tag) {
            out.push_str(tag);
        }
    }
    out
}

/// The image files of a page that was too big to be cleaned (`images` of [`Refused::TooBig`]),
/// checked as the cleaner checks those of any page. So an image that only a later row shows is
/// refused, or stored, as it is on a page that fits.
pub fn checked_images(images: &str, files: &dyn FileSource) -> Result<Vec<String>, Vec<Issue>> {
    let mem = Mem {
        html: mini_page("").replace("<p>x</p>", images).into_bytes(),
        others: files,
    };
    match clean(ENTRY, &mem, &CleanOptions::default()) {
        Ok(page) => Ok(page.assets.into_iter().map(|a| a.path).collect()),
        Err(list) => Err(cleaner_issues(list)),
    }
}

impl<'a> R<'a> {
    // ---- expressions

    fn deref(&mut self, e: &'a Expr) -> &'a Expr {
        let mut cur = e;
        for _ in 0..64 {
            let ExprKind::Ref(name) = &cur.kind else {
                break;
            };
            let Some(next) = self.stmts.get(name.as_str()).copied() else {
                break;
            };
            self.cur = name.clone();
            cur = next;
        }
        cur
    }

    fn path_val(&self, root: PathRoot, parts: &[String], sc: Scope<'a>) -> Option<&'a Value> {
        let base: &'a Value = match root {
            PathRoot::Data => self.data,
            PathRoot::Item => sc.item?,
        };
        get_path(base, parts)
    }

    fn interp(&mut self, s: &str, sc: Scope<'a>) -> String {
        if !s.contains('{') && !s.contains('}') {
            return s.to_string();
        }
        let chars: Vec<char> = s.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let next = chars.get(i + 1).copied();
            if (c == '{' && next == Some('{')) || (c == '}' && next == Some('}')) {
                out.push(c);
                i += 2;
            } else if c == '{' {
                let Some(j) = chars[i..].iter().position(|&x| x == '}').map(|p| p + i) else {
                    out.push(c);
                    i += 1;
                    continue;
                };
                let inner: String = chars[i + 1..j].iter().collect();
                let parsed = self
                    .inner
                    .entry(inner.clone())
                    .or_insert_with(|| parse_inner(&inner).ok())
                    .clone();
                match parsed {
                    Some(x) => {
                        let v = self.val_owned(&x, sc);
                        out.push_str(&format::plain(&v));
                    }
                    None => out.push_str(DASH),
                }
                i = j + 1;
            } else {
                out.push(c);
                i += 1;
            }
        }
        out
    }

    /// Like `val` for an expression that is not part of the program (an interpolation).
    fn val_owned(&mut self, e: &Expr, sc: Scope<'a>) -> Value {
        match &e.kind {
            ExprKind::Path { root, parts } => self
                .path_val(*root, parts, sc)
                .cloned()
                .unwrap_or(Value::Null),
            ExprKind::Fn(call) => self.format_call(call, sc),
            _ => Value::Null,
        }
    }

    fn val(&mut self, e: &'a Expr, sc: Scope<'a>) -> Value {
        let e = self.deref(e);
        match &e.kind {
            ExprKind::Str(s) => Value::String(self.interp(s, sc)),
            ExprKind::Raw(s) => Value::String(s.clone()),
            ExprKind::Num { value, int } => {
                if *int && value.abs() < 9e15 {
                    Value::from(*value as i64)
                } else {
                    serde_json::Number::from_f64(*value)
                        .map(Value::Number)
                        .unwrap_or(Value::Null)
                }
            }
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::Path { root, parts } => self
                .path_val(*root, parts, sc)
                .cloned()
                .unwrap_or(Value::Null),
            ExprKind::Fn(call) => self.format_call(call, sc),
            _ => Value::Null,
        }
    }

    fn text(&mut self, e: &'a Expr, sc: Scope<'a>) -> String {
        let v = self.val(e, sc);
        format::plain(&v)
    }

    fn opt_text(&mut self, e: Option<&'a Expr>, sc: Scope<'a>) -> Option<String> {
        e.map(|e| self.text(e, sc))
    }

    fn format_call(&mut self, call: &Call, sc: Scope<'a>) -> Value {
        // The first argument is read from the program; calls come from it or from a string.
        let first = match call.pos.first() {
            Some(a) => match &a.kind {
                ExprKind::Path { root, parts } => self
                    .path_val(*root, parts, sc)
                    .cloned()
                    .unwrap_or(Value::Null),
                ExprKind::Num { value, int } => {
                    if *int {
                        Value::from(*value as i64)
                    } else {
                        serde_json::Number::from_f64(*value)
                            .map(Value::Number)
                            .unwrap_or(Value::Null)
                    }
                }
                ExprKind::Str(s) => Value::String(s.clone()),
                _ => Value::Null,
            },
            None => Value::Null,
        };
        let digits = call.pos.get(1).and_then(|e| match &e.kind {
            ExprKind::Num { value, .. } if *value >= 0.0 && *value <= 6.0 => Some(*value as usize),
            _ => None,
        });
        let l = self.loc;
        let s = if first.is_null() {
            DASH.to_string()
        } else {
            match call.name.as_str() {
                "money" => {
                    let code = call
                        .pos
                        .get(1)
                        .and_then(|e| match &e.kind {
                            ExprKind::Str(s) if s.len() == 3 => Some(s.to_ascii_uppercase()),
                            _ => None,
                        })
                        .unwrap_or_else(|| self.currency.clone());
                    format::as_number(&first)
                        .map(|f| format::money(l, f, &code))
                        .unwrap_or_else(|| DASH.to_string())
                }
                "number" => format::as_number(&first)
                    .map(|f| format::number(l, f, digits))
                    .unwrap_or_else(|| DASH.to_string()),
                "percent" => format::as_number(&first)
                    .map(|f| format::percent(l, f, digits))
                    .unwrap_or_else(|| DASH.to_string()),
                "date" => format::date(l, &first),
                "datetime" => format::datetime(l, &first),
                "ago" => format::ago(l, &first, self.now),
                _ => DASH.to_string(),
            }
        };
        Value::String(s)
    }

    fn cond(&mut self, e: &'a Expr, sc: Scope<'a>) -> bool {
        let e = self.deref(e);
        match &e.kind {
            ExprKind::Op { op, a, b } => match op.as_str() {
                "&&" => self.cond(a, sc) && self.cond(b, sc),
                "||" => self.cond(a, sc) || self.cond(b, sc),
                "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                    let x = self.val(a, sc);
                    let y = self.val(b, sc);
                    match op.as_str() {
                        "==" => eq(&x, &y),
                        "!=" => !eq(&x, &y),
                        _ => match (x.as_f64(), y.as_f64()) {
                            (Some(p), Some(q)) => match op.as_str() {
                                "<" => p < q,
                                ">" => p > q,
                                "<=" => p <= q,
                                _ => p >= q,
                            },
                            _ => false,
                        },
                    }
                }
                _ => false,
            },
            ExprKind::Not(a) => !self.cond(a, sc),
            ExprKind::Bool(b) => *b,
            ExprKind::Path { root, parts } => self.path_val(*root, parts, sc).is_some_and(truthy),
            _ => false,
        }
    }

    // ---- tokens

    fn token(&mut self, e: Option<&'a Expr>, allowed: &[&str], default: &str) -> String {
        let Some(e) = e else {
            return default.to_string();
        };
        let e = self.deref(e);
        match &e.kind {
            ExprKind::Str(s) if allowed.contains(&s.as_str()) => s.clone(),
            _ => default.to_string(),
        }
    }

    /// A tone token, or a tone map picked by the rendered value (`_` is the default).
    fn tone(&mut self, e: Option<&'a Expr>, rendered: &str, default: &str) -> String {
        let Some(e) = e else {
            return default.to_string();
        };
        let e = self.deref(e);
        let pick = |s: &str| -> String {
            if TONES.contains(&s) {
                s.to_string()
            } else {
                default.to_string()
            }
        };
        match &e.kind {
            ExprKind::Str(s) => pick(s),
            ExprKind::Map(entries) => {
                let hit = entries
                    .iter()
                    .find(|m| m.key == rendered)
                    .or_else(|| entries.iter().find(|m| m.key == "_"));
                match hit.map(|m| &m.value.kind) {
                    Some(ExprKind::Str(s)) => pick(s),
                    _ => default.to_string(),
                }
            }
            _ => default.to_string(),
        }
    }

    fn flag(&mut self, e: Option<&'a Expr>, default: bool, sc: Scope<'a>) -> bool {
        match e {
            None => default,
            Some(e) => {
                let v = self.val(e, sc);
                match v {
                    Value::Null => default,
                    other => truthy(&other),
                }
            }
        }
    }

    fn int(&mut self, e: Option<&'a Expr>, default: i64, lo: i64, hi: i64) -> i64 {
        let e = e.map(|e| self.deref(e));
        match e.map(|e| &e.kind) {
            Some(ExprKind::Num { value, .. }) => (*value as i64).clamp(lo, hi),
            _ => default,
        }
    }

    fn next_id(&mut self) -> u32 {
        self.uid += 1;
        self.uid
    }

    // ---- components

    fn page(&mut self, e: &'a Expr) -> (String, String) {
        let e = self.deref(e);
        let ExprKind::Comp(call) = &e.kind else {
            return (String::new(), String::new());
        };
        let Some(spec) = self.cat.component(&call.name) else {
            return (String::new(), String::new());
        };
        let a = Args {
            call,
            pos: &spec.positional,
        };
        let sc = Scope { item: None };
        let title = a.get("title").map(|x| self.text(x, sc)).unwrap_or_default();
        let sub = match self.opt_text(a.get("subtitle"), sc) {
            Some(s) => fill(t::SUB, &[("text", t::t(&s))]),
            None => String::new(),
        };
        let updated = match a.get("updated").map(|x| self.val(x, sc)) {
            Some(v) if !v.is_null() => {
                let when = match format::parse_time(&v) {
                    Some(_) => format::ago(self.loc, &v, self.now),
                    None => format::plain(&v),
                };
                fill(t::UPDATED, &[("text", t::t(&self.loc.updated(&when)))])
            }
            _ => String::new(),
        };
        let kids = a
            .get("children")
            .map(|c| self.kids(c, sc))
            .unwrap_or_default();
        let body: String = kids.iter().map(|(h, _)| h.as_str()).collect();
        let html = fill(
            t::PAGE,
            &[
                ("title", t::t(&title)),
                ("sub", h(&sub)),
                ("updated", h(&updated)),
                ("body", h(&body)),
            ],
        );
        (title, html)
    }

    /// The rendered children of a list: `(markup, component name)`, those whose `when:` is false
    /// left out.
    fn kids(&mut self, list: &'a Expr, sc: Scope<'a>) -> Vec<(String, &'a str)> {
        let list = self.deref(list);
        let ExprKind::List(items) = &list.kind else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for it in items {
            let it = self.deref(it);
            let ExprKind::Comp(call) = &it.kind else {
                continue;
            };
            let extra = self.span_cls(it);
            let html = self.node(it, sc, &extra);
            if !html.is_empty() {
                out.push((html, call.name.as_str()));
            }
        }
        out
    }

    fn span_cls(&mut self, e: &'a Expr) -> String {
        let ExprKind::Comp(call) = &e.kind else {
            return String::new();
        };
        match call.named.iter().find(|n| n.name == "span") {
            Some(n) => {
                let k = self.int(Some(&n.value), 1, 1, 4);
                format!(" vam-b-span-{k}")
            }
            None => String::new(),
        }
    }

    /// One component as markup; empty when its `when:` is false.
    fn node(&mut self, e: &'a Expr, sc: Scope<'a>, extra: &str) -> String {
        let e = self.deref(e);
        let ExprKind::Comp(call) = &e.kind else {
            return String::new();
        };
        let Some(spec) = self.cat.component(&call.name) else {
            return String::new();
        };
        let a = Args {
            call,
            pos: &spec.positional,
        };
        if let Some(w) = call.named.iter().find(|n| n.name == "when") {
            if !self.cond(&w.value, sc) {
                return String::new();
            }
        }
        if self.depth >= MAX_DEPTH {
            return String::new();
        }
        self.depth += 1;
        let out = self.component(spec, &a, e, sc, extra);
        self.depth -= 1;
        out
    }

    fn component(
        &mut self,
        spec: &'static Component,
        a: &Args<'a>,
        e: &'a Expr,
        sc: Scope<'a>,
        extra: &str,
    ) -> String {
        let cls = extra.to_string();
        let name = spec.name.as_str();
        match name {
            "Section" => {
                let title = a.get("title").map(|x| self.text(x, sc)).unwrap_or_default();
                let sub = match self.opt_text(a.get("subtitle"), sc) {
                    Some(s) => fill(t::SUB, &[("text", t::t(&s))]),
                    None => String::new(),
                };
                let kids = a
                    .get("children")
                    .map(|c| self.kids(c, sc))
                    .unwrap_or_default();
                let body: String = kids.iter().map(|(h, _)| h.as_str()).collect();
                let collapsed = self.flag(a.get("collapsed"), false, sc);
                let tpl = if collapsed {
                    t::SECTION_COLLAPSED
                } else {
                    t::SECTION
                };
                fill(
                    tpl,
                    &[
                        ("cls", t::t(&cls)),
                        ("title", t::t(&title)),
                        ("sub", h(&sub)),
                        ("body", h(&body)),
                    ],
                )
            }
            "Row" => {
                let gap = self.token(a.get("gap"), &["small", "medium", "large"], "medium");
                let al = self.token(
                    a.get("align"),
                    &["start", "center", "end", "between"],
                    "start",
                );
                let kids = a
                    .get("children")
                    .map(|c| self.kids(c, sc))
                    .unwrap_or_default();
                let inline = !kids.is_empty()
                    && kids
                        .iter()
                        .all(|(_, n)| matches!(*n, "Button" | "Badge" | "Link"));
                let body: String = kids.iter().map(|(h, _)| h.as_str()).collect();
                let c = format!(
                    "{cls} vam-b-gap-{gap} vam-b-al-{al}{}",
                    if inline { " vam-b-inline" } else { "" }
                );
                fill(t::ROW, &[("cls", t::t(&c)), ("body", h(&body))])
            }
            "Column" => {
                let gap = self.token(a.get("gap"), &["small", "medium", "large"], "medium");
                let kids = a
                    .get("children")
                    .map(|c| self.kids(c, sc))
                    .unwrap_or_default();
                let body: String = kids.iter().map(|(h, _)| h.as_str()).collect();
                let c = format!("{cls} vam-b-gap-{gap}");
                fill(t::COLUMN, &[("cls", t::t(&c)), ("body", h(&body))])
            }
            "Grid" => {
                let gap = self.token(a.get("gap"), &["small", "medium", "large"], "medium");
                let cols = self.int(a.get("cols"), 2, 1, 4);
                let kids = a
                    .get("children")
                    .map(|c| self.kids(c, sc))
                    .unwrap_or_default();
                let allstat = !kids.is_empty() && kids.iter().all(|(_, n)| *n == "Stat");
                let body: String = kids.iter().map(|(h, _)| h.as_str()).collect();
                let c = format!(
                    "{cls} vam-b-gap-{gap} vam-b-cols-{cols}{}",
                    if allstat { " vam-b-allstat" } else { "" }
                );
                fill(t::GRID, &[("cls", t::t(&c)), ("body", h(&body))])
            }
            "Tabs" => self.tabs(a, sc, &cls),
            "Heading" => {
                let level = self.int(a.get("level"), 2, 1, 3);
                let text = a.get("text").map(|x| self.text(x, sc)).unwrap_or_default();
                let tpl = match level {
                    1 => t::HEADING1,
                    3 => t::HEADING3,
                    _ => t::HEADING2,
                };
                fill(tpl, &[("cls", t::t(&cls)), ("text", t::t(&text))])
            }
            "Text" => {
                let text = a.get("text").map(|x| self.text(x, sc)).unwrap_or_default();
                let tone = self.token(a.get("tone"), TONES, "neutral");
                let size = self.token(a.get("size"), &["small", "medium", "large"], "medium");
                let c = if size == "medium" {
                    cls.clone()
                } else {
                    format!("{cls} vam-b-size-{size}")
                };
                fill(
                    t::TEXT,
                    &[
                        ("cls", t::t(&c)),
                        ("tone", t::t(&tone)),
                        ("text", t::t(&text)),
                    ],
                )
            }
            "Stat" => {
                let label = a.get("label").map(|x| self.text(x, sc)).unwrap_or_default();
                let value = a.get("value").map(|x| self.text(x, sc)).unwrap_or_default();
                let tone = self.token(a.get("tone"), TONES, "neutral");
                let delta = match a.get("delta") {
                    Some(d) => {
                        let text = self.text(d, sc);
                        let dir = self.delta_dir(d, sc);
                        let good_up = self.token(a.get("good"), &["up", "down"], "up") == "up";
                        let sign = match dir {
                            Some(x) if x != 0 => {
                                if (x > 0) == good_up {
                                    "good"
                                } else {
                                    "bad"
                                }
                            }
                            _ => "flat",
                        };
                        fill(
                            t::STAT_DELTA,
                            &[("sign", t::t(sign)), ("text", t::t(&text))],
                        )
                    }
                    None => String::new(),
                };
                let hint = match self.opt_text(a.get("hint"), sc) {
                    Some(s) => fill(t::STAT_HINT, &[("text", t::t(&s))]),
                    None => String::new(),
                };
                fill(
                    t::STAT,
                    &[
                        ("cls", t::t(&cls)),
                        ("tone", t::t(&tone)),
                        ("label", t::t(&label)),
                        ("value", t::t(&value)),
                        ("delta", h(&delta)),
                        ("hint", h(&hint)),
                    ],
                )
            }
            "Badge" => {
                let text = a.get("text").map(|x| self.text(x, sc)).unwrap_or_default();
                let tone = self.tone(a.get("tone"), &text, "neutral");
                fill(
                    t::BADGE,
                    &[
                        ("cls", t::t(&cls)),
                        ("tone", t::t(&tone)),
                        ("text", t::t(&text)),
                    ],
                )
            }
            "Progress" => {
                let v = a
                    .get("value")
                    .map(|x| self.val(x, sc))
                    .unwrap_or(Value::Null);
                let max = a
                    .get("max")
                    .map(|x| self.val(x, sc))
                    .and_then(|m| format::as_number(&m))
                    .filter(|m| *m > 0.0)
                    .unwrap_or(100.0);
                let tone = self.token(a.get("tone"), TONES, "accent");
                let num = format::as_number(&v);
                let value = num.unwrap_or(0.0).clamp(0.0, max);
                let pct = if num.is_some() {
                    format::number_with(self.loc, value / max * 100.0, 0, 0)
                } else {
                    DASH.to_string()
                };
                let label = match self.opt_text(a.get("label"), sc) {
                    Some(l) => fill(
                        t::PROGRESS_LABEL,
                        &[("label", t::t(&l)), ("pct", t::t(&pct))],
                    ),
                    None => String::new(),
                };
                fill(
                    t::PROGRESS,
                    &[
                        ("cls", t::t(&cls)),
                        ("tone", t::t(&tone)),
                        ("label", h(&label)),
                        ("value", t::t(&format::plain(&Value::from(value)))),
                        ("max", t::t(&format::plain(&Value::from(max)))),
                    ],
                )
            }
            "KeyValue" => {
                let label = a.get("label").map(|x| self.text(x, sc)).unwrap_or_default();
                let value = a.get("value").map(|x| self.text(x, sc)).unwrap_or_default();
                fill(
                    t::KEYVALUE,
                    &[
                        ("cls", t::t(&cls)),
                        ("label", t::t(&label)),
                        ("value", t::t(&value)),
                    ],
                )
            }
            "Image" => {
                let src = match a.get("src").map(|x| self.deref(x)).map(|x| &x.kind) {
                    Some(ExprKind::Str(s)) => s.clone(),
                    _ => String::new(),
                };
                if !safe_asset(&src) {
                    self.issues.push(issue(
                        Code::BadAsset,
                        &format!("/{}/src", self.cur),
                        e,
                        format!("'{src}' is not a relative workspace path"),
                        "use a relative path like \"img/logo.png\"",
                    ));
                    return String::new();
                }
                let alt = a.get("alt").map(|x| self.text(x, sc)).unwrap_or_default();
                let size = self.token(a.get("size"), &["small", "medium", "large"], "medium");
                let c = if size == "medium" {
                    cls.clone()
                } else {
                    format!("{cls} vam-b-size-{size}")
                };
                fill(
                    t::IMAGE,
                    &[("cls", t::t(&c)), ("src", t::t(&src)), ("alt", t::t(&alt))],
                )
            }
            "Link" => self.link(a, e, sc, &cls),
            "Table" => self.table(a, sc, &cls),
            "List" => self.list(a, sc, &cls),
            "BarChart" | "LineChart" | "PieChart" => self.chart(name, a, sc, &cls),
            "Form" => self.form(a, e, sc, &cls),
            "Button" => self.button(a, e, sc, &cls),
            "Html" => self.html(a, e, &cls),
            _ => String::new(),
        }
    }

    fn delta_dir(&mut self, e: &'a Expr, sc: Scope<'a>) -> Option<i8> {
        let e = self.deref(e);
        let v = match &e.kind {
            ExprKind::Fn(call) => match call.pos.first().map(|a| &a.kind) {
                Some(ExprKind::Path { root, parts }) => self.path_val(*root, parts, sc).cloned(),
                Some(ExprKind::Num { value, .. }) => Some(Value::from(*value)),
                _ => None,
            },
            _ => Some(self.val(e, sc)),
        }?;
        if let Value::String(s) = &v {
            let s = s.trim();
            if s.starts_with('-') || s.starts_with('\u{2212}') {
                return Some(-1);
            }
            if s.starts_with('+') {
                return Some(1);
            }
        }
        let f = format::as_number(&v)?;
        Some(if f > 0.0 {
            1
        } else if f < 0.0 {
            -1
        } else {
            0
        })
    }

    fn link(&mut self, a: &Args<'a>, e: &'a Expr, sc: Scope<'a>, cls: &str) -> String {
        let label = a.get("label").map(|x| self.text(x, sc)).unwrap_or_default();
        let url = a.get("url").map(|x| self.val(x, sc)).unwrap_or(Value::Null);
        match &url {
            Value::Null => fill(t::LINK_OFF, &[("cls", t::t(cls)), ("label", t::t(&label))]),
            Value::String(u) if safe_url(u) => fill(
                t::LINK,
                &[
                    ("cls", t::t(cls)),
                    ("url", t::t(u)),
                    ("label", t::t(&label)),
                ],
            ),
            other => {
                // Data-bound (or hand-built) address that is not https or mailto: refused (BK-R72).
                let shown = format::plain(other);
                let shown: String = shown.chars().take(60).collect();
                self.issues.push(issue(
                    Code::BadUrl,
                    &format!("/{}/url", self.cur),
                    e,
                    format!(
                        "the data holds '{shown}', which is not an https:// or mailto: address"
                    ),
                    "fix the value in the snapshot: Link takes https:// or mailto: only",
                ));
                String::new()
            }
        }
    }

    fn tabs(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let id = self.next_id();
        let Some(list) = a.get("tabs") else {
            return String::new();
        };
        let list = self.deref(list);
        let ExprKind::List(items) = &list.kind else {
            return String::new();
        };
        let (mut radios, mut labels, mut panels) = (String::new(), String::new(), String::new());
        let name = format!("vam-t{id}");
        for (i, it) in items.iter().take(8).enumerate() {
            let it = self.deref(it);
            let ExprKind::Comp(call) = &it.kind else {
                continue;
            };
            let Some(spec) = self.cat.component(&call.name) else {
                continue;
            };
            let ta = Args {
                call,
                pos: &spec.positional,
            };
            let label = ta
                .get("label")
                .map(|x| self.text(x, sc))
                .unwrap_or_default();
            let kids = ta
                .get("children")
                .map(|c| self.kids(c, sc))
                .unwrap_or_default();
            let body: String = kids.iter().map(|(h, _)| h.as_str()).collect();
            let n = (i + 1).to_string();
            let tid = format!("{name}-{n}");
            let checked = if i == 0 { " checked" } else { "" };
            radios.push_str(&fill(
                t::TAB_RADIO,
                &[
                    ("n", t::t(&n)),
                    ("name", t::t(&name)),
                    ("id", t::t(&tid)),
                    ("checked", h(checked)),
                ],
            ));
            labels.push_str(&fill(
                t::TAB_LABEL,
                &[("n", t::t(&n)), ("id", t::t(&tid)), ("label", t::t(&label))],
            ));
            panels.push_str(&fill(t::TAB_PANEL, &[("n", t::t(&n)), ("body", h(&body))]));
        }
        fill(
            t::TABS,
            &[
                ("cls", t::t(cls)),
                ("radios", h(&radios)),
                ("labels", h(&labels)),
                ("panels", h(&panels)),
            ],
        )
    }

    // ---- data

    fn rows(&mut self, e: Option<&'a Expr>, sc: Scope<'a>) -> Option<&'a Vec<Value>> {
        let e = self.deref(e?);
        match &e.kind {
            ExprKind::Path { root, parts } => match self.path_val(*root, parts, sc)? {
                Value::Array(a) => Some(a),
                _ => None,
            },
            _ => None,
        }
    }

    /// The rows a list of `total` shows: its own `limit`, or less when the page is too big.
    fn row_limit(&mut self, a: &Args<'a>, total: usize) -> usize {
        let own = self.int(a.get("limit"), 50, 1, MAX_ROWS as i64) as usize;
        let limit = own.min(self.row_limit);
        self.longest = self.longest.max(limit.min(total));
        limit
    }

    fn empty(&mut self, a: &Args<'a>, sc: Scope<'a>, block: &str, cls: &str) -> String {
        let text = self
            .opt_text(a.get("empty"), sc)
            .unwrap_or_else(|| "Nothing yet".to_string());
        fill(
            t::EMPTY,
            &[
                ("cls", t::t(cls)),
                ("block", t::t(block)),
                ("text", t::t(&text)),
            ],
        )
    }

    fn table(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let rows = self.rows(a.get("rows"), sc).filter(|r| !r.is_empty());
        let Some(rows) = rows else {
            return self.empty(a, sc, "Table", cls);
        };
        let limit = self.row_limit(a, rows.len());
        // Columns: (label, value expr, align).
        let mut cols: Vec<(String, Option<&'a Expr>, String)> = Vec::new();
        if let Some(list) = a.get("columns") {
            let list = self.deref(list);
            if let ExprKind::List(items) = &list.kind {
                for it in items {
                    let it = self.deref(it);
                    let ExprKind::Comp(call) = &it.kind else {
                        continue;
                    };
                    let Some(spec) = self.cat.component(&call.name) else {
                        continue;
                    };
                    let ca = Args {
                        call,
                        pos: &spec.positional,
                    };
                    let label = ca
                        .get("label")
                        .map(|x| self.text(x, sc))
                        .unwrap_or_default();
                    let align = self.token(ca.get("align"), &["start", "center", "end"], "start");
                    cols.push((label, ca.get("value"), align));
                }
            }
        }
        let mut actions: Vec<&'a Expr> = Vec::new();
        if let Some(list) = a.get("actions") {
            let list = self.deref(list);
            if let ExprKind::List(items) = &list.kind {
                actions.extend(items.iter());
            }
        }
        let id = format!("vam-tbl{}", self.next_id());
        let mut head: String = cols
            .iter()
            .map(|(l, _, al)| fill(t::TH, &[("align", t::t(al)), ("label", t::t(l))]))
            .collect();
        if !actions.is_empty() {
            head.push_str(t::TH_ACTIONS);
        }
        let mut body = String::new();
        for row in rows.iter().take(limit) {
            let rs = Scope { item: Some(row) };
            let mut cells = String::new();
            for (_, v, al) in &cols {
                let inner = match v {
                    Some(v) => {
                        let d = self.deref(v);
                        if matches!(d.kind, ExprKind::Comp(_)) {
                            self.node(d, rs, "")
                        } else {
                            t::esc(&self.text(d, rs))
                        }
                    }
                    None => String::new(),
                };
                cells.push_str(&fill(t::TD, &[("align", t::t(al)), ("body", h(&inner))]));
            }
            if !actions.is_empty() {
                let mut btns = String::new();
                for b in &actions {
                    btns.push_str(&self.node(b, rs, ""));
                }
                cells.push_str(&fill(t::TD_ACTIONS, &[("body", h(&btns))]));
            }
            body.push_str(&fill(t::TR, &[("cells", h(&cells))]));
        }
        let search = if self.flag(a.get("search"), false, sc) {
            fill(
                t::SEARCH,
                &[("id", t::t(&id)), ("placeholder", t::t(self.loc.search()))],
            )
        } else {
            String::new()
        };
        let sort = if self.flag(a.get("sort"), true, sc) {
            " data-vam-sort"
        } else {
            ""
        };
        let more = if rows.len() > limit {
            fill(
                t::MORE,
                &[("text", t::t(&self.loc.more(rows.len() - limit)))],
            )
        } else {
            String::new()
        };
        fill(
            t::TABLE,
            &[
                ("cls", t::t(cls)),
                ("search", h(&search)),
                ("id", t::t(&id)),
                ("sort", h(sort)),
                ("head", h(&head)),
                ("rows", h(&body)),
                ("more", h(&more)),
            ],
        )
    }

    fn list(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let rows = self.rows(a.get("rows"), sc).filter(|r| !r.is_empty());
        let Some(rows) = rows else {
            return self.empty(a, sc, "List", cls);
        };
        let limit = self.row_limit(a, rows.len());
        let Some(tpl) = a.get("template") else {
            return String::new();
        };
        let mut items = String::new();
        for row in rows.iter().take(limit) {
            let body = self.node(tpl, Scope { item: Some(row) }, "");
            if !body.is_empty() {
                items.push_str(&fill(t::LIST_ITEM, &[("body", h(&body))]));
            }
        }
        let more = if rows.len() > limit {
            fill(
                t::MORE,
                &[("text", t::t(&self.loc.more(rows.len() - limit)))],
            )
        } else {
            String::new()
        };
        fill(
            t::LIST,
            &[("cls", t::t(cls)), ("items", h(&items)), ("more", h(&more))],
        )
    }

    /// A chart field: `item.x` or the field name as a string.
    fn field(&mut self, e: &'a Expr) -> Option<Vec<String>> {
        let e = self.deref(e);
        match &e.kind {
            ExprKind::Path {
                root: PathRoot::Item,
                parts,
            } => Some(parts.clone()),
            ExprKind::Str(s) => Some(s.split('.').map(str::to_string).collect()),
            _ => None,
        }
    }

    fn chart(&mut self, name: &str, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let rows = self.rows(a.get("rows"), sc).filter(|r| !r.is_empty());
        let block = name.to_string();
        let Some(rows) = rows else {
            return fill(
                t::EMPTY,
                &[
                    ("cls", t::t(cls)),
                    ("block", t::t(&block)),
                    ("text", t::t(DASH)),
                ],
            );
        };
        let total = rows.len();
        let shown = &rows[..total.min(svg::MAX_POINTS)];
        let note = if total > svg::MAX_POINTS {
            fill(
                t::CHART_NOTE,
                &[("text", t::t(&self.loc.points(svg::MAX_POINTS, total)))],
            )
        } else {
            String::new()
        };
        let height = self.token(a.get("height"), &["small", "medium", "large"], "medium");
        let loc = self.loc;
        let num = |row: &Value, f: &Option<Vec<String>>| -> Option<f64> {
            f.as_ref()
                .and_then(|p| get_path(row, p))
                .and_then(format::as_number)
                // Hostile numbers (NaN, Inf, near f64::MAX) would break the axis maths: drop the
                // non-finite ones and bound the rest.
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(-1e15, 1e15))
        };
        let cell = |row: &Value, f: &Option<Vec<String>>| -> String {
            match f.as_ref().and_then(|p| get_path(row, p)) {
                Some(v) => format::plain(v),
                None => DASH.to_string(),
            }
        };
        let (svg_html, legend_items): (Option<String>, Vec<String>);
        if name == "PieChart" {
            let lf = a.get("label").and_then(|x| self.field(x));
            let vf = a.get("value").and_then(|x| self.field(x));
            let labels: Vec<String> = shown.iter().map(|r| cell(r, &lf)).collect();
            let values: Vec<f64> = shown.iter().map(|r| num(r, &vf).unwrap_or(0.0)).collect();
            let donut = self.flag(a.get("donut"), false, sc);
            let aria = labels.join(", ");
            svg_html = svg::pie(loc, &labels, &values, donut, &height, &aria);
            legend_items = labels
                .iter()
                .zip(values.iter())
                .enumerate()
                .filter(|(_, (_, v))| **v > 0.0)
                .map(|(i, (l, v))| {
                    fill(
                        t::CHART_KEY,
                        &[
                            ("n", t::t(&(i % 6).to_string())),
                            (
                                "label",
                                t::t(&format!("{l}: {}", format::number(loc, *v, None))),
                            ),
                        ],
                    )
                })
                .collect();
        } else {
            let xf = a.get("x").and_then(|x| self.field(x));
            let mut ys: Vec<Option<Vec<String>>> = Vec::new();
            if let Some(y) = a.get("y") {
                let y = self.deref(y);
                match &y.kind {
                    ExprKind::List(items) => {
                        for it in items.iter().take(6) {
                            ys.push(self.field(it));
                        }
                    }
                    _ => ys.push(self.field(y)),
                }
            }
            let mut names: Vec<String> = Vec::new();
            if let Some(n) = a.get("names") {
                let n = self.deref(n);
                if let ExprKind::List(items) = &n.kind {
                    for it in items {
                        names.push(self.text(it, sc));
                    }
                }
            }
            for (i, y) in ys.iter().enumerate() {
                if names.len() <= i && ys.len() > 1 {
                    names.push(y.as_ref().map(|p| p.join(".")).unwrap_or_default());
                }
            }
            let cats: Vec<String> = shown.iter().map(|r| cell(r, &xf)).collect();
            let series: Vec<Vec<Option<f64>>> = ys
                .iter()
                .map(|y| shown.iter().map(|r| num(r, y)).collect())
                .collect();
            let aria = names.join(", ");
            let chart = svg::Chart {
                loc,
                cats: &cats,
                series: &series,
                names: &names,
                height: &height,
                label: &aria,
            };
            svg_html = Some(if name == "BarChart" {
                let stacked = self.flag(a.get("stacked"), false, sc);
                let horizontal = self.flag(a.get("horizontal"), false, sc);
                svg::bar(&chart, stacked, horizontal)
            } else {
                let area = self.flag(a.get("area"), false, sc);
                svg::line(&chart, area)
            });
            legend_items = if series.len() > 1 {
                names
                    .iter()
                    .take(series.len())
                    .enumerate()
                    .map(|(i, nm)| {
                        fill(
                            t::CHART_KEY,
                            &[("n", t::t(&(i % 6).to_string())), ("label", t::t(nm))],
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };
        }
        let Some(svg_html) = svg_html else {
            return fill(
                t::EMPTY,
                &[
                    ("cls", t::t(cls)),
                    ("block", t::t(&block)),
                    ("text", t::t(DASH)),
                ],
            );
        };
        let legend = if legend_items.is_empty() {
            String::new()
        } else {
            fill(t::CHART_LEGEND, &[("items", h(&legend_items.concat()))])
        };
        fill(
            t::CHART,
            &[
                ("cls", t::t(cls)),
                ("block", t::t(&block)),
                ("svg", h(&svg_html)),
                ("legend", h(&legend)),
                ("note", h(&note)),
            ],
        )
    }

    // ---- actions

    fn action_name(&mut self, a: &Args<'a>, e: &'a Expr) -> Option<String> {
        let n = match a.get("action").map(|x| self.deref(x)).map(|x| &x.kind) {
            Some(ExprKind::Str(s)) => s.clone(),
            _ => String::new(),
        };
        let ok = !n.is_empty()
            && n.len() <= 40
            && n.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && n.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !ok {
            self.issues.push(issue(
                Code::UnknownAction,
                &format!("/{}/action", self.cur),
                e,
                format!("'{n}' is not an action name"),
                "an action name is snake_case, as in page.json",
            ));
            return None;
        }
        Some(n)
    }

    fn hidden_values(&mut self, a: &Args<'a>, sc: Scope<'a>) -> String {
        let mut out = String::new();
        let Some(v) = a.get("values") else {
            return out;
        };
        let v = self.deref(v);
        if let ExprKind::Map(entries) = &v.kind {
            for m in entries {
                let val = self.val(&m.value, sc);
                let s = if val.is_null() {
                    String::new()
                } else {
                    format::plain(&val)
                };
                out.push_str(&fill(
                    t::HIDDEN,
                    &[("name", t::t(&m.key)), ("value", t::t(&s))],
                ));
            }
        }
        out
    }

    fn submit(&mut self, a: &Args<'a>, label: &str, sc: Scope<'a>) -> String {
        let tone = self.token(a.get("tone"), &["accent", "neutral", "danger"], "accent");
        match self.opt_text(a.get("confirm"), sc) {
            Some(msg) => {
                let id = format!("vam-c{}", self.next_id());
                fill(
                    t::CONFIRM,
                    &[
                        ("tone", t::t(&tone)),
                        ("id", t::t(&id)),
                        ("label", t::t(label)),
                        ("message", t::t(&msg)),
                        ("cancel", t::t(self.loc.cancel())),
                    ],
                )
            }
            None => fill(t::SUBMIT, &[("tone", t::t(&tone)), ("label", t::t(label))]),
        }
    }

    fn button(&mut self, a: &Args<'a>, e: &'a Expr, sc: Scope<'a>, cls: &str) -> String {
        let Some(action) = self.action_name(a, e) else {
            return String::new();
        };
        let label = a.get("label").map(|x| self.text(x, sc)).unwrap_or_default();
        let hidden = self.hidden_values(a, sc);
        let submit = self.submit(a, &label, sc);
        fill(
            t::BUTTON_FORM,
            &[
                ("cls", t::t(cls)),
                ("action", t::t(&action)),
                ("hidden", h(&hidden)),
                ("submit", h(&submit)),
            ],
        )
    }

    fn form(&mut self, a: &Args<'a>, e: &'a Expr, sc: Scope<'a>, cls: &str) -> String {
        let Some(action) = self.action_name(a, e) else {
            return String::new();
        };
        let hidden = self.hidden_values(a, sc);
        let mut fields = String::new();
        if let Some(list) = a.get("fields") {
            let list = self.deref(list);
            if let ExprKind::List(items) = &list.kind {
                for it in items {
                    fields.push_str(&self.field_node(it, sc));
                }
            }
        }
        let label = self
            .opt_text(a.get("submit"), sc)
            .unwrap_or_else(|| "Save".to_string());
        let submit = self.submit(a, &label, sc);
        fill(
            t::FORM,
            &[
                ("cls", t::t(cls)),
                ("action", t::t(&action)),
                ("hidden", h(&hidden)),
                ("fields", h(&fields)),
                ("submit", h(&submit)),
            ],
        )
    }

    fn field_node(&mut self, e: &'a Expr, sc: Scope<'a>) -> String {
        let e = self.deref(e);
        let ExprKind::Comp(call) = &e.kind else {
            return String::new();
        };
        let Some(spec) = self.cat.component(&call.name) else {
            return String::new();
        };
        let a = Args {
            call,
            pos: &spec.positional,
        };
        if let Some(w) = call.named.iter().find(|n| n.name == "when") {
            if !self.cond(&w.value, sc) {
                return String::new();
            }
        }
        let name = match a.get("name").map(|x| self.deref(x)).map(|x| &x.kind) {
            Some(ExprKind::Str(s)) => s.clone(),
            _ => return String::new(),
        };
        let label = a.get("label").map(|x| self.text(x, sc)).unwrap_or_default();
        fn at(n: &str, v: &str) -> String {
            format!(" {n}=\"{}\"", t::esc(v))
        }
        let mut attrs = String::new();
        if self.flag(a.get("required"), false, sc) {
            attrs.push_str(" required");
        }
        let value_of = |r: &mut R<'a>, p: &str| -> Option<String> {
            let v = a.get(p).map(|x| r.val(x, sc))?;
            (!v.is_null()).then(|| format::plain(&v))
        };
        let base = [("name", t::t(&name)), ("label", t::t(&label))];
        match call.name.as_str() {
            "Input" => {
                if let Some(p) = self.opt_text(a.get("placeholder"), sc) {
                    attrs.push_str(&at("placeholder", &p));
                }
                let max = self.int(a.get("maxLength"), 0, 0, 4000);
                if max > 0 {
                    attrs.push_str(&at("maxlength", &max.to_string()));
                }
                let value = value_of(self, "value");
                if self.flag(a.get("multiline"), false, sc) {
                    let v = value.unwrap_or_default();
                    fill(
                        t::FIELD_TEXTAREA,
                        &[
                            base[0].clone_slot(),
                            base[1].clone_slot(),
                            ("attrs", h(&attrs)),
                            ("value", t::t(&v)),
                        ],
                    )
                } else {
                    if let Some(v) = value {
                        attrs.push_str(&at("value", &v));
                    }
                    fill(
                        t::FIELD_INPUT,
                        &[
                            base[0].clone_slot(),
                            base[1].clone_slot(),
                            ("attrs", h(&attrs)),
                        ],
                    )
                }
            }
            "Number" => {
                for p in ["min", "max", "step", "value"] {
                    if let Some(v) = value_of(self, p) {
                        attrs.push_str(&at(p, &v));
                    }
                }
                if a.get("step").is_none() {
                    attrs.push_str(" step=\"any\"");
                }
                if let Some(p) = self.opt_text(a.get("placeholder"), sc) {
                    attrs.push_str(&at("placeholder", &p));
                }
                fill(
                    t::FIELD_NUMBER,
                    &[
                        base[0].clone_slot(),
                        base[1].clone_slot(),
                        ("attrs", h(&attrs)),
                    ],
                )
            }
            "Date" => {
                for p in ["min", "max", "value"] {
                    if let Some(v) = value_of(self, p) {
                        let v: String = if v.len() >= 10 && v.is_char_boundary(10) {
                            v[..10].to_string()
                        } else {
                            v
                        };
                        attrs.push_str(&at(p, &v));
                    }
                }
                fill(
                    t::FIELD_DATE,
                    &[
                        base[0].clone_slot(),
                        base[1].clone_slot(),
                        ("attrs", h(&attrs)),
                    ],
                )
            }
            "Toggle" => {
                let on = match a.get("value") {
                    Some(v) => truthy(&self.val(v, sc)),
                    None => false,
                };
                if on {
                    attrs.push_str(" checked");
                }
                fill(
                    t::FIELD_TOGGLE,
                    &[
                        base[0].clone_slot(),
                        base[1].clone_slot(),
                        ("attrs", h(&attrs)),
                    ],
                )
            }
            "Select" => {
                let selected = value_of(self, "value");
                let mut opts = String::new();
                if let Some(p) = self.opt_text(a.get("placeholder"), sc) {
                    opts.push_str(&fill(
                        t::OPTION,
                        &[
                            ("value", t::t("")),
                            ("label", t::t(&p)),
                            ("selected", h("")),
                        ],
                    ));
                }
                let mut pairs: Vec<(String, String)> = Vec::new();
                if let Some(o) = a.get("options") {
                    let o = self.deref(o);
                    match &o.kind {
                        ExprKind::List(items) => {
                            for it in items {
                                let s = self.text(it, sc);
                                pairs.push((s.clone(), s));
                            }
                        }
                        ExprKind::Path { root, parts } => {
                            if let Some(Value::Array(list)) = self.path_val(*root, parts, sc) {
                                for v in list {
                                    match v {
                                        Value::Object(m) => {
                                            let val = m
                                                .get("value")
                                                .map(format::plain)
                                                .unwrap_or_default();
                                            let lab = m
                                                .get("label")
                                                .map(format::plain)
                                                .unwrap_or_else(|| val.clone());
                                            pairs.push((val, lab));
                                        }
                                        other => {
                                            let s = format::plain(other);
                                            pairs.push((s.clone(), s));
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                for (v, l) in pairs.iter().take(500) {
                    let sel = if selected.as_deref() == Some(v.as_str()) {
                        " selected"
                    } else {
                        ""
                    };
                    opts.push_str(&fill(
                        t::OPTION,
                        &[("value", t::t(v)), ("label", t::t(l)), ("selected", h(sel))],
                    ));
                }
                fill(
                    t::FIELD_SELECT,
                    &[
                        base[0].clone_slot(),
                        base[1].clone_slot(),
                        ("attrs", h(&attrs)),
                        ("options", h(&opts)),
                    ],
                )
            }
            _ => String::new(),
        }
    }

    // ---- Html

    fn html(&mut self, a: &Args<'a>, e: &'a Expr, cls: &str) -> String {
        let src = match a.get("html").map(|x| self.deref(x)).map(|x| &x.kind) {
            Some(ExprKind::Str(s)) | Some(ExprKind::Raw(s)) => s.clone(),
            _ => String::new(),
        };
        if src.to_lowercase().contains("data-vam-") {
            self.issues.push(issue(
                Code::HtmlInvalid,
                &format!("/{}/html", self.cur),
                e,
                "Html cannot hold data-vam-action or other data-vam-* attributes".into(),
                "Html is static; use Form or Button components for actions",
            ));
            return String::new();
        }
        self.html_n += 1;
        let wrap = format!("vam-b-html-{}", self.html_n);
        let body = scope_styles(&src, &wrap);
        fill(
            t::HTML,
            &[("wrap", t::t(&format!("{wrap}{cls}"))), ("body", h(&body))],
        )
    }
}

trait CloneSlot<'s> {
    fn clone_slot(&self) -> (&'s str, Slot<'s>);
}

impl<'s> CloneSlot<'s> for (&'s str, Slot<'s>) {
    fn clone_slot(&self) -> (&'s str, Slot<'s>) {
        (
            self.0,
            match &self.1 {
                Slot::Text(x) => Slot::Text(x),
                Slot::Html(x) => Slot::Html(x),
            },
        )
    }
}

// ---- Html CSS scoping (BK-R61)

/// Rewrites the content of every `<style>` element of the fragment so its rules sit inside one
/// nested rule under `.wrap`. Rules that cannot nest (`@keyframes`, `@font-face`, ...) stay as
/// they are; the cleaner judges them.
fn scope_styles(fragment: &str, wrap: &str) -> String {
    let low = fragment.to_ascii_lowercase();
    let mut out = String::with_capacity(fragment.len() + 64);
    let mut pos = 0;
    while let Some(rel) = low[pos..].find("<style") {
        let start = pos + rel;
        let after = start + "<style".len();
        let next = low.as_bytes().get(after).copied();
        if !matches!(
            next,
            Some(b'>')
                | Some(b'/')
                | Some(b' ')
                | Some(b'\t')
                | Some(b'\n')
                | Some(b'\r')
                | Some(0x0c)
        ) {
            out.push_str(&fragment[pos..after]);
            pos = after;
            continue;
        }
        let Some(gt) = low[after..].find('>').map(|i| after + i + 1) else {
            break;
        };
        let Some(end) = low[gt..].find("</style").map(|i| gt + i) else {
            break;
        };
        out.push_str(&fragment[pos..gt]);
        out.push_str(&scope_css(&fragment[gt..end], wrap));
        pos = end;
    }
    out.push_str(&fragment[pos..]);
    out
}

fn scope_css(css: &str, wrap: &str) -> String {
    let mut nested = String::new();
    let mut free = String::new();
    for rule in split_rules(css) {
        let r = rule.trim_start();
        let lower = r.to_ascii_lowercase();
        let keep = [
            "@keyframes",
            "@-webkit-keyframes",
            "@font-face",
            "@property",
            "@layer",
            "@import",
            "@namespace",
            "@charset",
            "@page",
        ]
        .iter()
        .any(|p| lower.starts_with(p));
        if keep {
            free.push_str(&rule);
            free.push('\n');
        } else {
            nested.push_str(&rule);
            nested.push('\n');
        }
    }
    format!("{free}.{wrap} {{\n{nested}}}\n")
}

/// Top-level rules of a stylesheet: each up to its closing `}` or `;`, comments dropped.
pub(super) fn split_rules(css: &str) -> Vec<String> {
    let b: Vec<char> = css.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut depth, mut i) = (0usize, 0usize);
    while i < b.len() {
        let c = b[i];
        if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
            continue;
        }
        if c == '"' || c == '\'' {
            cur.push(c);
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == '\\' && i + 1 < b.len() {
                    cur.push(b[i]);
                    i += 1;
                }
                cur.push(b[i]);
                i += 1;
            }
            if i < b.len() {
                cur.push(b[i]);
                i += 1;
            }
            continue;
        }
        if c == '}' && depth == 0 {
            // A stray closing brace would close the scoping wrapper early: drop it.
            i += 1;
            continue;
        }
        cur.push(c);
        match c {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.push(std::mem::take(&mut cur));
                }
            }
            ';' if depth == 0 => out.push(std::mem::take(&mut cur)),
            _ => {}
        }
        i += 1;
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}
