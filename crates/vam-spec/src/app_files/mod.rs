//! The reader of an app made of files (full-apps FA-R1), shared by vamd and `vam-app`. It never
//! runs SQL and needs no SQLite.
//!
//! So far it reads the questions of `queries.sql`; the other files are not read yet.

pub mod sql;

use std::collections::{BTreeMap, HashSet};

use serde_json::{json, Map, Value};

use crate::app_ask::TableNotes;
use crate::app_core::{Fault, Place, MAX_FAULTS};
pub use sql::Sql;

/// The files of an app: name inside the app folder, and text.
pub type Files = BTreeMap<String, String>;

const QUERIES: &str = "queries.sql";

/// What the files of an app say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct App {
    pub questions: Vec<Question>,
    pub actions: Vec<Action>,
    pub tables: Vec<Sql>,
    pub sample: Vec<Sql>,
    pub notes: TableNotes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    /// `:many` rather than `:one`.
    pub many: bool,
    pub sql: Sql,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub name: String,
    pub values: Vec<ValueDef>,
    pub mark: Mark,
    pub message: Option<String>,
    pub description: Option<String>,
    pub statements: Vec<Sql>,
}

/// One value that an action takes. Without a default it is required.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueDef {
    pub name: String,
    pub kind: ValueKind,
    pub default: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Text,
    Integer,
    Number,
    Date,
    Boolean,
}

impl ValueKind {
    /// The type as `app_input` knows it.
    pub fn input_type(self) -> &'static str {
        match self {
            Self::Text => "string",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Date => "date",
            Self::Boolean => "boolean",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Free,
    Ask,
}

impl Action {
    /// The values as the field map that [`crate::app_input::check_input`] takes.
    pub fn input_fields(&self) -> Value {
        let fields: Map<String, Value> = self
            .values
            .iter()
            .map(|value| {
                let def = json!({
                    "type": value.kind.input_type(),
                    "required": value.default.is_none(),
                });
                (value.name.clone(), def)
            })
            .collect();
        Value::Object(fields)
    }
}

fn fault(line: Option<u32>, place: Option<&str>, wrong: &str, fix: &str) -> Fault {
    Fault {
        file: QUERIES.to_string(),
        line,
        place: place.map(|name| Place::Question(name.to_string())),
        wrong: wrong.to_string(),
        fix: fix.to_string(),
    }
}

/// `[a-z][a-z0-9_]{0,39}`.
fn is_name(name: &str) -> bool {
    name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Reads an app's files: all they say, or at most 20 faults, by file and line.
pub fn read(files: &Files) -> Result<App, Vec<Fault>> {
    let mut faults = Vec::new();
    let questions = match files.get(QUERIES) {
        Some(source) => questions(source, &mut faults),
        None => {
            faults.push(fault(None, None, "the file is missing", "Add queries.sql."));
            Vec::new()
        }
    };
    if faults.is_empty() {
        Ok(App {
            questions,
            ..App::default()
        })
    } else {
        faults.truncate(MAX_FAULTS);
        Err(faults)
    }
}

fn questions(source: &str, faults: &mut Vec<Fault>) -> Vec<Question> {
    let parts = match sql::cut(source, true) {
        Ok(parts) => parts,
        Err(e) => {
            faults.push(fault(
                Some(e.line()),
                None,
                &e.to_string(),
                "Close or remove it.",
            ));
            return Vec::new();
        }
    };
    let mut questions = Vec::new();
    let mut names = HashSet::new();
    for part in parts {
        let mut statements = part.statements.into_iter();
        let Some(header) = part.header else {
            if let Some(sql) = statements.next() {
                faults.push(fault(
                    Some(sql.line),
                    None,
                    "a statement has no name",
                    "Write `-- name: todos :many` above it.",
                ));
            }
            continue;
        };
        let line = Some(header.line);
        let words: Vec<&str> = header.text.split_whitespace().collect();
        let (name, many) = match words.as_slice() {
            [name, ":many"] if is_name(name) => (*name, true),
            [name, ":one"] if is_name(name) => (*name, false),
            _ => {
                faults.push(fault(
                    line,
                    None,
                    "the header is not a name and `:many` or `:one`",
                    "Write it like `-- name: todos :many`; a name has small letters, digits and _.",
                ));
                continue;
            }
        };
        if !names.insert(name.to_string()) {
            faults.push(fault(
                line,
                Some(name),
                "the name is used twice",
                "Give each question its own name.",
            ));
            continue;
        }
        match (statements.next(), statements.next()) {
            (Some(sql), None) => questions.push(Question {
                name: name.to_string(),
                many,
                sql,
            }),
            (None, _) => faults.push(fault(
                line,
                Some(name),
                "there is no statement",
                "Write one `select` under the header.",
            )),
            (Some(_), Some(second)) => faults.push(fault(
                Some(second.line),
                Some(name),
                "there is more than one statement",
                "Keep one statement, or give the second its own header.",
            )),
        }
    }
    questions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(queries: &str) -> Files {
        Files::from([(QUERIES.to_string(), queries.to_string())])
    }

    #[test]
    fn the_questions_are_read_with_their_lines() {
        let app = read(&files(
            "-- name: todos :many\n-- all of them\nselect * from todo;\n\n\
             -- name: left :one\nselect count(*) as n from todo\n",
        ))
        .unwrap();
        let got: Vec<(&str, bool, u32)> = app
            .questions
            .iter()
            .map(|q| (q.name.as_str(), q.many, q.sql.line))
            .collect();
        assert_eq!(got, [("todos", true, 3), ("left", false, 6)]);
        assert_eq!(app.questions[0].sql.text, "select * from todo");
    }

    #[test]
    fn what_is_no_question_is_a_fault_and_never_dropped() {
        for (queries, line) in [
            ("select 1", 1),
            ("-- name: a\nselect 1", 1),
            ("-- name: A :one\nselect 1", 1),
            ("-- name: a :one\n", 1),
            ("-- name: a :one\nselect 1;\nselect 2", 3),
            ("-- name: a :one\nselect 1\n-- name: a :one\nselect 2", 3),
            ("-- name: a :one\nselect 'x", 2),
        ] {
            let faults = read(&files(queries)).unwrap_err();
            assert_eq!(faults[0].line, Some(line), "{queries:?}");
        }
        assert_eq!(read(&Files::new()).unwrap_err()[0].file, QUERIES);
        let many = "-- name: A :one\nselect 1\n".repeat(30);
        assert_eq!(read(&files(&many)).unwrap_err().len(), MAX_FAULTS);
    }

    #[test]
    fn the_values_of_an_action_become_fields_for_the_input_check() {
        let value = |name: &str, kind, default| ValueDef {
            name: name.to_string(),
            kind,
            default,
        };
        let action = Action {
            name: "add".to_string(),
            values: vec![
                value("title", ValueKind::Text, None),
                value("due", ValueKind::Date, Some(Value::Null)),
            ],
            mark: Mark::Free,
            message: None,
            description: None,
            statements: Vec::new(),
        };
        assert_eq!(
            action.input_fields(),
            json!({
                "title": {"type": "string", "required": true},
                "due": {"type": "date", "required": false},
            })
        );
    }
}
