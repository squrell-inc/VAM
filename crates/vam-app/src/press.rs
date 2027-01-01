//! A press (full-apps FA-R14, FA-R15): one action in one transaction, then the questions. The
//! action is statements of SQL, or a function of `logic/` (FA-R287, FA-R288).

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use rusqlite::Connection;
use serde_json::{Map, Value};
use vam_spec::app_core::{code, By, CoreAnswer, CoreResult, Needs};
use vam_spec::app_files::sql::Sql;
use vam_spec::app_files::{Action, App, PERSON_PARAM};
use vam_spec::app_output::clip_chars;
use vam_spec::near::nearest;

use crate::logic::{self, Ended, Moves};
use crate::place::{self, Place};
use crate::rows::NoData;
use crate::rule::{self, List, Where};
use crate::steps::{self, Held, NotHeld};
use crate::values::{self, Filled, MAX_NAME_CHARS};
use crate::{answers, changes, open, prepare, reading, rows, Run, Saved};

pub fn press(
    app: &App,
    data_folder: &Path,
    name: &str,
    sent: &Map<String, Value>,
    (by, person): (By, Option<&str>),
    place: Option<&Place>,
    run: &Arc<Run>,
) -> CoreAnswer {
    // Nothing is opened, made or repaired for a press that can't run.
    let Some(action) = app.actions.iter().find(|action| action.name == name) else {
        return answers::failed(code::REFUSED, unknown(app, name));
    };
    let filled = match values::fill(action, sent) {
        Ok(filled) => filled,
        Err(words) => return answers::failed(code::REFUSED, words),
    };
    let mut conn = match prepare::ready(app, data_folder, run) {
        Ok(conn) => conn,
        Err(answer) => return *answer,
    };
    // An action never runs on tables that are older than the app (FA-R66).
    match changes::missing(&conn, app) {
        Err(answer) => return *answer,
        Ok([]) => {}
        Ok(_) => return answers::needs(Needs::Changes),
    }
    // Only logic can call `app.go`.
    let moves = action.logic.as_ref().and_then(|_| Moves::new(&app.screens));
    let saved = match &action.logic {
        None => save(&mut conn, app, action, &filled, person, run).map(|()| filled.message),
        Some(file) => call(
            &mut conn,
            app,
            action,
            file,
            &filled,
            (by, moves.clone()),
            run,
        ),
    };
    match saved {
        // Saved. Whatever happens now, the answer is `ok` (FA-R15).
        Ok(message) => {
            // Where `app.go` went, in place of where the press was sent from (FA-R289).
            let to = moves
                .and_then(|moves| moves.taken())
                .zip(place)
                .and_then(|(to, from)| place::moved(app, from, to));
            after(&mut conn, app, message, to.as_ref().or(place), run)
        }
        Err(answer) => *answer,
    }
}

fn unknown(app: &App, name: &str) -> String {
    let shown = clip_chars(name, MAX_NAME_CHARS);
    let actions = app.actions.iter().map(|action| action.name.as_str());
    // A name that was cut is near to none.
    let near = (shown == name)
        .then(|| nearest(name, actions, 1).pop())
        .flatten();
    match near {
        Some(near) => format!("there is no action `{shown}`. Did you mean {near}?"),
        None => format!("there is no action `{shown}`"),
    }
}

/// Runs the statements of `action` and commits them. When one fails, all of them are undone.
/// The allowed steps of the app are held while they run (FA-R263).
fn save(
    conn: &mut Connection,
    app: &App,
    action: &Action,
    filled: &Filled,
    person: Option<&str>,
    run: &Run,
) -> Result<(), Box<CoreAnswer>> {
    let stopped = |stopped| Box::new(answers::stopped(stopped));
    let done = conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| stopped(rule::Stopped::from(e)))
        // With no list on, as `begin`: this is VAM's own SQL.
        .and_then(|()| hold(conn, app, action))
        .and_then(|held| run_all(conn, &held, action, filled, person))
        .and_then(|()| {
            run.commit(conn, filled.message.clone())
                .map_err(|e| stopped(e.into()))
        });
    // A commit that fails, as for a deferred foreign key, leaves the transaction open.
    open::roll_back(conn);
    done
}

/// Puts the allowed steps of the app on the connection of a press (FA-R263, FA-R264), inside its
/// transaction.
fn hold(conn: &Connection, app: &App, action: &Action) -> Result<Held, Box<CoreAnswer>> {
    steps::hold(conn, app, action).map_err(|not| {
        Box::new(match not {
            NotHeld::Around(words) => answers::failed(code::REFUSED, words),
            NotHeld::Sqlite(e) => answers::stopped(e.into()),
        })
    })
}

/// Calls the function of `action` in `file` and commits what it did, only when it returns.
/// Gives what the press says: the text of the function, or else the message of the header.
fn call(
    conn: &mut Connection,
    app: &App,
    action: &Action,
    file: &str,
    filled: &Filled,
    (by, moves): (By, Option<Rc<Moves>>),
    run: &Run,
) -> Result<String, Box<CoreAnswer>> {
    let entry = reading::entry(app, file, &action.name);
    let sql = |e: rusqlite::Error| Box::new(answers::stopped(e.into()));
    conn.execute_batch("BEGIN IMMEDIATE").map_err(sql)?;
    let done = hold(conn, app, action)
        .and_then(|held| {
            logic::act(conn, run, &entry, &filled.given, by, held, moves)
                .map_err(|why| Box::new(ended(why)))
        })
        .and_then(|said| {
            let message = said.unwrap_or_else(|| filled.message.clone());
            run.commit(conn, message.clone()).map_err(sql)?;
            Ok(message)
        });
    // Whatever did not commit is undone, all of it.
    open::roll_back(conn);
    done
}

/// The answer of a press whose logic gave no result (FA-R288).
fn ended(ended: Ended) -> CoreAnswer {
    match ended {
        Ended::Sql(stopped) => answers::stopped(stopped),
        // The words of the app, as they are.
        Ended::Stopped(message) => answers::failed(code::STOPPED, message),
        Ended::Step(sentence) => answers::step_not_allowed(&sentence),
        Ended::TooSlow { .. } => answers::failed(code::TOO_SLOW, ended.words()),
        Ended::Failed { .. } | Ended::Memory { .. } => {
            answers::failed(code::REFUSED, ended.words())
        }
    }
}

fn run_all(
    conn: &mut Connection,
    held: &Held,
    action: &Action,
    filled: &Filled,
    person: Option<&str>,
) -> Result<(), Box<CoreAnswer>> {
    // It stops at the first that fails: `raise(rollback)` ends the transaction, and a later
    // statement would be kept.
    let mut list = List::default();
    for sql in &action.statements {
        step(conn, &mut list, sql, filled, person).map_err(|stopped| {
            Box::new(match held.refused(&stopped.error) {
                Some(sentence) => answers::step_not_allowed(sentence),
                None => answers::stopped(stopped),
            })
        })?;
    }
    Ok(())
}

/// Prepares, binds and runs one statement, and drops the rows that it gives.
fn step(
    conn: &mut Connection,
    list: &mut List,
    sql: &Sql,
    filled: &Filled,
    person: Option<&str>,
) -> Result<(), rule::Stopped> {
    list.under(conn, Where::Action, |conn| {
        let mut statement = conn.prepare(&sql.text)?;
        for at in 1..=statement.parameter_count() {
            let name = statement.parameter_name(at).unwrap_or_default();
            // SQLite would take a value that is not given as null.
            let missing = || rusqlite::Error::InvalidParameterName(name.to_string());
            // Who pressed is the host's word, never one of the values (TA-R179).
            if name == PERSON_PARAM {
                statement.raw_bind_parameter(at, person.ok_or_else(missing)?)?;
                continue;
            }
            let value = name
                .strip_prefix(':')
                .and_then(|name| filled.values.get(name));
            let value = value.ok_or_else(missing)?;
            statement.raw_bind_parameter(at, value)?;
        }
        let mut rows = statement.raw_query();
        while rows.next()?.is_some() {}
        Ok(())
    })
}

/// The answer of a saved press: its message and the data of the place, or that the place is gone,
/// or the question that stands in its way; and the picture to save.
fn after(
    conn: &mut Connection,
    app: &App,
    message: String,
    place: Option<&Place>,
    run: &Run,
) -> CoreAnswer {
    // Without the lock against changes no question runs.
    if let Err(e) = open::to_read(conn) {
        let (_, words) = open::stopped(&e);
        let saved = Saved::Press(message);
        return run.saved(&saved, None, &words, "Open the app again.");
    }
    let saved = CoreAnswer {
        ok: true,
        result: Some(CoreResult {
            message: message.clone(),
        }),
        ..CoreAnswer::default()
    };
    let answer = match rows::add(conn, app, run, saved, place) {
        Ok(answer) => answer,
        Err(NoData::Gone) => answers::gone_after(answers::saved_without_data(message, None)),
        Err(no_data) => answers::saved_without_data(message, no_data.into_fault()),
    };
    place::with_picture(conn, app, run, place, answer)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use vam_spec::app_files::{self, Files};

    use super::*;

    #[test]
    fn data_that_can_not_be_locked_is_named_on_the_first_question() {
        let files: Files = [
            ("app.blocks", ""),
            (
                "queries.sql",
                "-- name: first :one\nselect 1 as a;\n-- name: b :one\nselect 2",
            ),
            ("actions.sql", "-- name: a :free\nselect 1"),
            ("tables.sql", "create table t (x)"),
        ]
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .into();
        let app = app_files::read(&files).unwrap();
        let run = Run::new(Duration::from_secs(5));
        run.note_questions(&app.questions, &app.readings);
        let mut conn = Connection::open_in_memory().unwrap();
        // A transaction is open already, so `to_read` can't begin one.
        conn.execute_batch("BEGIN").unwrap();
        let got = after(&mut conn, &app, "Done".into(), None, &run);
        assert!(got.ok && got.state.is_none(), "{got:?}");
        assert_eq!(got.result.unwrap().message, "Done");
        assert_eq!(
            got.core.unwrap().faults[0].to_string(),
            "queries.sql, line 2, question first: cannot start a transaction within a \
             transaction. Open the app again."
        );
    }
}
