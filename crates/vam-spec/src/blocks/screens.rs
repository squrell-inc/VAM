//! An app with screens (full-apps FA-R243 to FA-R248). Each screen is checked with its frame as
//! one program: the screen's names get a mark that no agent can write, and its lines stand behind
//! the frame's. The limits of a page then count both.

use std::collections::HashSet;

use serde_json::{json, Map, Value};

use super::*;
use crate::app_files::design::is_class_arg;
use crate::app_files::screen_source;
use crate::blocks::model::Program;
use crate::blocks::origin::Origins;
use crate::blocks::own;
use crate::blocks::parse::{parse, parse_blocks};
use crate::blocks::parts::Parts;
use crate::blocks::{app_words, catalog_digest, CheckOptions, Checked, Failed};

/// Before a name of a screen.
const OWN: char = '~';
/// Where the open screen stands.
const SLOT: &str = "screen";
const FRAME_FILE: &str = "app.blocks";
const HERE: [&str; 3] = ["screen", "menu", "back"];

/// What the checker knows of the screens while one of them is checked.
pub(super) struct Screens<'a> {
    /// `screens` of `page.json`.
    pub(super) all: &'a Map<String, Value>,
    /// The lines of the frame: a line after them is one of the screen.
    frame_lines: u32,
    /// Where the other lines lead, once own blocks are put in place.
    origins: Origins,
    /// The questions with `:page`, when the app's files are at hand.
    paged: Option<HashSet<&'a str>>,
    /// Whether the frame's menu has been seen.
    menu: bool,
}

/// Puts the mark before every name that `e` refers to. The screen of a `Go` is no name of a
/// statement.
fn rename(e: &mut Expr, pick: &impl Fn(&str) -> bool) {
    match &mut e.kind {
        ExprKind::Ref(name) if pick(name) => name.insert(0, OWN),
        ExprKind::Fn(c) | ExprKind::Comp(c) => {
            let go = c.name == "Go";
            for (i, a) in c.pos.iter_mut().enumerate() {
                if !(go && i == 1) {
                    rename(a, pick);
                }
            }
            c.named.iter_mut().for_each(|n| rename(&mut n.value, pick));
        }
        ExprKind::List(v) => v.iter_mut().for_each(|x| rename(x, pick)),
        ExprKind::Map(m) => m.iter_mut().for_each(|x| rename(&mut x.value, pick)),
        ExprKind::Op { a, b, .. } => {
            rename(a, pick);
            rename(b, pick);
        }
        ExprKind::Not(a) => rename(a, pick),
        _ => {}
    }
}

fn shift(e: &mut Expr, by: u32) {
    e.line += by;
    match &mut e.kind {
        ExprKind::Fn(c) | ExprKind::Comp(c) => {
            c.pos.iter_mut().for_each(|a| shift(a, by));
            for n in &mut c.named {
                n.line += by;
                shift(&mut n.value, by);
            }
        }
        ExprKind::List(v) => v.iter_mut().for_each(|x| shift(x, by)),
        ExprKind::Map(m) => {
            for entry in m {
                entry.line += by;
                shift(&mut entry.value, by);
            }
        }
        ExprKind::Op { a, b, .. } => {
            shift(a, by);
            shift(b, by);
        }
        ExprKind::Not(a) => shift(a, by),
        _ => {}
    }
}

/// `e` and every expression in it.
fn each<'e>(e: &'e Expr, take: &mut impl FnMut(&'e Expr)) {
    take(e);
    match &e.kind {
        ExprKind::Fn(c) | ExprKind::Comp(c) => {
            c.pos.iter().for_each(|a| each(a, take));
            c.named.iter().for_each(|n| each(&n.value, take));
        }
        ExprKind::List(v) => v.iter().for_each(|x| each(x, take)),
        ExprKind::Map(m) => m.iter().for_each(|x| each(&x.value, take)),
        ExprKind::Op { a, b, .. } => {
            each(a, take);
            each(b, take);
        }
        ExprKind::Not(a) => each(a, take),
        _ => {}
    }
}

/// The screens that the moves of a frame or a screen lead to: each `Go`, and each form `go_...`.
pub fn screen_targets(source: &str) -> Vec<String> {
    let Ok((program, _)) = parse_blocks(&screen_source(source)) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for stmt in &program.stmts {
        targets_of(&stmt.expr, &mut found);
    }
    found
}

/// [`screen_targets`] of one expression, as the body of an own block is.
pub(crate) fn targets_of(expr: &Expr, found: &mut Vec<String>) {
    each(expr, &mut |e| {
        let ExprKind::Comp(c) = &e.kind else { return };
        let named = |k: &str| c.named.iter().find(|n| n.name == k).map(|n| &n.value);
        match c.name.as_str() {
            "Go" => {
                if let Some(ExprKind::Ref(name)) = c.pos.get(1).map(|a| &a.kind) {
                    found.push(name.clone());
                }
            }
            "Form" => {
                let action = c.pos.first().or_else(|| named("action"));
                if let Some(name) = action.and_then(is_str).and_then(|a| a.strip_prefix("go_")) {
                    found.push(name.to_string());
                }
            }
            _ => {}
        }
    });
}

/// A line and a column.
type At = (u32, u32);

/// Where `screen` stands in the frame: how often, and the first place inside a list or a pop-up.
fn slot(frame: &Program) -> (Vec<At>, Option<At>) {
    let mut uses = Vec::new();
    for stmt in &frame.stmts {
        each(&stmt.expr, &mut |e| {
            if matches!(&e.kind, ExprKind::Ref(name) if name == SLOT) {
                uses.push((e.line, e.col));
            }
        });
    }
    let mut seen = HashSet::new();
    let mut boxes: Vec<&Expr> = Vec::new();
    for stmt in &frame.stmts {
        each(&stmt.expr, &mut |e| {
            if matches!(&e.kind, ExprKind::Comp(c) if matches!(
                c.name.as_str(),
                "Table" | "List" | "Form" | "Dialog" | "Menu" | "Detail"
            )) {
                boxes.push(e);
            }
        });
    }
    let mut inside = None;
    while let Some(e) = boxes.pop() {
        each(e, &mut |e| {
            let ExprKind::Ref(name) = &e.kind else { return };
            if name == SLOT {
                inside = inside.or(Some((e.line, e.col)));
            } else if seen.insert(name.as_str()) {
                boxes.extend(
                    frame
                        .stmts
                        .iter()
                        .find(|s| s.name == *name)
                        .map(|s| &s.expr),
                );
            }
        });
    }
    (uses, inside)
}

/// The type of `data.here` while `route` is open.
fn here_schema(route: &Value) -> Value {
    let mut props = json!({
        "screen": {"type": "string"},
        "menu": {"type": "string"},
        "back": {"type": "boolean"},
    });
    for (name, def) in route["values"].as_object().into_iter().flatten() {
        let kind = match def["type"].as_str() {
            Some("date") => "string",
            kind => kind.unwrap_or("string"),
        };
        props[name] = json!({ "type": kind });
    }
    json!({"type": "object", "properties": props})
}

/// `~name` as the agent wrote it.
fn unmarked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if !(c == OWN && chars.peek().is_some_and(char::is_ascii_lowercase)) {
            out.push(c);
        }
    }
    out
}

/// Checks the screen `name` with the frame `frame`, against the `page.json` of an app with
/// screens. Every issue names its file and the line in it. The second value is the actions that
/// the two ask about, which a program with errors has too.
pub fn check_screen(
    frame: &str,
    screen: &str,
    name: &str,
    manifest: &Value,
    opts: &CheckOptions<'_>,
) -> (Result<Checked, Failed>, Vec<String>) {
    let own = opts.app.map_or(&[][..], |app| &app.blocks);
    check_screen_own(frame, screen, name, manifest, opts, own)
}

/// [`check_screen`] with the own blocks, which an open has without the rest of the app's files.
pub(crate) fn check_screen_own(
    frame: &str,
    screen: &str,
    name: &str,
    manifest: &Value,
    opts: &CheckOptions<'_>,
    own: &[crate::app_files::OwnBlock],
) -> (Result<Checked, Failed>, Vec<String>) {
    let file = format!("screens/{name}.blocks");
    let error = |file: &str, code, at: (u32, u32), message: String, fix: &str| {
        let mut issue = Issue::new(Severity::Error, code, "/", at.0, at.1, message, fix);
        issue.file = Some(file.to_string());
        issue
    };
    let failed = |mut issues: Vec<Issue>| {
        if let Some(app) = opts.app {
            issues
                .iter_mut()
                .for_each(|i| app_words::reword(i, Some(app)));
        }
        (Err(Failed { issues, omitted: 0 }), Vec::new())
    };

    let Some(all) = manifest.get("screens").and_then(Value::as_object) else {
        let message = "this app has no screens".to_string();
        return failed(vec![error(&file, Code::NoRoot, (0, 0), message, "")]);
    };
    let cat = match crate::blocks::catalog::catalog() {
        Ok(cat) => cat,
        Err(e) => return failed(vec![error(&file, Code::Syntax, (0, 0), e, "")]),
    };
    let lim = Limits::of(opts.kind);
    let mut issues = Vec::new();
    if frame.len() + screen.len() > lim.bytes {
        let message = format!(
            "the screen and app.blocks are {} bytes; the limit is {}",
            frame.len() + screen.len(),
            lim.bytes
        );
        let fix = "simplify the screen";
        return failed(vec![error(&file, Code::TooMany, (0, 0), message, fix)]);
    }
    let mut read = |file: &str, source: &str| {
        // With own blocks, the statements that make one are no statements of the screen.
        match own.is_empty() {
            true => parse(source),
            false => parse_blocks(source).map(|(program, _)| program),
        }
        .map_err(|e| issues.push(error(file, e.code, (e.line, e.col), e.message, &e.fix)))
        .ok()
    };
    let framed = read(FRAME_FILE, frame);
    let opened = read(&file, &screen_source(screen));
    let (Some(mut framed), Some(mut opened)) = (framed, opened) else {
        return failed(issues);
    };

    // Own blocks are put in place first, so that all below sees the pieces written out.
    let mut origins = None;
    let mut parts = Parts::default();
    let mut part_issues = Vec::new();
    if !own.is_empty() {
        let (blocks, wrong) = crate::blocks::judged_own(cat, own);
        part_issues = wrong;
        let (read, wrong) = Parts::read(&blocks);
        parts = read;
        part_issues.extend(wrong);
        let names = all.keys().map(String::as_str).collect();
        let programs = [(FRAME_FILE, &framed), (file.as_str(), &opened)];
        let named = opts.app.is_some_and(|app| app.design.is_some());
        match own::expand(&blocks, &names, &programs, named) {
            Ok(done) => {
                let mut programs = done.programs.into_iter();
                framed = programs.next().unwrap_or(framed);
                opened = programs.next().unwrap_or(opened);
                origins = Some(done.origins);
            }
            Err(wrong) => {
                issues.extend(part_issues);
                issues.extend(wrong);
                return failed(issues);
            }
        }
    }

    let (uses, inside) = slot(&framed);
    if let Some(stmt) = framed.stmts.iter().find(|s| s.name == SLOT) {
        let message = "`screen` is where the open screen stands".to_string();
        let fix = "give this statement another name";
        issues.push(error(
            FRAME_FILE,
            Code::DuplicateName,
            (stmt.line, stmt.col),
            message,
            fix,
        ));
    } else if let Some(at) = inside {
        let message = "`screen` can't stand in a list, a form or a pop-up".to_string();
        let fix = "put it in the Page";
        issues.push(error(FRAME_FILE, Code::NotAllowedHere, at, message, fix));
    } else if uses.len() != 1 {
        let at = uses.get(1).copied().unwrap_or((0, 0));
        let message = format!("app.blocks uses `screen` {} times", uses.len());
        let fix = "use `screen` once, where the open screen stands";
        issues.push(error(FRAME_FILE, Code::NotAllowedHere, at, message, fix));
    }
    if !opened.stmts.iter().any(|s| s.name == SLOT) {
        let message = "no statement named screen".to_string();
        let fix = "add screen = Column([...])";
        issues.push(error(&file, Code::NoRoot, (0, 0), message, fix));
    }
    if !issues.is_empty() {
        if let Some(origins) = &origins {
            issues = origins.resolve_all(issues);
        }
        return failed(issues);
    }

    let frame_lines = frame.split('\n').count() as u32;
    for stmt in &mut framed.stmts {
        rename(&mut stmt.expr, &|n| n == SLOT);
    }
    for stmt in &mut opened.stmts {
        stmt.name.insert(0, OWN);
        // Put in place, a line of the screen already stands for its file.
        if origins.is_none() {
            stmt.line += frame_lines;
            shift(&mut stmt.expr, frame_lines);
        }
        rename(&mut stmt.expr, &|_| true);
    }
    let mut program = framed;
    program.stmts.append(&mut opened.stmts);

    let mut schema = manifest.get("schema").cloned().unwrap_or_else(|| json!({}));
    let route = all.get(name).cloned().unwrap_or_default();
    schema["properties"]["here"] = here_schema(&route);
    // The drawing needs the titles and values of the routes.
    schema["screens"] = Value::Object(all.clone());

    let mut ck = Checker::new(
        &program.stmts,
        cat,
        opts.kind,
        Some(manifest),
        Some(schema.clone()),
        opts.files,
    );
    ck.lim.actions = crate::app_manifest::MAX_SMALL_ACTIONS;
    ck.classes = true;
    ck.stored = opts.stored;
    ck.designed = opts.app.is_some_and(|app| app.design.is_some());
    ck.parts = Some(&parts);
    ck.screens = Some(Screens {
        all,
        frame_lines,
        origins: origins.clone().unwrap_or_default(),
        // A published screen passed this at its publish, and a drawing has no queries to ask.
        paged: opts.app.filter(|_| !opts.stored).map(|app| {
            let paged = app.questions.iter().filter(|q| q.page.is_some());
            paged.map(|q| q.name.as_str()).collect()
        }),
        menu: false,
    });
    ck.run();
    if !ck.screens.as_ref().is_some_and(|s| s.menu) {
        let fix = format!("add Nav([{name}]) to the Page");
        ck.err(
            Code::MissingProp,
            "/root",
            (0, 0),
            "app.blocks has no menu",
            fix,
        );
        // It is the frame's fault, whatever screen is open.
        if let Some(issue) = ck.issues.last_mut() {
            issue.file = Some(FRAME_FILE.to_string());
        }
    }
    let used = std::mem::take(&mut ck.used_actions);
    let asking = std::mem::take(&mut ck.asking_actions);
    let mut issues = std::mem::take(&mut ck.issues);
    issues.extend(part_issues);
    let expanded = origins.is_some();
    if let Some(origins) = &origins {
        issues = origins.resolve_all(issues);
    }
    for issue in &mut issues {
        if issue.file.is_none() && !expanded && issue.line > frame_lines {
            issue.line -= frame_lines;
            issue.file = Some(file.clone());
        } else if issue.file.is_none() {
            let own = issue.line == 0;
            issue.file = Some(if own {
                file.clone()
            } else {
                FRAME_FILE.to_string()
            });
        }
        for text in [&mut issue.message, &mut issue.fix, &mut issue.path] {
            *text = unmarked(text);
        }
        if let Some(app) = opts.app {
            app_words::reword(issue, Some(app));
        }
    }
    if issues.iter().any(|i| i.severity == Severity::Error) {
        return (Err(Failed { issues, omitted: 0 }), asking);
    }
    let (classes, house_names) = crate::blocks::design_of(&program, &parts, opts.app, true);
    let checked = Checked {
        program,
        kind: opts.kind,
        schema: Some(schema),
        actions: used,
        asking_actions: asking.clone(),
        made_of_files: true,
        asked_first: crate::blocks::marked_ask(manifest),
        approver_actions: crate::blocks::marked_approvers(manifest),
        warnings: issues,
        warnings_omitted: 0,
        origins: origins.unwrap_or_else(|| Origins::of_screen(frame_lines, file.clone())),
        catalog_digest: catalog_digest(),
        parts,
        classes,
        house_names,
        design: None,
        look: Vec::new(),
    };
    (Ok(checked), asking)
}

/// `It takes: id, page.`
fn takes(route: &Value) -> String {
    let names: Vec<&str> = route["values"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, _)| name.as_str())
        .collect();
    if names.is_empty() {
        "it takes no value".to_string()
    } else {
        format!("it takes: {}", names.join(", "))
    }
}

/// Whether a value of the type `have` can be given where `want` is taken.
fn fits(want: &str, have: &str) -> bool {
    want == have || (want == "number" && have == "integer") || (want == "date" && have == "string")
}

fn is_day(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

impl<'a> Checker<'a> {
    fn in_frame(&self, line: u32) -> bool {
        self.screens
            .as_ref()
            .is_some_and(|s| s.origins.in_frame(line).unwrap_or(line <= s.frame_lines))
    }

    /// The frame reads no value of a route (FA-R248).
    pub(super) fn here_ok(&mut self, parts: &[String], e: &Expr, path: &str) -> bool {
        let Some(part) = parts.get(1).filter(|_| parts[0] == "here") else {
            return true;
        };
        if !self.in_frame(e.line) || HERE.contains(&part.as_str()) {
            return true;
        }
        self.err(
            Code::BadPath,
            path,
            (e.line, e.col),
            format!("data.here.{part} is a value of one screen, and app.blocks stands around all"),
            "here read only data.here.screen, data.here.menu and data.here.back",
        );
        false
    }

    /// `Nav`, `Go`, `Back` and `Pages` of an app with screens. False for every other piece.
    pub(super) fn screen_comp(&mut self, call: &Call, e: &Expr, path: &str, ctx: &Ctx) -> bool {
        if self.screens.is_none() || !matches!(call.name.as_str(), "Nav" | "Go" | "Back" | "Pages")
        {
            return false;
        }
        let at = (e.line, e.col);
        let name = call.name.as_str();
        if let Some(when) = call.named.iter().find(|n| n.name == "when") {
            self.check_expr(&when.value, &PropType::Cond, &format!("{path}/when"), ctx);
        }
        if let Some(span) = call.named.iter().find(|n| n.name == "span") {
            if ctx.parent != "Grid" || name == "Nav" {
                self.err(
                    Code::NotAllowedHere,
                    path,
                    (span.line, span.col),
                    "span works only on a direct child of Grid",
                    "remove span, or put this directly inside Grid([...])",
                );
            }
            self.check_expr(
                &span.value,
                &PropType::Int(1, 12),
                &format!("{path}/span"),
                ctx,
            );
        }
        if name != "Nav" && ctx.in_form {
            self.err(
                Code::NotAllowedHere,
                path,
                at,
                format!("a {name} cannot be inside a Form"),
                "put it beside the Form",
            );
        }
        match name {
            "Nav" => self.menu(call, at, path, ctx),
            "Go" => self.go(call, at, path, ctx),
            "Back" => {
                let extra = !call.pos.is_empty()
                    || call
                        .named
                        .iter()
                        .any(|n| n.name != "when" && n.name != "span" && !is_class_arg(&n.name));
                if extra {
                    self.err(
                        Code::UnknownProp,
                        path,
                        at,
                        "Back takes no argument",
                        "write Back()",
                    );
                }
            }
            _ => self.pages(call, at, path, ctx),
        }
        true
    }

    fn pages(&mut self, call: &Call, at: (u32, u32), path: &str, ctx: &Ctx) {
        let rows = match (call.pos.as_slice(), call.named.as_slice()) {
            ([rows], named)
                if named
                    .iter()
                    .all(|n| n.name == "when" || n.name == "span" || is_class_arg(&n.name)) =>
            {
                rows
            }
            _ => {
                return self.err(
                    Code::MissingProp,
                    path,
                    at,
                    "Pages takes one question",
                    "write Pages(data.<question>)",
                )
            }
        };
        if ctx.item.is_some() || self.in_frame(at.0) {
            return self.err(
                Code::NotAllowedHere,
                path,
                at,
                "Pages stands in a screen, beside the list",
                "move it into the screen that shows the list",
            );
        }
        self.check_expr(rows, &PropType::Source, &format!("{path}/rows"), ctx);
        let Some(paged) = self.screens.as_ref().and_then(|s| s.paged.as_ref()) else {
            return;
        };
        let question = match &rows.kind {
            ExprKind::Path {
                root: PathRoot::Data,
                parts,
            } if parts.len() == 1 => Some(parts[0].as_str()),
            _ => None,
        };
        if !question.is_some_and(|q| paged.contains(q)) {
            self.err(
                Code::WrongType,
                &format!("{path}/rows"),
                (rows.line, rows.col),
                "Pages takes a question with `:page`",
                "write `-- name: <question> :page 20` in the queries, and Pages(data.<question>)",
            );
        }
    }

    /// The route of the screen `name`, or the fault that lists the screens.
    pub(super) fn route(&mut self, name: &str, at: (u32, u32), path: &str) -> Option<&'a Value> {
        let all = self.screens.as_ref()?.all;
        if let Some(route) = all.get(name) {
            return Some(route);
        }
        let hint = nearest(name, all.keys().map(String::as_str), 1)
            .first()
            .map(|near| format!("did you mean {near}? "))
            .unwrap_or_default();
        let names: Vec<&str> = all.keys().map(String::as_str).collect();
        self.err(
            Code::UnknownRef,
            path,
            at,
            format!("no screen named '{name}'"),
            format!("{hint}screens: {}", names.join(", ")),
        );
        None
    }

    /// The route's value `key`, or the fault that says what the route takes.
    pub(super) fn route_value(
        &mut self,
        screen: &str,
        route: &'a Value,
        key: &str,
        at: (u32, u32),
        path: &str,
    ) -> Option<&'a str> {
        if let Some(def) = route["values"].get(key) {
            return def["type"].as_str();
        }
        self.err(
            Code::FieldNotInAction,
            path,
            at,
            format!("the screen `{screen}` has no value `{key}`"),
            takes(route),
        );
        None
    }

    fn given_value(&mut self, key: &str, want: &str, v: &Expr, path: &str, ctx: &Ctx) {
        let have = match &v.kind {
            ExprKind::Str(s) | ExprKind::Raw(s) if want == "date" && !is_day(s) => "other text",
            ExprKind::Str(_) | ExprKind::Raw(_) => "string",
            ExprKind::Num { int: true, .. } => "integer",
            ExprKind::Num { .. } => "number",
            ExprKind::Bool(_) => "boolean",
            ExprKind::Path { root, parts } => {
                let Some(found) = self.resolve(*root, parts, v, path, ctx) else {
                    return;
                };
                let Some(kind) = stype(&found) else { return };
                if !fits(want, &kind) {
                    self.wrong_type(
                        key,
                        want,
                        &format!("{} is {kind}", ptxt(*root, parts)),
                        v,
                        path,
                    );
                }
                return;
            }
            _ => {
                return self.wrong(v, path, "a literal or a data path", "");
            }
        };
        if !fits(want, have) {
            self.wrong_type(key, want, &format!("this is {have}"), v, path);
        }
    }

    fn wrong_type(&mut self, key: &str, want: &str, found: &str, v: &Expr, path: &str) {
        self.err(
            Code::FieldType,
            path,
            (v.line, v.col),
            format!("the value `{key}` is {want}, and {found}"),
            "",
        );
    }

    pub(super) fn missing(
        &mut self,
        screen: &str,
        route: &Value,
        sent: &[&str],
        at: (u32, u32),
        path: &str,
    ) {
        for (key, def) in route["values"].as_object().into_iter().flatten() {
            if def.get("default").is_none() && !sent.contains(&key.as_str()) {
                self.err(
                    Code::MissingField,
                    path,
                    at,
                    format!("the screen `{screen}` needs the value `{key}`"),
                    takes(route),
                );
            }
        }
    }

    fn go(&mut self, call: &Call, at: (u32, u32), path: &str, ctx: &Ctx) {
        let [label, to] = call.pos.as_slice() else {
            return self.err(
                Code::MissingProp,
                path,
                at,
                "Go needs a label and a screen",
                "write Go(\"Open\", person, id: item.id)",
            );
        };
        self.check_expr(label, &PropType::Text, &format!("{path}/label"), ctx);
        let ExprKind::Ref(screen) = &to.kind else {
            return self.wrong(to, &format!("{path}/screen"), "the name of a screen", "");
        };
        let screen = screen.trim_start_matches(OWN);
        let Some(route) = self.route(screen, (to.line, to.col), path) else {
            return;
        };
        let mut sent = Vec::new();
        for n in &call.named {
            let p = format!("{path}/{}", n.name);
            match n.name.as_str() {
                "when" | "span" => {}
                extra if is_class_arg(extra) => {}
                "icon" => self.check_expr(&n.value, &PropType::Icon, &p, ctx),
                "quiet" => self.check_expr(&n.value, &PropType::Bool, &p, ctx),
                key => {
                    sent.push(key);
                    let loc = (n.line, n.col);
                    if let Some(want) = self.route_value(screen, route, key, loc, &p) {
                        self.given_value(key, want, &n.value, &p, ctx);
                    }
                }
            }
        }
        self.missing(screen, route, &sent, at, path);
    }

    /// A `Form("go_<screen>")` is a move and no press (FA-R246, FA-R247). False for any other
    /// `Form` or `Button`.
    pub(super) fn a_move(
        &mut self,
        name: &str,
        given: &[(String, &Expr, (u32, u32))],
        path: &str,
        ctx: &Ctx,
    ) -> bool {
        if self.screens.is_none() || name != "Form" {
            return false;
        }
        let get = |k: &str| given.iter().find(|(g, _, _)| g == k);
        let Some(&(_, action, _)) = get("action") else {
            return false;
        };
        let Some(screen) = is_str(action).and_then(|a| a.strip_prefix("go_")) else {
            return false;
        };
        for prop in ["confirm", "tone"] {
            if let Some((_, _, loc)) = get(prop) {
                self.err(
                    Code::UnknownProp,
                    &format!("{path}/{prop}"),
                    *loc,
                    format!("a move has no `{prop}`: it changes nothing"),
                    format!("take `{prop}` off"),
                );
            }
        }
        let at = (action.line, action.col);
        let Some(route) = self.route(screen, at, path) else {
            return true;
        };
        let mut sent: Vec<&str> = Vec::new();
        let fields = get("fields").and_then(|(_, v, _)| self.deref_quiet(v));
        if let Some(ExprKind::List(items)) = fields.map(|f| &f.kind) {
            for (i, item) in items.iter().enumerate() {
                let Some(ExprKind::Comp(field)) = self.deref_quiet(item).map(|f| &f.kind) else {
                    continue;
                };
                let named = field.named.iter().find(|n| n.name == "name");
                let Some(key) = field.pos.first().or_else(|| named.map(|n| &n.value)) else {
                    continue;
                };
                let Some(key_text) = is_str(key) else {
                    continue;
                };
                if !self.cat.field_components.contains(&field.name) {
                    continue;
                }
                let p = format!("{path}/fields/{i}/name");
                let loc = (key.line, key.col);
                sent.push(key_text);
                let Some(want) = self.route_value(screen, route, key_text, loc, &p) else {
                    continue;
                };
                let got: &[&str] = match field.name.as_str() {
                    "Input" => &["string"],
                    "Number" => &["number", "integer"],
                    "Select" => &["string", "number", "integer"],
                    "Date" => &["date", "string"],
                    _ => &["boolean"],
                };
                if !got.contains(&want) {
                    let found = format!("{} sends {}", field.name, got[0]);
                    self.wrong_type(key_text, want, &found, key, &p);
                }
            }
        }
        let values = get("values").map(|(_, v, _)| *v);
        if let Some(ExprKind::Map(entries)) = values.map(|v| &v.kind) {
            for entry in entries {
                let p = format!("{path}/values/{}", entry.key);
                let loc = (entry.value.line, entry.value.col);
                sent.push(&entry.key);
                if let Some(want) = self.route_value(screen, route, &entry.key, loc, &p) {
                    self.given_value(&entry.key, want, &entry.value, &p, ctx);
                }
            }
        }
        self.missing(screen, route, &sent, at, path);
        true
    }

    /// The screens that a `Nav` names, through named lists.
    fn entries(
        &mut self,
        e: &Expr,
        path: &str,
        depth: usize,
        found: &mut Vec<(String, (u32, u32))>,
    ) {
        if found.len() > MAX_SCREENS {
            return;
        }
        match &e.kind {
            ExprKind::List(items) => {
                for (i, item) in items.iter().enumerate() {
                    self.entries(item, &format!("{path}/{i}"), depth + 1, found);
                }
            }
            ExprKind::Ref(name) => {
                let known = |s: &Screens<'_>| s.all.contains_key(name);
                if self.screens.as_ref().is_some_and(known) {
                    found.push((name.clone(), (e.line, e.col)));
                } else if let Some(stmt) = self.by_name.get(name.as_str()).copied() {
                    if depth < 8 && self.reached.insert(name.clone()) {
                        self.entries(&stmt.expr, path, depth + 1, found);
                    }
                } else {
                    self.route(name, (e.line, e.col), path);
                }
            }
            ExprKind::Comp(c) if c.name == "Screen" => self.err(
                Code::NotAllowedHere,
                path,
                (e.line, e.col),
                "a Nav of this app names its screens",
                "write Nav([people]), and put the screen in screens/people.blocks, which starts \
                 with `route people() \"People\"`",
            ),
            _ => self.wrong(
                e,
                path,
                "the name of a screen",
                "write Nav([people, notes])",
            ),
        }
    }

    fn menu(&mut self, call: &Call, at: (u32, u32), path: &str, ctx: &Ctx) {
        let placed = ctx.parent == "Page"
            || (matches!(ctx.parent.as_str(), "Row" | "Column") && ctx.grand == "Page");
        let second = self.screens.as_ref().is_some_and(|s| s.menu);
        if !self.in_frame(at.0) || second || !placed {
            let message = if !self.in_frame(at.0) {
                "a Nav stands in app.blocks, not in a screen"
            } else if second {
                "an app has one Nav"
            } else {
                "a Nav stands in the Page, or in a Row or Column there"
            };
            let fix = "keep one Nav([...]) in the Page of app.blocks";
            self.err(Code::NotAllowedHere, path, at, message, fix);
        }
        // The names in a screen are its own, so there is no screen to look up.
        if !self.in_frame(at.0) {
            return;
        }
        if let Some(screens) = &mut self.screens {
            screens.menu = true;
        }
        let allowed = ["icons", "counts", "when", "span"];
        for n in &call.named {
            if !allowed.contains(&n.name.as_str()) && !is_class_arg(&n.name) {
                self.err(
                    Code::UnknownProp,
                    &format!("{path}/{}", n.name),
                    (n.line, n.col),
                    format!("Nav has no prop '{}'", n.name),
                    "write Nav([people, notes], icons: {...}, counts: {...})",
                );
            }
        }
        let [list] = call.pos.as_slice() else {
            return self.err(
                Code::MissingProp,
                path,
                at,
                "Nav takes one list of screens",
                "write Nav([people, notes])",
            );
        };
        let before = self.issues.len();
        let mut found = Vec::new();
        self.entries(list, &format!("{path}/screens"), 0, &mut found);
        if found.len() > MAX_SCREENS || (found.is_empty() && self.issues.len() == before) {
            self.err(
                Code::TooMany,
                path,
                at,
                format!("a Nav holds 1 to {MAX_SCREENS} screens"),
                "name fewer screens, and reach the others with Go",
            );
        }
        let all = self.screens.as_ref().map(|s| s.all);
        let mut names: Vec<&str> = Vec::new();
        for (screen, loc) in &found {
            if names.contains(&screen.as_str()) {
                self.err(
                    Code::DuplicateName,
                    path,
                    *loc,
                    format!("the screen `{screen}` is in the menu twice"),
                    "name it once",
                );
                continue;
            }
            names.push(screen);
            let route = all.and_then(|all| all.get(screen));
            for (key, def) in route
                .and_then(|r| r["values"].as_object())
                .into_iter()
                .flatten()
            {
                if def.get("default").is_none() {
                    self.err(
                        Code::MissingField,
                        path,
                        *loc,
                        format!(
                            "the screen `{screen}` is in the menu, and its value `{key}` has no \
                             default"
                        ),
                        "give every value of its route a default, or reach it with Go",
                    );
                }
            }
        }
        for prop in ["icons", "counts"] {
            let Some(n) = call.named.iter().find(|n| n.name == prop) else {
                continue;
            };
            let p = format!("{path}/{prop}");
            let Some(map) = self.deref(&n.value, &p).map(|(e, ..)| e) else {
                continue;
            };
            let ExprKind::Map(entries) = &map.kind else {
                self.wrong(map, &p, "a map {screen: value}", "");
                continue;
            };
            for entry in entries {
                if !names.contains(&entry.key.as_str()) {
                    self.err(
                        Code::UnknownRef,
                        &p,
                        (entry.value.line, entry.value.col),
                        format!("`{}` is no screen of the menu", entry.key),
                        format!("the menu has: {}", names.join(", ")),
                    );
                }
                let value = &entry.value;
                if prop == "icons" {
                    self.check_expr(value, &PropType::Icon, &p, ctx);
                } else {
                    self.check_expr(value, &PropType::Num, &p, ctx);
                }
            }
        }
    }
}
