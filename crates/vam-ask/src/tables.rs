//! The app's tables with the notes of its builder (UA-R94, UA-R95). The statements here are VAM's
//! own; the lock for the agent's query is not on yet.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;
use vam_spec::app_ask::{
    Column, Stopped, Table, TableNote, TableNotes, Tables, MAX_TABLES, MAX_TABLES_BYTES,
};

use crate::door::failed;
use crate::lock::json_bytes;
use crate::Clock;

/// Names match in any letter case.
fn by_small_name<T>(map: &BTreeMap<String, T>) -> BTreeMap<String, &T> {
    let mut small = BTreeMap::new();
    for (name, value) in map {
        small.entry(name.to_lowercase()).or_insert(value);
    }
    small
}

pub(crate) fn list(
    conn: &Connection,
    notes: &TableNotes,
    clock: &Arc<Clock>,
) -> Result<Tables, Stopped> {
    let notes = by_small_name(notes);
    let stopped = |e: rusqlite::Error| failed(&e, clock);
    // SQLite's own tables, search tables and their helper tables are left out.
    let mut names: Vec<String> = conn
        .prepare(
            "SELECT name FROM pragma_table_list
             WHERE schema = 'main' AND type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        )
        .and_then(|mut s| s.query_map([], |row| row.get(0))?.collect())
        .map_err(stopped)?;
    names.sort_by_cached_key(|name| {
        let small = name.to_lowercase();
        (!notes.contains_key(&small), small)
    });
    let mut shown = Tables::default();
    let mut by_name = Vec::new();
    let mut room = MAX_TABLES_BYTES - "[]".len();
    for name in names {
        let table = (shown.tables.len() < MAX_TABLES)
            .then(|| whole(conn, &name, notes.get(&name.to_lowercase()).copied()))
            .transpose();
        // A view whose table is gone can't be read; it is given by name.
        let table = match table {
            Err(_) if clock.late(Duration::ZERO).is_none() => None,
            other => other.map_err(stopped)?,
        };
        let size = table.as_ref().map_or(usize::MAX, |t| json_bytes(t) + 1);
        match table {
            Some(table) if size <= room => {
                room -= size;
                shown.tables.push(table);
            }
            _ => by_name.push(name),
        }
    }
    for name in by_name {
        let table = Table {
            name,
            ..Table::default()
        };
        let size = json_bytes(&table) + 1;
        if size <= room {
            room -= size;
            shown.tables.push(table);
        } else {
            shown.missing += 1;
        }
    }
    Ok(shown)
}

/// A table with its columns, their types and the notes that fit it.
fn whole(conn: &Connection, name: &str, notes: Option<&TableNote>) -> rusqlite::Result<Table> {
    let column_notes = notes.map(|n| by_small_name(&n.columns)).unwrap_or_default();
    // Hidden 1 is a hidden column of a virtual table; 2 and 3 are generated ones.
    let columns = conn
        .prepare_cached("SELECT name, type FROM pragma_table_xinfo(?1) WHERE hidden <> 1")?
        .query_map([name], |row| {
            let name: String = row.get(0)?;
            Ok(Column {
                note: column_notes
                    .get(&name.to_lowercase())
                    .map(|n| n.to_string()),
                name,
                kind: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Table {
        name: name.to_string(),
        note: notes.and_then(|n| n.note.clone()),
        columns,
    })
}
