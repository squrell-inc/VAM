//! Sharing a fact to About you: the list every agent of one person reads (ME-R307 to R309).
//!
//! This is a security boundary: a wrong "yes" shares a person's words with all their agents,
//! unasked. A share asks on its own card, whatever the policy says short of a deny, and no saved
//! choice answers it. Whatever cannot be told refuses the call.

use prost_types::Struct;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use vam_security::DecisionOutcome;
use vam_spec::v1::{CallerContext, ResourceId, ToolIntentRequest};

use super::{lease_attempt_key, unix_timestamp, Gated, SessionSecurityContext};
use super::{NO_LEASE, REMEMBER_ENTRYPOINT};
use crate::session::ToolCatalogEntry;
use crate::tool_failure::ToolFailure;
use crate::workflow::SqliteWorkflowStore;

/// The scope as the memory service reads it, after trimming.
pub(crate) const SCOPE: &str = "about_you";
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

/// The approvals that may answer a share: share cards of this run that a person allowed as they
/// were asked. Never another card's approval, and never an edited one. `?1` is the run, `?2` the
/// tool and `?3` [`LOCKED_REASON`].
const ALLOWED: &str = "run_id = ?1 AND tool_name = ?2 AND locked_reason = ?3 \
                       AND kind = 'tool_call' AND decision = 'APPROVED'";

/// Uses up the Allow of a share card for exactly these arguments, if this run has one (ME-R317).
/// `true`: the call runs. The call that used an Allow passes again under its own call id, so that
/// a restart between this check and the send does not ask twice; once the call was sent, the
/// effect journal answers it and this is not asked. A call with no id passes once.
fn use_allow(
    store: &SqliteWorkflowStore,
    run_id: &str,
    tool: &str,
    args_digest: &str,
    call_id: &str,
) -> Result<bool, ToolFailure> {
    let fault = |why: &dyn std::fmt::Display| {
        ToolFailure::fault(format!("the share's approval could not be used: {why}"))
    };
    let connection = store.connection.lock().map_err(|e| fault(&e))?;
    let find = |used: &str| {
        connection
            .query_row(
                &format!(
                    "SELECT request_id FROM approvals \
                     WHERE {ALLOWED} AND args_digest = ?4 AND {used} LIMIT 1"
                ),
                params![run_id, tool, LOCKED_REASON, args_digest, call_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| fault(&e))
    };
    if !call_id.is_empty() && find("share_used_by = ?5")?.is_some() {
        return Ok(true);
    }
    // `?5` is named so that both reads take the same parameters.
    let Some(request_id) = find("share_used_by IS NULL AND ?5 IS NOT NULL")? else {
        return Ok(false);
    };
    let used = connection
        .execute(
            "UPDATE approvals SET share_used_by = ?2 \
             WHERE request_id = ?1 AND share_used_by IS NULL",
            params![request_id, call_id],
        )
        .map_err(|e| fault(&e))?;
    if used != 1 {
        return Err(fault(&"it was not marked as used"));
    }
    tracing::info!(run_id, request_id, "an allowed share runs");
    Ok(true)
}

/// Uses up the one retry that an allowed share covers (ME-R308), if this call is one. It is used
/// up like an Allow: the call that used it passes again under its own call id, and a call with no
/// id passes once.
fn use_retry(
    store: &SqliteWorkflowStore,
    run_id: &str,
    tool: &str,
    args: &Value,
    args_digest: &str,
    call_id: &str,
) -> Result<bool, ToolFailure> {
    let fault = |why: &dyn std::fmt::Display| {
        ToolFailure::fault(format!("the share's retry could not be used: {why}"))
    };
    let used_by = serde_json::json!([call_id, args_digest]).to_string();
    let connection = store.connection.lock().map_err(|e| fault(&e))?;
    if !call_id.is_empty() {
        let again: i64 = connection
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM approvals WHERE {ALLOWED} AND share_retried_by = ?4"
                ),
                params![run_id, tool, LOCKED_REASON, used_by],
                |row| row.get(0),
            )
            .map_err(|e| fault(&e))?;
        if again > 0 {
            return Ok(true);
        }
    }
    let open: Vec<(String, String, String)> = connection
        .prepare(&format!(
            "SELECT request_id, requested_args_json, share_covers FROM approvals \
             WHERE {ALLOWED} AND share_covers IS NOT NULL AND share_retried_by IS NULL"
        ))
        .and_then(|mut statement| {
            statement
                .query_map(params![run_id, tool, LOCKED_REASON], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect()
        })
        .map_err(|e| fault(&e))?;
    let Some((request_id, ..)) = open.into_iter().find(|(_, approved, ids)| {
        // A row that does not read covers nothing.
        match (
            serde_json::from_str(approved),
            serde_json::from_str::<Vec<String>>(ids),
        ) {
            (Ok(approved), Ok(ids)) => covers(&approved, &ids, args),
            _ => false,
        }
    }) else {
        return Ok(false);
    };
    let used = connection
        .execute(
            "UPDATE approvals SET share_retried_by = ?2 \
             WHERE request_id = ?1 AND share_retried_by IS NULL",
            params![request_id, used_by],
        )
        .map_err(|e| fault(&e))?;
    if used != 1 {
        return Err(fault(&"it was not marked as used"));
    }
    tracing::info!(run_id, request_id, "the retry of an allowed share runs");
    Ok(true)
}

/// `retry` is the retry of the allowed `approved`: text, category, scope and pin are the same (a
/// missing `pin` is not `false`), and it adds either `keep_both: true` or a `replaces` with one of
/// `ids`. Nothing else, and not both.
fn covers(approved: &Value, ids: &[String], retry: &Value) -> bool {
    const SAME: [&str; 4] = ["text", "category", "scope", "pin"];
    let Some(fields) = retry.as_object() else {
        return false;
    };
    if !fields
        .keys()
        .all(|k| SAME.contains(&k.as_str()) || k == "keep_both" || k == "replaces")
        || SAME.iter().any(|k| approved.get(k) != retry.get(k))
    {
        return false;
    }
    let keep_both = fields.get("keep_both").filter(|v| !v.is_null());
    match fields.get("replaces").filter(|v| !v.is_null()) {
        None => keep_both == Some(&Value::Bool(true)),
        Some(old) => {
            matches!(keep_both, None | Some(Value::Bool(false)))
                && old
                    .as_str()
                    .is_some_and(|old| ids.iter().any(|id| id == old))
        }
    }
}

/// The memory service answered a `remember` call that the host sent. When that call ran on the
/// Allow of a share card, neither replaced nor kept both, and was answered `memory_similar:`, the
/// ids the answer names are kept on the approval, for the one retry (ME-R308). A note that cannot
/// be written leaves the retry to ask.
pub(crate) fn note_answer(
    store: &SqliteWorkflowStore,
    run_id: &str,
    tool: &str,
    args: &Struct,
    call_id: &str,
    answer: &Value,
) {
    let Some(text) = answer.get("result").and_then(Value::as_str) else {
        return;
    };
    if call_id.is_empty() || !text.starts_with("memory_similar:") {
        return;
    }
    let (Ok(sent), Ok(digest)) = (
        vam_spec::canonical_args_json(Some(args)),
        vam_spec::canonical_args_digest(Some(args)),
    ) else {
        return;
    };
    let absent = |name: &str| matches!(sent.get(name), None | Some(Value::Null));
    let keeps_both = !absent("keep_both") && sent.get("keep_both") != Some(&Value::Bool(false));
    if !absent("replaces") || keeps_both {
        return;
    }
    let ids = serde_json::json!(ids_named(text)).to_string();
    let noted = store.connection.lock().map(|connection| {
        connection.execute(
            &format!(
                "UPDATE approvals SET share_covers = ?5 \
                 WHERE {ALLOWED} AND args_digest = ?4 AND share_used_by = ?6"
            ),
            params![run_id, tool, LOCKED_REASON, digest, ids, call_id],
        )
    });
    if !matches!(noted, Ok(Ok(_))) {
        tracing::warn!(run_id, "the answer to a share was not noted");
    }
}

/// The ids of a `memory_similar:` answer, read only from the head of its lines `- f_<id> (`. The
/// quoted texts after the head are never read: they are stored words.
fn ids_named(answer: &str) -> Vec<&str> {
    answer
        .split('\n')
        .filter_map(|line| {
            let (id, rest) = line.strip_prefix("- ")?.split_once(' ')?;
            let ulid = id.strip_prefix("f_")?;
            (ulid.len() == 26
                && ulid.bytes().all(|b| b.is_ascii_alphanumeric())
                && rest.starts_with('('))
            .then_some(id)
        })
        .collect()
}

/// `text` as a JSON string, with the characters that JSON leaves alone and that break or turn a
/// line, or that do not show at all, escaped too. The words cannot pass for words of the card,
/// and nothing in them is unseen.
fn quoted(text: &str) -> String {
    let json = Value::String(text.to_string()).to_string();
    let mut out = String::with_capacity(json.len());
    let mut previous = ' ';
    for c in json.chars() {
        // Scripts and emoji need these, one after a letter or sign. A row of them is hidden text.
        let row = joins(c) && joins(previous) && !(previous == '\u{fe0f}' && c == '\u{200d}');
        previous = c;
        if row || breaks_turns_or_hides(c) {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The joiners and the two selectors between a sign's text and emoji form.
fn joins(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}')
}

fn breaks_turns_or_hides(c: char) -> bool {
    matches!(
        c,
        // DEL and the C1 controls, NEL (U+0085) among them.
        '\u{7f}'..='\u{9f}'
        // The line and paragraph separators.
        | '\u{2028}' | '\u{2029}'
        // The direction marks, embeddings, overrides and isolates.
        | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{206f}'
        // Characters that take no room on the screen, the tag characters among them.
        | '\u{ad}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}' | '\u{2060}'..='\u{2064}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0d}' | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}'
    )
}

/// The share card: the exact words, who will see them, what else the call does, and, after flagged
/// text, that the run read it: this card is then the only one of the call (ME-R308).
fn message(text: &str, args: &Value, flagged: bool) -> String {
    let mut lines = vec![
        "Share this fact with all your agents?".to_string(),
        quoted(text),
        "All your agents that may use memory will see these words.".to_string(),
    ];
    match args.get("pin") {
        Some(Value::Bool(true)) => {
            lines.push("It will be in view at the start of every chat.".to_string())
        }
        None | Some(Value::Null) => lines.push("A pin on an earlier copy of it stays.".to_string()),
        Some(_) => {}
    }
    if args.get("replaces").is_some_and(|old| !old.is_null()) {
        lines.push("It takes the place of a saved fact.".to_string());
    }
    if flagged {
        lines.push("This run read web or tool text the security scan flagged.".to_string());
    }
    lines.join("\n")
}

impl SessionSecurityContext {
    /// A share (ME-R307): the call runs on an unused Allow of a share card for these arguments,
    /// or as the one retry of an allowed share while the run has read no flagged text and no
    /// `askEveryTime` rule holds (ME-R308). Otherwise it waits for the person on such a card, with
    /// no field to edit and no "Always".
    /// A grant or a pass does not say which card gave it, so neither is counted. Runs only on an
    /// allowed outcome, so it never allows what Cedar refused.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn gate_share(
        &self,
        store: &SqliteWorkflowStore,
        request: &ToolIntentRequest,
        share: Share,
        args: &Value,
        args_digest: &str,
        allowed: DecisionOutcome,
        refuse_park: Option<&str>,
    ) -> Gated {
        let run_id = match share {
            Share::No => return Ok(allowed),
            Share::CantTell(failure) => return Err(failure),
            Share::Asks { run_id } => run_id,
        };
        let tool = request.tool_name.as_str();
        if use_allow(store, &run_id, tool, args_digest, &request.call_id)? {
            return Ok(allowed);
        }
        let flagged = crate::host_tools::run_untrusted_seen(store, &run_id);
        if !flagged
            && !crate::choice_use::every_time(store, &self.session_id, tool)
            && use_retry(store, &run_id, tool, args, args_digest, &request.call_id)?
        {
            return Ok(allowed);
        }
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
            message: message(text, args, flagged),
            locked_reason: Some(LOCKED_REASON.to_string()),
        };
        // An App that denies approvals never parks a call for a person (AS-R28).
        if let Some(why) = refuse_park {
            return Ok(DecisionOutcome::Deny {
                diagnostic_message: why.to_string(),
                matching_policies: vec![vam_security::app_limit::APP_SWITCH_POLICY_ID.to_string()],
            });
        }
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
