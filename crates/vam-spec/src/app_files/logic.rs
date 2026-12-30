//! The files of `logic/` (full-apps FA-R280, FA-R281): the header lines, and the function under
//! each. This is no JavaScript reader. It knows texts, comments and regular expressions only so
//! far that a header inside one is none; the engine finds the mistakes of the code.

use std::collections::HashSet;

use super::fault::{Bad, Faults};
use super::{header, Action, App, Files, Reading};
use crate::app_core::Place;
use crate::app_manifest::{MAX_DESCRIPTION_CHARS, MAX_SMALL_ACTIONS};

const FOLDER: &str = "logic/";
/// The file of the helpers, which has no entry.
pub const LIB: &str = "logic/lib.js";

/// Whether `name` is `logic/<name>.js`, the name as `[a-z][a-z0-9_]{0,31}`.
pub(super) fn is_logic_name(name: &str) -> bool {
    let stem = name
        .strip_prefix(FOLDER)
        .and_then(|file| file.strip_suffix(".js"));
    stem.is_some_and(|stem| {
        stem.len() <= 32
            && stem.starts_with(|c: char| c.is_ascii_lowercase())
            && stem
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

/// A header line: its line from 1, and what follows `name:`.
#[derive(Debug, PartialEq, Eq)]
struct Head<'a> {
    line: u32,
    text: &'a str,
}

/// What follows `name:` when `comment`, from its `//`, is a header.
fn header_text(comment: &str) -> Option<&str> {
    let rest = comment.strip_prefix("//")?.trim_start();
    let (word, rest) = rest.split_at_checked("name".len())?;
    if !word.eq_ignore_ascii_case("name") {
        return None;
    }
    Some(rest.trim_start().strip_prefix(':')?.trim())
}

/// The rest of the line at `from`.
fn line_end(source: &str, from: usize) -> usize {
    source[from..].find('\n').map_or(source.len(), |n| from + n)
}

/// Where a scan of a quoted text or of a regular expression can stand, beside its byte.
const IN_DOUBLE: u8 = 1;
const IN_SINGLE: u8 = 2;
const IN_REGEX: u8 = 4;
const IN_CLASS: u8 = 8;

/// Notes that a scan stands at `at` in `state`; `false` when one stood there before. What a scan
/// that closed went over is never come to again, so the earlier one found no end, and neither
/// would this one. So a long line that closes nothing is read once, not once for each start.
fn first_time(seen: &mut [u8], at: usize, state: u8) -> bool {
    let first = seen[at] & state == 0;
    seen[at] |= state;
    first
}

/// The byte after the quoted text that starts at `from`; `None` when the line ends first.
fn quoted(bytes: &[u8], from: usize, seen: &mut [u8]) -> Option<usize> {
    let quote = bytes[from];
    let state = if quote == b'"' { IN_DOUBLE } else { IN_SINGLE };
    let mut at = from + 1;
    while let Some(&byte) = bytes.get(at) {
        if !first_time(seen, at, state) {
            return None;
        }
        match byte {
            b'\\' if bytes.get(at + 1..at + 3) == Some(b"\r\n") => at += 3,
            b'\\' => at += 2,
            b'\n' => return None,
            _ if byte == quote => return Some(at + 1),
            _ => at += 1,
        }
    }
    None
}

/// The byte after the regular expression that starts at `from`; `None` when it is not one.
fn regex(bytes: &[u8], from: usize, seen: &mut [u8]) -> Option<usize> {
    let mut at = from + 1;
    let mut class = false;
    while let Some(&byte) = bytes.get(at) {
        let state = if class { IN_CLASS } else { IN_REGEX };
        if !first_time(seen, at, state) {
            return None;
        }
        match byte {
            b'\\' => at += 1,
            b'\n' => return None,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

/// Whether a `/` after `before` starts a regular expression rather than divides.
fn starts_regex(before: &str) -> bool {
    let before = before.trim_end();
    let Some(last) = before.chars().next_back() else {
        return true;
    };
    if "(,=:[!&|?{};+-*%<>~^}".contains(last) {
        return true;
    }
    let word = before
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '.'))
        .next();
    matches!(
        word,
        Some("return" | "typeof" | "case" | "do" | "else" | "in" | "of" | "throw" | "delete")
    )
}

/// The header lines of a file: a `//` comment, first on its line, that is in no text and no
/// comment block.
fn heads(source: &str) -> Vec<Head<'_>> {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    // The open `${` of texts in backticks, each with its open braces.
    let mut open: Vec<u32> = Vec::new();
    let mut template = false;
    let (mut at, mut line, mut counted) = (0, 1u32, 0);
    // Where the last code before `at` ends, for `/`.
    let mut code_end = 0;
    let mut seen = vec![0; bytes.len()];
    while at < bytes.len() {
        let byte = bytes[at];
        if template {
            match byte {
                b'\\' => at += 1,
                b'`' => {
                    template = false;
                    code_end = at + 1;
                }
                b'$' if bytes.get(at + 1) == Some(&b'{') => {
                    open.push(0);
                    template = false;
                    at += 1;
                    code_end = at + 1;
                }
                _ => {}
            }
            at += 1;
            continue;
        }
        let next = bytes.get(at + 1).copied();
        match byte {
            b'/' if next == Some(b'/') => {
                let end = line_end(source, at);
                let start = source[..at].rfind('\n').map_or(0, |n| n + 1);
                if source[start..at].trim().is_empty() {
                    if let Some(text) = header_text(&source[at..end]) {
                        line += bytes[counted..at].iter().filter(|b| **b == b'\n').count() as u32;
                        counted = at;
                        found.push(Head { line, text });
                    }
                }
                at = end;
                continue;
            }
            b'/' if next == Some(b'*') => {
                at = source[at + 2..]
                    .find("*/")
                    .map_or(source.len(), |n| at + 2 + n + 2);
                continue;
            }
            b'/' if starts_regex(&source[..code_end]) => {
                at = regex(bytes, at, &mut seen).unwrap_or(at + 1);
                code_end = at;
                continue;
            }
            b'"' | b'\'' => {
                at = quoted(bytes, at, &mut seen).unwrap_or(at + 1);
                code_end = at;
                continue;
            }
            b'`' => template = true,
            b'{' => {
                if let Some(depth) = open.last_mut() {
                    *depth += 1;
                }
            }
            b'}' => match open.last_mut() {
                Some(0) => {
                    open.pop();
                    template = true;
                }
                Some(depth) => *depth -= 1,
                None => {}
            },
            _ => {}
        }
        at += 1;
        if !byte.is_ascii_whitespace() && source.is_char_boundary(at) {
            code_end = at;
        }
    }
    if template || !open.is_empty() {
        // It was misread, or is not closed: every such line counts, so that no entry is lost.
        return (1..)
            .zip(source.split('\n'))
            .filter_map(|(line, text)| {
                let text = header_text(text.trim_start())?;
                Some(Head { line, text })
            })
            .collect();
    }
    found
}

/// Checks that the function `name` stands right under the header, with only `//` lines between.
fn function_under(lines: &[&str], head: u32, name: &str) -> Result<(), Bad> {
    let none = || {
        Bad::new(
            "there is no function right under the header",
            format!(
                "Write `function {name}({{ … }}) {{ … }}` under it, with only `//` lines between."
            ),
        )
    };
    let under = lines
        .iter()
        .skip(head as usize)
        .map(|line| line.trim())
        .find(|line| !line.starts_with("//") || header_text(line).is_some());
    let code = under.ok_or_else(none)?;
    let word = |text: &str| -> usize {
        text.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(text.len())
    };
    let (first, rest) = code.split_at(word(code));
    if first == "async" {
        return Err(Bad::new(
            "an entry can't be `async`",
            "Remove `async`. `app.all` gives its rows at once.",
        ));
    }
    if first != "function" {
        return Err(none());
    }
    let rest = rest.trim_start();
    if rest.starts_with('*') {
        return Err(Bad::new("an entry can't be a generator", "Remove the `*`."));
    }
    let (found, after) = rest.split_at(word(rest));
    if found.is_empty() || !after.trim_start().starts_with('(') {
        return Err(none());
    }
    if found != name {
        return Err(Bad::new(
            format!("the function under the header is `{found}`, not `{name}`"),
            "Give the header and the function the same name.",
        ));
    }
    Ok(())
}

/// Reads the files of `logic/` into `app`, whose SQL actions and questions are read already.
pub(super) fn read(files: &Files, app: &mut App, faults: &mut Faults) {
    let mut actions: HashSet<String> = app.actions.iter().map(|a| a.name.clone()).collect();
    let mut readings: HashSet<String> = app.questions.iter().map(|q| q.name.clone()).collect();
    for (file, source) in files.iter().filter(|(name, _)| is_logic_name(name)) {
        app.scripts.insert(file.clone(), source.clone());
        let lines: Vec<&str> = source.split('\n').collect();
        let heads = heads(source);
        if heads.is_empty() && file != LIB {
            let bad = Bad::new(
                "there is no action and no reading logic",
                format!("Write a `// name:` line above a function. Helpers go in {LIB}."),
            );
            faults.push(bad.at(file, None, None));
        }
        let mut here = HashSet::new();
        for head in heads {
            let line = Some(head.line);
            if file == LIB {
                let bad = Bad::new(
                    format!("{LIB} holds helpers and has no entry"),
                    "Move it to another file of logic/.",
                );
                faults.push(bad.at(file, line, None));
                continue;
            }
            let (name, rest) = match header::name(head.text) {
                Ok(found) => found,
                Err(bad) => {
                    faults.push(bad.at(file, line, None));
                    continue;
                }
            };
            let name = name.to_string();
            let entry = match header::logic(rest) {
                Ok(entry) => entry,
                Err(bad) => {
                    faults.push(bad.at(file, line, None));
                    continue;
                }
            };
            let (place, what, taken) = match entry {
                header::Entry::Action(_) => (Place::Action(name.clone()), "action", &mut actions),
                header::Entry::Reading(_) => {
                    (Place::Question(name.clone()), "question", &mut readings)
                }
            };
            let at = |bad: Bad| bad.at(file, line, Some(place.clone()));
            // One file can't hold two functions of a name, also not an action and a reading.
            let twice = !here.insert(name.clone());
            if !taken.insert(name.clone()) || twice {
                faults.push(at(Bad::new(
                    "the name is used twice",
                    format!("Give each {what} its own name, in SQL and in logic/."),
                )));
                continue;
            }
            if let Err(bad) = function_under(&lines, head.line, &name) {
                faults.push(at(bad));
            }
            let description = lines
                .get(head.line as usize)
                .and_then(|line| line.trim().strip_prefix("//"))
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty());
            if description
                .as_deref()
                .is_some_and(|text| !header::is_short_line(text))
            {
                let bad = Bad::new(
                    format!("the description is longer than {MAX_DESCRIPTION_CHARS} characters"),
                    "Make it one short line.",
                );
                faults.push(bad.at(file, Some(head.line + 1), Some(place.clone())));
            }
            match entry {
                header::Entry::Action(entry) => {
                    if name == "back" || name.starts_with("go_") {
                        faults.push(at(Bad::new(
                            format!("the name `{name}` is kept free"),
                            "Give the action another name: not `back`, and none that starts \
                             with `go_`.",
                        )));
                    }
                    if app.actions.len() == MAX_SMALL_ACTIONS {
                        faults.push(at(Bad::new(
                            format!("an app has at most {MAX_SMALL_ACTIONS} actions"),
                            "Remove some, or join two into one.",
                        )));
                    }
                    app.actions.push(Action {
                        name,
                        values: entry.values,
                        mark: entry.mark,
                        message: entry.message,
                        description,
                        statements: Vec::new(),
                        logic: Some(file.clone()),
                        line: head.line,
                        file: file.clone(),
                    });
                }
                header::Entry::Reading(values) => {
                    if name == "here" {
                        faults.push(at(Bad::new(
                            "the name `here` is kept free",
                            "Give the reading logic another name.",
                        )));
                    }
                    app.readings.push(Reading {
                        name,
                        values,
                        description,
                        file: file.clone(),
                        line: head.line,
                    });
                }
            }
        }
    }
}
