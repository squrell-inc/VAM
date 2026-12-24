//! The approval card of a `use_app` call (UA-R25, UA-R26): what it is about, and why it asks.

use serde_json::Value;

use super::{folder, CheckedPress, Published};
use crate::whose_words::Verdict;

/// Longest value, name or title on the card, in characters.
const MAX_SHOWN_CHARS: usize = 200;
/// Rows of a list that the card shows.
const MAX_SHOWN_ROWS: usize = 5;
/// Why the card offers no "Always".
const ONE_PRESS: &str = "asks every time: one yes is for one press";
const ONE_CALL: &str = "asks every time: one yes is for one call";
const RULE_ASKS: &str = "the agent's rule for use_app asks first";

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
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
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

/// `"Petty cash" (apps/petty-cash)`.
fn named(app: &Published) -> String {
    format!(
        "\"{}\" ({})",
        shown(&app.page.title),
        shown(folder(&app.page))
    )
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

impl Card {
    pub(super) fn list() -> Card {
        Card {
            message: format!("List the apps in this workspace\nAsks because: {RULE_ASKS}"),
            locked_reason: ONE_CALL,
        }
    }

    pub(super) fn read(app: &Published) -> Card {
        Card {
            message: format!("Read the app {}\nAsks because: {RULE_ASKS}", named(app)),
            locked_reason: ONE_CALL,
        }
    }

    /// The card of a press, or `None` when nothing asks for one (UA-R25).
    pub(super) fn press(press: &CheckedPress, rule_asks: bool, words: &Verdict) -> Option<Card> {
        let button = press
            .app
            .manifest
            .value
            .get("actions")
            .and_then(|a| a.get(&press.button));
        let mut reasons = Vec::new();
        if press.app.manifest.asks_first(&press.button) {
            let marked = button.and_then(|b| b.get("askFirst")) == Some(&Value::Bool(true));
            reasons.push(if marked {
                "the app asks before this button"
            } else {
                "this app was published before its buttons were marked"
            });
        }
        if !matches!(words, Verdict::Clear(_)) {
            reasons.push(
                words
                    .card_reason()
                    .unwrap_or("could not check whose words are in this chat"),
            );
        }
        if rule_asks {
            reasons.push(RULE_ASKS);
        }
        if reasons.is_empty() {
            return None;
        }
        let mut lines = vec![format!(
            "Press \"{}\" in the app {}",
            shown(&press.button),
            named(&press.app)
        )];
        if let Some(does) = button
            .and_then(|b| b.get("description"))
            .and_then(Value::as_str)
        {
            lines.push(format!("What it does: {}", shown(does)));
        }
        for (name, value) in &press.input {
            lines.extend(value_lines(name, value));
        }
        lines.push(format!("Asks because: {}", reasons.join("; ")));
        Some(Card {
            message: lines.join("\n"),
            locked_reason: ONE_PRESS,
        })
    }
}
