//! What a class of an app's design can be (full-apps FA-R330, FA-R332): exact names, and the
//! fixed starts of names that hold a value.

use std::collections::{BTreeSet, HashSet};

use super::model::{Call, Expr, ExprKind, Program};
use super::own;
use super::parse::parse_blocks;
use crate::app_files::design::{made_small, split_class, Piece, CLASS, EFFECTS, PIECES};
use crate::app_files::{screen_source, App, Body, Files};

/// The classes that the CSS of `app` uses.
pub(crate) fn used(app: Option<&App>) -> BTreeSet<String> {
    app.and_then(|app| app.design.as_ref())
        .map_or_else(BTreeSet::new, |design| design.classes.clone())
}

/// The classes that the CSS of an app may name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Known {
    pub exact: BTreeSet<String>,
    /// The fixed starts of names with a value, each of two letters or more.
    pub starts: BTreeSet<String>,
}

impl Known {
    pub fn has(&self, class: &str) -> bool {
        self.exact.contains(class) || self.starts.iter().any(|s| class.starts_with(s.as_str()))
    }

    /// Reads what `files`, which [`crate::app_files::read`] made `app` of, give names to.
    pub fn of(files: &Files, app: &App) -> Known {
        let mut known = Known::default();
        known.exact.extend(EFFECTS.map(str::to_string));
        for (piece, entry) in PIECES.iter() {
            known.exact.insert(piece.clone());
            let parts = entry.get("parts").and_then(|p| p.as_object());
            for part in parts.into_iter().flat_map(|p| p.keys()) {
                known.exact.insert(format!("{piece}-{part}"));
            }
        }
        for screen in &app.screens {
            known.exact.insert(format!("at-{}", screen.name));
        }
        for block in &app.blocks {
            known.exact.insert(block.name.clone());
            match &block.body {
                Body::Blocks(body) => known.expr(body),
                Body::Html(text) => known.html(text),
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
                if !label.contains('{') {
                    self.exact.insert(made_small(&label));
                }
            }
        }
        if let Some(classes) = named(CLASS).and_then(|a| text(&a.value)) {
            self.classes(&classes);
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
