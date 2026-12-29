//! Running the questions of an app (full-apps FA-R9): `:many` gives a list, `:one` its first row
//! or null.

use std::collections::HashSet;

use rusqlite::{Connection, Statement};
use serde_json::{Map, Value};
use vam_ask::lock::json_value;
use vam_spec::app_ask::Column;
use vam_spec::app_core::{Fault, Place};
use vam_spec::app_files::{App, Question};

use crate::fault::{self, At};
use crate::rule::{self, Where};
use crate::Run;

/// A statement that did not run: the fault that it may be, and SQLite's error, if it was SQLite
/// that stopped it.
#[derive(Debug)]
pub struct Failed {
    pub fault: Fault,
    pub error: Option<rusqlite::Error>,
}

/// What is wrong with the names of the columns of a question, and the fix.
pub struct BadColumns {
    wrong: String,
    fix: &'static str,
}

/// The columns of a question, each with the declared type if SQLite knows it. A name is made of
/// ASCII letters, digits and `_`, the names that a page can use, and is there once.
pub fn columns(statement: &Statement<'_>) -> Result<Vec<Column>, BadColumns> {
    const FIX: &str = "Add `as total`, or another name of its own, after that column.";
    let mut seen = HashSet::new();
    let mut columns = Vec::new();
    for column in statement.columns() {
        let name = column.name();
        let plain =
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let wrong = if !plain {
            format!(
                "`{name}` is not a name for a column: it takes only a to z, A to Z, digits and _"
            )
        } else if !seen.insert(name.to_string()) {
            format!("two columns are named `{name}`")
        } else {
            columns.push(Column {
                name: name.to_string(),
                kind: column.decl_type().unwrap_or_default().to_string(),
                note: None,
            });
            continue;
        };
        return Err(BadColumns { wrong, fix: FIX });
    }
    Ok(columns)
}

/// The fault of a question whose columns have bad names.
pub fn column_fault(question: &Question, bad: BadColumns) -> Failed {
    Failed {
        fault: Fault {
            file: "queries.sql".to_string(),
            line: Some(question.sql.line),
            place: Some(Place::Question(question.name.clone())),
            wrong: bad.wrong,
            fix: bad.fix.to_string(),
        },
        error: None,
    }
}

/// The fault of a question that SQLite or the list stopped.
pub fn question_fault(
    conn: &mut Connection,
    app: &App,
    question: &Question,
    stopped: rule::Stopped,
) -> Failed {
    let at = At {
        file: "queries.sql",
        place: Some(Place::Question(question.name.clone())),
        sql: &question.sql,
        under: Where::Question,
    };
    Failed {
        fault: fault::of(conn, app, at, &stopped),
        error: Some(stopped.error),
    }
}

/// The data, by question. No part of it when one fails.
pub fn run(conn: &mut Connection, app: &App, run: &Run) -> Result<Map<String, Value>, Box<Failed>> {
    let mut state = Map::new();
    for question in &app.questions {
        run.running(&question.name);
        let answer = rule::under(conn, Where::Question, |conn| ask(conn, question));
        match answer {
            Ok(Ok(answer)) => state.insert(question.name.clone(), answer),
            Ok(Err(bad)) => return Err(Box::new(column_fault(question, bad))),
            Err(stopped) => {
                return Err(Box::new(question_fault(conn, app, question, stopped)));
            }
        };
    }
    Ok(state)
}

fn ask(conn: &Connection, question: &Question) -> rusqlite::Result<Result<Value, BadColumns>> {
    let mut statement = conn.prepare(&question.sql.text)?;
    let columns = match columns(&statement) {
        Ok(columns) => columns,
        Err(bad) => return Ok(Err(bad)),
    };
    let mut rows = statement.raw_query();
    let mut list = Vec::new();
    while let Some(row) = rows.next()? {
        let mut cells = Map::new();
        for (i, column) in columns.iter().enumerate() {
            cells.insert(column.name.clone(), json_value(row.get_ref(i)?));
        }
        list.push(Value::Object(cells));
        if !question.many {
            break;
        }
    }
    Ok(Ok(if question.many {
        Value::Array(list)
    } else {
        list.pop().unwrap_or(Value::Null)
    }))
}
