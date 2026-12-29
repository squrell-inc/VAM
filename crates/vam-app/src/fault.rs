//! SQLite's error as a fault (full-apps FA-R4): the file and line, SQLite's words, and a fix with a
//! near name. SQLite seldom says where it stopped, so the name it speaks of is looked for in the
//! statement, and then in the triggers and views of `tables.sql`.

use rusqlite::config::DbConfig;
use rusqlite::Connection;
use vam_spec::app_core::{Fault, Place, MAX_FAULTS, MAX_WRONG_CHARS};
use vam_spec::app_files::sql::{tokens, Kind, Sql, Token};
use vam_spec::app_files::App;
use vam_spec::app_output::clip_chars;
use vam_spec::near::nearest;

use crate::open;
use crate::rule::{self, Where};

/// A word longer than this is near to no name, and measuring it would be slow.
const MAX_NEAR_CHARS: usize = 80;

/// The statement that failed.
pub struct At<'a> {
    pub file: &'static str,
    pub place: Option<Place>,
    pub sql: &'a Sql,
    pub under: Where,
}

/// At most 20 of `faults`, each once, by file and line.
pub fn listed(mut faults: Vec<Fault>) -> Vec<Fault> {
    faults.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    let mut listed: Vec<Fault> = Vec::new();
    for fault in faults {
        if listed.len() < MAX_FAULTS && !listed.contains(&fault) {
            listed.push(fault);
        }
    }
    listed
}

/// What SQLite's message is about.
enum About<'a> {
    Table(&'a str),
    Column {
        table: Option<&'a str>,
        column: &'a str,
    },
    /// An `insert` that names a column which the table lacks.
    NewColumn {
        table: &'a str,
        column: &'a str,
    },
    /// `"abc"` that is no column.
    DoubleQuoted(&'a str),
    Function(&'a str),
    Arguments,
    Syntax,
    Count,
    Rule,
    Other,
}

/// The last part of a name such as `main.todo`.
fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn about(message: &str) -> About<'_> {
    if let Some(name) = message.strip_prefix("no such table: ") {
        return About::Table(last(name));
    }
    if let Some(name) = message.strip_prefix("no such column: ") {
        let name = name.split(" - ").next().unwrap_or(name);
        if name.starts_with('"') {
            return About::DoubleQuoted(name.trim_matches('"'));
        }
        let mut parts = name.rsplit('.');
        let column = parts.next().unwrap_or(name);
        return About::Column {
            table: parts.next().filter(|table| *table != "main"),
            column,
        };
    }
    if let Some((table, column)) = message
        .strip_prefix("table ")
        .and_then(|rest| rest.split_once(" has no column named "))
    {
        return About::NewColumn {
            table: last(table),
            column,
        };
    }
    if let Some(name) = message.strip_prefix("no such function: ") {
        return About::Function(name);
    }
    let has = |words: &str| message.contains(words);
    if has("wrong number of arguments") {
        About::Arguments
    } else if has("syntax error") || has("incomplete input") || has("unrecognized token") {
        About::Syntax
    } else if has(" values for ") || has("values were supplied") {
        About::Count
    } else if has("constraint failed") {
        About::Rule
    } else {
        About::Other
    }
}

/// The name in quotes or not, as it is meant.
fn unquoted(name: &str) -> &str {
    name.trim_matches(['"', '`', '[', ']', '\''])
}

/// The words and names of a statement.
fn words(sql: &Sql) -> Vec<Token<'_>> {
    let mut all = tokens(&sql.text).unwrap_or_default();
    all.retain(|t| matches!(t.kind, Kind::Word | Kind::Name | Kind::Text));
    all
}

/// The line, in its file, where `sql` says `name`.
fn line_of(sql: &Sql, name: &str) -> Option<u32> {
    words(sql)
        .iter()
        .find(|t| t.kind != Kind::Text && unquoted(t.text).eq_ignore_ascii_case(name))
        .map(|t| sql.line.saturating_add(t.line.saturating_sub(1)))
}

fn says(sql: &Sql, name: &str) -> bool {
    line_of(sql, name).is_some()
}

/// Whether `sql` is `create <what>`.
fn creates(sql: &Sql, what: &str) -> bool {
    let words = words(sql);
    let is = |at: usize, word: &str| {
        words
            .get(at)
            .is_some_and(|t| t.text.eq_ignore_ascii_case(word))
    };
    is(0, "create") && is(1, what)
}

/// The first `create trigger` or `create view`, as `what` says, that names all of `names`, or else
/// the last of them.
fn made<'a>(app: &'a App, what: &str, names: &[&str]) -> Option<&'a Sql> {
    let of_kind = || app.tables.iter().filter(|sql| creates(sql, what));
    of_kind()
        .find(|sql| names.iter().all(|name| says(sql, name)))
        .or_else(|| {
            let name = names.last()?;
            of_kind().find(|sql| says(sql, name))
        })
}

/// Whether the statement can be prepared when no trigger is set off, so that the mistake is in a
/// trigger.
fn without_triggers(conn: &mut Connection, at: &At<'_>) -> bool {
    let triggers = DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER;
    let prepare = |conn: &mut Connection| {
        rule::under(conn, at.under, |conn| conn.prepare(&at.sql.text).map(drop)).is_ok()
    };
    if prepare(conn) || conn.set_db_config(triggers, false).is_err() {
        return false;
    }
    let ok = prepare(conn);
    // It can't fail: the same call has just worked.
    ok & conn.set_db_config(triggers, true).is_ok()
}

/// The statement of `tables.sql` that the mistake is in, when it is not in the one that ran.
fn elsewhere<'a>(
    conn: &mut Connection,
    app: &'a App,
    at: &At<'_>,
    names: &[&str],
) -> Option<&'a Sql> {
    // A statement of `tables.sql` is in that file already.
    if at.under == Where::Tables {
        return None;
    }
    let sets_off = matches!(at.under, Where::Action | Where::Sample);
    if sets_off && without_triggers(conn, at) {
        return made(app, "trigger", names);
    }
    if names.is_empty() || names.iter().all(|name| says(at.sql, name)) {
        return None;
    }
    made(app, "view", names).or_else(|| made(app, "trigger", names))
}

/// The names that the query gives; none when it fails.
fn names(conn: &Connection, query: &str, table: Option<&str>) -> Vec<String> {
    let read = || -> rusqlite::Result<Vec<String>> {
        let mut statement = conn.prepare(query)?;
        if let Some(table) = table {
            statement.raw_bind_parameter(1, table)?;
        }
        let mut rows = statement.raw_query();
        let mut names = Vec::new();
        while let Some(row) = rows.next()? {
            names.push(row.get(0)?);
        }
        Ok(names)
    };
    read().unwrap_or_default()
}

fn tables(conn: &Connection) -> Vec<String> {
    names(
        conn,
        "SELECT name FROM main.sqlite_schema
         WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        None,
    )
}

fn columns(conn: &Connection, table: &str) -> Vec<String> {
    names(conn, "SELECT name FROM pragma_table_xinfo(?1)", Some(table))
}

fn near(word: &str, options: &[String]) -> Option<String> {
    if word.chars().nth(MAX_NEAR_CHARS).is_some() {
        return None;
    }
    let others = options
        .iter()
        .map(String::as_str)
        .filter(|option| !option.eq_ignore_ascii_case(word));
    nearest(word, others, 1).pop()
}

/// The near column of `column`: of `table` when it is one, else of the tables that `sql` names,
/// else of any.
fn near_column(conn: &Connection, sql: &Sql, table: Option<&str>, column: &str) -> Option<String> {
    let all = tables(conn);
    let of = |wanted: &dyn Fn(&str) -> bool| {
        let found: Vec<String> = all
            .iter()
            .filter(|name| wanted(name))
            .flat_map(|name| columns(conn, name))
            .collect();
        near(column, &found)
    };
    if let Some(table) = table {
        if all.iter().any(|name| name.eq_ignore_ascii_case(table)) {
            return of(&|name| name.eq_ignore_ascii_case(table));
        }
    }
    of(&|name| says(sql, name)).or_else(|| of(&|_| true))
}

fn fix(conn: &Connection, at: &At<'_>, sql: &Sql, about: &About<'_>) -> String {
    let did_you_mean = |found: Option<String>, otherwise: &str| match found {
        Some(name) => format!("Did you mean {name}?"),
        None => otherwise.to_string(),
    };
    match *about {
        About::Table(table) => did_you_mean(
            near(table, &tables(conn)),
            "Use a table that tables.sql makes.",
        ),
        About::Column { table, column } => did_you_mean(
            near_column(conn, sql, table, column),
            "Use a column that the table has.",
        ),
        About::NewColumn { table, column } => did_you_mean(
            near_column(conn, sql, Some(table), column),
            "Use a column that the table has.",
        ),
        About::DoubleQuoted(_) => {
            "Write a text in single quotes. Double quotes are for names only.".to_string()
        }
        About::Function(_) => "Use a function that SQLite has.".to_string(),
        About::Arguments => "Give the function the arguments that it takes.".to_string(),
        About::Syntax if creates(sql, "trigger") => {
            "A trigger ends with `end` after the `;` of its last statement.".to_string()
        }
        About::Syntax => "Check the SQL at this place and before it.".to_string(),
        About::Count => "Give one value for each column.".to_string(),
        About::Rule if at.under == Where::Sample => {
            "Change the row, so that it keeps the rules of tables.sql.".to_string()
        }
        About::Rule | About::Other => "Change this statement.".to_string(),
    }
}

/// The fault for a statement that SQLite or the list of its place stopped.
pub fn of(conn: &mut Connection, app: &App, at: At<'_>, stopped: &rule::Stopped) -> Fault {
    let (_, message) = open::stopped(&stopped.error);
    let about = about(&message);
    let refused = stopped.refused.as_ref();
    // The names that the statement must hold, when the mistake is in it.
    let spoken: Vec<&str> = match (refused, &about) {
        (Some(refused), _) => refused.name.as_deref().into_iter().collect(),
        (None, About::Table(name) | About::Function(name) | About::DoubleQuoted(name)) => {
            vec![name]
        }
        (None, About::Column { column, .. }) => vec![column],
        (None, About::NewColumn { table, column }) => vec![table, column],
        (None, _) => Vec::new(),
    };
    // Where SQLite stopped, as a byte of the statement.
    let offset = match &stopped.error {
        rusqlite::Error::SqlInputError { offset, .. } => usize::try_from(*offset).ok(),
        _ => None,
    };
    let offset = offset.filter(|_| refused.is_none());
    let other = match offset {
        Some(_) => None,
        None => elsewhere(conn, app, &at, &spoken),
    };
    let (file, sql) = match other {
        Some(sql) => ("tables.sql", sql),
        None => (at.file, at.sql),
    };
    let line = offset
        .and_then(|offset| sql.text.get(..offset))
        .map(|before| {
            let newlines = u32::try_from(before.matches('\n').count()).unwrap_or(u32::MAX);
            sql.line.saturating_add(newlines)
        })
        .or_else(|| spoken.last().and_then(|name| line_of(sql, name)))
        .unwrap_or(sql.line);
    let (wrong, fix) = match refused {
        Some(refused) => {
            let words = clip_chars(&refused.words, MAX_WRONG_CHARS);
            (words, "Remove it.".to_string())
        }
        None => {
            let fix = fix(conn, &at, sql, &about);
            (message.clone(), fix)
        }
    };
    Fault {
        file: file.to_string(),
        line: Some(line),
        place: at.place,
        wrong,
        fix,
    }
}
