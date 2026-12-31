//! What the owner sees of an app's data: its state, its versions, and the app drawn with an older
//! one (DS-R300 to R305, DS-R309 to R312). Nothing here starts a machine or changes anything.

use serde_json::{json, Value};
use vam_storage::{Cause, Drive9Layout, HistoryError, HistoryFile, Version};

use super::{Changer, Refusal};
use crate::data_sets::{histories, Reason, State, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::page_calls::{status, CallRow};
use crate::page_publish::{self, AppData};
use crate::pages::PageRow;
use crate::workflow::SqliteWorkflowStore;

/// One page of the versions, newest first, and what the app's data is now.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    /// The answer without its `pagination`.
    pub body: Value,
    /// The last number shown, when there are older versions.
    pub more_before: Option<u64>,
}

/// An app's data in an older version.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub picture: AppData,
    /// The `data` of the answer.
    pub data: Value,
}

fn time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// A history that could not be read. One that is only busy is no answer about the data.
fn not_read(e: HistoryError) -> Refusal {
    match Refusal::of_history(e) {
        Refusal::Busy | Refusal::NotSaved(_) => Refusal::Storage,
        refusal => refusal,
    }
}

/// Lists up to `size` versions with a number below `before`.
pub fn list(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    page: &PageRow,
    size: usize,
    before: Option<u64>,
) -> Result<Listing, Refusal> {
    Changer::new(store, layout).check_readable(page)?;
    let id = page.page_id.as_str();
    let set = store.data_set_of_page(id)?.ok_or(Refusal::NotFound)?;
    let (mut state, mut reason) = (set.state, set.state_reason);
    let read = histories(layout)
        .open(id, HISTORY_WAIT)
        .and_then(|mut history| history.versions());
    let versions = match read.map_err(Reason::from) {
        Ok(versions) => versions,
        Err(why) if why.is_unreadable() => {
            if state != State::Unreadable {
                (state, reason) = (State::Unreadable, Some(why.as_str().to_string()));
            }
            Vec::new()
        }
        Err(_) => return Err(Refusal::Storage),
    };
    let newest = versions.first();
    let older = |v: &&Version| before.is_none_or(|before| v.number < before);
    let mut shown: Vec<&Version> = versions.iter().filter(older).take(size + 1).collect();
    let more = shown.len() > size;
    shown.truncate(size);
    let entries: Result<Vec<Value>, _> = shown.iter().map(|v| entry(store, page, v)).collect();
    let body = json!({
        "state": state.as_str(),
        "stateReason": reason.filter(|_| state != State::Safe),
        "stateSince": time(set.state_since),
        "currentVersion": newest.map(|v| v.number),
        "sizeBytes": newest.map_or(0, |v| v.total_bytes),
        "historyBytes": histories(layout).file_bytes(id).unwrap_or(0),
        "versions": entries?,
    });
    Ok(Listing {
        body,
        more_before: shown.last().filter(|_| more).map(|v| v.number),
    })
}

/// The press that made a version. Another app's press can have saved it too, and its button is not
/// shown (DS-R302).
fn press_of(
    store: &SqliteWorkflowStore,
    page_id: &str,
    version: &Version,
) -> Result<Option<CallRow>, OrchestratorError> {
    let Some(call) = version.facts.press.as_deref() else {
        return Ok(None);
    };
    let call = store.app_call(call)?;
    Ok(call.filter(|call| call.page_id.as_deref() == Some(page_id)))
}

/// The cause of a version in a word of the API.
fn cause_word(version: &Version, press: Option<&CallRow>) -> &'static str {
    let good = [status::OK, status::RUNNING];
    match version.facts.cause {
        Cause::Press if press.is_some_and(|p| !good.contains(&p.status.as_str())) => "failed_press",
        // A version that a delete left (DS-R303).
        Cause::NewApp if version.number > 1 => "emptied",
        cause => cause.as_str(),
    }
}

/// The `by` of a press by an agent. In an app's own place it also names the person the agent works
/// for and the agent, and it keeps a colleague's run from the owner (team-apps TA-R106).
pub(crate) fn agent_by(
    store: &SqliteWorkflowStore,
    owner_user_id: &str,
    press: &CallRow,
) -> Result<Value, OrchestratorError> {
    let run_id = press.agent_run.as_deref().unwrap_or_default();
    if !store.is_app_place(&press.space_id)? {
        return Ok(json!({ "kind": "agent", "runId": run_id }));
    }
    let mut by = json!({
        "kind": "agent",
        "userId": press.user_id,
        "displayName": store.shown_name(&press.user_id),
        "agent": { "name": agent_of(store, run_id, &press.user_id) },
    });
    if press.user_id == owner_user_id {
        by["runId"] = json!(run_id);
    }
    Ok(by)
}

/// The name of the run's agent, or "" when the run or the agent is gone.
fn agent_of(store: &SqliteWorkflowStore, run_id: &str, person: &str) -> String {
    store
        .get_run_spec_context(run_id)
        .ok()
        .and_then(|(_, _, agent_urn)| agent_urn)
        .and_then(|urn| store.get_agent_record_admitted(&urn, person, true).ok())
        .and_then(|record| record.spec)
        .map(|spec| spec.display_name.trim().to_string())
        .unwrap_or_default()
}

pub(crate) fn entry(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    version: &Version,
) -> Result<Value, OrchestratorError> {
    let facts = &version.facts;
    let press = press_of(store, &page.page_id, version)?;
    let cause = cause_word(version, press.as_ref());
    // The agent that pressed the button, when it was no person (UA-R38).
    let agent = press.as_ref().filter(|call| call.agent_run.is_some());
    let mut by = match cause {
        "press" | "failed_press" if agent.is_some() => agent
            .map(|call| agent_by(store, &page.owner_user_id, call))
            .transpose()?
            .unwrap_or_default(),
        _ if facts.who == "vam" => json!({ "kind": "vam" }),
        "moved_in" | "new_app" => json!({ "kind": "vam" }),
        // Changed tables are saved after a publish, by its run, or before a press, by VAM.
        "agent_edit" | "tables_changed" => json!({ "kind": "agent", "runId": facts.who }),
        _ => json!({
            "kind": "user",
            "userId": facts.who,
            "displayName": store.shown_name(&facts.who),
        }),
    };
    // Of an app in its own place, a run of an earlier owner is not named (team-apps TA-R203). An
    // old press of an agent can still name the workspace the app was in.
    if store.is_app_place(&page.space_id)? {
        let run = by.get("runId").and_then(Value::as_str);
        let theirs = run.is_none_or(|run| {
            store.run_owner_user_id(run).is_ok_and(|owner| {
                crate::owner::resolved_owner(&owner) == page.owner_user_id.as_str()
            })
        });
        if !theirs {
            by.as_object_mut().map(|by| by.remove("runId"));
        }
    }
    Ok(json!({
        "version": version.number,
        "createdAt": time(facts.at_ms),
        "cause": cause,
        "by": by,
        "action": press.and_then(|call| call.action),
        "pageVersion": facts.app_version.as_deref().and_then(|v| v.parse::<i64>().ok()),
        "sizeBytes": version.total_bytes,
    }))
}

/// Version `number` of the page's data, to draw the app version `manifest_hash` with.
pub fn look(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    page: &PageRow,
    manifest_hash: &str,
    number: u64,
) -> Result<Look, Refusal> {
    Changer::new(store, layout).check_readable(page)?;
    let set = store
        .data_set_of_page(&page.page_id)?
        .ok_or(Refusal::NotFound)?;
    let mut history = histories(layout)
        .open(&page.page_id, HISTORY_WAIT)
        .map_err(not_read)?;
    let (version, _) = history.files(number).map_err(not_read)?;
    let picture = picture(&mut history, layout, page, &set, manifest_hash, number)?;
    let press = press_of(store, &page.page_id, &version)?;
    Ok(Look {
        data: json!({
            "version": number,
            "createdAt": time(version.facts.at_ms),
            "cause": cause_word(&version, press.as_ref()),
            "hasPicture": picture.is_some(),
        }),
        picture: picture.map_or(AppData::Nothing, AppData::Stored),
    })
}

/// The picture file of a data version, as the app version names it. `None` when there is none, or
/// it isn't a JSON object within its limit (DS-R311).
fn picture(
    history: &mut HistoryFile,
    layout: &Drive9Layout,
    page: &PageRow,
    set: &crate::data_sets::DataSet,
    manifest_hash: &str,
    number: u64,
) -> Result<Option<Value>, Refusal> {
    let Some(file) = page_publish::snapshot_path(layout, page, manifest_hash) else {
        return Ok(None);
    };
    let sets = std::slice::from_ref(set);
    let Some((_, inside)) = crate::data_sets::reading::set_of(sets, &file) else {
        return Ok(None);
    };
    let cap = crate::app_manifest::MAX_SNAPSHOT_BYTES as u64;
    let bytes = match history.read_file(number, inside, cap) {
        Ok(bytes) => bytes,
        Err(e) if matches!(e.kind, vam_storage::HistoryErrorKind::OverBytes { .. }) => None,
        Err(e) => return Err(not_read(e)),
    };
    let value = bytes.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    Ok(value.filter(Value::is_object))
}
