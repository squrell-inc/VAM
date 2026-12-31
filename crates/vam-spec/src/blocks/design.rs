//! What a class of an app's design can be (full-apps FA-R330, FA-R332): exact names, and the
//! fixed starts of names that hold a value.

use std::collections::{BTreeSet, HashSet};

use vam_page::{DesignClass, DesignFile, DesignNames, PageIssue, Severity};

use super::model::{Call, Expr, ExprKind, Program};
use super::own;
use super::parse::parse_blocks;
use crate::app_core::{Fault, MAX_WRONG_CHARS};
use crate::app_files::design::{made_small, split_class, Piece, CLASS, EFFECTS, PIECES, PRINT_CSS};
use crate::app_files::{screen_source, App, Body, Files};
use crate::near::nearest;

/// The classes that the CSS of `app` uses.
pub(crate) fn used(app: Option<&App>) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    if let Some(design) = app.and_then(|app| app.design.as_ref()) {
        let files = design.files.iter().map(|(_, text)| text);
        for text in files.chain(design.print.as_ref()) {
            used.extend(vam_page::design_classes(text));
        }
    }
    used
}

/// A design that passed, and what is worth saying of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub design: vam_page::Design,
    pub warnings: Vec<Fault>,
}

/// Checks the design of `app`, which [`crate::app_files::read`] made of `files`, against the
/// house rules (FA-R332 to R336, R338, R345): none without `design/`, and every fault otherwise.
pub fn check(files: &Files, app: &App) -> Result<Option<Checked>, Vec<Fault>> {
    let Some(design) = app.design.as_ref() else {
        return Ok(None);
    };
    let sheets: Vec<DesignFile<'_>> = design
        .files
        .iter()
        .map(|(name, text)| DesignFile { name, text })
        .collect();
    let print = design.print.as_deref().map(|text| DesignFile {
        name: PRINT_CSS,
        text,
    });
    let names = Known::of(files, app);
    match vam_page::check_design(&sheets, print, &names) {
        Ok(design) => {
            let warnings = design.warnings().iter().map(fault).collect();
            Ok(Some(Checked { design, warnings }))
        }
        Err(issues) => Err(issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .map(fault)
            .collect()),
    }
}

/// What a drawing of a published app takes from its files. The design goes through [`check`]
/// each time: the stored files are never trusted.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub app: App,
    pub design: Option<vam_page::Design>,
    /// The first fault of a design that no longer passes, so that it was left out.
    pub left_out: Option<Fault>,
}

impl Shown {
    pub fn of(files: &Files) -> Shown {
        let (mut app, wrong) = crate::app_files::shown(files);
        let checked = match wrong.is_empty() {
            true => check(files, &app),
            false => Err(wrong),
        };
        let (design, left_out) = match checked {
            Ok(checked) => (checked.map(|c| c.design), None),
            Err(faults) => {
                app.design = None;
                (None, faults.into_iter().next())
            }
        };
        Shown {
            app,
            design,
            left_out,
        }
    }

    /// The app as a page check takes it: only one with own blocks or a design is read as one.
    pub(crate) fn read_as(&self) -> Option<&App> {
        let made = !self.app.blocks.is_empty() || self.app.design.is_some();
        made.then_some(&self.app)
    }
}

fn fault(issue: &PageIssue) -> Fault {
    let capped = |text: &str| text.chars().take(MAX_WRONG_CHARS).collect();
    Fault {
        file: capped(&issue.file),
        line: Some(issue.line),
        place: None,
        wrong: capped(&issue.message),
        fix: capped(&issue.fix),
    }
}

impl DesignNames for Known {
    fn class(&self, name: &str) -> Result<DesignClass, Option<String>> {
        if !self.has(name) {
            return Err(self.near(name, &[]));
        }
        let text = |v: Option<&serde_json::Value>| v.and_then(|v| v.as_str()).map(str::to_string);
        let selector = match PIECES.get(name) {
            Some(piece) => text(piece.get("is")),
            None => name
                .split_once('-')
                .and_then(|(piece, part)| text(PIECES.get(piece)?.get("parts")?.get(part))),
        };
        Ok(DesignClass {
            selector,
            movable: self.movable(name),
        })
    }

    fn near(&self, word: &str, among: &[&str]) -> Option<String> {
        // A longer word is near to no name, and measuring it would be slow.
        if word.chars().count() > 80 {
            return None;
        }
        if among.is_empty() {
            nearest(word, self.exact.iter().map(String::as_str), 1).pop()
        } else {
            nearest(word, among.iter().copied(), 1).pop()
        }
    }
}

/// The classes that the CSS of an app may name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Known {
    pub exact: BTreeSet<String>,
    /// The fixed starts of names with a value, each of two letters or more.
    pub starts: BTreeSet<String>,
    /// Classes of HTML parts on boxes that hold nothing to press.
    boxes: BTreeSet<String>,
    /// Classes that a piece, or something to press, wears or may get from a value: by name, and
    /// by the fixed start and end of one with a value.
    worn: BTreeSet<String>,
    patterns: BTreeSet<(String, String)>,
}

impl Known {
    pub fn has(&self, class: &str) -> bool {
        self.exact.contains(class) || self.starts.iter().any(|s| class.starts_with(s.as_str()))
    }

    /// Whether only boxes of HTML parts with nothing to press can have `class`, so that the
    /// design may take it out of the flow (FA-R335).
    pub fn movable(&self, class: &str) -> bool {
        self.boxes.contains(class)
            && !self.worn.contains(class)
            && !PIECES.contains_key(class)
            && !self.patterns.iter().any(|(start, end)| {
                class.len() >= start.len() + end.len()
                    && class.starts_with(start.as_str())
                    && class.ends_with(end.as_str())
            })
    }

    /// A class that a piece or something to press wears, as written in `text`.
    fn wears(&mut self, text: &str) {
        for parts in split_class(text) {
            let fixed = |p: Option<&Piece<'_>>| match p {
                Some(Piece::Text(text)) => text.to_string(),
                _ => String::new(),
            };
            match parts.as_slice() {
                [Piece::Text(name)] => {
                    self.worn.insert(name.to_string());
                }
                _ => {
                    let pattern = (fixed(parts.first()), fixed(parts.last()));
                    self.patterns.insert(pattern);
                }
            }
        }
    }

    /// Which classes of the HTML part `text` stand on a box that may be taken out of the flow.
    fn boxes(&mut self, text: &str) {
        let places = vam_page::part_class_places(text);
        // With template words, what a box holds is only known for the whole part.
        let templated = text.contains("{%");
        let presses = vam_page::part_holds_pressed(text);
        for (value, pressed) in places {
            let plain = value.replace("{{", "{").replace("}}", "}");
            if pressed || (templated && presses) {
                // A tag inside a name can make any name.
                if plain.contains("{%") {
                    self.patterns.insert((String::new(), String::new()));
                }
                self.wears(&plain);
            } else {
                let names = plain.split_whitespace().map(str::to_string);
                self.boxes.extend(names);
            }
        }
    }

    /// Reads what `files`, which [`crate::app_files::read`] made `app` of, give names to.
    pub fn of(files: &Files, app: &App) -> Known {
        let mut known = Known::default();
        known.exact.extend(EFFECTS.map(str::to_string));
        known.worn.extend(EFFECTS.map(str::to_string));
        for (piece, entry) in PIECES.iter() {
            known.exact.insert(piece.clone());
            let parts = entry.get("parts").and_then(|p| p.as_object());
            for part in parts.into_iter().flat_map(|p| p.keys()) {
                known.exact.insert(format!("{piece}-{part}"));
            }
        }
        for screen in &app.screens {
            known.exact.insert(format!("at-{}", screen.name));
            known.worn.insert(format!("at-{}", screen.name));
        }
        for block in &app.blocks {
            known.exact.insert(block.name.clone());
            known.worn.insert(block.name.clone());
            match &block.body {
                Body::Blocks(body) => known.expr(body),
                Body::Html(text) => {
                    known.html(text);
                    known.boxes(text);
                }
            }
        }

        let read = |source: &str| parse_blocks(source).ok().map(|(program, _)| program);
        let frame = files.get("app.blocks").and_then(|source| read(source));
        let screens: HashSet<&str> = app.screens.iter().map(|s| s.name.as_str()).collect();
        let blocks: Vec<_> = app.blocks.iter().collect();
        let opened = app.screens.iter().filter_map(|screen| {
            let source = screen_source(files.get(&screen.file)?);
            Some((screen.file.as_str(), read(&source)?))
        });
        let mut programs: Vec<(&str, Program)> = opened.collect();
        programs.extend(frame.map(|p| ("app.blocks", p)));
        for (file, program) in &programs {
            known.program(program);
            // With the own blocks in place, a label or a class that a use gives is seen too.
            if let Ok(done) = own::expand(&blocks, &screens, &[(file, program)], false) {
                done.programs.iter().for_each(|p| known.program(p));
            }
        }
        known
    }

    fn program(&mut self, program: &Program) {
        for stmt in &program.stmts {
            self.exact.insert(stmt.name.clone());
            self.worn.insert(stmt.name.clone());
            self.expr(&stmt.expr);
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Comp(call) => {
                self.call(call);
                call.pos.iter().for_each(|a| self.expr(a));
                call.named.iter().for_each(|a| self.expr(&a.value));
            }
            ExprKind::List(items) => items.iter().for_each(|a| self.expr(a)),
            ExprKind::Map(entries) => entries.iter().for_each(|a| self.expr(&a.value)),
            _ => {}
        }
    }

    fn call(&mut self, call: &Call) {
        let named = |name: &str| call.named.iter().find(|a| a.name == name);
        let text = |e: &Expr| match &e.kind {
            ExprKind::Str(s) | ExprKind::Raw(s) => Some(s.clone()),
            _ => None,
        };
        if call.name == "Col" {
            let label = call
                .pos
                .first()
                .or_else(|| named("label").map(|a| &a.value));
            if let Some(label) = label.and_then(text) {
                if label.contains('{') {
                    self.patterns.insert((String::new(), String::new()));
                } else {
                    self.exact.insert(made_small(&label));
                    self.worn.insert(made_small(&label));
                }
            } else {
                // A label from the data.
                self.patterns.insert((String::new(), String::new()));
            }
        }
        if let Some(arg) = named(CLASS) {
            match text(&arg.value) {
                Some(classes) => {
                    self.classes(&classes);
                    self.wears(&classes);
                }
                None => {
                    self.patterns.insert((String::new(), String::new()));
                }
            }
        }
        // The elements of a `Html` of its own.
        if call.name == "Html" {
            for html in call.pos.iter().filter_map(text) {
                for (value, _) in vam_page::part_class_places(&html) {
                    self.wears(&value);
                }
            }
        }
    }

    fn classes(&mut self, text: &str) {
        for parts in split_class(text) {
            match parts.as_slice() {
                [Piece::Text(name)] => {
                    self.exact.insert(name.to_string());
                }
                [Piece::Text(start), ..] if start.len() >= 2 => {
                    self.starts.insert(start.to_string());
                }
                _ => {}
            }
        }
    }

    /// The `class="…"` of an HTML part, as written.
    fn html(&mut self, text: &str) {
        for after in text.split("class=").skip(1) {
            let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                continue;
            };
            let Some((value, _)) = after[1..].split_once(quote) else {
                continue;
            };
            // A tag ends a name; a hole is a slot.
            let mut plain = String::new();
            let mut rest = value;
            while let Some((before, tag)) = rest.split_once("{%") {
                plain.push_str(before);
                plain.push(' ');
                rest = tag.split_once("%}").map_or("", |(_, after)| after);
            }
            plain.push_str(rest);
            self.classes(&plain.replace("{{", "{").replace("}}", "}"));
        }
    }
}

#[cfg(test)]
mod tests;
