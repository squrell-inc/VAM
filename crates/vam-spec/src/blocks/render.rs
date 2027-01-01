//! `render`: a checked program and a snapshot become a clean Page (BK-R32).
//!
//! The HTML is written only from the host templates in `spec/page/blocks/templates/` and styled
//! only by the host CSS `spec/page/blocks/blocks.css` (BK-R15). Every piece of text is escaped;
//! the output goes through `vam_page::clean` and its `CleanPage` is returned (BK-R18). The module
//! does no I/O: files come through the caller's file source, the time from `Theme::now`.

use super::catalog::{catalog, Catalog, Component};
use super::fill::{Fills, Mode};
use super::format::{self, Locale, DASH};
use super::html::place_html;
use super::issue::{Code, Issue, Severity};
use super::look::Look;
use super::model::{Call, Expr, ExprKind, PathRoot, Program};
use super::parse::parse_inner;
use super::parts::Parts;
use super::style::{style_of, Wears};
use super::svg;
use super::template::{self as t, fill, h, Slot};
use super::{ask, Checked, Kind, TONES};
use pop_ups::row_is;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use vam_page::{
    clean, CleanOptions, CleanPage, FileSource, IssueKind, Limits, Motion, PageIssue, ReadError,
    MAX_DESIGNED_CSS_BYTES, MAX_DRAWN_ELEMENTS, WHOLE_TIMES,
};

mod classes;
mod moves;
mod parts;
mod pieces;
mod pop_ups;

pub use moves::{render_at, with_here};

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
    /// The colours that apps may use now (full-apps FA-R347).
    pub accents: Vec<String>,
    /// How much apps move: `normal`, `calm` or `none`.
    pub motion: String,
}

impl Theme {
    pub fn new(locale: &str, currency: &str, now: i64) -> Self {
        Theme {
            locale: locale.to_string(),
            currency: currency.to_string(),
            now,
            accents: crate::accents::accent_names().to_vec(),
            motion: "normal".to_string(),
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

/// The label, value and alignment of one `Col` of a `Table`, and the `Col`.
type Column<'a> = (String, Option<&'a Expr>, String, (&'a Expr, &'a Call));

struct R<'a> {
    cat: &'static Catalog,
    stmts: HashMap<&'a str, &'a Expr>,
    data: &'a Value,
    /// See [`Checked::made_of_files`].
    made_of_files: bool,
    /// See [`Checked::asked_first`].
    asked_first: &'a [String],
    /// The page wears the app's design.
    designed: bool,
    /// See [`Checked::approver_actions`].
    approver_actions: &'a [String],
    loc: &'static Locale,
    currency: String,
    now: i64,
    uid: u32,
    html_n: u32,
    /// The `Html` texts of all screens, which number their boxes (full-apps FA-R267).
    shared_html: &'a [&'a str],
    issues: Vec<Issue>,
    inner: HashMap<String, Option<Expr>>,
    depth: usize,
    cur: String,
    /// The most rows each `Table` and `List` shows, when the page is too big without it.
    row_limit: usize,
    /// The most rows a `Table` or `List` of the page shows.
    longest: usize,
    /// The icons the page uses, by name, with their drawings.
    icons: BTreeMap<&'static str, &'static str>,
    /// A `Table` or `List` was drawn, on this page or this screen of it (AL-R243).
    listed: bool,
    kind: Kind,
    /// The boxes that buttons and rows open. They stand at the end of the page, or of the `Filter`
    /// they are in: hidden parts can't hide them there, and a row's text stays its own (AL-R320).
    boxes: String,
    /// The `Filter` around what is being drawn, in an app.
    filter: Option<pop_ups::Filtering>,
    /// The items of a `Menu` are being drawn, which are quiet.
    in_menu: bool,
    crowded: Vec<CrowdedFilter>,
    /// The share of the page's columns that the box being drawn has, for its charts (FA-R304).
    share: f64,
    /// The columns of the `Grid` whose children are drawn next.
    cols: i64,
    /// The routes of an app with screens, from `page.json`.
    screens: Option<&'a Value>,
    /// The menu of those, once its `Nav` is drawn.
    menu_of_screens: Option<moves::Menu>,
    /// The HTML parts of the app, and their fillings.
    parts: &'a Parts,
    fills: &'a mut Fills,
    /// The classes that the app's CSS uses (full-apps FA-R331): no other is written.
    used: &'a BTreeSet<String>,
    /// The names of the statements of each piece; empty without `used`.
    names: classes::Names<'a>,
    /// The places of parts that this drawing left empty, for the log.
    left_empty: Vec<Issue>,
    /// Where an `Html` block's images are read from.
    files: &'a dyn FileSource,
}

/// One child of a list of children, as drawn.
struct Kid<'a> {
    html: String,
    name: &'a str,
    /// How many columns of a `Grid` it takes.
    span: i64,
}

fn joined(kids: &[Kid<'_>]) -> String {
    kids.iter().map(|k| k.html.as_str()).collect()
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

/// The number in a chart field of a row.
fn num(row: &Value, field: &Option<Vec<String>>) -> Option<f64> {
    field
        .as_ref()
        .and_then(|p| get_path(row, p))
        .and_then(format::as_number)
        // Hostile numbers (NaN, Inf, near f64::MAX) would break the axis maths: drop the
        // non-finite ones and bound the rest.
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(-1e15, 1e15))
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
    pub crowded: Vec<CrowdedFilter>,
    /// The HTML parts that could not be filled, at an open (FA-R321); the caller logs them.
    pub left_empty: Vec<Issue>,
}

/// A `Filter` whose field has more values than it has choices (AL-R330).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrowdedFilter {
    pub field: String,
    pub values: usize,
}

/// Why one drawing gave no page.
#[derive(Debug)]
pub enum Refused {
    /// Over the element or the size cap, which fewer rows can help. `longest` is the most rows a
    /// list of the page showed.
    TooBig {
        issues: Vec<Issue>,
        longest: usize,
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
    let mut fills = Fills::new(theme.clone(), checked.parts.mode);
    let mut once = |limit| {
        let fills = &mut fills;
        draw_with(
            checked, snapshot, theme, files, print_css, limit, false, fills,
        )
    };
    let (first, longest) = match once(None) {
        Ok((page, crowded, left_empty)) => {
            return Ok(Drawn {
                page,
                row_limit: None,
                crowded,
                left_empty,
            })
        }
        Err(Refused::TooBig { issues, longest }) => (issues, longest),
        Err(Refused::Other(issues)) => return Err(issues),
    };
    // Every limit below `low` fits, and none from `high` on.
    let (mut low, mut high) = (1, longest);
    let mut best = None;
    while low < high {
        let limit = low + (high - low) / 2;
        match once(Some(limit)) {
            Ok((page, crowded, left_empty)) => {
                best = Some(Drawn {
                    page,
                    row_limit: Some(limit),
                    crowded,
                    left_empty,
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
    let mut fills = Fills::new(theme.clone(), checked.parts.mode);
    let fills = &mut fills;
    draw_with(
        checked, snapshot, theme, files, print_css, row_limit, false, fills,
    )
    .map(|(page, ..)| page)
}

/// The files that a page too big to show uses with all its rows, checked as those of any page. So
/// a file that only a later row uses is stored, or refused, as on a page that fits. `TooBig` when
/// the page is over that by far.
pub fn files_of_all_rows(
    checked: &Checked,
    snapshot: &Value,
    theme: &Theme,
    files: &dyn FileSource,
) -> Result<Vec<String>, Refused> {
    let mut fills = Fills::new(theme.clone(), checked.parts.mode);
    let (page, ..) = draw_with(
        checked, snapshot, theme, files, None, None, true, &mut fills,
    )?;
    Ok(page.assets.into_iter().map(|a| a.path).collect())
}

/// A drawn page, its crowded filters and its empty places.
type Once = (CleanPage, Vec<CrowdedFilter>, Vec<Issue>);

#[allow(clippy::too_many_arguments)]
fn draw_with(
    checked: &Checked,
    snapshot: &Value,
    theme: &Theme,
    files: &dyn FileSource,
    print_css: Option<&str>,
    row_limit: Option<usize>,
    whole: bool,
    fills: &mut Fills,
) -> Result<Once, Refused> {
    fills.draw_again();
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
    let look = Look::of(&checked.look, &checked.parts);
    let mut r = R {
        cat,
        stmts,
        data: snapshot,
        made_of_files: checked.made_of_files,
        asked_first: &checked.asked_first,
        designed: checked.design.is_some(),
        approver_actions: &checked.approver_actions,
        loc: format::locale(&theme.locale),
        currency,
        now: theme.now,
        uid: 0,
        html_n: 0,
        shared_html: &look.html,
        issues: Vec::new(),
        inner: HashMap::new(),
        depth: 0,
        cur: "root".into(),
        row_limit: row_limit.unwrap_or(MAX_ROWS),
        longest: 0,
        icons: BTreeMap::new(),
        listed: false,
        kind: checked.kind,
        boxes: String::new(),
        filter: None,
        in_menu: false,
        crowded: Vec::new(),
        share: 1.0,
        cols: 0,
        screens: checked.schema.as_ref().and_then(|s| s.get("screens")),
        menu_of_screens: None,
        parts: &checked.parts,
        fills,
        used: &checked.classes,
        names: classes::names(checked),
        left_empty: Vec::new(),
        files,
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
    // The design comes after all of VAM's CSS and before the print style (FA-R343). Its type is
    // made by the checker alone, so no other CSS can stand here.
    let design = checked.design.as_ref();
    let motion = Motion::of(&theme.motion);
    let styled = |css: String| {
        if css.is_empty() {
            css
        } else {
            format!("<style>{css}</style>")
        }
    };
    let own = styled(design.map_or_else(String::new, |d| d.css(motion)));
    // `design/print.css` is the app's print style when it has one (FA-R345).
    let paper = design.map(|d| d.print_css()).filter(|css| !css.is_empty());
    let print = styled(
        paper
            .or_else(|| print_css.map(str::to_string))
            .unwrap_or_default(),
    );
    let wears = Wears {
        house_names: checked.house_names,
        design: design.is_some(),
        motion,
    };
    // With screens, the style is that of all of them.
    let programs: Vec<&Program> = match checked.look.as_slice() {
        [] => vec![&checked.program],
        all => all.iter().map(|(_, program)| program).collect(),
    };
    let style = style_of(&programs, checked.kind, &checked.parts, wears);
    let doc_of = |body: &str| {
        format!(
            "<!doctype html><html lang=\"{lang}\"><head><title>{}</title><style>{style}</style></head><body>{body}{own}{print}</body></html>",
            t::esc(&title),
        )
    };
    let doc = doc_of(&body);
    let mem = Mem {
        html: doc.into_bytes(),
        others: files,
    };
    let times = if whole { WHOLE_TIMES } else { 1 };
    let opts = CleanOptions {
        limits: Limits {
            elements: MAX_DRAWN_ELEMENTS * times,
            html_bytes: Limits::default().html_bytes * times,
            css_bytes: css_room(design.is_some()),
            ..Limits::default()
        },
        drawn: true,
        whole,
        ..CleanOptions::default()
    };
    let list: Vec<_> = match clean(ENTRY, &mem, &opts) {
        Ok(mut page) => {
            if !checked.look.is_empty() {
                let mem = Mem {
                    html: doc_of(&specimen(&look, files, design.is_some())).into_bytes(),
                    others: files,
                };
                if one_look(&mut page, &look, &mem, design.is_some()).is_err() {
                    r.left_empty.push(Issue::new(
                        Severity::Warning,
                        Code::TooMany,
                        "/",
                        0,
                        0,
                        "the screens can't share one look",
                        "",
                    ));
                }
            }
            return Ok((page, r.crowded, r.left_empty));
        }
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
        let mut body = joined(&kids);
        let shell = self.menu_of_screens.take();
        let has_shell = shell.is_some();
        if let Some(menu) = shell {
            let screen = fill(t::SCREEN_BODY, &[("body", h(&body))]);
            body = fill(
                t::NAV,
                &[
                    ("label", t::t(self.loc.menu())),
                    ("cls", t::t(&menu.cls)),
                    ("items", h(&menu.items)),
                    ("rest", h(&menu.rest)),
                    ("screens", h(&screen)),
                ],
            );
        }
        let head = self.titled(t::PAGE_TITLE, &title, &a, sc);
        let cls = self.page_classes(e, call, sc);
        let boxes = std::mem::take(&mut self.boxes);
        let icons = self.icon_shapes();
        // A menu is the only child, and it stands beside the title in a wide app.
        let has_menu = has_shell || kids.iter().any(|k| k.name == "Nav");
        let html = fill(
            if has_menu { t::PAGE_NAV } else { t::PAGE },
            &[
                ("cls", t::t(&cls)),
                ("title", h(&head)),
                ("sub", h(&sub)),
                ("updated", h(&updated)),
                ("body", h(&body)),
                ("boxes", h(&boxes)),
                ("icons", h(&icons)),
            ],
        );
        (title, html)
    }

    /// The rendered children of a list, those whose `when:` is false left out.
    fn kids(&mut self, list: &'a Expr, sc: Scope<'a>) -> Vec<Kid<'a>> {
        self.kids_of(list, sc, false)
    }

    /// `in_row`: mark the parts of a `Row` that keep their own width (AL-R244).
    fn kids_of(&mut self, list: &'a Expr, sc: Scope<'a>, in_row: bool) -> Vec<Kid<'a>> {
        let list = self.deref(list);
        let ExprKind::List(items) = &list.kind else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // What the children share the box with: the columns of a `Grid`, or the parts of a `Row`
        // that do not keep their own width.
        let cols = std::mem::take(&mut self.cols);
        let outer = self.share;
        let of = if in_row {
            items.iter().filter(|it| !self.is_fixed(it, sc)).count() as i64
        } else {
            cols
        };
        for it in items {
            let it = self.deref(it);
            let ExprKind::Comp(call) = &it.kind else {
                continue;
            };
            let span = self.span(call);
            if of > 1 {
                self.share = outer * span.unwrap_or(1).min(of) as f64 / of as f64;
            }
            let mut extra = span.map_or_else(String::new, |k| format!(" vam-b-span-{k}"));
            if in_row && self.is_fixed(it, sc) {
                extra.push_str(" vam-b-fix");
            }
            let html = self.node(it, sc, &extra);
            if !html.is_empty() {
                out.push(Kid {
                    html,
                    name: call.name.as_str(),
                    span: span.unwrap_or(1),
                });
            }
        }
        self.share = outer;
        out
    }

    fn span(&mut self, call: &'a Call) -> Option<i64> {
        let n = call.named.iter().find(|n| n.name == "span")?;
        Some(self.int(Some(&n.value), 1, 1, 4))
    }

    /// Whether a part of a `Row` keeps its own width: a button, also one that opens something, a
    /// link, a badge, an icon, an avatar, or a `Row` that shows only these.
    fn is_fixed(&mut self, e: &'a Expr, sc: Scope<'a>) -> bool {
        let e = self.deref(e);
        let ExprKind::Comp(call) = &e.kind else {
            return false;
        };
        match call.name.as_str() {
            "Button" | "Go" | "Back" | "Ask" | "Link" | "Badge" | "Icon" | "Avatar" | "Dialog"
            | "Menu" => true,
            "Row" => {
                let Some(list) = call.pos.first().or_else(|| {
                    let named = call.named.iter().find(|n| n.name == "children");
                    named.map(|n| &n.value)
                }) else {
                    return false;
                };
                let list = self.deref(list);
                let ExprKind::List(items) = &list.kind else {
                    return false;
                };
                let shown: Vec<&'a Expr> = items.iter().filter(|it| self.shows(it, sc)).collect();
                !shown.is_empty() && shown.into_iter().all(|it| self.is_fixed(it, sc))
            }
            _ => false,
        }
    }

    /// Whether the `when:` of a component lets it show.
    fn shows(&mut self, e: &'a Expr, sc: Scope<'a>) -> bool {
        let e = self.deref(e);
        let ExprKind::Comp(call) = &e.kind else {
            return false;
        };
        match call.named.iter().find(|n| n.name == "when") {
            Some(w) => self.cond(&w.value, sc),
            None => true,
        }
    }

    /// One component as markup; empty when its `when:` is false.
    fn node(&mut self, e: &'a Expr, sc: Scope<'a>, extra: &str) -> String {
        let e = self.deref(e);
        let ExprKind::Comp(call) = &e.kind else {
            return String::new();
        };
        let Some(spec) = self.cat.component(&call.name) else {
            let extra = format!("{extra}{}", self.classes(e, call, sc));
            return self.part(call, e, sc, &extra);
        };
        let a = Args {
            call,
            pos: &spec.positional,
        };
        if !self.shows(e, sc) {
            return String::new();
        }
        if self.depth >= MAX_DEPTH {
            return String::new();
        }
        let extra = format!("{extra}{}", self.classes(e, call, sc));
        self.depth += 1;
        let out = self.component(spec, &a, e, sc, &extra);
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
                let body = joined(&kids);
                let collapsed = self.flag(a.get("collapsed"), false, sc);
                // A title that folds has no actions beside it: `check` refuses them.
                let (tpl, title) = if collapsed {
                    (t::SECTION_COLLAPSED, t::esc(&title))
                } else {
                    let title = self.titled(t::SECTION_TITLE, &title, a, sc);
                    (t::SECTION, title)
                };
                fill(
                    tpl,
                    &[
                        ("cls", t::t(&cls)),
                        ("title", h(&title)),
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
                    .map(|c| self.kids_of(c, sc, true))
                    .unwrap_or_default();
                let mut c = format!("{cls} vam-b-gap-{gap} vam-b-al-{al}");
                if self.is_fixed(e, sc) {
                    c.push_str(" vam-b-inline");
                }
                if kids.iter().any(|k| matches!(k.name, "Icon" | "Avatar")) {
                    c.push_str(" vam-b-beside");
                }
                let body = joined(&kids);
                fill(t::ROW, &[("cls", t::t(&c)), ("body", h(&body))])
            }
            "Column" => {
                let gap = self.token(a.get("gap"), &["small", "medium", "large"], "medium");
                let kids = a
                    .get("children")
                    .map(|c| self.kids(c, sc))
                    .unwrap_or_default();
                let body = joined(&kids);
                let c = format!("{cls} vam-b-gap-{gap}");
                fill(t::COLUMN, &[("cls", t::t(&c)), ("body", h(&body))])
            }
            "Grid" => {
                let gap = self.token(a.get("gap"), &["small", "medium", "large"], "medium");
                let cols = self.int(a.get("cols"), 2, 1, 4);
                self.cols = cols;
                let kids = a
                    .get("children")
                    .map(|c| self.kids(c, sc))
                    .unwrap_or_default();
                let mut c = format!("{cls} vam-b-gap-{gap} vam-b-cols-{cols}");
                if !kids.is_empty() && kids.iter().all(|k| k.name == "Stat") {
                    c.push_str(" vam-b-allstat");
                }
                if kids.iter().any(|k| k.span >= 2 && k.name != "Stat") {
                    c.push_str(" vam-b-wide");
                }
                let body = joined(&kids);
                fill(t::GRID, &[("cls", t::t(&c)), ("body", h(&body))])
            }
            "Tabs" => self.tabs(a, sc, &cls),
            "Nav" if self.screens.is_some() => self.moves_menu(a, sc, &cls),
            "Nav" => self.nav(a, sc, &cls),
            "Go" => self.go(a, sc, &cls),
            "Back" => self.back(&cls),
            "Pages" => self.pages(a, &cls),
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
                let trend = self.trend(a, sc);
                fill(
                    t::STAT,
                    &[
                        ("cls", t::t(&cls)),
                        ("tone", t::t(&tone)),
                        ("label", t::t(&label)),
                        ("value", t::t(&value)),
                        ("delta", h(&delta)),
                        ("hint", h(&hint)),
                        ("trend", h(&trend)),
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
            "Ask" => self.ask(a, sc, &cls),
            "Html" => self.html(a, e, &cls),
            "Card" => self.card(a, sc, &cls),
            "Icon" => self.icon_piece(a, sc, &cls),
            "Avatar" => self.avatar(a, sc, &cls),
            "Banner" => self.banner(a, sc, &cls),
            "Dialog" => self.dialog(a, sc, &cls),
            "Menu" => self.menu(a, sc, &cls),
            "Filter" => self.filter(a, sc, &cls),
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
            let count = self.count(&ta, sc);
            let kids = ta
                .get("children")
                .map(|c| self.kids(c, sc))
                .unwrap_or_default();
            let body = joined(&kids);
            let cls = self.classes(it, call, sc);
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
                &[
                    ("n", t::t(&n)),
                    ("id", t::t(&tid)),
                    ("label", t::t(&label)),
                    ("count", h(&count)),
                ],
            ));
            panels.push_str(&fill(
                t::TAB_PANEL,
                &[("n", t::t(&n)), ("cls", t::t(&cls)), ("body", h(&body))],
            ));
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

    /// The rows a list of `total` shows: its own `limit`, or less when the page is too big. In a
    /// `Filter` it is as high as it can be, because a choice finds only rows of the page (AL-R333).
    fn row_limit(&mut self, a: &Args<'a>, total: usize) -> usize {
        let usual = if self.filter.is_some() { MAX_ROWS } else { 50 };
        let own = self.int(a.get("limit"), usual as i64, 1, MAX_ROWS as i64) as usize;
        let limit = own.min(self.row_limit);
        self.longest = self.longest.max(limit.min(total));
        limit
    }

    /// The box of a `Table` or `List` without rows. Only the `first` one that is drawn has a
    /// drawing, because an empty side list must stay small (AL-R243).
    fn empty(
        &mut self,
        a: &Args<'a>,
        sc: Scope<'a>,
        block: &str,
        cls: &str,
        first: bool,
    ) -> String {
        let text = self
            .opt_text(a.get("empty"), sc)
            .unwrap_or_else(|| "Nothing yet".to_string());
        let drawing = if first { t::EMPTY_DRAWING } else { "" };
        let empty = fill(
            t::EMPTY,
            &[
                ("block", t::t(block)),
                ("drawing", h(drawing)),
                ("text", t::t(&text)),
            ],
        );
        let of = if block == "Table" {
            "tablewrap"
        } else {
            "listwrap"
        };
        fill(
            t::EMPTY_BOX,
            &[("box", t::t(of)), ("cls", t::t(cls)), ("empty", h(&empty))],
        )
    }

    /// Whether the question behind `rows` has more rows than the data holds: only a path
    /// `data.<question>` has a question (FA-R48).
    fn question_cut(&mut self, rows: Option<&'a Expr>) -> bool {
        if !self.made_of_files {
            return false;
        }
        let Some(rows) = rows else {
            return false;
        };
        let ExprKind::Path {
            root: PathRoot::Data,
            parts,
        } = &self.deref(rows).kind
        else {
            return false;
        };
        let [question] = parts.as_slice() else {
            return false;
        };
        let more = self.data.get(crate::small_app::MORE);
        more.and_then(Value::as_array)
            .is_some_and(|names| names.iter().any(|n| n.as_str() == Some(question)))
    }

    /// The last line of a list whose rows are cut. When the question itself was cut, nobody knows
    /// how many rows are left.
    fn more(&self, total: usize, limit: usize, question_cut: bool) -> String {
        let text = if question_cut {
            self.loc.more_rows().to_string()
        } else if total <= limit {
            return String::new();
        } else if self.filter.is_some() {
            self.loc.more_unfiltered(total - limit)
        } else {
            self.loc.more(total - limit)
        };
        fill(t::MORE, &[("text", t::t(&text))])
    }

    fn table(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let first = !std::mem::replace(&mut self.listed, true);
        let rows = self.rows(a.get("rows"), sc).filter(|r| !r.is_empty());
        let Some(rows) = rows else {
            return self.empty(a, sc, "Table", cls, first);
        };
        let limit = self.row_limit(a, rows.len());
        let picked = self.picked_by(rows);
        let detail = a.get("detail");
        // Columns: (label, value expr, align, the `Col` itself).
        let mut cols: Vec<Column<'a>> = Vec::new();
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
                    cols.push((label, ca.get("value"), align, (it, call)));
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
            .map(|(l, _, al, _)| fill(t::TH, &[("align", t::t(al)), ("label", t::t(l))]))
            .collect();
        if !actions.is_empty() {
            head.push_str(t::TH_ACTIONS);
        }
        let mut body = String::new();
        for row in rows.iter().take(limit) {
            let rs = Scope { item: Some(row) };
            let mut cells = String::new();
            for (i, (label, v, al, (col, call))) in cols.iter().enumerate() {
                let mut inner = match v {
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
                if let Some(detail) = detail.filter(|_| i == 0) {
                    inner = self.opener(detail, rs, &inner);
                }
                let cls = self.column_classes(col, call, label, rs);
                cells.push_str(&fill(
                    t::TD,
                    &[
                        ("align", t::t(al)),
                        ("cls", t::t(&cls)),
                        ("body", h(&inner)),
                    ],
                ));
            }
            if !actions.is_empty() {
                let mut btns = String::new();
                for b in &actions {
                    btns.push_str(&self.node(b, rs, ""));
                }
                cells.push_str(&fill(t::TD_ACTIONS, &[("body", h(&btns))]));
            }
            let is = row_is(picked.as_deref(), row);
            body.push_str(&fill(t::TR, &[("is", h(&is)), ("cells", h(&cells))]));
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
        let cut = self.question_cut(a.get("rows"));
        let more = self.more(rows.len(), limit, cut);
        fill(
            t::TABLE,
            &[
                ("cls", t::t(cls)),
                ("search", h(&search)),
                ("id", t::t(&id)),
                ("sort", h(sort)),
                ("head", h(&head)),
                ("rows", h(&body)),
                ("none", h(&self.none(picked.is_some()))),
                ("more", h(&more)),
            ],
        )
    }

    fn list(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let first = !std::mem::replace(&mut self.listed, true);
        let rows = self.rows(a.get("rows"), sc).filter(|r| !r.is_empty());
        let Some(rows) = rows else {
            return self.empty(a, sc, "List", cls, first);
        };
        let limit = self.row_limit(a, rows.len());
        let picked = self.picked_by(rows);
        let detail = a.get("detail");
        let Some(tpl) = a.get("template") else {
            return String::new();
        };
        let mut items = String::new();
        for row in rows.iter().take(limit) {
            let rs = Scope { item: Some(row) };
            let body = self.node(tpl, rs, "");
            if !body.is_empty() {
                let opener = detail.map(|detail| self.opener(detail, rs, ""));
                items.push_str(&fill(
                    t::LIST_ITEM,
                    &[
                        ("is", h(&row_is(picked.as_deref(), row))),
                        ("body", h(&body)),
                        ("opener", h(&opener.unwrap_or_default())),
                    ],
                ));
            }
        }
        let cut = self.question_cut(a.get("rows"));
        let more = self.more(rows.len(), limit, cut);
        let cols = match self.int(a.get("cols"), 1, 1, 4) {
            1 => String::new(),
            n => format!(" vam-b-lgrid vam-b-cols-{n}"),
        };
        fill(
            t::LIST,
            &[
                ("cls", t::t(cls)),
                ("cols", t::t(&cols)),
                ("items", h(&items)),
                ("none", h(&self.none(picked.is_some()))),
                ("more", h(&more)),
            ],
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
            let mut labels: Vec<String> = shown.iter().map(|r| cell(r, &lf)).collect();
            // What a screen reader gets is the data as it is written (FA-R302).
            let aria = labels.join(", ");
            if let Some(dates) = format::chart_dates(&labels) {
                labels = (0..labels.len()).map(|i| dates.full(loc, i)).collect();
            }
            let values: Vec<f64> = shown.iter().map(|r| num(r, &vf).unwrap_or(0.0)).collect();
            let donut = self.flag(a.get("donut"), false, sc);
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
                share: self.share,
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

    /// What the form of an approvers-only button carries, so that an app window can grey it
    /// (TA-R175). The same for every reader.
    fn approvers_mark(&self, action: &str) -> &'static str {
        if self.approver_actions.iter().any(|a| a == action) {
            " data-vam-approvers=\"true\""
        } else {
            ""
        }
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

    /// The words of the question before an `:ask` action: the program's, or VAM's (FA-R320).
    fn sure(&mut self, confirm: Option<&'a Expr>, sc: Scope<'a>) -> String {
        let words = confirm.map_or(Value::Null, |e| self.val(e, sc));
        // Null, a list and a group all read as the dash.
        let words = format::plain(&words);
        if words == DASH || ask::blank(&words) {
            self.loc.are_you_sure().to_string()
        } else {
            words
        }
    }

    /// The button that sends, or the one that asks first. A `quiet` one is sent as `neutral` or
    /// `danger`, which the locked company colour leaves alone (AL-R241); its question is not quiet.
    /// With it comes the end of the `data-vam-` attribute that names the action on the form:
    /// `action`, or `asks` for a form with a question (FA-R320).
    fn submit(
        &mut self,
        a: &Args<'a>,
        action: &str,
        label: &str,
        sc: Scope<'a>,
    ) -> (String, &'static str) {
        let sure = self.token(a.get("tone"), &["accent", "neutral", "danger"], "accent");
        let quiet = self.in_menu || self.flag(a.get("quiet"), false, sc);
        let (tone, cls) = match sure.as_str() {
            "danger" if quiet => ("danger", " vam-b-quiet"),
            _ if quiet => ("neutral", " vam-b-quiet"),
            own => (own, ""),
        };
        let icon = self.icon(a, sc);
        let question = if self.asked_first.iter().any(|name| name == action) {
            Some(self.sure(a.get("confirm"), sc))
        } else {
            self.opt_text(a.get("confirm"), sc)
        };
        match question {
            Some(msg) => {
                let id = format!("vam-c{}", self.next_id());
                let yes = if ask::blank(label) {
                    self.loc.yes_or_no(true)
                } else {
                    label
                };
                let button = fill(
                    t::CONFIRM,
                    &[
                        ("cls", t::t(cls)),
                        ("tone", t::t(tone)),
                        ("sure", t::t(&sure)),
                        ("id", t::t(&id)),
                        ("icon", h(&icon)),
                        ("label", t::t(label)),
                        ("message", t::t(&msg)),
                        ("cancel", t::t(self.loc.cancel())),
                        ("yes", t::t(yes)),
                    ],
                );
                (button, "asks")
            }
            None => {
                let button = fill(
                    t::SUBMIT,
                    &[
                        ("cls", t::t(cls)),
                        ("tone", t::t(tone)),
                        ("icon", h(&icon)),
                        ("label", t::t(label)),
                    ],
                );
                (button, "action")
            }
        }
    }

    fn button(&mut self, a: &Args<'a>, e: &'a Expr, sc: Scope<'a>, cls: &str) -> String {
        let Some(action) = self.action_name(a, e) else {
            return String::new();
        };
        let label = a.get("label").map(|x| self.text(x, sc)).unwrap_or_default();
        let hidden = self.hidden_values(a, sc);
        let (submit, by) = self.submit(a, &action, &label, sc);
        fill(
            t::BUTTON_FORM,
            &[
                ("cls", t::t(cls)),
                ("by", t::t(by)),
                ("action", t::t(&action)),
                ("approvers", h(self.approvers_mark(&action))),
                ("hidden", h(&hidden)),
                ("submit", h(&submit)),
            ],
        )
    }

    /// A button that opens a new chat with `text` in the box (TD-R50). It is switched off when the
    /// filled in words may not be used (TD-R51).
    fn ask(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let label = self.opt_text(a.get("label"), sc).unwrap_or_default();
        let text = self.opt_text(a.get("text"), sc).unwrap_or_default();
        let name = self.opt_text(a.get("name"), sc);
        let bad_name = |n: &String| ask::fault(n, ask::MAX_NAME).is_some();
        let words =
            if ask::fault(&text, ask::MAX_TEXT).is_some() || name.as_ref().is_some_and(bad_name) {
                " disabled".to_string()
            } else {
                let name = name.map(|n| format!(" data-vam-ask-name=\"{}\"", t::esc(&n)));
                let text = t::esc(&text);
                format!(" data-vam-ask=\"{text}\"{}", name.unwrap_or_default())
            };
        let tone = self.token(a.get("tone"), &["accent", "neutral", "danger"], "accent");
        let (tone, quiet) = match tone.as_str() {
            "danger" if self.in_menu => ("danger", " vam-b-quiet"),
            _ if self.in_menu => ("neutral", " vam-b-quiet"),
            own => (own, ""),
        };
        fill(
            t::ASK,
            &[
                ("cls", t::t(cls)),
                ("quiet", t::t(quiet)),
                ("tone", t::t(tone)),
                ("ask", h(&words)),
                ("label", t::t(&label)),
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
        let (submit, by) = self.submit(a, &action, &label, sc);
        // A move's form changes nothing (FA-R246).
        let cls = if self.screens.is_some() && action.starts_with("go_") {
            format!("{cls} vam-b-go")
        } else {
            cls.to_string()
        };
        fill(
            t::FORM,
            &[
                ("cls", t::t(&cls)),
                ("by", t::t(by)),
                ("action", t::t(&action)),
                ("approvers", h(self.approvers_mark(&action))),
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
        let cls = self.classes(e, call, sc);
        let base = [
            ("name", t::t(&name)),
            ("label", t::t(&label)),
            ("cls", t::t(&cls)),
        ];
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
                            base[2].clone_slot(),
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
                            base[2].clone_slot(),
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
                        base[2].clone_slot(),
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
                        base[2].clone_slot(),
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
                        base[2].clone_slot(),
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
                let pairs: Vec<(String, String)> = self
                    .options(&a, sc)
                    .iter()
                    .map(|(value, label)| (format::plain(value), format::plain(label)))
                    .collect();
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
                        base[2].clone_slot(),
                        ("attrs", h(&attrs)),
                        ("options", h(&opts)),
                    ],
                )
            }
            _ => String::new(),
        }
    }

    /// The `options` of a piece, each with its label.
    fn options(&mut self, a: &Args<'a>, sc: Scope<'a>) -> Vec<(Value, Value)> {
        let Some(options) = a.get("options") else {
            return Vec::new();
        };
        let options = self.deref(options);
        let both = |v: &Value| (v.clone(), v.clone());
        match &options.kind {
            ExprKind::List(items) => items
                .iter()
                .map(|it| both(&Value::String(self.text(it, sc))))
                .collect(),
            ExprKind::Path { root, parts } => match self.path_val(*root, parts, sc) {
                Some(Value::Array(list)) => list
                    .iter()
                    .map(|v| match v {
                        Value::Object(m) => {
                            let value = m.get("value").cloned().unwrap_or_else(|| "".into());
                            let label = m.get("label").unwrap_or(&value).clone();
                            (value, label)
                        }
                        other => both(other),
                    })
                    .collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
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
        let shared = self.shared_html.iter().position(|h| *h == src);
        let number = shared.map_or_else(
            || {
                self.html_n += 1;
                self.html_n
            },
            |at| at as u32 + 1,
        );
        let wrap = html_box(number);
        let block = match place_html(&src, self.files, self.designed) {
            Ok(block) => block,
            Err(why) => {
                self.issues.push(issue(
                    Code::HtmlInvalid,
                    &format!("/{}/html", self.cur),
                    e,
                    why,
                    "fix the Html block",
                ));
                return String::new();
            }
        };
        let css = block.css(&wrap);
        let mut body = block.body;
        if !css.is_empty() {
            body = format!("{body}<style>{css}</style>");
        }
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

// ---- One look for every screen (full-apps FA-R267)

/// The class of the box of the `Html` piece with this number.
fn html_box(number: u32) -> String {
    format!("vam-b-html-{number}")
}

/// A body with all that the screens bring besides the style of the host and the app's design.
fn specimen(look: &Look, files: &dyn FileSource, designed: bool) -> String {
    let mut body = String::from("<p>x</p>");
    for (at, src) in look.html.iter().enumerate() {
        // A piece that is refused fails the drawing of its own screen.
        if let Ok(block) = place_html(src, files, designed) {
            let css = block.css(&html_box(at as u32 + 1));
            body.push_str(&block.body);
            if !css.is_empty() {
                body.push_str(&format!("<style>{css}</style>"));
            }
        }
    }
    for src in look.images.iter().filter(|src| safe_asset(src)) {
        body.push_str(&format!("<img src=\"{}\" alt=\"\">", t::esc(src)));
    }
    body
}

/// What the cleaner holds against the look of all screens of `checked`, if anything
/// (full-apps FA-R267): over an asset, font or CSS limit, each screen keeps its own.
pub(super) fn look_refused(checked: &Checked, files: &dyn FileSource) -> Option<String> {
    let look = Look::of(&checked.look, &checked.parts);
    let programs: Vec<&Program> = checked.look.iter().map(|(_, program)| program).collect();
    let design = checked.design.as_ref();
    // All motion, which is the most CSS that a company's choice can give.
    let wears = Wears {
        house_names: checked.house_names,
        design: design.is_some(),
        motion: Motion::Full,
    };
    let style = style_of(&programs, checked.kind, &checked.parts, wears);
    let body = specimen(&look, files, design.is_some());
    let own = design.map_or_else(String::new, |d| {
        format!(
            "<style>{}</style><style>{}</style>",
            d.css(wears.motion),
            d.print_css()
        )
    });
    let mem = Mem {
        html: format!("<!doctype html><html lang=\"en\"><head><title>x</title><style>{style}</style></head><body>{body}{own}</body></html>").into_bytes(),
        others: files,
    };
    let said: Vec<String> = clean(ENTRY, &mem, &look_options(design.is_some()))
        .err()?
        .into_iter()
        .filter(|i| !i.kind.is_warning())
        .map(|i| format!("{}: {}", i.kind, i.message))
        .collect();
    (!said.is_empty()).then(|| said.join("; "))
}

/// A design has its own room for CSS beside VAM's (FA-R343).
fn css_room(designed: bool) -> usize {
    match designed {
        true => MAX_DESIGNED_CSS_BYTES,
        false => Limits::default().css_bytes,
    }
}

fn look_options(designed: bool) -> CleanOptions {
    CleanOptions {
        limits: Limits {
            elements: MAX_DRAWN_ELEMENTS * WHOLE_TIMES,
            css_bytes: css_room(designed),
            ..Limits::default()
        },
        drawn: true,
        ..CleanOptions::default()
    }
}

/// Gives `page` the look of the specimen in `mem`. An error, and the page keeps its own, when the
/// cleaner refuses all screens together.
fn one_look(
    page: &mut CleanPage,
    look: &Look,
    mem: &Mem,
    designed: bool,
) -> Result<(), Vec<PageIssue>> {
    let all = clean(ENTRY, mem, &look_options(designed))?;
    page.css = all.css;
    page.assets = all.assets;
    page.fonts = all.fonts;
    page.actions = look.actions.iter().cloned().collect();
    Ok(())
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
            // A stray closing brace ends no rule: drop it.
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
