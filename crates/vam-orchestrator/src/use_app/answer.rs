//! What the agent is told (UA-R20, UA-R22, UA-R23, UA-R34 to UA-R36). VAM's own words come first;
//! everything that an app wrote stands inside the fence of outside text and is scanned.

use serde_json::{json, Map, Value};
use vam_security::vendor_text::VendorTextKind;
use vam_spec::app_ask::Tables;

use super::{folder, not_pressed, refused, Published, MAX_LISTED, TOOL};
use crate::page_calls::{status, CallRow};
use crate::pages::PageRow;
use crate::whose_words::Cause;
use crate::workflow::SqliteWorkflowStore;

/// Who wrote the fenced text (UA-R36).
pub(crate) const SOURCE: &str = "vam:app";
/// Most data in an answer, as JSON (UA-R23).
pub(crate) const MAX_DATA_BYTES: usize = 16 * 1024;
/// Most of an app's `result` (UA-R34).
pub(crate) const MAX_RESULT_BYTES: usize = 4 * 1024;
/// Most of the button list, as JSON (UA-R22).
pub(crate) const MAX_BUTTONS_BYTES: usize = 24 * 1024;
/// Most of the screen list with its values, as JSON (FA-R396).
const MAX_SCREENS_BYTES: usize = 8 * 1024;
/// Room for a whole answer under the limit of one message.
pub(super) const MAX_ANSWER_BYTES: usize = 56 * 1024;
/// What a failed press says when it may have run (UA-R35).
pub(crate) const MAY_HAVE_SAVED: &str =
    "it may have saved something: read the app before you press again";

/// An answer: VAM's words, and the app's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    pub ours: String,
    /// Empty when the app has no part in it.
    pub app: String,
    pub failed: bool,
    /// The mark that the chat gets before this is answered (TA-R109).
    pub words: Option<Cause>,
}

impl From<String> for Answer {
    fn from(ours: String) -> Self {
        Answer::refusal(ours)
    }
}

impl Answer {
    pub(crate) fn of(ours: impl Into<String>, app: impl Into<String>) -> Self {
        Answer {
            ours: ours.into(),
            app: app.into(),
            failed: false,
            words: None,
        }
    }

    pub(crate) fn refusal(ours: String) -> Self {
        Answer {
            ours,
            app: String::new(),
            failed: true,
            words: None,
        }
    }

    /// The text for the model: the app's part is scanned and marked as data (UA-R36).
    pub(crate) fn text(&self, store: &SqliteWorkflowStore, session: &str, run_id: &str) -> String {
        if self.app.is_empty() {
            return self.ours.clone();
        }
        let kind = if self.failed {
            VendorTextKind::ToolError
        } else {
            VendorTextKind::ToolResult
        };
        let findings =
            crate::host_tools::scan_and_flag(store, session, run_id, SOURCE, TOOL, kind, &self.app);
        let fenced = crate::host_tools::fit_fenced(
            SOURCE,
            kind,
            &findings,
            &self.app,
            MAX_ANSWER_BYTES - self.ours.len(),
            "",
        );
        format!("{}\n{fenced}", self.ours)
    }
}

/// The first `max` bytes of `text`, cut between characters.
pub(crate) fn first_bytes(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `data` under the limit goes into the answer as it is. Over it, its first part follows as text,
/// with where the rest is (UA-R23).
struct Data {
    whole: Option<Value>,
    cut: String,
}

impl Data {
    fn new(data: Value, snapshot: Option<&str>) -> Self {
        let text = data.to_string();
        if text.len() <= MAX_DATA_BYTES {
            return Data {
                whole: Some(data),
                cut: String::new(),
            };
        }
        let rest = match snapshot {
            Some(file) => format!("the rest is in the file {file}"),
            None => "the app has no snapshot file that holds the rest for you to read".to_string(),
        };
        let kept = first_bytes(&text, MAX_DATA_BYTES);
        Data {
            whole: None,
            cut: format!(
                "\ndata, cut to the first {} of {} bytes; {rest}:\n{kept}",
                kept.len(),
                text.len()
            ),
        }
    }
}

/// Where the app's data lies in the workspace.
pub(crate) fn snapshot_file(page: &PageRow, snapshot: Option<&str>) -> Option<String> {
    Some(format!("{}/{}", folder(page), snapshot?))
}

pub(crate) fn list(apps: &[PageRow]) -> Answer {
    if apps.is_empty() {
        return Answer::of("This workspace has no apps.", "");
    }
    let named: Vec<Value> = apps
        .iter()
        .take(MAX_LISTED)
        .map(|a| json!({ "app": folder(a), "title": a.title }))
        .collect();
    let ours = if apps.len() > MAX_LISTED {
        format!(
            "This workspace has {} apps; these are the newest {MAX_LISTED}. Call use_app with `app` to read one.",
            apps.len()
        )
    } else {
        "The apps in this workspace, newest first. Call use_app with `app` to read one.".to_string()
    };
    Answer::of(ours, json!({ "apps": named }).to_string())
}

/// The buttons as the agent sees them. An unmarked one asks first (UA-R22).
fn buttons(app: &Published) -> Vec<Value> {
    let actions = app.manifest.value.get("actions");
    app.manifest
        .actions
        .iter()
        .map(|name| {
            let entry = actions.and_then(|a| a.get(name));
            let part = |key: &str| entry.and_then(|e| e.get(key)).filter(|v| !v.is_null());
            let mut button = Map::new();
            button.insert("button".into(), Value::from(name.as_str()));
            if let Some(does) = part("description") {
                button.insert("description".into(), does.clone());
            }
            button.insert(
                "values".into(),
                part("input").cloned().unwrap_or_else(|| json!({})),
            );
            button.insert(
                "asksFirst".into(),
                Value::Bool(app.manifest.asks_first(name)),
            );
            // Said only when it is so: an agent can't press it (team-apps TA-R173).
            if app.manifest.approvers_only(name) {
                button.insert("approversOnly".into(), Value::Bool(true));
            }
            Value::Object(button)
        })
        .collect()
}

/// `tables` is what the machine said about the app's database: its tables, or why there are none.
/// `None` when the app keeps no data folder. `there`: the place that `data` is of, when one was
/// asked for; else the data is the saved one, of the first screen.
pub(crate) fn read(
    app: &Published,
    data: Value,
    tables: Option<Result<Tables, &'static str>>,
    there: Option<Value>,
) -> Answer {
    let mut ours = "The app, its buttons and its data now. To press a button, call use_app with \
                    `app`, `button` and its `values`."
        .to_string();
    let mut body = Map::new();
    match &app.shared {
        Some(shared) => body.extend(shared.fields(&app.page)),
        None => {
            body.insert("app".into(), Value::from(folder(&app.page)));
            body.insert("title".into(), Value::from(app.page.title.as_str()));
        }
    }
    // The saved data file holds the first screen's data, so it has not the rest of a place's.
    // The files of a shared app's place are not the agent's, so no path of them is named.
    let snapshot = app
        .manifest
        .snapshot
        .as_deref()
        .filter(|_| there.is_none() && app.shared.is_none());
    if let Some(there) = there {
        ours.push_str(" `data` is what the screen under `at` shows.");
        body.insert("at".into(), there);
    }
    if let Some(screens) = screens(&app.manifest.value) {
        ours.push_str(
            " For the data of one screen under `screens`, call use_app with `app` and `at`: \
             {screen, values}.",
        );
        body.insert("screens".into(), screens);
    }
    let list = Value::Array(buttons(app));
    if list.to_string().len() <= MAX_BUTTONS_BYTES {
        body.insert("buttons".into(), list);
    } else if app.shared.is_some() {
        // Its files are not the agent's to read.
        ours.push_str(" The button list is too long, so only the names are here.");
        body.insert("buttons".into(), json!(app.manifest.actions));
    } else {
        ours.push_str(
            " The button list is too long, so only the names are here: read the file under \
             `buttonsIn` for their values.",
        );
        // An app made of files has its buttons and their values in `actions.sql` (FA-R49).
        let file = if vam_spec::small_app::is_small_app(&app.page.path) {
            ours.push_str(" Buttons written in JavaScript are in `logic/` beside it.");
            format!("{}/actions.sql", folder(&app.page))
        } else {
            app.page.path.clone()
        };
        body.insert("buttonsIn".into(), Value::from(file));
        body.insert("buttons".into(), json!(app.manifest.actions));
    }
    if !app.manifest.effects.is_empty() {
        ours.push_str(
            " The buttons under `toolButtons` call a connected tool: call that tool yourself.",
        );
        let effects = app.manifest.value.get("effects");
        let tools: Vec<Value> = app
            .manifest
            .effects
            .iter()
            .map(|name| {
                let tool = effects
                    .and_then(|e| e.get(name))
                    .and_then(|e| e.get("tool"));
                json!({ "button": name, "tool": tool })
            })
            .collect();
        body.insert("toolButtons".into(), Value::Array(tools));
    }
    let file = snapshot_file(&app.page, snapshot);
    let data = Data::new(data, file.as_deref());
    if let Some(whole) = data.whole {
        body.insert("data".into(), whole);
    }
    match tables {
        None => {}
        Some(Err(why)) => ours.push_str(&format!(" Its tables can't be listed: {why}.")),
        Some(Ok(tables)) => {
            ours.push_str(
                " Under `tables` is what its database holds: for a number or a list from it, call \
                 use_app with `app` and one SQL query as `query`.",
            );
            let taken = ours.len() + Value::Object(body.clone()).to_string().len() + data.cut.len();
            let tables = fit_tables(tables, MAX_ANSWER_BYTES.saturating_sub(taken + FENCE_ROOM));
            if tables.missing > 0 {
                ours.push_str(&format!(
                    " {} more tables are not listed; SELECT name, sql FROM sqlite_schema shows all.",
                    tables.missing
                ));
            }
            body.insert("tables".into(), json!(tables.tables));
        }
    }
    Answer::of(ours, format!("{}{}", Value::Object(body), data.cut))
}

/// Every screen with the values it takes, or the names alone when that is too long. `None`: an
/// app without screens.
fn screens(page_json: &Value) -> Option<Value> {
    let screens = page_json.get("screens")?.as_object()?;
    let all = screens
        .iter()
        .map(|(name, screen)| {
            let values = screen.get("values").cloned().unwrap_or_else(|| json!({}));
            json!({ "screen": name, "values": values })
        })
        .collect::<Vec<_>>();
    let all = Value::Array(all);
    if all.to_string().len() <= MAX_SCREENS_BYTES {
        return Some(all);
    }
    Some(json!(screens.keys().collect::<Vec<_>>()))
}

/// Room for the fence around the app's part and for the last words of VAM's.
const FENCE_ROOM: usize = 4 * 1024;

/// Leaves the last tables out until the list has at most `room` bytes (UA-R95).
fn fit_tables(mut tables: Tables, room: usize) -> Tables {
    let mut bytes = "[]".len();
    let fit = tables
        .tables
        .iter()
        .take_while(|table| {
            bytes += json!(table).to_string().len() + 1;
            bytes <= room
        })
        .count();
    tables.missing = tables.missing.saturating_add(tables.tables.len() - fit);
    tables.tables.truncate(fit);
    tables
}

/// The answer of a press, built from its row alone, so a repeat of the call reads the same
/// (UA-R33 to UA-R35). `snapshot` is the app's data file. A `shared` app's owner is somebody
/// else: only the code of a failure and fixed words are VAM's own (TA-R109), and the agent gets
/// what the logic printed only where the person's reply has it.
pub(crate) fn pressed(row: &CallRow, snapshot: Option<&str>, shared: bool) -> Answer {
    // The row names the machine only from the moment the press was handed to it.
    let sent = row.session_id.is_some();
    let Some(reply) = row.reply() else {
        return Answer::refusal(refused(
            "already_pressed",
            "this call was already made and its answer is no longer kept: read the app",
        ));
    };
    let body = &reply.body;
    let text = |key: &str| body.get(key).and_then(Value::as_str).unwrap_or_default();
    if row.status == status::OK {
        let mut shown = Map::new();
        shown.insert("button".into(), json!(row.action));
        let result = body.get("result").cloned().unwrap_or_else(|| json!({}));
        let written = result.to_string();
        let mut cut = String::new();
        if written.len() <= MAX_RESULT_BYTES {
            shown.insert("result".into(), result);
        } else {
            let kept = first_bytes(&written, MAX_RESULT_BYTES);
            cut = format!(
                "\nresult, cut to the first {} of {} bytes:\n{kept}",
                kept.len(),
                written.len()
            );
        }
        // An app with screens says which place the data is of, or that it is gone (FA-R397).
        let there = body.get("at").map(
            |at| json!({ "screen": at["screen"], "values": at["values"], "title": at["title"] }),
        );
        let snapshot = snapshot.filter(|_| there.is_none());
        if let Some(there) = there {
            shown.insert("at".into(), there);
        }
        if body.get("gone") == Some(&Value::Bool(true)) {
            shown.insert("gone".into(), Value::Bool(true));
        }
        let state = body.get("state").filter(|s| !s.is_null()).cloned();
        if let Some(state) = state {
            let data = Data::new(state, snapshot);
            if let Some(whole) = data.whole {
                shown.insert("data".into(), whole);
            }
            cut.push_str(&data.cut);
        }
        return Answer::of(
            "Pressed. The app answered:",
            format!("{}{cut}", Value::Object(shown)),
        );
    }
    let code = reply.error_code().unwrap_or("machine_unavailable");
    let printed = if shared {
        text("stderrTail")
    } else {
        row.stderr_tail.as_deref().unwrap_or_default()
    };
    let printed = Some(printed).filter(|p| !p.trim().is_empty());
    if row.status == status::APP_ERROR {
        let said = json!({ "code": text("appCode"), "message": text("appMessage") });
        return Answer {
            ours: refused(code, "the app refused the press and said why:"),
            app: match printed {
                Some(printed) => format!("{said}\nprinted as error, the end of it:\n{printed}"),
                None => said.to_string(),
            },
            failed: true,
            words: None,
        };
    }
    // VAM's own refusals have fixed words. Any other failure's words come from the app or its
    // machine, and may name what the owner wrote.
    let theirs = shared && row.status != status::REFUSED;
    let reason = if theirs {
        refused(code, failure_of(code))
    } else {
        refused(code, text("message"))
    };
    let mut ours = if sent {
        format!("{reason}; {MAY_HAVE_SAVED}")
    } else {
        not_pressed(reason)
    };
    if let (Some(secs), false) = (reply.retry_after, sent) {
        ours.push_str(&format!("; wait {secs} seconds"));
    }
    let app = if theirs {
        ours.push_str(". What was said of it:");
        match printed {
            Some(printed) => format!(
                "{}\nprinted as error, the end of it:\n{printed}",
                text("message")
            ),
            None => text("message").to_string(),
        }
    } else {
        if printed.is_some() {
            ours.push_str(". The end of what the app's logic printed as error:");
        }
        printed.unwrap_or_default().to_string()
    };
    Answer {
        ours,
        app,
        failed: true,
        words: None,
    }
}

/// VAM's words for a failure of a shared app's press.
fn failure_of(code: &str) -> &'static str {
    match code {
        "handler_timeout" => "the app's logic did not answer in time",
        "handler_exit" => "the app's logic ended with an error",
        "handler_bad_output" => "the app's answer can't be read",
        "output_too_large" => "the app's answer is too long",
        "machine_unavailable" => "the app's machine could not run the press",
        "app_busy" => "the app is busy, try again soon",
        _ => "the press failed",
    }
}
