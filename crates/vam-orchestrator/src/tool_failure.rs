//! Why a tool call was not carried out: a refusal the model can act on, or a fault of VAM's own
//! (TU-R300, TU-R303, TU-R307).
//!
//! A refusal keeps its words. A fault's words go to the host log only; the guest gets a code and
//! one of the fixed sentences below, and chooses what the model reads from the code.

use vam_spec::v1::{ErrorStatus, ExecuteHostToolResponse};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// `NOT_FOUND`: the tool is not in the run's catalog.
pub(crate) const NOT_FOUND: i32 = 5;
/// `FAILED_PRECONDITION`: VAM failed, and the call provably never left.
pub(crate) const UNSENT: i32 = 9;
/// `INTERNAL`: VAM failed. In the run step the call may have gone through.
pub(crate) const FAULT: i32 = 13;

/// The words of a fault in the security check. Nothing about sending: a call that is picked up
/// again may have left before.
const CHECK_FAULT: &str = "VAM failed while checking this call. This is not a permission problem.";
/// The words of a fault in the run step.
const RUN_FAULT: &str =
    "VAM failed while running this tool. It may have gone through. Check before you try again.";
/// The words of a fault in the run step of a call that never left.
const RUN_UNSENT: &str =
    "VAM could not run this tool. Nothing was sent. This is not a permission problem.";
/// What the journal keeps of a fault. A replay shows it to the model, so it promises nothing.
pub(crate) const JOURNAL_DETAIL: &str = "VAM failed";

/// Ends the error of a service that gave no clear answer (TU-R305).
pub(crate) const CHECK_FIRST: &str = "It may have gone through. Check before you try again.";

/// Why VAM did not carry out a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolFailure {
    /// A real refusal or a bad input, in words for the model.
    Refused(String),
    /// VAM could not read, write or build something it needs. The words are for the host log and
    /// the decision's record.
    Fault(String),
}

impl ToolFailure {
    pub fn refused(words: impl Into<String>) -> Self {
        Self::Refused(words.into())
    }

    pub fn fault(words: impl std::fmt::Display) -> Self {
        Self::Fault(words.to_string())
    }

    pub fn is_fault(&self) -> bool {
        matches!(self, Self::Fault(_))
    }

    /// The same failure with other words around it.
    pub fn map(self, words: impl FnOnce(String) -> String) -> Self {
        match self {
            Self::Refused(text) => Self::Refused(words(text)),
            Self::Fault(text) => Self::Fault(words(text)),
        }
    }
}

impl std::ops::Deref for ToolFailure {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            Self::Refused(words) | Self::Fault(words) => words,
        }
    }
}

impl std::fmt::Display for ToolFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self)
    }
}

impl From<String> for ToolFailure {
    fn from(words: String) -> Self {
        Self::Refused(words)
    }
}

impl From<&str> for ToolFailure {
    fn from(words: &str) -> Self {
        Self::Refused(words.to_string())
    }
}

/// Storage, corrupt rows and I/O are faults; everything else is an answer about the call.
impl From<OrchestratorError> for ToolFailure {
    fn from(err: OrchestratorError) -> Self {
        if err.is_host_fault() {
            Self::fault(err)
        } else {
            Self::Refused(err.to_string())
        }
    }
}

/// The harness switches of a run, from its stored spec. `None`: the run has no spec, or its
/// harness is not valid, so every switch is off.
pub(crate) fn run_harness(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Result<Option<vam_spec::harness::Harness>, ToolFailure> {
    let unreadable = |e: &dyn std::fmt::Display| {
        ToolFailure::fault(format!("the run's switches can't be read: {e}"))
    };
    let spec_json = match store.get_run_spec_context(run_id) {
        Ok((spec_json, _, _)) => spec_json,
        Err(OrchestratorError::NotFound(_)) => None,
        Err(e) => return Err(unreadable(&e)),
    };
    let Some(spec_json) = spec_json else {
        return Ok(None);
    };
    let spec: vam_spec::v1::RunSpec =
        vam_spec::encoding::json_to_proto("vam.v1.RunSpec", &spec_json)
            .map_err(|e| unreadable(&e))?;
    Ok(vam_spec::harness::Harness::from_inputs(spec.inputs.as_ref()).ok())
}

/// The agent a session's run is pinned to, `None` when it has none that may be loaded.
pub(crate) fn session_agent(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<Option<vam_spec::v1::AgentSpec>, ToolFailure> {
    match crate::policy_legacy::load_session_agent(store, session_id, None) {
        Ok(session) => Ok(session.agent),
        Err(e) if e.is_host_fault() => Err(ToolFailure::fault(e)),
        Err(_) => Ok(None),
    }
}

fn status(code: i32, message: &str) -> ErrorStatus {
    ErrorStatus {
        code,
        message: message.to_string(),
        details: vec![],
        retryable: false,
    }
}

/// The answer of the security check to a fault. `why` goes to the host log only.
pub(crate) fn check_fault(tool: &str, why: &str) -> ErrorStatus {
    tracing::error!(tool, "the security check failed: {why}");
    status(FAULT, CHECK_FAULT)
}

/// The answer of the security check to a call that names another call's id: it goes nowhere.
pub(crate) fn check_unsent(tool: &str, why: &str) -> ErrorStatus {
    tracing::error!(tool, "the security check stopped the call: {why}");
    status(UNSENT, CHECK_FAULT)
}

/// The answer to a tool the run does not have.
pub(crate) fn not_in_catalog(tool: &str) -> ErrorStatus {
    if tool == crate::use_app::TOOL {
        return status(NOT_FOUND, &crate::use_app::not_here());
    }
    status(NOT_FOUND, &format!("Tool '{tool}' isn't available here."))
}

/// The answer of the run step to a fault. `why` goes to the host log only. The one place that
/// answers the guest turns it into [`UNSENT`] when the journal proves it ([`settle_code`]).
pub(crate) fn run_fault(tool: &str, why: &str) -> ExecuteHostToolResponse {
    tracing::error!(tool, "the run step failed: {why}");
    error_response(status(FAULT, RUN_FAULT))
}

pub(crate) fn error_response(error: ErrorStatus) -> ExecuteHostToolResponse {
    ExecuteHostToolResponse {
        error: Some(error),
        ..Default::default()
    }
}

/// Whether a response is a fault of VAM's own.
pub(crate) fn is_run_fault(response: &ExecuteHostToolResponse) -> bool {
    response
        .error
        .as_ref()
        .is_some_and(|e| e.code == FAULT || e.code == UNSENT)
}

/// Whether the journal proves that this call never left: its row can be read, is `intended` and
/// was never tried. A row can go back to `intended` after a send, so the state alone proves
/// nothing, and neither does the row of a tool that is never marked as sent.
fn proven_unsent(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    call_id: &str,
    tool: &str,
    args_digest: &str,
) -> bool {
    let marked = |name: &str| !crate::effect_path::works_without_a_sent_mark(name);
    !run_id.is_empty()
        && !call_id.is_empty()
        && marked(tool)
        && !matches!(
            store.get_tool(session_id, tool),
            Ok(Some(entry)) if !marked(&entry.entrypoint)
        )
        && matches!(
            store.effect_get(run_id, call_id),
            Ok(Some(row)) if row.state == crate::effect_store::EffectState::Intended
                && row.attempts == 0
                && row.tool == tool
                && row.args_digest == args_digest
        )
}

/// Decides, for every fault of the run step, between "nothing was sent" and "it may have gone
/// through" (TU-R303). Called before the journal row is settled.
pub(crate) fn settle_code(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    call_id: &str,
    tool: &str,
    args_digest: &str,
    response: &mut ExecuteHostToolResponse,
) {
    if let Some(error) = response.error.as_mut().filter(|e| e.code == FAULT) {
        if proven_unsent(store, session_id, run_id, call_id, tool, args_digest) {
            *error = status(UNSENT, RUN_UNSENT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool's rule that can't be read is a fault; only a rule that was read says no.
    #[test]
    fn an_unreadable_agent_or_switch_is_not_a_no() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        assert_eq!(
            run_harness(&store, "no-such-run").map(|h| h.is_some()),
            Ok(false)
        );
        assert_eq!(
            crate::delegation::session_opted_in(&store, "none"),
            Ok(false)
        );
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE sessions; DROP TABLE runs;")
            .unwrap();
        assert!(run_harness(&store, "r").is_err_and(|e| e.is_fault()));
        for offered in [
            crate::delegation::session_opted_in(&store, "s"),
            crate::ask_person::session_opted_in(&store, "s"),
            crate::notifications_tool::session_opted_in(&store, "s"),
            crate::request_reply::session_opted_in(&store, "s", crate::request_reply::Tool::Reply),
        ] {
            assert!(offered.is_err_and(|e| e.is_fault()));
        }
    }
}
