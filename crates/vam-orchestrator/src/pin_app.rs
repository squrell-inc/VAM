//! `pin_app` (CH5, design/chores.md): the person's own assistant pins, moves or unpins one of
//! their apps, without a card. The change and its `outbox.card` event are saved together, and the
//! chat draws a line with Undo from the event. Who may call is the check of [`crate::chores`].

use prost_types::Struct;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::chores::Standing;
use crate::dashboards::{self, Dashboard};
use crate::error::OrchestratorError;
use crate::events::TYPE_OUTBOX_CARD;
use crate::pages::PageRow;
use crate::pins::{self, PinRow, Place};
use crate::session::ToolCatalogEntry;
use crate::use_app::card::one_line;
use crate::workflow::SqliteWorkflowStore;

/// The host tool's name, and its adapter id.
pub const TOOL: &str = "pin_app";
/// The tool that the agent's rules must name (CH-R500).
const TARGET: &str = "builtin:pin_app";
/// `source` of the `outbox.card` event of a change.
const SOURCE: &str = "pin";
/// Changes one run may make (CH-R506).
const MAX_CHANGES: usize = 10;
const MAX_NAME_CHARS: usize = 120;
/// Apps of one name that a refusal lists.
const MAX_LISTED: usize = 10;

const NEEDS_A_PERSON: &str = "A person must be in the chat.";
const ONLY_OWN_ASSISTANT: &str = "Only the person's own assistant can pin apps.";
const NO_APP: &str = "The person has no app with this name.";
const NOT_AN_APP: &str = "Only apps can be pinned from the chat. The person can use Pin on it.";
const SEVERAL: &str = "More than one app has this name. Use the id:";
const NO_DASHBOARD: &str = "There is no dashboard with this name. There are:";
const LIMIT: &str = "10 pin changes are the most for one task. The person can use Pin in the app.";
const NOT_SAVED: &str = "VAM could not save this. Nothing was changed.";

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

/// CH-R500: whether the session's run is offered the tool. What can't be read opens nothing.
pub fn may_use(store: &SqliteWorkflowStore, session_id: &str, run_id: &str) -> bool {
    matches!(
        crate::chores::standing(store, TARGET, session_id, run_id),
        Ok(Standing::Chores(_))
    )
}

/// Why a call changed nothing.
#[derive(Debug)]
enum Stop {
    /// In words for the model.
    Refused(String),
    /// VAM could not read or save. The words are for the host log.
    Fault(String),
}

impl From<OrchestratorError> for Stop {
    fn from(err: OrchestratorError) -> Self {
        Self::Fault(err.to_string())
    }
}

impl From<rusqlite::Error> for Stop {
    fn from(err: rusqlite::Error) -> Self {
        Self::Fault(err.to_string())
    }
}

fn refuse<T>(words: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Refused(words.into()))
}

/// Answers one call of the session's run. `Err` is the refusal, with the tool's name in front.
pub(crate) fn run(
    store: &SqliteWorkflowStore,
    session_id: &str,
    call_id: &str,
    args: &Struct,
) -> Result<String, String> {
    answer(store, session_id, call_id, args)
        .map(|answer| answer.to_string())
        .map_err(|stop| {
            let words = match stop {
                Stop::Refused(words) => words,
                Stop::Fault(why) => {
                    tracing::warn!(tool = TOOL, "a pin change was not made: {why}");
                    NOT_SAVED.to_string()
                }
            };
            format!("{TOOL}: {words}")
        })
}

fn answer(
    store: &SqliteWorkflowStore,
    session_id: &str,
    call_id: &str,
    args: &Struct,
) -> Result<Value, Stop> {
    // The run of the session, whatever the call says (CH-R501).
    let run_id = store
        .find_run_id_for_session(session_id)?
        .ok_or_else(|| Stop::Fault("the session has no run".into()))?;
    let person = match crate::chores::standing(store, TARGET, session_id, &run_id) {
        Ok(Standing::Chores(asker)) => asker.user,
        Ok(Standing::NoPerson) => return refuse(NEEDS_A_PERSON),
        Ok(Standing::NoRule | Standing::NotChosen) => return refuse(ONLY_OWN_ASSISTANT),
        Err(why) => return Err(Stop::Fault(why.to_string())),
    };
    let request = parse(args)?;
    let user = crate::owner::resolved_owner(&person);

    let mut conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let tx = conn.transaction()?;
    let made = changes_of_run(&tx, &run_id)?;
    if let Some(change) = change_of_call(&made, call_id, &request) {
        return Ok(answer_from(change));
    }
    let app = find_app(&tx, user, &request.app)?;
    let all = dashboards::list_in(&tx, user)?;
    let before = pins::pin_where(&tx, "page_id", user, &app.page_id)?;
    let Some(place) = wanted(&request, before.as_ref(), &all)? else {
        let at = shown_pin(before.as_ref(), &all);
        let card = json!({ "title": shown(&app.title), "before": at, "after": at });
        return Ok(answer_from(&card));
    };
    if made.len() >= MAX_CHANGES {
        return refuse(LIMIT);
    }
    let placed = pins::place_page_in(&tx, user, &app.page_id, &place, None)?;
    let card = json!({
        "source": SOURCE,
        "callId": call_id,
        "pageId": app.page_id,
        "title": shown(&app.title),
        "before": shown_pin(placed.before.as_ref(), &all),
        "after": shown_pin(placed.after.as_ref(), &all),
    });
    let event = crate::events::outbox_event_json(TYPE_OUTBOX_CARD, &run_id, card.clone())
        .map_err(Stop::Fault)?;
    let seq = crate::workflow::insert_outbox_row(&tx, &run_id, TYPE_OUTBOX_CARD, &event)?;
    tx.commit()?;
    // Still under the lock, so that the run's events are published in their order.
    store.publish_outbox_row(&run_id, seq, TYPE_OUTBOX_CARD, &event);
    drop(conn);
    Ok(answer_from(&card))
}

// ---- the call --------------------------------------------------------------------------------

#[derive(Debug)]
struct Request {
    app: String,
    pin: bool,
    place: Option<String>,
}

fn parse(args: &Struct) -> Result<Request, Stop> {
    let (mut app, mut action, mut place) = (None, None, None);
    let mut names: Vec<&String> = args.fields.keys().collect();
    names.sort();
    for name in names {
        let slot = match name.as_str() {
            "app" => &mut app,
            "action" => &mut action,
            "place" => &mut place,
            _ => {
                let name = Value::from(one_line(name, 60));
                return refuse(format!("unknown field {name}"));
            }
        };
        *slot = match crate::host_tools::value_kind_to_json(&args.fields[name]) {
            Value::Null => None,
            Value::String(text) => Some(text),
            _ => return refuse(format!("{name}: must be a text")),
        };
    }
    let Some(app) = app.filter(|app| !app.trim().is_empty()) else {
        return refuse("app: give the app's title or its id");
    };
    let pin = match action.as_deref() {
        Some("pin") => true,
        Some("unpin") => false,
        _ => return refuse("action: must be pin or unpin"),
    };
    Ok(Request { app, pin, place })
}

/// The person's app with this page id or this whole title (CH-R502), in any of their workspaces.
fn find_app(conn: &Connection, user: &str, app: &str) -> Result<PageRow, Stop> {
    let name = app.trim();
    if let Some(page) = crate::pages::page_of(conn, user, name)? {
        return match page.kind.as_str() {
            "app" => Ok(page),
            _ => refuse(NOT_AN_APP),
        };
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM pages WHERE owner_user_id = ?1 ORDER BY seq DESC",
        crate::pages::PAGE_COLUMNS
    ))?;
    let named = stmt
        .query_map(params![user], crate::pages::page_from_row)?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|page| dashboards::same_name(page.title.trim(), name));
    let (mut apps, others): (Vec<_>, Vec<_>) = named.partition(|page| page.kind == "app");
    match apps.len() {
        0 if others.is_empty() => refuse(NO_APP),
        0 => refuse(NOT_AN_APP),
        1 => Ok(apps.remove(0)),
        _ => {
            let mut words = SEVERAL.to_string();
            for page in apps.iter().take(MAX_LISTED) {
                words.push_str(&format!("\n- {}, id {}", shown(&page.title), page.page_id));
                // A moved app is in no workspace of the person's (team-apps TA-R21).
                if crate::app_place::page_of_place_in(conn, &page.space_id)?.is_some() {
                    continue;
                }
                let workspace: Option<String> = conn
                    .query_row(
                        "SELECT label FROM spaces WHERE space_id = ?1",
                        params![page.space_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                words.push_str(&format!(
                    ", in the workspace {}",
                    shown(&workspace.unwrap_or_default())
                ));
            }
            refuse(words)
        }
    }
}

/// What the call changes, or `None` when the app is already as it wants.
fn wanted(
    request: &Request,
    before: Option<&PinRow>,
    all: &[Dashboard],
) -> Result<Option<Place>, Stop> {
    let on = before.and_then(|pin| pin.dashboard_id.as_deref());
    let in_sidebar = before.is_some_and(|pin| pin.sidebar_position.is_some());
    let sidebar = |wanted: bool| Place {
        sidebar: Some(wanted),
        ..Place::default()
    };
    let dashboard = |wanted: Option<String>| Place {
        dashboard: Some(wanted),
        ..Place::default()
    };
    let named = request.place.as_deref().map(str::trim);
    let (changes, place) = match (named, request.pin) {
        (None, true) => (!in_sidebar, sidebar(true)),
        (None, false) => (
            before.is_some(),
            Place {
                sidebar: Some(false),
                ..dashboard(None)
            },
        ),
        (Some(name), pin) if dashboards::same_name(name, dashboards::SIDEBAR_NAME) => {
            (in_sidebar != pin, sidebar(pin))
        }
        (Some(name), pin) => {
            let Some(id) = dashboards::find_by_name(all, name) else {
                let mut words = format!("{NO_DASHBOARD}\n- {}", dashboards::MAIN_NAME);
                for one in all {
                    words.push_str(&format!("\n- {}", shown(&one.name)));
                }
                return refuse(words);
            };
            let there = on == Some(id.as_str());
            (there != pin, dashboard(pin.then_some(id)))
        }
    };
    Ok(changes.then_some(place))
}

// ---- the event -------------------------------------------------------------------------------

fn shown(name: &str) -> String {
    one_line(name, MAX_NAME_CHARS)
}

/// A pin as `before` or `after` of the event: `null` when there is none.
fn shown_pin(pin: Option<&PinRow>, all: &[Dashboard]) -> Value {
    let Some(pin) = pin else {
        return Value::Null;
    };
    let id = pin.dashboard_id.as_deref();
    let name = id.map(|id| {
        all.iter()
            .find(|d| d.dashboard_id == id)
            .map_or(dashboards::MAIN_NAME.to_string(), |d| shown(&d.name))
    });
    json!({
        "dashboardId": id,
        "dashboardName": name,
        "sidebar": pin.sidebar_position.is_some(),
        "position": pin.position,
        "sidebarPosition": pin.sidebar_position,
        "cols": pin.size.cols(),
        "rows": pin.size.rows(),
    })
}

/// The answer that belongs to a change's event, or to a card of the same shape with no change.
fn answer_from(card: &Value) -> Value {
    let place = |pin: &Value| match pin {
        Value::Null => Value::Null,
        pin => json!({ "dashboard": pin["dashboardName"], "sidebar": pin["sidebar"] }),
    };
    let (before, after) = (&card["before"], &card["after"]);
    json!({
        "outcome": if before == after { "unchanged" } else { "changed" },
        "app": card["title"],
        "before": place(before),
        "after": place(after),
    })
}

/// The run's changes, oldest first: the `data` of its pin events.
fn changes_of_run(conn: &Connection, run_id: &str) -> Result<Vec<Value>, OrchestratorError> {
    let mut stmt = conn.prepare(
        "SELECT json_extract(payload, '$.data') FROM workflow_outbox
         WHERE run_id = ?1 AND event_type = ?2 AND json_extract(payload, '$.data.source') = ?3
         ORDER BY sequence",
    )?;
    let cards = stmt
        .query_map(params![run_id, TYPE_OUTBOX_CARD, SOURCE], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    cards
        .iter()
        .map(|card| {
            serde_json::from_str(card)
                .map_err(|e| OrchestratorError::InvalidContract(e.to_string()))
        })
        .collect()
}

/// The change that this very call made before, as when a run goes on after a restart (CH-R505).
/// Some models give the calls of each answer the same ids again, so the id alone doesn't tell: it
/// is the app's last change in the run, and does what the call asks.
fn change_of_call<'a>(made: &'a [Value], call_id: &str, request: &Request) -> Option<&'a Value> {
    let app = request.app.trim();
    let change = made.iter().rev().find(|change| {
        change["pageId"] == app
            || change["title"]
                .as_str()
                .is_some_and(|title| dashboards::same_name(title, &shown(app)))
    })?;
    (!call_id.is_empty() && change["callId"] == call_id && does(change, request)).then_some(change)
}

/// Whether a change is one that the request makes.
fn does(change: &Value, request: &Request) -> bool {
    let place = request.place.as_deref().map(str::trim);
    let in_place = |pin: &Value| match place {
        None if request.pin => pin["sidebar"] == true,
        None => !pin.is_null(),
        Some(name) if dashboards::same_name(name, dashboards::SIDEBAR_NAME) => {
            pin["sidebar"] == true
        }
        Some(name) => pin["dashboardName"]
            .as_str()
            .is_some_and(|on| dashboards::same_name(on, &shown(name))),
    };
    in_place(&change["before"]) != request.pin && in_place(&change["after"]) == request.pin
}

// ---- the receipt -----------------------------------------------------------------------------

/// The run's changes for its receipt, oldest first (CH-R507). Dashboards are private, so none is
/// named.
pub(crate) fn receipt_lines(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Result<Vec<Value>, OrchestratorError> {
    let conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    Ok(changes_of_run(&conn, run_id)?
        .iter()
        .map(|card| {
            let change = if came_to_a_place(&card["before"], &card["after"]) {
                "PIN_APP"
            } else {
                "UNPIN_APP"
            };
            json!({ "change": change, "target": card["pageId"], "result": "applied" })
        })
        .collect())
}

/// A call names one place at most, so a change that brought the app somewhere was a `pin`.
fn came_to_a_place(before: &Value, after: &Value) -> bool {
    let into_sidebar = after["sidebar"] == true && before["sidebar"] != true;
    let onto_dashboard =
        !after["dashboardId"].is_null() && after["dashboardId"] != before["dashboardId"];
    into_sidebar || onto_dashboard
}

#[cfg(test)]
mod tests;
