//! The checker: components, props, scopes, data paths against the schema, actions against
//! `page.json`, and the caps of grammar.md section 12. Errors are all collected (the parser
//! alone stops at the first).

use super::catalog::{Catalog, Component, Placement, PropSpec, PropType};
use super::html::check_html;
use super::issue::{Code, Issue, Severity};
use super::lex::MAX_STRING_CHARS;
use super::model::{Call, Expr, ExprKind, PathRoot, Stmt};
use super::parse::{parse_inner, valid_name};
use super::schema::{nearest, num_type, stype};
use super::{ask, Kind};
use crate::app_files::design::is_class_arg;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use vam_page::{FileSource, ReadError};

/// The check of an app with screens (full-apps FA-R243 to FA-R248).
#[path = "screens.rs"]
pub(super) mod screens;

#[path = "part_use.rs"]
mod part_use;

#[path = "class_use.rs"]
mod class_use;

pub(crate) const MAX_COLS: usize = 12;
pub(crate) const MAX_ROW_ACTIONS: usize = 3;
pub(crate) const MAX_ACTIONS: usize = 3;
pub(crate) const MAX_FIELDS: usize = 32;
pub(crate) const MAX_TABS: usize = 8;
/// The screens of a menu (AL-R210).
pub(crate) const MAX_SCREENS: usize = 8;
pub(crate) const MAX_SERIES: usize = 6;
/// The items of a `Menu` (AL-R311).
pub(crate) const MAX_MENU_ITEMS: usize = 8;
/// The choices of a `Filter`, without "All" (AL-R330).
pub const MAX_CHOICES: usize = 8;
/// What stands beside a title: a `Dialog` and a `Menu` too (AL-R246).
const BESIDE_A_TITLE: &[&str] = &["Button", "Link", "Ask", "Dialog", "Menu"];
const IN_A_ROW_OF_BUTTONS: &[&str] = &["Button", "Ask", "Menu"];

/// The caps of grammar.md section 12 that depend on the page kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub bytes: usize,
    pub statements: usize,
    pub nodes: usize,
    pub depth: usize,
    pub children: usize,
    pub html_bytes: usize,
    pub actions: usize,
}

impl Limits {
    pub fn of(kind: Kind) -> Limits {
        match kind {
            Kind::App => Limits {
                bytes: super::parse::MAX_APP_SOURCE_BYTES,
                statements: 400,
                nodes: 2000,
                depth: 16,
                children: 60,
                html_bytes: 32 * 1024,
                actions: 32,
            },
            Kind::Card => Limits {
                bytes: 16 * 1024,
                statements: 80,
                nodes: 400,
                depth: 16,
                children: 40,
                html_bytes: 8 * 1024,
                actions: 8,
            },
        }
    }
}

#[derive(Clone, Default)]
struct Ctx {
    /// The row schema inside a Table, List or chart ({} when unknown).
    item: Option<Rc<Value>>,
    parent: String,
    /// The parent of `parent`.
    grand: String,
    in_form: bool,
    /// The box this is in, at any depth: `Dialog` or `Detail`.
    in_box: Option<&'static str>,
    in_filter: bool,
}

impl Ctx {
    fn parent(&self, p: &str) -> Ctx {
        Ctx {
            grand: self.parent.clone(),
            parent: p.to_string(),
            ..self.clone()
        }
    }
}

pub(crate) struct Checker<'a> {
    stmts: &'a [Stmt],
    by_name: HashMap<&'a str, &'a Stmt>,
    cat: &'static Catalog,
    kind: Kind,
    pub(crate) lim: Limits,
    manifest: Option<&'a Value>,
    schema: Option<Value>,
    files: Option<&'a dyn FileSource>,
    /// See [`super::CheckOptions::stored`].
    pub(crate) stored: bool,
    /// The app has a design, which its `Html` blocks are read for.
    pub(crate) designed: bool,
    pub(crate) issues: Vec<Issue>,
    seen: HashSet<String>,
    pub(crate) used_actions: Vec<String>,
    /// Actions a Form or Button asks about: it has a `confirm`, or the tone "danger".
    pub(crate) asking_actions: Vec<String>,
    /// The actions whose button or form has a `confirm`.
    pub(crate) confirming_actions: Vec<String>,
    reached: HashSet<String>,
    nodes: usize,
    depth: usize,
    stack: Vec<String>,
    html_bytes: usize,
    html_cache: HashMap<(u32, u32), Vec<super::html::HtmlProblem>>,
    /// The row schema of each `Table` and `List` of the `Filter` being checked.
    filtered: Option<Vec<Rc<Value>>>,
    aborted: bool,
    /// Set while a screen of an app with screens is checked with its frame.
    screens: Option<screens::Screens<'a>>,
    /// The HTML parts of the app.
    pub(crate) parts: Option<&'a super::parts::Parts>,
    /// The app is made of files, so a piece takes `class:` (full-apps FA-R330).
    pub(crate) classes: bool,
}

fn relocate(e: &mut Expr, line: u32, col: u32) {
    e.line = line;
    e.col = col;
    match &mut e.kind {
        ExprKind::Fn(c) | ExprKind::Comp(c) => {
            for a in &mut c.pos {
                relocate(a, line, col);
            }
            for n in &mut c.named {
                relocate(&mut n.value, line, col);
            }
        }
        ExprKind::List(v) => v.iter_mut().for_each(|x| relocate(x, line, col)),
        ExprKind::Map(m) => m.iter_mut().for_each(|x| relocate(&mut x.value, line, col)),
        ExprKind::Op { a, b, .. } => {
            relocate(a, line, col);
            relocate(b, line, col);
        }
        ExprKind::Not(a) => relocate(a, line, col),
        _ => {}
    }
}

/// `javascript:x`, `data:...`, `https://...`: anything that starts like a URL scheme.
fn has_scheme(v: &str) -> bool {
    match v.split_once(':') {
        Some((head, _)) => {
            !head.is_empty()
                && head.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && head
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        }
        None => false,
    }
}

/// Whether an object of the schema may have fields that it does not name (`x-open`).
fn is_open(node: &Value) -> bool {
    node.get("x-open") == Some(&Value::Bool(true))
}

/// An input of type `list`: rows, which only an agent can send (UA-R8).
fn is_list(field: &Value) -> bool {
    field.get("type").and_then(Value::as_str) == Some("list")
}

fn is_str(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Str(s) => Some(s),
        _ => None,
    }
}

fn ptxt(root: PathRoot, parts: &[String]) -> String {
    let mut v = vec![root.as_str().to_string()];
    v.extend(parts.iter().cloned());
    v.join(".")
}

impl<'a> Checker<'a> {
    pub(crate) fn new(
        stmts: &'a [Stmt],
        cat: &'static Catalog,
        kind: Kind,
        manifest: Option<&'a Value>,
        schema: Option<Value>,
        files: Option<&'a dyn FileSource>,
    ) -> Self {
        Checker {
            stmts,
            by_name: HashMap::new(),
            cat,
            kind,
            lim: Limits::of(kind),
            manifest,
            schema,
            files,
            stored: false,
            designed: false,
            issues: Vec::new(),
            seen: HashSet::new(),
            used_actions: Vec::new(),
            asking_actions: Vec::new(),
            confirming_actions: Vec::new(),
            reached: HashSet::new(),
            nodes: 0,
            depth: 0,
            stack: Vec::new(),
            html_bytes: 0,
            html_cache: HashMap::new(),
            filtered: None,
            aborted: false,
            screens: None,
            parts: None,
            classes: false,
        }
    }

    fn add(
        &mut self,
        sev: Severity,
        code: Code,
        path: &str,
        at: (u32, u32),
        msg: String,
        fix: String,
    ) {
        let key = format!("{sev:?}|{code:?}|{path}|{}|{}|{msg}", at.0, at.1);
        if self.seen.insert(key) {
            self.issues
                .push(Issue::new(sev, code, path, at.0, at.1, msg, fix));
        }
    }

    fn err(
        &mut self,
        code: Code,
        path: &str,
        at: (u32, u32),
        msg: impl Into<String>,
        fix: impl Into<String>,
    ) {
        self.add(Severity::Error, code, path, at, msg.into(), fix.into());
    }

    fn warn(
        &mut self,
        code: Code,
        path: &str,
        at: (u32, u32),
        msg: impl Into<String>,
        fix: impl Into<String>,
    ) {
        self.add(Severity::Warning, code, path, at, msg.into(), fix.into());
    }

    fn wrong(&mut self, e: &Expr, path: &str, want: &str, fix: &str) {
        let found = self.type_name(e);
        self.err(
            Code::WrongType,
            path,
            (e.line, e.col),
            format!("expected {want}, found {found}"),
            fix,
        );
    }

    fn type_name(&self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Str(_) | ExprKind::Raw(_) => "a string".into(),
            ExprKind::Num { .. } => "a number".into(),
            ExprKind::Bool(_) => "true/false".into(),
            ExprKind::Null => "null".into(),
            ExprKind::List(_) => "a list".into(),
            ExprKind::Map(_) => "a map".into(),
            ExprKind::Comp(c) => format!("a {} component", c.name),
            ExprKind::Fn(c) => format!("{}(...)", c.name),
            ExprKind::Path { .. } => "a data path".into(),
            ExprKind::Ref(_) => "a reference".into(),
            _ => "an expression".into(),
        }
    }

    // ---- top level

    pub(crate) fn run(&mut self) {
        if self.stmts.len() > self.lim.statements {
            self.err(
                Code::TooMany,
                "/",
                (0, 0),
                format!(
                    "{} statements; the {} limit is {}",
                    self.stmts.len(),
                    self.kind.as_str(),
                    self.lim.statements
                ),
                "split the page or simplify it",
            );
        }
        for s in self.stmts {
            if let Some(first) = self.by_name.get(s.name.as_str()) {
                let first_line = first.line;
                self.err(
                    Code::DuplicateName,
                    &format!("/{}", s.name),
                    (s.line, s.col),
                    format!("'{}' is defined twice (first on line {first_line})", s.name),
                    "give each statement its own name",
                );
            } else {
                self.by_name.insert(s.name.as_str(), s);
            }
            if matches!(s.expr.kind, ExprKind::Null) {
                self.err(
                    Code::Syntax,
                    &format!("/{}", s.name),
                    (s.line, s.col),
                    "name = null only deletes in an edit patch",
                    "remove the line",
                );
            }
        }
        match self.by_name.get("root").copied() {
            None => self.err(
                Code::NoRoot,
                "/",
                (0, 0),
                "no statement named root",
                "add root = Page(\"Title\", [...])",
            ),
            Some(root) => {
                let is_page = matches!(&root.expr.kind, ExprKind::Comp(c) if c.name == "Page");
                if !is_page {
                    self.err(
                        Code::RootNotPage,
                        "/root",
                        (root.line, root.col),
                        "root must be a Page(...) call",
                        "write root = Page(\"Title\", [...])",
                    );
                }
                self.stack.push("root".into());
                self.reached.insert("root".into());
                self.children_item(
                    &root.expr,
                    "/root",
                    &Ctx {
                        parent: "(root)".into(),
                        ..Ctx::default()
                    },
                );
                self.stack.pop();
            }
        }
        if !self.aborted {
            for s in self.stmts {
                if !self.reached.contains(&s.name) && s.name != "root" {
                    self.warn(
                        Code::Unused,
                        &format!("/{}", s.name),
                        (s.line, s.col),
                        format!("'{}' is not reachable from root", s.name),
                        "use it in a children list or delete it",
                    );
                }
            }
        }
        if self.html_bytes > self.lim.html_bytes {
            self.err(
                Code::TooMany,
                "/",
                (0, 0),
                format!(
                    "Html blocks total {} bytes; limit {}",
                    self.html_bytes, self.lim.html_bytes
                ),
                "use components instead of Html",
            );
        }
        // With screens, an action is unused only if no screen uses it.
        if let Some(m) = self.manifest.filter(|_| self.screens.is_none()) {
            let acts: Vec<String> = m
                .get("actions")
                .and_then(Value::as_object)
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            if acts.len() > self.lim.actions {
                self.err(
                    Code::TooMany,
                    "/",
                    (0, 0),
                    format!(
                        "{} actions in page.json; the {} limit is {}",
                        acts.len(),
                        self.kind.as_str(),
                        self.lim.actions
                    ),
                    "remove actions the page does not use",
                );
            }
            for a in acts {
                // Only an agent can press an action with a list (UA-R8), so no page needs it.
                let takes_rows = m
                    .get("actions")
                    .and_then(|o| o.get(&a)?.get("input")?.as_object())
                    .is_some_and(|fields| fields.values().any(is_list));
                if !takes_rows && !self.used_actions.contains(&a) {
                    self.warn(
                        Code::UnusedAction,
                        "/",
                        (0, 0),
                        format!("page.json action '{a}' is not used by any Form or Button"),
                        "",
                    );
                }
            }
        }
    }

    // ---- references

    /// Follows refs to the underlying expression without reporting anything.
    fn deref_quiet<'e>(&self, e: &'e Expr) -> Option<&'e Expr>
    where
        'a: 'e,
    {
        let mut cur: &'e Expr = e;
        let mut seen: Vec<&str> = Vec::new();
        while let ExprKind::Ref(name) = &cur.kind {
            if seen.contains(&name.as_str()) {
                return None;
            }
            seen.push(name);
            let s = self.by_name.get(name.as_str())?;
            cur = &s.expr;
        }
        Some(cur)
    }

    /// Follows refs, reporting `cycle` and `unknown_ref`. Returns the expression, its path and the
    /// names followed.
    fn deref<'e>(&mut self, e: &'e Expr, path: &str) -> Option<(&'e Expr, String, Vec<String>)>
    where
        'a: 'e,
    {
        let mut cur: &'e Expr = e;
        let mut path = path.to_string();
        let mut seen: Vec<String> = Vec::new();
        while let ExprKind::Ref(name) = &cur.kind {
            if self.stack.contains(name) || seen.contains(name) {
                let mut chain = self.stack.clone();
                chain.extend(seen.clone());
                chain.push(name.clone());
                self.err(
                    Code::Cycle,
                    &path,
                    (cur.line, cur.col),
                    format!("'{name}' refers back to itself ({})", chain.join(" -> ")),
                    "break the loop",
                );
                return None;
            }
            let Some(s) = self.by_name.get(name.as_str()).copied() else {
                let side = |n: &str| n.starts_with('~') == name.starts_with('~');
                let opts = nearest(name, self.by_name.keys().copied().filter(|n| side(n)), 3);
                let fix = if opts.is_empty() {
                    format!("add {name} = ... or fix the name")
                } else {
                    format!("did you mean {}?", opts.join(", "))
                };
                self.err(
                    Code::UnknownRef,
                    &path,
                    (cur.line, cur.col),
                    format!("no statement named '{name}'"),
                    fix,
                );
                return None;
            };
            self.reached.insert(name.clone());
            seen.push(name.clone());
            cur = &s.expr;
            path = format!("/{name}");
        }
        Some((cur, path, seen))
    }

    // ---- dispatcher

    fn check_expr(&mut self, e: &Expr, ty: &PropType, path: &str, ctx: &Ctx) {
        if self.aborted {
            return;
        }
        if let ExprKind::Ref(_) = &e.kind {
            let Some((e2, p2, names)) = self.deref(e, path) else {
                return;
            };
            let n = names.len();
            self.stack.extend(names);
            self.check_expr(e2, ty, &p2, ctx);
            let keep = self.stack.len() - n;
            self.stack.truncate(keep);
            return;
        }
        if !matches!(ty, PropType::Cond) {
            match &e.kind {
                ExprKind::Ternary => {
                    self.err(
                        Code::OperatorNotAllowed,
                        path,
                        (e.line, e.col),
                        "'? :' is not in blocks/1",
                        "put it in the snapshot: use two components with when:, or a tone map {value: tone}",
                    );
                    return;
                }
                ExprKind::Op { op, .. } => {
                    let fix = if matches!(op.as_str(), "+" | "-" | "*" | "/" | "%") {
                        "put it in the snapshot: compute totals and counts in the handler and read them with data.*"
                    } else {
                        "conditions go only in when:; put it in the snapshot"
                    };
                    self.err(
                        Code::OperatorNotAllowed,
                        path,
                        (e.line, e.col),
                        format!("operator '{op}' is only allowed in when:"),
                        fix,
                    );
                    return;
                }
                ExprKind::Not(_) => {
                    self.err(
                        Code::OperatorNotAllowed,
                        path,
                        (e.line, e.col),
                        "operator '!' is only allowed in when:",
                        "conditions go only in when:; put it in the snapshot",
                    );
                    return;
                }
                _ => {}
            }
        }
        match ty {
            PropType::Text => self.t_text(e, path, ctx),
            PropType::Str => self.t_string(e, path),
            PropType::Name => self.t_name(e, path),
            PropType::Value => self.t_value(e, path, ctx),
            PropType::Num => self.t_num(e, path, ctx),
            PropType::Bool => self.t_bool(e, path),
            PropType::BoolV => self.t_boolv(e, path, ctx),
            PropType::Int(lo, hi) => self.t_int(e, *lo, *hi, path),
            PropType::Enum(opts) => self.t_enum(e, opts, path),
            PropType::Tone => {
                let t = self.cat.tones.clone();
                self.t_enum(e, &t, path)
            }
            PropType::Size => {
                let t = self.cat.sizes.clone();
                self.t_enum(e, &t, path)
            }
            PropType::Gap => {
                let t = self.cat.gaps.clone();
                self.t_enum(e, &t, path)
            }
            PropType::Icon => self.t_icon(e, path, ctx),
            PropType::TonMap => self.t_tonemap(e, path),
            PropType::Children => self.t_children(e, path, ctx, &[], self.lim.children, "children"),
            PropType::Cols => self.t_children(e, path, ctx, &["Col"], MAX_COLS, "columns"),
            PropType::Tabs => {
                self.t_children(e, path, &ctx.parent("Tabs"), &["Tab"], MAX_TABS, "tabs")
            }
            PropType::Screens => self.t_children(
                e,
                path,
                &ctx.parent("Nav"),
                &["Screen"],
                MAX_SCREENS,
                "screens",
            ),
            PropType::Fields => {
                let fc: Vec<&str> = self
                    .cat
                    .field_components
                    .iter()
                    .map(String::as_str)
                    .collect();
                let c = Ctx {
                    in_form: true,
                    parent: "Form".into(),
                    ..ctx.clone()
                };
                self.t_children(e, path, &c, &fc, MAX_FIELDS, "fields")
            }
            PropType::Buttons => self.t_children(
                e,
                path,
                &ctx.parent("TableActions"),
                IN_A_ROW_OF_BUTTONS,
                MAX_ROW_ACTIONS,
                "row actions",
            ),
            PropType::Actions => self.t_children(
                e,
                path,
                &ctx.parent("Actions"),
                BESIDE_A_TITLE,
                MAX_ACTIONS,
                "actions",
            ),
            PropType::MenuItems => self.t_children(
                e,
                path,
                &ctx.parent("Menu"),
                &["Button", "Link", "Ask"],
                MAX_MENU_ITEMS,
                "menu items",
            ),
            PropType::Detail => match &e.kind {
                ExprKind::Comp(c) if c.name == "Detail" => self.check_comp(e, path, ctx),
                _ => self.wrong(
                    e,
                    path,
                    "a Detail(title, [...])",
                    "write detail: Detail(item.name, [...])",
                ),
            },
            PropType::Template => match &e.kind {
                ExprKind::Comp(_) => self.check_comp(e, path, ctx),
                _ => self.wrong(e, path, "one component (the row template)", ""),
            },
            PropType::Cell => self.t_cell(e, path, ctx),
            PropType::Source => self.t_source(e, path, ctx),
            PropType::Series => self.t_series(e, path, ctx),
            PropType::Field => self.t_field(e, path, ctx, false),
            PropType::FieldNum => self.t_field(e, path, ctx, true),
            PropType::StrList => self.t_strlist(e, path),
            PropType::Options => self.t_options(e, path, ctx),
            PropType::Vmap => self.t_vmap(e, path, ctx),
            PropType::Url => self.t_url(e, path, ctx),
            PropType::Asset => self.t_asset(e, path),
            PropType::Html => self.t_html(e, path),
            PropType::Cond => self.t_cond(e, path, ctx),
        }
    }

    fn children_item(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        if !matches!(e.kind, ExprKind::Comp(_)) {
            self.wrong(
                e,
                path,
                "a component",
                "lists of children hold components like Text(...) or names of them",
            );
            return;
        }
        self.check_comp(e, path, ctx);
    }

    fn t_children(
        &mut self,
        e: &Expr,
        path: &str,
        ctx: &Ctx,
        only: &[&str],
        cap: usize,
        what: &str,
    ) {
        if self.aborted {
            return;
        }
        if let ExprKind::Ref(_) = &e.kind {
            let Some((e2, p2, names)) = self.deref(e, path) else {
                return;
            };
            let n = names.len();
            self.stack.extend(names);
            self.t_children(e2, &p2, ctx, only, cap, what);
            let keep = self.stack.len() - n;
            self.stack.truncate(keep);
            return;
        }
        let ExprKind::List(items) = &e.kind else {
            if let ExprKind::Comp(c) = &e.kind {
                self.wrong(
                    e,
                    path,
                    "a list [ ... ]",
                    &format!("wrap it: [{}(...)]", c.name),
                );
            } else {
                self.wrong(e, path, "a list [ ... ] of components", "");
            }
            return;
        };
        if items.len() > cap {
            self.err(
                Code::TooMany,
                path,
                (e.line, e.col),
                format!("{} items; limit {cap}", items.len()),
                match what {
                    "actions" => "keep the most important ones, and put the others in the page",
                    "screens" => "put screens that belong together in one, with Tabs",
                    "menu items" => "keep the rare ones here, and put the others in the page",
                    _ => "split it into more than one group",
                },
            );
        }
        if what == "screens" && items.len() < 2 {
            self.err(
                Code::WrongType,
                path,
                (e.line, e.col),
                format!("a Nav holds 2 to {cap} screens, found {}", items.len()),
                "add a Screen, or leave the Nav out and put the parts in the Page",
            );
        }
        if items.is_empty()
            && matches!(
                what,
                "children" | "columns" | "fields" | "tabs" | "actions" | "menu items"
            )
        {
            self.err(
                Code::WrongType,
                path,
                (e.line, e.col),
                "the list is empty",
                "add at least one item",
            );
        }
        if what == "children"
            && ctx.parent == "Page"
            && self.kind == Kind::App
            && self.screens.is_none()
        {
            self.nav_alone(items, path);
        }
        for (i, it) in items.iter().enumerate() {
            if self.aborted {
                return;
            }
            let p = format!("{path}/{i}");
            let (it2, p2, names) = if let ExprKind::Ref(_) = &it.kind {
                match self.deref(it, &p) {
                    Some(x) => x,
                    None => continue,
                }
            } else {
                (it, p.clone(), Vec::new())
            };
            // In a row its own refusal is more helpful (AL-R310).
            let dialog_in_row =
                ctx.item.is_some() && matches!(&it2.kind, ExprKind::Comp(c) if c.name == "Dialog");
            // A move stands where a Button may stand.
            let a_move = self.screens.is_some()
                && only.contains(&"Button")
                && matches!(&it2.kind, ExprKind::Comp(c) if c.name == "Go");
            if !only.is_empty()
                && !a_move
                && !dialog_in_row
                && !matches!(&it2.kind, ExprKind::Comp(c) if only.contains(&c.name.as_str()))
            {
                let want = only.join(" or ");
                let tn = self.type_name(it2);
                self.err(
                    Code::NotAllowedHere,
                    &p,
                    (it2.line, it2.col),
                    format!("{tn} is not allowed here; expected {want}"),
                    format!("{what} hold only {want}"),
                );
                continue;
            }
            let n = names.len();
            self.stack.extend(names);
            self.children_item(it2, &p2, ctx);
            let keep = self.stack.len() - n;
            self.stack.truncate(keep);
        }
    }

    /// Nothing stands beside a `Nav`, and there is only one (AL-R210).
    fn nav_alone(&mut self, items: &[Expr], path: &str) {
        let is_nav = |it: &Expr| {
            let it = self.deref_quiet(it);
            it.is_some_and(|it| matches!(&it.kind, ExprKind::Comp(c) if c.name == "Nav"))
        };
        let Some(nav) = items.iter().position(is_nav) else {
            return;
        };
        let Some((i, beside)) = items.iter().enumerate().find(|(i, _)| *i != nav) else {
            return;
        };
        self.err(
            Code::NotAllowedHere,
            &format!("{path}/{i}"),
            (beside.line, beside.col),
            "a Nav stands alone in its Page",
            "put this in a Screen of the Nav",
        );
    }

    fn t_cell(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        if let ExprKind::Comp(c) = &e.kind {
            if c.name != "Dialog" && !self.cat.cell_components.contains(&c.name) {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    (e.line, e.col),
                    format!("{} is not allowed in a table cell", c.name),
                    format!(
                        "a cell is a value or one of {}",
                        self.cat.cell_components.join(", ")
                    ),
                );
                return;
            }
            self.check_comp(e, path, ctx);
            return;
        }
        self.t_value(e, path, ctx);
    }

    // ---- scalar slots

    fn t_text(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        match &e.kind {
            ExprKind::Str(s) => {
                self.check_interp(e, s, path, ctx);
            }
            ExprKind::Raw(s) => {
                if s.chars().count() > MAX_STRING_CHARS {
                    self.err(
                        Code::TooMany,
                        path,
                        (e.line, e.col),
                        format!(
                            "string is {} characters; limit {MAX_STRING_CHARS}",
                            s.chars().count()
                        ),
                        "shorten it, or put the text in the snapshot",
                    );
                }
            }
            ExprKind::Num { .. } | ExprKind::Bool(_) => {}
            ExprKind::Path { .. } | ExprKind::Fn(_) => self.t_value(e, path, ctx),
            _ => self.wrong(
                e,
                path,
                "text: a \"string\", a data path or a format call like money(...)",
                "",
            ),
        }
    }

    fn t_string(&mut self, e: &Expr, path: &str) {
        if !matches!(e.kind, ExprKind::Str(_) | ExprKind::Raw(_)) {
            self.wrong(e, path, "a plain \"string\"", "");
        }
    }

    fn t_html(&mut self, e: &Expr, path: &str) {
        let (ExprKind::Str(h) | ExprKind::Raw(h)) = &e.kind else {
            self.wrong(e, path, "a string of HTML, best as \"\"\"...\"\"\"", "");
            return;
        };
        self.html_bytes += h.len();
        let key = (e.line, e.col);
        if !self.html_cache.contains_key(&key) {
            let found = check_html(h, self.files, self.stored, self.designed);
            self.html_cache.insert(key, found);
        }
        let found = self.html_cache.get(&key).cloned().unwrap_or_default();
        for p in found {
            let line = e.line + p.line.saturating_sub(1);
            let msg = format!("{}: {}", p.kind, p.message);
            let at = (line, e.col);
            if p.warning {
                self.warn(Code::HtmlInvalid, path, at, msg, p.fix);
            } else {
                self.err(Code::HtmlInvalid, path, at, msg, p.fix);
            }
        }
        if h.contains("{data.") || h.contains("{item.") {
            self.warn(
                Code::HtmlStatic,
                path,
                (e.line, e.col),
                "Html does not fill {data.*}",
                "use Text or Stat for values",
            );
        }
    }

    fn t_name(&mut self, e: &Expr, path: &str) {
        match &e.kind {
            ExprKind::Str(s) => {
                if !valid_name(s) {
                    self.err(
                        Code::BadName,
                        path,
                        (e.line, e.col),
                        format!("'{s}' is not a valid name"),
                        "use lower case letters, digits and _, starting with a letter (max 40)",
                    );
                }
            }
            _ => self.wrong(e, path, "a quoted name like \"add_expense\"", ""),
        }
    }

    fn t_bool(&mut self, e: &Expr, path: &str) {
        if !matches!(e.kind, ExprKind::Bool(_)) {
            self.wrong(e, path, "true or false", "");
        }
    }

    fn t_boolv(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        if let ExprKind::Path { root, parts } = &e.kind {
            if let Some(t) = self.resolve(*root, parts, e, path, ctx) {
                if let Some(st) = stype(&t) {
                    if st != "boolean" {
                        self.err(
                            Code::WrongType,
                            path,
                            (e.line, e.col),
                            format!("{} is {st}, expected boolean", ptxt(*root, parts)),
                            "",
                        );
                    }
                }
            }
            return;
        }
        self.t_bool(e, path);
    }

    fn t_int(&mut self, e: &Expr, lo: i64, hi: i64, path: &str) {
        let ExprKind::Num { value, int: true } = &e.kind else {
            self.wrong(e, path, &format!("a whole number {lo} to {hi}"), "");
            return;
        };
        let v = *value as i64;
        if v < lo || v > hi {
            self.err(
                Code::OutOfRange,
                path,
                (e.line, e.col),
                format!("{v} is outside {lo} to {hi}"),
                format!("use {lo} to {hi}"),
            );
        }
    }

    fn t_num(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        match &e.kind {
            ExprKind::Num { .. } => {}
            ExprKind::Path { root, parts } => {
                if let Some(t) = self.resolve(*root, parts, e, path, ctx) {
                    if let Some(st) = stype(&t) {
                        if !num_type(Some(&st)) {
                            self.err(
                                Code::WrongType,
                                path,
                                (e.line, e.col),
                                format!("{} is {st}, expected a number", ptxt(*root, parts)),
                                "",
                            );
                        }
                    }
                }
            }
            ExprKind::Fn(c) => self.err(
                Code::WrongType,
                path,
                (e.line, e.col),
                format!("{}(...) makes text; this prop needs a raw number", c.name),
                format!("pass the path without {}(...)", c.name),
            ),
            _ => self.wrong(e, path, "a number or a data path to a number", ""),
        }
    }

    fn t_enum(&mut self, e: &Expr, opts: &[String], path: &str) {
        let Some(v) = is_str(e) else {
            let want = opts
                .iter()
                .map(|o| format!("\"{o}\""))
                .collect::<Vec<_>>()
                .join(", ");
            self.wrong(e, path, &format!("one of {want}"), "");
            return;
        };
        if opts.iter().any(|o| o == v) {
            return;
        }
        let hint = self
            .cat
            .token_hints
            .get(&v.to_lowercase())
            .filter(|h| opts.contains(h))
            .cloned();
        let near = hint.or_else(|| {
            nearest(v, opts.iter().map(String::as_str), 1)
                .into_iter()
                .next()
        });
        self.err(
            Code::BadToken,
            path,
            (e.line, e.col),
            format!("\"{v}\" is not one of {}", opts.join(", ")),
            near.map(|n| format!("use \"{n}\"")).unwrap_or_default(),
        );
    }

    /// An icon by name, or a value of the data that holds one. What the data holds is never judged:
    /// a page opens without an icon that doesn't exist (AL-R232).
    fn t_icon(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        let name = match &e.kind {
            ExprKind::Path { root, parts } => {
                self.resolve(*root, parts, e, path, ctx);
                return;
            }
            ExprKind::Str(s) if s.contains(['{', '}']) => {
                self.check_interp(e, s, path, ctx);
                return;
            }
            ExprKind::Str(s) => s,
            _ => {
                self.wrong(e, path, "an icon name like \"home\", or a data path", "");
                return;
            }
        };
        let cat = self.cat;
        if cat.icons.contains(name) {
            return;
        }
        let low = name.trim().to_lowercase().replace([' ', '_'], "-");
        let mut near: Vec<String> = cat.icon_hints.get(&low).cloned().into_iter().collect();
        // A name of several words, like "user-group": what its words mean alone comes next.
        let words = low.split('-').filter_map(|word| {
            let own = cat.icons.iter().find(|icon| *icon == word);
            own.or_else(|| cat.icon_hints.get(word)).cloned()
        });
        let close = nearest(&low, cat.icons.iter().map(String::as_str), 3);
        for close in words.chain(close) {
            if !near.contains(&close) {
                near.push(close);
            }
        }
        let fix = if near.is_empty() {
            format!("icons: {}", cat.icons.join(", "))
        } else {
            let near: Vec<String> = near.iter().map(|n| format!("\"{n}\"")).collect();
            format!("use {}", near.join(" or "))
        };
        self.err(
            Code::BadToken,
            path,
            (e.line, e.col),
            format!("there is no icon \"{name}\""),
            fix,
        );
    }

    fn t_tonemap(&mut self, e: &Expr, path: &str) {
        let tones = self.cat.tones.clone();
        if let ExprKind::Map(entries) = &e.kind {
            for m in entries {
                self.t_enum(&m.value, &tones, &format!("{path}/{}", m.key));
            }
            return;
        }
        self.t_enum(e, &tones, path);
    }

    fn t_strlist(&mut self, e: &Expr, path: &str) {
        let ExprKind::List(items) = &e.kind else {
            self.wrong(e, path, "a list of strings [\"a\", \"b\"]", "");
            return;
        };
        for (i, it) in items.iter().enumerate() {
            self.t_string(it, &format!("{path}/{i}"));
        }
    }

    fn t_options(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        if let ExprKind::Path { root, parts } = &e.kind {
            if let Some(t) = self.resolve(*root, parts, e, path, ctx) {
                match stype(&t).as_deref() {
                    None => {}
                    Some("array") => {
                        let it = t.get("items").cloned().unwrap_or(Value::Null);
                        if stype(&it).as_deref() == Some("object") {
                            if let Some(props) = it.get("properties").and_then(Value::as_object) {
                                if !props.is_empty()
                                    && !(props.contains_key("value") && props.contains_key("label"))
                                {
                                    let have = props.keys().cloned().collect::<Vec<_>>().join(", ");
                                    self.err(
                                        Code::WrongType,
                                        path,
                                        (e.line, e.col),
                                        format!(
                                            "options objects need value and label fields; {} items have {have}",
                                            ptxt(*root, parts)
                                        ),
                                        "make the handler send [{value, label}] or a list of strings",
                                    );
                                }
                            }
                        }
                    }
                    Some(other) => self.err(
                        Code::WrongType,
                        path,
                        (e.line, e.col),
                        format!("{} is {other}, expected an array", ptxt(*root, parts)),
                        "",
                    ),
                }
            }
            return;
        }
        let ExprKind::List(items) = &e.kind else {
            self.wrong(e, path, "a list of strings or a data path to one", "");
            return;
        };
        if items.is_empty() {
            self.err(
                Code::WrongType,
                path,
                (e.line, e.col),
                "options list is empty",
                "add at least one option",
            );
        }
        for (i, it) in items.iter().enumerate() {
            if !matches!(it.kind, ExprKind::Str(_) | ExprKind::Num { .. }) {
                self.wrong(it, &format!("{path}/{i}"), "a string", "");
            }
        }
    }

    fn t_url(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        if let ExprKind::Path { root, parts } = &e.kind {
            self.resolve(*root, parts, e, path, ctx);
            return;
        }
        let Some(v) = is_str(e) else {
            self.wrong(e, path, "a \"https://...\" string or a data path", "");
            return;
        };
        let low = v.to_lowercase();
        if !(low.starts_with("https://") || low.starts_with("mailto:")) {
            self.err(
                Code::BadUrl,
                path,
                (e.line, e.col),
                format!("'{v}' is not an https:// or mailto: address"),
                "use https:// (http and other schemes are refused)",
            );
        }
    }

    fn t_asset(&mut self, e: &Expr, path: &str) {
        let Some(v) = is_str(e) else {
            self.wrong(e, path, "a workspace file path string", "");
            return;
        };
        let bad_shape = v.is_empty()
            || v.contains("://")
            || v.starts_with('/')
            || v.contains('\\')
            || v.split('/').any(|s| s == ".." || s.is_empty())
            || has_scheme(v);
        if bad_shape {
            self.err(
                Code::BadAsset,
                path,
                (e.line, e.col),
                format!("'{v}' is not a relative workspace path"),
                "save the image in the app folder and use a relative path like \"img/logo.png\"",
            );
            return;
        }
        if let Some(files) = self.files {
            if matches!(files.read(v, 1), Err(ReadError::Missing)) {
                self.err(
                    Code::BadAsset,
                    path,
                    (e.line, e.col),
                    format!("no workspace file '{v}'"),
                    "write the image file into the app folder first, then name its relative path",
                );
            }
        }
    }

    fn t_vmap(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        let ExprKind::Map(entries) = &e.kind else {
            self.wrong(e, path, "a map {field: value}", "");
            return;
        };
        for m in entries {
            let p = format!("{path}/{}", m.key);
            if !valid_name(&m.key) {
                self.err(
                    Code::BadName,
                    &p,
                    (m.value.line, m.value.col),
                    format!("'{}' is not a valid field name", m.key),
                    "use lower case letters, digits and _",
                );
            }
            match &m.value.kind {
                ExprKind::Str(_) | ExprKind::Num { .. } | ExprKind::Bool(_) => {}
                ExprKind::Path { root, parts } => {
                    self.resolve(*root, parts, &m.value, &p, ctx);
                }
                _ => self.wrong(
                    &m.value,
                    &p,
                    "a literal or a data path (no format calls in values)",
                    "",
                ),
            }
        }
    }

    fn t_series(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        if let ExprKind::List(items) = &e.kind {
            if items.len() > MAX_SERIES {
                self.err(
                    Code::TooMany,
                    path,
                    (e.line, e.col),
                    format!("{} series; limit {MAX_SERIES}", items.len()),
                    "chart at most 6 series",
                );
            }
            for (i, it) in items.iter().enumerate() {
                self.t_field(it, &format!("{path}/{i}"), ctx, true);
            }
            return;
        }
        self.t_field(e, path, ctx, true);
    }

    /// A chart field: `item.x`, or the field name as a string, the same as `Col("Label", "x")`.
    fn t_field(&mut self, e: &Expr, path: &str, ctx: &Ctx, num: bool) {
        if let ExprKind::Ref(_) = &e.kind {
            if let Some((e2, p2, _)) = self.deref(e, path) {
                self.t_field(e2, &p2, ctx, num);
            }
            return;
        }
        if let ExprKind::Str(v) = &e.kind {
            let Some(node) = &ctx.item else { return };
            let Some(props) = node.get("properties").and_then(Value::as_object) else {
                return;
            };
            if props.is_empty() {
                return;
            }
            let Some(field) = props.get(v) else {
                let opts = nearest(v, props.keys().map(String::as_str), 1);
                let listing = props
                    .keys()
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                let hint = opts
                    .first()
                    .map(|o| format!("did you mean \"{o}\"? "))
                    .unwrap_or_default();
                let tell = if is_open(node) { Self::warn } else { Self::err };
                tell(
                    self,
                    Code::BadPath,
                    path,
                    (e.line, e.col),
                    format!("rows have no field '{v}'"),
                    format!("{hint}fields: {listing}"),
                );
                return;
            };
            // A type that is not known passes, as for a data path: a sum of no rows is null.
            if let Some(st) = stype(field).filter(|st| num && !num_type(Some(st))) {
                self.err(
                    Code::WrongType,
                    path,
                    (e.line, e.col),
                    format!("field '{v}' is {st}, expected a number"),
                    "",
                );
            }
            return;
        }
        if num {
            self.t_num(e, path, ctx);
        } else {
            self.t_value(e, path, ctx);
        }
    }

    fn t_source(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        let ExprKind::Path { root, parts } = &e.kind else {
            self.wrong(e, path, "a data path to a list, like data.rows", "");
            return;
        };
        if *root == PathRoot::Item {
            self.err(
                Code::NestedRows,
                path,
                (e.line, e.col),
                "a list inside a row is not in blocks/1",
                "flatten the rows in the snapshot",
            );
            return;
        }
        if let Some(t) = self.resolve(*root, parts, e, path, ctx) {
            if let Some(st) = stype(&t) {
                if st != "array" {
                    self.err(
                        Code::WrongType,
                        path,
                        (e.line, e.col),
                        format!("{} is {st}, expected a list (array)", ptxt(*root, parts)),
                        "",
                    );
                }
            }
        }
    }

    fn t_value(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        match &e.kind {
            ExprKind::Str(s) => self.check_interp(e, s, path, ctx),
            ExprKind::Raw(_) | ExprKind::Num { .. } | ExprKind::Bool(_) | ExprKind::Null => {}
            ExprKind::Path { root, parts } => {
                if let Some(t) = self.resolve(*root, parts, e, path, ctx) {
                    if let Some(st) = stype(&t) {
                        if st == "object" || st == "array" {
                            self.err(
                                Code::WrongType,
                                path,
                                (e.line, e.col),
                                format!("{} is {st}, expected a single value", ptxt(*root, parts)),
                                "point at a field inside it",
                            );
                        }
                    }
                }
            }
            ExprKind::Fn(c) => self.check_fn(e, c, path, ctx),
            ExprKind::Comp(c) => self.err(
                Code::NotAllowedHere,
                path,
                (e.line, e.col),
                format!("{} is not allowed here; expected a value", c.name),
                "use a data path, a string or a format call",
            ),
            _ => self.wrong(
                e,
                path,
                "a value: \"text\", a number, a data path or a format call",
                "",
            ),
        }
    }

    fn t_cond(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        match &e.kind {
            ExprKind::Op { op, a, b } => {
                if op == "&&" || op == "||" {
                    self.t_cond(a, path, ctx);
                    self.t_cond(b, path, ctx);
                    return;
                }
                if matches!(op.as_str(), "==" | "!=" | "<" | ">" | "<=" | ">=") {
                    let mut ts: Vec<Option<String>> = Vec::new();
                    for side in [a.as_ref(), b.as_ref()] {
                        match &side.kind {
                            ExprKind::Op { op: sop, .. }
                                if matches!(sop.as_str(), "+" | "-" | "*" | "/" | "%") =>
                            {
                                self.err(
                                    Code::OperatorNotAllowed,
                                    path,
                                    (side.line, side.col),
                                    format!("operator '{sop}' is not allowed"),
                                    "put it in the snapshot: compute values in the handler",
                                );
                                return;
                            }
                            ExprKind::Ternary => {
                                self.err(
                                    Code::OperatorNotAllowed,
                                    path,
                                    (side.line, side.col),
                                    "'? :' is not in blocks/1",
                                    "put it in the snapshot: compute values in the handler",
                                );
                                return;
                            }
                            ExprKind::Path { root, parts } => {
                                let t = self.resolve(*root, parts, side, path, ctx);
                                ts.push(t.and_then(|t| stype(&t)));
                            }
                            ExprKind::Num { .. } => ts.push(Some("number".into())),
                            ExprKind::Str(_) | ExprKind::Raw(_) => ts.push(Some("string".into())),
                            ExprKind::Bool(_) => ts.push(Some("boolean".into())),
                            ExprKind::Null => ts.push(Some("null".into())),
                            _ => {
                                self.wrong(
                                    side,
                                    path,
                                    "a data path or a literal in a comparison",
                                    "",
                                );
                                return;
                            }
                        }
                    }
                    let ordering = matches!(op.as_str(), "<" | ">" | "<=" | ">=");
                    if ordering
                        && ts
                            .iter()
                            .any(|t| t.as_deref().is_some_and(|t| !num_type(Some(t))))
                    {
                        self.err(
                            Code::WrongType,
                            path,
                            (e.line, e.col),
                            format!("'{op}' compares numbers"),
                            "use == or != for text and booleans",
                        );
                    }
                    if let (Some(x), Some(y)) = (&ts[0], &ts[1]) {
                        if x != "null" && y != "null" {
                            let n = |t: &str| {
                                if num_type(Some(t)) {
                                    "number".to_string()
                                } else {
                                    t.to_string()
                                }
                            };
                            if n(x) != n(y) {
                                self.err(
                                    Code::WrongType,
                                    path,
                                    (e.line, e.col),
                                    format!("compares {x} with {y}"),
                                    "compare values of the same type",
                                );
                            }
                        }
                    }
                    return;
                }
                self.err(
                    Code::OperatorNotAllowed,
                    path,
                    (e.line, e.col),
                    format!("operator '{op}' is not allowed"),
                    "put it in the snapshot: compute values in the handler",
                );
            }
            ExprKind::Not(a) => self.t_cond(a, path, ctx),
            ExprKind::Path { root, parts } => {
                self.resolve(*root, parts, e, path, ctx);
            }
            ExprKind::Bool(_) => {}
            ExprKind::Ref(_) => self.check_expr(e, &PropType::Cond, path, ctx),
            _ => self.wrong(e, path, "a condition like item.status == \"open\"", ""),
        }
    }

    // ---- format calls and interpolation

    fn check_fn(&mut self, e: &Expr, c: &Call, path: &str, ctx: &Ctx) {
        let Some(f) = self.cat.format(&c.name) else {
            let names: Vec<&str> = self.cat.formats.iter().map(|f| f.name.as_str()).collect();
            let opts = nearest(&c.name, names.iter().copied(), 3);
            let mut fix = format!("formats are {}", names.join(", "));
            if !opts.is_empty() && opts.len() < 4 {
                fix.push_str(&format!("; did you mean {}?", opts[0]));
            }
            self.err(
                Code::UnknownFunction,
                path,
                (e.line, e.col),
                format!("no format '{}'", c.name),
                fix,
            );
            return;
        };
        let f = f.clone();
        if !c.named.is_empty() {
            self.err(
                Code::WrongType,
                path,
                (e.line, e.col),
                format!("{}() takes positional arguments only", c.name),
                f.doc.clone(),
            );
        }
        if c.pos.is_empty() || c.pos.len() > 1 + f.args.len() {
            self.err(
                Code::WrongType,
                path,
                (e.line, e.col),
                format!("wrong number of arguments to {}()", c.name),
                f.doc.clone(),
            );
            return;
        }
        let a0 = &c.pos[0];
        match &a0.kind {
            ExprKind::Path { root, parts } => {
                if let Some(t) = self.resolve(*root, parts, a0, path, ctx) {
                    if let Some(st) = stype(&t) {
                        if f.first == "number" && !num_type(Some(&st)) {
                            self.err(
                                Code::WrongType,
                                path,
                                (a0.line, a0.col),
                                format!(
                                    "{}() needs a number; {} is {st}",
                                    c.name,
                                    ptxt(*root, parts)
                                ),
                                "",
                            );
                        }
                        if f.first == "string" && st != "string" {
                            self.err(
                                Code::WrongType,
                                path,
                                (a0.line, a0.col),
                                format!(
                                    "{}() needs a date string; {} is {st}",
                                    c.name,
                                    ptxt(*root, parts)
                                ),
                                "",
                            );
                        }
                    }
                }
            }
            ExprKind::Num { .. } if f.first == "number" => {}
            ExprKind::Str(_) if f.first == "string" => {}
            _ => self.wrong(
                a0,
                path,
                &format!("a data path as the first argument of {}()", c.name),
                "",
            ),
        }
        for (i, a) in c.pos[1..].iter().enumerate() {
            let at = f.args.get(i).map(String::as_str).unwrap_or("");
            if at == "string" {
                let ok = is_str(a)
                    .is_some_and(|s| s.len() == 3 && s.chars().all(|c| c.is_ascii_uppercase()));
                if !ok {
                    self.err(
                        Code::WrongType,
                        path,
                        (a.line, a.col),
                        "currency is a 3-letter code like \"EUR\"",
                        "write money(v, \"USD\")",
                    );
                }
            } else if let Some(r) = at.strip_prefix("int:") {
                let (lo, hi) = r
                    .split_once('-')
                    .map(|(l, h)| (l.parse().unwrap_or(0), h.parse().unwrap_or(0)))
                    .unwrap_or((0, 0));
                self.t_int(a, lo, hi, path);
            }
        }
    }

    fn check_interp(&mut self, e: &Expr, s: &str, path: &str, ctx: &Ctx) {
        if !s.contains('{') && !s.contains('}') {
            return;
        }
        let chars: Vec<char> = s.chars().collect();
        let n = chars.len();
        let mut i = 0;
        let at = (e.line, e.col);
        while i < n {
            let c = chars[i];
            let next = chars.get(i + 1).copied();
            if (c == '{' && next == Some('{')) || (c == '}' && next == Some('}')) {
                i += 2;
                continue;
            }
            if c == '}' {
                self.err(
                    Code::BadString,
                    path,
                    at,
                    "unmatched '}' in a string",
                    "write }} for a literal brace",
                );
                return;
            }
            if c == '{' {
                let Some(j) = chars[i..].iter().position(|&x| x == '}').map(|p| p + i) else {
                    self.err(
                        Code::BadString,
                        path,
                        at,
                        "unmatched '{' in a string",
                        "write {{ for a literal brace",
                    );
                    return;
                };
                let inner: String = chars[i + 1..j].iter().collect();
                match parse_inner(&inner) {
                    Err(_) => self.err(
                        Code::BadString,
                        path,
                        at,
                        format!("'{{{inner}}}' is not a data path or format call"),
                        "inside a string use {data.x} or {money(data.x)}; write {{ for a literal brace",
                    ),
                    Ok(mut x) => {
                        relocate(&mut x, e.line, e.col);
                        match &x.kind {
                            ExprKind::Path { .. } => self.t_value(&x, path, ctx),
                            ExprKind::Fn(call) => self.check_fn(&x, call, path, ctx),
                            _ => self.err(
                                Code::BadString,
                                path,
                                at,
                                format!("'{{{inner}}}' is not a data path or format call"),
                                "inside a string use {data.x} or {money(data.x)}",
                            ),
                        }
                    }
                }
                i = j + 1;
                continue;
            }
            i += 1;
        }
    }

    // ---- data paths

    /// The schema node for a path, `{}` when unknown, or `None` after an error.
    fn resolve(
        &mut self,
        root: PathRoot,
        parts: &[String],
        e: &Expr,
        path: &str,
        ctx: &Ctx,
    ) -> Option<Value> {
        let at = (e.line, e.col);
        let text = ptxt(root, parts);
        if root == PathRoot::Data && !self.here_ok(parts, e, path) {
            return None;
        }
        let mut node: Value = match root {
            PathRoot::Item => match &ctx.item {
                None => {
                    self.err(
                        Code::ItemOutsideRows,
                        path,
                        at,
                        format!("{text} is used outside a Table, List or chart"),
                        "item.* works only inside the row template, columns, row actions or chart fields",
                    );
                    return None;
                }
                Some(n) => (**n).clone(),
            },
            PathRoot::Data => {
                if parts.is_empty() {
                    self.err(
                        Code::BadPath,
                        path,
                        at,
                        "'data' alone is not a value",
                        "name a field: data.total",
                    );
                    return None;
                }
                match &self.schema {
                    None => return Some(Value::Object(Default::default())),
                    Some(s) => s.clone(),
                }
            }
        };
        let mut walked = vec![root.as_str().to_string()];
        for part in parts {
            let empty = node.as_object().is_none_or(|o| o.is_empty());
            if empty || (stype(&node).is_none() && node.get("properties").is_none()) {
                return Some(Value::Object(Default::default()));
            }
            if stype(&node).as_deref() == Some("array") {
                self.err(
                    Code::BadPath,
                    path,
                    at,
                    format!("{} is a list; it has no field '{part}'", walked.join(".")),
                    "use a Table, List or chart to show rows",
                );
                return None;
            }
            let Some(props) = node.get("properties").and_then(Value::as_object) else {
                return Some(Value::Object(Default::default()));
            };
            let Some(next) = props.get(part) else {
                let opts = nearest(part, props.keys().map(String::as_str), 1);
                let fields = props
                    .keys()
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                let hint = opts
                    .first()
                    .map(|o| {
                        let mut w = walked.clone();
                        w.push(o.clone());
                        format!("did you mean {}? ", w.join("."))
                    })
                    .unwrap_or_default();
                let wrong = format!("{} has no field '{part}'", walked.join("."));
                let fix = format!("{hint}fields: {fields}");
                // The sample rows may not show every field of what reading logic gives.
                if is_open(&node) {
                    self.warn(Code::BadPath, path, at, wrong, fix);
                    return Some(Value::Object(Default::default()));
                }
                self.err(Code::BadPath, path, at, wrong, fix);
                return None;
            };
            let next = next.clone();
            node = next;
            walked.push(part.clone());
        }
        Some(node)
    }

    // ---- components

    fn check_comp(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        if self.aborted {
            return;
        }
        self.depth += 1;
        if self.depth > self.lim.depth {
            self.err(
                Code::TooDeep,
                path,
                (e.line, e.col),
                format!("nesting is deeper than {}", self.lim.depth),
                "flatten it: move inner parts to statements of their own and cut a level",
            );
        } else {
            self.check_comp_inner(e, path, ctx);
        }
        self.depth -= 1;
    }

    fn check_comp_inner(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        let ExprKind::Comp(call) = &e.kind else {
            return;
        };
        let cat = self.cat;
        let name = call.name.as_str();
        let at = (e.line, e.col);
        let with_screens = self.screens.is_some();
        let found = cat.component(name).filter(|c| with_screens || !c.screens);
        if found.is_none() {
            if let Some(parts) = self.parts {
                if self.part_use(parts, call, e, path, ctx) {
                    return;
                }
            }
        }
        let Some(spec) = found else {
            let names: Vec<&str> = cat
                .components
                .iter()
                .filter(|c| with_screens || !c.screens)
                .map(|c| c.name.as_str())
                .collect();
            let alias = cat.aliases.get(name).cloned();
            let sug = alias.or_else(|| nearest(name, names.iter().copied(), 1).into_iter().next());
            let mut fix = String::new();
            if let Some(s) = &sug {
                fix.push_str(&format!("use {s}; "));
            }
            fix.push_str(&format!("components: {}", names.join(", ")));
            self.err(
                Code::UnknownComponent,
                path,
                at,
                format!("no component '{name}'"),
                fix,
            );
            return;
        };
        if spec.painted {
            self.nodes += 1;
            if self.nodes > self.lim.nodes {
                self.aborted = true;
                self.err(
                    Code::TooMany,
                    "/",
                    (0, 0),
                    format!(
                        "more than {} components painted; the {} limit is {}",
                        self.lim.nodes,
                        self.kind.as_str(),
                        self.lim.nodes
                    ),
                    "simplify the page",
                );
                return;
            }
        }
        self.class_args(call, path, ctx);
        if self.screen_comp(call, e, path, ctx) {
            return;
        }
        self.placement(spec, e, path, ctx);
        if spec.placement == Some(Placement::NotInRow) && ctx.item.is_some() {
            self.err(
                Code::NestedRows,
                path,
                at,
                format!("{name} inside a row is not in blocks/1"),
                "flatten the data in the snapshot",
            );
            return;
        }
        let sig = spec.signature();
        let mut all: Vec<PropSpec> = spec.props.iter().filter(|p| !p.screens).cloned().collect();
        if spec.painted {
            all.extend(cat.common.iter().cloned());
        }
        // the Section([...]) case: the title is missing, the list is the children
        let placeholder = Expr {
            kind: ExprKind::Str("?".into()),
            line: e.line,
            col: e.col,
        };
        let mut pos: Vec<&Expr> = call.pos.iter().collect();
        if pos.len() == 1
            && matches!(pos[0].kind, ExprKind::List(_))
            && spec.positional.len() >= 2
            && spec.positional[1] == "children"
        {
            let alt = if matches!(name, "Section" | "Tab") {
                " or Column([...]) for no title"
            } else {
                ""
            };
            self.err(
                Code::MissingProp,
                path,
                at,
                format!(
                    "{name} needs '{}' before the children list",
                    spec.positional[0]
                ),
                if name == "Filter" {
                    "write Filter(\"field\", [...])".to_string()
                } else {
                    format!("write {name}(\"Title\", [...]){alt}")
                },
            );
            pos.insert(0, &placeholder);
        }
        // (prop, value, location of the argument)
        let mut given: Vec<(String, &Expr, (u32, u32))> = Vec::new();
        for (i, a) in pos.iter().enumerate() {
            if i >= spec.positional.len() {
                self.err(
                    Code::TooManyArgs,
                    path,
                    (a.line, a.col),
                    format!(
                        "{name} takes {} positional argument(s), found {}",
                        spec.positional.len(),
                        pos.len()
                    ),
                    format!("name the extra ones (key: value). Signature: {sig}"),
                );
                break;
            }
            given.push((spec.positional[i].clone(), a, (a.line, a.col)));
        }
        for n in &call.named {
            let k = n.name.as_str();
            let loc = (n.line, n.col);
            // Checked by `class_args`.
            if self.classes && is_class_arg(k) {
                continue;
            }
            if given.iter().any(|(g, _, _)| g == k) {
                self.err(
                    Code::DuplicateProp,
                    &format!("{path}/{k}"),
                    (n.value.line, n.value.col),
                    format!("'{k}' is given twice"),
                    format!("Signature: {sig}"),
                );
                continue;
            }
            if !all.iter().any(|p| p.name == k) {
                let low = k.to_lowercase();
                let fix = if cat.style_props.contains(&low)
                    || low.ends_with("color")
                    || low.ends_with("colour")
                {
                    if all.iter().any(|p| p.name == "tone") {
                        format!(
                            "no raw colours or CSS outside Html; use tone: {}",
                            cat.tones.join("|")
                        )
                    } else {
                        format!(
                            "{name} has no styling props; layout and colours come from the theme"
                        )
                    }
                } else if matches!(low.as_str(), "format" | "fmt" | "type" | "kind")
                    && matches!(name, "Col" | "Stat" | "Text" | "KeyValue")
                {
                    "format by wrapping the value: money(x), number(x), percent(x), date(x), datetime(x), ago(x)".to_string()
                } else if matches!(
                    low.as_str(),
                    "onclick" | "onpress" | "onsubmit" | "on_click" | "href" | "submit_action"
                ) {
                    "actions use Button(label, \"action_name\") or Form(\"action_name\", [...])"
                        .to_string()
                } else {
                    let opts = nearest(k, all.iter().map(|p| p.name.as_str()), 1);
                    let hint = opts
                        .first()
                        .map(|o| format!("did you mean {o}? "))
                        .unwrap_or_default();
                    format!("{hint}Signature: {sig}")
                };
                self.err(
                    Code::UnknownProp,
                    &format!("{path}/{k}"),
                    loc,
                    format!("{name} has no prop '{k}'"),
                    fix,
                );
                continue;
            }
            given.push((k.to_string(), &n.value, loc));
        }
        for p in &spec.props {
            if p.required && !given.iter().any(|(g, _, _)| *g == p.name) {
                self.err(
                    Code::MissingProp,
                    path,
                    at,
                    format!("{name} needs '{}'", p.name),
                    format!("Signature: {sig}"),
                );
            }
        }
        if let Some((_, _, loc)) = given.iter().find(|(g, _, _)| g == "span") {
            if ctx.parent != "Grid" {
                self.err(
                    Code::NotAllowedHere,
                    &format!("{path}/span"),
                    *loc,
                    "span works only on a direct child of Grid",
                    "remove span, or put this directly inside Grid([...])",
                );
            }
        }
        let is_rows = matches!(name, "Table" | "List");
        let is_chart = matches!(name, "BarChart" | "LineChart" | "PieChart");
        let mut sub = ctx.parent(name);
        match name {
            "Dialog" => sub.in_box = Some("Dialog"),
            "Detail" => sub.in_box = Some("Detail"),
            "Filter" => sub.in_filter = true,
            _ => {}
        }
        // The lists of an outer Filter wait: one in another is refused, but still looked at.
        let outer = (name == "Filter").then(|| self.filtered.replace(Vec::new()));
        for (pn, v, _) in &given {
            let Some(ps) = all.iter().find(|p| p.name == *pn) else {
                continue;
            };
            let p = format!("{path}/{pn}");
            if is_rows && matches!(pn.as_str(), "columns" | "template" | "actions" | "detail") {
                continue;
            }
            if is_chart && pn != "rows" {
                continue;
            }
            if name == "Stat" && matches!(pn.as_str(), "trend" | "trendBy") {
                continue;
            }
            if pn == "when" {
                self.check_expr(v, &PropType::Cond, &p, ctx);
            } else {
                self.check_expr(v, &ps.ty, &p, &sub);
            }
        }
        if (is_rows || is_chart) && given.iter().any(|(g, _, _)| g == "rows") {
            self.row_scope(spec, &given, &all, path, ctx);
        }
        if let Some(outer) = outer {
            let lists = std::mem::replace(&mut self.filtered, outer).unwrap_or_default();
            self.filter(&given, &lists, path, at);
        }
        if name == "Stat" {
            self.trend(&given, path, at, ctx);
        }
        if given.iter().any(|(g, _, _)| g == "actions") {
            self.title_for_actions(name, &given, path, at);
        }
        if is_chart {
            let y = given.iter().find(|(g, _, _)| g == "y").map(|(_, v, _)| *v);
            let names = given
                .iter()
                .find(|(g, _, _)| g == "names")
                .map(|(_, v, _)| *v);
            if let (Some(y), Some(nm)) = (y, names) {
                let n = if let ExprKind::List(items) = &y.kind {
                    items.len()
                } else {
                    1
                };
                if let ExprKind::List(items) = &nm.kind {
                    if items.len() != n {
                        self.err(
                            Code::WrongType,
                            &format!("{path}/names"),
                            (nm.line, nm.col),
                            format!("{} names for {n} series", items.len()),
                            "give one name per series",
                        );
                    }
                }
            }
        }
        if name == "Ask" {
            self.ask_words(&given, path);
        }
        if matches!(name, "Form" | "Button")
            && given.iter().any(|(g, _, _)| g == "action")
            && !self.a_move(name, &given, path, ctx)
        {
            self.note_action(&given, path);
            self.check_action(name, &given, path, ctx);
        }
    }

    /// A `Filter` has at most eight choices, and a list inside with its field (AL-R330, R334).
    fn filter(
        &mut self,
        given: &[(String, &Expr, (u32, u32))],
        lists: &[Rc<Value>],
        path: &str,
        at: (u32, u32),
    ) {
        let get = |k: &str| given.iter().find(|(g, _, _)| g == k).map(|(_, v, _)| *v);
        if let Some(options) = get("options").and_then(|v| self.deref_quiet(v)) {
            if let ExprKind::List(items) = &options.kind {
                if items.len() > MAX_CHOICES {
                    self.err(
                        Code::TooMany,
                        &format!("{path}/options"),
                        (options.line, options.col),
                        format!("{} options; limit {MAX_CHOICES}", items.len()),
                        "keep the most used ones: rows with the others stand under All",
                    );
                }
            }
        }
        if get("children").is_none() {
            return;
        }
        if lists.is_empty() {
            self.err(
                Code::WrongType,
                path,
                at,
                "a Filter needs a Table or a List inside, and has none",
                "put the Table or List that it filters in its children",
            );
            return;
        }
        let Some(field) = get("field").and_then(|v| self.deref_quiet(v)) else {
            return;
        };
        let known = |list: &Rc<Value>| {
            let props = list.get("properties").and_then(Value::as_object);
            props.is_some_and(|props| !props.is_empty())
        };
        let Some(name) = is_str(field) else { return };
        let has = |list: &Rc<Value>| list["properties"].get(name).is_some();
        if lists.iter().all(|list| known(list) && !has(list)) {
            // One list tells it as any unknown field. Several show the fields of them all.
            let all: serde_json::Map<String, Value> = lists
                .iter()
                .filter_map(|list| list["properties"].as_object().cloned())
                .flatten()
                .collect();
            let ctx = Ctx {
                item: Some(Rc::new(serde_json::json!({ "properties": all }))),
                ..Ctx::default()
            };
            self.t_field(field, &format!("{path}/field"), &ctx, false);
        }
    }

    /// The written part of the text and the name of an `Ask` (TD-R51). What the data adds is
    /// checked when the page is drawn, and the button is switched off then.
    fn ask_words(&mut self, given: &[(String, &Expr, (u32, u32))], path: &str) {
        for (prop, max) in [("text", ask::MAX_TEXT), ("name", ask::MAX_NAME)] {
            let Some((_, v, _)) = given.iter().find(|(g, _, _)| g == prop) else {
                continue;
            };
            let Some(v) = self.deref_quiet(v) else {
                continue;
            };
            let (at, words, filled) = match &v.kind {
                ExprKind::Str(s) => {
                    let (words, filled) = ask::written(s);
                    ((v.line, v.col), words, filled)
                }
                ExprKind::Raw(s) => ((v.line, v.col), s.clone(), false),
                _ => continue,
            };
            let fault = match ask::fault(&words, max) {
                // A value may still fill it.
                Some(ask::Fault::Empty) if filled => continue,
                Some(fault) => fault,
                None => continue,
            };
            self.err(
                Code::BadString,
                &format!("{path}/{prop}"),
                at,
                format!("the {prop} of an Ask {}", fault.text(max)),
                "write one short line, such as \"start {item.id}\"",
            );
        }
    }

    /// `trend` and `trendBy` of a `Stat`: a list and its number field, both or neither (AL-R240).
    fn trend(
        &mut self,
        given: &[(String, &Expr, (u32, u32))],
        path: &str,
        at: (u32, u32),
        ctx: &Ctx,
    ) {
        let get = |k: &str| given.iter().find(|(g, _, _)| g == k).map(|(_, v, _)| *v);
        let (rows, by) = match (get("trend"), get("trendBy")) {
            (None, None) => return,
            (Some(rows), Some(by)) => (rows, by),
            (rows, _) => {
                let (has, lacks) = if rows.is_some() {
                    ("trend", "trendBy")
                } else {
                    ("trendBy", "trend")
                };
                self.err(
                    Code::MissingProp,
                    path,
                    at,
                    format!("Stat has '{has}' and needs '{lacks}' too"),
                    "write trend: data.rows, trendBy: \"field\"",
                );
                return;
            }
        };
        let rows_path = format!("{path}/trend");
        if ctx.item.is_some() {
            self.err(
                Code::NestedRows,
                &rows_path,
                (rows.line, rows.col),
                "a trend inside a row is not in blocks/1",
                "leave trend and trendBy out of the row template",
            );
            return;
        }
        self.check_expr(rows, &PropType::Source, &rows_path, ctx);
        let rctx = self.rows_ctx(Some(rows), &rows_path, ctx);
        self.check_expr(by, &PropType::FieldNum, &format!("{path}/trendBy"), &rctx);
    }

    /// `actions` stand beside a title that is there and that does not open a folded part
    /// (AL-R246). A `Page` and a `Section` always have a title.
    fn title_for_actions(
        &mut self,
        name: &str,
        given: &[(String, &Expr, (u32, u32))],
        path: &str,
        at: (u32, u32),
    ) {
        let get = |k: &str| given.iter().find(|(g, _, _)| g == k);
        if name == "Card" && get("title").is_none() {
            self.err(
                Code::MissingProp,
                path,
                at,
                "Card has 'actions' and needs a 'title' for them to stand beside",
                "add title: \"...\"",
            );
        }
        let folds = name == "Section"
            && get("collapsed")
                .and_then(|(_, v, _)| self.deref_quiet(v))
                .is_some_and(|v| matches!(v.kind, ExprKind::Bool(true)));
        if folds {
            let loc = get("actions").map_or(at, |(_, _, loc)| *loc);
            self.err(
                Code::NotAllowedHere,
                &format!("{path}/actions"),
                loc,
                "a collapsed Section has no actions: its title opens it",
                "remove collapsed, or put the buttons in its children",
            );
        }
    }

    fn placement(&mut self, spec: &Component, e: &Expr, path: &str, ctx: &Ctx) {
        let at = (e.line, e.col);
        let name = spec.name.as_str();
        match spec.placement {
            Some(Placement::Root) if path != "/root" => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "Page is only allowed as root",
                    "use Section",
                );
            }
            Some(Placement::Tabs) if ctx.parent != "Tabs" => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "Tab is only allowed inside Tabs([...])",
                    "write Tabs([Tab(\"Label\", [...])])",
                );
            }
            Some(Placement::Menu) if self.kind == Kind::Card => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "Nav is only allowed in an app: a card has no menu",
                    "use Tabs, or publish it as an app",
                );
            }
            Some(Placement::Menu) if ctx.parent != "Page" => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "Nav is only allowed as the only child of Page",
                    "write root = Page(\"Title\", [Nav([...])]), or use Tabs here",
                );
            }
            Some(Placement::Screens) if ctx.parent != "Nav" => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "Screen is only allowed inside Nav([...])",
                    "write Nav([Screen(\"Name\", [...]), Screen(\"Name\", [...])])",
                );
            }
            Some(Placement::Columns) if ctx.parent != "Table.columns" => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "Col is only allowed in Table columns",
                    "write Table(data.rows, [Col(\"Label\", item.x)])",
                );
            }
            Some(Placement::FormField) if !ctx.in_form => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    format!("{name} is only allowed in a Form's fields"),
                    "wrap fields: Form(\"action\", [ ... ])",
                );
            }
            Some(Placement::NotInForm) if ctx.in_form => {
                if name == "Button" {
                    self.err(
                        Code::NotAllowedHere,
                        path,
                        at,
                        "a Button cannot be inside a Form",
                        "the Form has its own submit button (submit: \"Add\")",
                    );
                } else {
                    self.err(
                        Code::NotAllowedHere,
                        path,
                        at,
                        "a Form cannot be inside a Form",
                        "put the second Form beside the first, not inside it",
                    );
                }
            }
            Some(Placement::App) if self.kind == Kind::Card => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    format!("{name} is only allowed in an app: a card opens no chat"),
                    "remove it, or publish the page as an app",
                );
            }
            Some(Placement::PopUp) if self.kind == Kind::Card => {
                self.no_pop_up_in_a_card(name, path, at);
            }
            Some(Placement::PopUp | Placement::Filter) if ctx.in_box.is_some() => {
                let outer = ctx.in_box.unwrap_or_default();
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    format!("a {name} cannot be inside a {outer}"),
                    if name == "Filter" {
                        "put the Filter around a list in the page"
                    } else {
                        "one pop-up opens no other: put its parts here"
                    },
                );
            }
            Some(Placement::PopUp) if name == "Dialog" && ctx.item.is_some() => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "a Dialog cannot be inside a row",
                    "give the Table or List detail: Detail(item.name, [Form(...)]), which each row opens",
                );
            }
            Some(Placement::Filter) if ctx.item.is_some() => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "a Filter cannot be inside a row",
                    "put the Filter around the Table or List",
                );
            }
            Some(Placement::Filter) if ctx.in_filter => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "a Filter cannot be inside a Filter",
                    "put them beside each other, or use search: true on the Table",
                );
            }
            Some(Placement::Detail) if ctx.parent != "detail" => {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    at,
                    "Detail is only allowed as the detail of a Table or a List",
                    "write Table(data.rows, [...], detail: Detail(item.name, [...]))",
                );
            }
            _ => {}
        }
    }

    fn no_pop_up_in_a_card(&mut self, what: &str, path: &str, at: (u32, u32)) {
        self.err(
            Code::NotAllowedHere,
            path,
            at,
            format!("{what} is only allowed in an app: a card opens nothing"),
            "put its parts in the page, or publish it as an app",
        );
    }

    /// The `detail` of a list: what a row opens (AL-R320, R322).
    fn detail(
        &mut self,
        list: &str,
        given: &[(String, &Expr, (u32, u32))],
        detail: (&Expr, (u32, u32)),
        path: &str,
        rctx: &Ctx,
    ) {
        let (v, at) = detail;
        let p = format!("{path}/detail");
        if self.kind == Kind::Card {
            self.no_pop_up_in_a_card("detail", &p, at);
            return;
        }
        if let Some(outer) = rctx.in_box {
            self.err(
                Code::NotAllowedHere,
                &p,
                at,
                format!("a {list} in a {outer} cannot have rows that open"),
                "remove detail, or put the list in the page",
            );
            return;
        }
        self.check_expr(v, &PropType::Detail, &p, &rctx.parent("detail"));
        if list == "Table" {
            self.no_link_first(given, path);
        }
    }

    /// The first cell of a row that opens is a button, so it holds no `Link` (AL-R320).
    fn no_link_first(&mut self, given: &[(String, &Expr, (u32, u32))], path: &str) {
        let columns = given.iter().find(|(g, _, _)| g == "columns");
        let Some(ExprKind::List(columns)) = columns
            .and_then(|(_, v, _)| self.deref_quiet(v))
            .map(|e| &e.kind)
        else {
            return;
        };
        let first = columns.first().and_then(|col| self.deref_quiet(col));
        let Some(ExprKind::Comp(col)) = first.map(|e| &e.kind) else {
            return;
        };
        let named = col.named.iter().find(|n| n.name == "value");
        let value = col.pos.get(1).or_else(|| named.map(|n| &n.value));
        let Some(value) = value.and_then(|v| self.deref_quiet(v)) else {
            return;
        };
        if matches!(&value.kind, ExprKind::Comp(c) if c.name == "Link") {
            self.err(
                Code::NotAllowedHere,
                &format!("{path}/columns/0"),
                (value.line, value.col),
                "the first column opens the row, so it cannot hold a Link",
                "put the Link in the Detail, or in another column",
            );
        }
    }

    /// The scope of a row of `src`: what `item` is in it.
    fn rows_ctx(&mut self, src: Option<&Expr>, path: &str, ctx: &Ctx) -> Ctx {
        let src2 = src.and_then(|s| self.deref_quiet(s));
        let mut item_schema = Value::Object(Default::default());
        if let Some(s2) = src2 {
            if let ExprKind::Path {
                root: PathRoot::Data,
                parts,
            } = &s2.kind
            {
                let src_name = ptxt(PathRoot::Data, parts);
                if self.schema.is_some() {
                    let t = self.resolve(PathRoot::Data, parts, s2, path, ctx);
                    if let Some(t) = t {
                        if stype(&t).as_deref() == Some("array") {
                            item_schema = t.get("items").cloned().unwrap_or(Value::Null);
                            let empty = item_schema.as_object().is_none_or(|o| o.is_empty());
                            if empty {
                                item_schema = Value::Object(Default::default());
                                self.warn(
                                    Code::Unchecked,
                                    path,
                                    (s2.line, s2.col),
                                    format!("{src_name} has no item schema (empty list in the sample?); item.* not checked"),
                                    "",
                                );
                            }
                        }
                    }
                }
            }
        }
        Ctx {
            item: Some(Rc::new(item_schema)),
            ..ctx.clone()
        }
    }

    fn row_scope(
        &mut self,
        spec: &Component,
        given: &[(String, &Expr, (u32, u32))],
        all: &[PropSpec],
        path: &str,
        ctx: &Ctx,
    ) {
        let name = spec.name.as_str();
        let src = given
            .iter()
            .find(|(g, _, _)| g == "rows")
            .map(|(_, v, _)| *v);
        let rctx = self.rows_ctx(src, &format!("{path}/rows"), ctx);
        if let (Some(lists), "Table" | "List", Some(row)) = (&mut self.filtered, name, &rctx.item) {
            lists.push(row.clone());
        }
        for (pn, v, loc) in given {
            let p = format!("{path}/{pn}");
            match pn.as_str() {
                "columns" => self.t_children(
                    v,
                    &p,
                    &rctx.parent("Table.columns"),
                    &["Col"],
                    MAX_COLS,
                    "columns",
                ),
                "actions" => self.t_children(
                    v,
                    &p,
                    &rctx.parent("TableActions"),
                    IN_A_ROW_OF_BUTTONS,
                    MAX_ROW_ACTIONS,
                    "row actions",
                ),
                "detail" => self.detail(name, given, (*v, *loc), path, &rctx),
                "template" => match &v.kind {
                    ExprKind::Ref(_) => {
                        self.check_expr(v, &PropType::Template, &p, &rctx.parent("List"))
                    }
                    ExprKind::Comp(_) => self.check_comp(v, &p, &rctx.parent("List")),
                    _ => self.wrong(v, &p, "one component (the row template)", ""),
                },
                _ if name.ends_with("Chart") && pn != "rows" => {
                    let Some(ps) = all.iter().find(|a| a.name == *pn) else {
                        continue;
                    };
                    if pn == "when" {
                        self.check_expr(v, &PropType::Cond, &p, ctx);
                    } else if matches!(pn.as_str(), "x" | "y" | "label" | "value") {
                        self.check_expr(v, &ps.ty, &p, &rctx);
                    } else {
                        self.check_expr(v, &ps.ty, &p, ctx);
                    }
                }
                _ => {}
            }
        }
    }

    // ---- actions

    /// The manifest entry of an action and the key that holds its input fields: `input` for an
    /// `actions` entry, `values` for an `effects` entry (OA-R5).
    fn action_entry(&self, name: &str) -> Option<(&'a Value, &'static str)> {
        let m = self.manifest?;
        [("actions", "input"), ("effects", "values")]
            .iter()
            .find_map(|(k, fields)| m.get(*k).and_then(|a| a.get(name)).map(|e| (e, *fields)))
    }

    fn action_names(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(m) = self.manifest {
            for k in ["actions", "effects"] {
                if let Some(o) = m.get(k).and_then(Value::as_object) {
                    v.extend(o.keys().cloned());
                }
            }
        }
        v
    }

    /// What a Form or Button says about its action, read as the page is drawn, so also through a
    /// named statement: that it is used, that the page asks before the press (UA-R2 of
    /// agent-apps), and that it sends no rows (UA-R8).
    fn note_action(&mut self, given: &[(String, &Expr, (u32, u32))], path: &str) {
        let get = |k: &str| given.iter().find(|(g, _, _)| g == k).map(|(_, v, _)| *v);
        let Some(an) = get("action") else { return };
        let Some(aname) = self.deref_quiet(an).and_then(is_str).map(str::to_string) else {
            return;
        };
        if !self.used_actions.contains(&aname) {
            self.used_actions.push(aname.clone());
        }
        let confirms = get("confirm")
            .and_then(|c| self.deref_quiet(c))
            .is_some_and(|c| !matches!(c.kind, ExprKind::Null));
        if confirms && !self.confirming_actions.contains(&aname) {
            self.confirming_actions.push(aname.clone());
        }
        let asks = confirms
            || get("tone")
                .and_then(|t| self.deref_quiet(t))
                .is_some_and(|t| is_str(t) == Some("danger"));
        if asks && !self.asking_actions.contains(&aname) {
            self.asking_actions.push(aname.clone());
        }
        let Some((entry, fields_key)) = self.action_entry(&aname) else {
            return;
        };
        let Some(inp) = entry.get(fields_key).and_then(Value::as_object) else {
            return;
        };
        if !inp.values().any(is_list) {
            return;
        }
        let mut sent: Vec<(String, String, (u32, u32))> = Vec::new();
        if let Some(ExprKind::List(items)) = get("fields")
            .and_then(|f| self.deref_quiet(f))
            .map(|f| &f.kind)
        {
            for (i, f) in items.iter().enumerate() {
                let Some(ExprKind::Comp(fc)) = self.deref_quiet(f).map(|f| &f.kind) else {
                    continue;
                };
                let nm = fc
                    .pos
                    .first()
                    .or_else(|| fc.named.iter().find(|n| n.name == "name").map(|n| &n.value));
                let Some(nm) = nm.and_then(|n| self.deref_quiet(n)) else {
                    continue;
                };
                if let Some(fname) = is_str(nm) {
                    let p = format!("{path}/fields/{i}/name");
                    sent.push((fname.to_string(), p, (nm.line, nm.col)));
                }
            }
        }
        if let Some(ExprKind::Map(entries)) = get("values")
            .and_then(|v| self.deref_quiet(v))
            .map(|v| &v.kind)
        {
            for m in entries {
                let p = format!("{path}/values/{}", m.key);
                sent.push((m.key.clone(), p, (m.value.line, m.value.col)));
            }
        }
        for (fname, spec) in inp.iter().filter(|(_, spec)| is_list(spec)) {
            let mut named = false;
            for (_, p, at) in sent.iter().filter(|(n, ..)| n == fname) {
                named = true;
                self.err(
                    Code::FieldType,
                    p,
                    *at,
                    format!("input '{fname}' is a list, and only an agent can send rows"),
                    format!("do not send {fname} from the page"),
                );
            }
            if !named && spec.get("required").and_then(Value::as_bool) == Some(true) {
                self.err(
                    Code::MissingField,
                    &format!("{path}/action"),
                    (an.line, an.col),
                    format!(
                        "action '{aname}' needs rows in '{fname}', and only an agent can send rows"
                    ),
                    "use another action on the page, or take required off the list",
                );
            }
        }
    }

    fn check_action(
        &mut self,
        name: &str,
        given: &[(String, &Expr, (u32, u32))],
        path: &str,
        ctx: &Ctx,
    ) {
        let get = |k: &str| given.iter().find(|(g, _, _)| g == k).map(|(_, v, _)| *v);
        let Some(an) = get("action") else { return };
        let Some(aname) = is_str(an) else { return };
        let aname = aname.to_string();
        let apath = format!("{path}/action");
        let at = (an.line, an.col);
        let Some((entry, fields_key)) = self.action_entry(&aname) else {
            let names = self.action_names();
            let opts = nearest(&aname, names.iter().map(String::as_str), 1);
            let msg = if self.manifest.is_none() {
                format!("action '{aname}' has no page.json to name it")
            } else {
                format!("action '{aname}' is not in page.json")
            };
            let mut fix = String::new();
            if let Some(o) = opts.first() {
                fix.push_str(&format!("did you mean \"{o}\"? "));
            }
            if names.is_empty() {
                fix.push_str("add it to page.json actions");
            } else {
                fix.push_str(&format!("actions: {}", names.join(", ")));
            }
            self.err(Code::UnknownAction, &apath, at, msg, fix);
            return;
        };
        let empty = serde_json::Map::new();
        let inp = entry
            .get(fields_key)
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        enum Src<'e> {
            Field(&'e Call),
            Value(&'e Expr),
        }
        let mut sent: Vec<(String, Src, String, (u32, u32))> = Vec::new();
        if name == "Form" {
            if let Some(fl) = get("fields") {
                if let Some(fl) = self.deref_quiet(fl) {
                    if let ExprKind::List(items) = &fl.kind {
                        for (i, f) in items.iter().enumerate() {
                            let Some(f) = self.deref_quiet(f) else {
                                continue;
                            };
                            let ExprKind::Comp(fc) = &f.kind else {
                                continue;
                            };
                            if !self.cat.field_components.contains(&fc.name) {
                                continue;
                            }
                            let nm = fc.pos.first().or_else(|| {
                                fc.named.iter().find(|n| n.name == "name").map(|n| &n.value)
                            });
                            let Some(nm) = nm else { continue };
                            let Some(fname) = is_str(nm) else { continue };
                            let p = format!("{path}/fields/{i}/name");
                            if sent.iter().any(|(k, ..)| k == fname) {
                                self.err(
                                    Code::DuplicateField,
                                    &p,
                                    (nm.line, nm.col),
                                    format!("field '{fname}' appears twice"),
                                    "send each input once",
                                );
                            }
                            sent.push((fname.to_string(), Src::Field(fc), p, (nm.line, nm.col)));
                        }
                    }
                }
            }
        }
        if let Some(vm) = get("values") {
            if let ExprKind::Map(entries) = &vm.kind {
                for m in entries {
                    let p = format!("{path}/values/{}", m.key);
                    if sent.iter().any(|(k, ..)| *k == m.key) {
                        self.err(
                            Code::DuplicateField,
                            &p,
                            (m.value.line, m.value.col),
                            format!("'{}' is sent twice", m.key),
                            "send each input once",
                        );
                    }
                    sent.push((
                        m.key.clone(),
                        Src::Value(&m.value),
                        p,
                        (m.value.line, m.value.col),
                    ));
                }
            }
        }
        for (fname, src, p, at) in &sent {
            let Some(spec) = inp.get(fname) else {
                let opts = nearest(fname, inp.keys().map(String::as_str), 1);
                let mut fix = String::new();
                if let Some(o) = opts.first() {
                    fix.push_str(&format!("did you mean {o}? "));
                }
                if inp.is_empty() {
                    fix.push_str("the action takes no input");
                } else {
                    fix.push_str(&format!(
                        "inputs: {}",
                        inp.keys().cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
                self.err(
                    Code::FieldNotInAction,
                    p,
                    *at,
                    format!("action '{aname}' has no input '{fname}'"),
                    fix,
                );
                continue;
            };
            // `note_action` has refused it.
            if is_list(spec) {
                continue;
            }
            let want = spec.get("type").and_then(Value::as_str).unwrap_or("");
            match src {
                Src::Field(fc) => {
                    let got: &[&str] = match fc.name.as_str() {
                        "Input" => &["string"],
                        "Number" => &["number", "integer"],
                        "Select" => &["string", "number", "integer"],
                        "Date" => &["date", "string"],
                        _ => &["boolean"],
                    };
                    if !want.is_empty() && !got.contains(&want) {
                        let fix = match want {
                            "string" => "use Input or Select",
                            "number" | "integer" => "use Number",
                            "boolean" => "use Toggle",
                            "date" => "use Date",
                            _ => "",
                        };
                        self.err(
                            Code::FieldType,
                            p,
                            *at,
                            format!("{} sends {} but input '{fname}' is {want}", fc.name, got[0]),
                            fix,
                        );
                    }
                    if fc.name == "Select" {
                        if let Some(en) = spec.get("enum").and_then(Value::as_array) {
                            let opt = fc.pos.get(2).or_else(|| {
                                fc.named
                                    .iter()
                                    .find(|n| n.name == "options")
                                    .map(|n| &n.value)
                            });
                            if let Some(Expr {
                                kind: ExprKind::List(items),
                                ..
                            }) = opt
                            {
                                let bad: Vec<String> = items
                                    .iter()
                                    .filter_map(|it| match &it.kind {
                                        ExprKind::Str(s) => Some(s.clone()),
                                        ExprKind::Num { value, .. } => Some(value.to_string()),
                                        _ => None,
                                    })
                                    .filter(|s| {
                                        !en.iter().any(|v| {
                                            v.as_str()
                                                .map(str::to_string)
                                                .or_else(|| Some(v.to_string()))
                                                .as_deref()
                                                == Some(s.as_str())
                                        })
                                    })
                                    .collect();
                                if !bad.is_empty() {
                                    let allowed = en
                                        .iter()
                                        .map(|v| {
                                            v.as_str()
                                                .map(str::to_string)
                                                .unwrap_or_else(|| v.to_string())
                                        })
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    self.err(
                                        Code::FieldType,
                                        p,
                                        *at,
                                        format!(
                                            "options {bad:?} are not allowed by input '{fname}'"
                                        ),
                                        format!("use only: {allowed}"),
                                    );
                                }
                            }
                        }
                    }
                    if spec.get("required").and_then(Value::as_bool) == Some(true)
                        && fc.name != "Toggle"
                    {
                        let req = fc.named.iter().find(|n| n.name == "required");
                        let ok = req.is_some_and(|n| matches!(n.value.kind, ExprKind::Bool(true)));
                        if !ok {
                            self.warn(
                                Code::NotRequired,
                                p,
                                *at,
                                format!("input '{fname}' is required by page.json"),
                                "add required: true",
                            );
                        }
                    }
                }
                Src::Value(v) => {
                    let compat = |have: &str| {
                        have == want
                            || (want == "number" && have == "integer")
                            || (want == "date" && have == "string")
                    };
                    match &v.kind {
                        ExprKind::Str(_) | ExprKind::Num { .. } | ExprKind::Bool(_) => {
                            let lt = match &v.kind {
                                ExprKind::Str(_) => "string",
                                ExprKind::Num { int: true, .. } => "integer",
                                ExprKind::Num { .. } => "number",
                                _ => "boolean",
                            };
                            if !want.is_empty() && !compat(lt) {
                                self.err(
                                    Code::FieldType,
                                    p,
                                    *at,
                                    format!("value is {lt} but input '{fname}' is {want}"),
                                    "",
                                );
                            }
                        }
                        ExprKind::Path { root, parts } => {
                            let t = self.resolve(*root, parts, v, p, ctx);
                            if let Some(st) = t.and_then(|t| stype(&t)) {
                                if !want.is_empty() && !compat(&st) {
                                    self.err(
                                        Code::FieldType,
                                        p,
                                        *at,
                                        format!(
                                            "{} is {st} but input '{fname}' is {want}",
                                            ptxt(*root, parts)
                                        ),
                                        "",
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        for (fname, spec) in inp {
            if spec.get("required").and_then(Value::as_bool) == Some(true)
                && !is_list(spec)
                && !sent.iter().any(|(k, ..)| k == fname)
            {
                let how = if name == "Form" {
                    format!("add a field named \"{fname}\" or values: {{{fname}: ...}}")
                } else if ctx.item.is_some() {
                    format!("add values: {{{fname}: item.{fname}}}")
                } else {
                    format!("add values: {{{fname}: ...}}")
                };
                self.err(
                    Code::MissingField,
                    &apath,
                    at,
                    format!(
                        "action '{aname}' needs input '{fname}', which this {name} does not send"
                    ),
                    how,
                );
            }
        }
    }
}
