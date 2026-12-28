//! Sharing a fact to About you: the list every agent of one person reads (ME-R307 to R309).
//!
//! This is a security boundary: a wrong "yes" shares a person's words with all their agents,
//! unasked. A share asks on its own card, whatever the policy says short of a deny, and no saved
//! choice answers it. Whatever cannot be told refuses the call.

use serde_json::Value;
use vam_security::DecisionOutcome;
use vam_spec::v1::{CallerContext, ResourceId, ToolIntentRequest};

use super::{lease_attempt_key, unix_timestamp, Gated, SessionSecurityContext};
use super::{NO_LEASE, REMEMBER_ENTRYPOINT};
use crate::session::ToolCatalogEntry;
use crate::tool_failure::ToolFailure;
use crate::workflow::SqliteWorkflowStore;

/// The scope as the memory service reads it, after trimming.
const SCOPE: &str = "about_you";
/// The reason on a share card. No other card carries it.
pub(crate) const LOCKED_REASON: &str = "a fact for all your agents is confirmed each time";

/// The call is the memory broker's `remember` and names About you: it has a `text`, and a
/// `scope` that reads as `about_you`, trimmed as the service trims it. The catalog entry's
/// adapter id is matched, never the bare name.
pub(crate) fn names_about_you(entry: &ToolCatalogEntry, args: &Value) -> bool {
    entry.entrypoint == REMEMBER_ENTRYPOINT
        && args.get("text").is_some_and(|text| !text.is_null())
        && args
            .get("scope")
            .and_then(Value::as_str)
            .is_some_and(|scope| scope.trim() == SCOPE)
}

/// What a call is, as far as sharing goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Share {
    /// No share that asks: another call, or a share where no person is present or in a shared
    /// App, which the memory service refuses (ME-R309).
    No,
    /// A share that asks the person, in the session's own run `run_id`.
    Asks { run_id: String },
    /// A share of which it cannot be told whether it asks: the call does not run.
    CantTell(ToolFailure),
}

/// The one decision of what a share is. `lease_run` is the run the call names, which is the
/// guest's word: it has to be the session's own, the one the answers below are read for.
pub(crate) fn share_of(
    store: &SqliteWorkflowStore,
    session_id: &str,
    lease_run: &str,
    entry: &ToolCatalogEntry,
    args: &Value,
) -> Share {
    if !names_about_you(entry, args) {
        return Share::No;
    }
    let told = own_run(store, session_id, lease_run).and_then(|run_id| {
        let person = read_person(store, &run_id)?.is_present();
        Ok((run_id, person))
    });
    match told {
        Ok((run_id, true)) => Share::Asks { run_id },
        Ok((_, false)) => Share::No,
        Err(failure) => Share::CantTell(failure),
    }
}

/// The run bound to the session, which the call has to name.
fn own_run(
    store: &SqliteWorkflowStore,
    session_id: &str,
    lease_run: &str,
) -> Result<String, ToolFailure> {
    let bound = store
        .find_run_id_for_session(session_id)
        .map_err(|e| ToolFailure::fault(format!("the session's run could not be read: {e}")))?;
    match bound {
        Some(run_id) if run_id == lease_run => Ok(run_id),
        _ => Err(ToolFailure::refused(
            "a fact for all your agents is only saved by the run of this session",
        )),
    }
}

/// What the run's rows say about a person being there.
struct Person {
    source: String,
    shared_app: Option<String>,
}

impl Person {
    /// No source (`broker:<id>` for a triggered run) and no shared App.
    fn is_present(&self) -> bool {
        self.source.is_empty() && self.shared_app.is_none()
    }
}

/// Read strictly, from the rows the caller stamp reads: a failed read is an error, never "a
/// person is present".
fn read_person(store: &SqliteWorkflowStore, run_id: &str) -> Result<Person, ToolFailure> {
    let unread =
        |e: crate::error::OrchestratorError| ToolFailure::fault(format!("run not read: {e}"));
    Ok(Person {
        source: store
            .run_source(run_id)
            .map_err(unread)?
            .unwrap_or_default(),
        shared_app: store.run_shared_app_id(run_id).map_err(unread)?,
    })
}

/// Before a share is sent: the service judges "a person is present" from the stamp, so the stamp
/// of this call takes the values the card was decided on, read as strictly. The stamp of any
/// other call is left as it is.
pub(crate) fn stamp_share(
    store: &SqliteWorkflowStore,
    session_id: &str,
    lease_run: &str,
    entry: &ToolCatalogEntry,
    args: &Value,
    caller: &mut CallerContext,
) -> Result<(), ToolFailure> {
    if !names_about_you(entry, args) {
        return Ok(());
    }
    let run_id = own_run(store, session_id, lease_run)?;
    let person = read_person(store, &run_id)?;
    caller.run_source = person.source;
    caller.app_id = person.shared_app.unwrap_or_default();
    Ok(())
}

/// The text of a custom card, the words quoted as JSON.
fn message(text: &str) -> String {
    format!(
        "Share this fact with all your agents?\n{}",
        Value::String(text.to_string())
    )
}

impl SessionSecurityContext {
    /// A share (ME-R307): the call waits for the person on its own card, with no field to edit
    /// and no "Always". Runs only on an allowed outcome, so it never allows what Cedar refused.
    pub(crate) fn gate_share(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        share: Share,
        args: &Value,
        args_digest: &str,
        allowed: DecisionOutcome,
    ) -> Gated {
        match share {
            Share::No => return Ok(allowed),
            Share::CantTell(failure) => return Err(failure),
            Share::Asks { .. } => {}
        }
        let tool = request.tool_name.as_str();
        let Some(text) = args.get("text").and_then(Value::as_str) else {
            return Err(ToolFailure::refused(format!(
                "{tool}: `text` must be a string"
            )));
        };
        let Some(key) = lease_attempt_key(request.lease.as_ref()) else {
            return Err(ToolFailure::fault(NO_LEASE));
        };
        let approval = crate::hitl::StartPlaybookApproval {
            // No field can be edited: the person allows exactly these arguments.
            amendable_schema: serde_json::json!({}),
            message: message(text),
            locked_reason: Some(LOCKED_REASON.to_string()),
        };
        let request_id = self.allocate_hitl_request_id();
        let timeout_secs = store
            .tool_hitl_timeout_secs()
            .unwrap_or(crate::allowed_models::DEFAULT_TOOL_HITL_TIMEOUT_SECS);
        let expires_at = unix_timestamp().saturating_add(timeout_secs);
        store
            .register_hitl_suspend_custom(
                &key,
                &self.session_id,
                &ResourceId {
                    urn: request_id.clone(),
                },
                tool,
                &args.to_string(),
                args_digest,
                Some(expires_at),
                Some(&approval),
            )
            .map_err(|e| ToolFailure::fault(format!("failed to register HITL suspend: {e}")))?;
        Ok(DecisionOutcome::Suspend {
            approval_request_id: request_id,
            diagnostic_message: format!("{tool} to about_you needs the user's confirmation"),
        })
    }
}

#[cfg(test)]
mod tests;
