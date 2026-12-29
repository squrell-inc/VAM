//! Running the questions of an app (full-apps FA-R9): `:many` gives a list, `:one` its first row
//! or null.

use rusqlite::Connection;
use serde_json::{Map, Value};
use vam_ask::lock::json_value;
use vam_spec::app_core::{Fault, Place};
use vam_spec::app_files::Question;

use crate::open::stopped;

/// The question that failed: the fault that it may be, and SQLite's error.
pub struct Failed {
    pub fault: Fault,
    pub error: rusqlite::Error,
}

/// The data, by question. No part of it when one fails.
pub fn run(conn: &Connection, questions: &[Question]) -> Result<Map<String, Value>, Box<Failed>> {
    let mut state = Map::new();
    for question in questions {
        let answer = ask(conn, question).map_err(|error| {
            Box::new(Failed {
                fault: Fault {
                    file: "queries.sql".to_string(),
                    line: Some(question.sql.line),
                    place: Some(Place::Question(question.name.clone())),
                    wrong: stopped(&error).1,
                    fix: "Change this question.".to_string(),
                },
                error,
            })
        })?;
        state.insert(question.name.clone(), answer);
    }
    Ok(state)
}

fn ask(conn: &Connection, question: &Question) -> rusqlite::Result<Value> {
    let mut statement = conn.prepare(&question.sql.text)?;
    let names: Vec<String> = statement.column_names().map(String::from).collect();
    let mut rows = statement.raw_query();
    let mut list = Vec::new();
    while let Some(row) = rows.next()? {
        let mut cells = Map::new();
        for (i, name) in names.iter().enumerate() {
            cells.insert(name.clone(), json_value(row.get_ref(i)?));
        }
        list.push(Value::Object(cells));
        if !question.many {
            break;
        }
    }
    Ok(if question.many {
        Value::Array(list)
    } else {
        list.pop().unwrap_or(Value::Null)
    })
}
