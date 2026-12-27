//! `open_thread` (spec/features/assistant/5-prepared-threads.md): an agent opens a thread in its
//! own workspace that holds its question and waits for the person. It starts no run, messages
//! nobody and shows no card.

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
    crate::policy_legacy::load_session_agent(store, session_id, None)
        .ok()
        .and_then(|loaded| loaded.agent)
        .is_some_and(|agent| crate::chores::offers(agent.permissions.as_ref(), TARGET))
}

#[cfg(test)]
mod tests;
