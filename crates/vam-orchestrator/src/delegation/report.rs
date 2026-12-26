//! Report back (PA-3.8; PA-R220 report part, R224 to R227, R230, owner decisions 7, 12, 15).
//!
//! When a child ends in any state, or is recorded `not_started`, one report task is queued on
//! the asking thread: a PENDING run with `runs.source = report:<childRunId>`, as the same person
//! (the delegation's caller copy, owner decision 14) and the parent Space's agent. The report is
//! queued in the same store step that sets `reported_at`, conditionally, so each child reports
//! exactly once whoever gets there first: the end write, the receipt's issue, or the sweeper at
//! start and on each receipt sweep (PA-R225).
//!
//! A report waits for the child's receipt, so it can name its digest; with no receipt (no node
//! keys) it goes once the child has been ended for a minute, as `run.finished` does, without a
//! digest. Nothing sleeps: the due time is a condition each sweep reads again.
//!
//! The report's user message fences the child's reply, which the host did not check, in
//! `<vam:report ...>`: the opening tag's attributes are host values only, and any text inside
//! that could open or close a `vam` tag is neutralised, so a child cannot end or forge the fence.
//! A report that cannot be delivered (the parent Space is gone, the person may no longer use the
//! assistant) starts nothing: the delegation is marked reported and the child run gets the
//! outbox event `vam.v1.delegation.report_undelivered` (PA-R230).

use std::collections::{HashMap, HashSet};

use prost_types::value::Kind;
use prost_types::{Struct, Value};
use rusqlite::{params, OptionalExtension};

use super::{
    agent_usable, on_run_state, row_from, DelegationRow, COLUMNS, DELEGATE_SOURCE_PREFIX,
    REASON_NO_ACCESS, REASON_SPACE_GONE, REASON_START_FAILED, REPORT_SOURCE_PREFIX, STATE_DONE,
    STATE_FAILED, STATE_NOT_STARTED,
};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The outbox event on the child run of a report that could not be delivered (PA-R230).
pub const REPORT_UNDELIVERED_EVENT: &str = "vam.v1.delegation.report_undelivered";
/// How long a report waits for a receipt that cannot be signed (`receipt.rs`, as `run.finished`).
pub const NO_RECEIPT_GRACE_SECS: i64 = 60;
/// The cap on the child's reply inside the fence (PA-R226).
pub const MAX_REPLY_BYTES: u64 = 8 * 1024;
/// Report outcomes (owner decision 15).
pub const OUTCOME_SUCCEEDED: &str = "succeeded";
pub const OUTCOME_FAILED: &str = "failed";
pub const OUTCOME_NOT_STARTED: &str = "not_started";
/// What the fence calls the reply: the host relays it, it does not vouch for it.
pub const NOT_CHECKED: &str = "not checked by VAM";

/// The report outcome of a delegation state; `None` while the child has not ended.
pub fn outcome_of(state: &str) -> Option<&'static str> {
    match state {
        STATE_DONE => Some(OUTCOME_SUCCEEDED),
        STATE_FAILED => Some(OUTCOME_FAILED),
        STATE_NOT_STARTED => Some(OUTCOME_NOT_STARTED),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// The report message (PA-R226)
// ---------------------------------------------------------------------------------------------

/// What one report says. The first four are host values; `title` came from the assistant's
/// call and `reply` from the child, so both are neutralised before they enter the fence.
#[derive(Debug, Clone, Default)]
pub struct ReportFacts {
    pub agent_urn: String,
    pub outcome: &'static str,
    pub child_run_id: String,
    pub receipt_digest: Option<String>,
    pub title: String,
    /// Short host reason (owner decision 15), empty for a success.
    pub reason: String,
    pub allowed: u32,
    pub denied: u32,
    pub reply: String,
}

/// The report task's user message: `<vam:report agent outcome run receipt>`, then the asked
/// title, the host reason, the child's approval counts and its final reply (neutralised, then
/// capped at 8 KiB with a cut note), labelled as not checked by VAM.
pub fn report_message(f: &ReportFacts) -> String {
    let reply = crate::host_tools::cap_output_noted(&neutralise(&f.reply), MAX_REPLY_BYTES);
    let mut out = format!(
        "<vam:report agent=\"{}\" outcome=\"{}\" run=\"{}\" receipt=\"{}\">\n",
        attr(&f.agent_urn),
        attr(f.outcome),
        attr(&f.child_run_id),
        attr(f.receipt_digest.as_deref().unwrap_or("")),
    );
    out.push_str(&format!("Title: {}\n", neutralise(&one_line(&f.title))));
    if !f.reason.trim().is_empty() {
        out.push_str(&format!("Reason: {}\n", neutralise(&one_line(&f.reason))));
    }
    out.push_str(&format!(
        "Approvals: {} allowed, {} denied\n",
        f.allowed, f.denied
    ));
    out.push_str(&format!("Final reply ({NOT_CHECKED}):\n"));
    if reply.trim().is_empty() {
        out.push_str("(no reply)\n");
    } else {
        out.push_str(&reply);
        if !reply.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str("</vam:report>");
    out
}

/// The inverse of [`report_message`], for a prompt of one report or several joined by a blank
/// line: each one's `agent` attribute and the child's reply as written there (no escaping
/// undone, without the note of a cut), `None` when it had none. `None` for the whole prompt when
/// any part of it does not parse. A reply can't end its own frame: it went in neutralised.
pub(crate) fn report_replies(prompt: &str) -> Option<Vec<(&str, Option<&str>)>> {
    let mut rest = prompt;
    let mut replies = Vec::new();
    loop {
        let (head, body) = rest
            .strip_prefix("<vam:report agent=\"")?
            .split_once("\">\n")?;
        let mut attrs = head.split("\" ");
        let agent = attrs.next()?;
        for name in ["outcome=\"", "run=\"", "receipt=\""] {
            attrs.next()?.strip_prefix(name)?;
        }
        if attrs.next().is_some() || head.contains('\n') {
            return None;
        }
        let (body, after) = body.split_once("\n</vam:report>")?;
        let (_title, mut body) = body.strip_prefix("Title: ")?.split_once('\n')?;
        if let Some(reason) = body.strip_prefix("Reason: ") {
            body = reason.split_once('\n')?.1;
        }
        let (counts, body) = body.strip_prefix("Approvals: ")?.split_once('\n')?;
        let (allowed, denied) = counts.strip_suffix(" denied")?.split_once(" allowed, ")?;
        allowed.parse::<u32>().ok()?;
        denied.parse::<u32>().ok()?;
        let reply = body
            .strip_prefix("Final reply (")?
            .strip_prefix(NOT_CHECKED)?
            .strip_prefix("):\n")?;
        replies.push((
            agent,
            (reply != "(no reply)").then(|| without_cut_note(reply)),
        ));
        if after.is_empty() {
            return Some(replies);
        }
        rest = after.strip_prefix("\n\n")?;
    }
}

/// `reply` without the line [`crate::host_tools::cap_output_noted`] ends a cut one with.
fn without_cut_note(reply: &str) -> &str {
    reply
        .rsplit_once("\n[truncated: kept ")
        .filter(|(kept, note)| {
            note.strip_suffix(" bytes]")
                .and_then(|n| n.split_once(" of "))
                .is_some_and(|(len, of)| {
                    len.parse() == Ok(kept.len())
                        && of.parse::<u64>().is_ok_and(|of| of > MAX_REPLY_BYTES)
                })
        })
        .map_or(reply, |(kept, _)| kept)
}

/// An attribute value: host text only, still escaped so no value can end the tag.
pub(crate) fn attr(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// One line: control characters (newlines included) become spaces.
pub(crate) fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// A character a reader could take for `<`.
fn is_lt(c: char) -> bool {
    matches!(
        c,
        '<' | '\u{FF1C}' | '\u{FE64}' | '\u{2039}' | '\u{3008}' | '\u{27E8}' | '\u{2329}'
    )
}

/// Characters a reader skips inside a tag token: spaces and invisible ones.
fn is_filler(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}' | '\u{00AD}'
        )
}

/// Whether the text after a `<` opens or closes a `vam` tag: fillers, an optional slash,
/// then `vam` in any case, with fillers allowed anywhere in the token (`v\u{200B}am` reads as
/// `vam`).
fn opens_vam_tag(rest: &[char]) -> bool {
    let mut it = rest
        .iter()
        .copied()
        .skip_while(|c| is_filler(*c))
        .peekable();
    if matches!(it.peek(), Some('/' | '\u{FF0F}' | '\\')) {
        it.next();
    }
    let word: String = it
        .filter(|c| !is_filler(*c))
        .take(3)
        .collect::<String>()
        .to_lowercase();
    word == "vam"
}

/// Text the fence carries, with every `<` that would open or close a `vam` tag (in any case,
/// with spaces, a slash or invisible characters in between, or a look-alike bracket) written
/// as `&lt;`, so it can neither close the fence nor forge another one.
pub fn neutralise(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        if is_lt(c) && opens_vam_tag(&chars[i + 1..]) {
            out.push_str("&lt;");
        } else {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Queueing a report, exactly once (PA-R224, R225, R230)
// ---------------------------------------------------------------------------------------------

fn now() -> i64 {
    crate::catalog::unix_timestamp()
}

/// The child run's end time and its receipt digest. `None` when the run cannot be read.
fn child_end(store: &SqliteWorkflowStore, child: &str) -> Option<(Option<i64>, Option<String>)> {
    let c = store.connection.lock().ok()?;
    c.query_row(
        "SELECT r.ended_at, (SELECT x.digest FROM run_receipts x WHERE x.run_id = r.run_id)
         FROM runs r WHERE r.run_id = ?1",
        [child],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

/// Allowed and denied approvals of the child run.
fn approval_counts(store: &SqliteWorkflowStore, child: &str) -> (u32, u32) {
    store
        .connection
        .lock()
        .ok()
        .and_then(|c| {
            c.query_row(
                "SELECT COALESCE(SUM(decision = 'APPROVED'), 0),
                        COALESCE(SUM(decision = 'REJECTED'), 0)
                 FROM approvals WHERE run_id = ?1",
                [child],
                |row| Ok((row.get::<_, u32>(0)?, row.get::<_, u32>(1)?)),
            )
            .ok()
        })
        .unwrap_or((0, 0))
}

/// The child's final reply: the answer its result holds, empty when it has none.
fn final_reply(store: &SqliteWorkflowStore, child: &str) -> String {
    let json: Option<String> = store.connection.lock().ok().and_then(|c| {
        c.query_row(
            "SELECT result_json FROM runs WHERE run_id = ?1",
            [child],
            |row| row.get(0),
        )
        .ok()
        .flatten()
    });
    json.and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
        .and_then(|v| v.get("answer").and_then(|a| a.as_str()).map(str::to_string))
        .unwrap_or_default()
}

/// The facts of a delegation's report.
pub fn report_facts(
    store: &SqliteWorkflowStore,
    row: &DelegationRow,
    receipt_digest: Option<String>,
) -> ReportFacts {
    let (allowed, denied) = approval_counts(store, &row.child_run_id);
    ReportFacts {
        agent_urn: row.agent_urn.clone(),
        outcome: outcome_of(&row.state).unwrap_or(OUTCOME_FAILED),
        child_run_id: row.child_run_id.clone(),
        receipt_digest,
        title: row.title.clone(),
        reason: row.reason.clone(),
        allowed,
        denied,
        reply: final_reply(store, &row.child_run_id),
    }
}

/// Who and where a report is delivered to.
struct Target {
    /// The delegation's caller copy, as a report's (source `report:`, no window).
    caller: crate::inbox::QueuedCaller,
    principal: String,
    agent_urn: String,
    agent_ref: vam_spec::v1::ResourceRef,
}

enum Delivery {
    To(Box<Target>),
    /// Cannot be delivered, with the short host reason (PA-R230).
    Undelivered(&'static str),
    /// A store error: nothing is decided, a later sweep tries again.
    Later,
}

fn transient(e: &OrchestratorError) -> bool {
    matches!(
        e,
        OrchestratorError::StorageUnavailable | OrchestratorError::Database(_)
    )
}

/// Whether the report of `row` can be delivered now: the person still stands (the caller copy
/// re-checked, owner decision 14), the parent Space still exists, and the person may still
/// use its agent (the assistant).
fn delivery(store: &SqliteWorkflowStore, row: &DelegationRow) -> Delivery {
    let owner = crate::owner::resolved_owner(&row.owner_user_id).to_string();
    let caller_json: Result<Option<String>, rusqlite::Error> = match store.connection.lock() {
        Ok(c) => c
            .query_row(
                "SELECT caller_json FROM delegations WHERE child_run_id = ?1",
                [&row.child_run_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map(Option::flatten),
        Err(_) => return Delivery::Later,
    };
    let Ok(caller_json) = caller_json else {
        return Delivery::Later;
    };
    let Some(mut caller) =
        caller_json.and_then(|j| serde_json::from_str::<crate::inbox::QueuedCaller>(&j).ok())
    else {
        return Delivery::Undelivered(REASON_START_FAILED);
    };
    caller.source = Some(crate::api::run_start::RunSource::Report {
        child_run_id: row.child_run_id.clone(),
    });
    caller.not_after = None;
    let live = match caller.to_caller(store) {
        Ok(live) => live,
        Err(e) if transient(&e) => return Delivery::Later,
        Err(_) => return Delivery::Undelivered(REASON_NO_ACCESS),
    };
    let space = match store.get_space(&owner, &row.parent_space_id) {
        Ok(space) => space,
        Err(OrchestratorError::NotFound(_)) => return Delivery::Undelivered(REASON_SPACE_GONE),
        Err(_) => return Delivery::Later,
    };
    let parent: Option<(Option<String>, Option<String>)> =
        store.connection.lock().ok().and_then(|c| {
            c.query_row(
                "SELECT agent_urn, spec_json FROM runs WHERE run_id = ?1",
                [&row.parent_run_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten()
        });
    let (parent_agent, parent_spec) = parent.unwrap_or((None, None));
    let nonempty = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let Some(agent_urn) = nonempty(space.agent_urn.clone()).or(nonempty(parent_agent)) else {
        return Delivery::Undelivered(REASON_START_FAILED);
    };
    match agent_usable(store, &agent_urn, &owner, live.users_admin) {
        Ok(true) => {}
        Ok(false) => return Delivery::Undelivered(REASON_NO_ACCESS),
        Err(_) => return Delivery::Later,
    }
    // The parent run's reference (it may name a draft version) when it is the same agent.
    let agent_ref = parent_spec
        .and_then(|j| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &j).ok()
        })
        .and_then(|spec| spec.agent_ref)
        .filter(|r| r.resource_id.as_ref().is_some_and(|id| id.urn == agent_urn))
        .unwrap_or_else(|| vam_spec::v1::ResourceRef {
            resource_id: Some(vam_spec::v1::ResourceId {
                urn: agent_urn.clone(),
            }),
            ..Default::default()
        });
    Delivery::To(Box::new(Target {
        caller,
        principal: live.principal,
        agent_urn,
        agent_ref,
    }))
}

/// The report run's request: the parent Space's agent on the asking thread (continued), with
/// the report message as its user message. Nothing of the child is carried but the message.
fn report_spec(
    report_run_id: &str,
    target: &Target,
    row: &DelegationRow,
    prompt: &str,
) -> vam_spec::v1::RunSpec {
    let mut inputs = Struct::default();
    inputs.fields.insert(
        "prompt".to_string(),
        Value {
            kind: Some(Kind::StringValue(prompt.to_string())),
        },
    );
    vam_spec::v1::RunSpec {
        run_id: Some(vam_spec::v1::ResourceId {
            urn: report_run_id.to_string(),
        }),
        agent_ref: Some(target.agent_ref.clone()),
        workspace_ref_uri: format!("volume://{}", row.parent_space_id),
        space_id: row.parent_space_id.clone(),
        thread_id: row.parent_thread_id.clone(),
        thread_ref: row.parent_thread_id.clone(),
        inputs: Some(inputs),
        idempotency_key: format!("report-start:{}", row.child_run_id),
        ..Default::default()
    }
}

/// The conditional write every path shares: `reported_at` is set only on an ended, unreported
/// row. `true` when this call set it.
const MARK_REPORTED: &str = "UPDATE delegations SET reported_at = ?2, report_run_id = ?3, \
     report_digest = ?4 WHERE child_run_id = ?1 AND reported_at IS NULL \
     AND state IN ('done', 'failed', 'not_started')";

/// Queues the report of a child whose report is due, exactly once (PA-R224): the row has ended
/// (`done`, `failed`, `not_started`) with no `reported_at`, and the child has a receipt or has
/// been ended for [`NO_RECEIPT_GRACE_SECS`]. In one transaction, `reported_at` is set
/// conditionally and the PENDING report run is inserted, so the end write, the receipt's issue
/// and the sweeper can all call this and only one report is made. When the parent Space is
/// busy the report is queued behind its live task as a whole run, never a steer. A report that
/// cannot be delivered starts nothing (PA-R230). `true` when this call reported the child.
pub fn queue_report_if_due(store: &SqliteWorkflowStore, child_run_id: &str) -> bool {
    let row = match store.get_delegation(child_run_id) {
        Ok(Some(row)) => row,
        _ => return false,
    };
    if row.reported_at.is_some() || outcome_of(&row.state).is_none() {
        return false;
    }
    let Some((ended_at, digest)) = child_end(store, child_run_id) else {
        return false;
    };
    if digest.is_none() && !ended_at.is_some_and(|at| now() - at >= NO_RECEIPT_GRACE_SECS) {
        return false; // waits for the receipt; a later sweep reads this again
    }
    let target = match delivery(store, &row) {
        Delivery::To(target) => target,
        Delivery::Undelivered(reason) => return mark_undelivered(store, &row, reason),
        Delivery::Later => return false,
    };
    let prompt = report_message(&report_facts(store, &row, digest.clone()));
    let report_run_id = format!(
        "urn:vam:run:local.vam.dev/acme/run-{}",
        crate::spaces::mint_id("r").to_lowercase()
    );
    let spec = report_spec(&report_run_id, &target, &row, &prompt);
    let Ok(spec_json) = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec) else {
        return false;
    };
    // The live task on the parent Space, read before the store lock.
    let busy_behind = crate::api::inbox::holding_run_on(store, &row.parent_space_id)
        .ok()
        .flatten();
    let source = crate::api::run_start::RunSource::Report {
        child_run_id: child_run_id.to_string(),
    }
    .record();
    let at = now();

    let queued = {
        let Ok(c) = store.connection.lock() else {
            return false;
        };
        let Ok(tx) = c.unchecked_transaction() else {
            return false;
        };
        let marked = tx
            .execute(
                MARK_REPORTED,
                params![child_run_id, at, report_run_id, digest],
            )
            .unwrap_or(0);
        if marked == 0 {
            return false; // reported already: another path got there first
        }
        // PA-R228 (owner decision 8): a report for a thread that already holds a waiting
        // report run joins it while it waits, in the same transaction as `reported_at`: its
        // fence is appended to that run's message (end order, since reports are queued as
        // children end) and this delegation points at that run. Only when none waits is a
        // new run inserted. The run must still be PENDING with no session at the write, and
        // not be starting now, else this falls back to a run of its own.
        let waiting = waiting_report_run(store, &tx, &row, &target);
        if let Some(waiting_run) = waiting {
            match append_to_waiting_report(&tx, &waiting_run, &prompt) {
                Ok(true) => {
                    let pointed = tx
                        .execute(
                            "UPDATE delegations SET report_run_id = ?2 WHERE child_run_id = ?1",
                            params![child_run_id, waiting_run],
                        )
                        .unwrap_or(0);
                    if pointed == 1 && tx.commit().is_ok() {
                        tracing::info!(
                            "delegation: {child_run_id}: report joined {waiting_run} ({})",
                            outcome_of(&row.state).unwrap_or_default()
                        );
                        store.queue_wake.notify_one();
                        return true;
                    }
                    return false; // rolled back: unreported, a later sweep tries again
                }
                Ok(false) => {} // spent or starting: a run of its own, below
                Err(e) => {
                    tracing::warn!("delegation: {child_run_id}: report not joined: {e}");
                    return false;
                }
            }
        }
        if let Err(e) = tx.execute(
            "INSERT INTO runs (run_id, state, revision, spec_json, session_id, agent_urn, \
             idempotency_key, owner_principal, owner_user_id, source, created_at) \
             VALUES (?1, 'PENDING', 0, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                report_run_id,
                spec_json,
                target.agent_urn,
                source,
                target.principal,
                row.owner_user_id,
                source,
                at
            ],
        ) {
            tracing::warn!("delegation: {child_run_id}: report run not recorded: {e}");
            return false; // rolled back: unreported, a later sweep tries again
        }
        if crate::workflow::append_outbox(&tx, &report_run_id, "vam.v1.run.created", "queued")
            .is_err()
        {
            return false;
        }
        // A busy parent Space: queued behind its live task as a whole run (PA-R228's first
        // half). A full inbox, or a task that ended since the check, leaves the report to the
        // starter, which queues it when its start answers Busy.
        let queued = busy_behind.and_then(|live| {
            enqueue_report_on(
                &tx,
                &live,
                &report_run_id,
                &row,
                &prompt,
                &spec_json,
                &target,
            )
            .ok()
            .map(|seq| (live, seq))
        });
        if tx.commit().is_err() {
            return false;
        }
        queued
    };
    if let Some((live, seq)) = &queued {
        crate::inbox::emit_received(store, live, *seq, "QUEUE");
    }
    tracing::info!(
        "delegation: {child_run_id}: report {report_run_id} queued ({})",
        outcome_of(&row.state).unwrap_or_default()
    );
    store.queue_wake.notify_one();
    true
}

/// The report run a new report for `row`'s thread joins: PENDING with no session, source
/// `report:%`, not being started now, for the same Space, parent thread, person and agent.
/// The oldest one; `None` when no report waits.
fn waiting_report_run(
    store: &SqliteWorkflowStore,
    c: &rusqlite::Connection,
    row: &DelegationRow,
    target: &Target,
) -> Option<String> {
    let candidates: Vec<String> = c
        .prepare(
            "SELECT r.run_id FROM runs r
             WHERE r.state = 'PENDING' AND r.session_id IS NULL AND r.source LIKE 'report:%'
               AND r.agent_urn = ?1 AND r.owner_principal = ?2
               AND EXISTS (SELECT 1 FROM delegations d
                           WHERE d.report_run_id = r.run_id AND d.parent_space_id = ?3
                             AND d.parent_thread_id = ?4 AND d.owner_user_id = ?5)
             ORDER BY r.created_at, r.rowid",
        )
        .and_then(|mut s| {
            s.query_map(
                params![
                    target.agent_urn,
                    target.principal,
                    row.parent_space_id,
                    row.parent_thread_id,
                    row.owner_user_id
                ],
                |r| r.get(0),
            )?
            .collect::<Result<Vec<_>, _>>()
        })
        .ok()?;
    candidates
        .into_iter()
        .find(|run| !store.queue_start_in_progress(run))
}

/// Appends `fence` to the waiting report run's message: its stored request, and its queue row's
/// text and queued request when it waits behind a task. `false` (nothing written) when the run
/// is no longer PENDING with no session, so the caller makes a run of its own.
fn append_to_waiting_report(
    c: &rusqlite::Connection,
    run_id: &str,
    fence: &str,
) -> Result<bool, OrchestratorError> {
    let stored: Option<String> = c
        .query_row(
            "SELECT spec_json FROM runs WHERE run_id = ?1
             AND state = 'PENDING' AND session_id IS NULL",
            [run_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(stored) = stored else {
        return Ok(false);
    };
    // The queue row, when the run waits behind a task: the starter reads its text and request.
    // One that cannot be read back is not rewritten (it would lose the caller copy): the join
    // is refused before anything is written, and the report makes a run of its own.
    let queue_row: Option<(String, i64, Option<String>)> = c
        .query_row(
            "SELECT run_id, seq, queued_spec_json FROM run_inbox
             WHERE started_run_id = ?1 AND mode = 'QUEUE' AND state = 'queued'",
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let queued = match queue_row {
        None => None,
        Some((inbox_run, seq, json)) => {
            let start =
                json.and_then(|j| serde_json::from_str::<crate::inbox::QueuedStart>(&j).ok());
            let Some(start) = start else {
                tracing::warn!("delegation: {run_id}: queued request unreadable; not joined");
                return Ok(false);
            };
            Some((inbox_run, seq, start))
        }
    };
    let joined = join_into_request(&stored, |prompt| insert_by_end(c, prompt, fence))?;
    let changed = c.execute(
        "UPDATE runs SET spec_json = ?2 WHERE run_id = ?1
         AND state = 'PENDING' AND session_id IS NULL",
        params![run_id, joined.json],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    if let Some((inbox_run, seq, mut start)) = queued {
        start.request = joined.json.clone();
        let queued_json =
            serde_json::to_string(&start).map_err(|e| OrchestratorError::Core(e.to_string()))?;
        c.execute(
            "UPDATE run_inbox SET text = ?3, queued_spec_json = ?4
             WHERE run_id = ?1 AND seq = ?2",
            params![inbox_run, seq, joined.prompt, queued_json],
        )?;
    }
    Ok(true)
}

const FENCE_OPEN: &str = "<vam:report ";

/// The child run a fence names (`run="..."` on its first line).
fn fence_child(fence: &str) -> Option<&str> {
    let head = fence.lines().next()?;
    let rest = head.split(" run=\"").nth(1)?;
    rest.split('"').next()
}

/// A child's end time; a child that cannot be read sorts last.
fn end_of(c: &rusqlite::Connection, fence: &str) -> i64 {
    fence_child(fence)
        .and_then(|child| {
            c.query_row(
                "SELECT ended_at FROM runs WHERE run_id = ?1",
                [child],
                |r| r.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
        })
        .unwrap_or(i64::MAX)
}

/// `prompt` (fences joined by a blank line) with `fence` inserted in child END order (owner
/// decision 8): after every fence whose child ended no later. A report is due when its child's
/// receipt exists or the grace passed, so due order can differ from end order. A prompt that is
/// not a run of fences gets `fence` appended.
fn insert_by_end(c: &rusqlite::Connection, prompt: &str, fence: &str) -> String {
    let sep = format!("\n\n{FENCE_OPEN}");
    if !prompt.starts_with(FENCE_OPEN) {
        return format!("{prompt}\n\n{fence}");
    }
    let mut fences: Vec<String> = prompt
        .split(&sep)
        .enumerate()
        .map(|(i, part)| {
            if i == 0 {
                part.to_string()
            } else {
                format!("{FENCE_OPEN}{part}")
            }
        })
        .collect();
    let mine = end_of(c, fence);
    let at = fences
        .iter()
        .position(|f| end_of(c, f) > mine)
        .unwrap_or(fences.len());
    fences.insert(at, fence.to_string());
    fences.join("\n\n")
}

struct JoinedRequest {
    json: String,
    prompt: String,
}

/// A report run's request with its message replaced by `join(message)`.
fn join_into_request(
    spec_json: &str,
    join: impl FnOnce(&str) -> String,
) -> Result<JoinedRequest, OrchestratorError> {
    let mut spec =
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", spec_json)
            .map_err(|e| OrchestratorError::Core(e.to_string()))?;
    let prompt = join(&crate::run_context::extract_prompt_from_inputs(&spec));
    set_prompt(&mut spec, &prompt);
    let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec)
        .map_err(|e| OrchestratorError::Core(e.to_string()))?;
    Ok(JoinedRequest { json, prompt })
}

fn set_prompt(spec: &mut vam_spec::v1::RunSpec, prompt: &str) {
    spec.inputs
        .get_or_insert_with(Struct::default)
        .fields
        .insert(
            "prompt".to_string(),
            Value {
                kind: Some(Kind::StringValue(prompt.to_string())),
            },
        );
}

/// Before a queued report starts: its message as stored now. A report that joined it after the
/// starter read the request is in the stored one, and the start must carry it (the join checks
/// that the start has not begun, the starter marks the start and then reads this). A run that
/// is no report changes nothing.
pub fn refresh_report_prompt(
    store: &SqliteWorkflowStore,
    run_id: &str,
    spec: &mut vam_spec::v1::RunSpec,
) {
    let stored: Option<String> = store.connection.lock().ok().and_then(|c| {
        c.query_row(
            "SELECT spec_json FROM runs WHERE run_id = ?1 AND source LIKE 'report:%'",
            [run_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
    });
    if let Some(fresh) = stored.and_then(|j| {
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &j).ok()
    }) {
        set_prompt(
            spec,
            &crate::run_context::extract_prompt_from_inputs(&fresh),
        );
    }
}

/// The QUEUE row of a report behind `live_run`, on the transaction the caller holds: the whole
/// report request and the caller copy, with no window (a report is never dropped for waiting).
fn enqueue_report_on(
    c: &rusqlite::Connection,
    live_run: &str,
    report_run_id: &str,
    row: &DelegationRow,
    prompt: &str,
    spec_json: &str,
    target: &Target,
) -> Result<i64, OrchestratorError> {
    let start = crate::inbox::QueuedStart {
        request: spec_json.to_string(),
        caller: target.caller.clone(),
    };
    let queued_spec_json =
        serde_json::to_string(&start).map_err(|e| OrchestratorError::Core(e.to_string()))?;
    crate::inbox_store::insert_queued_entry_on(
        c,
        &crate::inbox_store::NewInboxRow {
            run_id: live_run.to_string(),
            mode: "QUEUE".to_string(),
            idempotency_key: format!("report-queue:{}", row.child_run_id),
            owner_user_id: row.owner_user_id.clone(),
            text: prompt.to_string(),
            thread_ref: row.parent_thread_id.clone(),
            workspace_id: row.parent_space_id.clone(),
            queued_spec_json: Some(queued_spec_json),
            mentions: None,
        },
        report_run_id,
    )
}

/// The event payload of an undelivered report: host ids and the short reason only.
fn undelivered_payload(row: &DelegationRow, reason: &str) -> String {
    serde_json::json!({
        "childRunId": row.child_run_id,
        "parentRunId": row.parent_run_id,
        "parentSpaceId": row.parent_space_id,
        "parentThreadId": row.parent_thread_id,
        "reason": reason,
    })
    .to_string()
}

/// A report that cannot be delivered: no run, the row marked reported, and the outbox event on
/// the child run, in one transaction (PA-R230). `true` when this call marked it.
fn mark_undelivered(store: &SqliteWorkflowStore, row: &DelegationRow, reason: &str) -> bool {
    let Ok(c) = store.connection.lock() else {
        return false;
    };
    let Ok(tx) = c.unchecked_transaction() else {
        return false;
    };
    let marked = tx
        .execute(
            MARK_REPORTED,
            params![
                row.child_run_id,
                now(),
                Option::<String>::None,
                Option::<String>::None
            ],
        )
        .unwrap_or(0);
    if marked == 0 {
        return false;
    }
    if crate::workflow::append_outbox(
        &tx,
        &row.child_run_id,
        REPORT_UNDELIVERED_EVENT,
        &undelivered_payload(row, reason),
    )
    .is_err()
    {
        return false;
    }
    if tx.commit().is_err() {
        return false;
    }
    tracing::warn!(
        "delegation: {}: report not delivered ({reason})",
        row.child_run_id
    );
    true
}

/// A child recorded `not_started`: its run never had a session, so no finalizer will issue its
/// receipt; it is issued now (no race), and the report follows at once.
pub(super) fn report_not_started_child(store: &SqliteWorkflowStore, child_run_id: &str) {
    crate::receipt::issue_receipt_logged(store, child_run_id, None);
    queue_report_if_due(store, child_run_id);
}

/// The sweep at vamd's start and on each receipt sweep (PA-R225): a delegation whose child run
/// ended without its row following (a crash between the two) is settled first, then every
/// ended or `not_started` delegation with no `reported_at` is reported if due. Returns how many
/// were reported.
pub fn queue_due_reports(store: &SqliteWorkflowStore) -> usize {
    let unsettled: Vec<(String, String)> = store
        .connection
        .lock()
        .ok()
        .and_then(|c| {
            c.prepare(
                "SELECT d.child_run_id, r.state FROM delegations d
                 JOIN runs r ON r.run_id = d.child_run_id
                 WHERE d.state IN ('queued', 'running')
                   AND r.state IN ('SUCCEEDED','FAILED','CANCELLED','TIMED_OUT','EXPIRED','REJECTED')
                 ORDER BY d.created_at, d.rowid",
            )
            .and_then(|mut s| {
                s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .ok()
        })
        .unwrap_or_default();
    // Settling writes the row's end, which queues its report when due; the count below is
    // taken after, so it reads every report this sweep queued from the rows' own marks.
    let before = reported_count(store);
    for (child, run_state) in &unsettled {
        on_run_state(store, child, run_state);
    }
    let unreported: Vec<String> = store
        .connection
        .lock()
        .ok()
        .and_then(|c| {
            c.prepare(
                "SELECT child_run_id FROM delegations
                 WHERE reported_at IS NULL AND state IN ('done', 'failed', 'not_started')
                 ORDER BY created_at, rowid",
            )
            .and_then(|mut s| {
                s.query_map([], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .ok()
        })
        .unwrap_or_default();
    for child in unreported {
        queue_report_if_due(store, &child);
    }
    reported_count(store).saturating_sub(before)
}

/// How many delegations are marked reported.
fn reported_count(store: &SqliteWorkflowStore) -> usize {
    store
        .connection
        .lock()
        .ok()
        .and_then(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM delegations WHERE reported_at IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0),
            )
            .ok()
        })
        .unwrap_or(0) as usize
}

// ---------------------------------------------------------------------------------------------
// Starting a report
// ---------------------------------------------------------------------------------------------

/// The delegation whose report run this is: the oldest child the run reports (its `runs.source`
/// names it) when reports joined it, else the first by `reported_at`.
fn delegation_for_report(
    store: &SqliteWorkflowStore,
    report_run_id: &str,
) -> Result<Option<DelegationRow>, OrchestratorError> {
    let c = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    Ok(c.query_row(
        &format!(
            "SELECT {COLUMNS} FROM delegations WHERE report_run_id = ?1
             ORDER BY (child_run_id = (SELECT substr(source, {}) FROM runs WHERE run_id = ?1)) DESC,
                      reported_at, rowid
             LIMIT 1",
            REPORT_SOURCE_PREFIX.len() + 1
        ),
        [report_run_id],
        row_from,
    )
    .optional()?)
}

/// Report runs recorded and not started yet, oldest first (a run that reports several joined
/// children is listed once): PENDING with no session and no queue row (a queued report starts
/// from the queue).
pub fn reports_to_start(store: &SqliteWorkflowStore) -> Vec<String> {
    let Ok(c) = store.connection.lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = c.prepare(
        "SELECT r.run_id FROM delegations d JOIN runs r ON r.run_id = d.report_run_id
         WHERE r.state = 'PENDING' AND r.session_id IS NULL
           AND NOT EXISTS (SELECT 1 FROM run_inbox i WHERE i.started_run_id = r.run_id
                           AND i.state IN ('pending', 'queued'))
         GROUP BY r.run_id
         ORDER BY MIN(d.reported_at), MIN(d.rowid)",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], |row| row.get::<_, String>(0))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// Reads and re-checks a recorded report before its start: the person, the parent Space and
/// the assistant must still stand. `None` when it cannot start now; an undeliverable report's
/// run ends FAILED and the child run gets the undelivered event.
pub fn prepare_report_start(
    store: &SqliteWorkflowStore,
    report_run_id: &str,
) -> Option<super::ChildStart> {
    let row = delegation_for_report(store, report_run_id).ok().flatten()?;
    let target = match delivery(store, &row) {
        Delivery::To(target) => target,
        Delivery::Undelivered(reason) => {
            report_not_started(
                store,
                report_run_id,
                reason,
                &format!("the report was not delivered: {reason}"),
            );
            return None;
        }
        Delivery::Later => return None,
    };
    let caller = target.caller.to_caller(store).ok()?;
    let spec = store
        .get_run_spec_context(report_run_id)
        .ok()
        .and_then(|(json, _, _)| json)
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        });
    let Some(spec) = spec else {
        report_not_started(
            store,
            report_run_id,
            REASON_START_FAILED,
            "the report's request is unreadable",
        );
        return None;
    };
    Some(super::ChildStart { caller, spec })
}

/// The start-time check of a queued report (the queue starter's, beside a child's): `None` when
/// it may start or the run is no report; else the short reason and the message the run ends
/// with. A store error on the lookup refuses (fails closed).
pub fn recheck_queued_report(
    store: &SqliteWorkflowStore,
    report_run_id: &str,
) -> Option<(&'static str, String)> {
    let row = match delegation_for_report(store, report_run_id) {
        Ok(Some(row)) => row,
        Ok(None) => return None,
        Err(e) => {
            return Some((
                REASON_START_FAILED,
                format!("the report was not started: {e}"),
            ))
        }
    };
    match delivery(store, &row) {
        Delivery::To(_) => None,
        Delivery::Undelivered(reason) => {
            Some((reason, format!("the report was not delivered: {reason}")))
        }
        Delivery::Later => Some((
            REASON_START_FAILED,
            "the report was not started: the store could not be read".to_string(),
        )),
    }
}

/// A report run that cannot start: it ends FAILED and the child run gets the undelivered event.
pub fn report_not_started(
    store: &SqliteWorkflowStore,
    report_run_id: &str,
    reason: &str,
    message: &str,
) {
    tracing::warn!("delegation: report {report_run_id}: {message}");
    if store
        .fail_queued_run(report_run_id, message)
        .unwrap_or(false)
    {
        report_not_delivered(store, report_run_id, reason);
    }
}

/// The undelivered event for a report run that was ended before it started (the queue failed
/// it). A run that is no report changes nothing.
pub fn report_not_delivered(store: &SqliteWorkflowStore, report_run_id: &str, reason: &str) {
    // One event per child the run reports (reports joined into it, PA-R230).
    for row in delegations_for_report(store, report_run_id) {
        if let Err(e) = store.append_outbox_event(
            &row.child_run_id,
            REPORT_UNDELIVERED_EVENT,
            &undelivered_payload(&row, reason),
        ) {
            tracing::warn!(
                "delegation: {}: undelivered event not written: {e}",
                row.child_run_id
            );
        }
    }
}

/// Every delegation whose report is this run, in child end order.
fn delegations_for_report(store: &SqliteWorkflowStore, report_run_id: &str) -> Vec<DelegationRow> {
    let Ok(c) = store.connection.lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = c.prepare(&format!(
        "SELECT {COLUMNS} FROM delegations WHERE report_run_id = ?1
         ORDER BY (SELECT ended_at FROM runs WHERE run_id = child_run_id), rowid"
    )) else {
        return Vec::new();
    };
    stmt.query_map([report_run_id], row_from)
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// A recorded report whose start answered Busy (a task took the parent Space): it is queued
/// behind that task now as a whole run, never steered into it. `false` when nothing holds the
/// Space any more (the starter tries again) or it cannot be queued yet.
pub fn queue_report_after_busy_start(store: &SqliteWorkflowStore, report_run_id: &str) -> bool {
    let Ok(Some(row)) = delegation_for_report(store, report_run_id) else {
        return false;
    };
    let Ok(Some(live)) = crate::api::inbox::holding_run_on(store, &row.parent_space_id) else {
        return false;
    };
    let target = match delivery(store, &row) {
        Delivery::To(target) => target,
        _ => return false, // the start re-checks it and says why
    };
    let Some(spec_json) = store
        .get_run_spec_context(report_run_id)
        .ok()
        .and_then(|(json, _, _)| json)
    else {
        return false;
    };
    let prompt =
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &spec_json)
            .map(|spec| crate::run_context::extract_prompt_from_inputs(&spec))
            .unwrap_or_default();
    let seq = {
        let Ok(c) = store.connection.lock() else {
            return false;
        };
        match enqueue_report_on(&c, &live, report_run_id, &row, &prompt, &spec_json, &target) {
            Ok(seq) => seq,
            Err(_) => return false,
        }
    };
    crate::inbox::emit_received(store, &live, seq, "QUEUE");
    true
}

// ---------------------------------------------------------------------------------------------
// Reads: `task_start` source and message authors (PA-R220, R227, decision 7)
// ---------------------------------------------------------------------------------------------

/// `task_start.source` of a report run: `{kind: report, childRunId, agentUrn, outcome,
/// receiptDigest}` (PA-R220); `receiptDigest` is null when the report went without one.
pub fn report_task_source(store: &SqliteWorkflowStore, source: &str) -> Option<serde_json::Value> {
    let child = source.strip_prefix(REPORT_SOURCE_PREFIX)?;
    let Ok(Some(row)) = store.get_delegation(child) else {
        tracing::warn!(child, "report source names no readable delegation");
        return None;
    };
    let digest: Option<String> = store.connection.lock().ok().and_then(|c| {
        c.query_row(
            "SELECT report_digest FROM delegations WHERE child_run_id = ?1",
            [child],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
    });
    Some(serde_json::json!({
        "kind": "report",
        "childRunId": child,
        "agentUrn": row.agent_urn,
        "outcome": outcome_of(&row.state)?,
        "receiptDigest": digest,
    }))
}

/// `author: {kind: your_agent, agentUrn, label}`; the label is the agent's display name when
/// the reader may see it, else its URN.
pub fn your_agent_author(
    store: &SqliteWorkflowStore,
    agent_urn: &str,
    owner: &str,
    org_admin: bool,
) -> serde_json::Value {
    let label = store
        .get_agent_record_visible(agent_urn, owner, org_admin)
        .ok()
        .and_then(|r| r.spec)
        .map(|s| s.display_name.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| agent_urn.to_string());
    serde_json::json!({ "kind": "your_agent", "agentUrn": agent_urn, "label": label })
}

/// The distinct agents of the delegations a report run reports, in the order they joined.
fn agents_reported_in(store: &SqliteWorkflowStore, report_run_id: &str) -> Vec<String> {
    let rows: Vec<String> = store
        .connection
        .lock()
        .ok()
        .and_then(|c| {
            c.prepare(
                "SELECT agent_urn FROM delegations WHERE report_run_id = ?1
                 ORDER BY reported_at, rowid",
            )
            .and_then(|mut s| {
                s.query_map([report_run_id], |r| r.get(0))?
                    .collect::<Result<Vec<String>, _>>()
            })
            .ok()
        })
        .unwrap_or_default();
    let mut seen = HashSet::new();
    rows.into_iter()
        .filter(|u| seen.insert(u.clone()))
        .collect()
}

/// `author` of a report that several agents wrote: their labels listed, no `agentUrn`
/// (owner decision 8).
fn joined_agents_author(
    store: &SqliteWorkflowStore,
    agents: &[String],
    owner: &str,
    org_admin: bool,
) -> serde_json::Value {
    let labels: Vec<String> = agents
        .iter()
        .map(|urn| {
            your_agent_author(store, urn, owner, org_admin)["label"]
                .as_str()
                .unwrap_or(urn)
                .to_string()
        })
        .collect();
    serde_json::json!({ "kind": "your_agent", "label": labels.join(", ") })
}

/// The names of the agents whose reports a report run holds (its `source` names `child`, its
/// oldest), by the `agent` attribute [`report_message`] writes for each.
pub(crate) fn reported_agent_names(
    store: &SqliteWorkflowStore,
    owner: &str,
    org_admin: bool,
    report_run_id: &str,
    child: &str,
) -> HashMap<String, String> {
    let mut agents = agents_reported_in(store, report_run_id);
    let oldest = store.get_delegation(child).ok().flatten();
    agents.extend(oldest.map(|row| row.agent_urn));
    agents
        .iter()
        .filter(|urn| !urn.trim().is_empty())
        .filter_map(|urn| {
            let author = your_agent_author(store, urn, owner, org_admin);
            Some((attr(urn), author["label"].as_str()?.to_string()))
        })
        .collect()
}

/// The authors of user messages an agent wrote, by seq. `user_messages` are the thread's
/// main-lane user messages as `(seq, run id)` in log order. The first user message of a report
/// run is the report, written for the child agent (PA-R227); the first of a child run is the
/// asking agent's message (owner decision 7). Later user messages of those runs (a person's
/// steer) and every other run's keep `you`. Which message is a run's first is read over all of
/// `user_messages`, but the store is asked only for those where `wanted(seq)` holds (the
/// records of the page being returned).
pub fn agent_authors<'a>(
    store: &SqliteWorkflowStore,
    owner: &str,
    org_admin: bool,
    user_messages: impl IntoIterator<Item = (u64, &'a str)>,
    wanted: impl Fn(u64) -> bool,
) -> HashMap<u64, serde_json::Value> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = HashMap::new();
    for (seq, run) in user_messages {
        if run.is_empty() || !seen.insert(run) || !wanted(seq) {
            continue;
        }
        let Ok(Some(source)) = store.run_source(run) else {
            continue;
        };
        if source.starts_with(crate::requests::REQUEST_SOURCE_PREFIX) {
            // A reply report reads as written by the colleague who answered (AC-R54).
            if let Some(author) = crate::requests::reply_author(store, &source) {
                out.insert(seq, author);
            }
            continue;
        }
        if let Some(child) = source.strip_prefix(REPORT_SOURCE_PREFIX) {
            // Every agent whose report the run holds, in the order the reports joined; a run
            // that holds none by `report_run_id` reads as its oldest child's agent.
            let mut agents = agents_reported_in(store, run);
            if agents.is_empty() {
                agents.extend(
                    store
                        .get_delegation(child)
                        .ok()
                        .flatten()
                        .map(|row| row.agent_urn),
                );
            }
            agents.retain(|u| !u.trim().is_empty());
            match agents.as_slice() {
                [] => {}
                [one] => {
                    out.insert(seq, your_agent_author(store, one, owner, org_admin));
                }
                many => {
                    out.insert(seq, joined_agents_author(store, many, owner, org_admin));
                }
            }
            continue;
        }
        let agent = if let Some(parent) = source.strip_prefix(DELEGATE_SOURCE_PREFIX) {
            store.connection.lock().ok().and_then(|c| {
                c.query_row(
                    "SELECT agent_urn FROM runs WHERE run_id = ?1",
                    [parent],
                    |r| r.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
            })
        } else {
            None
        };
        if let Some(urn) = agent.filter(|u| !u.trim().is_empty()) {
            out.insert(seq, your_agent_author(store, &urn, owner, org_admin));
        }
    }
    out
}

/// Whether a `vam` tag opens or closes at `i`, as [`neutralise`] reads one (for tests).
#[cfg(test)]
pub(super) fn reads_as_vam_tag(chars: &[char], i: usize) -> bool {
    is_lt(chars[i]) && opens_vam_tag(&chars[i + 1..])
}
