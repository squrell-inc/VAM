//! Own blocks put in place (full-apps FA-R311 to FA-R315): each use becomes the body of its block,
//! on the read program, so that what follows sees the pieces written out.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::issue::{Code, Issue, Severity};
use super::model::{Call, Expr, ExprKind, MapEntry, Named, PathRoot, Program, Stmt};
use super::origin::{Origins, Site};
use super::parse::parse_inner_in;
use crate::app_files::design::{made_small, USE_CLASS, USE_NAME};
use crate::app_files::{Body, OwnBlock};

/// Most uses on one screen with its frame, and most of them inside each other (FA-R313).
pub const MAX_USES: usize = 300;
pub const MAX_USE_DEPTH: usize = 8;
/// Most pieces that uses may make, as many as a page may paint. Then what uses may put in place,
/// written in a block or copied by a parameter.
const MAX_PIECES: usize = 2000;
const MAX_VALUES: usize = 100_000;
const MAX_TEXT_BYTES: usize = 512 * 1024;
/// Far more than are ever returned.
const MAX_FAULTS: usize = 1000;
/// The pieces whose arguments after the rows may read `item`.
pub(crate) const LISTS: [&str; 5] = ["Table", "List", "BarChart", "LineChart", "PieChart"];
/// The arguments that are written out in the block: piece, place, name.
const WRITTEN: [(&str, usize, &str); 4] = [
    ("Form", 0, "action"),
    ("Button", 1, "action"),
    ("Go", 1, "screen"),
    ("Nav", 0, "screens"),
];

/// The programs with every use put in place, and where their lines lead.
#[derive(Debug, Default)]
pub(crate) struct Expanded {
    pub programs: Vec<Program>,
    /// Read by the page check only, which the core does not have.
    #[cfg_attr(not(feature = "blocks"), allow(dead_code))]
    pub origins: Origins,
}

/// Puts `blocks` in place in the programs of one screen: the frame, and the screen. The limits
/// count over all of them. `screens` are the names of the app's screens. An HTML part stays a use.
/// The error names file and line of each fault.
pub(crate) fn expand(
    blocks: &[&OwnBlock],
    screens: &HashSet<&str>,
    programs: &[(&str, &Program)],
    named: bool,
) -> Result<Expanded, Vec<Issue>> {
    let mut walk = Walk {
        blocks: blocks.iter().map(|b| (b.name.as_str(), *b)).collect(),
        screens,
        origins: Origins::default(),
        issues: Vec::new(),
        uses: 0,
        pieces: 0,
        values: 0,
        text: 0,
        stopped: false,
        named,
        in_class: false,
    };
    let mut done = Vec::new();
    for (file, program) in programs {
        walk.origins.from_frame = *file == "app.blocks";
        let scope = Scope {
            file,
            binds: Rc::default(),
            params: &[],
            used: None,
            own: false,
            in_list: false,
            depth: 0,
        };
        let stmts = program
            .stmts
            .iter()
            .map(|stmt| Stmt {
                name: stmt.name.clone(),
                line: walk.origins.line(file, None, stmt.line),
                col: stmt.col,
                expr: walk.expr(&stmt.expr, &scope),
            })
            .collect();
        done.push(Program { stmts });
    }
    if walk.issues.is_empty() {
        return Ok(Expanded {
            programs: done,
            origins: walk.origins,
        });
    }
    Err(walk.origins.resolve_all(walk.issues))
}

/// The own blocks that use themselves, also over others (FA-R313): one of each circle.
pub(crate) fn circles(blocks: &[OwnBlock]) -> Vec<&OwnBlock> {
    let by_name: HashMap<&str, &OwnBlock> = blocks.iter().map(|b| (b.name.as_str(), b)).collect();
    let mut done = HashSet::new();
    let mut found = Vec::new();
    for block in blocks {
        follow(block, &by_name, &mut Vec::new(), &mut done, &mut found);
    }
    found
}

fn follow<'a>(
    block: &'a OwnBlock,
    by_name: &HashMap<&str, &'a OwnBlock>,
    path: &mut Vec<&'a str>,
    done: &mut HashSet<&'a str>,
    found: &mut Vec<&'a OwnBlock>,
) {
    if path.contains(&block.name.as_str()) {
        found.push(block);
        return;
    }
    if !done.insert(&block.name) {
        return;
    }
    path.push(&block.name);
    if let Body::Blocks(body) = &block.body {
        for name in pieces(body) {
            if let Some(next) = by_name.get(name) {
                follow(next, by_name, path, done, found);
            }
        }
    }
    path.pop();
}

/// The names of the pieces of `expr`.
pub(crate) fn pieces(expr: &Expr) -> Vec<&str> {
    let mut names = Vec::new();
    let mut open = vec![expr];
    while let Some(expr) = open.pop() {
        if let ExprKind::Comp(call) = &expr.kind {
            names.push(call.name.as_str());
        }
        open.extend(inner(expr));
    }
    names
}

/// The bytes of the names and texts that one node holds itself.
fn weight(expr: &Expr) -> usize {
    match &expr.kind {
        ExprKind::Str(text) | ExprKind::Raw(text) | ExprKind::Ref(text) => text.len(),
        ExprKind::Map(entries) => entries.iter().map(|e| e.key.len()).sum(),
        ExprKind::Comp(call) | ExprKind::Fn(call) => {
            call.name.len() + call.named.iter().map(|a| a.name.len()).sum::<usize>()
        }
        ExprKind::Path { parts, .. } => parts.iter().map(String::len).sum(),
        _ => 0,
    }
}

/// What an expression is made of, without the slots of texts.
fn inner(expr: &Expr) -> Vec<&Expr> {
    match &expr.kind {
        ExprKind::List(items) => items.iter().collect(),
        ExprKind::Map(entries) => entries.iter().map(|e| &e.value).collect(),
        ExprKind::Comp(call) | ExprKind::Fn(call) => call
            .pos
            .iter()
            .chain(call.named.iter().map(|a| &a.value))
            .collect(),
        ExprKind::Op { a, b, .. } => vec![a, b],
        ExprKind::Not(one) => vec![one],
        _ => Vec::new(),
    }
}

/// The `{...}` of a text: where each starts and ends, braces included.
fn slots(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], bytes.get(at + 1)) {
            (b'{', Some(b'{')) | (b'}', Some(b'}')) => at += 2,
            (b'{', _) => match text[at + 1..].find('}') {
                Some(len) => {
                    found.push((at, at + len + 2));
                    at += len + 2;
                }
                None => break,
            },
            _ => at += 1,
        }
    }
    found
}

fn head(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// Whether `expr` names one of `params`, also in a text.
fn names_one(expr: &Expr, params: &[String]) -> bool {
    match &expr.kind {
        ExprKind::Ref(name) => params.iter().any(|p| p == head(name)),
        ExprKind::Str(text) => slots(text).into_iter().any(|(from, to)| {
            parse_inner_in(&text[from + 1..to - 1], params).is_ok_and(|e| names_one(&e, params))
        }),
        _ => inner(expr).into_iter().any(|e| names_one(e, params)),
    }
}

/// Whether `expr` reads `item`, also in a text.
fn reads_item(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Path {
            root: PathRoot::Item,
            ..
        } => true,
        ExprKind::Str(text) => slots(text).into_iter().any(|(from, to)| {
            parse_inner_in(&text[from + 1..to - 1], &[]).is_ok_and(|e| reads_item(&e))
        }),
        _ => inner(expr).into_iter().any(reads_item),
    }
}

/// Sets the line of a value and of what it is made of; pieces and lists keep the lines that
/// their parts were written on.
fn put_at(expr: &mut Expr, line: u32, col: u32) {
    expr.line = line;
    expr.col = col;
    match &mut expr.kind {
        ExprKind::Fn(call) => {
            call.pos.iter_mut().for_each(|e| put_at(e, line, col));
            call.named
                .iter_mut()
                .for_each(|a| put_at(&mut a.value, line, col));
        }
        ExprKind::Op { a, b, .. } => {
            put_at(a, line, col);
            put_at(b, line, col);
        }
        ExprKind::Not(one) => put_at(one, line, col),
        _ => {}
    }
}

fn number(value: f64, int: bool) -> String {
    if int {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// A value as it is written inside `{...}`, or `None` when it can't stand there.
fn written(expr: &Expr) -> Option<String> {
    Some(match &expr.kind {
        ExprKind::Path { root, parts } => {
            let mut path = root.as_str().to_string();
            for part in parts {
                path.push('.');
                path.push_str(part);
            }
            path
        }
        ExprKind::Num { value, int } => number(*value, *int),
        ExprKind::Str(text) if !text.contains(['{', '}', '\n']) => {
            format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
        }
        ExprKind::Bool(value) => value.to_string(),
        ExprKind::Null => "null".to_string(),
        ExprKind::Fn(call) if call.named.is_empty() => {
            let args: Option<Vec<String>> = call.pos.iter().map(written).collect();
            format!("{}({})", call.name, args?.join(", "))
        }
        _ => return None,
    })
}

struct Scope<'a> {
    /// The file that the expression is written in.
    file: &'a str,
    /// Shared: a scope is made for each argument.
    binds: Rc<HashMap<&'a str, Expr>>,
    params: &'a [String],
    /// The use that led here.
    used: Option<Site>,
    /// In the body of an own block.
    own: bool,
    in_list: bool,
    depth: usize,
}

struct Walk<'a> {
    blocks: HashMap<&'a str, &'a OwnBlock>,
    screens: &'a HashSet<&'a str>,
    origins: Origins,
    issues: Vec<Issue>,
    uses: usize,
    pieces: usize,
    values: usize,
    text: usize,
    /// A limit is reached: nothing more is made, so a small file can't grow without end.
    stopped: bool,
    /// Each use leaves the name of its block on what it makes, for the app's design
    /// (full-apps FA-R330).
    named: bool,
    /// Inside a `class:`, where what is filled in is made small.
    in_class: bool,
}

impl<'a> Walk<'a> {
    fn fault(
        &mut self,
        code: Code,
        sc: &Scope<'_>,
        at: (u32, u32),
        wrong: impl Into<String>,
        fix: impl Into<String>,
    ) {
        if self.stopped {
            return;
        }
        let line = self.origins.line(sc.file, sc.used.as_ref(), at.0);
        let issue = Issue::new(Severity::Error, code, "/", line, at.1, wrong, fix);
        self.issues.push(issue);
        self.stopped = self.issues.len() >= MAX_FAULTS;
    }

    fn limit(&mut self, sc: &Scope<'_>, at: (u32, u32), wrong: String) {
        self.fault(Code::TooMany, sc, at, wrong, "Use fewer own blocks.");
        self.stopped = true;
    }

    /// Counts a copy that a parameter makes.
    fn count(&mut self, value: &Expr, sc: &Scope<'_>, at: (u32, u32)) {
        let mut open = vec![value];
        while let Some(expr) = open.pop() {
            self.values += 1;
            self.text += weight(expr);
            if matches!(expr.kind, ExprKind::Comp(_)) {
                self.pieces += 1;
            }
            if self.values > MAX_VALUES || self.pieces > MAX_PIECES {
                break;
            }
            open.extend(inner(expr));
        }
        self.check_size(sc, at);
    }

    fn check_size(&mut self, sc: &Scope<'_>, at: (u32, u32)) {
        if self.pieces > MAX_PIECES {
            let wrong = format!("own blocks make more than {MAX_PIECES} pieces");
            self.limit(sc, at, wrong);
        } else if self.values > MAX_VALUES || self.text > MAX_TEXT_BYTES {
            self.limit(sc, at, "own blocks copy too much".to_string());
        }
    }

    fn expr(&mut self, e: &Expr, sc: &Scope<'_>) -> Expr {
        let col = e.col;
        let line = self.origins.line(sc.file, None, e.line);
        let made = |kind| Expr { kind, line, col };
        // Every node of a body counts, literals too, before it is made.
        if sc.own && !self.stopped {
            self.values += 1;
            self.text += weight(e);
            self.check_size(sc, (e.line, e.col));
        }
        if self.stopped {
            return made(ExprKind::Null);
        }
        match &e.kind {
            ExprKind::Ref(name) if sc.own && sc.params.iter().any(|p| p == head(name)) => {
                self.given(name, e, sc)
            }
            ExprKind::Str(text) if sc.own && names_one(e, sc.params) => {
                let filled = self.fill(text, e, sc);
                let used = sc.used.as_ref();
                Expr {
                    kind: ExprKind::Str(filled),
                    line: self.origins.line(sc.file, used, e.line),
                    col,
                }
            }
            ExprKind::Comp(call) if self.blocks.contains_key(call.name.as_str()) => {
                self.use_block(call, e, sc)
            }
            ExprKind::Comp(call) => made(ExprKind::Comp(self.piece(call, e, sc))),
            ExprKind::Fn(call) => made(ExprKind::Fn(Call {
                name: call.name.clone(),
                pos: call.pos.iter().map(|a| self.expr(a, sc)).collect(),
                named: call.named.iter().map(|a| self.named(a, sc)).collect(),
            })),
            ExprKind::List(items) => made(ExprKind::List(
                items.iter().map(|item| self.expr(item, sc)).collect(),
            )),
            ExprKind::Map(entries) => {
                let done = entries
                    .iter()
                    .map(|from| MapEntry {
                        key: from.key.clone(),
                        value: self.expr(&from.value, sc),
                        line: self.origins.line(sc.file, None, from.line),
                        col: from.col,
                    })
                    .collect();
                made(ExprKind::Map(done))
            }
            ExprKind::Op { op, a, b } => made(ExprKind::Op {
                op: op.clone(),
                a: Box::new(self.expr(a, sc)),
                b: Box::new(self.expr(b, sc)),
            }),
            ExprKind::Not(one) => made(ExprKind::Not(Box::new(self.expr(one, sc)))),
            other => made(other.clone()),
        }
    }

    fn named(&mut self, arg: &Named, sc: &Scope<'_>) -> Named {
        let outer = self.in_class;
        self.in_class |= arg.name == "class";
        let made = Named {
            name: arg.name.clone(),
            line: self.origins.line(sc.file, None, arg.line),
            col: arg.col,
            value: self.expr(&arg.value, sc),
        };
        self.in_class = outer;
        made
    }

    /// A piece of VAM, or an HTML part.
    fn piece(&mut self, call: &Call, e: &Expr, sc: &Scope<'_>) -> Call {
        let name = call.name.as_str();
        if sc.own {
            self.pieces += 1;
            self.check_size(sc, (e.line, e.col));
        }
        let list = LISTS.contains(&name);
        let mut pos = Vec::new();
        for (at, arg) in call.pos.iter().enumerate() {
            let written = WRITTEN.iter().any(|w| w.0 == name && w.1 == at);
            let inside = sc.in_list || (list && at > 0);
            pos.push(self.argument(name, written, inside, arg, sc));
        }
        let mut named = Vec::new();
        for arg in &call.named {
            let written = WRITTEN.iter().any(|w| w.0 == name && w.2 == arg.name);
            let inside = sc.in_list || (list && arg.name != "rows");
            let outer = self.in_class;
            self.in_class |= arg.name == "class";
            named.push(Named {
                name: arg.name.clone(),
                line: self.origins.line(sc.file, None, arg.line),
                col: arg.col,
                value: self.argument(name, written, inside, &arg.value, sc),
            });
            self.in_class = outer;
        }
        Call {
            name: call.name.clone(),
            pos,
            named,
        }
    }

    fn argument(
        &mut self,
        piece: &str,
        written: bool,
        in_list: bool,
        arg: &Expr,
        sc: &Scope<'_>,
    ) -> Expr {
        // `Go("Open", person)` names a screen, also when a parameter has that name.
        let screen = piece == "Go"
            && matches!(&arg.kind, ExprKind::Ref(n) if self.screens.contains(n.as_str()) && !sc.params.contains(n));
        if sc.own && !screen && (written || piece == "Html") && names_one(arg, sc.params) {
            let (wrong, fix) = if piece == "Html" {
                (
                    "a parameter can't go into the text of `Html`",
                    "Write the HTML out, or make an HTML part.",
                )
            } else {
                (
                    "a parameter can't name an action or a screen",
                    "Write the name out in the block.",
                )
            };
            self.fault(Code::BadName, sc, (arg.line, arg.col), wrong, fix);
            // The app is refused: nothing of it is needed.
            return Expr {
                kind: ExprKind::Null,
                line: arg.line,
                col: arg.col,
            };
        }
        let scope = Scope {
            file: sc.file,
            binds: Rc::clone(&sc.binds),
            params: sc.params,
            used: sc.used.clone(),
            own: sc.own,
            in_list,
            depth: sc.depth,
        };
        self.expr(arg, &scope)
    }

    /// The value of the parameter that `name` starts with, gone on by the rest of `name`.
    fn value(&mut self, name: &str, e: &Expr, sc: &Scope<'_>) -> Option<Expr> {
        let mut parts = name.split('.');
        let param = parts.next().unwrap_or_default();
        let given = sc.binds.get(param)?;
        self.count(given, sc, (e.line, e.col));
        if self.stopped {
            return None;
        }
        let mut value = given.clone();
        let rest: Vec<String> = parts.map(str::to_string).collect();
        if !rest.is_empty() {
            let ExprKind::Path { parts, .. } = &mut value.kind else {
                let wrong = format!("`{name}` goes on from a path, and `{param}` is no path here");
                let fix = "Give it a path, such as `item` or `data.person`.";
                self.fault(Code::BadPath, sc, (e.line, e.col), wrong, fix);
                return None;
            };
            self.text += rest.iter().map(String::len).sum::<usize>();
            parts.extend(rest);
            self.check_size(sc, (e.line, e.col));
        }
        if sc.in_list && reads_item(&value) {
            let wrong = format!("`{param}` is a row of the place of use, and is used in a list");
            let fix = "Use the parameter outside the list of the block.";
            self.fault(Code::ItemOutsideRows, sc, (e.line, e.col), wrong, fix);
            return None;
        }
        Some(value)
    }

    fn given(&mut self, name: &str, e: &Expr, sc: &Scope<'_>) -> Expr {
        let Some(mut value) = self.value(name, e, sc) else {
            return Expr {
                kind: ExprKind::Null,
                line: self.origins.line(sc.file, None, e.line),
                col: e.col,
            };
        };
        if !matches!(value.kind, ExprKind::Comp(_) | ExprKind::List(_)) {
            let used = self.origins.used(value.line).or_else(|| sc.used.clone());
            let line = self.origins.line(sc.file, used.as_ref(), e.line);
            put_at(&mut value, line, e.col);
        }
        value
    }

    /// A text with the slots that name a parameter filled in.
    fn fill(&mut self, text: &str, e: &Expr, sc: &Scope<'_>) -> String {
        let mut done = String::new();
        let mut from = 0;
        for (start, end) in slots(text) {
            let slot = &text[start + 1..end - 1];
            let Ok(expr) = parse_inner_in(slot, sc.params) else {
                continue;
            };
            if !names_one(&expr, sc.params) {
                continue;
            }
            let Some(filled) = self.slot(&expr, e, sc) else {
                continue;
            };
            done.push_str(&text[from..start]);
            // A `{...}` that stays is made small when the page is drawn.
            if self.in_class && !filled.contains('{') {
                done.push_str(&made_small(&filled));
            } else {
                done.push_str(&filled);
            }
            from = end;
            if done.len() > MAX_TEXT_BYTES {
                break;
            }
        }
        done.push_str(&text[from..]);
        self.text += done.len();
        self.check_size(sc, (e.line, e.col));
        done
    }

    /// What takes the place of one `{...}`.
    fn slot(&mut self, expr: &Expr, e: &Expr, sc: &Scope<'_>) -> Option<String> {
        let filled = match &expr.kind {
            ExprKind::Ref(name) => match self.value(name, e, sc)?.kind {
                // Already in the form of a text of blocks, its own slots and `{{` with it.
                ExprKind::Str(text) => Some(text),
                ExprKind::Raw(text) => Some(text.replace('{', "{{").replace('}', "}}")),
                ExprKind::Num { value, int } => Some(number(value, int)),
                ExprKind::Bool(value) => Some(value.to_string()),
                ExprKind::Null => Some(String::new()),
                kind => written(&Expr {
                    kind,
                    line: 0,
                    col: 0,
                })
                .map(|inside| format!("{{{inside}}}")),
            },
            ExprKind::Fn(call) => {
                let mut args = Vec::new();
                for arg in &call.pos {
                    let arg = match &arg.kind {
                        ExprKind::Ref(name) => self.value(name, e, sc)?,
                        _ => arg.clone(),
                    };
                    args.push(arg);
                }
                let call = Expr {
                    kind: ExprKind::Fn(Call {
                        name: call.name.clone(),
                        pos: args,
                        named: call.named.clone(),
                    }),
                    line: 0,
                    col: 0,
                };
                written(&call).map(|inside| format!("{{{inside}}}"))
            }
            // The page check refuses what else stands in a slot.
            _ => return None,
        };
        if filled.is_none() {
            let wrong = "what was given can't stand inside a text";
            let fix = "Give a text, a number or a path.";
            self.fault(Code::WrongType, sc, (e.line, e.col), wrong, fix);
        }
        filled
    }

    fn use_block(&mut self, call: &Call, e: &Expr, sc: &Scope<'_>) -> Expr {
        let empty = Expr {
            kind: ExprKind::Null,
            line: self.origins.line(sc.file, None, e.line),
            col: e.col,
        };
        let block: &'a OwnBlock = match self.blocks.get(call.name.as_str()) {
            Some(block) => block,
            None => return empty,
        };
        let at = (e.line, e.col);
        self.uses += 1;
        if self.uses > MAX_USES {
            let wrong = format!("more than {MAX_USES} uses of own blocks on one screen");
            self.limit(sc, at, wrong);
            return empty;
        }
        if sc.depth >= MAX_USE_DEPTH {
            let wrong = format!("more than {MAX_USE_DEPTH} own blocks are inside each other");
            self.limit(sc, at, wrong);
            return empty;
        }
        // What is given is written in the caller's place, and inside this use.
        let caller = Scope {
            file: sc.file,
            binds: Rc::clone(&sc.binds),
            params: sc.params,
            used: sc.used.clone(),
            own: sc.own,
            in_list: sc.in_list,
            depth: sc.depth + 1,
        };
        let shown = format!("{}({})", block.name, block.params.join(", "));
        let mut binds: HashMap<&str, Expr> = HashMap::new();
        let mut extra: Vec<Named> = Vec::new();
        if call.pos.len() > block.params.len() {
            let wrong = format!(
                "`{}` takes {} values, and {} are given",
                block.name,
                block.params.len(),
                call.pos.len()
            );
            let fix = format!("It is `{shown}`.");
            self.fault(Code::TooManyArgs, sc, at, wrong, fix);
            return empty;
        }
        for (param, arg) in block.params.iter().zip(&call.pos) {
            binds.insert(param, self.expr(arg, &caller));
        }
        for arg in &call.named {
            let param = block.params.iter().find(|p| **p == arg.name);
            let wrong = match param {
                Some(param) if !binds.contains_key(param.as_str()) => {
                    binds.insert(param, self.expr(&arg.value, &caller));
                    continue;
                }
                Some(_) => format!("`{}` is given twice", arg.name),
                None if matches!(arg.name.as_str(), "when" | "span") => {
                    extra.push(self.named(arg, &caller));
                    continue;
                }
                None if arg.name == "class" => {
                    let mut class = self.named(arg, &caller);
                    class.name = USE_CLASS.to_string();
                    extra.push(class);
                    continue;
                }
                None => format!("`{}` has no value `{}`", block.name, arg.name),
            };
            let fix = format!("It is `{shown}`.");
            self.fault(Code::UnknownProp, sc, (arg.line, arg.col), wrong, fix);
        }
        if let Some(missing) = block
            .params
            .iter()
            .find(|p| !binds.contains_key(p.as_str()))
        {
            let wrong = format!("`{}` needs `{missing}`", block.name);
            let fix = format!("It is `{shown}`.");
            self.fault(Code::MissingProp, sc, at, wrong, fix);
            return empty;
        }
        if self.named && matches!(block.body, Body::Blocks(_)) {
            extra.push(Named {
                name: USE_NAME.to_string(),
                line: empty.line,
                col: empty.col,
                value: Expr {
                    kind: ExprKind::Str(block.name.clone()),
                    ..empty.clone()
                },
            });
        }
        let Body::Blocks(body) = &block.body else {
            // An HTML part is filled when the page is drawn: the use stays, with what it gets.
            let values = block.params.iter();
            return Expr {
                kind: ExprKind::Comp(Call {
                    name: block.name.clone(),
                    pos: values.filter_map(|p| binds.remove(p.as_str())).collect(),
                    named: extra,
                }),
                ..empty
            };
        };
        let inside = Scope {
            file: &block.file,
            binds: Rc::new(binds),
            params: &block.params,
            used: Some((sc.file.to_string(), e.line)),
            own: true,
            in_list: false,
            depth: sc.depth + 1,
        };
        let mut made = self.expr(body, &inside);
        if let ExprKind::Comp(piece) = &mut made.kind {
            for more in extra {
                add(piece, more);
            }
        }
        made
    }
}

/// `when` and `span` of a use go to the outermost piece; both `when`s must hold.
fn add(piece: &mut Call, more: Named) {
    // The classes of each use stand beside each other.
    if more.name.starts_with('~') {
        piece.named.push(more);
        return;
    }
    let Some(own) = piece.named.iter_mut().find(|a| a.name == more.name) else {
        piece.named.push(more);
        return;
    };
    if more.name != "when" {
        *own = more;
        return;
    }
    let (line, col) = (more.line, more.col);
    let first = std::mem::replace(&mut own.value.kind, ExprKind::Null);
    let both = ExprKind::Op {
        op: "&&".to_string(),
        a: Box::new(Expr {
            kind: first,
            line: own.value.line,
            col: own.value.col,
        }),
        b: Box::new(more.value),
    };
    own.value = Expr {
        kind: both,
        line,
        col,
    };
}

#[cfg(test)]
mod tests;
