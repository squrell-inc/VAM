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
//! GN4 adds the agent's own note: with the harness switch `tools.noteGap` on, the guest tool
//! `note_gap` ends here ([`note_gap`]), which writes one `agent_note` row (source `agent`) at
//! once. Its `text` column is never served; only the report query reads the table.
//!
//! The writer is best effort. It runs after the terminal state is committed, never returns an
//! error and never changes the run: a failure is logged and not retried.

use chrono::{Duration, NaiveDate};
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
/// The run's last `choose_route` pick was `decline` (TR-R27).
pub const KIND_DECLINED: &str = "declined";
/// The agent's own note (GN4).
pub const KIND_AGENT_NOTE: &str = "agent_note";
/// `gap_notes.source`: written by vamd from its records, or by the agent's `note_gap`.
pub const SOURCE_HOST: &str = "host";
pub const SOURCE_AGENT: &str = "agent";

/// The host built-in agent tool (GN4).
pub const NOTE_GAP_TOOL: &str = "note_gap";
/// The harness switch that offers it; off by default.
pub const NOTE_GAP_SWITCH: &str = "tools.noteGap";
/// Hits of agent notes one run may write.
pub const MAX_AGENT_NOTES_PER_RUN: i64 = 3;
pub const MAX_WANTED_CHARS: usize = 120;
pub const MAX_WORKAROUND_CHARS: usize = 200;
/// The `why` values `note_gap` accepts.
pub const NOTE_GAP_WHY: &[&str] = &[
    "missing_tool",
    "missing_access",
    "missing_info",
    "missing_skill",
    "other",
];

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
        -- The writer reads a run's outbox events on every terminal run; without this index
        -- that read scans every run's events under the store lock.
        CREATE INDEX IF NOT EXISTS idx_outbox_run_sequence ON workflow_outbox(run_id, sequence);
        ",
    )?;
    // GN4: the agent's note keeps its second text and who wrote the row. Added to a table that
    // lacks them, once.
    for (column, definition) in [
        ("text", "text TEXT NOT NULL DEFAULT ''"),
        ("source", "source TEXT NOT NULL DEFAULT 'host'"),
    ] {
        let present: i64 = connection.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('gap_notes') WHERE name = ?1",
            params![column],
            |row| row.get(0),
        )?;
        if present == 0 {
            connection.execute_batch(&format!("ALTER TABLE gap_notes ADD COLUMN {definition};"))?;
        }
    }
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
    /// The route of the run's last `run_routes` row, if any (TR-R27). Never the why.
    pub last_route: Option<&'a str>,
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
    if records.last_route == Some("decline") {
        // Keep a slot for it: a run that ended by declining always shows as declined.
        notes.truncate(MAX_NOTES_PER_RUN - 1);
        notes.push(Note {
            kind: KIND_DECLINED,
            reason: String::new(),
            subject: String::new(),
            fix_change: String::new(),
            hits: 1,
        });
    }
    notes.truncate(MAX_NOTES_PER_RUN);
    notes
}

/// The agent version the run's spec pins for `agent_urn`, as text; empty when none.
fn pinned_version_text(spec_json: Option<&str>, agent_urn: &str) -> String {
    spec_json
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", json).ok()
        })
        .and_then(|spec| {
            crate::policy_legacy::pinned_agent_version(&spec, agent_urn)
                .map(crate::security::version_text)
        })
        .unwrap_or_default()
}

// ---- the agent's own note (GN4) --------------------------------------------------------------

/// Catalog entry: a host tool of the host's own, read-only. Kept by default (as the outbox
/// tools are) unless an agent rule names it; the harness switch decides whether it is offered.
pub fn note_gap_catalog_entry() -> crate::session::ToolCatalogEntry {
    crate::session::ToolCatalogEntry {
        tool_name: NOTE_GAP_TOOL.to_string(),
        command: "host".to_string(),
        entrypoint: NOTE_GAP_TOOL.to_string(),
        digest: vam_spec::validation::host_tool_digest(NOTE_GAP_TOOL),
        side_effect: vam_spec::v1::SideEffectClass::ReadOnly as i32,
        skill_name: String::new(),
        approval_required: false,
    }
}

/// The run's `tools.noteGap` switch from its stored spec. Missing or unreadable is off.
pub(crate) fn run_has_note_gap(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    store
        .get_run_spec_context(run_id)
        .ok()
        .and_then(|(spec_json, _, _)| spec_json)
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .and_then(|spec| vam_spec::harness::Harness::from_inputs(spec.inputs.as_ref()).ok())
        .is_some_and(|h| h.tools.note_gap)
}

/// What a `note_gap` call carries once checked: trimmed, plain, within its caps.
#[derive(Debug, PartialEq, Eq)]
struct CheckedNote {
    why: String,
    wanted: String,
    workaround: String,
}

fn check_note_args(args: &serde_json::Value) -> Result<CheckedNote, String> {
    let Some(map) = args.as_object() else {
        return Err("note_gap: the arguments must be an object.".to_string());
    };
    if let Some(extra) = map
        .keys()
        .find(|k| !matches!(k.as_str(), "wanted" | "why" | "workaround"))
    {
        return Err(format!(
            "note_gap: unexpected field '{extra}'. note_gap takes only wanted, why and workaround."
        ));
    }
    let field = |name: &str, max: usize, required: bool| -> Result<String, String> {
        let text = match map.get(name) {
            None | Some(serde_json::Value::Null) if !required => return Ok(String::new()),
            Some(serde_json::Value::String(text)) => text.trim(),
            _ => return Err(format!("note_gap: {name} must be a string.")),
        };
        if required && text.is_empty() {
            return Err(format!("note_gap: {name} cannot be empty."));
        }
        if text.chars().count() > max {
            return Err(format!(
                "note_gap: {name} must be at most {max} characters."
            ));
        }
        if !crate::change_proposal::plain(text) {
            return Err(format!("note_gap: {name} must be plain text."));
        }
        if crate::change_proposal::looks_like_link(text) {
            return Err(format!("note_gap: {name} cannot contain links."));
        }
        Ok(text.to_string())
    };
    let why = match map.get("why") {
        Some(serde_json::Value::String(why)) if NOTE_GAP_WHY.contains(&why.as_str()) => why.clone(),
        _ => {
            return Err(format!(
                "note_gap: why must be one of {}.",
                NOTE_GAP_WHY.join(", ")
            ))
        }
    };
    Ok(CheckedNote {
        why,
        wanted: field("wanted", MAX_WANTED_CHARS, true)?,
        workaround: field("workaround", MAX_WORKAROUND_CHARS, false)?,
    })
}

/// Run `note_gap` for `run_id`. Run, Space and agent come from the leased run, never from the
/// arguments. `Err` is the text of a tool error; nothing is written then. The answer holds no
/// note text (GN-R52).
pub fn note_gap(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &prost_types::Struct,
) -> Result<String, String> {
    if !run_has_note_gap(store, run_id) {
        return Err(format!(
            "note_gap is not enabled for this run (the harness switch {NOTE_GAP_SWITCH} is off)."
        ));
    }
    let note = check_note_args(&crate::playbook_activation::struct_to_json(args))?;
    let unavailable = |_: &dyn std::fmt::Debug| "note_gap is unavailable right now.".to_string();
    let connection = store
        .connection
        .lock()
        .map_err(|e| unavailable(&e.to_string()))?;
    let (space_id, agent_urn, spec_json) = connection
        .query_row(
            "SELECT space_id, agent_urn, spec_json FROM runs WHERE run_id = ?1",
            params![run_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .map_err(|e| unavailable(&e))?;
    let agent_urn = agent_urn.unwrap_or_default();
    let agent_version = pinned_version_text(spec_json.as_deref(), &agent_urn);
    let subject = cap_subject(&note.wanted);
    let tx = connection
        .unchecked_transaction()
        .map_err(|e| unavailable(&e))?;
    let spent: i64 = tx
        .query_row(
            "SELECT COALESCE(SUM(hits), 0) FROM gap_notes WHERE run_id = ?1 AND kind = ?2",
            params![run_id, KIND_AGENT_NOTE],
            |row| row.get(0),
        )
        .map_err(|e| unavailable(&e))?;
    if spent >= MAX_AGENT_NOTES_PER_RUN {
        return Err(format!(
            "note_gap: limit reached. A run may note {MAX_AGENT_NOTES_PER_RUN} gaps; carry on with the task."
        ));
    }
    let again = tx
        .execute(
            "UPDATE gap_notes SET hits = hits + 1
             WHERE run_id = ?1 AND kind = ?2 AND reason = ?3 AND subject = ?4",
            params![run_id, KIND_AGENT_NOTE, note.why, subject],
        )
        .map_err(|e| unavailable(&e))?;
    if again == 0 {
        tx.execute(
            "INSERT INTO gap_notes
               (id, run_id, space_id, agent_urn, agent_version, kind, reason, subject,
                fix_change, hits, created_at, text, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, '', 1, ?9, ?10, ?11)",
            params![
                crate::spaces::mint_id("gn_"),
                run_id,
                space_id,
                agent_urn,
                agent_version,
                KIND_AGENT_NOTE,
                note.why,
                subject,
                crate::catalog::unix_timestamp(),
                note.workaround,
                SOURCE_AGENT,
            ],
        )
        .map_err(|e| unavailable(&e))?;
    }
    tx.commit().map_err(|e| unavailable(&e))?;
    Ok(serde_json::json!({ "noted": true }).to_string())
}

// ---- writer ----------------------------------------------------------------------------------

impl SqliteWorkflowStore {
    /// Writes the gap notes of a run that has just reached a terminal state. Best effort: it never
    /// returns an error and never touches the run; a failure is logged and not retried (GN-R2,
    /// GN-R8). Call it once, after the terminal state is committed and the connection released.
    pub(crate) fn write_gap_notes(&self, run_id: &str) {
        // The same moment ends the run's live text (LS-R19).
        self.live.end_run(run_id);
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
        let last_route = match self.run_routes(run_id) {
            Ok(rows) => rows.last().map(|r| r.route.clone()),
            Err(e) => {
                tracing::warn!(run_id, "gap notes: routes not readable: {e}");
                None
            }
        };
        let notes = map_run(&RunRecords {
            events: &events,
            error: &error,
            loop_warnings,
            advertised: &advertised,
            last_route: last_route.as_deref(),
        });
        if notes.is_empty() {
            return Ok(0);
        }
        let agent_version = pinned_version_text(spec_json.as_deref(), &agent_urn);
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
                    fix_change, hits, created_at, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'host')",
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

// ---- read (GN-R11) ---------------------------------------------------------------------------

/// Most rows the route returns.
pub const MAX_ROWS: usize = 200;
/// Most agent urns one row lists.
pub const MAX_AGENT_URNS: usize = 5;
/// The longest range a read may span, in days.
pub const MAX_RANGE_DAYS: i64 = 92;
const DAY_SECONDS: i64 = 86_400;

/// One group of notes: the same kind, reason and subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapRow {
    pub kind: String,
    pub reason: String,
    pub subject: String,
    pub fix_change: String,
    pub runs: i64,
    pub hits: i64,
    pub agents: i64,
    pub agent_urns: Vec<String>,
    pub last_seen: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapReport {
    pub rows: Vec<GapRow>,
    /// Distinct runs with a note in the range.
    pub runs: i64,
    /// Note rows in the range.
    pub notes: i64,
}

fn invalid_range(message: &str) -> OrchestratorError {
    OrchestratorError::InvalidContract(format!("invalid_range: {message}"))
}

fn parse_day(field: &str, value: &str) -> Result<NaiveDate, OrchestratorError> {
    let well_formed = value.len() == 10
        && value.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    well_formed
        .then(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .flatten()
        .ok_or_else(|| invalid_range(&format!("{field} must be a date as YYYY-MM-DD")))
}

/// Reads the query: `to` defaults to `today` and `from` to 29 days before `to`, both inclusive
/// (GN-R12). Any failure is a 400 whose message starts `invalid_range`.
pub fn parse_range(
    from: Option<&str>,
    to: Option<&str>,
    today: NaiveDate,
) -> Result<(NaiveDate, NaiveDate), OrchestratorError> {
    fn blank(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|v| !v.is_empty())
    }
    let to_day = match blank(to) {
        Some(v) => parse_day("to", v)?,
        None => today,
    };
    let from_day = match blank(from) {
        Some(v) => parse_day("from", v)?,
        None => to_day - Duration::days(29),
    };
    if from_day > to_day {
        return Err(invalid_range("from must not be after to"));
    }
    if (to_day - from_day).num_days() + 1 > MAX_RANGE_DAYS {
        return Err(invalid_range(&format!(
            "from and to span more than {MAX_RANGE_DAYS} days"
        )));
    }
    Ok((from_day, to_day))
}

fn day_start(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .map(|t| t.and_utc().timestamp())
        .unwrap_or(0)
}

/// `created_at` as RFC 3339 UTC.
pub fn rfc3339(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

impl SqliteWorkflowStore {
    /// The notes created on the UTC days `from` to `to` inclusive, grouped by kind, reason and
    /// subject, most runs first (GN-R11). `agent` keeps only notes of that agent urn.
    pub fn gap_notes_report(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        agent: Option<&str>,
    ) -> Result<GapReport, OrchestratorError> {
        use std::collections::{BTreeSet, HashMap};
        let start = day_start(from);
        let end = day_start(to) + DAY_SECONDS;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut statement = connection.prepare(
            "SELECT run_id, agent_urn, kind, reason, subject, fix_change, hits, created_at
             FROM gap_notes
             WHERE created_at >= ?1 AND created_at < ?2 AND (?3 IS NULL OR agent_urn = ?3)
             ORDER BY created_at, rowid",
        )?;
        let notes = statement
            .query_map(params![start, end, agent], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        struct Group {
            row: GapRow,
            runs: BTreeSet<String>,
            agents: BTreeSet<String>,
        }
        let mut all_runs: BTreeSet<String> = BTreeSet::new();
        let mut groups: HashMap<(String, String, String), Group> = HashMap::new();
        let total_notes = notes.len() as i64;
        for (run_id, agent_urn, kind, reason, subject, fix_change, hits, created_at) in notes {
            all_runs.insert(run_id.clone());
            let group = groups
                .entry((kind.clone(), reason.clone(), subject.clone()))
                .or_insert_with(|| Group {
                    row: GapRow {
                        kind,
                        reason,
                        subject,
                        fix_change: String::new(),
                        runs: 0,
                        hits: 0,
                        agents: 0,
                        agent_urns: Vec::new(),
                        last_seen: 0,
                    },
                    runs: BTreeSet::new(),
                    agents: BTreeSet::new(),
                });
            if group.row.fix_change.is_empty() {
                group.row.fix_change = fix_change;
            }
            group.row.hits += hits;
            group.row.last_seen = group.row.last_seen.max(created_at);
            group.runs.insert(run_id);
            if !agent_urn.is_empty() {
                group.agents.insert(agent_urn);
            }
        }
        let mut rows: Vec<GapRow> = groups
            .into_values()
            .map(|mut g| {
                g.row.runs = g.runs.len() as i64;
                g.row.agents = g.agents.len() as i64;
                g.row.agent_urns = g.agents.into_iter().take(MAX_AGENT_URNS).collect();
                g.row
            })
            .collect();
        rows.sort_by(|a, b| {
            b.runs
                .cmp(&a.runs)
                .then(b.last_seen.cmp(&a.last_seen))
                .then_with(|| {
                    (&a.kind, &a.reason, &a.subject).cmp(&(&b.kind, &b.reason, &b.subject))
                })
        });
        rows.truncate(MAX_ROWS);
        Ok(GapReport {
            rows,
            runs: all_runs.len() as i64,
            notes: total_notes,
        })
    }
}

/// A gap note row as the work ledger reads it: id, kind, reason, hits, created_at.
pub(crate) type LedgerRow = (String, String, String, i64, i64);

/// One run's gap notes for the work ledger (ledger views LV1): id, kind, reason, hits and time,
/// never `subject`, `fix_change` or `text` (LV-R3, GN-R52). The query stays in this module so the
/// `text` column keeps one reader.
pub(crate) fn ledger_rows(
    conn: &Connection,
    run_id: &str,
) -> rusqlite::Result<Vec<rusqlite::Result<LedgerRow>>> {
    let mut statement =
        conn.prepare("SELECT id, kind, reason, hits, created_at FROM gap_notes WHERE run_id = ?1")?;
    let rows = statement
        .query_map([run_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect();
    Ok(rows)
}

#[cfg(test)]
mod tests;
