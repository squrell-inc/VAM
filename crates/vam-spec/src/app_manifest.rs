//! The `page.json` manifest of an app page (design `pages-apps.md` section 3; AP-R1 to AP-R5).
//!
//! The rules are here, and not in vamd, so the agent's machine checks an app with the same code.
//! They need no cargo feature: the static guest build leaves `blocks` out.
//!
//! [`validate`] checks one manifest and names the first rule it breaks with a JSON pointer
//! (`manifest_invalid`). It reads no files: the publish path reads `page.json`, the Blocks page
//! and the snapshot from the newest commit and hands the bytes in.

use serde_json::{Map, Value};

use crate::app_ask::{AppDatabase, TableNote};
use crate::app_input::MAX_LIST_ROWS;

pub const MANIFEST_FILE: &str = "page.json";
pub const FORMAT: &str = "blocks/1";
pub const MAX_ACTIONS: usize = 32;
/// The same for an app made of files, whose `handler.command` is `vam:app` (full-apps FA-R241).
pub const MAX_SMALL_ACTIONS: usize = 64;
pub const MAX_FIELDS: usize = 32;
pub const MAX_COMMAND_ITEMS: usize = 16;
pub const MAX_FIELD_MAX_LENGTH: u64 = 4000;
pub const MAX_ENUM_ITEMS: usize = 50;
pub const MAX_NAME_CHARS: usize = 40;
pub const DEFAULT_TIMEOUT_SECS: u64 = 10;
pub const DEFAULT_CALL_MAX_SECS: u64 = 30;
/// `page.json` itself, in bytes.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// The snapshot file, in bytes (design section 3).
pub const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;
/// Every file an app version pins, together (lane 2's version cap, counted over each file).
pub const MAX_PINNED_BYTES: u64 = 20 * 1024 * 1024;

/// Why a manifest was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// `manifest_invalid`: the JSON pointer of the field and what is wrong with it.
    Invalid { pointer: String, message: String },
}

impl ManifestError {
    /// The tool-result text of the typed answer.
    pub fn text(&self) -> String {
        match self {
            ManifestError::Invalid { pointer, message } => {
                format!("manifest_invalid: {pointer}: {message}")
            }
        }
    }
}

fn invalid(pointer: impl Into<String>, message: impl Into<String>) -> ManifestError {
    ManifestError::Invalid {
        pointer: pointer.into(),
        message: message.into(),
    }
}

/// One JSON pointer segment (RFC 6901 escapes).
pub fn pointer_segment(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// An action name: `[a-z][a-z0-9_]{0,39}`.
pub fn valid_action_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('a'..='z'))
        && name.len() <= MAX_NAME_CHARS
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'))
}

/// A checked manifest: what publish and the call path read.
#[derive(Debug, Clone, PartialEq)]
pub struct AppManifest {
    /// The Blocks file, relative to the app folder.
    pub page: String,
    pub command: Vec<String>,
    pub timeout_secs: u64,
    pub actions: Vec<String>,
    /// The names of the outside-effect actions (OA-R1), in manifest order.
    pub effects: Vec<String>,
    /// Relative to the app folder.
    pub snapshot: Option<String>,
    /// Relative to the app folder, without a trailing slash.
    pub data_folder: Option<String>,
    /// The app's own print style, relative to the app folder. Publishing refuses an `Err`
    /// (CO-R205); drawing and calls ignore it, so a version pinned before the field had a meaning
    /// still opens (CO-R210).
    pub print_css: Result<Option<String>, ManifestError>,
    /// The app's colour (full-apps FA-R346). Publishing refuses an `Err`; drawing ignores it, so
    /// a version pinned before the field had a meaning still opens.
    pub accent: Result<Option<String>, ManifestError>,
    /// Where the app's data is and what it means (agent-apps UA-R97). Publishing refuses an `Err`;
    /// everything else takes it as no `database`.
    pub database: Result<Option<AppDatabase>, ManifestError>,
    pub has_schema: bool,
    pub value: Value,
}

impl AppManifest {
    /// Whether an agent must ask the person before it presses `action` (UA-R6).
    pub fn asks_first(&self, action: &str) -> bool {
        self.value
            .get("actions")
            .and_then(|a| a.get(action))
            .is_none_or(asks_first)
    }

    /// Whether only the owner and approvers may press `action` (TA-R171). The only reader of
    /// `approversOnly`.
    pub fn approvers_only(&self, action: &str) -> bool {
        self.value
            .get("actions")
            .and_then(|a| a.get(action))
            .is_some_and(approvers_only)
    }

    /// The buttons that only the owner and approvers may press, by name.
    pub fn approvers_only_buttons(&self) -> Vec<&str> {
        let actions = self.value.get("actions").and_then(Value::as_object);
        let actions = actions.into_iter().flatten();
        actions
            .filter(|(_, def)| approvers_only(def))
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

/// Longest `description` of an action, in characters.
pub const MAX_DESCRIPTION_CHARS: usize = 200;

/// Words in an action's name that often mean a press can't be undone or reaches other people.
const RISKY_WORDS: [&str; 5] = ["delete", "remove", "send", "approve", "pay"];

/// The rules a manifest must also meet to be published (UA-R1 to UA-R4, UA-R97). [`validate`] does not
/// apply them, so an app published before they existed still opens and runs. `asking` names the
/// actions the page itself asks about. The error names every fault, one per line, with the
/// pointer of the first.
pub fn check_publish_rules(app: &AppManifest, asking: &[String]) -> Result<(), ManifestError> {
    let empty = Map::new();
    let actions = app
        .value
        .get("actions")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let page_asks = |name: &str| asking.iter().any(|a| a == name);
    let mut unmarked: Vec<&str> = Vec::new();
    let mut contradicting: Vec<&str> = Vec::new();
    let mut descriptions: Vec<(String, String)> = Vec::new();
    for (name, def) in actions {
        match def.get("askFirst").and_then(Value::as_bool) {
            None => unmarked.push(name),
            Some(false) if page_asks(name) => contradicting.push(name),
            Some(_) => {}
        }
        if def.get("approversOnly").is_some_and(|v| !v.is_boolean()) {
            descriptions.push((
                format!("/actions/{}/approversOnly", pointer_segment(name)),
                format!("set approversOnly to true or false on {name}, or leave it out"),
            ));
        }
        if !valid_description(def.get("description")) {
            descriptions.push((
                format!("/actions/{}/description", pointer_segment(name)),
                format!(
                    "the description of {name} must be one line of text, 1 to {MAX_DESCRIPTION_CHARS} characters"
                ),
            ));
        }
    }
    let mark_at = |name: &str| format!("/actions/{}/askFirst", pointer_segment(name));
    let mut faults: Vec<(String, String)> = Vec::new();
    if let Some(first) = unmarked.first() {
        let mut text = format!(
            "set askFirst to true or false on: {}. True means an agent must ask the person before it presses",
            unmarked.join(", ")
        );
        let must: Vec<&str> = unmarked.iter().copied().filter(|n| page_asks(n)).collect();
        if !must.is_empty() {
            text.push_str(&format!(
                ". It must be true on: {}, because the page asks the person there (confirm, or tone danger)",
                must.join(", ")
            ));
        }
        faults.push((mark_at(first), text));
    }
    if let Some(first) = contradicting.first() {
        faults.push((
            mark_at(first),
            format!(
                "set askFirst to true on: {}, because the page asks the person there (confirm, or tone danger)",
                contradicting.join(", ")
            ),
        ));
    }
    faults.extend(descriptions);
    if let Err(ManifestError::Invalid { pointer, message }) = &app.database {
        faults.push((pointer.clone(), message.clone()));
    }
    let Some((pointer, _)) = faults.first() else {
        return Ok(());
    };
    let pointer = pointer.clone();
    let lines: Vec<String> = faults.into_iter().map(|(_, text)| text).collect();
    Err(invalid(pointer, lines.join("\n")))
}

/// Missing, null, or one line of 1 to 200 characters (UA-R3).
fn valid_description(description: Option<&Value>) -> bool {
    match description {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => short_line(s),
        Some(_) => false,
    }
}

/// One line of 1 to 200 characters.
fn short_line(text: &str) -> bool {
    (1..=MAX_DESCRIPTION_CHARS).contains(&text.trim().chars().count())
        && !text.contains(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
}

/// Most bytes of the notes of `database`, with the table and column names they belong to.
pub const MAX_NOTES_BYTES: usize = 6 * 1024;

/// `value` as a map that holds no key but `known`.
fn map_of<'a>(
    value: &'a Value,
    at: &str,
    known: &[&str],
) -> Result<&'a Map<String, Value>, ManifestError> {
    let Some(map) = value.as_object() else {
        return Err(invalid(at, "must be a map"));
    };
    match map.keys().find(|k| !known.contains(&k.as_str())) {
        Some(key) => Err(invalid(
            format!("{at}/{}", pointer_segment(key)),
            format!("unknown key; {at} takes only {}", known.join(" and ")),
        )),
        None => Ok(map),
    }
}

fn note_text(value: &Value, at: &str) -> Result<String, ManifestError> {
    match value.as_str() {
        Some(note) if short_line(note) => Ok(note.trim().to_string()),
        _ => Err(invalid(
            at,
            format!("a note must be one line of text, 1 to {MAX_DESCRIPTION_CHARS} characters"),
        )),
    }
}

/// `database`: the app's SQLite file and the notes on its tables (UA-R97).
fn database_field(
    obj: &Map<String, Value>,
    data_folder: Option<&str>,
) -> Result<Option<AppDatabase>, ManifestError> {
    let Some(value) = obj.get("database").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let fields = map_of(value, "/database", &["file", "tables"])?;
    let Some(folder) = data_folder else {
        return Err(invalid(
            "/database",
            "database needs dataFolder, the folder its file is in",
        ));
    };
    let file = match fields.get("file") {
        None => None,
        Some(file) => Some(
            file.as_str()
                .and_then(relative_path)
                .filter(|f| {
                    f.strip_prefix(folder)
                        .is_some_and(|rest| rest.starts_with('/'))
                })
                .ok_or_else(|| {
                    invalid(
                        "/database/file",
                        format!(
                            "file must be a relative path inside dataFolder, such as {folder}/app.db"
                        ),
                    )
                })?,
        ),
    };
    let mut database = AppDatabase {
        file,
        tables: Default::default(),
    };
    let Some(tables) = fields.get("tables") else {
        return Ok(Some(database));
    };
    let Some(tables) = tables.as_object() else {
        return Err(invalid(
            "/database/tables",
            "tables must be a map of tables",
        ));
    };
    let mut bytes = 0;
    for (name, table) in tables {
        let at = format!("/database/tables/{}", pointer_segment(name));
        let table = map_of(table, &at, &["note", "columns"])?;
        let mut known = TableNote::default();
        bytes += name.len();
        if let Some(note) = table.get("note") {
            let note = note_text(note, &format!("{at}/note"))?;
            bytes += note.len();
            known.note = Some(note);
        }
        if let Some(columns) = table.get("columns") {
            let Some(columns) = columns.as_object() else {
                return Err(invalid(
                    format!("{at}/columns"),
                    "columns must be a map of column names and notes",
                ));
            };
            for (column, note) in columns {
                let note = note_text(note, &format!("{at}/columns/{}", pointer_segment(column)))?;
                bytes += column.len() + note.len();
                known.columns.insert(column.clone(), note);
            }
        }
        database.tables.insert(name.clone(), known);
    }
    if bytes > MAX_NOTES_BYTES {
        return Err(invalid(
            "/database/tables",
            format!(
                "the names and notes are {bytes} bytes together, at most {MAX_NOTES_BYTES} fit; keep the notes that say what a reader can't guess"
            ),
        ));
    }
    Ok(Some(database))
}

/// `(pointer, message)` for each action that is free to press and has a name like delete or
/// send (UA-R5). A warning, never a refusal.
pub fn risky_name_warnings(app: &AppManifest) -> Vec<(String, String)> {
    app.actions
        .iter()
        .filter(|name| !app.asks_first(name))
        .filter(|name| is_risky_name(name))
        .map(|name| {
            (
                format!("/actions/{}/askFirst", pointer_segment(name)),
                format!(
                    "action {name} has askFirst false; set it to true if the press can't be undone or reaches other people"
                ),
            )
        })
        .collect()
}

/// Whether the name of an action holds a word like delete or send (UA-R5).
pub(crate) fn is_risky_name(name: &str) -> bool {
    name.split('_').any(|word| RISKY_WORDS.contains(&word))
}

/// Whether an entry of `actions` asks the person first: only `askFirst` false means free, and
/// anything else, a missing mark of an older app included, means ask (UA-R6).
pub fn asks_first(action: &Value) -> bool {
    action.get("askFirst") != Some(&Value::Bool(false))
}

/// Whether an entry of `actions` is for approvers only: a value that is there and isn't `false`
/// counts as yes.
pub(crate) fn approvers_only(action: &Value) -> bool {
    action
        .get("approversOnly")
        .is_some_and(|v| v != &Value::Bool(false))
}

/// A relative path inside the app folder, normalised (`a/./b` to `a/b`, no `..`, no leading `/`,
/// no trailing `/`).
pub fn relative_path(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('/') || raw.contains('\\') || raw.contains('\0') {
        return None;
    }
    let mut parts = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => return None,
            s => parts.push(s),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn path_field(
    obj: &Map<String, Value>,
    name: &str,
    required: bool,
) -> Result<Option<String>, ManifestError> {
    let pointer = format!("/{name}");
    match obj.get(name) {
        None | Some(Value::Null) if !required => Ok(None),
        None | Some(Value::Null) => Err(invalid(pointer, format!("{name} is required"))),
        Some(Value::String(s)) => relative_path(s).map(Some).ok_or_else(|| {
            invalid(
                pointer,
                format!("{name} must be a relative path inside the app folder"),
            )
        }),
        Some(_) => Err(invalid(pointer, format!("{name} must be a string"))),
    }
}

/// Most workspace names in a `dataFolder`.
const MAX_DATA_FOLDER_NAMES: usize = 4;

/// Why a `dataFolder` value breaks the rule of [`data_folder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataFolderError {
    /// Empty, too long, a bad name or `.vam`.
    Invalid,
    /// `..` or a leading `/`.
    OutsideAppFolder,
}

/// A folder name: ASCII letters, digits, `-`, `_`, `.`; not `.`, `..` or `.vam`.
fn valid_folder_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.eq_ignore_ascii_case(".vam")
        && name.len() <= 255
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// DF-R1 rule part and DF-R28: a relative folder path of 1 to 4 valid workspace names, no `..`,
/// no leading `/`, no `.vam`. One trailing slash is dropped, so `data/` and `data` are the same
/// folder. Returns the normalised value.
pub fn data_folder(value: &str) -> Result<String, DataFolderError> {
    if value.starts_with('/') {
        return Err(DataFolderError::OutsideAppFolder);
    }
    let trimmed = value.strip_suffix('/').unwrap_or(value);
    if trimmed.split('/').any(|s| s == "..") {
        return Err(DataFolderError::OutsideAppFolder);
    }
    let names: Vec<&str> = trimmed.split('/').collect();
    if names.len() > MAX_DATA_FOLDER_NAMES || !names.iter().all(|s| valid_folder_name(s)) {
        return Err(DataFolderError::Invalid);
    }
    Ok(trimmed.to_string())
}

/// `dataFolder` (DF-R1, DF-R28): the rule of [`data_folder`], the same one the session start
/// applies to HEAD, so a value accepted here is never refused there for its shape. Returns the
/// normalised value, without the trailing slash.
fn data_folder_field(obj: &Map<String, Value>) -> Result<Option<String>, ManifestError> {
    match obj.get("dataFolder") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => data_folder(s).map(Some).map_err(|_| {
            invalid(
                "/dataFolder",
                "dataFolder must be a relative folder path of 1 to 4 valid names inside the app folder, with no `..`, no leading `/` and no `.vam`",
            )
        }),
        Some(_) => Err(invalid("/dataFolder", "dataFolder must be a string")),
    }
}

fn check_input(action: &str, input: &Value) -> Result<(), ManifestError> {
    check_fields(
        format!("/actions/{}/input", pointer_segment(action)),
        input,
        FieldsOf::Input,
    )
}

/// Whose field map is checked. Only an action's `input` may hold a `list` (UA-R7).
#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldsOf {
    Input,
    Row,
    EffectValues,
}

/// One field map (an action's `input`, a list's `fields`, an effect's `values`) at JSON pointer
/// `base`.
fn check_fields(base: String, input: &Value, of: FieldsOf) -> Result<(), ManifestError> {
    let what = match of {
        FieldsOf::Input => "input",
        FieldsOf::Row => "fields",
        FieldsOf::EffectValues => "values",
    };
    let Some(fields) = input.as_object() else {
        return Err(invalid(base, format!("{what} must be a map of fields")));
    };
    if fields.len() > MAX_FIELDS {
        return Err(invalid(base, format!("at most {MAX_FIELDS} input fields")));
    }
    for (name, def) in fields {
        let at = format!("{base}/{}", pointer_segment(name));
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            return Err(invalid(at, "a field name is 1 to 40 characters"));
        }
        let Some(def) = def.as_object() else {
            return Err(invalid(at, "a field is a map with a type"));
        };
        let ty = match (def.get("type").and_then(Value::as_str), of) {
            (Some(t @ ("string" | "number" | "integer" | "boolean" | "date")), _) => t,
            (Some("list"), FieldsOf::Input) => "list",
            (Some("list"), FieldsOf::Row) => {
                return Err(invalid(
                    format!("{at}/type"),
                    "a list cannot hold another list",
                ))
            }
            (_, FieldsOf::Input) => {
                return Err(invalid(
                    format!("{at}/type"),
                    "type must be string, number, integer, boolean, date or list",
                ))
            }
            _ => {
                return Err(invalid(
                    format!("{at}/type"),
                    "type must be string, number, integer, boolean or date",
                ))
            }
        };
        if let Some(r) = def.get("required") {
            if !r.is_boolean() {
                return Err(invalid(
                    format!("{at}/required"),
                    "required must be true or false",
                ));
            }
        }
        if ty == "list" {
            check_list(&at, def)?;
            continue;
        }
        if let Some(m) = def.get("maxLength") {
            match m.as_u64() {
                Some(n) if (1..=MAX_FIELD_MAX_LENGTH).contains(&n) => {}
                _ => {
                    return Err(invalid(
                        format!("{at}/maxLength"),
                        "maxLength must be an integer from 1 to 4000",
                    ))
                }
            }
            if ty != "string" {
                return Err(invalid(
                    format!("{at}/maxLength"),
                    "maxLength is only for type string",
                ));
            }
        }
        for bound in ["min", "max"] {
            if let Some(b) = def.get(bound) {
                if !b.is_number() {
                    return Err(invalid(
                        format!("{at}/{bound}"),
                        format!("{bound} must be a number"),
                    ));
                }
                if !matches!(ty, "number" | "integer") {
                    return Err(invalid(
                        format!("{at}/{bound}"),
                        format!("{bound} is only for type number or integer"),
                    ));
                }
            }
        }
        if let (Some(lo), Some(hi)) = (
            def.get("min").and_then(Value::as_f64),
            def.get("max").and_then(Value::as_f64),
        ) {
            if lo > hi {
                return Err(invalid(format!("{at}/min"), "min is more than max"));
            }
        }
        if let Some(e) = def.get("enum") {
            match e.as_array() {
                Some(list) if !list.is_empty() && list.len() <= MAX_ENUM_ITEMS => {}
                _ => {
                    return Err(invalid(
                        format!("{at}/enum"),
                        "enum must be a list of 1 to 50 values",
                    ))
                }
            }
        }
    }
    Ok(())
}

/// The rules of a `list` value (UA-R7): its rows' `fields`, and `maxItems` rows at most.
fn check_list(at: &str, def: &Map<String, Value>) -> Result<(), ManifestError> {
    for key in ["min", "max", "enum", "maxLength"] {
        if def.contains_key(key) {
            return Err(invalid(
                format!("{at}/{key}"),
                format!("{key} is not for type list; set it on a value in fields"),
            ));
        }
    }
    if let Some(n) = def.get("maxItems") {
        if !n
            .as_u64()
            .is_some_and(|n| (1..=MAX_LIST_ROWS as u64).contains(&n))
        {
            return Err(invalid(
                format!("{at}/maxItems"),
                format!("maxItems must be an integer from 1 to {MAX_LIST_ROWS}"),
            ));
        }
    }
    let base = format!("{at}/fields");
    match def.get("fields") {
        Some(fields) if fields.as_object().is_some_and(|f| !f.is_empty()) => {
            check_fields(base, fields, FieldsOf::Row)
        }
        _ => Err(invalid(
            base,
            format!("a list needs fields, a map of 1 to {MAX_FIELDS} fields for one row"),
        )),
    }
}

/// `printCss` (CO-R205): a `.css` file of the app folder, outside the data folder.
fn print_css_field(
    obj: &Map<String, Value>,
    data_folder: Option<&str>,
) -> Result<Option<String>, ManifestError> {
    let Some(file) = path_field(obj, "printCss", false)? else {
        return Ok(None);
    };
    if !file.to_ascii_lowercase().ends_with(".css") {
        return Err(invalid("/printCss", "printCss must name a .css file"));
    }
    // The name goes into the page as a link: plain characters mean the same file everywhere.
    if !file
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
    {
        return Err(invalid(
            "/printCss",
            "printCss may hold only letters, digits, `.`, `_`, `-` and `/`",
        ));
    }
    if data_folder.is_some_and(|d| file.starts_with(&format!("{d}/"))) {
        return Err(invalid(
            "/printCss",
            "the print style cannot be inside dataFolder",
        ));
    }
    Ok(Some(file))
}

/// `accent` (full-apps FA-R346): one of the names of `spec/page/accents.json`.
fn accent_field(obj: &Map<String, Value>) -> Result<Option<String>, ManifestError> {
    match obj.get("accent") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) if crate::accents::is_accent(name) => Ok(Some(name.clone())),
        Some(value) => {
            let name = value.as_str().unwrap_or_default();
            Err(invalid(
                "/accent",
                format!("no colour of apps. {}", crate::accents::accent_fix(name)),
            ))
        }
    }
}

/// Checks a manifest (AP-R1 to AP-R3). The first rule broken is named with its JSON pointer.
/// `call_max_secs` is the longest handler time an app may ask for on this node.
pub fn validate(manifest: &Value, call_max_secs: u64) -> Result<AppManifest, ManifestError> {
    let Some(obj) = manifest.as_object() else {
        return Err(invalid("", "page.json must be a JSON object"));
    };
    if obj.get("v").and_then(Value::as_u64) != Some(1) {
        return Err(invalid("/v", "v must be the integer 1"));
    }
    if obj.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(invalid("/format", "format must be \"blocks/1\""));
    }
    let page = path_field(obj, "page", true)?.unwrap_or_default();

    let handler = match obj.get("handler") {
        Some(Value::Object(h)) => h,
        _ => return Err(invalid("/handler", "handler must be a map with a command")),
    };
    let command: Vec<String> = match handler.get("command").and_then(Value::as_array) {
        Some(list) if !list.is_empty() && list.len() <= MAX_COMMAND_ITEMS => {
            let mut out = Vec::new();
            for (i, item) in list.iter().enumerate() {
                match item.as_str() {
                    Some(s) if !s.is_empty() && !s.contains('\0') => out.push(s.to_string()),
                    _ => {
                        return Err(invalid(
                            format!("/handler/command/{i}"),
                            "a command item is a non-empty string",
                        ))
                    }
                }
            }
            out
        }
        _ => {
            return Err(invalid(
                "/handler/command",
                "command must be a list of 1 to 16 strings",
            ))
        }
    };
    let max = call_max_secs;
    let timeout_secs = match handler.get("timeoutSecs") {
        None | Some(Value::Null) => DEFAULT_TIMEOUT_SECS.min(max),
        Some(t) => match t.as_u64() {
            Some(n) if (1..=max).contains(&n) => n,
            _ => {
                return Err(invalid(
                    "/handler/timeoutSecs",
                    format!("timeoutSecs must be an integer from 1 to {max}"),
                ))
            }
        },
    };

    let most = if command == [crate::small_app::COMMAND] {
        MAX_SMALL_ACTIONS
    } else {
        MAX_ACTIONS
    };
    let actions = match obj.get("actions") {
        Some(Value::Object(a)) if !a.is_empty() && a.len() <= most => a,
        _ => {
            return Err(invalid(
                "/actions",
                format!("actions must be a map of 1 to {most} actions"),
            ))
        }
    };
    for (name, def) in actions {
        let at = format!("/actions/{}", pointer_segment(name));
        if !valid_action_name(name) {
            return Err(invalid(at, "an action name is [a-z][a-z0-9_]{0,39}"));
        }
        let Some(def) = def.as_object() else {
            return Err(invalid(at, "an action is a map with an input"));
        };
        if let Some(input) = def.get("input") {
            check_input(name, input)?;
        }
    }

    let snapshot = path_field(obj, "snapshot", false)?;
    let data_folder = data_folder_field(obj)?;
    if let Some(s) = &snapshot {
        if s == MANIFEST_FILE || *s == page {
            return Err(invalid(
                "/snapshot",
                "snapshot cannot be page.json or the page file",
            ));
        }
    }
    // DF-R2: a snapshot outside the data folder would not survive a stop with it.
    if let (Some(s), Some(d)) = (&snapshot, &data_folder) {
        if !s.starts_with(&format!("{d}/")) {
            return Err(invalid(
                "/snapshot",
                "snapshot must be inside dataFolder when the app has one",
            ));
        }
    }
    if let Some(d) = &data_folder {
        if page.starts_with(&format!("{d}/")) {
            return Err(invalid(
                "/dataFolder",
                "the page file cannot be inside dataFolder",
            ));
        }
    }
    let print_css = print_css_field(obj, data_folder.as_deref());
    let database = database_field(obj, data_folder.as_deref());
    let has_schema = match obj.get("schema") {
        None | Some(Value::Null) => false,
        Some(Value::Object(_)) => true,
        Some(_) => return Err(invalid("/schema", "schema must be a JSON schema object")),
    };
    let effects = check_effects(obj.get("effects"), actions)?;
    Ok(AppManifest {
        page,
        command,
        timeout_secs,
        actions: actions.keys().cloned().collect(),
        effects,
        snapshot,
        data_folder,
        print_css,
        accent: accent_field(obj),
        database,
        has_schema,
        value: manifest.clone(),
    })
}

/// Longest `label` of an effect, in characters.
pub const MAX_LABEL_CHARS: usize = 80;

/// The names inside the `{slot}` of a whole-string slot: `"{ticket}"` gives `ticket`.
pub fn whole_slot(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    (!inner.is_empty() && !inner.contains(['{', '}'])).then_some(inner)
}

/// Checks the `effects` map (OA-R1 to OA-R4) and returns the names in order. An entry is
/// `{label, tool: {connection|broker, name}, args, values}`.
pub(crate) fn check_effects(
    effects: Option<&Value>,
    actions: &Map<String, Value>,
) -> Result<Vec<String>, ManifestError> {
    let map = match effects {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Object(m)) => m,
        Some(_) => return Err(invalid("/effects", "effects must be a map")),
    };
    let mut names = Vec::new();
    for (name, def) in map {
        let at = format!("/effects/{}", pointer_segment(name));
        if !valid_action_name(name) {
            return Err(invalid(at, "an effect name is [a-z][a-z0-9_]{0,39}"));
        }
        if actions.contains_key(name) {
            return Err(invalid(at, "an effect name cannot also be an action name"));
        }
        let Some(def) = def.as_object() else {
            return Err(invalid(at, "an effect is a map with label, tool and args"));
        };
        match def.get("label").and_then(Value::as_str).map(str::trim) {
            Some(l) if !l.is_empty() && l.chars().count() <= MAX_LABEL_CHARS => {}
            _ => {
                return Err(invalid(
                    format!("{at}/label"),
                    "label is required, 1 to 80 characters",
                ))
            }
        }
        check_effect_tool(&at, def.get("tool"))?;
        let values = match def.get("values") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(v) => v.clone(),
        };
        check_fields(format!("{at}/values"), &values, FieldsOf::EffectValues)?;
        let declared = values.as_object().cloned().unwrap_or_default();
        match def.get("args") {
            None | Some(Value::Null) => {}
            Some(args @ Value::Object(_)) => check_slots(&format!("{at}/args"), args, &declared)?,
            Some(_) => return Err(invalid(format!("{at}/args"), "args must be a map")),
        }
        names.push(name.clone());
    }
    Ok(names)
}

/// `tool` is exactly `{connection, name}` or `{broker, name}`, each a non-empty string.
fn check_effect_tool(at: &str, tool: Option<&Value>) -> Result<(), ManifestError> {
    let pointer = format!("{at}/tool");
    let Some(tool) = tool.and_then(Value::as_object) else {
        return Err(invalid(
            pointer,
            "tool must be {connection, name} or {broker, name}",
        ));
    };
    let target = match (tool.get("connection"), tool.get("broker")) {
        (Some(c), None) => ("connection", c),
        (None, Some(b)) => ("broker", b),
        _ => {
            return Err(invalid(
                pointer,
                "tool must be {connection, name} or {broker, name}",
            ))
        }
    };
    for (key, v) in [target, ("name", tool.get("name").unwrap_or(&Value::Null))] {
        if !v.as_str().is_some_and(|s| !s.trim().is_empty()) {
            return Err(invalid(
                format!("{pointer}/{key}"),
                format!("{key} must be a non-empty string"),
            ));
        }
    }
    if tool.len() != 2 {
        return Err(invalid(
            pointer,
            "tool must be {connection, name} or {broker, name}",
        ));
    }
    Ok(())
}

/// A `{value}` slot is a whole string and names a declared value (OA-R4).
fn check_slots(at: &str, v: &Value, declared: &Map<String, Value>) -> Result<(), ManifestError> {
    match v {
        Value::String(s) if s.contains(['{', '}']) => match whole_slot(s) {
            Some(slot) if declared.contains_key(slot) => Ok(()),
            Some(slot) => Err(invalid(
                at,
                format!("`{{{slot}}}` is not declared in values"),
            )),
            None => Err(invalid(
                at,
                "a {value} slot must be the whole string, with no text around it",
            )),
        },
        Value::Object(m) => m.iter().try_for_each(|(k, x)| {
            check_slots(&format!("{at}/{}", pointer_segment(k)), x, declared)
        }),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, x)| check_slots(&format!("{at}/{i}"), x, declared)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn validate(manifest: &Value) -> Result<AppManifest, ManifestError> {
        super::validate(manifest, DEFAULT_CALL_MAX_SECS)
    }

    /// UA-R97: publishing names the fault of each rule; the manifest itself stays valid.
    #[test]
    fn a_database_that_breaks_a_rule_is_refused_at_publish_only() {
        let at_publish = |database: Value, folder: Option<&str>| {
            let mut m = json!({
                "v": 1, "format": "blocks/1", "page": "page.blocks",
                "handler": { "command": ["python3", "handler.py"] },
                "actions": { "add": { "askFirst": false, "input": {} } },
                "database": database,
            });
            if let Some(folder) = folder {
                m["dataFolder"] = json!(folder);
            }
            let app = validate(&m).expect("the app opens whatever `database` holds");
            (check_publish_rules(&app, &[]), app.database.ok().flatten())
        };
        let fine = json!({ "file": "data/./app.db", "tables": { "claim": {
            "note": " one row per claim ", "columns": { "amount": "rupees" }
        }, "bare": {} } });
        let (checked, database) = at_publish(fine.clone(), Some("data/"));
        assert_eq!(checked, Ok(()));
        let database = database.unwrap();
        assert_eq!(database.file.as_deref(), Some("data/app.db"));
        assert_eq!(
            database.tables["claim"].note.as_deref(),
            Some("one row per claim")
        );
        assert_eq!(database.tables["claim"].columns["amount"], "rupees");
        assert_eq!(at_publish(json!({}), Some("data")).0, Ok(()));
        assert_eq!(at_publish(Value::Null, None).0, Ok(()));

        let note = |text: &str| json!({ "tables": { "a/b": { "note": text } } });
        let half = "n".repeat(200);
        let columns = |n: usize| -> Value {
            let notes: Map<String, Value> =
                (0..n).map(|i| (format!("c{i:03}"), json!(half))).collect();
            json!({ "tables": { "t": { "columns": notes } } })
        };
        assert_eq!(at_publish(note(&half), Some("data")).0, Ok(()));
        // 30 columns of 204 bytes and the table's name are 6,121 bytes.
        assert_eq!(at_publish(columns(30), Some("data")).0, Ok(()));
        for (database, folder, pointer) in [
            (fine, None, "/database"),
            (json!([]), Some("data"), "/database"),
            (json!("data/app.db"), Some("data"), "/database"),
            (json!({ "path": "x" }), Some("data"), "/database/path"),
            (json!({ "file": 3 }), Some("data"), "/database/file"),
            (json!({ "file": null }), Some("data"), "/database/file"),
            (
                json!({ "file": "/data/a.db" }),
                Some("data"),
                "/database/file",
            ),
            (
                json!({ "file": "data/../a.db" }),
                Some("data"),
                "/database/file",
            ),
            (
                json!({ "file": "database/a.db" }),
                Some("data"),
                "/database/file",
            ),
            (json!({ "file": "data" }), Some("data"), "/database/file"),
            (json!({ "tables": [] }), Some("data"), "/database/tables"),
            (
                json!({ "tables": { "t": "x" } }),
                Some("data"),
                "/database/tables/t",
            ),
            (
                json!({ "tables": { "t": { "type": "x" } } }),
                Some("data"),
                "/database/tables/t/type",
            ),
            (
                json!({ "tables": { "t": { "columns": [] } } }),
                Some("data"),
                "/database/tables/t/columns",
            ),
            (
                json!({ "tables": { "t": { "columns": { "c": 1 } } } }),
                Some("data"),
                "/database/tables/t/columns/c",
            ),
            (note(""), Some("data"), "/database/tables/a~1b/note"),
            (
                note("two\nlines"),
                Some("data"),
                "/database/tables/a~1b/note",
            ),
            (
                note(&"n".repeat(201)),
                Some("data"),
                "/database/tables/a~1b/note",
            ),
            (columns(31), Some("data"), "/database/tables"),
        ] {
            let (checked, kept) = at_publish(database.clone(), folder);
            let Err(ManifestError::Invalid { pointer: at, .. }) = checked else {
                panic!("{database} was accepted");
            };
            assert_eq!(at, pointer, "{database}");
            assert_eq!(kept, None);
        }
    }

    fn good() -> Value {
        json!({
            "v": 1, "format": "blocks/1", "page": "page.blocks",
            "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 10 },
            "actions": { "add": { "input": { "by": { "type": "integer", "required": true, "min": 0 } } } },
            "snapshot": "data/snapshot.json", "dataFolder": "data/", "effects": {},
            "schema": { "type": "object" }
        })
    }

    fn pointer_of(v: &Value) -> String {
        match validate(v) {
            Err(ManifestError::Invalid { pointer, .. }) => pointer,
            other => panic!("expected manifest_invalid, got {other:?}"),
        }
    }

    #[test]
    fn a_good_manifest_is_accepted_and_keeps_its_folders_without_a_trailing_slash() {
        let m = validate(&good()).unwrap();
        assert_eq!(m.page, "page.blocks");
        assert_eq!(m.command, ["python3", "handler.py"]);
        assert_eq!(m.timeout_secs, 10);
        assert_eq!(m.actions, ["add"]);
        assert_eq!(m.snapshot.as_deref(), Some("data/snapshot.json"));
        assert_eq!(m.data_folder.as_deref(), Some("data"));
        assert!(m.has_schema);
    }

    #[test]
    fn each_manifest_rule_names_its_json_pointer() {
        let case = |edit: &dyn Fn(&mut Value), want: &str| {
            let mut m = good();
            edit(&mut m);
            assert_eq!(pointer_of(&m), want);
        };
        case(&|m| m["v"] = json!(2), "/v");
        case(&|m| m["v"] = json!("1"), "/v");
        case(&|m| m["format"] = json!("blocks/2"), "/format");
        case(
            &|m| {
                m.as_object_mut().unwrap().remove("page");
            },
            "/page",
        );
        case(&|m| m["page"] = json!("../page.blocks"), "/page");
        case(&|m| m["page"] = json!("/etc/x"), "/page");
        case(&|m| m["handler"] = json!("x"), "/handler");
        case(&|m| m["handler"]["command"] = json!([]), "/handler/command");
        case(
            &|m| m["handler"]["command"] = json!(["a", 3]),
            "/handler/command/1",
        );
        case(
            &|m| m["handler"]["command"] = json!(vec!["a"; 17]),
            "/handler/command",
        );
        case(
            &|m| m["handler"]["timeoutSecs"] = json!(0),
            "/handler/timeoutSecs",
        );
        case(
            &|m| m["handler"]["timeoutSecs"] = json!(31),
            "/handler/timeoutSecs",
        );
        case(&|m| m["actions"] = json!({}), "/actions");
        case(&|m| m["actions"]["Add!"] = json!({}), "/actions/Add!");
        case(&|m| m["actions"]["a/b"] = json!({}), "/actions/a~1b");
        case(
            &|m| m["actions"]["add"]["input"]["by"]["type"] = json!("float"),
            "/actions/add/input/by/type",
        );
        case(
            &|m| m["actions"]["add"]["input"]["by"]["enum"] = json!([]),
            "/actions/add/input/by/enum",
        );
        case(
            &|m| m["actions"]["add"]["input"]["by"]["maxLength"] = json!(5),
            "/actions/add/input/by/maxLength",
        );
        case(
            &|m| m["actions"]["add"]["input"] = json!([]),
            "/actions/add/input",
        );
        case(&|m| m["snapshot"] = json!(3), "/snapshot");
        case(&|m| m["dataFolder"] = json!("../data"), "/dataFolder");
        case(&|m| m["schema"] = json!("x"), "/schema");

        let mut many = good();
        for i in 0..33 {
            many["actions"][format!("a{i}")] = json!({});
        }
        assert_eq!(pointer_of(&many), "/actions");
        let mut fields = good();
        for i in 0..33 {
            fields["actions"]["add"]["input"][format!("f{i}")] = json!({"type": "string"});
        }
        assert_eq!(pointer_of(&fields), "/actions/add/input");
        assert_eq!(pointer_of(&json!([])), "");
    }

    #[test]
    fn a_data_folder_follows_the_one_to_four_names_rule_at_data_folder() {
        for (value, ok) in [
            ("data", Some("data")),
            ("data/", Some("data")),
            ("a/b/c/d/", Some("a/b/c/d")),
            ("a/b/c/d/e", None),
            ("a//b", None),
            ("./data", None),
            ("/data", None),
            ("../data", None),
            ("data/../x", None),
            (".vam", None),
            ("data/.vam", None),
            ("a b", None),
            ("", None),
        ] {
            let mut m = good();
            m["dataFolder"] = json!(value);
            m.as_object_mut().unwrap().remove("snapshot");
            match ok {
                Some(want) => {
                    assert_eq!(validate(&m).unwrap().data_folder.as_deref(), Some(want))
                }
                None => assert_eq!(pointer_of(&m), "/dataFolder", "{value:?}"),
            }
        }
        let mut m = good();
        m["dataFolder"] = json!(7);
        assert_eq!(pointer_of(&m), "/dataFolder");
    }

    #[test]
    fn a_snapshot_must_be_inside_the_data_folder_when_the_app_has_one() {
        let mut inside = good();
        inside["snapshot"] = json!("data/deep/snapshot.json");
        assert!(validate(&inside).is_ok());
        for outside in [
            "snapshot.json",
            "database/snapshot.json",
            "data",
            "other/data/s.json",
        ] {
            let mut m = good();
            m["snapshot"] = json!(outside);
            assert_eq!(pointer_of(&m), "/snapshot", "{outside}");
        }
        // The slash form of the folder names the same folder.
        let mut slashed = good();
        slashed["dataFolder"] = json!("data");
        assert!(validate(&slashed).is_ok());
        // No data folder: the snapshot may be anywhere inside the app folder, as before.
        let mut none = good();
        none.as_object_mut().unwrap().remove("dataFolder");
        none["snapshot"] = json!("snapshot.json");
        assert!(validate(&none).is_ok());
    }

    #[test]
    fn the_timeout_defaults_to_ten_seconds() {
        let mut m = good();
        m["handler"].as_object_mut().unwrap().remove("timeoutSecs");
        assert_eq!(validate(&m).unwrap().timeout_secs, 10);
    }

    fn good_effect() -> Value {
        json!({
            "label": "Mark done",
            "tool": { "connection": "linear", "name": "save_issue" },
            "args": { "id": "{ticket}", "state": "Done" },
            "values": { "ticket": { "type": "string", "required": true } }
        })
    }

    fn with_effect(effect: Value) -> Value {
        let mut m = good();
        m["effects"] = json!({ "mark_done": effect });
        m
    }

    #[test]
    fn a_good_effects_map_is_accepted_and_lists_its_names() {
        let m = validate(&with_effect(good_effect())).unwrap();
        assert_eq!(m.effects, ["mark_done"]);
        assert_eq!(m.actions, ["add"]);
        let mut broker = good_effect();
        broker["tool"] = json!({ "broker": "gmail", "name": "send" });
        assert!(validate(&with_effect(broker)).is_ok());
        assert!(validate(&good()).unwrap().effects.is_empty());
    }

    #[test]
    fn each_effects_rule_names_its_json_pointer() {
        let case = |edit: &dyn Fn(&mut Value), want: &str| {
            let mut e = good_effect();
            edit(&mut e);
            assert_eq!(pointer_of(&with_effect(e)), want);
        };
        case(
            &|e| {
                e.as_object_mut().unwrap().remove("label");
            },
            "/effects/mark_done/label",
        );
        case(&|e| e["label"] = json!(" "), "/effects/mark_done/label");
        case(&|e| e["tool"] = json!("linear"), "/effects/mark_done/tool");
        case(
            &|e| e["tool"] = json!({ "connection": "l", "broker": "b", "name": "x" }),
            "/effects/mark_done/tool",
        );
        case(
            &|e| e["tool"] = json!({ "server": "l", "name": "x" }),
            "/effects/mark_done/tool",
        );
        case(
            &|e| e["tool"] = json!({ "connection": "l" }),
            "/effects/mark_done/tool/name",
        );
        case(
            &|e| e["tool"]["connection"] = json!(3),
            "/effects/mark_done/tool/connection",
        );
        case(
            &|e| e["values"]["ticket"]["type"] = json!("float"),
            "/effects/mark_done/values/ticket/type",
        );
        case(&|e| e["args"] = json!([]), "/effects/mark_done/args");
        // OA-R4: a slot that is not the whole string, or is not declared.
        case(
            &|e| e["args"]["id"] = json!("ticket-{ticket}"),
            "/effects/mark_done/args/id",
        );
        case(
            &|e| e["args"]["id"] = json!("{other}"),
            "/effects/mark_done/args/id",
        );
        case(
            &|e| e["args"]["nested"] = json!({ "list": ["a", "x{ticket}"] }),
            "/effects/mark_done/args/nested/list/1",
        );
        // OA-R2: a bad name; OA-R3: a name that is an action name.
        let mut m = good();
        m["effects"] = json!({ "Mark!": good_effect() });
        assert_eq!(pointer_of(&m), "/effects/Mark!");
        m["effects"] = json!({ "add": good_effect() });
        assert_eq!(pointer_of(&m), "/effects/add");
        m["effects"] = json!([]);
        assert_eq!(pointer_of(&m), "/effects");
    }

    fn with_list(list: Value) -> Value {
        let mut m = good();
        m["actions"]["add"]["input"]["rows"] = list;
        m
    }

    /// UA-R7.
    #[test]
    fn each_list_rule_names_its_json_pointer() {
        let fields = json!({ "item": { "type": "string", "required": true, "maxLength": 80 },
            "amount": { "type": "number", "min": 0, "max": 9 },
            "kind": { "type": "string", "enum": ["a", "b"] } });
        let list = |edit: &dyn Fn(&mut Value)| {
            let mut l = json!({ "type": "list", "fields": fields });
            edit(&mut l);
            with_list(l)
        };
        assert!(validate(&list(&|_| {})).is_ok());
        assert!(validate(&list(&|l| l["required"] = json!(true))).is_ok());
        for n in [1, 200] {
            assert!(validate(&list(&|l| l["maxItems"] = json!(n))).is_ok());
        }
        let at = "/actions/add/input/rows";
        for n in [
            json!(0),
            json!(201),
            json!(-1),
            json!(1.5),
            json!("5"),
            json!(null),
        ] {
            let m = list(&|l| l["maxItems"] = n.clone());
            assert_eq!(pointer_of(&m), format!("{at}/maxItems"), "{n}");
        }
        for f in [json!(null), json!({}), json!([]), json!("x")] {
            let m = list(&|l| l["fields"] = f.clone());
            assert_eq!(pointer_of(&m), format!("{at}/fields"), "{f}");
        }
        assert_eq!(
            pointer_of(&with_list(json!({ "type": "list" }))),
            format!("{at}/fields")
        );
        let wide = |n: usize| {
            let f: Map<String, Value> = (0..n)
                .map(|i| (format!("f{i}"), json!({ "type": "string" })))
                .collect();
            list(&|l| l["fields"] = Value::Object(f.clone()))
        };
        assert!(validate(&wide(32)).is_ok());
        assert_eq!(pointer_of(&wide(33)), format!("{at}/fields"));
        for (key, v) in [
            ("min", json!(1)),
            ("max", json!(1)),
            ("enum", json!(["a"])),
            ("maxLength", json!(5)),
        ] {
            let m = list(&|l| l[key] = v.clone());
            assert_eq!(pointer_of(&m), format!("{at}/{key}"));
        }
        assert_eq!(
            pointer_of(&list(&|l| l["required"] = json!("yes"))),
            format!("{at}/required")
        );
        // A list inside a list, and the plain rules inside a row.
        assert_eq!(
            pointer_of(&list(&|l| l["fields"]["sub"] =
                json!({ "type": "list", "fields": { "a": { "type": "string" } } }))),
            format!("{at}/fields/sub/type")
        );
        assert_eq!(
            pointer_of(&list(&|l| l["fields"]["item"]["min"] = json!(1))),
            format!("{at}/fields/item/min")
        );
        // Not in `effects`.
        let mut e = good_effect();
        e["values"]["rows"] = json!({ "type": "list", "fields": fields });
        assert_eq!(
            pointer_of(&with_effect(e)),
            "/effects/mark_done/values/rows/type"
        );
    }

    /// UA-R6: an app published before the marks existed is still a valid manifest, and only
    /// `askFirst` false is free.
    #[test]
    fn a_mark_is_read_as_free_or_ask_and_never_breaks_the_manifest() {
        for (mark, asks) in [
            (Some(json!(false)), false),
            (Some(json!(true)), true),
            (Some(json!(null)), true),
            (Some(json!("false")), true),
            (Some(json!(0)), true),
            (None, true),
        ] {
            let mut m = good();
            m["actions"]["add"]["description"] = json!("two\nlines");
            if let Some(mark) = &mark {
                m["actions"]["add"]["askFirst"] = mark.clone();
            }
            let parsed = validate(&m).unwrap();
            assert_eq!(parsed.asks_first("add"), asks, "{mark:?}");
        }
        assert!(validate(&good()).unwrap().asks_first("no_such_action"));
    }

    fn publish(actions: Value, asking: &[&str]) -> Result<(), (String, String)> {
        let mut m = good();
        m["actions"] = actions;
        let asking: Vec<String> = asking.iter().map(|a| a.to_string()).collect();
        check_publish_rules(&validate(&m).unwrap(), &asking)
            .map_err(|ManifestError::Invalid { pointer, message }| (pointer, message))
    }

    /// UA-R1.
    #[test]
    fn every_unmarked_action_is_named_in_one_message() {
        let actions = json!({
            "add": {}, "clear": { "askFirst": "no" }, "wipe": { "askFirst": null },
            "count": { "askFirst": false }, "zap": { "askFirst": true }
        });
        let (pointer, message) = publish(actions, &["wipe"]).unwrap_err();
        assert_eq!(pointer, "/actions/add/askFirst");
        assert_eq!(
            message,
            "set askFirst to true or false on: add, clear, wipe. True means an agent must ask the person before it presses. It must be true on: wipe, because the page asks the person there (confirm, or tone danger)"
        );
        let marked = json!({ "add": { "askFirst": false }, "zap": { "askFirst": true } });
        assert_eq!(publish(marked, &["zap"]), Ok(()));
    }

    /// UA-R2.
    #[test]
    fn a_free_action_the_page_asks_about_is_refused() {
        let free = json!({ "a": { "askFirst": false }, "b": { "askFirst": false },
            "c": { "askFirst": false } });
        let (pointer, message) = publish(free, &["c", "b"]).unwrap_err();
        assert_eq!(pointer, "/actions/b/askFirst");
        assert!(
            message.starts_with("set askFirst to true on: b, c,"),
            "{message}"
        );
        assert!(
            !message.contains("remove") && !message.contains('\n'),
            "{message}"
        );
    }

    /// UA-R3.
    #[test]
    fn a_description_is_one_line_of_1_to_200_characters() {
        let with = |d: Value| {
            publish(
                json!({ "add": { "askFirst": false, "description": d } }),
                &[],
            )
        };
        for ok in [
            json!(null),
            json!("x"),
            json!("é".repeat(200)),
            json!(format!(" {} ", "x".repeat(200))),
        ] {
            assert_eq!(with(ok.clone()), Ok(()), "{ok}");
        }
        for bad in [
            json!(""),
            json!("  "),
            json!("x".repeat(201)),
            json!("a\nb"),
            json!("a\r"),
            json!(3),
            json!(["x"]),
            json!({}),
        ] {
            let (pointer, message) = with(bad.clone()).unwrap_err();
            assert_eq!(pointer, "/actions/add/description", "{bad}");
            assert!(message.contains("description of add"), "{message}");
        }
    }

    /// UA-R4.
    #[test]
    fn all_setting_faults_come_in_one_answer_one_per_line() {
        let actions = json!({
            "a": { "askFirst": false, "description": 3 }, "b": {}, "c": { "askFirst": true, "description": "" }
        });
        let (pointer, message) = publish(actions, &["a"]).unwrap_err();
        assert_eq!(pointer, "/actions/b/askFirst");
        let lines: Vec<&str> = message.lines().collect();
        assert_eq!(lines.len(), 4, "{message}");
        assert!(lines[0].starts_with("set askFirst to true or false on: b."));
        assert!(lines[1].starts_with("set askFirst to true on: a,"));
        assert!(lines[2].contains("description of a ") && lines[3].contains("description of c "));
    }

    /// UA-R5.
    #[test]
    fn a_free_action_with_a_risky_word_in_its_name_is_warned_about() {
        let mut m = good();
        m["actions"] = json!({
            "delete_row": { "askFirst": false }, "row_remove": { "askFirst": false },
            "send": { "askFirst": false }, "approve_it": { "askFirst": false }, "pay": { "askFirst": false },
            // Not whole words, or asks first.
            "payment": { "askFirst": false }, "resend": { "askFirst": false },
            "undelete": { "askFirst": false }, "add": { "askFirst": false },
            "delete_all": { "askFirst": true }
        });
        let got = risky_name_warnings(&validate(&m).unwrap());
        let mut paths: Vec<&str> = got.iter().map(|(p, _)| p.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            [
                "/actions/approve_it/askFirst",
                "/actions/delete_row/askFirst",
                "/actions/pay/askFirst",
                "/actions/row_remove/askFirst",
                "/actions/send/askFirst"
            ]
        );
        for (path, message) in &got {
            let name = path.split('/').nth(2).unwrap();
            assert!(
                message.contains(name) && message.contains("set it to true"),
                "{message}"
            );
        }
    }
}

#[cfg(test)]
mod approvers_only_tests {
    use super::*;
    use serde_json::json;

    /// TA-R170: a value that is there and isn't `false` counts as yes, and a publish takes only
    /// a boolean.
    #[test]
    fn approvers_only_is_read_and_checked() {
        for (value, only) in [
            (json!(true), true),
            (json!(false), false),
            (json!("no"), true),
            (json!(null), true),
        ] {
            let manifest = validate(
                &json!({
                    "v": 1, "format": "blocks/1", "page": "app.blocks",
                    "handler": { "command": ["x"] }, "schema": { "type": "object" },
                    "actions": { "a": { "askFirst": true, "approversOnly": value } },
                }),
                crate::app_manifest::DEFAULT_CALL_MAX_SECS,
            )
            .expect("an app of before still runs");
            assert_eq!(manifest.approvers_only("a"), only, "{value}");
            assert!(!manifest.approvers_only("other"));
            let publish = check_publish_rules(&manifest, &[]);
            assert_eq!(publish.is_ok(), value.is_boolean(), "{value}");
        }
    }
}
