//! The own blocks of an app (full-apps FA-R310, FA-R312, FA-R316): those of `parts/`, of the
//! screens and of the frame. It reads them and judges their names. Putting them in place, and the
//! names of VAM's pieces, are for the page check.

use std::collections::{BTreeMap, HashSet};

use super::fault::{Bad, Faults};
use super::screens::{screen_source, slot_texts};
use super::{folders, screen_name, App, Files, SCREEN};
use crate::blocks::own::{self, LISTS};
use crate::blocks::{
    parse_blocks, parse_inner_in, valid_name, Define, Expr, ExprKind, PathRoot,
    MAX_APP_SOURCE_BYTES,
};

/// Most own blocks of an app, and most parameters of one (FA-R310).
pub const MAX_OWN_BLOCKS: usize = 60;
pub const MAX_PARAMS: usize = 8;
/// A parameter can't have these: the three of FA-R310, and words that are values.
const RESERVED_PARAMS: [&str; 6] = ["data", "item", "here", "true", "false", "null"];
const HEADER: &str = "Write `<!-- StageBar(stages, title) -->` as the first line.";

/// An own block of an app.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnBlock {
    pub name: String,
    pub params: Vec<String>,
    pub body: Body,
    pub file: String,
    pub line: u32,
    /// A screen or the frame uses it, itself or through others.
    pub used: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    /// One piece, on the read program.
    Blocks(Expr),
    /// The HTML of a part, its first line left empty so that every line keeps its number.
    Html(String),
}

/// The own blocks of the files of a published app, for its page: of `parts/`, the screens and
/// the frame. Its files passed the reader, so nothing is told here.
pub fn own_blocks(files: &Files) -> Vec<OwnBlock> {
    let mut app = App::default();
    read(files, &mut app, &mut Faults::default());
    app.blocks
}

/// Reads the own blocks into `app`.
pub(super) fn read(files: &Files, app: &mut App, faults: &mut Faults) {
    let screens: HashSet<&str> = files.keys().filter_map(|file| screen_name(file)).collect();
    let mut found = Reader {
        screens,
        names: BTreeMap::new(),
        blocks: Vec::new(),
        faults,
    };
    for (file, text) in files {
        if folders::is_blocks_part(file) {
            found.part(file, text);
        } else if folders::is_html_part(file) {
            found.html(file, text);
        } else if file == SCREEN || screen_name(file).is_some() {
            found.among_statements(file, text);
        }
    }
    let mut blocks = std::mem::take(&mut found.blocks);
    for block in own::circles(&blocks) {
        let wrong = format!("`{}` uses itself", block.name);
        let fix = "An own block can't use itself, also not over others.";
        found.fault(&block.file, block.line, wrong, fix);
    }
    mark_used(files, &mut blocks);
    app.blocks = blocks;
}

/// Marks the blocks that a screen or the frame reaches.
fn mark_used(files: &Files, blocks: &mut [OwnBlock]) {
    let mut open = Vec::new();
    for (file, text) in files {
        let screen = screen_name(file).is_some();
        if (file != SCREEN && !screen) || text.len() > MAX_APP_SOURCE_BYTES {
            continue;
        }
        let source = if screen {
            screen_source(text)
        } else {
            text.clone()
        };
        if let Ok((program, _)) = parse_blocks(&source) {
            for stmt in &program.stmts {
                open.extend(own::pieces(&stmt.expr).into_iter().map(str::to_string));
            }
        }
    }
    while let Some(name) = open.pop() {
        let Some(block) = blocks.iter_mut().find(|b| b.name == name && !b.used) else {
            continue;
        };
        block.used = true;
        if let Body::Blocks(body) = &block.body {
            open.extend(own::pieces(body).into_iter().map(str::to_string));
        }
    }
}

struct Reader<'a> {
    screens: HashSet<&'a str>,
    /// Each name with where it was made first.
    names: BTreeMap<String, (String, u32)>,
    blocks: Vec<OwnBlock>,
    faults: &'a mut Faults,
}

impl Reader<'_> {
    fn fault(&mut self, file: &str, line: u32, wrong: impl Into<String>, fix: impl Into<String>) {
        self.faults
            .push(Bad::new(wrong, fix).at(file, Some(line), None));
    }

    fn too_long(&mut self, file: &str, text: &str) -> bool {
        let long = text.len() > MAX_APP_SOURCE_BYTES;
        if long {
            let wrong = format!("the file is over {MAX_APP_SOURCE_BYTES} bytes");
            let bad = Bad::new(wrong, "Make it shorter.");
            self.faults.push(bad.at(file, None, None));
        }
        long
    }

    /// `parts/<name>.blocks`, which holds nothing but own blocks.
    fn part(&mut self, file: &str, text: &str) {
        if self.too_long(file, text) {
            return;
        }
        match parse_blocks(text) {
            Ok((program, defines)) => {
                if let Some(stmt) = program.stmts.first() {
                    self.fault(
                        file,
                        stmt.line,
                        "a part holds own blocks only",
                        "Write `Name(a, b) = Piece(...)`, or move the line to a screen.",
                    );
                }
                for define in defines {
                    self.define(file, define);
                }
            }
            Err(e) => self.fault(file, e.line, e.message, e.fix),
        }
    }

    /// The own blocks of a screen or of the frame. What else is wrong there is told elsewhere.
    fn among_statements(&mut self, file: &str, text: &str) {
        if text.len() > MAX_APP_SOURCE_BYTES {
            return;
        }
        let source = match screen_name(file) {
            Some(_) => screen_source(text),
            None => text.to_string(),
        };
        if let Ok((_, defines)) = parse_blocks(&source) {
            for define in defines {
                self.define(file, define);
            }
        }
    }

    fn define(&mut self, file: &str, define: Define) {
        let line = define.line;
        let good = self.head(file, line, &define.name, &define.params);
        if !matches!(define.expr.kind, ExprKind::Comp(_)) {
            self.fault(
                file,
                line,
                format!("`{}` is not made of one piece", define.name),
                "Write one piece after `=`, such as `Card(...)`.",
            );
            return;
        }
        self.body(file, &define.expr, &define.params, false);
        if good {
            self.keep(
                file,
                line,
                define.name,
                define.params,
                Body::Blocks(define.expr),
            );
        }
    }

    /// Whether the name and the parameters are good ones.
    fn head(&mut self, file: &str, line: u32, name: &str, params: &[String]) -> bool {
        let mut good = true;
        let named = name.len() <= 32
            && name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.bytes().all(|b| b.is_ascii_alphanumeric());
        if !named {
            good = false;
            self.fault(
                file,
                line,
                format!("`{name}` is not the name of an own block"),
                "Start it with a capital letter, then up to 31 letters and digits.",
            );
        }
        if params.len() > MAX_PARAMS {
            good = false;
            self.fault(
                file,
                line,
                format!("`{name}` has more than {MAX_PARAMS} parameters"),
                "Give it fewer, or give it a path such as `item`.",
            );
        }
        let mut seen = HashSet::new();
        for param in params.iter().take(MAX_PARAMS) {
            let wrong = if RESERVED_PARAMS.contains(&param.as_str()) {
                format!("a parameter can't be called `{param}`")
            } else if !valid_name(param) {
                format!("`{param}` is not the name of a parameter")
            } else if !seen.insert(param) {
                format!("the parameter `{param}` is there twice")
            } else {
                continue;
            };
            good = false;
            self.fault(
                file,
                line,
                wrong,
                "Give it another name: a small letter, then a-z, 0-9 and _.",
            );
        }
        good
    }

    fn keep(&mut self, file: &str, line: u32, name: String, params: Vec<String>, body: Body) {
        if let Some((first, at)) = self.names.get(&name) {
            let wrong = format!("`{name}` is made twice, first in {first}, line {at}");
            self.fault(file, line, wrong, "Give each own block its own name.");
            return;
        }
        self.names.insert(name.clone(), (file.to_string(), line));
        if self.blocks.len() == MAX_OWN_BLOCKS {
            self.fault(
                file,
                line,
                format!("an app has at most {MAX_OWN_BLOCKS} own blocks"),
                "Remove some, or join two into one.",
            );
        }
        if self.names.len() <= MAX_OWN_BLOCKS {
            self.blocks.push(OwnBlock {
                name,
                params,
                body,
                file: file.to_string(),
                line,
                used: false,
            });
        }
    }

    /// What a body may name (FA-R312): pieces, own blocks, its parameters, `data.…`, the screens
    /// in moves, and `item` in a list of its own.
    fn body(&mut self, file: &str, expr: &Expr, params: &[String], in_list: bool) {
        match &expr.kind {
            ExprKind::Str(text) | ExprKind::Raw(text) => {
                for slot in slot_texts(text) {
                    // A slot that can't be read is for the page check to tell.
                    if let Ok(mut inner) = parse_inner_in(slot, params) {
                        // A slot counts its own lines: what is wrong in it is where its text is.
                        place(&mut inner, expr.line);
                        self.body(file, &inner, params, in_list);
                    }
                }
            }
            ExprKind::Ref(name) => {
                let head = name.split('.').next().unwrap_or(name);
                if !params.iter().any(|p| p == head) {
                    self.fault(
                        file,
                        expr.line,
                        format!("`{name}` is not known in an own block"),
                        "Give it as a parameter, or write the piece here.",
                    );
                }
            }
            ExprKind::Path {
                root: PathRoot::Item,
                ..
            } if !in_list => self.fault(
                file,
                expr.line,
                "an own block has no `item` of the place where it is used",
                "Give it as a parameter: `Name(p) = ...`, used as `Name(item)`.",
            ),
            ExprKind::List(items) => {
                for item in items {
                    self.body(file, item, params, in_list);
                }
            }
            ExprKind::Map(entries) => {
                for entry in entries {
                    self.body(file, &entry.value, params, in_list);
                }
            }
            ExprKind::Comp(call) => {
                let list = LISTS.contains(&call.name.as_str());
                for (at, arg) in call.pos.iter().enumerate() {
                    // The text of `Html` is never filled.
                    if call.name == "Html" || self.is_screen(&call.name, at, arg) {
                        continue;
                    }
                    self.body(file, arg, params, in_list || (list && at > 0));
                }
                for arg in &call.named {
                    let at = match arg.name.as_str() {
                        "screens" => 0,
                        "screen" => 1,
                        _ => usize::MAX,
                    };
                    if self.is_screen(&call.name, at, &arg.value) {
                        continue;
                    }
                    let inside = in_list || (list && arg.name != "rows");
                    self.body(file, &arg.value, params, inside);
                }
            }
            ExprKind::Fn(call) => {
                for arg in call.pos.iter().chain(call.named.iter().map(|a| &a.value)) {
                    self.body(file, arg, params, in_list);
                }
            }
            ExprKind::Op { a, b, .. } => {
                self.body(file, a, params, in_list);
                self.body(file, b, params, in_list);
            }
            ExprKind::Not(inner) => self.body(file, inner, params, in_list),
            _ => {}
        }
    }

    /// Whether the argument is the screen of a move: `Go("Open", person)`, `Nav([people])`.
    fn is_screen(&self, piece: &str, at: usize, arg: &Expr) -> bool {
        let screen = |e: &Expr| matches!(&e.kind, ExprKind::Ref(name) if self.screens.contains(name.as_str()));
        match (piece, at, &arg.kind) {
            ("Go", 1, _) => screen(arg),
            ("Nav", 0, ExprKind::List(items)) => items.iter().all(screen),
            _ => false,
        }
    }

    /// `parts/<name>.html`: its first line names the block (FA-R316).
    fn html(&mut self, file: &str, text: &str) {
        if self.too_long(file, text) {
            return;
        }
        let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
        let Some((name, params)) = header(first.trim()) else {
            self.fault(file, 1, "the first line does not name the block", HEADER);
            return;
        };
        for (at, comment) in rest.split("<!--").enumerate().skip(1) {
            let line = comment.split_once("-->").map(|(inner, _)| inner);
            if line
                .and_then(|inner| header(&format!("<!--{inner}-->")))
                .is_some()
            {
                let before: usize = rest
                    .split("<!--")
                    .take(at)
                    .map(|p| p.matches('\n').count())
                    .sum();
                self.fault(
                    file,
                    before as u32 + 2,
                    "a second block is named",
                    "A file holds one block: give the second its own file.",
                );
                break;
            }
        }
        if self.head(file, 1, &name, &params) {
            let body = Body::Html(format!("\n{rest}"));
            self.keep(file, 1, name, params, body);
        }
    }
}

/// Sets the line of a slot's expression and of what it is made of.
fn place(expr: &mut Expr, line: u32) {
    expr.line = line;
    match &mut expr.kind {
        ExprKind::Fn(call) => call.pos.iter_mut().for_each(|arg| place(arg, line)),
        ExprKind::Op { a, b, .. } => {
            place(a, line);
            place(b, line);
        }
        ExprKind::Not(inner) => place(inner, line),
        _ => {}
    }
}

/// The name and parameters of `<!-- Name(a, b) -->`.
fn header(line: &str) -> Option<(String, Vec<String>)> {
    let inner = line.strip_prefix("<!--")?.strip_suffix("-->")?.trim();
    let call = inner.ends_with(')') && inner.starts_with(|c: char| c.is_ascii_uppercase());
    if !call || inner.contains(['=', '#', '\n']) || inner.contains("//") {
        return None;
    }
    let (program, mut defines) = parse_blocks(&format!("{inner} = X()")).ok()?;
    let define = defines.pop()?;
    (program.stmts.is_empty() && defines.is_empty()).then_some((define.name, define.params))
}

#[cfg(test)]
mod tests;
