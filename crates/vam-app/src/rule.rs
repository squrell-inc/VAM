//! What SQL from the files may do in each place (full-apps FA-R10). The list names what is
//! allowed. Everything else is refused, an action that a later SQLite adds too.
//!
//! SQLite asks the list while it prepares a statement, and again when it prepares one anew. So a
//! statement is prepared and run under the same list, inside [`under`]. VAM's own `begin`,
//! `commit` and `pragma` run with no list on.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{ffi, Connection};

/// The place that SQL comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    Question,
    Action,
    Sample,
    Tables,
}

impl Where {
    fn words(self) -> &'static str {
        match self {
            Where::Question => "a question",
            Where::Action => "an action",
            Where::Sample => "sample.sql",
            Where::Tables => "tables.sql",
        }
    }
}

/// The virtual tables that SQL may read: functions that give rows, and see only what they are
/// given.
pub const FUNCTION_TABLES: [&str; 4] = ["json_each", "json_tree", "jsonb_each", "jsonb_tree"];
/// Functions that no place may call. The second one, of the full-text extension, takes and gives
/// an address in memory as a value.
const NEVER: [&str; 2] = ["load_extension", "fts3_tokenizer"];

/// What the list refused first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub words: String,
    /// The table or function that it is about.
    pub name: Option<String>,
}

/// Why SQL did not run under the list.
#[derive(Debug)]
pub struct Stopped {
    pub error: rusqlite::Error,
    pub refused: Option<Refused>,
}

impl From<rusqlite::Error> for Stopped {
    fn from(error: rusqlite::Error) -> Self {
        Stopped {
            error,
            refused: None,
        }
    }
}

/// The list for one connection and a batch of statements on it. What it must know of the file is
/// worked out before the first one, and after that only what a `create` of `tables.sql` adds is
/// read: to read the whole schema before each statement would take time with the square of the
/// files.
#[derive(Default)]
pub struct List {
    names: Option<Arc<Names>>,
}

impl List {
    /// Runs `f` with the list of `place` on, and takes it off again.
    ///
    /// `f` fails when the list refused anything, also when SQLite went on after it.
    pub fn under<T>(
        &mut self,
        conn: &mut Connection,
        place: Where,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, Stopped> {
        let names = match &self.names {
            Some(names) => names.clone(),
            None => self.names.insert(Arc::new(Names::of(conn)?)).clone(),
        };
        let done = listed(conn, place, names, f)?;
        // Only `tables.sql` can change the schema.
        if let (Where::Tables, Some(names)) = (place, &mut self.names) {
            Arc::make_mut(names).read_new(conn)?;
        }
        Ok(done)
    }
}

/// [`List::under`] for one statement by itself.
pub fn under<T>(
    conn: &mut Connection,
    place: Where,
    f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> Result<T, Stopped> {
    List::default().under(conn, place, f)
}

fn listed<T>(
    conn: &mut Connection,
    place: Where,
    names: Arc<Names>,
    f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> Result<T, Stopped> {
    let refused: Arc<Mutex<Option<Refused>>> = Arc::default();
    let note = refused.clone();
    conn.authorizer(Some(move |context: AuthContext<'_>| {
        if allows(place, &names, &context) {
            return Authorization::Allow;
        }
        note.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| refusal(place, &context));
        Authorization::Deny
    }))?;
    let done = f(conn);
    conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    let refused = refused
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    match (done, refused) {
        (Ok(done), None) => Ok(done),
        (Err(error), refused) => Err(Stopped { error, refused }),
        (Ok(_), refused) => Err(Stopped {
            error: rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_AUTH), None),
            refused,
        }),
    }
}

/// What the list knows of the file and of SQLite, in small letters.
#[derive(Clone, Default)]
struct Names {
    /// The tables that no SQL may read or write: the virtual tables of the file, and those that
    /// SQLite has by itself, such as `dbstat`. A table or view of the app with the name of one of
    /// SQLite's is its own.
    hidden: HashSet<String>,
    /// The names of SQLite's `pragma_` functions, those too that it has not used yet.
    pragmas: HashSet<String>,
    /// The tables and views of the app whose name starts with `pragma_`, and is not a function's.
    /// SQL may read them: with such a name SQLite has nothing of its own to read in their place.
    own: HashSet<String>,
    /// The last row of the schema that was read.
    seen: i64,
}

impl Names {
    fn of(conn: &Connection) -> rusqlite::Result<Self> {
        let mut names = Names::default();
        let mut modules = conn.prepare("PRAGMA module_list")?;
        let mut rows = modules.raw_query();
        while let Some(row) = rows.next()? {
            let name = row.get::<_, String>(0)?.to_ascii_lowercase();
            if !FUNCTION_TABLES.contains(&name.as_str()) {
                names.hidden.insert(name);
            }
        }
        let mut pragmas = conn.prepare("PRAGMA pragma_list")?;
        let mut rows = pragmas.raw_query();
        while let Some(row) = rows.next()? {
            let name = row.get::<_, String>(0)?.to_ascii_lowercase();
            names.pragmas.insert(format!("pragma_{name}"));
        }
        names.read_new(conn)?;
        Ok(names)
    }

    /// Reads the rows of the schema that are new. Nothing that SQL from the files may do takes a
    /// row away, so a new one comes after all that were there.
    fn read_new(&mut self, conn: &Connection) -> rusqlite::Result<()> {
        // A virtual table is a `table` with no page of its own.
        let mut schema = conn.prepare(
            "SELECT rowid, name, type IN ('table', 'view'),
                    type = 'table' AND ifnull(rootpage, 0) = 0
             FROM main.sqlite_schema WHERE rowid > ?1 ORDER BY rowid",
        )?;
        schema.raw_bind_parameter(1, self.seen)?;
        let mut rows = schema.raw_query();
        while let Some(row) = rows.next()? {
            self.seen = row.get(0)?;
            if !row.get(2)? {
                continue;
            }
            let name = row.get::<_, String>(1)?.to_ascii_lowercase();
            if row.get(3)? {
                self.hidden.insert(name);
            } else {
                self.hidden.remove(&name);
                // A function's own name stays refused: `temp.` before it would read the function,
                // and SQLite asks the list in the same words. Without the functions' names, so
                // does every `pragma_` name.
                let known = !self.pragmas.is_empty();
                if known && name.starts_with("pragma_") && !self.pragmas.contains(&name) {
                    self.own.insert(name);
                }
            }
        }
        Ok(())
    }
}

/// Whether the list of `place` allows what SQLite asks.
fn allows(place: Where, names: &Names, context: &AuthContext<'_>) -> bool {
    use Where::{Action, Question, Sample, Tables};

    let main = context.database_name == Some("main");
    // Set for a trigger. For a view and a `with` name it is set too, but only for reads.
    let inside = context.accessor.is_some();
    let hidden = &names.hidden;
    // Rows of a table of the app: never of one of SQLite's own tables.
    let rows_of = |table: &str| {
        let table = table.to_ascii_lowercase();
        !table.starts_with("sqlite_") && !hidden.contains(&table)
    };
    // What making a table, an index, a view or a trigger writes.
    let schema = |table: &str| !inside && table.eq_ignore_ascii_case("sqlite_master");

    match context.action {
        AuthAction::Select | AuthAction::Recursive => true,
        AuthAction::Function { function_name } => !NEVER
            .iter()
            .any(|never| function_name.eq_ignore_ascii_case(never)),
        AuthAction::Read { table_name, .. } => {
            let table = table_name.to_ascii_lowercase();
            // A table of which no column is used has no database name, and neither has a `with`
            // name.
            context.database_name.is_none_or(|name| name == "main")
                && (!table.starts_with("pragma_") || names.own.contains(&table))
                && !table.starts_with("sqlite_temp")
                && !hidden.contains(&table)
        }
        AuthAction::Insert { table_name } => {
            main && match place {
                Action | Sample => rows_of(table_name),
                Tables => schema(table_name),
                Question => false,
            }
        }
        AuthAction::Update { table_name, .. } => {
            main && match place {
                Action => rows_of(table_name),
                Sample => inside && rows_of(table_name),
                Tables => schema(table_name),
                Question => false,
            }
        }
        AuthAction::Delete { table_name } => {
            main && match place {
                Action => rows_of(table_name),
                Sample => inside && rows_of(table_name),
                Tables | Question => false,
            }
        }
        // `reindex` is what `create index` does; the statement of that name is refused by its
        // first word.
        AuthAction::CreateTable { .. }
        | AuthAction::CreateIndex { .. }
        | AuthAction::CreateView { .. }
        | AuthAction::CreateTrigger { .. }
        | AuthAction::Reindex { .. } => main && place == Tables,
        _ => false,
    }
}

/// What a refused step is, in words for the fault.
fn refusal(place: Where, context: &AuthContext<'_>) -> Refused {
    let at = place.words();
    let temporary = "temporary tables, views and triggers are not allowed";
    let named = |words: String, name: &str| (words, Some(name.to_string()));
    let (words, name) = match context.action {
        _ if context.database_name == Some("temp") => (temporary.to_string(), None),
        AuthAction::Function { function_name } => named(
            format!("the function `{function_name}` is not allowed"),
            function_name,
        ),
        AuthAction::Read { table_name, .. } => {
            named(format!("`{table_name}` can't be read"), table_name)
        }
        AuthAction::Insert { table_name } => {
            named(format!("{at} can't insert into `{table_name}`"), table_name)
        }
        AuthAction::Update { table_name, .. } => {
            named(format!("{at} can't change `{table_name}`"), table_name)
        }
        AuthAction::Delete { table_name } => {
            named(format!("{at} can't delete from `{table_name}`"), table_name)
        }
        AuthAction::Pragma { .. } => ("`PRAGMA` is not allowed".to_string(), None),
        AuthAction::Attach { .. } | AuthAction::Detach { .. } => {
            ("other database files are not allowed".to_string(), None)
        }
        AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => (
            "`begin`, `commit`, `rollback` and `savepoint` are not allowed".to_string(),
            None,
        ),
        AuthAction::CreateTempTable { .. }
        | AuthAction::CreateTempIndex { .. }
        | AuthAction::CreateTempView { .. }
        | AuthAction::CreateTempTrigger { .. } => (temporary.to_string(), None),
        AuthAction::CreateVtable { .. } => ("virtual tables are not allowed".to_string(), None),
        _ => (format!("{at} can't do this"), None),
    };
    Refused { words, name }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACES: [Where; 4] = [Where::Question, Where::Action, Where::Sample, Where::Tables];

    #[test]
    fn an_action_code_that_is_not_named_is_refused_everywhere() {
        let unknown = [34, 99, -1].map(|code| AuthAction::Unknown {
            code,
            arg1: Some("t"),
            arg2: None,
        });
        let others = [
            AuthAction::Analyze { table_name: "t" },
            AuthAction::Pragma {
                pragma_name: "user_version",
                pragma_value: None,
            },
            AuthAction::DropTable { table_name: "t" },
            AuthAction::CreateVtable {
                table_name: "t",
                module_name: "fts5",
            },
        ];
        for action in unknown.into_iter().chain(others) {
            for place in PLACES {
                for accessor in [None, Some("a_trigger")] {
                    let context = AuthContext {
                        action,
                        database_name: Some("main"),
                        accessor,
                    };
                    assert!(
                        !allows(place, &Names::default(), &context),
                        "{place:?} {action:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_write_outside_main_is_refused_everywhere() {
        for database in [None, Some("temp"), Some("other")] {
            for action in [
                AuthAction::Insert { table_name: "t" },
                AuthAction::Delete { table_name: "t" },
                AuthAction::Update {
                    table_name: "t",
                    column_name: "c",
                },
                AuthAction::CreateTable { table_name: "t" },
            ] {
                for place in PLACES {
                    let context = AuthContext {
                        action,
                        database_name: database,
                        accessor: Some("a_trigger"),
                    };
                    assert!(!allows(place, &Names::default(), &context), "{database:?}");
                }
            }
        }
    }
}
