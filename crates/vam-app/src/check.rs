//! A check (full-apps FA-R7): the tables are made in memory, every question and action is
//! prepared, and the questions run with no rows and then with those of `sample.sql`. No file is
//! opened.

use std::collections::BTreeMap;
use std::sync::Arc;

use rusqlite::{Connection, Statement};
use vam_ask::Clock;
use vam_spec::app_ask::Column;
use vam_spec::app_core::{Fault, Place, MAX_QUESTION_ROWS, MAX_WRONG_CHARS};
use vam_spec::app_files::sql::Sql;
use vam_spec::app_files::{self, App, Question, ValueDef};
use vam_spec::app_output::clip_chars;

use crate::fault::{self, At};
use crate::open;
use crate::rows::{self, Failed, Sizes};
use crate::rule::{self, List, Where};

/// The columns of each question, by its name.
pub type Columns = BTreeMap<String, Vec<Column>>;

/// What a check of sound files gives.
pub enum Checked {
    Columns(Columns),
    /// The columns would be over the size of an answer: the question with the most of them.
    TooMuch(Fault),
}

/// Makes the tables: each statement of `tables.sql` under its list. Gives those that failed.
pub fn make_tables(conn: &mut Connection, list: &mut List, app: &App) -> Vec<Failed> {
    app.tables
        .iter()
        .filter_map(|sql| {
            let at = At {
                file: "tables.sql",
                place: None,
                sql,
                under: Where::Tables,
            };
            step(conn, list, app, at)
        })
        .collect()
}

/// Checks `app` with SQLite: the columns of its questions, or all that failed.
pub fn check(app: &App, clock: &Arc<Clock>) -> rusqlite::Result<Result<Checked, Vec<Failed>>> {
    let mut conn = open::memory(clock)?;
    let mut list = List::default();
    let mut failed = make_tables(&mut conn, &mut list, app);
    // What was made may still be no table: a view of the same name takes the place of
    // `create table if not exists`.
    if failed.is_empty() && !open::has_tables(&conn)? {
        failed.push(Failed {
            fault: app_files::no_table(),
            error: None,
        });
    }
    // Without its tables the rest would only say that they are missing.
    if !failed.is_empty() {
        return Ok(Err(failed));
    }

    let mut columns = Columns::new();
    let mut sizes = Sizes::default();
    let mut sound = Vec::new();
    for question in &app.questions {
        match prepare_question(&mut conn, &mut list, app, question) {
            Ok(found) => {
                sizes.add(question, rows::json_size(&found));
                if sizes.over() {
                    columns.clear();
                } else {
                    columns.insert(question.name.clone(), found);
                }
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
            let prepared = list.under(&mut conn, at.under, |conn| {
                Ok(unknown_param(&conn.prepare(&sql.text)?, &action.values))
            });
            match prepared {
                Ok(None) => {}
                Ok(Some(name)) => failed.push(param_fault(at, &name)),
                Err(stopped) => failed.push(of(&mut conn, app, at, stopped)),
            }
        }
    }

    run_questions(&mut conn, &mut list, app, &sound, &mut failed);
    if !app.sample.is_empty() {
        for sql in &app.sample {
            failed.extend(step(&mut conn, &mut list, app, sample(sql)));
        }
        run_questions(&mut conn, &mut list, app, &sound, &mut failed);
    }

    Ok(if !failed.is_empty() {
        Err(failed)
    } else if sizes.over() {
        Ok(Checked::TooMuch(sizes.too_much()))
    } else {
        Ok(Checked::Columns(columns))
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

/// The second lock of the parameters, after the reader's (FA-R3): the first one that SQLite found
/// in `statement` and that is not `:name` of one of the `values`, by its name in SQLite. A
/// parameter without a name is `?`.
fn unknown_param(statement: &Statement<'_>, values: &[ValueDef]) -> Option<String> {
    (1..=statement.parameter_count()).find_map(|at| {
        let name = statement.parameter_name(at).unwrap_or("?");
        let known = name
            .strip_prefix(':')
            .is_some_and(|name| values.iter().any(|value| value.name == name));
        (!known).then(|| name.to_string())
    })
}

fn param_fault(at: At<'_>, name: &str) -> Failed {
    let wrong = format!("`{name}` is read as a value, and none of this name is given here");
    Failed {
        fault: Fault {
            file: at.file.to_string(),
            line: Some(at.sql.line),
            place: at.place,
            wrong: clip_chars(&wrong, MAX_WRONG_CHARS),
            fix:
                "Write the text or number itself, or in an action `:name` of a value of its header."
                    .to_string(),
        },
        error: None,
    }
}

/// Prepares and runs one statement that takes no values, and drops the rows that it gives.
fn step(conn: &mut Connection, list: &mut List, app: &App, at: At<'_>) -> Option<Failed> {
    let done = list.under(conn, at.under, |conn| {
        let mut statement = conn.prepare(&at.sql.text)?;
        if let Some(name) = unknown_param(&statement, &[]) {
            return Ok(Some(name));
        }
        let mut rows = statement.raw_query();
        while rows.next()?.is_some() {}
        Ok(None)
    });
    match done {
        Ok(None) => None,
        Ok(Some(name)) => Some(param_fault(at, &name)),
        Err(stopped) => Some(of(conn, app, at, stopped)),
    }
}

fn prepare_question(
    conn: &mut Connection,
    list: &mut List,
    app: &App,
    question: &Question,
) -> Result<Vec<Column>, Box<Failed>> {
    let prepared = list.under(conn, Where::Question, |conn| {
        let statement = conn.prepare(&question.sql.text)?;
        Ok((unknown_param(&statement, &[]), rows::columns(&statement)))
    });
    match prepared {
        Ok((Some(name), _)) => {
            let at = At {
                file: "queries.sql",
                place: Some(Place::Question(question.name.clone())),
                sql: &question.sql,
                under: Where::Question,
            };
            Err(Box::new(param_fault(at, &name)))
        }
        Ok((None, Ok(columns))) => Ok(columns),
        Ok((None, Err(bad))) => Err(Box::new(rows::column_fault(question, bad))),
        Err(stopped) => Err(Box::new(rows::question_fault(conn, app, question, stopped))),
    }
}

/// Runs each question as a look would: of `:many` up to one row more than it may give, the first
/// of `:one`.
fn run_questions(
    conn: &mut Connection,
    list: &mut List,
    app: &App,
    questions: &[&Question],
    failed: &mut Vec<Failed>,
) {
    for question in questions {
        let done = list.under(conn, Where::Question, |conn| {
            let mut statement = conn.prepare(&question.sql.text)?;
            let mut rows = statement.raw_query();
            let most = if question.many {
                MAX_QUESTION_ROWS + 1
            } else {
                1
            };
            for _ in 0..most {
                if rows.next()?.is_none() {
                    break;
                }
            }
            Ok(())
        });
        if let Err(stopped) = done {
            failed.push(rows::question_fault(conn, app, question, stopped));
        }
    }
}
