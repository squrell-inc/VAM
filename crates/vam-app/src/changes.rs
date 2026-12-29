//! The change files (full-apps FA-R65 to FA-R68): one statement of them, under the list of what it
//! does, which missing ones a database has, and the one transaction that runs them. The check runs
//! them on the old tables in memory, and a prepare on the data.
//!
//! A change rewrites a person's data: all of the missing ones are saved with all their checks
//! passed, or nothing of them is.

use rusqlite::config::DbConfig;
use rusqlite::{ffi, Connection};
use vam_spec::app_core::{CoreAnswer, Fault, Place, MAX_WRONG_CHARS};
use vam_spec::app_files::sql::Sql;
use vam_spec::app_files::{App, Change};
use vam_spec::app_output::clip_chars;

use crate::fault::{self, At, Batch};
use crate::rule::{self, List, Refused, Step, Where};
use crate::{answers, counts, open, rows, Run};

/// Runs one statement of a change file, and drops the rows that it gives.
///
/// The caller switches foreign keys off before its transaction begins: with them on, `drop table`
/// also deletes or empties the rows that point to the table. And after a failure it runs no more:
/// the statement may have ended the transaction.
pub fn apply(conn: &mut Connection, list: &mut List, sql: &Sql) -> Result<(), rule::Stopped> {
    let value = list.under(conn, Where::Change(Step::of(sql)), |conn| {
        let mut statement = conn.prepare(&sql.text)?;
        // The second lock of the parameters, after the reader's: a change file takes no value.
        if statement.parameter_count() > 0 {
            let name = statement.parameter_name(1).unwrap_or("?");
            return Ok(Some(name.to_string()));
        }
        let mut rows = statement.raw_query();
        while rows.next()?.is_some() {}
        Ok(None)
    })?;
    match value {
        None => Ok(()),
        Some(name) => Err(rule::Stopped {
            error: rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_AUTH), None),
            refused: Some(Refused {
                words: format!("`{name}` is read as a value, and a change file takes none"),
                name: None,
            }),
        }),
    }
}

/// The change files that did not run on the database of `conn`, by its number (FA-R66). `Err` is
/// the answer when the number can't be that of this app.
pub fn missing<'a>(conn: &Connection, app: &'a App) -> Result<&'a [Change], Box<CoreAnswer>> {
    let number: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| Box::new(answers::sqlite(&e)))?;
    usize::try_from(number)
        .ok()
        .and_then(|number| app.changes.get(number..))
        .ok_or_else(|| Box::new(answers::wrong_number(number, app.changes.len())))
}

/// Runs the missing changes in one transaction, checks what they leave and commits it (FA-R67).
/// Gives the files that ran, none when nothing was missing. `real` is for the app's own data and
/// not for the copy of a trial.
///
/// After an `Err` the database is as it was before.
pub fn run(
    conn: &mut Connection,
    app: &App,
    run: &Run,
    real: bool,
) -> Result<Vec<String>, Box<CoreAnswer>> {
    let foreign_keys = DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY;
    // Before `begin`. With them on, `drop table` also deletes or empties the rows that point to
    // the table. They are all checked before the commit instead.
    conn.set_db_config(foreign_keys, false)
        .map_err(|e| Box::new(answers::sqlite(&e)))?;
    let done = in_one_transaction(conn, app, run, real);
    // A change that failed, and a commit that did, leave the transaction open.
    open::roll_back(conn);
    // It can't fail: the same call has just worked. And saved changes must not be told as failed.
    let _ = conn.set_db_config(foreign_keys, true);
    done
}

/// Leaves the transaction open when it does not commit.
fn in_one_transaction(
    conn: &mut Connection,
    app: &App,
    run: &Run,
    real: bool,
) -> Result<Vec<String>, Box<CoreAnswer>> {
    // It takes the right to write first, so that of two the second reads the new number.
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| Box::new(answers::sqlite(&e)))?;
    let missing = missing(conn, app)?;
    let Some(last) = missing.last() else {
        return Ok(Vec::new());
    };
    if real {
        // Changes run, so a prepare has all of its time (FA-R69).
        run.end_with_the_request();
    }
    let mut kept = counts::Kept::of(conn).map_err(|e| errored(&last.file, &e))?;
    let mut batch = Batch::new(app);
    for change in missing {
        for sql in &change.statements {
            statement(conn, &mut batch, &change.file, sql)?;
            let lost = kept
                .after(conn, sql)
                .map_err(|e| errored(&change.file, &e))?;
            lost.map_err(|fault| lost_data(&change.file, fault))?;
        }
        let lost = kept
            .check(conn, &change.file)
            .map_err(|e| errored(&change.file, &e))?;
        lost.map_err(|fault| lost_data(&change.file, fault))?;
    }
    references(conn, &last.file)?;
    questions(conn, &mut batch)?;
    actions(conn, &mut batch)?;

    let files: Vec<String> = missing.iter().map(|change| change.file.clone()).collect();
    conn.execute_batch(&format!("PRAGMA user_version = {}", app.changes.len()))
        .map_err(|e| errored(&last.file, &e))?;
    let committed = if real {
        run.commit_changes(conn, files.clone())
    } else {
        run.commit_tables(conn)
    };
    committed.map_err(|e| errored(&last.file, &e))?;
    Ok(files)
}

/// A fault with no line, for what is not at one place of a file.
fn about(file: &str, wrong: String, fix: &str) -> Fault {
    Fault {
        file: file.to_string(),
        line: None,
        place: None,
        wrong: clip_chars(&wrong, MAX_WRONG_CHARS),
        fix: fix.to_string(),
    }
}

/// The answer for an error of SQLite around the changes of `file`.
fn errored(file: &str, e: &rusqlite::Error) -> Box<CoreAnswer> {
    Box::new(match open::stopped(e) {
        // A full disk, too much memory and the like.
        (None, words) => answers::change_failed(about(file, words, "")),
        // `busy`, `too_slow` and `damaged` stay as they are (FA-R68).
        _ => answers::sqlite(e),
    })
}

fn lost_data(file: &str, mut fault: Fault) -> Box<CoreAnswer> {
    fault.file = file.to_string();
    Box::new(answers::change_failed(fault))
}

/// Runs one statement of `file`, and says whether what comes next may run.
fn statement<'a>(
    conn: &mut Connection,
    batch: &mut Batch<'a>,
    file: &'a str,
    sql: &'a Sql,
) -> Result<(), Box<CoreAnswer>> {
    let done = apply(conn, &mut batch.list, sql);
    // Such as `insert or rollback`: SQLite may end the transaction by itself, and then a later
    // statement would be kept.
    let ended = conn.is_autocommit();
    let at = At {
        file,
        place: None,
        sql,
        under: Where::Change(Step::of(sql)),
    };
    match done {
        Ok(()) if !ended => Ok(()),
        Ok(()) => {
            let words = "this statement ended the transaction".to_string();
            Err(Box::new(answers::change_failed(about(file, words, ""))))
        }
        Err(stopped) => Err(failed_at(conn, batch, at, stopped)),
    }
}

/// The answer for a statement of the files that did not run or can't be prepared any more.
fn failed_at<'a>(
    conn: &mut Connection,
    batch: &mut Batch<'a>,
    at: At<'a>,
    stopped: rule::Stopped,
) -> Box<CoreAnswer> {
    if open::stopped(&stopped.error).0.is_some() {
        return Box::new(answers::stopped(stopped));
    }
    let spot = fault::locate(conn, batch, &at, &stopped);
    let fault = fault::explain(conn, at, spot, &stopped);
    Box::new(answers::change_failed(fault))
}

/// The first table with rows that point to a missing one, and how many of its rows do.
fn broken(conn: &Connection) -> rusqlite::Result<Option<(String, u64)>> {
    let mut check = conn.prepare("PRAGMA main.foreign_key_check")?;
    let mut rows = check.raw_query();
    let mut found: Option<(String, u64)> = None;
    // A row with two broken references is given twice in a row.
    let mut before: Option<i64> = None;
    while let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        let rowid: Option<i64> = row.get(1)?;
        match &mut found {
            None => found = Some((table, 1)),
            Some((first, count)) if *first == table => {
                *count += u64::from(rowid.is_none() || rowid != before);
            }
            Some(_) => break,
        }
        before = rowid;
    }
    Ok(found)
}

/// No row may point to a missing one.
fn references(conn: &Connection, file: &str) -> Result<(), Box<CoreAnswer>> {
    let Some((table, count)) = broken(conn).map_err(|e| errored(file, &e))? else {
        return Ok(());
    };
    let rows = if count == 1 {
        "row that points"
    } else {
        "rows that point"
    };
    let wrong = format!("table {table} has {count} {rows} to a row that is not there");
    let fix = "Keep the rows that are pointed to, or clear what points to them.";
    Err(Box::new(answers::change_failed(about(file, wrong, fix))))
}

/// Every question can be prepared on the new tables, with columns that a page can use.
fn questions(conn: &mut Connection, batch: &mut Batch<'_>) -> Result<(), Box<CoreAnswer>> {
    let app = batch.app;
    for question in &app.questions {
        let prepared = batch.list.under(conn, Where::Question, |conn| {
            Ok(rows::columns(&conn.prepare(&question.sql.text)?))
        });
        let fault = match prepared {
            Ok(Ok(_)) => continue,
            Ok(Err(bad)) => rows::column_fault(question, bad).fault,
            Err(stopped) if open::stopped(&stopped.error).0.is_some() => {
                return Err(Box::new(answers::stopped(stopped)));
            }
            Err(stopped) => rows::question_fault(conn, app, question, stopped).fault,
        };
        return Err(Box::new(answers::change_failed(fault)));
    }
    Ok(())
}

/// Every statement of every action can be prepared on the new tables.
fn actions<'a>(conn: &mut Connection, batch: &mut Batch<'a>) -> Result<(), Box<CoreAnswer>> {
    let app = batch.app;
    for action in &app.actions {
        for sql in &action.statements {
            let prepared = batch.list.under(conn, Where::Action, |conn| {
                conn.prepare(&sql.text).map(drop)
            });
            if let Err(stopped) = prepared {
                let at = At {
                    file: "actions.sql",
                    place: Some(Place::Action(action.name.clone())),
                    sql,
                    under: Where::Action,
                };
                return Err(failed_at(conn, batch, at, stopped));
            }
        }
    }
    Ok(())
}
