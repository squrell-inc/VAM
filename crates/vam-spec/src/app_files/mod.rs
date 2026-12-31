//! The reader of an app made of files (full-apps FA-R1), shared by vamd and `vam-app`. It never
//! runs SQL and needs no SQLite. [`read`] gives all that the files say, or their faults (FA-R4).

// The class rules are read by the drawing and the page check, which the core does not have.
#[cfg_attr(not(feature = "blocks"), allow(dead_code))]
pub mod design;
mod fault;
mod folders;
mod header;
mod logic;
mod look;
mod notes;
mod parts;
mod route_values;
mod screens;
pub mod sql;
mod statement;
mod steps;
mod tools;

use std::collections::{BTreeMap, HashSet};

use serde_json::{json, Map, Value};

use crate::app_ask::TableNotes;
use crate::app_core::{Fault, Place, MAX_APP_BYTES};
use crate::app_input::MAX_LIST_ROWS;
use crate::app_manifest::{MAX_DESCRIPTION_CHARS, MAX_SMALL_ACTIONS};
use fault::{near, Bad, Faults};
pub use folders::{screen_name, MAX_FILES, MAX_SCREENS};
pub use header::slots;
pub use logic::LIB;
pub use parts::{own_blocks, Body, OwnBlock, MAX_OWN_BLOCKS, MAX_PARAMS};
pub use screens::{questions_of, screen_source, Screen};
pub use sql::Sql;
use statement::Of;
pub use steps::Steps;

/// The files of an app: name inside the app folder, and text.
pub type Files = BTreeMap<String, String>;

const SCREEN: &str = "app.blocks";
const QUERIES: &str = "queries.sql";
const ACTIONS: &str = "actions.sql";
pub const TABLES: &str = "tables.sql";
pub const SAMPLE: &str = "sample.sql";
/// The files that an app may have; all but the last are needed.
pub const NAMES: [&str; 5] = [SCREEN, QUERIES, ACTIONS, TABLES, SAMPLE];
/// The folder of the change files (FA-R60).
const CHANGES: &str = "changes";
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
    /// The change files, by number.
    pub changes: Vec<Change>,
    /// The files of `logic/`, [`LIB`] too: name and text.
    pub scripts: Files,
    /// The reading logic, by file and line.
    pub readings: Vec<Reading>,
    /// The screens, by name (FA-R242). None for an app without `screens/`.
    pub screens: Vec<Screen>,
    /// The first screen: the first entry of the frame's `Nav`.
    pub first: Option<String>,
    /// The questions and reading logic that the frame names.
    pub frame: Vec<String>,
    /// The `-- moves:` lines of `tables.sql` (FA-R263).
    pub steps: Vec<Steps>,
    /// What is worth saying of files without faults.
    pub warnings: Vec<Fault>,
    /// The own blocks, of `parts/`, the screens and the frame (FA-R310).
    pub blocks: Vec<OwnBlock>,
    /// The colour of `look.json` (FA-R346).
    pub colour: Option<String>,
    /// The files of `design/` (FA-R333). None for an app without them.
    pub design: Option<design::Design>,
    /// The buttons of `tools.json`, by name, as `page.json` holds them under `effects`
    /// (FA-R390).
    pub tools: Map<String, Value>,
}

/// One reading logic: a function of `logic/` that works out data for a screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub name: String,
    /// Without defaults.
    pub values: Vec<ValueDef>,
    pub description: Option<String>,
    /// The file of the function, a key of [`App::scripts`].
    pub file: String,
    /// The line of its header.
    pub line: u32,
}

/// One change file: what turns the tables of the version before into newer ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Its name inside the app folder, such as `changes/001-due-date.sql`.
    pub file: String,
    pub statements: Vec<Sql>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    /// `:many` rather than `:one`; true also with `:page`.
    pub many: bool,
    /// The rows of one page, for `:page N` (FA-R251).
    pub page: Option<u32>,
    pub sql: Sql,
    /// The file that it stands in.
    pub file: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub name: String,
    pub values: Vec<ValueDef>,
    pub mark: Mark,
    pub message: Option<String>,
    pub description: Option<String>,
    /// Empty for an action in JavaScript.
    pub statements: Vec<Sql>,
    /// The file of the function of an action in JavaScript, a key of [`App::scripts`].
    pub logic: Option<String>,
    /// The line of its header in its file.
    pub line: u32,
    /// The file that it stands in.
    pub file: String,
}

/// One value that an action takes. Without a default it is required.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueDef {
    pub name: String,
    pub kind: ValueKind,
    /// A list's default is null.
    pub default: Option<Value>,
    /// The values of one row of a list, none of them a list; empty for any other type.
    pub fields: Vec<ValueDef>,
}

impl ValueDef {
    /// Adds to the definition of this value what a list takes: its rows' fields, each made by
    /// `field`, and the most rows.
    pub(crate) fn add_rows(&self, def: &mut Value, field: fn(&ValueDef) -> Value) {
        if self.kind == ValueKind::List {
            let fields = self.fields.iter().map(|f| (f.name.clone(), field(f)));
            def["fields"] = Value::Object(fields.collect());
            def["maxItems"] = json!(MAX_LIST_ROWS);
        }
    }

    /// The definition as [`crate::app_input::check_input`] takes it.
    fn input_field(&self) -> Value {
        let mut def = json!({
            "type": self.kind.input_type(),
            "required": self.default.is_none(),
        });
        self.add_rows(&mut def, Self::input_field);
        def
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Text,
    Integer,
    Number,
    Date,
    Boolean,
    /// Rows, with the fields of [`ValueDef::fields`].
    List,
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
            Self::List => "list",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Free,
    Ask,
    /// Only the owner and approvers press it (TA-R170).
    Approvers,
}

impl Action {
    /// The values as the field map that [`crate::app_input::check_input`] takes.
    pub fn input_fields(&self) -> Value {
        input_fields(&self.values)
    }
}

/// [`Action::input_fields`] for any list of values, such as that of a screen's route.
pub fn input_fields(values: &[ValueDef]) -> Value {
    let fields: Map<String, Value> = values
        .iter()
        .map(|value| (value.name.clone(), value.input_field()))
        .collect();
    Value::Object(fields)
}

#[cfg(feature = "blocks")]
/// What a drawing of a published app needs of its files: the own blocks, the screens by name and
/// the design, with what is wrong in the design's files.
pub(crate) fn shown(files: &Files) -> (App, Vec<Fault>) {
    let mut app = App::default();
    parts::read(files, &mut app, &mut Faults::default());
    app.screens = files
        .keys()
        .filter_map(|file| {
            Some(Screen {
                name: screen_name(file)?.to_string(),
                file: file.clone(),
                title: String::new(),
                values: Vec::new(),
                in_menu: false,
                questions: Vec::new(),
            })
        })
        .collect();
    // Only the design's own faults count here: the rest passed the reader at the publish.
    let mut faults = Faults::default();
    design::read(files, &mut app, &mut faults);
    let wrong = match faults.found() {
        0 => Vec::new(),
        _ => faults.listed(),
    };
    (app, wrong)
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
    folders::count(files, &mut faults);
    let mut app = App::default();
    let has_screens = files.keys().any(|name| screen_name(name).is_some());
    app.questions = questions(&folders::sources(files, QUERIES), has_screens, &mut faults);
    app.actions = actions(&folders::sources(files, ACTIONS), &mut faults);
    if let Some(source) = files.get(TABLES) {
        (app.tables, app.notes) = tables(source, &mut faults);
        let (found, wrong) = steps::read(source);
        app.steps = found;
        for (line, bad) in wrong {
            faults.push(bad.at(TABLES, Some(line), None));
        }
    }
    if let Some(source) = files.get(SAMPLE) {
        app.sample = statements(SAMPLE, source, Of::Sample, &mut faults);
    }
    let before = faults.found();
    logic::read(files, &mut app, &mut faults);
    // Logic may stand for `queries.sql` or `actions.sql`. A fault in it may be what hides that.
    let logic_wrong = faults.found() > before;
    for name in NAMES.iter().filter(|name| **name != SAMPLE) {
        let in_logic = match *name {
            QUERIES => !app.readings.is_empty() || logic_wrong,
            ACTIONS => app.actions.iter().any(|a| a.logic.is_some()) || logic_wrong,
            _ => false,
        } || ([QUERIES, ACTIONS].contains(name)
            && !folders::sources(files, name).is_empty());
        if !files.contains_key(*name) && !in_logic {
            let missing = Bad::new(MISSING, format!("Add {name}."));
            faults.push(missing.at(name, None, None));
        }
    }
    // The names come in order, and so do the numbers of three digits.
    for (name, source) in files {
        if change_name(name).is_some() {
            app.changes.push(change(name, source, &mut faults));
        }
    }
    if let Some(source) = files.get(look::LOOK) {
        app.colour = look::read(source, &mut faults);
    }
    // After the logic: a tool button's name counts with those of all actions.
    if let Some(source) = files.get(tools::TOOLS) {
        app.tools = tools::read(source, &app.actions, &mut faults);
    }
    parts::read(files, &mut app, &mut faults);
    screens::read(files, &mut app, &mut faults);
    // After the screens, which set the warnings.
    design::read(files, &mut app, &mut faults);
    if faults.found() == 0 {
        Ok(app)
    } else {
        Err(faults.listed())
    }
}

/// The number and the name of a change file, `changes/001-due-date.sql`; `None` for any other.
fn change_name(name: &str) -> Option<(u32, &str)> {
    let file = name.strip_prefix(CHANGES)?.strip_prefix('/')?;
    let (number, slug) = file.strip_suffix(".sql")?.split_once('-')?;
    let three = number.len() == 3 && number.bytes().all(|b| b.is_ascii_digit());
    let good = (1..=40).contains(&slug.len())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let number: u32 = number.parse().ok().filter(|_| three && good)?;
    (number > 0).then_some((number, slug))
}

/// Whether `name` is a change file, `changes/001-due-date.sql`.
pub fn is_change_file(name: &str) -> bool {
    change_name(name).is_some()
}

/// Whether an app may have a file of this name: one of [`NAMES`], `look.json`, `tools.json`, a
/// change file, or a file of `screens/`, `queries/`, `actions/`, `parts/`, `design/` or `logic/`.
pub fn is_app_file(name: &str) -> bool {
    NAMES.contains(&name)
        || name == look::LOOK
        || name == tools::TOOLS
        || is_change_file(name)
        || folders::is_folder_file(name)
        || logic::is_logic_name(name)
}

/// The largest request that puts an app's folder into a machine (TA-R132).
pub const MAX_NEW_FOLDER_BYTES: usize = 2 * 1024 * 1024;

/// The name of a folder that a machine takes as new: `apps/<name>`, where the name is 1 to 64
/// small letters, digits and `-` (TA-R132). `None` for every other path.
pub fn new_folder_name(folder: &str) -> Option<&str> {
    let name = folder.strip_prefix("apps/")?;
    let good = (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    good.then_some(name)
}

/// The faults of files that are too large together, and those of their names. It goes by the
/// names and sizes alone, so that a caller can refuse before it reads a file. `None` when they
/// fit.
pub fn too_large(listed: &[(&str, u64)]) -> Option<Vec<Fault>> {
    let held = listed.iter().filter(|(name, _)| is_app_file(name));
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

/// The smallest number that no change file has.
fn next_free(used: &HashSet<u32>) -> u32 {
    let mut free = 1;
    while used.contains(&free) {
        free += 1;
    }
    free
}

/// Refuses every file that is none of an app's (FA-R2), and change files whose numbers have a gap
/// or come twice (FA-R60).
fn check_names<'a>(names: impl Iterator<Item = &'a str>, faults: &mut Faults) {
    let mut names: Vec<&str> = names.collect();
    names.sort_unstable();
    let numbers: HashSet<u32> = names
        .iter()
        .filter_map(|name| change_name(name))
        .map(|(number, _)| number)
        .collect();
    let free = next_free(&numbers);

    let mut last = 0;
    let mut gap = false;
    for name in &names {
        let Some((number, slug)) = change_name(name) else {
            continue;
        };
        let wrong = if number == last {
            format!("the number {number:03} is used twice")
        } else if number > free && !gap {
            // One fault says it; the files after it move along.
            gap = true;
            format!("there is no file with the number {free:03} before it")
        } else {
            last = number;
            continue;
        };
        last = number;
        let fix = format!("Rename it to {CHANGES}/{free:03}-{slug}.sql.");
        faults.push(Bad::new(wrong, fix).at(name, None, None));
    }

    for name in names.into_iter().filter(|name| !is_app_file(name)) {
        let first = name.split('/').next().unwrap_or(name);
        let bad = if first == "data" || name == "page.json" {
            Bad::new("VAM makes it", "Leave it out of the app's files.")
        } else if first == CHANGES {
            Bad::new(
                "not the name of a change file",
                format!(
                    "Name it like {CHANGES}/{free:03}-due-date.sql: three digits, then 1 to 40 of \
                     a-z, 0-9 and -."
                ),
            )
        } else if first == "logic" {
            Bad::new(
                "not the name of a file of logic",
                "Name it like logic/people.js: a small letter, then at most 31 small letters, \
                 digits and _.",
            )
        } else if let Some(bad) = folders::wrong_name(name) {
            bad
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

/// The statements of the published `tables.sql`, cut and not judged again.
pub fn cut_tables(text: &str) -> Vec<Sql> {
    let parts = sql::cut(text, false).unwrap_or_default();
    parts.into_iter().flat_map(|part| part.statements).collect()
}

/// Whether two SQL files say the same: comments and spaces don't count. A text that can't be cut
/// is the same only as itself.
pub fn same_statements(a: &str, b: &str) -> bool {
    match (words(a), words(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

/// The statements of a file, each as its words without comments and spaces.
fn words(source: &str) -> Option<Vec<Vec<(sql::Kind, String)>>> {
    use sql::Kind;
    let parts = sql::cut(source, false).ok()?;
    parts
        .iter()
        .flat_map(|part| &part.statements)
        .map(|sql| {
            let words = sql::tokens(&sql.text).ok()?;
            let comment = |kind| matches!(kind, Kind::LineComment | Kind::BlockComment);
            let code = words.into_iter().filter(|word| !comment(word.kind));
            Some(
                code.map(|word| (word.kind, word.text.to_string()))
                    .collect(),
            )
        })
        .collect()
}

/// One change file, checked; it needs a statement (FA-R61).
fn change(file: &str, source: &str, faults: &mut Faults) -> Change {
    let before = faults.found();
    let statements = statements(file, source, Of::Change, faults);
    if statements.is_empty() && faults.found() == before {
        let bad = Bad::new("there is no statement", "Write the SQL of the change.");
        faults.push(bad.at(file, Some(1), None));
    }
    Change {
        file: file.to_string(),
        statements,
    }
}

/// The value that VAM fills in with who pressed (TA-R179). No action declares a value of this name.
pub const PERSON: &str = "person";
/// [`PERSON`] as a statement writes it.
pub const PERSON_PARAM: &str = ":person";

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

/// The statements of a file without headers, checked. They take no values.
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
        let bad = match param.as_str() {
            PERSON_PARAM => Bad::new(
                "`:person` is filled in only for a button",
                "Use it in an action of actions.sql.",
            ),
            _ => bad,
        };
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
    file: String,
    rest: String,
    line: u32,
    below: Option<String>,
    statements: Vec<Sql>,
}

/// The entries of `queries.sql` and `queries/`, or of `actions.sql` and `actions/`, each name
/// once over all of them.
fn entries(
    sources: &[(&str, &str)],
    what: &str,
    example: &str,
    place: fn(String) -> Place,
    faults: &mut Faults,
) -> Vec<Entry> {
    let before = faults.found();
    let mut entries = Vec::new();
    let mut names: BTreeMap<String, (&str, u32)> = BTreeMap::new();
    let mut headers = 0;
    for &(file, source) in sources {
        let Some(parts) = cut(file, source, true, faults) else {
            continue;
        };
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
            if let Some((first, line)) = names.get(&name) {
                let bad = Bad::new(
                    format!("the name is used twice, first in {first}, line {line}"),
                    format!("Give each {what} its own name."),
                );
                faults.push(bad.at(file, Some(header.line), Some(place(name))));
                continue;
            }
            names.insert(name.clone(), (file, header.line));
            entries.push(Entry {
                rest: rest.to_string(),
                name,
                file: file.to_string(),
                line: header.line,
                below: header.below,
                statements: part.statements,
            });
        }
    }
    if let Some((file, _)) = sources.first() {
        if headers == 0 && faults.found() == before {
            let bad = Bad::new(
                format!("there is no {what}"),
                format!("Write `{example}` and its SQL."),
            );
            faults.push(bad.at(file, None, None));
        }
    }
    entries
}

/// With `screens`, a question may have `:page` and, checked with the screens, values.
fn questions(sources: &[(&str, &str)], screens: bool, faults: &mut Faults) -> Vec<Question> {
    let found = entries(
        sources,
        "question",
        "-- name: todos :many",
        Place::Question,
        faults,
    );
    let mut questions = Vec::new();
    for entry in found {
        let name = entry.name;
        let file = entry.file;
        let place = Place::Question(name.clone());
        let header = |bad: Bad| bad.at(&file, Some(entry.line), Some(place.clone()));
        if name == "here" {
            faults.push(header(Bad::new(
                "the name `here` is kept free",
                "Give the question another name.",
            )));
        }
        let many = header::question(&entry.rest, screens).map_err(|bad| faults.push(header(bad)));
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
            faults.push(bad.at(&file, Some(second.line), Some(place.clone())));
        }
        if let Err(bad) = statement::first_word(&sql, Of::Question) {
            faults.push(bad.at(&file, Some(sql.line), Some(place.clone())));
        }
        if !screens {
            no_params(&file, &sql, Some(&place), faults);
        }
        if let Ok((many, page)) = many {
            questions.push(Question {
                name,
                many,
                page,
                sql,
                file,
            });
        }
    }
    questions
}

fn actions(sources: &[(&str, &str)], faults: &mut Faults) -> Vec<Action> {
    let found = entries(
        sources,
        "action",
        "-- name: add (title: text) :free",
        Place::Action,
        faults,
    );
    if let Some(entry) = found.get(MAX_SMALL_ACTIONS) {
        let bad = Bad::new(
            format!("an app has at most {MAX_SMALL_ACTIONS} actions"),
            "Remove some, or join two into one.",
        );
        faults.push(bad.at(&entry.file, Some(entry.line), None));
    }
    found
        .into_iter()
        .filter_map(|entry| action(entry, faults))
        .collect()
}

fn action(entry: Entry, faults: &mut Faults) -> Option<Action> {
    let name = entry.name;
    let file = entry.file;
    let line = Some(entry.line);
    let place = Place::Action(name.clone());
    let header = |bad: Bad| bad.at(&file, line, Some(place.clone()));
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
            faults.push(bad.at(&file, Some(sql.line), Some(place.clone())));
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
        faults.push(bad.at(&file, line.map(|l| l + 1), Some(place.clone())));
    }
    let head = match header::action(&entry.rest) {
        Ok(head) => head,
        Err(bad) => {
            faults.push(header(bad));
            return None;
        }
    };

    if head.values.iter().any(|value| value.name == PERSON) {
        faults.push(header(Bad::new(
            "the name `person` is kept free",
            "Give the value another name. `:person` is who pressed, and is not declared.",
        )));
    }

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
            // VAM fills it in (TA-R179).
            if param == PERSON_PARAM {
                continue;
            }
            if !undeclared.insert(param.clone()) {
                continue;
            }
            let bad = match value {
                Some(value) => Bad::new(
                    format!("`{param}` is used, but is not a value of this action"),
                    match faults
                        .takes(&file, Some(at))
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
            faults.push(bad.at(&file, Some(at), Some(place.clone())));
        }
    }
    // A value that is written wrongly is likely the one that looks unused.
    if undeclared.is_empty() && !entry.statements.is_empty() {
        for value in &head.values {
            if !used.contains(value.name.as_str()) && value.name != PERSON {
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
        logic: None,
        line: entry.line,
        file,
    })
}

#[cfg(test)]
mod tests;
