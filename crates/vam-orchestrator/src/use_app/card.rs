//! The approval card of a `use_app` call (UA-R25, UA-R26, UA-R83): what it is about, and why it asks.

use serde_json::Value;

use super::ask::Question;
use super::shared::only_its_words;
use super::{folder, CheckedPress, Cleared, Published};
use crate::whose_words::Verdict;

/// Longest value, name or title on the card, in characters.
const MAX_SHOWN_CHARS: usize = 200;
/// Longest query on the card, in characters; the details have all of it.
const MAX_QUERY_CHARS: usize = 1000;
/// Rows of a list that the card shows.
const MAX_SHOWN_ROWS: usize = 5;
/// Why the card offers no "Always".
const ONE_PRESS: &str = "asks every time: one yes is for one press";
const ONE_QUESTION: &str = "asks every time: one yes is for one question";
const ONE_CALL: &str = "asks every time: one yes is for one call";
const RULE_ASKS: &str = "the agent's rule for use_app asks first";
const NOT_THE_ONE_ASKED: &str = "this is not the version that you were asked about";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub message: String,
    pub locked_reason: &'static str,
}

/// `text` as plain text on one line, cut to `max` characters: line breaks, control characters and
/// the marks that turn the reading direction become spaces, so a name or a value can't shape the
/// card around it.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let shapes = |c: char| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let words: Vec<&str> = text.split(shapes).filter(|w| !w.is_empty()).collect();
    let line = words.join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max).collect();
    format!("{cut}…")
}

fn shown(text: &str) -> String {
    one_line(text, MAX_SHOWN_CHARS)
}

fn shown_value(value: &Value) -> String {
    match value {
        Value::String(s) => shown(s),
        other => shown(&other.to_string()),
    }
}

/// `"Petty cash" (apps/petty-cash)`, or `"Harbour CRM" (shared by Omar)`. A quote mark in the
/// title can't end it early.
fn named(app: &Published) -> String {
    let which = match &app.shared {
        Some(shared) => shared.said(),
        None => folder(&app.page).to_string(),
    };
    format!(
        "\"{}\" ({})",
        shown(&app.page.title).replace('"', "'"),
        shown(&which)
    )
}

/// What `page.json` says about the button.
fn button_entry(press: &CheckedPress) -> Option<&Value> {
    press
        .app
        .manifest
        .value
        .get("actions")
        .and_then(|a| a.get(&press.button))
}

/// One line per value; a list gives its number of rows and the first ones.
fn value_lines(name: &str, value: &Value) -> Vec<String> {
    let name = shown(name);
    let Value::Array(rows) = value else {
        return vec![format!("{name}: {}", shown_value(value))];
    };
    let count = rows.len();
    let mut lines = vec![format!(
        "{name}: {count} {}{}",
        if count == 1 { "row" } else { "rows" },
        if count > MAX_SHOWN_ROWS {
            format!(", the first {MAX_SHOWN_ROWS}:")
        } else {
            String::new()
        }
    )];
    lines.extend(
        rows.iter()
            .take(MAX_SHOWN_ROWS)
            .enumerate()
            .map(|(i, row)| {
                let cells = match row {
                    Value::Object(cells) => cells
                        .iter()
                        .map(|(k, v)| format!("{}: {}", shown(k), shown_value(v)))
                        .collect::<Vec<_>>()
                        .join(", "),
                    other => shown_value(other),
                };
                format!("  {}. {cells}", i + 1)
            }),
    );
    lines
}

const LIST_LINE: &str = "List the apps in this workspace";

fn read_line(app: &Published) -> String {
    format!("Read the app {}", named(app))
}

/// A comment of SQL ends with its line, so the card's one line must show where lines end.
fn lines_marked(query: &str) -> String {
    query.trim().replace('\n', " ⏎ ")
}

fn copy_line(app: &Published) -> String {
    format!(
        "Copy the files of the app {} into this workspace",
        named(app)
    )
}

fn question_line(question: &Question) -> String {
    format!("Ask the data of the app {}", named(&question.app))
}

fn press_line(press: &CheckedPress) -> String {
    format!(
        "Press \"{}\" in the app {}",
        shown(&press.button),
        named(&press.app)
    )
}

/// The first line of the card for this call, whether it asks or not: what a yes was given to.
pub(super) fn first_line(cleared: &Cleared) -> Option<String> {
    match cleared {
        Cleared::List => Some(LIST_LINE.to_string()),
        Cleared::Read(app, _) => Some(read_line(app)),
        Cleared::Copy(app) => Some(copy_line(app)),
        Cleared::Press(press) => Some(press_line(press)),
        Cleared::Ask(question) => Some(question_line(question)),
        Cleared::Fault(_) | Cleared::Repeat => None,
    }
}

impl Card {
    /// The card of a call that would not ask by itself, but whose yes was for something else: the
    /// app was published again, or another app has its name (UA-R29).
    pub(crate) fn not_the_one_asked(cleared: &Cleared) -> Option<Card> {
        match cleared {
            Cleared::Press(press) => Some(Card::of_press(press, &[NOT_THE_ONE_ASKED])),
            Cleared::Read(app, _) => Some(Card {
                message: format!("{}\nAsks because: {NOT_THE_ONE_ASKED}", read_line(app)),
                locked_reason: ONE_CALL,
            }),
            Cleared::Ask(question) => Some(Card::of_question(question, NOT_THE_ONE_ASKED)),
            Cleared::Copy(app) => Some(Card {
                message: format!("{}\nAsks because: {NOT_THE_ONE_ASKED}", copy_line(app)),
                locked_reason: ONE_CALL,
            }),
            Cleared::List | Cleared::Fault(_) | Cleared::Repeat => None,
        }
    }

    pub(super) fn list() -> Card {
        Card {
            message: format!("{LIST_LINE}\nAsks because: {RULE_ASKS}"),
            locked_reason: ONE_CALL,
        }
    }

    pub(super) fn read(app: &Published) -> Card {
        Card {
            message: format!("{}\nAsks because: {RULE_ASKS}", read_line(app)),
            locked_reason: ONE_CALL,
        }
    }

    pub(super) fn copy(app: &Published) -> Card {
        Card {
            message: format!("{}\nAsks because: {RULE_ASKS}", copy_line(app)),
            locked_reason: ONE_CALL,
        }
    }

    pub(super) fn question(question: &Question) -> Card {
        Card::of_question(question, RULE_ASKS)
    }

    fn of_question(question: &Question, reason: &str) -> Card {
        Card {
            message: format!(
                "{}\nQuery: {}\nAsks because: {reason}",
                question_line(question),
                one_line(&lines_marked(&question.query), MAX_QUERY_CHARS)
            ),
            locked_reason: ONE_QUESTION,
        }
    }

    /// The card of a press, or `None` when nothing asks for one (UA-R25).
    pub(super) fn press(press: &CheckedPress, rule_asks: bool, words: &Verdict) -> Option<Card> {
        let button = button_entry(press);
        let mut reasons = Vec::new();
        if press.app.manifest.asks_first(&press.button) {
            let marked = button.and_then(|b| b.get("askFirst")) == Some(&Value::Bool(true));
            reasons.push(if marked {
                "the app asks before this button"
            } else {
                "this app was published before its buttons were marked"
            });
        }
        // A free button of a shared app stays free although colleagues wrote its data (TA-R111).
        let excused = press.app.shared.is_some()
            && !press.app.manifest.asks_first(&press.button)
            && only_its_words(words, &press.app.page.page_id);
        if !matches!(words, Verdict::Clear(_)) && !excused {
            reasons.push(
                words
                    .card_reason()
                    .unwrap_or("could not check whose words are in this chat"),
            );
        }
        if rule_asks {
            reasons.push(RULE_ASKS);
        }
        (!reasons.is_empty()).then(|| Card::of_press(press, &reasons))
    }

    fn of_press(press: &CheckedPress, reasons: &[&str]) -> Card {
        let mut lines = vec![press_line(press)];
        if let Some(does) = button_entry(press)
            .and_then(|b| b.get("description"))
            .and_then(Value::as_str)
        {
            lines.push(format!("What it does: {}", shown(does)));
        }
        for (name, value) in &press.input {
            lines.extend(value_lines(name, value));
        }
        lines.push(format!("Asks because: {}", reasons.join("; ")));
        Card {
            message: lines.join("\n"),
            locked_reason: ONE_PRESS,
        }
    }
}
