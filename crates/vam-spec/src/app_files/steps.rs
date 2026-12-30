//! The line `-- moves: table.column from > to | to, from > to` of `tables.sql` (full-apps FA-R263,
//! FA-R265): the steps that a press may make. It is data, read here; `vam-app` holds them.

use std::collections::HashSet;

use super::fault::Bad;
use super::sql::{tokens, Kind};

const HOW: &str = "Write it like `-- moves: deal.stage Lead > Offer | Lost, Offer > Won`, with a \
                   value that has spaces in quotes.";

/// The allowed steps of one column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Steps {
    pub table: String,
    pub column: String,
    /// Each value with those it may become, as written.
    pub allowed: Vec<(String, Vec<String>)>,
    /// The line of the comment in `tables.sql`.
    pub line: u32,
}

/// What follows `moves:` when `comment` is such a line.
pub(super) fn moves(comment: &str) -> Option<&str> {
    comment.strip_prefix("--")?.trim().strip_prefix("moves:")
}

/// The number of each line of `source` that is a `-- moves:` line.
pub fn moves_lines(source: &str) -> Vec<u32> {
    let all = tokens(source).unwrap_or_default();
    all.iter()
        .filter(|t| t.kind == Kind::LineComment && moves(t.text).is_some())
        .map(|t| t.line)
        .collect()
}

/// The steps of `source`, and what is wrong with them: each with its line.
pub(super) fn read(source: &str) -> (Vec<Steps>, Vec<(u32, Bad)>) {
    let mut steps: Vec<Steps> = Vec::new();
    let mut wrong = Vec::new();
    let mut columns = HashSet::new();
    // A file that can't be cut has its fault already.
    for token in tokens(source).unwrap_or_default() {
        if token.kind != Kind::LineComment {
            continue;
        }
        let Some(text) = moves(token.text) else {
            continue;
        };
        match line(text, token.line) {
            Ok(found) => {
                let column = (
                    found.table.to_ascii_lowercase(),
                    found.column.to_ascii_lowercase(),
                );
                if columns.insert(column) {
                    steps.push(found);
                } else {
                    let bad = Bad::new(
                        format!(
                            "there is a second line for {}.{}",
                            found.table, found.column
                        ),
                        "Put all steps of a column on one line.",
                    );
                    wrong.push((token.line, bad));
                }
            }
            Err(bad) => wrong.push((token.line, bad)),
        }
    }
    (steps, wrong)
}

#[derive(Debug, PartialEq)]
enum Part {
    Value(String),
    To,
    Or,
    Next,
}

fn parts(mut rest: &str) -> Result<Vec<Part>, Bad> {
    let mut parts = Vec::new();
    loop {
        rest = rest.trim_start();
        let Some(first) = rest.chars().next() else {
            return Ok(parts);
        };
        let (part, used) = match first {
            '>' => (Part::To, 1),
            '|' => (Part::Or, 1),
            ',' => (Part::Next, 1),
            '"' | '\'' => {
                let Some(end) = rest[1..].find(first) else {
                    return Err(Bad::new("a quote is not closed", HOW));
                };
                (Part::Value(rest[1..=end].to_string()), end + 2)
            }
            _ => {
                let end = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '>' | '|' | ','))
                    .unwrap_or(rest.len());
                (Part::Value(rest[..end].to_string()), end)
            }
        };
        parts.push(part);
        rest = &rest[used..];
    }
}

fn line(text: &str, line: u32) -> Result<Steps, Bad> {
    let text = text.trim();
    let (name, rest) = text
        .split_once(char::is_whitespace)
        .ok_or_else(|| Bad::new("the line names no steps", HOW))?;
    let (table, column) = name
        .split_once('.')
        .filter(|(table, column)| !table.is_empty() && !column.is_empty())
        .ok_or_else(|| Bad::new(format!("`{name}` is not `table.column`"), HOW))?;

    let mut allowed: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen = HashSet::new();
    let mut parts = parts(rest)?.into_iter();
    loop {
        let (Some(Part::Value(from)), Some(Part::To)) = (parts.next(), parts.next()) else {
            return Err(Bad::new("a step is `from > to`", HOW));
        };
        let at = match allowed.iter().position(|(known, _)| *known == from) {
            Some(at) => at,
            None => {
                allowed.push((from.clone(), Vec::new()));
                allowed.len() - 1
            }
        };
        let more = loop {
            let Some(Part::Value(to)) = parts.next() else {
                return Err(Bad::new("a value is missing after `>` or `|`", HOW));
            };
            if !seen.insert((from.clone(), to.clone())) {
                return Err(Bad::new(
                    format!("the step `{from} > {to}` is written twice"),
                    "Write each step once.",
                ));
            }
            allowed[at].1.push(to);
            match parts.next() {
                Some(Part::Or) => {}
                Some(Part::Next) => break true,
                None => break false,
                Some(_) => return Err(Bad::new("the steps can't be read", HOW)),
            }
        };
        if !more {
            break;
        }
    }
    Ok(Steps {
        table: table.to_string(),
        column: column.to_string(),
        allowed,
        line,
    })
}
