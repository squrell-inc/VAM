//! `use_app` (agent-apps UA-R18 to UA-R39, UA-R80 to UA-R96): the agent lists the page apps of its
//! workspace, reads one, presses its buttons as the person does, and asks an app's data with SQL.
//! It reaches the shared apps of its person too (team-apps, phase 4: [`shared`]).
//!
//! A call passes through here twice. The host's gate asks [`plan`] before the call is allowed:
//! it finds the app and the button, checks the values against the published version and says
//! whether the person must decide first. What it checked is kept in memory ([`Clearances`]), so
//! the press that follows ([`press`]) runs that very version or nothing. The owner, the workspace
//! and the run come from the run's own rows, never from the machine or the arguments.
//!
//! A fault is not a policy denial: the gate lets the call through with no card and the tool
//! answers with the fault's text (UA-R24).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use prost_types::value::Kind;
use prost_types::Struct;
use serde_json::{Map, Value};
use vam_spec::app_ask::MAX_QUERY_BYTES;
use vam_spec::app_place::At;

use crate::app_manifest::{self, AppManifest};
use crate::page_calls::{check_input, input_hash, CallRow, Reply};
use crate::pages::{PageFilter, PageRow, VersionRow};
use crate::session::ToolCatalogEntry;
use crate::whose_words::Verdict;
use crate::workflow::SqliteWorkflowStore;

pub(crate) mod answer;
pub(crate) mod ask;
pub(crate) mod card;
mod place;
pub(crate) mod press;
pub(crate) mod shared;

use answer::Answer;
pub use card::Card;

/// The host tool's name, and its adapter id.
pub const TOOL: &str = "use_app";
/// Most apps one list names (UA-R20).
pub const MAX_LISTED: usize = 50;
/// More apps than one workspace holds; the store asks for a limit.
const ALL_APPS: usize = 10_000;
/// What a failed press says when VAM never sent it to the machine (UA-R35).
pub(crate) const NOTHING_PRESSED: &str = "nothing was pressed";
/// What a failed question says (UA-R92).
pub(crate) const NOTHING_CHANGED: &str = "nothing was changed";

/// Catalog entry: decided by the agent's rule on `builtin:use_app` or its default (UA-R18).
pub fn catalog_entry() -> ToolCatalogEntry {
    ToolCatalogEntry {
        tool_name: TOOL.to_string(),
        command: "host".to_string(),
        entrypoint: TOOL.to_string(),
        digest: vam_spec::validation::host_tool_digest(TOOL),
        side_effect: vam_spec::v1::SideEffectClass::MutableLocal as i32,
        skill_name: String::new(),
        approval_required: false,
        brings_outside_words: false,
    }
}

/// An answer that is a refusal: its code, then the reason.
pub(crate) fn refused(code: &str, reason: impl std::fmt::Display) -> String {
    format!("{code}: {reason}")
}

/// [`refused`] for a press that was sent nowhere.
pub(crate) fn not_pressed(refusal: String) -> String {
    format!("{refusal}; {NOTHING_PRESSED}")
}

/// [`refused`] for a question.
pub(crate) fn not_changed(refusal: String) -> String {
    format!("{refusal}; {NOTHING_CHANGED}")
}

/// What a run that may not use the tool is told.
pub fn not_here() -> String {
    "app_not_here: this run can't use the apps of a workspace".to_string()
}

fn unavailable() -> String {
    refused(
        "storage_unavailable",
        "VAM could not read its records, try again soon",
    )
}

// ---- who may use it (UA-R18) ----------------------------------------------------------------

/// Where a run works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub run_id: String,
    pub owner: String,
    pub space_id: String,
    pub agent_urn: String,
}

/// The run's own workspace, or `None` for a run that gets no apps: a shared App's, a background
/// job's, one in somebody else's workspace, and one whose rows can't be read.
pub(crate) fn place(store: &SqliteWorkflowStore, run_id: &str) -> Option<Place> {
    let background = store
        .run_source(run_id)
        .ok()?
        .is_some_and(|s| s.starts_with(crate::background::SOURCE_PREFIX));
    if background || store.run_shared_app_id(run_id).ok()?.is_some() {
        return None;
    }
    let owner = store.run_owner_user_id(run_id).ok()?;
    let owner = crate::owner::resolved_owner(&owner).to_string();
    let (spec_json, _, agent_urn) = store.get_run_spec_context(run_id).ok()?;
    let spec: vam_spec::v1::RunSpec =
        vam_spec::encoding::json_to_proto("vam.v1.RunSpec", &spec_json?).ok()?;
    let space_id = spec.space_id.trim().to_string();
    if space_id.is_empty() {
        return None;
    }
    let space = store.get_space(&owner, &space_id).ok()?;
    if space.hidden_for_job.is_some() || store.is_shared_app_space(&space) {
        return None;
    }
    Some(Place {
        run_id: run_id.to_string(),
        owner,
        space_id,
        agent_urn: agent_urn.unwrap_or_default(),
    })
}

/// Whether the run is offered the tool.
pub fn may_use(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    place(store, run_id).is_some()
}

// ---- the arguments (UA-R19) -----------------------------------------------------------------

/// What one call asks for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Request {
    List,
    Read {
        app: String,
        /// The screen to read, of an app with screens.
        at: Option<Value>,
    },
    /// Put a shared app's files into a new folder of the run's workspace (TA-R130).
    Copy {
        app: String,
    },
    Press {
        app: String,
        button: String,
        values: Map<String, Value>,
        /// The place whose data the answer gives.
        at: Option<Value>,
    },
    Ask {
        app: String,
        /// As the agent wrote it.
        query: String,
    },
}

/// The argument `name`, when it is there and not null.
fn argument<'a>(args: &'a Struct, name: &str) -> Option<&'a Kind> {
    args.fields
        .get(name)?
        .kind
        .as_ref()
        .filter(|kind| !matches!(kind, Kind::NullValue(_)))
}

/// What a call with these arguments did when it was denied.
pub(crate) fn nothing_done(args_json: &str) -> &'static str {
    let args = serde_json::from_str::<Value>(args_json).unwrap_or_default();
    if args["copy"] == true {
        crate::app_copy::NOTHING_COPIED
    } else if args["query"].is_null() {
        NOTHING_PRESSED
    } else {
        NOTHING_CHANGED
    }
}

/// Whether the call asks for a copy, well formed or not.
pub(crate) fn is_copy(args: &Struct) -> bool {
    !matches!(argument(args, "copy"), None | Some(Kind::BoolValue(false)))
}

/// Whether the call is a question about an app's data, well formed or not.
fn is_question(args: &Struct) -> bool {
    argument(args, "query").is_some()
}

fn json_map(map: &Struct) -> Map<String, Value> {
    map.fields
        .iter()
        .map(|(k, v)| (k.clone(), crate::host_tools::value_kind_to_json(v)))
        .collect()
}

fn bad_request(what: impl std::fmt::Display) -> String {
    refused("app_bad_request", what)
}

pub(crate) fn parse(args: &Struct) -> Result<Request, String> {
    let (mut app, mut at, mut button, mut values, mut query) = (None, None, None, None, None);
    let mut copy = false;
    let mut names: Vec<&String> = args.fields.keys().collect();
    names.sort();
    for name in names {
        let given = argument(args, name);
        let text = || match given {
            None => Ok(None),
            Some(Kind::StringValue(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
            Some(_) => Err(bad_request(format!("`{name}` must be a text"))),
        };
        match name.as_str() {
            "app" => app = text()?,
            "at" => at = place::parse(given).map_err(bad_request)?,
            "button" => button = text()?,
            "copy" => {
                copy = match given {
                    None => false,
                    Some(Kind::BoolValue(copy)) => *copy,
                    Some(_) => return Err(bad_request("`copy` must be true or false")),
                }
            }
            "query" => {
                query = match given {
                    None => None,
                    Some(Kind::StringValue(s)) if !s.trim().is_empty() => Some(s.clone()),
                    Some(_) => {
                        return Err(bad_request("`query` must be a text with one SQL query"))
                    }
                }
            }
            "values" => {
                values = match given {
                    None => None,
                    Some(Kind::StructValue(map)) => Some(json_map(map)),
                    Some(_) => return Err(bad_request("`values` must be a map of values")),
                }
            }
            _ => {
                return Err(bad_request(format!(
                    "unknown argument {}",
                    Value::from(name.chars().take(60).collect::<String>())
                )))
            }
        }
    }
    if copy {
        if button.is_some() || values.is_some() || query.is_some() {
            return Err(bad_request(
                "`copy` goes with `app` alone: copy in a call of its own",
            ));
        }
        let app = app.ok_or_else(|| bad_request("`copy` needs `app`"))?;
        return Ok(Request::Copy { app });
    }
    if let Some(query) = query {
        if button.is_some() || values.is_some() || at.is_some() {
            return Err(bad_request(
                "`query` goes with `app` alone: ask and press in two calls",
            ));
        }
        if query.len() > MAX_QUERY_BYTES {
            return Err(bad_request("`query` is over 8 KiB, send a shorter one"));
        }
        let app = app.ok_or_else(|| bad_request("`query` needs `app`"))?;
        return Ok(Request::Ask { app, query });
    }
    match (app, button) {
        (None, _) if at.is_some() => Err(bad_request("`at` needs `app`")),
        (None, Some(_)) => Err(bad_request("`button` needs `app`")),
        (None, None) if values.is_some() => Err(bad_request("`values` needs `app` and `button`")),
        (None, None) => Ok(Request::List),
        (Some(_), None) if values.is_some() => Err(bad_request("`values` needs `button`")),
        (Some(app), None) => Ok(Request::Read { app, at }),
        (Some(app), Some(button)) => Ok(Request::Press {
            app,
            button,
            values: values.unwrap_or_default(),
            at,
        }),
    }
}

/// The hash kept with a press, so a repeat of its call id with other arguments is told apart.
fn press_hash(app: &str, button: &str, values: &Map<String, Value>, at: Option<&Value>) -> String {
    let mut sent = serde_json::json!({ "app": app, "values": values });
    // Left out when there is none, so that a press of before reads as the same one.
    if let Some(at) = at {
        sent["at"] = at.clone();
    }
    input_hash(button, &sent).0
}

/// The key of a press: one per call of a run (UA-R33).
fn press_key(run_id: &str, call_id: &str) -> String {
    format!("{TOOL}:{run_id}:{call_id}")
}

/// The node's files.
#[cfg(not(test))]
pub(crate) fn layout() -> vam_storage::Drive9Layout {
    crate::manager::drive9_layout()
}

/// The files of one unit test alone: other tests move the node's root while they run.
#[cfg(test)]
pub(crate) fn layout() -> vam_storage::Drive9Layout {
    thread_local! {
        static ROOT: tempfile::TempDir = tempfile::tempdir().expect("a folder for the test");
    }
    ROOT.with(|root| vam_storage::Drive9Layout::new(root.path().to_path_buf()))
}

// ---- the apps (UA-R20, UA-R21) --------------------------------------------------------------

/// The app's folder: what the agent calls it.
pub(crate) fn folder(page: &PageRow) -> &str {
    page.path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The apps of the run's workspace, newest first.
pub(crate) fn apps(store: &SqliteWorkflowStore, place: &Place) -> Result<Vec<PageRow>, String> {
    store
        .list_pages(
            &place.owner,
            &PageFilter {
                space_id: Some(&place.space_id),
                kind: Some("app"),
                after: None,
            },
            ALL_APPS,
        )
        .map_err(|_| unavailable())
}

/// `apps/x`, `./apps/x/`, `/workspace/apps/x` and `workspace/apps/x` name one folder.
fn plain_path(name: &str) -> &str {
    let name = name.trim_start_matches("./");
    name.strip_prefix("/workspace/")
        .or_else(|| name.strip_prefix("workspace/"))
        .unwrap_or(name)
        .trim_end_matches('/')
}

/// An app with its published version.
#[derive(Debug, Clone)]
pub(crate) struct Published {
    pub page: PageRow,
    pub version: VersionRow,
    pub manifest: AppManifest,
    /// `None` for an app of the run's own workspace.
    pub shared: Option<shared::Shared>,
}

fn published(store: &SqliteWorkflowStore, page: PageRow) -> Result<Published, String> {
    let version = store
        .get_page_version(&page.page_id, page.current_version)
        .ok()
        .flatten()
        .ok_or_else(unavailable)?;
    let manifest = crate::app_call::read_pinned_manifest(&layout(), &page, &version.manifest_hash)
        .map_err(|_| unavailable())?;
    Ok(Published {
        page,
        version,
        manifest,
        shared: None,
    })
}

// ---- the plan (UA-R24, UA-R25) --------------------------------------------------------------

/// A press that passed every check of UA-R24, ready to run.
#[derive(Debug, Clone)]
pub(crate) struct CheckedPress {
    pub app: Published,
    pub button: String,
    /// What the app's logic gets.
    pub input: Map<String, Value>,
    pub input_sha256: String,
    pub input_bytes: i64,
    /// The place to come back to, checked against the published version; none is the first
    /// screen.
    pub at: Option<At>,
}

#[derive(Debug, Clone)]
pub(crate) enum Cleared {
    /// The answer is this text.
    Fault(Answer),
    List,
    /// With a place, that screen's data is read in the run's machine, or for a shared app in
    /// the app's own.
    Read(Box<Published>, Option<At>),
    /// The shared app whose files are copied.
    Copy(Box<Published>),
    Press(Box<CheckedPress>),
    Ask(Box<ask::Question>),
    /// The call was made before; its row holds the answer.
    Repeat,
}

/// What the gate does with a call.
pub(crate) struct Plan {
    pub cleared: Cleared,
    /// The card to show first, `None` when the call may go ahead.
    pub card: Option<Card>,
}

impl From<Cleared> for Plan {
    fn from(cleared: Cleared) -> Self {
        Plan {
            cleared,
            card: None,
        }
    }
}

impl From<Answer> for Plan {
    fn from(fault: Answer) -> Self {
        Cleared::Fault(fault).into()
    }
}

/// Decides one call. `rule_asks` is the agent's own rule; `words` runs the "whose words" check
/// and is called only for a press.
pub(crate) fn plan(
    store: &SqliteWorkflowStore,
    place: &Place,
    call_id: &str,
    args: &Struct,
    rule_asks: bool,
    words: impl FnOnce() -> Verdict,
) -> Plan {
    if is_copy(args) {
        return plan_new(store, place, call_id, args, rule_asks, words).unwrap_or_else(|fault| {
            Answer {
                ours: crate::app_copy::not_copied(fault.ours),
                ..fault
            }
            .into()
        });
    }
    if is_question(args) {
        // No answer is kept, so one that arrives twice is asked again (UA-R81).
        return plan_new(store, place, call_id, args, rule_asks, words).unwrap_or_else(|fault| {
            Answer {
                ours: not_changed(fault.ours),
                ..fault
            }
            .into()
        });
    }
    // Before any other check: the name may lead to another app by now (UA-R33).
    match earlier_press(store, &place.run_id, call_id) {
        Ok(Some(_)) => return Cleared::Repeat.into(),
        Ok(None) => {}
        Err(fault) => return Answer::refusal(not_pressed(fault)).into(),
    }
    let pressing = args.fields.contains_key("button");
    match plan_new(store, place, call_id, args, rule_asks, words) {
        Ok(plan) => plan,
        Err(fault) if pressing => Answer {
            ours: not_pressed(fault.ours),
            ..fault
        }
        .into(),
        Err(fault) => fault.into(),
    }
}

fn plan_new(
    store: &SqliteWorkflowStore,
    place: &Place,
    call_id: &str,
    args: &Struct,
    rule_asks: bool,
    words: impl FnOnce() -> Verdict,
) -> Result<Plan, Answer> {
    Ok(match parse(args)? {
        Request::List => Plan {
            cleared: Cleared::List,
            card: rule_asks.then(Card::list),
        },
        Request::Read { app, at } => {
            let app = shared::open(store, place, &app)?;
            let at = at
                .map(|at| {
                    place::check(&app, &at).map_err(|fault| Answer {
                        words: app.words(),
                        ..fault
                    })
                })
                .transpose()?;
            Plan {
                card: rule_asks.then(|| Card::read(&app)),
                cleared: Cleared::Read(Box::new(app), at),
            }
        }
        // A copy asks only where the agent's rule does (TA-R133).
        Request::Copy { app } => {
            let app = crate::app_copy::check(store, place, &app)?;
            Plan {
                card: rule_asks.then(|| Card::copy(&app)),
                cleared: Cleared::Copy(Box::new(app)),
            }
        }
        // Reading never asks because of the chat's words (UA-R83).
        Request::Ask { app, query } => {
            let app = shared::open(store, place, &app)?;
            let words = app.words();
            let question = ask::Question::check(place, app, query)
                .map_err(|fault| Answer { words, ..fault })?;
            Plan {
                card: rule_asks.then(|| Card::question(&question)),
                cleared: Cleared::Ask(Box::new(question)),
            }
        }
        Request::Press {
            app,
            button,
            values,
            at,
        } => {
            let press = check_press(store, place, call_id, &app, &button, &values, at.as_ref())?;
            let card = Card::press(&press, rule_asks, &words());
            // A card keeps the arguments it was made for, up to a limit of its own.
            if card.is_some()
                && crate::host_tools::struct_to_json(args).len()
                    > crate::hitl::REQUESTED_ARGS_MAX_BYTES
            {
                return Err(Answer {
                    words: press.app.words(),
                    ..Answer::refusal(refused(
                        "input_too_large",
                        "the values are too big for one approval, send fewer rows",
                    ))
                });
            }
            Plan {
                cleared: Cleared::Press(Box::new(press)),
                card,
            }
        }
    })
}

/// Every check of UA-R24, against the published version.
fn check_press(
    store: &SqliteWorkflowStore,
    place: &Place,
    call_id: &str,
    app: &str,
    button: &str,
    values: &Map<String, Value>,
    at: Option<&Value>,
) -> Result<CheckedPress, Answer> {
    if call_id.trim().is_empty() {
        return Err(bad_request("the call has no id, make it again").into());
    }
    let app_name = app;
    let app = shared::open(store, place, app)?;
    let words = app.words();
    check_button(store, place, app, app_name, button, values, at)
        .map_err(|fault| Answer { words, ..fault })
}

/// The checks of the app that the name led to.
fn check_button(
    store: &SqliteWorkflowStore,
    place: &Place,
    app: Published,
    app_name: &str,
    button: &str,
    values: &Map<String, Value>,
    at: Option<&Value>,
) -> Result<CheckedPress, Answer> {
    if app.shared.is_some() {
        shared::may_press_it(store, place, &app.page)?;
    } else {
        crate::app_call::runnable_agent(store, &app.page).map_err(|reply| reply_fault(&reply))?;
    }
    if app.manifest.effects.iter().any(|e| e == button) {
        return Err(refused(
            "button_needs_tool",
            "that button calls a connected tool; call that tool yourself",
        )
        .into());
    }
    if !app.manifest.actions.iter().any(|a| a == button) {
        return Err(refused(
            "button_not_found",
            "the app has no button of that name; read the app to see its buttons",
        )
        .into());
    }
    // Before the values and any card, for the owner's agent too (team-apps TA-R173).
    if app.manifest.approvers_only(button) {
        return Err(refused("approvers_only", crate::app_call::PERSON_MUST_PRESS).into());
    }
    let sent = Value::Object(values.clone());
    let (_, input_bytes) = input_hash(button, &sent);
    crate::app_call::check_input_cap(input_bytes).map_err(|_| {
        refused(
            "input_too_large",
            "the values are over 64 KiB, send fewer rows",
        )
    })?;
    let defs = app
        .manifest
        .value
        .pointer(&format!(
            "/actions/{}/input",
            app_manifest::pointer_segment(button)
        ))
        .cloned();
    let input = check_input(defs.as_ref(), values).map_err(|e| {
        let field = card::one_line(&e.field, 80);
        // For a bad row the message names it: "row 3, amount: must be a number".
        let message = card::one_line(&e.message, 300);
        let wrong = format!("{field}: {message}");
        match app.shared {
            // The field names are words of the app's owner (TA-R109).
            Some(_) => Answer {
                app: wrong,
                ..Answer::refusal(refused("input_invalid", "a value is wrong"))
            },
            None => refused("input_invalid", wrong).into(),
        }
    })?;
    let input_sha256 = press_hash(app_name, button, values, at);
    let at = at.map(|at| place::check(&app, at)).transpose()?;
    Ok(CheckedPress {
        input_sha256,
        at,
        app,
        button: button.to_string(),
        input,
        input_bytes,
    })
}

/// A person's refusal in the agent's words: the same code and reason.
pub(crate) fn reply_fault(reply: &Reply) -> String {
    refused(
        reply.error_code().unwrap_or("storage_unavailable"),
        reply
            .body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("the press was refused"),
    )
}

/// The press this very call already made, found by run and call id alone (UA-R33).
pub(crate) fn earlier_press(
    store: &SqliteWorkflowStore,
    run_id: &str,
    call_id: &str,
) -> Result<Option<CallRow>, String> {
    if call_id.trim().is_empty() {
        return Ok(None);
    }
    store
        .agent_app_call(run_id, &press_key(run_id, call_id))
        .map_err(|_| unavailable())
}

/// Whether the person's last yes to this exact call still stands (UA-R29): the card was about
/// this app and button, and was made after the version it now leads to was published. Seconds are
/// what both times are kept in, so the same second counts as published after.
pub(crate) fn yes_stands(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args_digest: &str,
    plan: &Plan,
) -> bool {
    let Some((message, asked_at, app)) = shared::last_yes(store, run_id, args_digest) else {
        return false;
    };
    // A title and an owner's name can be the same for two apps (TA-R112).
    if plan.cleared.shared_page() != app.as_deref() {
        return false;
    }
    let same_card = card::first_line(&plan.cleared).as_deref() == message.lines().next();
    let published_at = match &plan.cleared {
        Cleared::Press(press) => press.app.version.created_at,
        Cleared::Read(app, _) | Cleared::Copy(app) => app.version.created_at,
        Cleared::Ask(question) => question.app.version.created_at,
        _ => return same_card,
    };
    same_card && asked_at > published_at
}

// ---- what the gate checked, kept for the call that follows ----------------------------------

/// How long a cleared call may take to arrive. The guest makes it at once.
const CLEARANCE_KEEP: Duration = Duration::from_secs(15 * 60);
const MAX_CLEARANCES: usize = 512;

struct Kept {
    at: Instant,
    args_digest: String,
    cleared: Cleared,
}

/// What the gate cleared and the tool has not run yet, by session and call id. In memory: after a
/// restart the agent is told to call again (UA-R30).
#[derive(Default)]
pub(crate) struct Clearances(Mutex<HashMap<(String, String), Kept>>);

/// A call without an id is known by its arguments, so that two of them don't mix.
fn clearance_key(session: &str, call_id: &str, args_digest: &str) -> (String, String) {
    let call = if call_id.is_empty() {
        args_digest
    } else {
        call_id
    };
    (session.to_string(), call.to_string())
}

impl Clearances {
    fn lock(&self) -> MutexGuard<'_, HashMap<(String, String), Kept>> {
        // Every change is one insert or remove, so a poisoned map is still whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn keep(&self, session: &str, call_id: &str, args_digest: &str, cleared: Cleared) {
        let now = Instant::now();
        let mut kept = self.lock();
        kept.retain(|_, k| now.duration_since(k.at) < CLEARANCE_KEEP);
        if kept.len() >= MAX_CLEARANCES {
            let oldest = kept
                .iter()
                .min_by_key(|(_, k)| k.at)
                .map(|(key, _)| key.clone());
            if let Some(key) = oldest {
                kept.remove(&key);
            }
        }
        kept.insert(
            clearance_key(session, call_id, args_digest),
            Kept {
                at: now,
                args_digest: args_digest.to_string(),
                cleared,
            },
        );
    }

    /// Takes what was cleared for this call; `None` when there is nothing, or it was for other
    /// arguments.
    pub(crate) fn take(&self, session: &str, call_id: &str, args_digest: &str) -> Option<Cleared> {
        self.lock()
            .remove(&clearance_key(session, call_id, args_digest))
            .filter(|k| k.args_digest == args_digest && k.at.elapsed() < CLEARANCE_KEEP)
            .map(|k| k.cleared)
    }
}

#[cfg(test)]
mod tests;
