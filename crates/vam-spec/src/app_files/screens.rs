//! The screens of an app (full-apps FA-R242, FA-R249 to FA-R251): the route of each, the
//! questions that it and the frame name, and whether the values of the two fit.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::Value;

use super::fault::{Bad, Faults};
use super::header::{self, is_short_line};
use super::sql::{tokens, Kind};
use super::{no_params, statement, App, Files, Question, ValueDef, ValueKind, SCREEN as FRAME};
use crate::app_core::{Fault, Place};
use crate::blocks::own;
use crate::blocks::{
    parse_blocks, parse_inner, Expr, ExprKind, PathRoot, Program, MAX_APP_SOURCE_BYTES,
};

/// Most values of a route.
const MAX_ROUTE_VALUES: usize = 16;
const RESERVED_SCREENS: [&str; 6] = ["root", "screen", "data", "item", "here", "back"];
const RESERVED_VALUES: [&str; 8] = [
    "screen", "menu", "back", "icon", "quiet", "when", "span", "class",
];
/// How far a name is followed to another name in `Nav`.
const MAX_FOLLOW: usize = 8;
const HOW: &str = "Write `route <name>(<values>) \"Title\"` as the first line.";

/// One screen of an app: the file `screens/<name>.blocks`.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub name: String,
    pub file: String,
    pub title: String,
    pub values: Vec<ValueDef>,
    pub in_menu: bool,
    /// The questions and reading logic that it names with `data.<name>`.
    pub questions: Vec<String>,
}

/// Whether `line` is one that only says something to a reader.
fn says_nothing(line: &str) -> bool {
    line.is_empty() || line.starts_with('#') || line.starts_with("//")
}

/// The line of the route, from 0, and its text.
fn route_line(text: &str) -> Option<(usize, &str)> {
    text.lines()
        .map(str::trim)
        .enumerate()
        .find(|(_, line)| !says_nothing(line))
}

/// The text of a screen file as the blocks parser reads it: the route's line is left empty, so
/// that every line keeps its number.
pub fn screen_source(text: &str) -> String {
    let route = route_line(text)
        .filter(|(_, line)| line.split([' ', '\t']).next() == Some("route"))
        .map(|(at, _)| at);
    let lines: Vec<&str> = text
        .split('\n')
        .enumerate()
        .map(|(at, line)| if Some(at) == route { "" } else { line })
        .collect();
    lines.join("\n")
}

/// `People` for `people`, `Old orders` for `old_orders`.
fn title_of(name: &str) -> String {
    let spaced = name.replace('_', " ");
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The title and the values that follow `route`.
fn route(name: &str, text: &str) -> Result<(String, Vec<ValueDef>), Bad> {
    let rest = text
        .strip_prefix("route")
        .filter(|rest| rest.starts_with([' ', '\t']))
        .ok_or_else(|| Bad::new("the first line is not the route", HOW))?;
    let (named, rest) = header::name(rest.trim_start())?;
    if named != name {
        return Err(Bad::new(
            format!("the route is called `{named}`, and the file `{name}`"),
            format!("Write `route {name}(...)`."),
        ));
    }
    let list = rest
        .strip_prefix('(')
        .ok_or_else(|| Bad::new("the route has no list of values", HOW))?;
    let mut values = Vec::new();
    let mut rest = header::value_list(list.trim_start(), &mut values, false)?;
    if let Some(value) = values.iter().find(|v| v.kind == ValueKind::List) {
        return Err(Bad::new(
            format!("the value `{}` is a list", value.name),
            "A route takes only simple values.",
        ));
    }
    if values.len() > MAX_ROUTE_VALUES {
        return Err(Bad::new(
            format!("a route has at most {MAX_ROUTE_VALUES} values"),
            "Remove some.",
        ));
    }
    for value in &values {
        if RESERVED_VALUES.contains(&value.name.as_str()) {
            return Err(Bad::new(
                format!("the name `{}` is kept free", value.name),
                "Give the value another name.",
            ));
        }
        if value.default == Some(Value::Null) {
            return Err(Bad::new(
                format!("the default of `{}` is null", value.name),
                "A value of a route is never empty: write a default, or none.",
            ));
        }
    }
    let mut title = title_of(name);
    if rest.starts_with('"') {
        let (text, after) = header::json_text(rest)
            .filter(|(text, _)| is_short_line(text))
            .ok_or_else(|| Bad::new("the title is not one short line in quotes", HOW))?;
        title = text;
        rest = after.trim_start();
    }
    if !says_nothing(rest) {
        return Err(Bad::new(format!("`{rest}` is not expected here"), HOW));
    }
    Ok((title, values))
}

/// The expressions of `expr`, itself first; those inside `{...}` of a string too.
fn each(expr: &Expr, take: &mut impl FnMut(&Expr)) {
    take(expr);
    match &expr.kind {
        ExprKind::Str(text) | ExprKind::Raw(text) => {
            for inner in slots(text) {
                each(&inner, take);
            }
        }
        ExprKind::List(items) => items.iter().for_each(|item| each(item, take)),
        ExprKind::Map(entries) => entries.iter().for_each(|entry| each(&entry.value, take)),
        ExprKind::Comp(call) | ExprKind::Fn(call) => {
            call.pos.iter().for_each(|arg| each(arg, take));
            call.named.iter().for_each(|arg| each(&arg.value, take));
        }
        ExprKind::Op { a, b, .. } => {
            each(a, take);
            each(b, take);
        }
        ExprKind::Not(inner) => each(inner, take),
        _ => {}
    }
}

/// What stands in `{...}` in a text, as the page check reads it.
fn slots(text: &str) -> Vec<Expr> {
    slot_texts(text)
        .into_iter()
        .filter_map(|inner| parse_inner(inner).ok())
        .collect()
}

/// The text of each `{...}` of a text.
pub(super) fn slot_texts(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            rest = &tail[2..];
            continue;
        }
        rest = &tail[1..];
        if let Some(end) = tail.starts_with('{').then(|| rest.find('}')).flatten() {
            found.push(&rest[..end]);
            rest = &rest[end + 1..];
        }
    }
    found
}

/// The names that `program` reads as `data.<name>`, each once, in order. `data.here` is the place
/// and no question. Publish and the core both go by this (FA-R249).
pub fn questions_of(program: &Program) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for stmt in &program.stmts {
        each(&stmt.expr, &mut |expr| {
            if let ExprKind::Path {
                root: PathRoot::Data,
                parts,
            } = &expr.kind
            {
                if let Some(name) = parts.first().filter(|name| *name != "here") {
                    if seen.insert(name.clone()) {
                        names.push(name.clone());
                    }
                }
            }
        });
    }
    names
}

/// The screens that the first `Nav` of the frame names, in order, each once.
fn menu(program: &Program, screens: &HashSet<&str>) -> Vec<String> {
    let mut nav = None;
    for stmt in &program.stmts {
        each(&stmt.expr, &mut |expr| {
            if let ExprKind::Comp(call) = &expr.kind {
                if call.name == "Nav" && nav.is_none() {
                    nav = call.pos.first().cloned();
                }
            }
        });
    }
    let mut found = Vec::new();
    if let Some(list) = nav {
        entries(&list, program, screens, 0, &mut HashSet::new(), &mut found);
    }
    found
}

/// `followed` holds the names already gone into: each once, so that lists that name each other
/// can't multiply.
fn entries(
    expr: &Expr,
    program: &Program,
    screens: &HashSet<&str>,
    depth: usize,
    followed: &mut HashSet<String>,
    found: &mut Vec<String>,
) {
    match &expr.kind {
        ExprKind::List(items) => {
            for item in items {
                entries(item, program, screens, depth, followed, found);
            }
        }
        ExprKind::Ref(name) if screens.contains(name.as_str()) => {
            if !found.contains(name) {
                found.push(name.clone());
            }
        }
        ExprKind::Ref(name) if depth < MAX_FOLLOW && followed.insert(name.clone()) => {
            if let Some(stmt) = program.stmts.iter().find(|stmt| stmt.name == *name) {
                entries(&stmt.expr, program, screens, depth + 1, followed, found);
            }
        }
        _ => {}
    }
}

/// The program of a screen or of the frame, or its fault.
fn program(file: &str, source: &str, faults: &mut Faults) -> Option<Program> {
    if source.len() > MAX_APP_SOURCE_BYTES {
        let bad = Bad::new(
            format!("the file is over {MAX_APP_SOURCE_BYTES} bytes"),
            "Make it shorter.",
        );
        faults.push(bad.at(file, None, None));
        return None;
    }
    // The own blocks of the file are for `parts::read`.
    match parse_blocks(source) {
        Ok((program, _)) => Some(program),
        Err(e) => {
            faults.push(Bad::new(e.message, e.fix).at(file, Some(e.line), None));
            None
        }
    }
}

/// `frame`, and `screen` when there is one, with the own blocks put in place (FA-R315), or their
/// faults, each told once.
fn in_place(
    app: &App,
    screens: &HashSet<&str>,
    programs: &[(&str, &Program)],
    told: &mut HashSet<(String, u32, u32, String)>,
    faults: &mut Faults,
) -> Option<Vec<Program>> {
    if app.blocks.is_empty() {
        return Some(programs.iter().map(|(_, p)| (*p).clone()).collect());
    }
    let blocks: Vec<_> = app.blocks.iter().collect();
    match own::expand(&blocks, screens, programs, false) {
        Ok(done) => Some(done.programs),
        Err(wrong) => {
            for issue in wrong {
                let file = issue.file.unwrap_or_else(|| FRAME.to_string());
                // The same fault from another use, also of another screen, is told once.
                let words = issue.message.split(" (used in ").next().unwrap_or_default();
                if told.insert((file.clone(), issue.line, issue.col, words.to_string())) {
                    let bad = Bad::new(issue.message, issue.fix);
                    faults.push(bad.at(&file, Some(issue.line), None));
                }
            }
            None
        }
    }
}

/// Reads the screens of an app into `app`, with the questions of each and of the frame, and checks
/// them together. An app without a file in `screens/` is left as it is.
pub(super) fn read(files: &Files, app: &mut App, faults: &mut Faults) {
    let found: Vec<(&str, &str, &str)> = files
        .iter()
        .filter_map(|(file, text)| {
            let name = super::folders::screen_name(file)?;
            Some((name, file.as_str(), text.as_str()))
        })
        .collect();
    if found.is_empty() {
        return;
    }
    let names: HashSet<&str> = found.iter().map(|(name, _, _)| *name).collect();
    // Without every program, a question that looks unused may not be.
    let mut all_read = true;
    let mut listed = Vec::new();
    let mut told = HashSet::new();
    let mut frame = Program { stmts: Vec::new() };
    if let Some(source) = files.get(FRAME) {
        match program(FRAME, source, faults) {
            Some(read) => frame = read,
            None => all_read = false,
        }
        match in_place(app, &names, &[(FRAME, &frame)], &mut told, faults) {
            Some(done) => {
                for program in done {
                    app.frame = questions_of(&program);
                    listed = menu(&program, &names);
                }
            }
            None => all_read = false,
        }
    }
    app.first = listed.first().cloned();

    for (name, file, text) in found {
        let line = route_line(text);
        let at = line.map_or(1, |(at, _)| at as u32 + 1);
        if RESERVED_SCREENS.contains(&name) {
            let bad = Bad::new(
                format!("a screen can't be called `{name}`"),
                "Give the file another name.",
            );
            faults.push(bad.at(file, Some(at), None));
        }
        let (title, values) = match route(name, line.map_or("", |(_, line)| line)) {
            Ok(found) => found,
            Err(bad) => {
                faults.push(bad.at(file, Some(at), None));
                all_read = false;
                (title_of(name), Vec::new())
            }
        };
        let source = screen_source(text);
        second_route(file, &source, faults);
        // The limits of own blocks count the frame with the screen.
        let read = program(file, &source, faults).and_then(|screen| {
            let both = [(FRAME, &frame), (file, &screen)];
            in_place(app, &names, &both, &mut told, faults)?.pop()
        });
        let questions = match read {
            Some(program) => questions_of(&program),
            None => {
                all_read = false;
                Vec::new()
            }
        };
        app.screens.push(Screen {
            name: name.to_string(),
            file: file.to_string(),
            title,
            values,
            in_menu: listed.iter().any(|entry| entry == name),
            questions,
        });
    }
    // Names that are neither are for the page check to tell.
    let questions = app.questions.iter().map(|q| q.name.as_str());
    let readings = app.readings.iter().map(|r| r.name.as_str());
    let known: BTreeSet<&str> = questions.chain(readings).collect();
    app.frame.retain(|name| known.contains(name.as_str()));
    for screen in &mut app.screens {
        screen
            .questions
            .retain(|name| known.contains(name.as_str()));
    }
    if all_read {
        fit(app, faults);
        super::route_values::fit(app, faults);
    }
}

/// A line `route ...` after the first one.
fn second_route(file: &str, source: &str, faults: &mut Faults) {
    for (at, line) in source.lines().enumerate() {
        let after = line.trim_start().strip_prefix("route ");
        let named = after.and_then(|rest| rest.split_once('('));
        if named.is_some_and(|(name, _)| header::name(name.trim()).is_ok()) {
            let bad = Bad::new("there is a second route", "A file has one screen.");
            faults.push(bad.at(file, Some(at as u32 + 1), None));
        }
    }
}

/// Whether the statement says in which order its rows come.
fn ordered(question: &Question) -> bool {
    let words = tokens(&question.sql.text).unwrap_or_default();
    let mut depth = 0usize;
    let mut order = false;
    for word in words
        .iter()
        .filter(|w| !matches!(w.kind, Kind::LineComment | Kind::BlockComment))
    {
        if order && word.text.eq_ignore_ascii_case("by") {
            return true;
        }
        match word.text {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        order = depth == 0 && word.text.eq_ignore_ascii_case("order");
    }
    false
}

/// The questions and the screens that use them (FA-R249 to FA-R251).
fn fit(app: &mut App, faults: &mut Faults) {
    let mut warnings: Vec<Fault> = Vec::new();
    // The screens that already use a question with `:page`.
    let mut paged: BTreeSet<&str> = BTreeSet::new();
    for question in &app.questions {
        let place = Place::Question(question.name.clone());
        let line = question.sql.line;
        let fault = |wrong: String, fix: &str, at: u32| {
            Bad::new(wrong, fix).at(&question.file, Some(at), Some(place.clone()))
        };
        let users: Vec<&super::Screen> = app
            .screens
            .iter()
            .filter(|screen| screen.questions.contains(&question.name))
            .collect();
        let in_frame = app.frame.contains(&question.name);
        let params = statement::params(&question.sql);
        if users.is_empty() && !in_frame {
            no_params(&question.file, &question.sql, Some(&place), faults);
            warnings.push(fault(
                "no screen uses this question".to_string(),
                "Use it with `data.` in a screen, or remove it.",
                line,
            ));
        }
        if question.page.is_some() && !ordered(question) {
            warnings.push(fault(
                "a question with `:page` has no `order by`".to_string(),
                "Say in which order the rows come.",
                line,
            ));
        }
        if in_frame {
            if let Some((param, at)) = params.first() {
                faults.push(fault(
                    format!("`{param}` is a value, and a question of the frame takes none"),
                    "Use the question in a screen only, or write the text or number itself.",
                    *at,
                ));
            }
            if question.page.is_some() {
                faults.push(fault(
                    "a question of the frame can't have `:page`".to_string(),
                    "Write `:many`.",
                    line,
                ));
            }
        }

        // The type of each value, and the screen that said it first.
        let mut kinds: BTreeMap<&str, (ValueKind, &str)> = BTreeMap::new();
        for screen in users {
            let mut seen = HashSet::new();
            for (param, at) in &params {
                if !seen.insert(param.as_str()) {
                    continue;
                }
                let name = param
                    .strip_prefix(':')
                    .filter(|n| n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
                let Some(name) = name else {
                    faults.push(fault(
                        format!("`{param}` is not how a value is written"),
                        "Write `:name`, and give the screen's route a value of that name.",
                        *at,
                    ));
                    continue;
                };
                let Some(value) = screen.values.iter().find(|v| v.name == name) else {
                    faults.push(fault(
                        format!(
                            "`{param}` is used, and the screen `{}` that uses this question has \
                             no value `{name}`",
                            screen.name
                        ),
                        "Add the value to the screen's route.",
                        *at,
                    ));
                    continue;
                };
                match kinds.get(name) {
                    Some((kind, first)) if *kind != value.kind => faults.push(fault(
                        format!(
                            "`{name}` is {} in the screen `{first}` and {} in the screen `{}`, \
                             and this question uses both",
                            kind.input_type(),
                            value.kind.input_type(),
                            screen.name
                        ),
                        "Give the value one type.",
                        *at,
                    )),
                    Some(_) => {}
                    None => {
                        kinds.insert(name, (value.kind, &screen.name));
                    }
                }
            }
            if question.page.is_some() {
                let page = screen.values.iter().any(|v| {
                    v.name == "page"
                        && v.kind == ValueKind::Integer
                        && v.default == Some(Value::from(1))
                });
                if !page {
                    faults.push(fault(
                        format!(
                            "the screen `{}` uses this question with `:page`, and has no value \
                             `page: integer = 1`",
                            screen.name
                        ),
                        "Add `page: integer = 1` to its route.",
                        line,
                    ));
                }
                if !paged.insert(&screen.name) {
                    faults.push(fault(
                        format!(
                            "the screen `{}` uses two questions with `:page`",
                            screen.name
                        ),
                        "Keep one, and give the other `:many`.",
                        line,
                    ));
                }
            }
        }
    }
    app.warnings = warnings;
}

#[cfg(test)]
mod tests;
