//! The rules and words of an app made of files that both ends need (full-apps FA-R30, FA-R44):
//! which page is one, the command that starts its core, and what a saved press says when its
//! screen could not be updated. Also what a publish makes of its files: the `page.json` that is
//! pinned with them (FA-R37) and the faults of the screen (FA-R34).

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::app_ask::{Column, TableNotes};
use crate::app_core::{CorePart, Place, LATE, TOO_MUCH};
use crate::app_files::{Action, App, Mark, Question, ValueKind};
use crate::app_manifest::{is_risky_name, DEFAULT_TIMEOUT_SECS, FORMAT};
#[cfg(feature = "blocks")]
use crate::{
    app_core::{Fault, MAX_FAULTS},
    app_files::Files,
    blocks::{check_asking, CheckOptions, Checked, Issue, Kind, Severity},
};
#[cfg(feature = "blocks")]
use vam_page::{FileSource, ReadError};

#[cfg(feature = "blocks")]
const SCREEN: &str = "app.blocks";

/// The `handler.command` of such an app. No file on the path has this name, so an old runtime
/// can't start it by chance (FA-R33).
pub const COMMAND: &str = "vam:app";

/// The key of the page's data that names the questions with more rows than it holds (FA-R48).
/// A question starts with a letter, so no question has this name.
pub const MORE: &str = "_more";

/// The name of the app whose page is at `page_path`: `Some("todo")` for `apps/todo/app.blocks`,
/// and nothing for any other path (FA-R30).
pub fn app_name(page_path: &str) -> Option<&str> {
    let name = page_path
        .strip_prefix("apps/")?
        .strip_suffix("/app.blocks")?;
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_';
    ((1..=64).contains(&name.len()) && name.bytes().all(plain)).then_some(name)
}

/// Whether the page at `page_path` is an app made of files. Every reader asks this and nothing
/// compares the text of a path itself.
pub fn is_small_app(page_path: &str) -> bool {
    app_name(page_path).is_some()
}

/// The data of a page as it is kept and drawn: `state` by question, and `_more` with the names of
/// the questions that have more rows, when there are any (FA-R48).
pub fn page_data(mut state: Map<String, Value>, more: &[String]) -> Value {
    if !more.is_empty() {
        state.insert(MORE.to_string(), json!(more));
    }
    Value::Object(state)
}

/// Why a saved press has no data (FA-R44).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unseen {
    Failed,
    TookTooLong,
    TooMuchData,
}

/// The question that a saved press without data names, and why it has none. `None` when the
/// answer names no question.
pub fn unseen(core: &CorePart) -> Option<(String, Unseen)> {
    core.faults.iter().find_map(|fault| {
        let Some(Place::Question(name)) = &fault.place else {
            return None;
        };
        let why = match fault.wrong.as_str() {
            LATE => Unseen::TookTooLong,
            TOO_MUCH => Unseen::TooMuchData,
            _ => Unseen::Failed,
        };
        Some((name.clone(), why))
    })
}

/// The message of a press that is saved but can't show its screen. It begins with "Saved", so
/// that nobody presses twice.
pub fn saved_but(question: &str, why: Unseen) -> String {
    let why = match why {
        Unseen::Failed => "failed",
        Unseen::TookTooLong => "took too long",
        Unseen::TooMuchData => "gives too much data",
    };
    format!("Saved, but the screen could not be updated: {question} {why}")
}

/// The `page.json` that VAM pins with the files of an app (FA-R37). `columns` are those of each
/// question, as the core's check gave them. `timeout_secs` is the longest time that the node
/// allows; a press gets 10 seconds, or less if the node allows less.
pub fn page_json(app: &App, columns: &BTreeMap<String, Vec<Column>>, timeout_secs: u64) -> Value {
    let actions: Map<String, Value> = app
        .actions
        .iter()
        .map(|action| (action.name.clone(), action_entry(action)))
        .collect();
    let questions: Map<String, Value> = app
        .questions
        .iter()
        .map(|q| (q.name.clone(), answer_shape(q, columns.get(&q.name))))
        .collect();
    let mut database = json!({ "file": "data/app.db" });
    if !app.notes.is_empty() {
        database["tables"] = table_notes(&app.notes);
    }
    json!({
        "v": 1,
        "format": FORMAT,
        "page": "app.blocks",
        "dataFolder": "data",
        "snapshot": "data/screen.json",
        "handler": {
            "command": [COMMAND],
            "timeoutSecs": timeout_secs.min(DEFAULT_TIMEOUT_SECS),
        },
        "actions": actions,
        "schema": { "type": "object", "properties": questions },
        "database": database,
    })
}

fn action_entry(action: &Action) -> Value {
    let input: Map<String, Value> = action
        .values
        .iter()
        .map(|value| {
            let kind = match value.kind {
                ValueKind::Text => "string",
                kind => kind.input_type(),
            };
            let mut field = json!({ "type": kind });
            match &value.default {
                None => field["required"] = json!(true),
                Some(default) => field["default"] = default.clone(),
            }
            (value.name.clone(), field)
        })
        .collect();
    let mut entry = json!({ "askFirst": action.mark == Mark::Ask, "input": input });
    if let Some(description) = &action.description {
        entry["description"] = json!(description);
    }
    entry
}

/// The schema of a question's data: a list of rows, or one row or null. Without known columns
/// the row is left open, so that the page check refuses no name in it.
fn answer_shape(question: &Question, columns: Option<&Vec<Column>>) -> Value {
    let mut row = json!({ "type": "object" });
    if let Some(columns) = columns.filter(|c| !c.is_empty()) {
        row["properties"] = columns
            .iter()
            .map(|column| (column.name.clone(), column_shape(&column.kind)))
            .collect::<Map<_, _>>()
            .into();
    }
    if question.many {
        json!({ "type": "array", "items": row })
    } else {
        row["type"] = json!(["object", "null"]);
        row
    }
}

/// The JSON type of a column that SQLite gives the declared type `declared`, and none for a type
/// that says nothing about the value.
fn column_shape(declared: &str) -> Value {
    let declared = declared.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| declared.contains(word));
    let kind = if has(&["bool"]) {
        "boolean"
    } else if has(&["int"]) {
        "integer"
    } else if has(&["char", "clob", "text", "date", "time"]) {
        "string"
    } else if has(&["real", "floa", "doub", "num", "dec"]) {
        "number"
    } else {
        return json!({});
    };
    json!({ "type": kind })
}

/// The notes as `database.tables` holds them: a table without a note has no `note`.
fn table_notes(notes: &TableNotes) -> Value {
    let tables: Map<String, Value> = notes
        .iter()
        .map(|(name, table)| {
            let mut entry = json!({ "columns": table.columns });
            if let Some(note) = &table.note {
                entry["note"] = json!(note);
            }
            (name.clone(), entry)
        })
        .collect();
    Value::Object(tables)
}

/// Checks `app.blocks` against the `page.json` of [`page_json`] (FA-R34): the program with its
/// warnings, or at most 20 faults of it and of the marks in `actions.sql`, by file and line.
#[cfg(feature = "blocks")]
pub fn page_faults(files: &Files, app: &App, page_json: &Value) -> Result<Checked, Vec<Fault>> {
    let program = files.get(SCREEN).map(String::as_str).unwrap_or_default();
    let opts = CheckOptions {
        kind: Kind::App,
        files: Some(&NoFiles),
        app: Some(app),
    };
    let schema = page_json.get("schema").cloned();
    let (checked, asking) = check_asking(program, Some(page_json), schema, &opts);

    let marks = app
        .actions
        .iter()
        .filter(|a| a.mark == Mark::Free && asking.contains(&a.name))
        .map(|a| Fault {
            file: "actions.sql".into(),
            line: Some(a.line),
            place: Some(Place::Action(a.name.clone())),
            wrong: "marked :free, but the page asks the person there (confirm, or tone danger)"
                .into(),
            fix: "Write :ask, or take the confirm and the tone off.".into(),
        });
    let mut faults: Vec<Fault> = marks.collect();
    match checked {
        Ok(checked) if faults.is_empty() => return Ok(checked),
        Ok(_) => {}
        Err(failed) => faults.extend(
            failed
                .issues
                .into_iter()
                .filter(|issue| issue.severity == Severity::Error)
                .map(|issue| Fault {
                    file: SCREEN.into(),
                    line: (issue.line > 0).then_some(issue.line),
                    place: None,
                    wrong: issue.message,
                    fix: sentence(issue.fix),
                }),
        ),
    }
    faults.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    faults.truncate(MAX_FAULTS);
    Err(faults)
}

/// A warning of [`page_faults`] as a publish shows it: `app.blocks, line 2: what. Fix.`
#[cfg(feature = "blocks")]
pub fn warning_line(warning: &Issue) -> String {
    Fault {
        file: SCREEN.into(),
        line: (warning.line > 0).then_some(warning.line),
        place: None,
        wrong: warning.message.clone(),
        fix: sentence(warning.fix.clone()),
    }
    .to_string()
}

/// `text` with a capital first letter, when it starts with a plain word: a fault puts it after a
/// full stop.
#[cfg(feature = "blocks")]
fn sentence(mut text: String) -> String {
    let word = text.split([' ', ':']).next().unwrap_or_default();
    if !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()) {
        text[..1].make_ascii_uppercase();
    }
    text
}

/// A warning for each action that is free to press and has a name like delete or send (UA-R5),
/// as [`crate::app_manifest::risky_name_warnings`] gives it for an app with `page.json`.
pub fn risky_name_warnings(app: &App) -> Vec<String> {
    app.actions
        .iter()
        .filter(|a| a.mark == Mark::Free && is_risky_name(&a.name))
        .map(|a| {
            format!(
                "actions.sql, line {}: action {} is marked :free; mark it :ask if the press can't \
                 be undone or reaches other people",
                a.line, a.name
            )
        })
        .collect()
}

/// The image files of an app made of files: it has none.
#[cfg(feature = "blocks")]
struct NoFiles;

#[cfg(feature = "blocks")]
impl FileSource for NoFiles {
    fn read(&self, _path: &str, _max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        Err(ReadError::Missing)
    }
}

#[cfg(all(test, feature = "blocks"))]
mod page_tests;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::app_core::Fault;

    #[test]
    fn only_apps_name_app_blocks_is_an_app_made_of_files() {
        let longest = "a".repeat(64);
        for name in ["todo", "a", "my-list_2", longest.as_str()] {
            let path = format!("apps/{name}/app.blocks");
            assert_eq!(app_name(&path), Some(name));
            assert!(is_small_app(&path));
        }
        let too_long = format!("apps/{}/app.blocks", "a".repeat(65));
        for path in [
            too_long.as_str(),
            "apps//app.blocks",
            "apps/Todo/app.blocks",
            "apps/to do/app.blocks",
            "apps/é/app.blocks",
            "apps/../app.blocks",
            "apps/a/b/app.blocks",
            "apps/todo/page.json",
            "apps/todo/page.blocks",
            "apps/todo/app.blocks/",
            "apps/todo/App.blocks",
            "./apps/todo/app.blocks",
            "/apps/todo/app.blocks",
            "x/apps/todo/app.blocks",
            "todo/app.blocks",
            "app.blocks",
        ] {
            assert!(!is_small_app(path), "{path}");
        }
    }

    #[test]
    fn page_data_names_the_questions_with_more_rows_only_when_there_are_any() {
        let state = json!({"todos": [{"id": 1}], "total": null});
        let Value::Object(map) = state.clone() else {
            unreachable!()
        };
        assert_eq!(page_data(map.clone(), &[]), state);
        assert_eq!(
            page_data(map, &["todos".into()]),
            json!({"todos": [{"id": 1}], "total": null, "_more": ["todos"]})
        );
    }

    fn core(place: Option<Place>, wrong: &str) -> CorePart {
        CorePart {
            faults: vec![Fault {
                file: "queries.sql".into(),
                line: Some(1),
                place,
                wrong: wrong.into(),
                fix: String::new(),
            }],
            ..CorePart::default()
        }
    }

    #[test]
    fn why_a_saved_press_has_no_data_is_read_from_the_fault() {
        let question = || Some(Place::Question("items".into()));
        for (wrong, why) in [
            (LATE, Unseen::TookTooLong),
            (TOO_MUCH, Unseen::TooMuchData),
            ("no such table: todo", Unseen::Failed),
            ("database is locked", Unseen::Failed),
            ("database disk image is malformed", Unseen::Failed),
        ] {
            assert_eq!(
                unseen(&core(question(), wrong)),
                Some(("items".into(), why)),
                "{wrong}"
            );
        }
        assert_eq!(unseen(&CorePart::default()), None);
        assert_eq!(unseen(&core(None, LATE)), None);
        assert_eq!(unseen(&core(Some(Place::Action("add".into())), LATE)), None);
    }

    #[test]
    fn each_message_of_a_saved_press_says_that_it_is_saved() {
        for (why, words) in [
            (Unseen::Failed, "failed"),
            (Unseen::TookTooLong, "took too long"),
            (Unseen::TooMuchData, "gives too much data"),
        ] {
            assert_eq!(
                saved_but("items", why),
                format!("Saved, but the screen could not be updated: items {words}")
            );
        }
    }
}
