//! The values of a press (full-apps FA-R8): checked as vamd checks them, completed with the
//! defaults, made into what SQLite is given, and shown in the message. A value never becomes SQL
//! text.

use std::collections::{BTreeMap, HashMap};

use rusqlite::types::Value as Bound;
use rusqlite::Statement;
use serde_json::{Map, Value};
use vam_spec::app_files::{input_fields, slots, Action, ValueDef, ValueKind};
use vam_spec::app_input::{check_input, InputError};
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

/// The values of a press or of a place, checked and completed with the defaults.
pub(crate) struct Taken {
    /// What SQLite is given, by name.
    pub bound: BTreeMap<String, Bound>,
    /// The same as JSON: what was sent, converted to its type, or else the default.
    pub used: Map<String, Value>,
    /// Those that were sent and not left empty.
    sent: Map<String, Value>,
}

/// Checks `sent` against `defs`, for actions and places alike, or gives the field and what is
/// wrong with it.
pub(crate) fn take(defs: &[ValueDef], sent: &Map<String, Value>) -> Result<Taken, InputError> {
    let checked = check_input(Some(&input_fields(defs)), sent)?;
    let mut bound = BTreeMap::new();
    let mut used = Map::new();
    for def in defs {
        let value = checked.get(&def.name).or(def.default.as_ref());
        let value = value.unwrap_or(&Value::Null);
        let (sql, json) = match (def.kind, value) {
            (ValueKind::List, Value::Array(rows)) => list(def, rows)?,
            (ValueKind::List, _) => (Bound::Null, Value::Null),
            _ => (to_bound(def, value)?, value.clone()),
        };
        bound.insert(def.name.clone(), sql);
        used.insert(def.name.clone(), json);
    }
    Ok(Taken {
        bound,
        used,
        sent: checked,
    })
}

/// Binds each parameter of `statement` to the value of its name. A value is only ever bound.
pub(crate) fn bind(
    statement: &mut Statement<'_>,
    values: &BTreeMap<String, Bound>,
) -> rusqlite::Result<()> {
    for at in 1..=statement.parameter_count() {
        let name = statement.parameter_name(at).unwrap_or_default();
        let value = name.strip_prefix(':').and_then(|name| values.get(name));
        // SQLite would take a value that is not given as null.
        let Some(value) = value else {
            return Err(rusqlite::Error::InvalidParameterName(name.to_string()));
        };
        statement.raw_bind_parameter(at, value)?;
    }
    Ok(())
}

/// Fills in the values that were `sent`, or says which one can't be used.
pub fn fill(action: &Action, sent: &Map<String, Value>) -> Result<Filled, String> {
    let taken = take(&action.values, sent).map_err(|e| {
        format!(
            "value `{}`: {}",
            clip_chars(&e.field, MAX_NAME_CHARS),
            e.message
        )
    })?;
    // The message shows a value as it was written where it was sent: the check may have made a
    // number of a text.
    let shown: HashMap<&str, String> = action
        .values
        .iter()
        .map(|def| {
            let used = taken.used.get(&def.name);
            let shown = if def.kind == ValueKind::List {
                // A list reads as the number of its rows (FA-R296).
                used.and_then(Value::as_array)
                    .map_or(0, Vec::len)
                    .to_string()
            } else {
                let written = taken.sent.get(&def.name).and(sent.get(&def.name));
                words(written.or(used).unwrap_or(&Value::Null))
            };
            (def.name.as_str(), shown)
        })
        .collect();
    let template = action.message.as_deref().unwrap_or_default();
    Ok(Filled {
        values: taken.bound,
        given: taken.used,
        message: filled(template, &shown),
    })
}

/// The checked `rows` of the list `def`, each with all its fields: as the JSON text that SQL
/// reads with `json_each`, and as logic gets them.
fn list(def: &ValueDef, rows: &[Value]) -> Result<(Bound, Value), InputError> {
    let mut sql = Vec::with_capacity(rows.len());
    let mut json = Vec::with_capacity(rows.len());
    for (at, row) in rows.iter().enumerate() {
        let mut for_sql = Map::new();
        let mut for_logic = Map::new();
        for field in &def.fields {
            let value = row
                .get(&field.name)
                .or(field.default.as_ref())
                .unwrap_or(&Value::Null);
            // A number is real in SQL, as one that stands alone is.
            let bound = to_bound(field, value).map_err(|why| InputError {
                field: def.name.clone(),
                message: format!("row {}, value `{}`: {}", at + 1, why.field, why.message),
            })?;
            let real = match bound {
                Bound::Real(number) => Value::from(number),
                _ => value.clone(),
            };
            for_sql.insert(field.name.clone(), real);
            for_logic.insert(field.name.clone(), value.clone());
        }
        sql.push(Value::Object(for_sql));
        json.push(Value::Object(for_logic));
    }
    Ok((
        Bound::Text(Value::Array(sql).to_string()),
        Value::Array(json),
    ))
}

/// What SQLite is given for `value`, which is of the type of `def`, or null.
fn to_bound(def: &ValueDef, value: &Value) -> Result<Bound, InputError> {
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
        // Its rows are made in `list`.
        ValueKind::List => None,
    }
    .ok_or_else(|| InputError {
        field: def.name.clone(),
        message: match def.kind {
            ValueKind::Integer => "does not fit 64 bits",
            _ => "is of the wrong type",
        }
        .to_string(),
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
