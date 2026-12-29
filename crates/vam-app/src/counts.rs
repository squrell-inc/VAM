//! No data is lost (full-apps FA-R71): the rows of each table and the values of each column that is
//! not null are counted before the changes and after them. At each `alter table` the names are
//! followed, so that what has a new name counts under it, and a column that goes is seen at once.
//!
//! It only counts: a value that an `update` replaces by another, and a row deleted for one added,
//! are not noticed.

use rusqlite::Connection;
use vam_spec::app_core::{Fault, MAX_WRONG_CHARS};
use vam_spec::app_files::sql::Sql;
use vam_spec::app_output::clip_chars;

use crate::rule::Step;

/// Most columns that one `select` counts; a table may have more than a `select` may give.
const AT_ONCE: usize = 500;

/// A table and its columns, by name.
type Tables = Vec<(String, Vec<String>)>;

/// A table that had rows before the changes, under the name that it has now.
struct Held {
    name: String,
    rows: i64,
    /// Its columns that had values, each with how many.
    columns: Vec<(String, i64)>,
}

/// What the data held before the changes.
pub struct Kept {
    held: Vec<Held>,
    /// The tables as they are after the last statement.
    now: Tables,
}

/// SQLite takes a name for the same in any letter case.
fn same(one: &str, other: &str) -> bool {
    one.eq_ignore_ascii_case(other)
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The columns of the table `name` in `tables`.
fn of<'a>(tables: &'a Tables, name: &str) -> Option<&'a [String]> {
    let found = tables.iter().find(|(table, _)| same(table, name));
    found.map(|(_, columns)| columns.as_slice())
}

/// Adds `more` to the held `columns`. Two that have one name now are one, with the values of both.
fn add(columns: &mut Vec<(String, i64)>, more: impl IntoIterator<Item = (String, i64)>) {
    for (name, values) in more {
        match columns.iter_mut().find(|(column, _)| same(column, &name)) {
            Some(column) => column.1 += values,
            None => columns.push((name, values)),
        }
    }
}

/// The names of the tables that are in `one` and not in `other`.
fn only_in<'a>(one: &'a Tables, other: &Tables) -> Vec<&'a str> {
    let names = one.iter().map(|(name, _)| name.as_str());
    names.filter(|name| of(other, name).is_none()).collect()
}

fn names(conn: &Connection, sql: &str, column: usize) -> rusqlite::Result<Vec<String>> {
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.raw_query();
    let mut names = Vec::new();
    while let Some(row) = rows.next()? {
        names.push(row.get(column)?);
    }
    Ok(names)
}

/// The tables of the app's data. SQLite's own and virtual ones, which no change can touch, are
/// left out.
fn tables(conn: &Connection) -> rusqlite::Result<Tables> {
    let all = names(
        conn,
        "SELECT name FROM main.sqlite_schema
         WHERE type = 'table' AND rootpage > 0 AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
         ORDER BY name",
        0,
    )?;
    all.into_iter()
        .map(|table| {
            // Not `pragma_table_xinfo`, a name that a table of the app may take.
            let sql = format!("PRAGMA main.table_xinfo({})", quoted(&table));
            let columns = names(conn, &sql, 1)?;
            Ok((table, columns))
        })
        .collect()
}

/// The rows of `table`, and how many values each of `columns` has.
fn count(conn: &Connection, table: &str, columns: &[&str]) -> rusqlite::Result<(i64, Vec<i64>)> {
    let from = format!("FROM main.{}", quoted(table));
    let rows = conn.query_row(&format!("SELECT count(*) {from}"), [], |row| row.get(0))?;
    let mut values = Vec::with_capacity(columns.len());
    for part in columns.chunks(AT_ONCE) {
        let counts: Vec<String> = part
            .iter()
            .map(|column| format!("count({})", quoted(column)))
            .collect();
        let sql = format!("SELECT {} {from}", counts.join(", "));
        conn.query_row(&sql, [], |row| {
            for at in 0..part.len() {
                values.push(row.get(at)?);
            }
            Ok(())
        })?;
    }
    Ok((rows, values))
}

/// The fault of `what`, which had `had` rows or values and lost `lost` of them. The caller says in
/// which file.
fn would_lose(what: String, kind: &str, had: i64, lost: i64, keep: &str) -> Fault {
    let kind = if had == 1 {
        kind.to_string()
    } else {
        format!("{kind}s")
    };
    let lost = match (lost == had, had) {
        (true, 1) => "it".to_string(),
        (true, _) => "them".to_string(),
        (false, _) => format!("{lost} of them"),
    };
    let wrong = format!("{what} has {had} {kind} and would lose {lost}");
    Fault {
        file: String::new(),
        line: None,
        place: None,
        wrong: clip_chars(&wrong, MAX_WRONG_CHARS),
        fix: format!("Keep the {keep}, and leave it out of the screen"),
    }
}

fn rows_lost(table: &Held, lost: i64) -> Fault {
    let what = format!("table {}", table.name);
    would_lose(what, "row", table.rows, lost, "table")
}

fn values_lost(table: &str, column: &str, had: i64, lost: i64) -> Fault {
    let what = format!("column {column} of table {table}");
    would_lose(what, "value", had, lost, "column")
}

impl Kept {
    /// What was held under `old` is under `new`. A table that is held under `new` already was
    /// dropped, and what it had must be there too: the two are one, with the rows of both.
    fn rename(&mut self, old: &str, new: &str) {
        let Some(at) = self.held.iter().position(|table| same(&table.name, old)) else {
            return;
        };
        let mut moved = self.held.remove(at);
        moved.name = new.to_string();
        match self.held.iter_mut().find(|table| same(&table.name, new)) {
            Some(table) => {
                table.rows += moved.rows;
                add(&mut table.columns, moved.columns);
            }
            None => self.held.insert(at, moved),
        }
    }

    /// Counts what there is, before the first change.
    pub fn of(conn: &Connection) -> rusqlite::Result<Kept> {
        let now = tables(conn)?;
        let mut held = Vec::new();
        for (name, columns) in &now {
            let all: Vec<&str> = columns.iter().map(String::as_str).collect();
            let (rows, values) = count(conn, name, &all)?;
            // What is empty may be dropped.
            if rows > 0 {
                let columns = columns.iter().cloned().zip(values);
                held.push(Held {
                    name: name.clone(),
                    rows,
                    columns: columns.filter(|(_, values)| *values > 0).collect(),
                });
            }
        }
        Ok(Kept { held, now })
    }

    /// Follows what `sql`, which has just run, did to the names. The inner `Err` is a column that
    /// an `alter table` took away with its values.
    pub fn after(&mut self, conn: &Connection, sql: &Sql) -> rusqlite::Result<Result<(), Fault>> {
        let step = Step::of(sql);
        // Rows change no table.
        if step == Step::Rows {
            return Ok(Ok(()));
        }
        let before = std::mem::replace(&mut self.now, tables(conn)?);
        // A `create` or a `drop` gives nothing a new name: a table made anew counts under the
        // name that it gets.
        if step != Step::Alter {
            return Ok(Ok(()));
        }
        if let ([old], [new]) = (
            only_in(&before, &self.now).as_slice(),
            only_in(&self.now, &before).as_slice(),
        ) {
            let new = new.to_string();
            self.rename(old, &new);
            return Ok(Ok(()));
        }
        for (name, columns) in &before {
            let Some(after) = of(&self.now, name) else {
                continue;
            };
            let mut held = self.held.iter_mut().filter(|table| same(&table.name, name));
            if after.len() == columns.len() {
                // A column that has a new name is still at its place.
                let renamed = columns.iter().zip(after).find(|(old, new)| !same(old, new));
                if let Some((old, new)) = renamed {
                    for table in held {
                        let columns = std::mem::take(&mut table.columns);
                        let named = columns.into_iter().map(|(column, values)| {
                            let column = if same(&column, old) {
                                new.clone()
                            } else {
                                column
                            };
                            (column, values)
                        });
                        add(&mut table.columns, named);
                    }
                }
                continue;
            }
            // Gone at once, so that adding it again does not hide it.
            let is_gone = |column: &str| {
                columns.iter().any(|c| same(c, column)) && !after.iter().any(|c| same(c, column))
            };
            let gone =
                held.find_map(|table| table.columns.iter().find(|(column, _)| is_gone(column)));
            if let Some((column, had)) = gone {
                return Ok(Err(values_lost(name, column, *had, *had)));
            }
        }
        Ok(Ok(()))
    }

    /// Counts again after `file`. The inner `Err` is the first table or column that has less.
    pub fn check(&self, conn: &Connection, file: &str) -> rusqlite::Result<Result<(), Fault>> {
        let now = tables(conn)?;
        let lost = |mut fault: Fault| {
            fault.file = file.to_string();
            Ok(Err(fault))
        };
        for table in &self.held {
            let Some(columns) = of(&now, &table.name) else {
                return lost(rows_lost(table, table.rows));
            };
            let (there, gone): (Vec<_>, Vec<_>) = table
                .columns
                .iter()
                .partition(|(column, _)| columns.iter().any(|c| same(c, column)));
            let counted: Vec<&str> = there.iter().map(|(column, _)| column.as_str()).collect();
            let (rows, values) = count(conn, &table.name, &counted)?;
            if rows < table.rows {
                return lost(rows_lost(table, table.rows - rows));
            }
            if let Some((column, had)) = gone.first() {
                return lost(values_lost(&table.name, column, *had, *had));
            }
            for ((column, had), left) in there.into_iter().zip(values) {
                if left < *had {
                    return lost(values_lost(&table.name, column, *had, had - left));
                }
            }
        }
        Ok(Ok(()))
    }
}
