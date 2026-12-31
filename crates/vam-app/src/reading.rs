//! Reading logic with the questions and in the check (full-apps FA-R290, FA-R292 to FA-R294).

use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{json, Map, Value};
use vam_spec::app_core::{Fault, Place, LATE, MAX_QUESTION_ROWS, MAX_WRONG_CHARS};
use vam_spec::app_files::{App, Reading, LIB};
use vam_spec::app_output::clip_chars;
use vam_spec::app_place::At;

use crate::logic::{self, Ended, File, Logic};
use crate::{answers, open, Run};

/// The time of all reading logic of one place (FA-R286).
const PLACE_TIME: Duration = Duration::from_secs(2);
/// How deep a shape goes, and how many fields of one object it names.
const SHAPE_DEPTH: usize = 8;
const SHAPE_FIELDS: usize = 100;

/// The function `function` of `file`, with the helpers.
pub(crate) fn entry<'a>(app: &'a App, file: &'a str, function: &'a str) -> Logic<'a> {
    let script = |name: &str| {
        app.scripts
            .get_key_value(name)
            .map(|(name, text)| File { name, text })
    };
    Logic {
        lib: script(LIB).filter(|_| file != LIB),
        // The reader names no file that is not there.
        file: script(file).unwrap_or(File {
            name: file,
            text: "",
        }),
        function,
    }
}

/// Runs `f` with the time that all reading logic of one place has, inside what holds already.
pub(crate) fn within_place_time<T>(run: &Run, f: impl FnOnce() -> T) -> T {
    let before = run.clock.query_end();
    let own = Instant::now() + PLACE_TIME;
    run.clock
        .set_query_end(Some(before.map_or(own, |end| end.min(own))));
    let done = f();
    run.clock.set_query_end(before);
    done
}

/// What one reading logic gave.
pub(crate) struct Worked {
    pub data: Value,
    /// A list at the top was cut.
    pub more: bool,
}

/// The values of the place that `reading` takes, by their names (FA-R291). The reader has seen
/// that each screen that names it has them, with their types.
pub(crate) fn values(reading: &Reading, at: Option<&At>) -> Map<String, Value> {
    reading
        .values
        .iter()
        .filter_map(|value| {
            let given = at?.values.get(&value.name)?;
            Some((value.name.clone(), given.clone()))
        })
        .collect()
}

/// Runs one reading logic with `values`. A list at the top keeps 200 entries.
pub(crate) fn work_out(
    conn: &mut Connection,
    app: &App,
    run: &Run,
    reading: &Reading,
    values: &Map<String, Value>,
) -> Result<Worked, Ended> {
    let logic = entry(app, &reading.file, &reading.name);
    let mut data = logic::read(conn, run, &logic, values)?;
    let mut more = false;
    if let Value::Array(list) = &mut data {
        more = list.len() > MAX_QUESTION_ROWS;
        list.truncate(MAX_QUESTION_ROWS);
    }
    Ok(Worked { data, more })
}

/// The fault of reading logic that gave no result.
pub(crate) fn fault(reading: &Reading, ended: &Ended) -> Fault {
    let mut file = reading.file.clone();
    let mut line = Some(reading.line);
    let mut fix = "Fix the function.";
    let wrong = match ended {
        Ended::Failed {
            file: at,
            line: found,
            words,
        } => {
            file.clone_from(at);
            line = found.or(line.filter(|_| *at == reading.file));
            words.clone()
        }
        Ended::Stopped(message) => format!("reading logic can't use app.stop: {message}"),
        // Reading logic changes no column.
        Ended::Step(sentence) => sentence.clone(),
        Ended::TooSlow { .. } => {
            fix = "Make the function do less work.";
            LATE.to_string()
        }
        Ended::Memory { .. } => "it used more memory than it may".to_string(),
        Ended::Sql(stopped) => stopped.refused.as_ref().map_or_else(
            || open::stopped(&stopped.error).1,
            |refused| refused.words.clone(),
        ),
    };
    Fault {
        file,
        line,
        place: Some(Place::Question(reading.name.clone())),
        wrong: clip_chars(&wrong, MAX_WRONG_CHARS),
        fix: fix.to_string(),
    }
}

/// The fault of a file that can't be loaded. It names no entry, so that one mistake is told once.
pub(crate) fn load_fault(logic: &Logic<'_>, ended: &Ended) -> Fault {
    let (file, line, wrong) = match ended {
        Ended::Failed { file, line, words } => (file.clone(), *line, words.clone()),
        Ended::TooSlow { file, .. } => (file.clone(), None, answers::LATE.to_string()),
        other => (logic.file.name.to_string(), None, other.words()),
    };
    Fault {
        file,
        line,
        place: None,
        wrong: clip_chars(&wrong, MAX_WRONG_CHARS),
        fix: "Fix the JavaScript there.".to_string(),
    }
}

/// The shape of a value as a schema (FA-R294). `x-open` says that the sample may not show every
/// field.
pub(crate) fn shape(value: &Value) -> Value {
    shape_at(value, 0)
}

fn shape_at(value: &Value, depth: usize) -> Value {
    if depth == SHAPE_DEPTH {
        return json!({});
    }
    match value {
        Value::Null => json!({}),
        Value::Bool(_) => json!({"type": "boolean"}),
        Value::Number(n) if n.is_f64() => json!({"type": "number"}),
        Value::Number(_) => json!({"type": "integer"}),
        Value::String(_) => json!({"type": "string"}),
        Value::Array(list) => {
            let items = list
                .iter()
                .map(|item| shape_at(item, depth + 1))
                .reduce(merged);
            json!({"type": "array", "items": items.unwrap_or_else(|| json!({}))})
        }
        Value::Object(fields) => {
            let plain = |name: &str| {
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            };
            let properties: Map<String, Value> = fields
                .iter()
                .filter(|(name, _)| plain(name))
                .take(SHAPE_FIELDS)
                .map(|(name, value)| (name.clone(), shape_at(value, depth + 1)))
                .collect();
            json!({"type": "object", "x-open": true, "properties": properties})
        }
    }
}

/// One shape for two entries of a list: all their fields, and no type where they differ.
pub(crate) fn merged(a: Value, b: Value) -> Value {
    let unknown = |v: &Value| v.as_object().is_some_and(Map::is_empty);
    if a == b || unknown(&b) {
        return a;
    }
    if unknown(&a) {
        return b;
    }
    let kind = |v: &Value| v["type"].as_str().unwrap_or_default().to_string();
    match (kind(&a).as_str(), kind(&b).as_str()) {
        ("integer", "number") | ("number", "integer") => json!({"type": "number"}),
        ("array", "array") => {
            json!({"type": "array", "items": merged(a["items"].clone(), b["items"].clone())})
        }
        ("object", "object") => {
            let mut properties = a["properties"].as_object().cloned().unwrap_or_default();
            for (name, field) in b["properties"].as_object().into_iter().flatten() {
                let known = properties.remove(name).unwrap_or_else(|| json!({}));
                if properties.len() < SHAPE_FIELDS {
                    properties.insert(name.clone(), merged(known, field.clone()));
                }
            }
            json!({"type": "object", "x-open": true, "properties": properties})
        }
        _ => json!({}),
    }
}
