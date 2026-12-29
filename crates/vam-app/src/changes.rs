//! The change files (full-apps FA-R65): one statement of them, under the list of what it does.
//! The check runs them on the old tables in memory, and a prepare on the data.

use rusqlite::{ffi, Connection};
use vam_spec::app_files::sql::Sql;

use crate::rule::{self, List, Refused, Step, Where};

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
