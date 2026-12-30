//! The values of a press (full-apps FA-R8): checked as vamd checks them, completed with the
//! defaults, made into what SQLite is given, and shown in the message. A value never becomes SQL
//! text.

use std::collections::{BTreeMap, HashMap};

use rusqlite::types::Value as Bound;
use serde_json::{Map, Value};
use vam_spec::app_files::{slots, Action, ValueDef, ValueKind};
use vam_spec::app_input::check_input;
use vam_spec::app_output::{clip_chars, MAX_MESSAGE_CHARS};

/// The longest name of the request that is given back in words.
pub(crate) const MAX_NAME_CHARS: usize = 80;

/// What a press hands to SQLite and says once it is saved.
#[derive(Debug, Clone, PartialEq)]
pub struct Filled {
    /// By the name of the value, one for each that the action takes.
    pub values: BTreeMap<String, Bound>,
    /// The same as JSON, as logic gets them: true and false stay what they are.
    pub given: Map<String, Value>,
    /// The message with its `{name}`s filled in; empty when the action has none.
    pub message: String,
}

/// Fills in the values that were `sent`, or says which one can't be used.
pub fn fill(action: &Action, sent: &Map<String, Value>) -> Result<Filled, String> {
    let checked = check_input(Some(&action.input_fields()), sent).map_err(|e| {
        format!(
            "value `{}`: {}",
            clip_chars(&e.field, MAX_NAME_CHARS),
            e.message
        )
    })?;
    let mut values = BTreeMap::new();
    let mut given = Map::new();
    let mut shown = HashMap::new();
    for def in &action.values {
        // The value that was sent, or the default. The message shows it as it was written there:
        // the check may have made a number of a text.
        let (value, written) = match checked.get(&def.name) {
            Some(value) => (value, sent.get(&def.name)),
            None => {
                let default = def.default.as_ref().unwrap_or(&Value::Null);
                (default, Some(default))
            }
        };
        values.insert(def.name.clone(), bound(def, value)?);
        given.insert(def.name.clone(), value.clone());
        shown.insert(def.name.as_str(), words(written.unwrap_or(value)));
    }
    let template = action.message.as_deref().unwrap_or_default();
    Ok(Filled {
        values,
        given,
        message: filled(template, &shown),
    })
}

/// What SQLite is given for `value`, which is of the type of `def`, or null.
fn bound(def: &ValueDef, value: &Value) -> Result<Bound, String> {
    if value.is_null() {
        return Ok(Bound::Null);
    }
    match def.kind {
        ValueKind::Text | ValueKind::Date => {
            value.as_str().map(|text| Bound::Text(text.to_string()))
        }
        // The check lets 2^63 to 2^64 - 1 through, which SQLite can't hold.
        ValueKind::Integer => value.as_i64().map(Bound::Integer),
        ValueKind::Number => value.as_f64().map(Bound::Real),
        ValueKind::Boolean => value.as_bool().map(|on| Bound::Integer(i64::from(on))),
    }
    .ok_or_else(|| match def.kind {
        ValueKind::Integer => format!("value `{}`: does not fit 64 bits", def.name),
        _ => format!("value `{}`: is of the wrong type", def.name),
    })
}

/// A value as the message shows it: null as nothing, a text as it is.
fn words(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The message in one pass, so braces inside a value stay as they are, filled no further than its
/// limit: a value may be large and stand there many times.
fn filled(template: &str, shown: &HashMap<&str, String>) -> String {
    let mut out = String::new();
    let mut room = MAX_MESSAGE_CHARS;
    let mut add = |text: &str| {
        for c in text.chars().take(room) {
            out.push(c);
            room -= 1;
        }
    };
    let mut done = 0;
    for (at, name) in slots(template) {
        if let Some(value) = shown.get(name) {
            add(template.get(done..at).unwrap_or_default());
            add(value);
            // The braces and the name.
            done = at + name.len() + 2;
        }
    }
    add(template.get(done..).unwrap_or_default());
    out
}
