//! A check (full-apps FA-R7): the tables are made in memory, every question and action is
//! prepared, and the questions run with no rows and then with those of `sample.sql`. When the app
//! is published again, the new change files run on the old tables, and the result is compared with
//! the new ones (FA-R63). No file is opened.

use std::collections::BTreeMap;
use std::sync::Arc;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, Statement};
use vam_ask::Clock;
use vam_spec::app_ask::Column;
use vam_spec::app_core::{
    code, Fault, OldTables, Place, MAX_FAULTS, MAX_QUESTION_ROWS, MAX_WRONG_CHARS,
};
use vam_spec::app_files::sql::Sql;
use vam_spec::app_files::{self, App, Question, ValueDef, PERSON_PARAM};
use vam_spec::app_output::clip_chars;

use crate::fault::{self, At, Batch};
use crate::rows::{self, Sizes};
use crate::rule::{self, List, Step, Where};
use crate::{changes, compare, open};

/// The columns of each question, by its name.
pub type Columns = BTreeMap<String, Vec<Column>>;

/// What a check of sound files gives.
pub enum Checked {
    Columns(Columns),
    /// The columns would be over the size of an answer: the question with the most of them.
    TooMuch(Fault),
}

/// The first 20 faults by file and line, each once (FA-R4), kept as they are found, so that no
/// more than those are worked out.
#[derive(Default)]
struct Failures {
    first: Vec<Fault>,
    /// The error of a statement that the time ended.
    late: Option<rusqlite::Error>,
}

fn order(fault: &Fault) -> (&str, Option<u32>) {
    (&fault.file, fault.line)
}

impl Failures {
    /// Whether a fault of `file` at `line` or after it may still be one of the 20.
    fn takes(&self, file: &str, line: u32) -> bool {
        let last = self.first.last().map(order);
        self.first.len() < MAX_FAULTS || last.is_some_and(|last| (file, Some(line)) < last)
    }

    fn add(&mut self, fault: Fault) {
        if !self.first.contains(&fault) {
            let at = self
                .first
                .partition_point(|known| order(known) <= order(&fault));
            self.first.insert(at, fault);
            self.first.truncate(MAX_FAULTS);
        }
    }

    /// A statement that SQLite or the list of its place stopped.
    fn stopped<'a>(
        &mut self,
        conn: &mut Connection,
        batch: &mut Batch<'a>,
        at: At<'a>,
        stopped: rule::Stopped,
    ) {
        if open::stopped(&stopped.error).0 == Some(code::TOO_SLOW) {
            self.late = Some(stopped.error);
            return;
        }
        // Where it is, is found first: the near names of the fix take longer.
        if !self.takes(at.file, at.sql.line) {
            return;
        }
        let spot = fault::locate(conn, batch, &at, &stopped);
        if self.takes(spot.file, spot.line) {
            self.add(fault::explain(conn, at, spot, &stopped));
        }
    }
}

/// Makes the tables: each statement of `tables.sql` under its list.
fn make_tables<'a>(conn: &mut Connection, batch: &mut Batch<'a>, failed: &mut Failures) {
    for sql in &batch.app.tables {
        let at = At {
            file: "tables.sql",
            place: None,
            sql,
            under: Where::Tables,
        };
        step(conn, batch, at, failed);
    }
}

/// Makes the old tables in a database of their own, runs the new change files on them, and notes
/// where the result is not `want`, or the change that failed.
fn compare_old<'a>(
    want: &Connection,
    batch: &mut Batch<'a>,
    old: &OldTables,
    clock: &Arc<Clock>,
    failed: &mut Failures,
) -> rusqlite::Result<()> {
    let mut conn = open::memory(clock)?;
    let mut list = List::default();
    for sql in app_files::cut_tables(&old.tables) {
        // It was published, so a failure says nothing about the new files.
        list.under(&mut conn, Where::Tables, |conn| {
            conn.prepare(&sql.text)?.raw_execute().map(drop)
        })
        .map_err(|stopped| stopped.error)?;
    }
    // The switch does nothing inside a transaction.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, false)?;
    conn.execute_batch("BEGIN")?;
    let app = batch.app;
    for change in app.changes.iter().skip(old.changes as usize) {
        for sql in &change.statements {
            if let Err(stopped) = changes::apply(&mut conn, &mut list, sql) {
                let at = At {
                    file: &change.file,
                    place: None,
                    sql,
                    under: Where::Change(Step::of(sql)),
                };
                // What comes after would only fail because of it.
                failed.stopped(&mut conn, batch, at, stopped);
                return Ok(());
            }
        }
    }
    for fault in compare::differences(want, &conn)? {
        failed.add(fault);
    }
    Ok(())
}

/// Checks `app` with SQLite: the columns of its questions, or the faults of what failed. `old` is
/// what is published, if something is. An error is one that says nothing about the files, such as
/// that the time is over.
pub fn check(
    app: &App,
    old: Option<&OldTables>,
    clock: &Arc<Clock>,
) -> rusqlite::Result<Result<Checked, Vec<Fault>>> {
    let mut conn = open::memory(clock)?;
    let mut batch = Batch::new(app);
    let mut failed = Failures::default();
    make_tables(&mut conn, &mut batch, &mut failed);
    // What was made may still be no table: a view of the same name takes the place of
    // `create table if not exists`.
    if failed.first.is_empty() && failed.late.is_none() && !open::has_tables(&conn)? {
        failed.add(app_files::no_table());
    }
    // Without its tables the rest would only say that they are missing.
    if let Some(late) = failed.late.take() {
        return Err(late);
    }
    if !failed.first.is_empty() {
        return Ok(Err(failed.first));
    }
    if let Some(old) = old {
        compare_old(&conn, &mut batch, old, clock, &mut failed)?;
    }

    let mut columns = Columns::new();
    let mut sizes = Sizes::default();
    let mut sound = Vec::new();
    for question in &app.questions {
        if let Some(found) = prepare_question(&mut conn, &mut batch, question, &mut failed) {
            sizes.add(question, rows::json_size(&found));
            if sizes.over() {
                columns.clear();
            } else {
                columns.insert(question.name.clone(), found);
            }
            sound.push(question);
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
            let prepared = batch.list.under(&mut conn, at.under, |conn| {
                Ok(unknown_param(
                    &conn.prepare(&sql.text)?,
                    &action.values,
                    true,
                ))
            });
            match prepared {
                Ok(None) => {}
                Ok(Some(name)) => failed.add(param_fault(at, &name)),
                Err(stopped) => failed.stopped(&mut conn, &mut batch, at, stopped),
            }
        }
    }

    run_questions(&mut conn, &mut batch, &sound, &mut failed);
    if !app.sample.is_empty() {
        for sql in &app.sample {
            step(&mut conn, &mut batch, sample(sql), &mut failed);
        }
        run_questions(&mut conn, &mut batch, &sound, &mut failed);
    }

    if let Some(late) = failed.late {
        return Err(late);
    }
    Ok(if !failed.first.is_empty() {
        Err(failed.first)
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

/// The second lock of the parameters, after the reader's (FA-R3): the first one that SQLite found
/// in `statement` and that is not `:name` of one of the `values`, by its name in SQLite. A
/// parameter without a name is `?`. An action, and nothing else, may also use `:person` (TA-R180).
fn unknown_param(statement: &Statement<'_>, values: &[ValueDef], action: bool) -> Option<String> {
    (1..=statement.parameter_count()).find_map(|at| {
        let name = statement.parameter_name(at).unwrap_or("?");
        let known = name
            .strip_prefix(':')
            .is_some_and(|name| values.iter().any(|value| value.name == name))
            || (action && name == PERSON_PARAM);
        (!known).then(|| name.to_string())
    })
}

fn param_fault(at: At<'_>, name: &str) -> Fault {
    let wrong = format!("`{name}` is read as a value, and none of this name is given here");
    Fault {
        file: at.file.to_string(),
        line: Some(at.sql.line),
        place: at.place,
        wrong: clip_chars(&wrong, MAX_WRONG_CHARS),
        fix: "Write the text or number itself, or in an action `:name` of a value of its header."
            .to_string(),
    }
}

/// Prepares and runs one statement that takes no values, and drops the rows that it gives.
fn step<'a>(conn: &mut Connection, batch: &mut Batch<'a>, at: At<'a>, failed: &mut Failures) {
    let done = batch.list.under(conn, at.under, |conn| {
        let mut statement = conn.prepare(&at.sql.text)?;
        if let Some(name) = unknown_param(&statement, &[], false) {
            return Ok(Some(name));
        }
        let mut rows = statement.raw_query();
        while rows.next()?.is_some() {}
        Ok(None)
    });
    match done {
        Ok(None) => {}
        Ok(Some(name)) => failed.add(param_fault(at, &name)),
        Err(stopped) => failed.stopped(conn, batch, at, stopped),
    }
}

fn question_at(question: &Question) -> At<'_> {
    At {
        file: "queries.sql",
        place: Some(Place::Question(question.name.clone())),
        sql: &question.sql,
        under: Where::Question,
    }
}

/// The columns of a question, or `None` with its fault noted.
fn prepare_question<'a>(
    conn: &mut Connection,
    batch: &mut Batch<'a>,
    question: &'a Question,
    failed: &mut Failures,
) -> Option<Vec<Column>> {
    let prepared = batch.list.under(conn, Where::Question, |conn| {
        let statement = conn.prepare(&question.sql.text)?;
        Ok((
            unknown_param(&statement, &[], false),
            rows::columns(&statement),
        ))
    });
    match prepared {
        Ok((Some(name), _)) => failed.add(param_fault(question_at(question), &name)),
        Ok((None, Ok(columns))) => return Some(columns),
        Ok((None, Err(bad))) => failed.add(rows::column_fault(question, bad).fault),
        Err(stopped) => failed.stopped(conn, batch, question_at(question), stopped),
    }
    None
}

/// Runs each question as a look would: of `:many` up to one row more than it may give, the first
/// of `:one`.
fn run_questions<'a>(
    conn: &mut Connection,
    batch: &mut Batch<'a>,
    questions: &[&'a Question],
    failed: &mut Failures,
) {
    for question in questions {
        let done = batch.list.under(conn, Where::Question, |conn| {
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
            failed.stopped(conn, batch, question_at(question), stopped);
        }
    }
}
