//! The rules and words of an app made of files that both ends need (full-apps FA-R30, FA-R44):
//! which page is one, the command that starts its core, and what a saved press says when its
//! screen could not be updated. Also what a publish makes of its files: the `page.json` that is
//! pinned with them (FA-R37) and the faults of the screen (FA-R34). vamd and the test in the
//! agent's machine read the files, ask the core and word the faults with these (FA-R91).

use std::collections::{BTreeMap, HashSet};

use serde_json::{json, Map, Value};

use crate::app_ask::{Column, TableNotes};
#[cfg(feature = "blocks")]
use crate::app_core::TRIED_NAMES_ONLY;
use crate::app_core::{
    code, CoreAnswer, CorePart, Fault, PageOf, Place, LATE, MAX_ANSWER_BYTES, MAX_FAULTS,
    MAX_WRONG_CHARS, TOO_MUCH,
};
use crate::app_files::design::PRINT_CSS;
use crate::app_files::{self, Action, App, Files, Mark, Question, Screen, ValueDef, ValueKind};
use crate::app_manifest::{
    self, is_risky_name, AppManifest, DEFAULT_TIMEOUT_SECS, FORMAT, MAX_MANIFEST_BYTES,
};
use crate::app_output::{clip_chars, read_core, MAX_APP_MESSAGE_CHARS};
#[cfg(feature = "blocks")]
use crate::app_place::At;
#[cfg(feature = "blocks")]
use crate::blocks::fill::NOT_THERE;
#[cfg(feature = "blocks")]
use crate::blocks::{
    check_asking, check_screen, design, draw_app_issues, with_here, CheckOptions, Checked, Code,
    Issue, Kind, Severity, Theme,
};
use crate::v1::RunAppHandlerResponse;
#[cfg(feature = "blocks")]
use vam_page::{CleanPage, FileSource, ReadError};

#[cfg(feature = "blocks")]
const SCREEN: &str = "app.blocks";

/// The `handler.command` of such an app. No file on the path has this name, so an old runtime
/// can't start it by chance (FA-R33).
pub const COMMAND: &str = "vam:app";

/// What a publish, a press and a test say on a machine that can't start the core (FA-R33).
pub const CANT_RUN: &str = "this node can't run apps made of files yet. The node needs \
     the new image. Your files are fine.";
/// What a publish and a test say when the core gave no answer to the check (FA-R32).
pub const NOT_CHECKED: &str =
    "page_not_saved: the app could not be checked; publish again in a few seconds";
/// What is said of an app whose `page.json` would be over what its readers take.
pub const TOO_BIG: &str =
    "page_refused: the app has too many questions, columns and buttons. Use fewer.";
/// The fix of a fault for a file that is not in the saved step (FA-R31).
const WRITE_IT: &str = "Write it, then publish in a later step.";

/// The files of an app made of files, and what they say.
#[derive(Debug, Clone)]
pub struct ReadApp {
    pub files: Files,
    /// Or the reader's faults: a publish tells those of the published change files first.
    pub app: Result<App, Vec<Fault>>,
}

/// Reads the files of an app, by name inside its folder, as the shared reader judges them. The
/// error is one fault for each file that is not text, the first [`MAX_FAULTS`] by name. The caller asks
/// [`app_files::too_large`] before it reads a file.
///
/// Publish and `try_app` both read through this.
pub fn read_app(raw: BTreeMap<String, Vec<u8>>) -> Result<ReadApp, Vec<Fault>> {
    let mut files = Files::new();
    let mut not_text = Vec::new();
    for (name, bytes) in raw {
        match String::from_utf8(bytes) {
            Ok(text) => {
                files.insert(name, text);
            }
            Err(_) if not_text.len() < MAX_FAULTS => not_text.push(Fault {
                file: clip_chars(&name, MAX_WRONG_CHARS),
                line: None,
                place: None,
                wrong: "the file is not UTF-8 text".to_string(),
                fix: "Save it as plain text.".to_string(),
            }),
            Err(_) => {}
        }
    }
    if !not_text.is_empty() {
        return Err(not_text);
    }
    let app = app_files::read(&files).map_err(|mut faults| {
        for fault in faults.iter_mut().filter(|f| f.wrong == app_files::MISSING) {
            fault.fix = WRITE_IT.to_string();
        }
        faults
    });
    Ok(ReadApp { files, app })
}

/// `page_refused:` with each of `faults` on its own line.
pub fn refused(faults: &[impl ToString]) -> String {
    let lines: Vec<String> = faults.iter().map(ToString::to_string).collect();
    format!("page_refused: {}", lines.join("\n"))
}

/// An answer of the core. `answer.core` is moved into `core`, cut to its limits.
#[derive(Debug, Clone)]
pub struct Answered {
    pub answer: CoreAnswer,
    pub core: CorePart,
}

/// Why a run of the core gave no answer that can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadAnswer {
    /// It did not end in time.
    Late,
    /// It failed, with this exit code.
    Exited(i32),
    Unusable(&'static str),
}

/// What the machine says the core printed. The machine is not trusted, so it is bounded.
pub fn answered(response: &RunAppHandlerResponse) -> Result<Answered, BadAnswer> {
    if response.timed_out {
        return Err(BadAnswer::Late);
    }
    if response.exit_code != 0 {
        return Err(BadAnswer::Exited(response.exit_code));
    }
    if response.stdout_truncated || response.stdout.len() > MAX_ANSWER_BYTES {
        return Err(BadAnswer::Unusable("the answer is over 256 KB"));
    }
    let mut answer: CoreAnswer = serde_json::from_slice(&response.stdout)
        .map_err(|_| BadAnswer::Unusable("the answer can't be read"))?;
    answer.core = None;
    if let Some(error) = &mut answer.error {
        error.message = clip_chars(&error.message, MAX_APP_MESSAGE_CHARS);
    }
    Ok(Answered {
        answer,
        core: read_core(response).unwrap_or_default(),
    })
}

/// What the answer of a check says about an app.
#[derive(Debug, PartialEq, Eq)]
pub enum CheckFound {
    /// The columns of each question.
    Columns(BTreeMap<String, Vec<Column>>),
    /// What is wrong with the files, one line each.
    Wrong(Vec<String>),
}

/// What the answer of a check says about `app`, or `None` when it says nothing that can be
/// used: then nothing is known of the files.
pub fn judge_check(app: &App, answered: &Answered) -> Option<CheckFound> {
    let faults = &answered.core.faults;
    if !faults.is_empty() {
        let lines = faults.iter().map(ToString::to_string).collect();
        return Some(CheckFound::Wrong(lines));
    }
    if answered.answer.ok {
        return trusted_columns(app, &answered.core).map(CheckFound::Columns);
    }
    let error = answered.answer.error.as_ref()?;
    // A check opens no file, so this says nothing about the app.
    if error.code == code::BUSY {
        return None;
    }
    Some(CheckFound::Wrong(vec![error.message.clone()]))
}

/// The columns of the answer, if they can be true: of all questions of the files, as the core
/// gives them, and of no other, with names that a page can use, and at most 256 KB (FA-R32).
fn trusted_columns(app: &App, core: &CorePart) -> Option<BTreeMap<String, Vec<Column>>> {
    let good_name = |name: &str| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    if app
        .questions
        .iter()
        .any(|q| !core.columns.contains_key(&q.name))
    {
        return None;
    }
    for (question, columns) in &core.columns {
        if !app.questions.iter().any(|q| q.name == *question) {
            return None;
        }
        let mut seen = HashSet::new();
        if !columns
            .iter()
            .all(|c| good_name(&c.name) && seen.insert(c.name.as_str()))
        {
            return None;
        }
    }
    let bytes = serde_json::to_vec(&core.columns).ok()?.len();
    (bytes <= MAX_ANSWER_BYTES).then(|| core.columns.clone())
}

/// Most bytes and levels of the shape of one reading logic.
const MAX_SHAPE_BYTES: usize = 8 * 1024;
const MAX_SHAPE_DEPTH: usize = 8;

/// The shapes of the reading logic in the answer of a check (FA-R294). The machine is not
/// trusted: a shape of no reading logic of the files, or one that is no plain schema or too
/// large, is left out, and the page may then name any field of it.
pub fn trusted_shapes(app: &App, answered: &Answered) -> BTreeMap<String, Value> {
    answered
        .core
        .shapes
        .iter()
        .filter(|(name, _)| app.readings.iter().any(|r| r.name == **name))
        .filter(|(_, shape)| is_shape(shape, 0))
        .filter(|(_, shape)| shape.to_string().len() <= MAX_SHAPE_BYTES)
        .map(|(name, shape)| (name.clone(), shape.clone()))
        .collect()
}

fn is_shape(shape: &Value, depth: usize) -> bool {
    let Some(shape) = shape.as_object() else {
        return false;
    };
    let plain = |name: &str| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    depth <= MAX_SHAPE_DEPTH
        && shape.iter().all(|(key, value)| match key.as_str() {
            "type" => matches!(
                value.as_str(),
                Some("object" | "array" | "string" | "integer" | "number" | "boolean")
            ),
            "x-open" => value.is_boolean(),
            "items" => is_shape(value, depth + 1),
            "properties" => value.as_object().is_some_and(|fields| {
                fields
                    .iter()
                    .all(|(name, field)| plain(name) && is_shape(field, depth + 1))
            }),
            _ => false,
        })
}

/// Puts the shapes into the schema of a `page.json`, in place of the open one of each.
pub fn shaped(page_json: &mut Value, shapes: &BTreeMap<String, Value>) {
    for (name, shape) in shapes {
        page_json["schema"]["properties"][name] = shape.clone();
    }
}

/// The words of what is saved and whose screen can't be given (FA-R44).
pub fn saved_unseen(core: &CorePart) -> String {
    unseen(core).map_or_else(
        || "Saved, but the screen could not be updated".to_string(),
        |(question, why)| saved_but(&question, why),
    )
}

/// Why no `page.json` was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotMade {
    /// It would be over what its readers take: [`TOO_BIG`].
    TooBig,
    /// It breaks a rule of `page.json`, which the reader of the files keeps: VAM's own fault.
    Broken(String),
}

/// [`page_json`] as it is pinned: its bytes, measured and checked by the rules of `page.json`.
pub fn made_page_json(
    app: &App,
    columns: &BTreeMap<String, Vec<Column>>,
    shapes: &BTreeMap<String, Value>,
    max_secs: u64,
) -> Result<(AppManifest, Vec<u8>), NotMade> {
    let mut made = page_json(app, columns, max_secs);
    shaped(&mut made, shapes);
    let bytes = serde_json::to_vec(&made).map_err(|e| NotMade::Broken(e.to_string()))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(NotMade::TooBig);
    }
    let manifest =
        app_manifest::validate(&made, max_secs).map_err(|e| NotMade::Broken(e.text()))?;
    Ok((manifest, bytes))
}

/// The key of the page's data that names the questions with more rows than it holds (FA-R48).
/// A question starts with a letter, so no question has this name.
pub const MORE: &str = "_more";
/// The key of the pages of the questions with `:page` in a page's data (FA-R251).
pub const PAGES: &str = "_pages";

/// The name of the app whose page is at `page_path`: `Some("todo")` for `apps/todo/app.blocks`,
/// and nothing for any other path (FA-R30).
pub fn app_name(page_path: &str) -> Option<&str> {
    let name = page_path
        .strip_prefix("apps/")?
        .strip_suffix("/app.blocks")?;
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_';
    ((1..=64).contains(&name.len()) && name.bytes().all(plain)).then_some(name)
}

/// Whether the page at `page_path` is an app made of files. Every reader asks this and nothing
/// compares the text of a path itself.
pub fn is_small_app(page_path: &str) -> bool {
    app_name(page_path).is_some()
}

/// Where the workspace is mounted in an agent's machine.
const WORKSPACE_ROOT: &str = "/mnt/drive9/workspace";

/// The app folder a `path` of `try_app` names, as its parts, and whether it is an app made of
/// files: `apps/<name>/app.blocks` is one, and a `page.json` is an app with its own logic. `None`
/// for any other path. The test in the agent's machine and the permission check both read the
/// path here (FA-R125, FA-R126); it takes what [`crate::validation::entry_path`] takes, and the
/// workspace's own mount.
pub fn tested_app(path: &str) -> Option<(Vec<String>, bool)> {
    let relative = crate::validation::entry_path(path);
    let relative = relative
        .strip_prefix(WORKSPACE_ROOT)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(relative);
    if relative.starts_with('/') || relative.contains('\0') {
        return None;
    }
    let mut names: Vec<String> = relative
        .split('/')
        .filter(|name| !matches!(*name, "" | "."))
        .map(str::to_string)
        .collect();
    let small = is_small_app(&names.join("/"));
    let file = names.pop();
    if (!small && file.as_deref() != Some(app_manifest::MANIFEST_FILE))
        || names.is_empty()
        || names[0] == ".vam"
        || names.iter().any(|name| name == "..")
    {
        return None;
    }
    Some((names, small))
}

/// The data of a page as it is kept and drawn: `state` by question, and `_more` with the names of
/// the questions that have more rows, when there are any (FA-R48).
pub fn page_data(
    mut state: Map<String, Value>,
    more: &[String],
    pages: &BTreeMap<String, PageOf>,
) -> Value {
    if !more.is_empty() {
        state.insert(MORE.to_string(), json!(more));
    }
    if !pages.is_empty() {
        state.insert(PAGES.to_string(), json!(pages));
    }
    Value::Object(state)
}

/// Why a saved press has no data (FA-R44).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unseen {
    Failed,
    TookTooLong,
    TooMuchData,
}

/// The question that a saved press without data names, and why it has none. `None` when the
/// answer names no question.
pub fn unseen(core: &CorePart) -> Option<(String, Unseen)> {
    core.faults.iter().find_map(|fault| {
        let Some(Place::Question(name)) = &fault.place else {
            return None;
        };
        let why = match fault.wrong.as_str() {
            LATE => Unseen::TookTooLong,
            TOO_MUCH => Unseen::TooMuchData,
            _ => Unseen::Failed,
        };
        Some((name.clone(), why))
    })
}

/// The message of a press that is saved but can't show its screen. It begins with "Saved", so
/// that nobody presses twice.
pub fn saved_but(question: &str, why: Unseen) -> String {
    let why = match why {
        Unseen::Failed => "failed",
        Unseen::TookTooLong => "took too long",
        Unseen::TooMuchData => "gives too much data",
    };
    format!("Saved, but the screen could not be updated: {question} {why}")
}

/// The `page.json` that VAM pins with the files of an app (FA-R37). `columns` are those of each
/// question, as the core's check gave them. `timeout_secs` is the longest time that the node
/// allows; a press gets 10 seconds, or less if the node allows less.
pub fn page_json(app: &App, columns: &BTreeMap<String, Vec<Column>>, timeout_secs: u64) -> Value {
    let actions: Map<String, Value> = app
        .actions
        .iter()
        .map(|action| (action.name.clone(), action_entry(action)))
        .collect();
    let mut questions: Map<String, Value> = app
        .questions
        .iter()
        .map(|q| (q.name.clone(), answer_shape(q, columns.get(&q.name))))
        .collect();
    // Without sample rows nothing is known of reading logic; see `shaped`.
    for reading in &app.readings {
        questions.insert(reading.name.clone(), json!({}));
    }
    let mut database = json!({ "file": "data/app.db" });
    if !app.notes.is_empty() {
        database["tables"] = table_notes(&app.notes);
    }
    let mut made = json!({
        "v": 1,
        "format": FORMAT,
        "page": "app.blocks",
        "dataFolder": "data",
        "snapshot": "data/screen.json",
        "handler": {
            "command": [COMMAND],
            "timeoutSecs": timeout_secs.min(DEFAULT_TIMEOUT_SECS),
        },
        "actions": actions,
        "schema": { "type": "object", "properties": questions },
        "database": database,
    });
    // The print style of a design is pinned like any app's, and drawn as checked (FA-R345).
    if app.design.as_ref().is_some_and(|d| d.print.is_some()) {
        made["printCss"] = json!(PRINT_CSS);
    }
    if let Some(colour) = &app.colour {
        made["accent"] = json!(colour);
    }
    // As an older app writes them, so a press asks the owner the same way (FA-R390, FA-R391).
    if !app.tools.is_empty() {
        made["effects"] = Value::Object(app.tools.clone());
    }
    // An app without screens has neither (FA-R254).
    if !app.screens.is_empty() {
        let screens: Map<String, Value> = app
            .screens
            .iter()
            .map(|screen| (screen.name.clone(), screen_entry(screen)))
            .collect();
        made["screens"] = Value::Object(screens);
        if let Some(first) = &app.first {
            made["first"] = json!(first);
        }
    }
    made
}

fn screen_entry(screen: &Screen) -> Value {
    json!({
        "title": screen.title,
        "values": input_fields(&screen.values),
        "menu": screen.in_menu,
    })
}

fn input_fields(values: &[ValueDef]) -> Map<String, Value> {
    values
        .iter()
        .map(|value| (value.name.clone(), page_field(value)))
        .collect()
}

fn action_entry(action: &Action) -> Value {
    let input = input_fields(&action.values);
    // An approvers-only button is also `askFirst`, so that a reader of before at least asks.
    let mut entry = json!({ "askFirst": action.mark != Mark::Free, "input": input });
    if action.mark == Mark::Approvers {
        entry["approversOnly"] = json!(true);
    }
    if let Some(description) = &action.description {
        entry["description"] = json!(description);
    }
    entry
}

/// One value of an action as `page.json` holds it.
fn page_field(value: &ValueDef) -> Value {
    let kind = match value.kind {
        ValueKind::Text => "string",
        kind => kind.input_type(),
    };
    let mut field = json!({ "type": kind });
    match &value.default {
        None => field["required"] = json!(true),
        Some(default) => field["default"] = default.clone(),
    }
    value.add_rows(&mut field, page_field);
    field
}

/// The schema of a question's data: a list of rows, or one row or null. Without known columns
/// the row is left open, so that the page check refuses no name in it.
fn answer_shape(question: &Question, columns: Option<&Vec<Column>>) -> Value {
    let mut row = json!({ "type": "object" });
    if let Some(columns) = columns.filter(|c| !c.is_empty()) {
        row["properties"] = columns
            .iter()
            .map(|column| (column.name.clone(), column_shape(&column.kind)))
            .collect::<Map<_, _>>()
            .into();
    }
    if question.many {
        json!({ "type": "array", "items": row })
    } else {
        row["type"] = json!(["object", "null"]);
        row
    }
}

/// The JSON type of a column that SQLite gives the declared type `declared`, and none for a type
/// that says nothing about the value.
fn column_shape(declared: &str) -> Value {
    let declared = declared.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| declared.contains(word));
    let kind = if has(&["bool"]) {
        "boolean"
    } else if has(&["int"]) {
        "integer"
    } else if has(&["char", "clob", "text", "date", "time"]) {
        "string"
    } else if has(&["real", "floa", "doub", "num", "dec"]) {
        "number"
    } else {
        return json!({});
    };
    json!({ "type": kind })
}

/// The notes as `database.tables` holds them: a table without a note has no `note`.
fn table_notes(notes: &TableNotes) -> Value {
    let tables: Map<String, Value> = notes
        .iter()
        .map(|(name, table)| {
            let mut entry = json!({ "columns": table.columns });
            if let Some(note) = &table.note {
                entry["note"] = json!(note);
            }
            (name.clone(), entry)
        })
        .collect();
    Value::Object(tables)
}

/// Checks `app.blocks` against the `page.json` of [`page_json`] (FA-R34): the program with its
/// warnings, or at most 20 faults of it and of the marks in `actions.sql`, by file and line.
#[cfg(feature = "blocks")]
pub fn page_faults(files: &Files, app: &App, page_json: &Value) -> Result<Checked, Vec<Fault>> {
    page_faults_tried(files, app, page_json, &[])
}

/// [`page_faults`], and each screen with HTML parts drawn with each of `tried`, the data of the
/// check: a hole that names what is not there, or a part over a limit, is a fault
/// (full-apps FA-R321, FA-R322).
#[cfg(feature = "blocks")]
pub fn page_faults_tried(
    files: &Files,
    app: &App,
    page_json: &Value,
    tried: &[Map<String, Value>],
) -> Result<Checked, Vec<Fault>> {
    let program = files.get(SCREEN).map(String::as_str).unwrap_or_default();
    let opts = CheckOptions {
        kind: Kind::App,
        files: Some(&NoFiles),
        app: Some(app),
        stored: false,
    };
    let mut styled = Styled::of(files, app);
    if !app.screens.is_empty() {
        return screens::page_faults(files, app, page_json, &opts, tried, styled);
    }
    let schema = page_json.get("schema").cloned();
    let (checked, asking) = check_asking(program, Some(page_json), schema, &opts);

    let mut faults = mark_faults(app, &asking);
    match checked {
        Ok(mut checked) if faults.is_empty() => {
            checked.design = styled.design.clone();
            faults = tried_faults(&checked, tried, None);
            faults.append(&mut styled.faults);
            if faults.is_empty() {
                checked.warnings.splice(0..0, styled.warnings);
                return Ok(checked);
            }
        }
        Ok(_) => {}
        Err(failed) => faults.extend(
            failed
                .issues
                .into_iter()
                .filter(|issue| issue.severity == Severity::Error)
                .map(screen_fault),
        ),
    }
    faults.append(&mut styled.faults);
    faults.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    faults.truncate(MAX_FAULTS);
    Err(faults)
}

/// What the one check of an app's design gave, for every screen of the app.
#[cfg(feature = "blocks")]
struct Styled {
    design: Option<vam_page::Design>,
    faults: Vec<Fault>,
    warnings: Vec<Issue>,
}

#[cfg(feature = "blocks")]
impl Styled {
    fn of(files: &Files, app: &App) -> Styled {
        let fixed = |mut fault: Fault| {
            fault.fix = sentence(fault.fix);
            fault
        };
        let mut styled = Styled {
            design: None,
            faults: Vec::new(),
            warnings: Vec::new(),
        };
        match design::check(files, app) {
            Ok(None) => {}
            Ok(Some(checked)) => {
                styled.design = Some(checked.design);
                styled.warnings = checked
                    .warnings
                    .into_iter()
                    .map(|w| {
                        let line = w.line.unwrap_or(0);
                        let mut issue = Issue::new(
                            Severity::Warning,
                            Code::Unchecked,
                            "/",
                            line,
                            0,
                            w.wrong,
                            w.fix,
                        );
                        issue.file = Some(w.file);
                        issue
                    })
                    .collect();
            }
            Err(faults) => styled.faults = faults.into_iter().map(fixed).collect(),
        }
        styled
    }
}

/// The faults of drawing `checked` with each of `tried`, at the place `at` of an app with
/// screens. Only HTML parts can fail so.
#[cfg(feature = "blocks")]
fn tried_faults(checked: &Checked, tried: &[Map<String, Value>], at: Option<&At>) -> Vec<Fault> {
    let mut faults: Vec<Fault> = Vec::new();
    if checked.parts.is_empty() {
        return faults;
    }
    for data in tried {
        // Rows that stand in for none have made-up values, so only their names count (FA-R322).
        let names_only = data.contains_key(TRIED_NAMES_ONLY);
        let data = Value::Object(data.clone());
        let data = at.map_or_else(|| data.clone(), |at| with_here(&data, at));
        for fault in drawn(checked, &data).err().into_iter().flatten() {
            if names_only && !fault.wrong.starts_with(NOT_THERE) {
                continue;
            }
            if faults.len() < MAX_FAULTS && !faults.contains(&fault) {
                faults.push(fault);
            }
        }
    }
    faults
}

/// The actions marked `:free` that the page asks about.
#[cfg(feature = "blocks")]
fn mark_faults(app: &App, asking: &[String]) -> Vec<Fault> {
    app.actions
        .iter()
        .filter(|a| a.mark == Mark::Free && asking.contains(&a.name))
        .map(|a| Fault {
            file: a.file.clone(),
            line: Some(a.line),
            place: Some(Place::Action(a.name.clone())),
            wrong: "marked :free, but the page asks the person there (confirm, or tone danger)"
                .into(),
            fix: "Write :ask, or take the confirm and the tone off.".into(),
        })
        .collect()
}

/// An issue of the page check or of the drawing, as a fault of its file.
#[cfg(feature = "blocks")]
fn screen_fault(issue: Issue) -> Fault {
    Fault {
        file: issue.file.unwrap_or_else(|| SCREEN.into()),
        line: (issue.line > 0).then_some(issue.line),
        place: None,
        wrong: issue.message,
        fix: sentence(issue.fix),
    }
}

/// The screens that lead to each screen of an app (full-apps FA-R393).
#[cfg(feature = "blocks")]
pub fn screen_links(
    files: &Files,
    app: &App,
) -> std::collections::BTreeMap<String, std::collections::BTreeSet<String>> {
    screens::links(files, app)
}

/// Draws a page that [`page_faults`] passed with `data`: the page, or at most 20 faults of the
/// drawing, in the same words. An app made of files has no image files.
#[cfg(feature = "blocks")]
pub fn drawn(checked: &Checked, data: &Value) -> Result<CleanPage, Vec<Fault>> {
    draw_app_issues(checked, data, &Theme::default(), &NoFiles).map_err(|issues| {
        let issues = checked.origins.resolve_all(issues);
        issues
            .into_iter()
            .take(MAX_FAULTS)
            .map(screen_fault)
            .collect()
    })
}

/// [`drawn`] of the screen that `data.here` names (FA-R394). `checked` of an app with screens is
/// the program of its first screen, so each other screen is checked for its own.
#[cfg(feature = "blocks")]
pub fn drawn_here(
    files: &Files,
    app: &App,
    page_json: &Value,
    checked: &Checked,
    data: &Value,
) -> Result<CleanPage, Vec<Fault>> {
    let name = data.pointer("/here/screen").and_then(Value::as_str);
    let first = app.first.as_deref();
    let first = first.or(app.screens.first().map(|s| s.name.as_str()));
    let other = app.screens.iter().find(|s| Some(s.name.as_str()) == name);
    let Some(screen) = other.filter(|s| Some(s.name.as_str()) != first) else {
        return drawn(checked, data);
    };
    let text = |file: &str| files.get(file).map(String::as_str).unwrap_or_default();
    let opts = CheckOptions {
        kind: Kind::App,
        files: Some(&NoFiles),
        app: Some(app),
        // A draw of a page that passed the check, as a draw of a published one.
        stored: true,
    };
    let (own, _) = check_screen(
        text(SCREEN),
        text(&screen.file),
        &screen.name,
        page_json,
        &opts,
    );
    match own {
        Ok(own) => drawn(&own, data),
        Err(failed) => {
            let errors = failed.issues.into_iter();
            Err(errors
                .filter(|i| i.severity == Severity::Error)
                .take(MAX_FAULTS)
                .map(screen_fault)
                .collect())
        }
    }
}

/// The warning of [`page_faults`] that a try shows too: the screens can't share one look
/// (full-apps FA-R267).
#[cfg(feature = "blocks")]
pub fn look_line(checked: &Checked) -> Option<String> {
    let mut all = checked.warnings.iter();
    all.find(|w| w.message.starts_with(crate::blocks::LOOK_WARNING))
        .map(warning_line)
}

/// A warning of [`page_faults`] as a publish shows it: `app.blocks, line 2: what. Fix.`
#[cfg(feature = "blocks")]
pub fn warning_line(warning: &Issue) -> String {
    screen_fault(warning.clone()).to_string()
}

/// `text` with a capital first letter, when it starts with a plain word: a fault puts it after a
/// full stop.
#[cfg(feature = "blocks")]
fn sentence(mut text: String) -> String {
    let word = text.split([' ', ':']).next().unwrap_or_default();
    if !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()) {
        text[..1].make_ascii_uppercase();
    }
    text
}

/// A warning for each action that is free to press and has a name like delete or send (UA-R5),
/// as [`crate::app_manifest::risky_name_warnings`] gives it for an app with `page.json`: the
/// file of the action, and the warning.
pub fn risky_name_warnings(app: &App) -> Vec<(&str, String)> {
    app.actions
        .iter()
        .filter(|a| a.mark == Mark::Free && is_risky_name(&a.name))
        .map(|a| {
            let text = format!(
                "{}, line {}: action {} is marked :free; mark it :ask if the press can't \
                 be undone or reaches other people",
                a.file, a.line, a.name
            );
            (a.file.as_str(), text)
        })
        .collect()
}

/// The image files of an app made of files: it has none.
#[cfg(feature = "blocks")]
struct NoFiles;

#[cfg(feature = "blocks")]
impl FileSource for NoFiles {
    fn read(&self, _path: &str, _max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        Err(ReadError::Missing)
    }
}

#[cfg(all(test, feature = "blocks"))]
mod ask_tests;
#[cfg(all(test, feature = "blocks"))]
mod own_tests;
#[cfg(all(test, feature = "blocks"))]
mod page_tests;
#[cfg(all(test, feature = "blocks"))]
mod part_tests;
#[cfg(feature = "blocks")]
mod screens;
/// The host-only run input with the names of the tools that are offered only for apps, as a
/// JSON list (FA-R131). The host writes it, the guest reads it, and it grants nothing.
pub const APP_TOOLS_ONLY_INPUT: &str = "app_tools_only";

#[cfg(test)]
mod shared_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn a_tested_path_names_an_app_folder_or_nothing() {
        let folder = |names: &[&str], small| {
            Some((
                names.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
                small,
            ))
        };
        for path in [
            "apps/todo/app.blocks",
            "./apps//todo/./app.blocks",
            "workspace/apps/todo/app.blocks",
            "/workspace/apps/todo/app.blocks",
            "/mnt/drive9/workspace/apps/todo/app.blocks",
            " apps/todo/app.blocks ",
        ] {
            assert_eq!(
                super::tested_app(path),
                folder(&["apps", "todo"], true),
                "{path}"
            );
        }
        assert_eq!(
            super::tested_app("apps/todo/page.json"),
            folder(&["apps", "todo"], false)
        );
        for path in [
            "apps/app.blocks",
            "apps/todo/x/app.blocks",
            "apps/todo/APP.blocks",
            "apps/todo/../x/page.json",
            "/apps/todo/app.blocks",
            "page.json",
            ".vam/page.json",
            "apps/todo/page.json\0",
        ] {
            assert!(
                super::tested_app(path).is_none_or(|(_, small)| !small),
                "{path}"
            );
        }
    }

    use serde_json::json;

    use super::*;

    #[test]
    fn only_apps_name_app_blocks_is_an_app_made_of_files() {
        let longest = "a".repeat(64);
        for name in ["todo", "a", "my-list_2", longest.as_str()] {
            let path = format!("apps/{name}/app.blocks");
            assert_eq!(app_name(&path), Some(name));
            assert!(is_small_app(&path));
        }
        let too_long = format!("apps/{}/app.blocks", "a".repeat(65));
        for path in [
            too_long.as_str(),
            "apps//app.blocks",
            "apps/Todo/app.blocks",
            "apps/to do/app.blocks",
            "apps/é/app.blocks",
            "apps/../app.blocks",
            "apps/a/b/app.blocks",
            "apps/todo/page.json",
            "apps/todo/page.blocks",
            "apps/todo/app.blocks/",
            "apps/todo/App.blocks",
            "./apps/todo/app.blocks",
            "/apps/todo/app.blocks",
            "x/apps/todo/app.blocks",
            "todo/app.blocks",
            "app.blocks",
        ] {
            assert!(!is_small_app(path), "{path}");
        }
    }

    #[test]
    fn page_data_names_the_questions_with_more_rows_only_when_there_are_any() {
        let state = json!({"todos": [{"id": 1}], "total": null});
        let Value::Object(map) = state.clone() else {
            unreachable!()
        };
        assert_eq!(page_data(map.clone(), &[], &Default::default()), state);
        assert_eq!(
            page_data(map, &["todos".into()], &Default::default()),
            json!({"todos": [{"id": 1}], "total": null, "_more": ["todos"]})
        );
    }

    fn core(place: Option<Place>, wrong: &str) -> CorePart {
        CorePart {
            faults: vec![Fault {
                file: "queries.sql".into(),
                line: Some(1),
                place,
                wrong: wrong.into(),
                fix: String::new(),
            }],
            ..CorePart::default()
        }
    }

    #[test]
    fn why_a_saved_press_has_no_data_is_read_from_the_fault() {
        let question = || Some(Place::Question("items".into()));
        for (wrong, why) in [
            (LATE, Unseen::TookTooLong),
            (TOO_MUCH, Unseen::TooMuchData),
            ("no such table: todo", Unseen::Failed),
            ("database is locked", Unseen::Failed),
            ("database disk image is malformed", Unseen::Failed),
        ] {
            assert_eq!(
                unseen(&core(question(), wrong)),
                Some(("items".into(), why)),
                "{wrong}"
            );
        }
        assert_eq!(unseen(&CorePart::default()), None);
        assert_eq!(unseen(&core(None, LATE)), None);
        assert_eq!(unseen(&core(Some(Place::Action("add".into())), LATE)), None);
    }

    #[test]
    fn each_message_of_a_saved_press_says_that_it_is_saved() {
        for (why, words) in [
            (Unseen::Failed, "failed"),
            (Unseen::TookTooLong, "took too long"),
            (Unseen::TooMuchData, "gives too much data"),
        ] {
            assert_eq!(
                saved_but("items", why),
                format!("Saved, but the screen could not be updated: items {words}")
            );
        }
    }
}
