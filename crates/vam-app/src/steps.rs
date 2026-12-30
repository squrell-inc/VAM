//! The allowed steps of `-- moves:` lines (full-apps FA-R263 to FA-R265). A temporary trigger
//! holds each line on the connection of a press, so nothing is stored in the app's data.
//!
//! Two things go around such a trigger, and both are refused, by the check and again by a press on
//! the triggers and tables that its data really has:
//!
//! - `replace` deletes a row and adds another one, without an update. A statement's `or replace`
//!   also holds for the triggers that it sets off, so it is refused on every table from which one
//!   leads to a ruled table.
//! - A trigger before an update of a ruled table that writes rows: it may change the row between
//!   the look of the temporary trigger and the write.

use std::collections::hash_map::RandomState;
use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher};

use rusqlite::Connection;
use vam_spec::app_core::{Fault, Place};
use vam_spec::app_files::sql::{tokens, Kind, Sql, Token};
use vam_spec::app_files::{Action, App, Steps};
use vam_spec::near::nearest;

/// What goes around the rule, or keeps it from being held.
struct Found {
    at: At,
    wrong: String,
    fix: String,
}

enum At {
    /// The `-- moves:` line.
    Line(u32),
    /// A statement of the action, and the line in it.
    Action(usize, usize, u32),
    /// A table or trigger by name, and the line in its `create`.
    Made(String, u32),
}

/// A row write of a statement.
struct Write {
    table: String,
    replace: bool,
    line: u32,
}

/// A table or trigger of the database.
struct Object {
    trigger: bool,
    name: String,
    /// The table or view that a trigger is on.
    on: String,
    sql: String,
}

fn code(sql: &str) -> Vec<Token<'_>> {
    let mut all = tokens(sql).unwrap_or_default();
    all.retain(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment));
    all
}

/// The word at `at` in small letters; empty when there is none, or it is quoted.
fn word(code: &[Token<'_>], at: usize) -> String {
    match code.get(at) {
        Some(token) if token.kind == Kind::Word => token.text.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// The name at `at` in small letters and without quotes, after its schema if it has one, and where
/// the next token is.
fn name(code: &[Token<'_>], mut at: usize) -> (String, usize) {
    if code.get(at + 1).is_some_and(|t| t.text == ".") {
        at += 2;
    }
    let Some(token) = code.get(at) else {
        return (String::new(), at);
    };
    let text = token.text;
    let inner = match text.chars().next() {
        Some(quote @ ('"' | '\'' | '`')) => {
            let inner = text.get(1..text.len() - 1).unwrap_or_default();
            inner.replace(&format!("{quote}{quote}"), &quote.to_string())
        }
        Some('[') => text.get(1..text.len() - 1).unwrap_or_default().to_string(),
        _ => text.to_string(),
    };
    (inner.to_ascii_lowercase(), at + 1)
}

/// The writes of a statement, or of a `create trigger`.
fn writes(sql: &str) -> Vec<Write> {
    let code = code(sql);
    let mut writes = Vec::new();
    for at in 0..code.len() {
        let first = word(&code, at);
        let mut next = at + 1;
        let mut replace = false;
        if matches!(first.as_str(), "insert" | "update") && word(&code, next) == "or" {
            replace = word(&code, next + 1) == "replace";
            next += 2;
        }
        match first.as_str() {
            "insert" if word(&code, next) == "into" => next += 1,
            // Not the `or replace` of the two above, and not the function `replace(`.
            "replace" if word(&code, next) == "into" => {
                if at > 0 && word(&code, at - 1) == "or" {
                    continue;
                }
                replace = true;
                next += 1;
            }
            // Not `do update set`, and not the event of a trigger.
            "update" if !matches!(word(&code, next).as_str(), "set" | "on" | "of") => {}
            "delete" if word(&code, next) == "from" => next += 1,
            _ => continue,
        }
        writes.push(Write {
            table: name(&code, next).0,
            replace,
            line: code[at].line,
        });
    }
    writes
}

/// Whether a `create trigger` runs before an update; SQLite's default time is before.
fn before_update(sql: &str) -> bool {
    let code = code(sql);
    let mut at = 1;
    while at < code.len() && word(&code, at) != "trigger" {
        at += 1;
    }
    at += 1;
    if word(&code, at) == "if" {
        at += 3;
    }
    let mut at = name(&code, at).1;
    if word(&code, at) == "before" {
        at += 1;
    }
    word(&code, at) == "update"
}

/// The line of `on conflict replace` in a `create table`.
fn conflict_replace(sql: &str) -> Option<u32> {
    let code = code(sql);
    (0..code.len())
        .find(|&at| {
            word(&code, at) == "on"
                && word(&code, at + 1) == "conflict"
                && word(&code, at + 2) == "replace"
        })
        .map(|at| code[at].line)
}

fn objects(conn: &Connection) -> rusqlite::Result<Vec<Object>> {
    let mut statement = conn.prepare(
        "SELECT type = 'trigger', name, tbl_name, sql FROM main.sqlite_schema
         WHERE type IN ('table', 'trigger') AND sql IS NOT NULL",
    )?;
    let mut rows = statement.raw_query();
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(Object {
            trigger: row.get(0)?,
            name: row.get::<_, String>(1)?.to_ascii_lowercase(),
            on: row.get::<_, String>(2)?.to_ascii_lowercase(),
            sql: row.get(3)?,
        });
    }
    Ok(all)
}

/// The first ruled table that a write of `table` can lead to, itself or through triggers.
fn leads_to<'a>(table: &str, objects: &[Object], ruled: &'a [Steps]) -> Option<&'a str> {
    let mut seen = HashSet::new();
    let mut next = vec![table.to_string()];
    while let Some(table) = next.pop() {
        if !seen.insert(table.clone()) {
            continue;
        }
        if let Some(steps) = ruled.iter().find(|s| s.table.eq_ignore_ascii_case(&table)) {
            return Some(&steps.table);
        }
        let triggers = objects.iter().filter(|o| o.trigger && o.on == table);
        for trigger in triggers {
            next.extend(writes(&trigger.sql).into_iter().map(|w| w.table));
        }
    }
    None
}

fn replaces(table: &str) -> (String, String) {
    (
        format!("`replace` goes around the allowed steps of {table}"),
        "Use `insert ... on conflict do update`, or `update`.".to_string(),
    )
}

/// The columns of a table, each with whether it is worked out from others. None when there is no
/// such table.
fn columns(conn: &Connection, table: &str) -> rusqlite::Result<Vec<(String, bool)>> {
    let mut statement = conn.prepare("SELECT name, hidden FROM pragma_table_xinfo(?1, 'main')")?;
    statement.raw_bind_parameter(1, table)?;
    let mut rows = statement.raw_query();
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push((row.get(0)?, row.get::<_, i64>(1)? != 0));
    }
    Ok(all)
}

/// Why the line of `steps` can't be held on the tables of `conn`.
fn unheld(
    conn: &Connection,
    objects: &[Object],
    steps: &Steps,
) -> rusqlite::Result<Option<(String, String)>> {
    let near = |word: &str, known: Vec<&str>| match nearest(word, known, 1).pop() {
        Some(name) => format!("Did you mean {name}?"),
        None => "Name a table and a column of tables.sql.".to_string(),
    };
    let tables = || objects.iter().filter(|o| !o.trigger);
    if !tables().any(|o| o.name.eq_ignore_ascii_case(&steps.table)) {
        let known = tables().map(|o| o.name.as_str()).collect();
        let wrong = format!("there is no table `{}`", steps.table);
        return Ok(Some((wrong, near(&steps.table, known))));
    }
    let columns = columns(conn, &steps.table)?;
    let found = columns
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&steps.column));
    Ok(match found {
        Some((_, false)) => None,
        Some((name, true)) => Some((
            format!("`{name}` is worked out from other columns, so it can't have steps"),
            "Put the steps on a column that actions write.".to_string(),
        )),
        None => {
            let known = columns.iter().map(|(name, _)| name.as_str()).collect();
            let wrong = format!("table {} has no column `{}`", steps.table, steps.column);
            Some((wrong, near(&steps.column, known)))
        }
    })
}

/// All that keeps the lines of `app` from being held on the tables of `conn`, for these actions.
fn find(conn: &Connection, app: &App, actions: &[&Action]) -> rusqlite::Result<Vec<Found>> {
    let ruled = &app.steps;
    let objects = objects(conn)?;
    let mut found = Vec::new();
    for steps in ruled {
        if let Some((wrong, fix)) = unheld(conn, &objects, steps)? {
            found.push(Found {
                at: At::Line(steps.line),
                wrong,
                fix,
            });
        }
    }
    for object in &objects {
        let ruled_table = |table: &str| ruled.iter().find(|s| s.table.eq_ignore_ascii_case(table));
        if !object.trigger {
            if let (Some(steps), Some(line)) =
                (ruled_table(&object.name), conflict_replace(&object.sql))
            {
                let (wrong, _) = replaces(&steps.table);
                found.push(Found {
                    at: At::Made(object.name.clone(), line),
                    wrong,
                    fix: "Remove `on conflict replace`.".to_string(),
                });
            }
            continue;
        }
        let writes = writes(&object.sql);
        for write in writes.iter().filter(|w| w.replace) {
            if let Some(table) = leads_to(&write.table, &objects, ruled) {
                let (wrong, fix) = replaces(table);
                found.push(Found {
                    at: At::Made(object.name.clone(), write.line),
                    wrong,
                    fix,
                });
            }
        }
        let steps = ruled_table(&object.on);
        if let (Some(steps), Some(write)) = (steps, writes.first()) {
            if before_update(&object.sql) {
                found.push(Found {
                    at: At::Made(object.name.clone(), write.line),
                    wrong: format!(
                        "a trigger before an update of {} writes rows, which goes around its \
                         allowed steps",
                        steps.table
                    ),
                    fix: "Make it `after update`.".to_string(),
                });
            }
        }
    }
    for (index, action) in actions.iter().enumerate() {
        for (number, sql) in action.statements.iter().enumerate() {
            for write in writes(&sql.text).iter().filter(|w| w.replace) {
                if let Some(table) = leads_to(&write.table, &objects, ruled) {
                    let (wrong, fix) = replaces(table);
                    found.push(Found {
                        at: At::Action(index, number, write.line),
                        wrong,
                        fix,
                    });
                }
            }
        }
    }
    Ok(found)
}

/// The statement of `tables.sql` that makes the table or trigger `wanted`.
fn made<'a>(app: &'a App, wanted: &str) -> Option<&'a Sql> {
    app.tables.iter().find(|sql| {
        let code = code(&sql.text);
        let mut at = 1;
        while matches!(
            word(&code, at).as_str(),
            "temp" | "temporary" | "table" | "trigger" | "if" | "not" | "exists"
        ) {
            at += 1;
        }
        name(&code, at).0 == wanted
    })
}

/// Why a line with `true` or `false` never matches: a column that is not of text holds them as
/// 1 and 0.
fn never_matches(conn: &Connection, steps: &Steps) -> rusqlite::Result<bool> {
    let word =
        |value: &String| value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false");
    let mut values = steps
        .allowed
        .iter()
        .flat_map(|(from, to)| std::iter::once(from).chain(to));
    if !values.any(word) {
        return Ok(false);
    }
    let mut statement = conn.prepare(
        "SELECT type FROM pragma_table_xinfo(?1, 'main') WHERE name = ?2 COLLATE NOCASE",
    )?;
    let mut rows = statement.query([&steps.table, &steps.column])?;
    let Some(row) = rows.next()? else {
        return Ok(false);
    };
    let kind = row.get::<_, String>(0)?.to_ascii_uppercase();
    Ok(kind.contains("BOOL") || kind.contains("INT"))
}

/// The faults of the `-- moves:` lines on the tables of `conn`, which the check has made.
pub fn faults(conn: &Connection, app: &App) -> rusqlite::Result<Vec<Fault>> {
    if app.steps.is_empty() {
        return Ok(Vec::new());
    }
    let actions: Vec<&Action> = app.actions.iter().collect();
    let mut found = find(conn, app, &actions)?;
    for steps in &app.steps {
        if never_matches(conn, steps)? {
            found.push(Found {
                at: At::Line(steps.line),
                wrong: format!(
                    "`{}` holds 0 and 1, so a step with true or false never matches",
                    steps.column
                ),
                fix: "Write 0 for false and 1 for true.".to_string(),
            });
        }
    }
    let in_file = |sql: &Sql, line: u32| sql.line.saturating_add(line.saturating_sub(1));
    Ok(found
        .into_iter()
        .map(|found| {
            let (file, line, place) = match found.at {
                At::Line(line) => ("tables.sql", Some(line), None),
                At::Made(name, line) => (
                    "tables.sql",
                    made(app, &name).map(|sql| in_file(sql, line)),
                    None,
                ),
                At::Action(index, number, line) => {
                    let action = actions[index];
                    (
                        action.file.as_str(),
                        Some(in_file(&action.statements[number], line)),
                        Some(Place::Action(action.name.clone())),
                    )
                }
            };
            Fault {
                file: file.to_string(),
                line,
                place,
                wrong: found.wrong,
                fix: found.fix,
            }
        })
        .collect())
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Whether `column` holds `value`: as the text, or for a number also as the number, byte for byte
/// and whatever the collation of the column is.
fn is(column: &str, value: &str) -> String {
    let number = match value.parse::<i64>() {
        Ok(number) => Some(number.to_string()),
        Err(_) => value
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .map(|number| format!("{number:?}")),
    };
    let text = format!("{column} IS {} COLLATE BINARY", text(value));
    match number {
        Some(number) => format!("({text} OR {column} IS {number})"),
        None => text,
    }
}

/// The trigger that aborts with `mark` when an update changes the column by no listed step. It is
/// not `update of` the column: that one does not fire for `set rowid =`.
fn trigger(at: usize, steps: &Steps, mark: &str) -> String {
    let column = quoted(&steps.column);
    let (old, new) = (format!("old.{column}"), format!("new.{column}"));
    let allowed: Vec<String> = steps
        .allowed
        .iter()
        .flat_map(|(from, to)| {
            let from = is(&old, from);
            let new = &new;
            to.iter()
                .map(move |to| format!("({from} AND {})", is(new, to)))
        })
        .collect();
    format!(
        "CREATE TEMP TRIGGER \"vam_steps_{at}\" BEFORE UPDATE ON main.{} \
         WHEN {old} IS NOT {new} COLLATE BINARY AND NOT ({}) \
         BEGIN SELECT RAISE(ABORT, {}); END",
        quoted(&steps.table),
        allowed.join(" OR "),
        text(mark),
    )
}

/// What a refused step is told, from the line alone (FA-R263).
fn sentence(steps: &Steps) -> String {
    let allowed: Vec<String> = steps
        .allowed
        .iter()
        .map(|(from, to)| format!("{from} to {}", to.join(" or ")))
        .collect();
    format!(
        "{} can't change like this. Allowed: {}.",
        steps.column,
        allowed.join(", ")
    )
}

/// The rules that are on for a press.
#[derive(Default)]
pub struct Held {
    /// What each trigger aborts with, and what the person is then told.
    marks: Vec<(String, String)>,
    /// The lines that are held, and the tables and triggers of the data.
    ruled: Vec<Steps>,
    objects: Vec<Object>,
}

impl Held {
    /// Why `sql`, a statement that is not in the files, such as one of logic, would go around
    /// the steps that are on: a `replace` form that reaches a ruled table (FA-R284).
    pub fn around(&self, sql: &str) -> Option<String> {
        let replaced = writes(sql).into_iter().filter(|write| write.replace);
        let table = replaced
            .into_iter()
            .find_map(|write| leads_to(&write.table, &self.objects, &self.ruled))?;
        let (wrong, fix) = replaces(table);
        Some(format!("{wrong}. {fix}"))
    }

    /// The sentence for `error`, when it is one of these triggers that stopped the statement.
    /// Only they know the marks, so an app's own `raise` is never taken for one.
    pub fn refused(&self, error: &rusqlite::Error) -> Option<&str> {
        let rusqlite::Error::SqliteFailure(_, Some(message)) = error else {
            return None;
        };
        self.marks
            .iter()
            .find(|(mark, _)| mark == message)
            .map(|(_, sentence)| sentence.as_str())
    }
}

/// Why the rules are not on.
pub enum NotHeld {
    /// The data's own tables or triggers go around them, in these words.
    Around(String),
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for NotHeld {
    fn from(error: rusqlite::Error) -> Self {
        NotHeld::Sqlite(error)
    }
}

/// Puts the rules of `app` on `conn` for a press of `action` (FA-R264). Call it in the press's
/// transaction and with no list on. It goes by the tables and triggers that the data has, and
/// holds nothing back when it can't hold all.
pub fn hold(conn: &Connection, app: &App, action: &Action) -> Result<Held, NotHeld> {
    let mut held = Held::default();
    if app.steps.is_empty() {
        return Ok(held);
    }
    if let Some(found) = find(conn, app, &[action])?.into_iter().next() {
        return Err(NotHeld::Around(found.wrong));
    }
    for (at, steps) in app.steps.iter().enumerate() {
        let random = RandomState::new().build_hasher().finish();
        let mark = format!("vam step {at} {random:016x}");
        conn.execute_batch(&trigger(at, steps, &mark))?;
        held.marks.push((mark, sentence(steps)));
    }
    held.ruled.clone_from(&app.steps);
    held.objects = objects(conn)?;
    Ok(held)
}
