//! What vamd, the agent's machine and `vam-ask` tell each other when an agent asks an app's data
//! (agent-apps UA-R80 to UA-R99). The machine is not trusted: it answers with a [`Stop`] and a
//! detail, and vamd writes the sentence that the agent reads.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest query, in bytes (UA-R80).
pub const MAX_QUERY_BYTES: usize = 8 * 1024;
/// How long one query may run (UA-R85).
pub const QUERY_LIMIT: Duration = Duration::from_secs(5);
/// How long a question may take in the machine, with its copies and repeats (UA-R85).
pub const ASK_LIMIT: Duration = Duration::from_secs(10);
/// Most rows of an answer, and their most bytes of JSON (UA-R91).
pub const MAX_ROWS: usize = 200;
pub const MAX_ROWS_BYTES: usize = 16 * 1024;
/// Most tables that a reading shows whole, and the most bytes of JSON for all of it (UA-R95).
pub const MAX_TABLES: usize = 30;
pub const MAX_TABLES_BYTES: usize = 8 * 1024;
/// Longest message of SQLite, in characters (UA-R92).
pub const MAX_DETAIL_CHARS: usize = 500;
/// Largest answer that `vam-ask` prints and the machine hands on.
pub const MAX_ANSWER_BYTES: usize = 128 * 1024;

/// `database` of `page.json`, checked (UA-R97).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppDatabase {
    /// The SQLite file, relative to the app folder and inside `dataFolder`.
    pub file: Option<String>,
    pub tables: TableNotes,
}

/// What the builder of the app wrote about its tables, by table name.
pub type TableNotes = BTreeMap<String, TableNote>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableNote {
    pub note: Option<String>,
    /// Notes by column name.
    pub columns: BTreeMap<String, String>,
}

/// What `vam-ask` reads from its input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AskInput {
    /// The app folder, absolute, with no link in it.
    pub app_folder: String,
    /// Relative to the app folder.
    pub data_folder: String,
    /// Relative to the app folder; `None` takes the only SQLite file of the data folder.
    pub file: Option<String>,
    /// `None` lists the tables.
    pub query: Option<String>,
    pub notes: TableNotes,
    /// An empty folder for a copy that SQLite may repair; `None` when there was no room for one.
    pub copy_folder: Option<String>,
    pub limit_ms: u64,
}

/// What `vam-ask` prints, and the machine hands to vamd.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskAnswer {
    Rows(Rows),
    Tables(Tables),
    Stopped(Stopped),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rows {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// There was more than `rows` holds.
    pub cut: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tables {
    pub tables: Vec<Table>,
    /// Tables that are in neither the whole ones nor the ones by name.
    pub missing: usize,
}

/// A table or view. One without `columns` is given by name only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<Column>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stopped {
    pub why: Stop,
    /// SQLite's message or the names of files: text that comes from the app.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

impl From<Stop> for Stopped {
    fn from(why: Stop) -> Self {
        Stopped {
            why,
            detail: String::new(),
        }
    }
}

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    // Finding the file (UA-R86).
    NoFile,
    /// `database.file` is not there.
    FileMissing,
    /// `database.file` is no SQLite file.
    FileOther,
    SeveralFiles,
    TooManyEntries,
    // The query (UA-R88).
    NoStatement,
    SeveralStatements,
    /// Something other than reading.
    NotReading,
    Pragma,
    Parameter,
    ZeroCharacter,
    SearchTable,
    // Running it.
    /// SQLite's own message is the detail.
    Sqlite,
    /// The query ran for [`QUERY_LIMIT`].
    TooSlow,
    /// The data changed during every try (UA-R89).
    KeptChanging,
    /// The question's time is over.
    OutOfTime,
    /// The copy would be too large (UA-R90).
    CopyTooLarge,
    /// There is no room for the copy.
    CopyNoRoom,
}
