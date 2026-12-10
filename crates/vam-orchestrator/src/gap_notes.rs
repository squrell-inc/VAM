//! Gap notes (GN1): what held a run back, written by vamd from its own records.
//!
//! When a run reaches a terminal state, [`SqliteWorkflowStore::write_gap_notes`] reads that run's
//! host records once and keeps a short, closed list of facts in the `gap_notes` table:
//!
//! - `denial`: a typed denial that carries a fix (or has reason `QUOTA`), from the run's
//!   `vam.v1.policy.decided` events and its copies of `vam.v1.egress.decided`;
//! - `loop_warning`: how many `LOOP_OBSERVATION_PREFIX` user messages the run's thread log holds;
//! - `loop_stop` / `repair_budget`: the run error starts with `LOOP_STOP_PREFIX` /
//!   `REPAIR_BUDGET_PREFIX`.
//!
//! Notes are host truth and never memory. No model, tool or guest text is copied: a `subject` is
//! a denial's already-cleaned subject or the one of the run's advertised tool names that the run
//! error mentions, and the loop kinds keep counts only. There is no user id, email or name column.
//!
//! The writer is best effort. It runs after the terminal state is committed, never returns an
//! error and never changes the run: a failure is logged and not retried.

use prost::Message;
use rusqlite::{params, Connection};
use vam_spec::call_check::{LOOP_OBSERVATION_PREFIX, LOOP_STOP_PREFIX, REPAIR_BUDGET_PREFIX};
use vam_spec::v1::{Denial, DenialReason, EgressDecidedPayload, VamCloudEvent};

use crate::error::{OrchestratorError, OutboxEvent};
use crate::workflow::SqliteWorkflowStore;

pub const KIND_DENIAL: &str = "denial";
pub const KIND_LOOP_WARNING: &str = "loop_warning";
pub const KIND_LOOP_STOP: &str = "loop_stop";
pub const KIND_REPAIR_BUDGET: &str = "repair_budget";

/// Most notes one run writes (the design's limit, as `denials::MAX_DENIAL_ROWS_PER_SESSION`).
pub const MAX_NOTES_PER_RUN: usize = 64;
/// Notes older than this many days are swept.
pub const RETENTION_DAYS: i64 = 90;
const MAX_SUBJECT_BYTES: usize = 253;

const EVENT_POLICY_DECIDED: &str = crate::trajectory::EVENT_POLICY_DECIDED;

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS gap_notes (
            id TEXT PRIMARY KEY NOT NULL,
            run_id TEXT NOT NULL,
            space_id TEXT,
            agent_urn TEXT NOT NULL DEFAULT '',
            agent_version TEXT NOT NULL DEFAULT '',
            kind TEXT NOT NULL,
            reason TEXT NOT NULL DEFAULT '',
            subject TEXT NOT NULL DEFAULT '',
            fix_change TEXT NOT NULL DEFAULT '',
            hits INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            UNIQUE (run_id, kind, reason, subject)
        );
        CREATE INDEX IF NOT EXISTS idx_gap_notes_created_at ON gap_notes(created_at);
        ",
    )?;
    Ok(())
}

/// Deletes the notes of a Space, in the transaction that erases it (GN-R10).
pub(crate) fn delete_rows_of_space(
    connection: &Connection,
    space_id: &str,
) -> Result<(), OrchestratorError> {
    connection.execute(
        "DELETE FROM gap_notes WHERE space_id = ?1",
        params![space_id],
    )?;
    Ok(())
}

/// Deletes the notes created before `now - 90 days` and returns how many went (GN-R10).
pub fn sweep_old_notes(store: &SqliteWorkflowStore, now: i64) -> Result<usize, OrchestratorError> {
    let connection = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let cutoff = now.saturating_sub(RETENTION_DAYS * 86_400);
    Ok(connection.execute(
        "DELETE FROM gap_notes WHERE created_at < ?1",
        params![cutoff],
    )?)
}

/// One note, before it has an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Note {
    pub kind: &'static str,
    pub reason: String,
    pub subject: String,
    pub fix_change: String,
    pub hits: i64,
}

// ---- mapping (pure) --------------------------------------------------------------------------

/// The typed denial an event carries, when it is one that counts as a gap: it has a `fix`, or its
/// reason is `QUOTA` (GN-R3, GN-R4).
fn denial_of(event: &OutboxEvent) -> Option<Denial> {
    let denial = match event.event_type.as_str() {
        EVENT_POLICY_DECIDED => {
            let value: serde_json::Value = serde_json::from_str(&event.payload).ok()?;
            // A bare payload carries the denial at the top; a CloudEvent keeps it under `data`.
            let payload = value
                .get("data")
                .filter(|d| d.is_object())
                .unwrap_or(&value);
            let raw = payload.get("denial").filter(|d| d.is_object())?;
            vam_spec::encoding::json_to_proto::<Denial>("vam.v1.Denial", &raw.to_string()).ok()?
        }
        crate::events::TYPE_EGRESS_DECIDED => {
            let cloud: VamCloudEvent =
                vam_spec::encoding::json_to_proto("vam.v1.VamCloudEvent", &event.payload).ok()?;
            let data = cloud.data?;
            EgressDecidedPayload::decode(data.value.as_slice())
                .ok()?
                .denial?
        }
        _ => return None,
    };
    let quota = denial.reason == DenialReason::Quota as i32;
    (denial.fix.is_some() || quota).then_some(denial)
}

fn cap_subject(subject: &str) -> String {
    if subject.len() <= MAX_SUBJECT_BYTES {
        return subject.to_string();
    }
    let mut end = MAX_SUBJECT_BYTES;
    while !subject.is_char_boundary(end) {
        end -= 1;
    }
    subject[..end].to_string()
}

/// Denial notes from a run's events, in event order: one per (reason, subject), `hits` the count,
/// `fix_change` the first counted event's.
fn denial_notes(events: &[OutboxEvent]) -> Vec<Note> {
    let mut notes: Vec<Note> = Vec::new();
    for event in events {
        let Some(denial) = denial_of(event) else {
            continue;
        };
        let reason = DenialReason::try_from(denial.reason)
            .map(|r| r.as_str_name().to_string())
            .unwrap_or_default();
        let subject = cap_subject(&denial.subject);
        if let Some(note) = notes
            .iter_mut()
            .find(|n| n.reason == reason && n.subject == subject)
        {
            note.hits += 1;
            continue;
        }
        let fix_change = denial
            .fix
            .as_ref()
            .and_then(|f| vam_spec::v1::FixChange::try_from(f.change).ok())
            .filter(|c| *c != vam_spec::v1::FixChange::Unspecified)
            .map(|c| c.as_str_name().to_string())
            .unwrap_or_default();
        notes.push(Note {
            kind: KIND_DENIAL,
            reason,
            subject,
            fix_change,
            hits: 1,
        });
    }
    notes
}

/// The run error text: `error` of the stored result, as a string or an object's `message`.
pub(crate) fn run_error_text(result_json: Option<&str>) -> String {
    let Some(text) = result_json else {
        return String::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return String::new();
    };
    let error = &value["error"];
    let s = error
        .as_str()
        .or_else(|| error["message"].as_str())
        .unwrap_or_default();
    s.trim().trim_matches('"').trim_start().to_string()
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' || c == ':'
}

/// The one advertised tool name the error text mentions, else empty (GN-R6). A name counts only
/// as a whole word, so `read` does not match `read_file`. The returned text is the host's own
/// tool name, never a slice of the error.
pub(crate) fn tool_named_in(error: &str, advertised: &[String]) -> String {
    let mut found: Vec<&str> = Vec::new();
    for name in advertised.iter().filter(|n| !n.is_empty()) {
        let whole_word = error.match_indices(name.as_str()).any(|(at, _)| {
            let before = error[..at].chars().next_back();
            let after = error[at + name.len()..].chars().next();
            !before.is_some_and(is_name_char) && !after.is_some_and(is_name_char)
        });
        if whole_word && !found.contains(&name.as_str()) {
            found.push(name);
        }
    }
    match found.as_slice() {
        [one] => cap_subject(one),
        _ => String::new(),
    }
}

/// Count of the run's main-lane user messages that start with the loop observation prefix.
pub(crate) fn count_loop_warnings(
    records: &[vam_storage::thread_log::Record],
    run_id: &str,
) -> i64 {
    use vam_storage::thread_log::{Part, MAIN_LANE};
    records
        .iter()
        .filter(|r| r.run == run_id && r.lane == MAIN_LANE)
        .filter_map(|r| r.message())
        .filter(|m| m.role == "user")
        .filter(|m| {
            m.parts.iter().any(|p| match p {
                Part::Text { text } => text.trim_start().starts_with(LOOP_OBSERVATION_PREFIX),
                _ => false,
            })
        })
        .count() as i64
}

/// Everything the writer maps from, already read.
pub(crate) struct RunRecords<'a> {
    pub events: &'a [OutboxEvent],
    pub error: &'a str,
    /// `None` when the thread log is not readable: loop warnings are skipped.
    pub loop_warnings: Option<i64>,
    pub advertised: &'a [String],
}

/// The notes of one run, in order, capped at [`MAX_NOTES_PER_RUN`] (GN-R3..R7, R9).
pub(crate) fn map_run(records: &RunRecords<'_>) -> Vec<Note> {
    let mut notes = denial_notes(records.events);
    if let Some(n) = records.loop_warnings.filter(|n| *n > 0) {
        notes.push(Note {
            kind: KIND_LOOP_WARNING,
            reason: String::new(),
            subject: String::new(),
            fix_change: String::new(),
            hits: n,
        });
    }
    let kind = if records.error.starts_with(LOOP_STOP_PREFIX) {
        Some(KIND_LOOP_STOP)
    } else if records.error.starts_with(REPAIR_BUDGET_PREFIX) {
        Some(KIND_REPAIR_BUDGET)
    } else {
        None
    };
    if let Some(kind) = kind {
        notes.push(Note {
            kind,
            reason: String::new(),
            subject: tool_named_in(records.error, records.advertised),
            fix_change: String::new(),
            hits: 1,
        });
    }
    notes.truncate(MAX_NOTES_PER_RUN);
    notes
}

// ---- writer ----------------------------------------------------------------------------------

impl SqliteWorkflowStore {
    /// Writes the gap notes of a run that has just reached a terminal state. Best effort: it never
    /// returns an error and never touches the run; a failure is logged and not retried (GN-R2,
    /// GN-R8). Call it once, after the terminal state is committed and the connection released.
    pub(crate) fn write_gap_notes(&self, run_id: &str) {
        match self.try_write_gap_notes(run_id) {
            Ok(_) => {}
            Err(e) => tracing::warn!(run_id, "gap notes not written: {e}"),
        }
    }

    pub(crate) fn try_write_gap_notes(&self, run_id: &str) -> Result<usize, OrchestratorError> {
        let (state, space_id, agent_urn, session_id, result_json, spec_json) = {
            let connection = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            connection.query_row(
                "SELECT state, space_id, agent_urn, session_id, result_json, spec_json
                 FROM runs WHERE run_id = ?1",
                params![run_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                },
            )?
        };
        if !crate::receipt::is_terminal(&state) {
            return Ok(0);
        }
        let agent_urn = agent_urn.unwrap_or_default();
        let events = self.read_outbox_for_run(run_id, 0)?;
        let error = run_error_text(result_json.as_deref());
        let loop_warnings = self.loop_warnings_of(run_id, session_id.as_deref());
        let advertised: Vec<String> = match (&session_id, error.is_empty()) {
            (Some(session), false) => self
                .get_tool_catalog(session)
                .map(|entries| entries.into_iter().map(|e| e.tool_name).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let notes = map_run(&RunRecords {
            events: &events,
            error: &error,
            loop_warnings,
            advertised: &advertised,
        });
        if notes.is_empty() {
            return Ok(0);
        }
        let agent_version = spec_json
            .as_deref()
            .and_then(|json| {
                vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", json)
                    .ok()
            })
            .and_then(|spec| {
                crate::policy_legacy::pinned_agent_version(&spec, &agent_urn)
                    .map(crate::security::version_text)
            })
            .unwrap_or_default();
        let now = crate::catalog::unix_timestamp();
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = connection.unchecked_transaction()?;
        let mut written = 0;
        for note in &notes {
            written += tx.execute(
                "INSERT OR IGNORE INTO gap_notes
                   (id, run_id, space_id, agent_urn, agent_version, kind, reason, subject,
                    fix_change, hits, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    crate::spaces::mint_id("gn_"),
                    run_id,
                    space_id,
                    agent_urn,
                    agent_version,
                    note.kind,
                    note.reason,
                    note.subject,
                    note.fix_change,
                    note.hits,
                    now,
                ],
            )?;
        }
        tx.commit()?;
        Ok(written)
    }

    /// Loop warnings in the run's thread log, `None` when the log cannot be read (logged).
    fn loop_warnings_of(&self, run_id: &str, session_id: Option<&str>) -> Option<i64> {
        let session_id = session_id?;
        // No workspace or thread for the run: nothing to read, not a failure.
        let (space, thread) =
            crate::run_checkpoint::thread_scope_for_session(self, session_id, run_id).ok()?;
        let plan = match crate::api::threads::live_plan_in(self, &space) {
            Ok(plan) => plan,
            Err(e) => {
                tracing::warn!(run_id, "gap notes: thread log not readable: {e}");
                return None;
            }
        };
        match crate::api::threads::load_thread(plan, space, thread) {
            Ok(Some(loaded)) => Some(count_loop_warnings(&loaded.records, run_id)),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(run_id, "gap notes: thread log not readable: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
