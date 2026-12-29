//! A check (full-apps FA-R7): the tables are made in memory, every question and action is
//! prepared, and the questions run with no rows and then with those of `sample.sql`. No file is
//! opened.

use std::collections::BTreeMap;
use std::sync::Arc;

use rusqlite::Connection;
use vam_ask::Clock;
use vam_spec::app_ask::Column;
use vam_spec::app_core::Place;
use vam_spec::app_files::sql::Sql;
use vam_spec::app_files::{App, Question};

use crate::fault::{self, At};
use crate::open;
use crate::rows::{self, Failed};
use crate::rule::{self, Where};

/// The columns of each question, by its name.
pub type Columns = BTreeMap<String, Vec<Column>>;

/// Makes the tables: each statement of `tables.sql` under its list. Gives those that failed.
pub fn make_tables(conn: &mut Connection, app: &App) -> Vec<Failed> {
    app.tables
        .iter()
        .filter_map(|sql| {
            let at = At {
                file: "tables.sql",
                place: None,
                sql,
                under: Where::Tables,
            };
            step(conn, app, at)
        })
        .collect()
}

/// Checks `app` with SQLite: the columns of its questions, or all that failed.
pub fn check(app: &App, clock: &Arc<Clock>) -> rusqlite::Result<Result<Columns, Vec<Failed>>> {
    let mut conn = open::memory(clock)?;
    let mut failed = make_tables(&mut conn, app);
    // Without its tables the rest would only say that they are missing.
    if !failed.is_empty() {
        return Ok(Err(failed));
    }

    let mut columns = Columns::new();
    let mut sound = Vec::new();
    for question in &app.questions {
        match prepare_question(&mut conn, app, question) {
            Ok(found) => {
                columns.insert(question.name.clone(), found);
                sound.push(question);
            }
            Err(bad) => failed.push(*bad),
        }
    }
    for action in &app.actions {
        for sql in &action.statements {
            let at = At {
                file: "actions.sql",
                place: Some(Place::Action(action.name.clone())),
                sql,
                under: Where::Action,
            };
            let prepared = rule::under(&mut conn, at.under, |conn| {
                conn.prepare(&sql.text).map(drop)
            });
            if let Err(stopped) = prepared {
                failed.push(of(&mut conn, app, at, stopped));
            }
        }
    }

    run_questions(&mut conn, app, &sound, &mut failed);
    if !app.sample.is_empty() {
        for sql in &app.sample {
            failed.extend(step(&mut conn, app, sample(sql)));
        }
        run_questions(&mut conn, app, &sound, &mut failed);
    }

    Ok(if failed.is_empty() {
        Ok(columns)
    } else {
        Err(failed)
    })
}

fn sample(sql: &Sql) -> At<'_> {
    At {
        file: "sample.sql",
        place: None,
        sql,
        under: Where::Sample,
    }
}

fn of(conn: &mut Connection, app: &App, at: At<'_>, stopped: rule::Stopped) -> Failed {
    Failed {
        fault: fault::of(conn, app, at, &stopped),
        error: Some(stopped.error),
    }
}

/// Prepares and runs one statement, and drops the rows that it gives.
fn step(conn: &mut Connection, app: &App, at: At<'_>) -> Option<Failed> {
    let done = rule::under(conn, at.under, |conn| {
        let mut statement = conn.prepare(&at.sql.text)?;
        let mut rows = statement.raw_query();
        while rows.next()?.is_some() {}
        Ok(())
    });
    done.err().map(|stopped| of(conn, app, at, stopped))
}

fn prepare_question(
    conn: &mut Connection,
    app: &App,
    question: &Question,
) -> Result<Vec<Column>, Box<Failed>> {
    let prepared = rule::under(conn, Where::Question, |conn| {
        Ok(rows::columns(&conn.prepare(&question.sql.text)?))
    });
    match prepared {
        Ok(Ok(columns)) => Ok(columns),
        Ok(Err(bad)) => Err(Box::new(rows::column_fault(question, bad))),
        Err(stopped) => Err(Box::new(rows::question_fault(conn, app, question, stopped))),
    }
}

/// Runs each question as a look would: all rows of `:many`, the first of `:one`.
fn run_questions(
    conn: &mut Connection,
    app: &App,
    questions: &[&Question],
    failed: &mut Vec<Failed>,
) {
    for question in questions {
        let done = rule::under(conn, Where::Question, |conn| {
            let mut statement = conn.prepare(&question.sql.text)?;
            let mut rows = statement.raw_query();
            while rows.next()?.is_some() && question.many {}
            Ok(())
        });
        if let Err(stopped) = done {
            failed.push(rows::question_fault(conn, app, question, stopped));
        }
    }
}
