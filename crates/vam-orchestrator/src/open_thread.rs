//! `open_thread` (spec/features/assistant/5-prepared-threads.md): an agent opens a thread in its
//! own workspace that holds its question and waits for the person. It starts no run, messages
//! nobody and shows no card.

use crate::delegation::{REPORT_SOURCE_PREFIX, SCHEDULE_RUN_SOURCE};
use crate::outside_action_confirm::SYSTEM_RUN_PREFIX;
use crate::session::ToolCatalogEntry;
use crate::workflow::SqliteWorkflowStore;

/// The host tool's name, and its adapter id.
pub const TOOL: &str = "open_thread";
/// The tool that the agent's rules must name, with `allow` (TM-R501).
const TARGET: &str = "builtin:open_thread";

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

/// TM-R500: whether the session's run is offered the tool. What can't be read offers nothing.
pub fn may_use(store: &SqliteWorkflowStore, session_id: &str) -> bool {
    may_open(store, session_id).is_some()
}

/// A run that may open a thread, and where it works.
struct Opener {
    run_id: String,
    /// The person the run works for.
    owner: String,
    space_id: String,
    /// The opening chat.
    thread_id: String,
}

/// TM-R501, from VAM's own records and never from the call. Asked when the tool is offered and
/// again at each call. `None` when any part doesn't hold or can't be read.
fn may_open(store: &SqliteWorkflowStore, session_id: &str) -> Option<Opener> {
    let run_id = store.find_run_id_for_session(session_id).ok()??;
    // The rule of the agent version that the run uses.
    let loaded = crate::policy_legacy::load_session_agent(store, session_id, None).ok()?;
    let agent = loaded.agent?;
    if !crate::chores::offers(agent.permissions.as_ref(), TARGET) {
        return None;
    }
    // The person's own run, their schedule's, or the report of a hand-off. A source that isn't
    // one of these is refused, also one that doesn't exist yet. A page button's run has no
    // source either.
    let source = store.run_source(&run_id).ok()?.unwrap_or_default();
    let may_come_from = source.is_empty()
        || source == SCHEDULE_RUN_SOURCE
        || source.starts_with(REPORT_SOURCE_PREFIX);
    if !may_come_from || run_id.starts_with(SYSTEM_RUN_PREFIX) {
        return None;
    }
    if !matches!(store.run_shared_app_id(&run_id), Ok(None)) {
        return None;
    }
    // The person may still start runs, and no App key started this one.
    let owner = crate::delegation::run_person(store, &run_id).ok()?.owner;
    let owner = crate::owner::resolved_owner(&owner).to_string();
    let spec = loaded.run_spec?;
    let space_id = spec.space_id.trim().to_string();
    let thread_id = spec.thread_id.trim().to_string();
    if thread_id.is_empty() {
        return None;
    }
    // Nor a shared App's workspace.
    let space = store.get_space(&owner, &space_id).ok()?;
    if shared_app_space(store, space.app_id.as_deref()) != Some(false) {
        return None;
    }
    Some(Opener {
        run_id,
        owner,
        space_id,
        thread_id,
    })
}

/// Whether a workspace of this App is a shared App's; `None` when that can't be read.
fn shared_app_space(store: &SqliteWorkflowStore, app_id: Option<&str>) -> Option<bool> {
    let Some(app_id) = app_id else {
        return Some(false);
    };
    let connection = store.connection.lock().ok()?;
    let kind: String = connection
        .query_row("SELECT kind FROM apps WHERE app_id = ?1", [app_id], |row| {
            row.get(0)
        })
        .ok()?;
    Some(kind == "shared")
}

#[cfg(test)]
mod tests;
