//! The reader of an app made of files (full-apps FA-R1), shared by vamd and `vam-app`. It never
//! runs SQL and needs no SQLite. [`read`] gives all that the files say, or their faults (FA-R4).

mod fault;
mod header;
mod notes;
pub mod sql;
mod statement;

use std::collections::{BTreeMap, HashSet};

use serde_json::{json, Map, Value};

use crate::app_ask::TableNotes;
use crate::app_core::{Fault, Place, MAX_APP_BYTES};
use crate::app_manifest::{MAX_ACTIONS, MAX_DESCRIPTION_CHARS};
use fault::{near, Bad, Faults};
pub use header::slots;
pub use sql::Sql;
use statement::Of;

/// The files of an app: name inside the app folder, and text.
pub type Files = BTreeMap<String, String>;

const SCREEN: &str = "app.blocks";
const QUERIES: &str = "queries.sql";
const ACTIONS: &str = "actions.sql";
const TABLES: &str = "tables.sql";
const SAMPLE: &str = "sample.sql";
/// The files that an app may have; all but the last are needed.
pub const NAMES: [&str; 5] = [SCREEN, QUERIES, ACTIONS, TABLES, SAMPLE];
/// What a fault says of a needed file that is not there.
pub const MISSING: &str = "the file is missing";

/// What the files of an app say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct App {
    pub questions: Vec<Question>,
    pub actions: Vec<Action>,
    pub tables: Vec<Sql>,
    pub sample: Vec<Sql>,
    pub notes: TableNotes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    /// `:many` rather than `:one`.
    pub many: bool,
    pub sql: Sql,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub name: String,
    pub values: Vec<ValueDef>,
    pub mark: Mark,
    pub message: Option<String>,
    pub description: Option<String>,
    pub statements: Vec<Sql>,
    /// The line of its header in `actions.sql`.
    pub line: u32,
}

/// One value that an action takes. Without a default it is required.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueDef {
    pub name: String,
    pub kind: ValueKind,
    pub default: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Text,
    Integer,
    Number,
    Date,
    Boolean,
}

impl ValueKind {
    /// The type as `app_input` knows it.
    pub fn input_type(self) -> &'static str {
        match self {
            Self::Text => "string",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Date => "date",
            Self::Boolean => "boolean",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Free,
    Ask,
}

impl Action {
    /// The values as the field map that [`crate::app_input::check_input`] takes.
    pub fn input_fields(&self) -> Value {
        let fields: Map<String, Value> = self
            .values
            .iter()
            .map(|value| {
                let def = json!({
                    "type": value.kind.input_type(),
                    "required": value.default.is_none(),
                });
                (value.name.clone(), def)
            })
            .collect();
        Value::Object(fields)
    }
}

/// Reads an app's files: all they say, or at most 20 faults, by file and line.
pub fn read(files: &Files) -> Result<App, Vec<Fault>> {
    let listed: Vec<(&str, u64)> = files
        .iter()
        .map(|(name, text)| (name.as_str(), text.len() as u64))
        .collect();
    // Nothing of a too large app is read.
    if let Some(faults) = too_large(&listed) {
        return Err(faults);
    }
    let mut faults = Faults::default();
    check_names(files.keys().map(String::as_str), &mut faults);
    for name in NAMES.iter().filter(|name| **name != SAMPLE) {
        if !files.contains_key(*name) {
            let missing = Bad::new(MISSING, format!("Add {name}."));
            faults.push(missing.at(name, None, None));
        }
    }
    let mut app = App::default();
    if let Some(source) = files.get(QUERIES) {
        app.questions = questions(source, &mut faults);
    }
    if let Some(source) = files.get(ACTIONS) {
        app.actions = actions(source, &mut faults);
    }
    if let Some(source) = files.get(TABLES) {
        (app.tables, app.notes) = tables(source, &mut faults);
    }
    if let Some(source) = files.get(SAMPLE) {
        app.sample = statements(SAMPLE, source, Of::Sample, &mut faults);
    }
    if faults.found() == 0 {
        Ok(app)
    } else {
        Err(faults.listed())
    }
}

/// The faults of files that are too large together, and those of their names. It goes by the
/// names and sizes alone, so that a caller can refuse before it reads a file. `None` when they
/// fit.
pub fn too_large(listed: &[(&str, u64)]) -> Option<Vec<Fault>> {
    let held = NAMES
        .iter()
        .filter_map(|name| listed.iter().find(|(held, _)| held == name));
    let bytes: u64 = held.clone().map(|(_, bytes)| *bytes).sum();
    if bytes <= MAX_APP_BYTES as u64 {
        return None;
    }
    let mut faults = Faults::default();
    check_names(listed.iter().map(|(name, _)| *name), &mut faults);
    let largest = held.max_by_key(|(_, bytes)| *bytes);
    let file = largest.map_or(SCREEN, |(name, _)| name);
    faults.push(
        Bad::new(
            format!("the files are {bytes} bytes together, at most {MAX_APP_BYTES} fit"),
            "Make them shorter. Rows of data belong in the app's database, not in its files.",
        )
        .at(file, None, None),
    );
    Some(faults.listed())
}

/// Refuses every file that is none of an app's (FA-R2).
fn check_names<'a>(names: impl Iterator<Item = &'a str>, faults: &mut Faults) {
    for name in names.filter(|name| !NAMES.contains(name)) {
        let first = name.split('/').next().unwrap_or(name);
        let bad = if first == "data" || name == "page.json" {
            Bad::new("VAM makes it", "Leave it out of the app's files.")
        } else if ["changes", "screens", "parts", "logic", "design"].contains(&first)
            || name == "look.json"
        {
            Bad::new("not in this part yet", "Remove it.")
        } else {
            Bad::new(
                "an app has no file of this name",
                match faults
                    .takes(name, None)
                    .then(|| near(name, NAMES))
                    .flatten()
                {
                    Some(known) => format!("Did you mean {known}?"),
                    None => "Remove it.".to_string(),
                },
            )
        };
        faults.push(bad.at(name, None, None));
    }
}

/// Cuts a file; a text that is not closed is its one fault.
fn cut(file: &str, source: &str, headers: bool, faults: &mut Faults) -> Option<Vec<sql::Part>> {
    match sql::cut(source, headers) {
        Ok(parts) => Some(parts),
        Err(e) => {
            let bad = Bad::new(e.to_string(), "Close or remove it.");
            faults.push(bad.at(file, Some(e.line()), None));
            None
        }
    }
}

/// The statements of `tables.sql` or `sample.sql`, checked. They take no values.
fn statements(file: &str, source: &str, of: Of, faults: &mut Faults) -> Vec<Sql> {
    let parts = cut(file, source, false, faults).unwrap_or_default();
    let statements: Vec<Sql> = parts.into_iter().flat_map(|part| part.statements).collect();
    for sql in &statements {
        if let Err(bad) = statement::first_word(sql, of) {
            faults.push(bad.at(file, Some(sql.line), None));
        }
        no_params(file, sql, None, faults);
    }
    statements
}

fn no_params(file: &str, sql: &Sql, place: Option<&Place>, faults: &mut Faults) {
    if let Some((param, line)) = statement::params(sql).into_iter().next() {
        let bad = Bad::new(
            format!("`{param}` is a value, and only an action takes values"),
            "Write the text or number itself.",
        );
        faults.push(bad.at(file, Some(line), place.cloned()));
    }
}

/// The fault of a `tables.sql` that makes no table (FA-R2). The reader goes by the words of the
/// statements; `vam-app` gives the same fault when SQLite made none.
pub fn no_table() -> Fault {
    Bad::new("make at least one table", "Write a `create table`.").at(TABLES, None, None)
}

fn tables(source: &str, faults: &mut Faults) -> (Vec<Sql>, TableNotes) {
    let before = faults.found();
    let tables = statements(TABLES, source, Of::Tables, faults);
    // A fault of its own says more than this one.
    if faults.found() == before && !tables.iter().any(statement::makes_table) {
        faults.push(no_table());
    }
    let (notes, wrong) = notes::read(source);
    for (line, bad) in wrong {
        faults.push(bad.at(TABLES, Some(line), None));
    }
    (tables, notes)
}

/// A header with a good name, what follows the name, and the statements under it.
struct Entry {
    name: String,
    rest: String,
    line: u32,
    below: Option<String>,
    statements: Vec<Sql>,
}

/// The entries of `queries.sql` or `actions.sql`, each name once.
fn entries(
    file: &str,
    what: &str,
    example: &str,
    source: &str,
    place: fn(String) -> Place,
    faults: &mut Faults,
) -> Vec<Entry> {
    let Some(parts) = cut(file, source, true, faults) else {
        return Vec::new();
    };
    let before = faults.found();
    let mut entries = Vec::new();
    let mut names = HashSet::new();
    let mut headers = 0;
    for part in parts {
        let Some(header) = part.header else {
            if let Some(sql) = part.statements.first() {
                let bad = Bad::new(
                    "a statement has no name",
                    format!("Write `{example}` above it."),
                );
                faults.push(bad.at(file, Some(sql.line), None));
            }
            continue;
        };
        headers += 1;
        let (name, rest) = match header::name(&header.text) {
            Ok(found) => found,
            Err(bad) => {
                faults.push(bad.at(file, Some(header.line), None));
                continue;
            }
        };
        let name = name.to_string();
        if !names.insert(name.clone()) {
            let bad = Bad::new(
                "the name is used twice",
                format!("Give each {what} its own name."),
            );
            faults.push(bad.at(file, Some(header.line), Some(place(name))));
            continue;
        }
        entries.push(Entry {
            rest: rest.to_string(),
            name,
            line: header.line,
            below: header.below,
            statements: part.statements,
        });
    }
    if headers == 0 && faults.found() == before {
        let bad = Bad::new(
            format!("there is no {what}"),
            format!("Write `{example}` and its SQL."),
        );
        faults.push(bad.at(file, None, None));
    }
    entries
}

fn questions(source: &str, faults: &mut Faults) -> Vec<Question> {
    let found = entries(
        QUERIES,
        "question",
        "-- name: todos :many",
        source,
        Place::Question,
        faults,
    );
    let mut questions = Vec::new();
    for entry in found {
        let name = entry.name;
        let place = Place::Question(name.clone());
        let header = |bad: Bad| bad.at(QUERIES, Some(entry.line), Some(place.clone()));
        if name == "here" {
            faults.push(header(Bad::new(
                "the name `here` is kept free",
                "Give the question another name.",
            )));
        }
        let many = header::question(&entry.rest).map_err(|bad| faults.push(header(bad)));
        let mut statements = entry.statements.into_iter();
        let (Some(sql), second) = (statements.next(), statements.next()) else {
            faults.push(header(Bad::new(
                "there is no statement",
                "Write one `select` under the header.",
            )));
            continue;
        };
        if let Some(second) = second {
            let bad = Bad::new(
                "there is more than one statement",
                "Keep one statement, or give the second its own header.",
            );
            faults.push(bad.at(QUERIES, Some(second.line), Some(place.clone())));
        }
        if let Err(bad) = statement::first_word(&sql, Of::Question) {
            faults.push(bad.at(QUERIES, Some(sql.line), Some(place.clone())));
        }
        no_params(QUERIES, &sql, Some(&place), faults);
        if let Ok(many) = many {
            questions.push(Question { name, many, sql });
        }
    }
    questions
}

fn actions(source: &str, faults: &mut Faults) -> Vec<Action> {
    let found = entries(
        ACTIONS,
        "action",
        "-- name: add (title: text) :free",
        source,
        Place::Action,
        faults,
    );
    if let Some(entry) = found.get(MAX_ACTIONS) {
        let bad = Bad::new(
            format!("an app has at most {MAX_ACTIONS} actions"),
            "Remove some, or join two into one.",
        );
        faults.push(bad.at(ACTIONS, Some(entry.line), None));
    }
    found
        .into_iter()
        .filter_map(|entry| action(entry, faults))
        .collect()
}

fn action(entry: Entry, faults: &mut Faults) -> Option<Action> {
    let name = entry.name;
    let line = Some(entry.line);
    let place = Place::Action(name.clone());
    let header = |bad: Bad| bad.at(ACTIONS, line, Some(place.clone()));
    if name == "back" || name.starts_with("go_") {
        faults.push(header(Bad::new(
            format!("the name `{name}` is kept free"),
            "Give the action another name: not `back`, and none that starts with `go_`.",
        )));
    }
    if entry.statements.is_empty() {
        faults.push(header(Bad::new(
            "there is no statement",
            "Write the SQL of the action under the header.",
        )));
    }
    for sql in &entry.statements {
        if let Err(bad) = statement::first_word(sql, Of::Action) {
            faults.push(bad.at(ACTIONS, Some(sql.line), Some(place.clone())));
        }
    }
    let description = entry
        .below
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    if description
        .as_deref()
        .is_some_and(|text| !header::is_short_line(text))
    {
        let bad = Bad::new(
            format!("the description is longer than {MAX_DESCRIPTION_CHARS} characters"),
            "Make it one short line.",
        );
        faults.push(bad.at(ACTIONS, line.map(|l| l + 1), Some(place.clone())));
    }
    let head = match header::action(&entry.rest) {
        Ok(head) => head,
        Err(bad) => {
            faults.push(header(bad));
            return None;
        }
    };

    let declared: HashSet<&str> = head.values.iter().map(|v| v.name.as_str()).collect();
    let mut used: HashSet<&str> = head
        .message
        .iter()
        .flat_map(|m| header::slots(m))
        .map(|(_, name)| name)
        .collect();
    let mut undeclared = HashSet::new();
    for sql in &entry.statements {
        for (param, at) in statement::params(sql) {
            // `:name` alone; `:x(1)` and `:x::y` are written wrongly.
            let value = param
                .strip_prefix(':')
                .filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            if let Some(known) = value.and_then(|value| declared.get(value)) {
                used.insert(known);
                continue;
            }
            if !undeclared.insert(param.clone()) {
                continue;
            }
            let bad = match value {
                Some(value) => Bad::new(
                    format!("`{param}` is used, but is not a value of this action"),
                    match faults
                        .takes(ACTIONS, Some(at))
                        .then(|| near(value, declared.iter().copied()))
                        .flatten()
                    {
                        Some(known) => format!("Did you mean :{known}?"),
                        None => format!("Declare `{value}` in the header."),
                    },
                ),
                None => Bad::new(
                    format!("`{param}` is not how a value is written"),
                    "Write `:name`, and declare the name in the header.",
                ),
            };
            faults.push(bad.at(ACTIONS, Some(at), Some(place.clone())));
        }
    }
    // A value that is written wrongly is likely the one that looks unused.
    if undeclared.is_empty() && !entry.statements.is_empty() {
        for value in &head.values {
            if !used.contains(value.name.as_str()) {
                let value = &value.name;
                faults.push(header(Bad::new(
                    format!("the value `{value}` is declared but not used"),
                    format!("Use `:{value}` in a statement, or remove it from the header."),
                )));
            }
        }
    }

    Some(Action {
        name,
        values: head.values,
        mark: head.mark,
        message: head.message,
        description,
        statements: entry.statements,
        line: entry.line,
    })
}

#[cfg(test)]
mod tests;
