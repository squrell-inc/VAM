//! What follows `-- name:` in `queries.sql` and `actions.sql` (full-apps FA-R3).

use std::collections::HashSet;

use serde_json::Value;

use super::fault::{near, Bad};
use super::{Mark, ValueDef, ValueKind};
use crate::app_input::is_date;
use crate::app_manifest::{MAX_DESCRIPTION_CHARS, MAX_FIELDS};

const TYPES: [(&str, ValueKind); 5] = [
    ("text", ValueKind::Text),
    ("integer", ValueKind::Integer),
    ("number", ValueKind::Number),
    ("date", ValueKind::Date),
    ("boolean", ValueKind::Boolean),
];

/// The most fields of a row of a list (FA-R295).
const MAX_ROW_FIELDS: usize = 16;

/// `[a-z][a-z0-9_]{0,39}`.
fn is_name(name: &str) -> bool {
    name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn not_a_name(name: &str) -> Bad {
    Bad::new(
        format!("`{name}` is not a name"),
        "A name starts with a small letter and has at most 40 small letters, digits and _.",
    )
}

/// The word that starts `text`, up to white space or one of `ends`, and what follows it.
fn word<'a>(text: &'a str, ends: &[char]) -> (&'a str, &'a str) {
    let end = text
        .find(|c: char| c.is_whitespace() || ends.contains(&c))
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    (word, rest.trim_start())
}

/// The name of a header, and what follows it.
pub(super) fn name(text: &str) -> Result<(&str, &str), Bad> {
    let (name, rest) = word(text, &['(']);
    if is_name(name) {
        Ok((name, rest))
    } else {
        Err(not_a_name(name))
    }
}

/// Most rows of one page (FA-R251).
const MAX_PAGE_ROWS: u32 = 200;

/// What follows the name of a question: whether it gives many rows, and for `:page N` how many
/// one page has. Only an app with `screens` has pages.
pub(super) fn question(rest: &str, screens: bool) -> Result<(bool, Option<u32>), Bad> {
    if screens && rest.split_whitespace().next() == Some(":page") {
        let rows = rest.strip_prefix(":page").unwrap_or_default().trim();
        return rows
            .parse()
            .ok()
            .filter(|rows| (1..=MAX_PAGE_ROWS).contains(rows))
            .map(|rows| (true, Some(rows)))
            .ok_or_else(|| {
                Bad::new(
                    format!("`:page` needs a number of rows from 1 to {MAX_PAGE_ROWS}"),
                    "Write it like `-- name: people :page 25`.",
                )
            });
    }
    match rest {
        ":many" => Ok((true, None)),
        ":one" => Ok((false, None)),
        _ => Err(Bad::new(
            "the header of a question is a name and `:many` or `:one`",
            "Write it like `-- name: todos :many`. A question takes no values.",
        )),
    }
}

/// What follows the name of an action.
pub(super) struct Head {
    pub values: Vec<ValueDef>,
    pub mark: Mark,
    pub message: Option<String>,
}

/// What a header of `logic/` says.
pub(super) enum Entry {
    Action(Head),
    /// Reading logic, with its values.
    Reading(Vec<ValueDef>),
}

/// What follows the name in a header of `logic/`: that of an action, or values and `:read`.
pub(super) fn logic(rest: &str) -> Result<Entry, Bad> {
    let mut values = Vec::new();
    let after = match rest.strip_prefix('(') {
        Some(list) => value_list(list.trim_start(), &mut values, false)?,
        None => rest,
    };
    let (mark, tail) = word(after, &['"']);
    match mark {
        ":free" | ":ask" => action(rest).map(Entry::Action),
        ":read" if !tail.is_empty() => Err(Bad::new(
            "reading logic has no message and only the mark `:read`",
            "Write it like `// name: outlook (months: integer) :read`.",
        )),
        ":read" if values.iter().any(|value| value.default.is_some()) => Err(Bad::new(
            "reading logic has no defaults",
            "Leave the `=` out. A screen gives every value.",
        )),
        ":read" if values.iter().any(|value| value.kind == ValueKind::List) => Err(Bad::new(
            "reading logic takes no list",
            "A screen gives only simple values.",
        )),
        ":read" => Ok(Entry::Reading(values)),
        _ => Err(Bad::new(
            "the entry has no mark that it may have",
            "Write `:free`, `:ask` or `:read` after the values.",
        )),
    }
}

pub(super) fn action(mut rest: &str) -> Result<Head, Bad> {
    let mut values = Vec::new();
    if let Some(list) = rest.strip_prefix('(') {
        rest = value_list(list.trim_start(), &mut values, false)?;
    }
    let mut marks = Vec::new();
    while rest.starts_with(':') {
        let (mark, after) = word(rest, &['"']);
        marks.push(match mark {
            ":free" => Mark::Free,
            ":ask" => Mark::Ask,
            ":approvers" => Mark::Approvers,
            _ => {
                return Err(Bad::new(
                    format!("`{mark}` is not a mark"),
                    "Write `:free`, `:ask` or `:approvers`.",
                ))
            }
        });
        rest = after;
    }
    let mark = match marks[..] {
        [mark] => mark,
        [] => {
            return Err(Bad::new(
                "the action has no mark",
                "Write `:free`, `:ask` or `:approvers` after the values, before the message.",
            ))
        }
        _ => {
            return Err(Bad::new(
                "the action has more than one mark",
                "Keep one of `:free`, `:ask` and `:approvers`.",
            ))
        }
    };
    let message = if rest.starts_with('"') {
        let (message, after) = json_text(rest).ok_or_else(|| {
            Bad::new(
                "the message is not a JSON text",
                "Close it with a quote, and write a quote inside it as \\\".",
            )
        })?;
        rest = after.trim_start();
        check_message(&message, &values)?;
        Some(message)
    } else {
        None
    };
    if !rest.is_empty() {
        return Err(Bad::new(
            format!("`{rest}` is not expected here"),
            "Write it like `-- name: add (title: text) :free \"Added {title}\"`.",
        ));
    }
    Ok(Head {
        values,
        mark,
        message,
    })
}

/// The JSON text that starts `text`, and what follows it.
pub(super) fn json_text(text: &str) -> Option<(String, &str)> {
    let mut stream = serde_json::Deserializer::from_str(text).into_iter::<String>();
    let value = stream.next()?.ok()?;
    let rest = text.get(stream.byte_offset()..)?;
    Some((value, rest))
}

/// One line of 1 to 200 characters.
pub(super) fn is_short_line(text: &str) -> bool {
    (1..=MAX_DESCRIPTION_CHARS).contains(&text.trim().chars().count())
        && !text.contains(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
}

/// The `{name}`s of a message, each with the byte of its `{`. A name is letters, digits and `_`.
/// The reader checks them with this, and `vam-app` fills them in.
pub fn slots(message: &str) -> impl Iterator<Item = (usize, &str)> {
    message.match_indices('{').filter_map(|(at, _)| {
        let rest = message.get(at + 1..)?;
        let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
        (end > 0 && rest[end..].starts_with('}')).then(|| (at, &rest[..end]))
    })
}

fn check_message(message: &str, values: &[ValueDef]) -> Result<(), Bad> {
    if !is_short_line(message) {
        return Err(Bad::new(
            format!("the message is not one line of 1 to {MAX_DESCRIPTION_CHARS} characters"),
            "Make it one short line, or leave it out.",
        ));
    }
    let declared: HashSet<&str> = values.iter().map(|value| value.name.as_str()).collect();
    let mut names = slots(message).map(|(_, name)| name);
    match names.find(|slot| !declared.contains(slot)) {
        None => Ok(()),
        Some(slot) => Err(Bad::new(
            format!("the message uses `{{{slot}}}`, which is not a value of this action"),
            match near(slot, declared.iter().copied()) {
                Some(name) => format!("Did you mean {{{name}}}?"),
                None => "Declare it in the header, or take it out of the message.".to_string(),
            },
        )),
    }
}

/// Reads `name: type = default, ...)` into `values`, and gives back what follows the `)`. `row`:
/// they are the fields of a list.
pub(super) fn value_list<'a>(
    mut rest: &'a str,
    values: &mut Vec<ValueDef>,
    row: bool,
) -> Result<&'a str, Bad> {
    const HOW: &str = "Write the values like `(title: text, due: date = null)`.";
    if let Some(after) = rest.strip_prefix(')') {
        return Ok(after.trim_start());
    }
    let mut names = HashSet::new();
    loop {
        let (name, after) = word(rest, &[':', ',', ')', '=']);
        if !is_name(name) {
            return Err(not_a_name(name));
        }
        let Some(after) = after.strip_prefix(':') else {
            return Err(Bad::new(format!("the value `{name}` has no type"), HOW));
        };
        let (kind, after) = word(after.trim_start(), &['(', ',', ')', '=']);
        let mut fields = Vec::new();
        let kind = if kind == "list" {
            rest = list_fields(name, after, &mut fields, row)?;
            ValueKind::List
        } else {
            let Some(&(_, kind)) = TYPES.iter().find(|(known, _)| *known == kind) else {
                return Err(Bad::new(
                    format!("`{kind}` is not a type of a value"),
                    match near(kind, TYPES.iter().map(|(known, _)| *known)) {
                        Some(known) => format!("Did you mean {known}?"),
                        None => "Use text, integer, number, date or boolean.".to_string(),
                    },
                ));
            };
            rest = after;
            kind
        };
        let mut default = None;
        if let Some(after) = rest.strip_prefix('=') {
            let (value, after) = read_default(after.trim_start(), name, kind)?;
            default = Some(value);
            rest = after.trim_start();
        }
        if !names.insert(name) {
            return Err(Bad::new(
                format!("the value `{name}` is declared twice"),
                "Give each value its own name.",
            ));
        }
        let (max, of) = if row {
            (MAX_ROW_FIELDS, "a row of a list has")
        } else {
            (MAX_FIELDS, "an action takes")
        };
        if values.len() == max {
            return Err(Bad::new(
                format!("{of} at most {max} values"),
                "Split it into two actions.",
            ));
        }
        values.push(ValueDef {
            name: name.to_string(),
            kind,
            default,
            fields,
        });
        if let Some(after) = rest.strip_prefix(',') {
            rest = after.trim_start();
        } else if let Some(after) = rest.strip_prefix(')') {
            return Ok(after.trim_start());
        } else {
            return Err(Bad::new("the list of values is not closed", HOW));
        }
    }
}

/// Reads the `(name: type, ...)` of the list `name`, and gives back what follows its `)`.
fn list_fields<'a>(
    name: &str,
    after: &'a str,
    fields: &mut Vec<ValueDef>,
    row: bool,
) -> Result<&'a str, Bad> {
    const HOW: &str = "Write a list like `lines: list(what: text, amount: number = 0)`.";
    if row {
        return Err(Bad::new(
            format!("the list `{name}` is inside a list"),
            "A row holds only simple values.",
        ));
    }
    let Some(inner) = after.strip_prefix('(') else {
        return Err(Bad::new(
            format!("the list `{name}` does not say what a row holds"),
            HOW,
        ));
    };
    let rest = value_list(inner.trim_start(), fields, true)?;
    if fields.is_empty() {
        return Err(Bad::new(format!("the list `{name}` has no fields"), HOW));
    }
    Ok(rest)
}

/// The JSON after `=`: `null` or a value of exactly the type of `kind`.
fn read_default<'a>(text: &'a str, name: &str, kind: ValueKind) -> Result<(Value, &'a str), Bad> {
    let read = if text.starts_with('"') {
        json_text(text).map(|(value, rest)| (Value::String(value), rest))
    } else {
        let end = text.find([',', ')']).unwrap_or(text.len());
        let (value, rest) = text.split_at(end);
        serde_json::from_str(value.trim())
            .ok()
            .map(|value| (value, rest))
    };
    let Some((value, rest)) = read else {
        return Err(Bad::new(
            format!("the default of `{name}` is not JSON"),
            "Write it like \"abc\", 5, 2.5, true or null.",
        ));
    };
    let (fits, wanted) = match kind {
        ValueKind::Text => (value.is_string(), "a text in double quotes"),
        ValueKind::Integer => (value.is_i64(), "a whole number"),
        ValueKind::Number => (value.as_f64().is_some_and(f64::is_finite), "a number"),
        ValueKind::Date => (
            value.as_str().is_some_and(is_date),
            "a date that exists, such as \"2026-01-31\"",
        ),
        ValueKind::Boolean => (value.is_boolean(), "true or false"),
        // Null only.
        ValueKind::List => (false, "null"),
    };
    if fits || value.is_null() {
        Ok((value, rest))
    } else {
        Err(Bad::new(
            format!("the default of `{name}` is not {wanted}"),
            match kind {
                ValueKind::List => "Write `= null`, or leave the default out.".to_string(),
                _ => format!("Write {wanted}, or null."),
            },
        ))
    }
}
