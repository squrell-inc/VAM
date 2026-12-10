//! Background agents, BG1 start (spec `spec/features/background-agents/1-start-review-apply.md`).
//!
//! `background_start` hands a long or side job to a background agent. The checks run before the
//! person's card ([`check`], read by `security.rs`'s gate) and again after approval, when
//! [`run`] records the job in one store transaction: a hidden copy Space whose files start from
//! the main Space's latest saved files, a `background` thread in it, a PENDING run with source
//! `background:<job_id>` and the brief as its only user message, the board link and the
//! `started` event. The queue pass starts the run ([`jobs_to_start`], [`prepare_start`]); the
//! tool answers at once. Review, Discard, Stop, expiry and Apply are later waves.
//!
//! The model of this module is `delegation.rs` (`check_with_limit`, `record_child`); the gate
//! is `ask_person`'s. Run, owner and Space come from the leased run and the host's rows, never
//! from the arguments.

use prost_types::value::Kind;
use prost_types::Struct;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

use crate::error::OrchestratorError;
use crate::session::ToolCatalogEntry;
use crate::workflow::SqliteWorkflowStore;

/// The tool's name, in the guest, the host catalog and the permission target.
pub const TOOL: &str = "background_start";
/// The permission target of the tool.
pub const TARGET: &str = "builtin:background_start";
/// `runs.source` of a background run is this prefix and the job id.
pub const SOURCE_PREFIX: &str = "background:";
/// Prefix of a job id.
pub const JOB_PREFIX: &str = "bg_";

/// Longest title, in characters (BG-R1).
pub const MAX_TITLE_CHARS: usize = 120;
/// Longest brief, in bytes (BG-R1).
pub const MAX_MESSAGE_BYTES: usize = 8 * 1024;
/// Open jobs one main Space may have (locked decision 8).
pub const MAX_OPEN_PER_SPACE: u32 = 2;
/// Open jobs one person may have (locked decision 8).
pub const MAX_OPEN_PER_PERSON: u32 = 4;
/// Characters of the brief the card shows (BG-R5).
pub const CARD_BRIEF_CHARS: usize = 300;

/// Job states (design §3). Open means one of the first four.
pub const STATE_RUNNING: &str = "running";
pub const STATE_REVIEW: &str = "review";
pub const STATE_APPLYING: &str = "applying";
pub const STATE_FAILED: &str = "failed";
pub const STATE_APPLIED: &str = "applied";
pub const STATE_DISCARDED: &str = "discarded";
pub const STATE_EXPIRED: &str = "expired";
/// SQL for "an open job": `running`, `review`, `applying` or `failed` (BG-R4).
const OPEN_STATES: &str = "('running','review','applying','failed')";

/// What the tool answers once the job is recorded (BG-R7).
pub const ANSWER_STARTED: &str = "started";
/// The event of a job that was recorded (BG-R32).
pub const EVENT_STARTED: &str = "vam.v1.background.started";

/// Why the card cannot offer "always": a start is approved each time (locked decision 5).
pub const LOCKED_REASON: &str = "a background job is approved each time";
/// The rejection reason a denied start carries to the model (BG-R5): nothing was started.
pub const NOT_STARTED_REASON: &str = "background job not started: the person did not approve it";

/// `<code>: <advice>`, the typed tool error shape (`delegation.rs` `refuse`).
fn refuse(code: &str, advice: impl std::fmt::Display) -> String {
    format!("{code}: {advice}")
}

/// A run, or its place, that could not be read: the call fails closed.
fn unchecked(what: &str) -> String {
    refuse(
        "background_unchecked",
        format!("{what} could not be checked, so nothing was started"),
    )
}

/// The `background_not_here` refusal (BG-R3).
fn not_here() -> String {
    refuse(
        "background_not_here",
        "a background job can be started only from a person's own task, not from a shared App, \
         a background job or a delegated run",
    )
}

// ---------------------------------------------------------------------------------------------
// Tables (BG-R10)
// ---------------------------------------------------------------------------------------------

/// Creates the table. Safe to run on every start. `spaces.hidden_for_job` is added by
/// `spaces::initialize_schema`.
pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS background_jobs (
            job_id TEXT PRIMARY KEY NOT NULL,
            owner_user_id TEXT NOT NULL,
            agent_urn TEXT NOT NULL,
            main_space_id TEXT NOT NULL,
            main_thread_id TEXT NOT NULL,
            parent_run_id TEXT NOT NULL,
            copy_space_id TEXT NOT NULL,
            copy_thread_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            title TEXT NOT NULL,
            base_manifest TEXT NOT NULL DEFAULT '',
            state TEXT NOT NULL,
            plan_step TEXT,
            changed_files TEXT,
            conflicts TEXT,
            review_approval_id TEXT,
            created_at INTEGER NOT NULL,
            review_at INTEGER,
            decided_at INTEGER,
            caller_json TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_background_jobs_main
            ON background_jobs(main_space_id, state);
        CREATE INDEX IF NOT EXISTS idx_background_jobs_owner
            ON background_jobs(owner_user_id, state);
        CREATE INDEX IF NOT EXISTS idx_background_jobs_thread
            ON background_jobs(main_thread_id);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_background_jobs_run ON background_jobs(run_id);
        ",
    )?;
    Ok(())
}

/// One `background_jobs` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    pub job_id: String,
    pub owner_user_id: String,
    pub agent_urn: String,
    pub main_space_id: String,
    pub main_thread_id: String,
    pub parent_run_id: String,
    pub copy_space_id: String,
    pub copy_thread_id: String,
    pub run_id: String,
    pub title: String,
    pub base_manifest: String,
    pub state: String,
    pub plan_step: Option<String>,
    pub created_at: i64,
}

const COLUMNS: &str = "job_id, owner_user_id, agent_urn, main_space_id, main_thread_id, \
     parent_run_id, copy_space_id, copy_thread_id, run_id, title, base_manifest, state, \
     plan_step, created_at";

fn row_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<JobRow> {
    Ok(JobRow {
        job_id: row.get(0)?,
        owner_user_id: row.get(1)?,
        agent_urn: row.get(2)?,
        main_space_id: row.get(3)?,
        main_thread_id: row.get(4)?,
        parent_run_id: row.get(5)?,
        copy_space_id: row.get(6)?,
        copy_thread_id: row.get(7)?,
        run_id: row.get(8)?,
        title: row.get(9)?,
        base_manifest: row.get(10)?,
        state: row.get(11)?,
        plan_step: row.get(12)?,
        created_at: row.get(13)?,
    })
}

impl SqliteWorkflowStore {
    /// A job by id.
    pub fn get_background_job(&self, job_id: &str) -> Result<Option<JobRow>, OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(c.query_row(
            &format!("SELECT {COLUMNS} FROM background_jobs WHERE job_id = ?1"),
            [job_id],
            row_from,
        )
        .optional()?)
    }

    /// The jobs a main thread started, oldest first.
    pub fn list_background_jobs_for_thread(
        &self,
        main_thread_id: &str,
    ) -> Result<Vec<JobRow>, OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut stmt = c.prepare(&format!(
            "SELECT {COLUMNS} FROM background_jobs WHERE main_thread_id = ?1
             ORDER BY created_at, rowid"
        ))?;
        let rows = stmt
            .query_map([main_thread_id], row_from)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

// ---------------------------------------------------------------------------------------------
// Catalog entry
// ---------------------------------------------------------------------------------------------

/// A host tool of the host's own that acts outside the run, so a policy `ask` raises the
/// approval card first. Decided like any built-in (a deny rule or `default: deny` leaves it
/// out); the gate in `security.rs` forces its own card whatever the rule says.
pub fn catalog_entry() -> ToolCatalogEntry {
    ToolCatalogEntry {
        tool_name: TOOL.to_string(),
        command: "host".to_string(),
        entrypoint: TOOL.to_string(),
        digest: vam_spec::validation::host_tool_digest(TOOL),
        side_effect: vam_spec::v1::SideEffectClass::MutableExternal as i32,
        skill_name: String::new(),
        approval_required: false,
    }
}

// ---------------------------------------------------------------------------------------------
// Checks (BG-R2, R3, R4)
// ---------------------------------------------------------------------------------------------

/// What the checks resolved, for the record. Holds no rows of its own.
#[derive(Debug, Clone)]
pub struct Checked {
    pub owner_user_id: String,
    pub parent_run_id: String,
    pub parent_agent_urn: String,
    pub main_space_id: String,
    pub main_thread_id: String,
    pub title: String,
    pub message: String,
    pub step: Option<String>,
    /// The main Space's pinned agent version, which the copy starts on (BG-R9).
    pub agent_version: Option<String>,
    /// The main run's request: the copy's run takes its agent version and budgets from it.
    pub parent_spec: vam_spec::v1::RunSpec,
    /// The asking run's caller, re-read now; the copy's run starts as a copy of it.
    pub caller: crate::inbox::QueuedCaller,
}

fn string_arg(args: &Struct, key: &str) -> Result<Option<String>, String> {
    match args.fields.get(key).and_then(|v| v.kind.as_ref()) {
        None | Some(Kind::NullValue(_)) => Ok(None),
        Some(Kind::StringValue(text)) => Ok(Some(text.clone())),
        Some(_) => Err(refuse(
            "background_invalid",
            format!("{key} must be a string"),
        )),
    }
}

/// The argument shape (BG-R2): `title` 1 to 120 characters with no control characters,
/// `message` 1 byte to 8 KiB, `step` at most 64 characters. `(title, message, step)`.
fn check_shape(args: &Struct) -> Result<(String, String, Option<String>), String> {
    let invalid = |advice: String| refuse("background_invalid", advice);
    let title = string_arg(args, "title")?.unwrap_or_default();
    let title = title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return Err(invalid(format!(
            "title must be 1 to {MAX_TITLE_CHARS} characters"
        )));
    }
    if title.chars().any(char::is_control) {
        return Err(invalid("title must not contain control characters".into()));
    }
    let message = string_arg(args, "message")?.unwrap_or_default();
    if message.trim().is_empty() || message.len() > MAX_MESSAGE_BYTES {
        return Err(invalid(format!(
            "message must be 1 to {MAX_MESSAGE_BYTES} bytes"
        )));
    }
    let step = string_arg(args, "step")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if step
        .as_deref()
        .is_some_and(|s| s.chars().count() > crate::task_board::STEP_REF_MAX_CHARS)
    {
        return Err(invalid(format!(
            "step must be at most {} characters",
            crate::task_board::STEP_REF_MAX_CHARS
        )));
    }
    Ok((title.to_string(), message, step))
}

/// `Some(typed refusal)` when this run may not start a background job (BG-R3): not a person's
/// own task (a background run, a delegated child, a report run, a trigger other than the
/// schedule) or a shared App's run. The refusal is read from the run's host rows alone, so the
/// gate can give it before Cedar's own answer, whatever the policy says. A row that cannot be
/// read refuses too (fail closed).
pub fn not_here_refusal(store: &SqliteWorkflowStore, run_id: &str) -> Option<String> {
    if run_id.trim().is_empty() {
        return Some(unchecked("the run"));
    }
    let Ok(source) = store.run_source(run_id) else {
        return Some(unchecked("the run"));
    };
    let Ok(shared_app) = store.run_shared_app_id(run_id) else {
        return Some(unchecked("the run"));
    };
    (!crate::delegation::may_hand_off(source.as_deref(), shared_app.is_some())).then(not_here)
}

/// Every refusal of `background_start` before the card and again after it, in the approved
/// order: run source, argument shape, Space, limit (BG-R2 to R4). It only reads: a refusal
/// records no Space, thread, run, job, card or event.
pub fn check(store: &SqliteWorkflowStore, run_id: &str, args: &Struct) -> Result<Checked, String> {
    check_with_limits(store, run_id, args, MAX_OPEN_PER_SPACE, MAX_OPEN_PER_PERSON)
}

pub(crate) fn check_with_limits(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &Struct,
    per_space: u32,
    per_person: u32,
) -> Result<Checked, String> {
    // 1. Run source (BG-R3): only a person's own task, as `delegate_run`'s rule reads it.
    if let Some(refusal) = not_here_refusal(store, run_id) {
        return Err(refusal);
    }
    let owner = store
        .run_owner_user_id(run_id)
        .ok()
        .filter(|o| !o.trim().is_empty())
        .ok_or_else(|| unchecked("the run's owner"))?;
    let owner = crate::owner::resolved_owner(&owner).to_string();
    // The person who started the run, as they are now: a revoked key or a deactivated user
    // starts nothing. An App key's run is the App's, not a person's own work.
    let stored_caller = store
        .run_caller(run_id)
        .ok()
        .flatten()
        .ok_or_else(|| unchecked("the person who started the run"))?;
    let live = stored_caller.to_caller(store).map_err(|e| {
        refuse(
            "background_unchecked",
            format!("the person who started this run could not be checked ({e}), so nothing was started"),
        )
    })?;
    if crate::owner::resolved_owner(&live.owner_user_id) != owner {
        return Err(unchecked("the person who started the run"));
    }
    if live.app_id.is_some() {
        return Err(not_here());
    }
    // 2. Argument shape (BG-R2).
    let (title, message, step) = check_shape(args)?;
    // 3. The run's place: the Space it runs in, never an App's.
    let (spec_json, _, agent) = store
        .get_run_spec_context(run_id)
        .map_err(|_| unchecked("the run's agent and Space"))?;
    let parent_agent = agent
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| unchecked("the run's agent"))?;
    let parent_spec = spec_json
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .ok_or_else(|| unchecked("the run's Space"))?;
    let main_space_id = parent_spec.space_id.trim().to_string();
    if main_space_id.is_empty() {
        return Err(unchecked("the run's Space"));
    }
    let space = store
        .get_space(&owner, &main_space_id)
        .map_err(|_| unchecked("the run's Space"))?;
    if space.hidden_for_job.is_some() || store.is_shared_app_space(&space) {
        return Err(not_here());
    }
    // 4. Limit (BG-R4): open jobs of this Space and of this person.
    let (in_space, for_person) = {
        let c = store
            .connection
            .lock()
            .map_err(|_| unchecked("the store"))?;
        open_counts(&c, &owner, &main_space_id).map_err(|_| unchecked("the open jobs"))?
    };
    if let Some(over) = limit_refusal(in_space, for_person, per_space, per_person) {
        return Err(over);
    }
    Ok(Checked {
        owner_user_id: owner,
        parent_run_id: run_id.to_string(),
        parent_agent_urn: parent_agent,
        main_thread_id: parent_spec.thread_id.trim().to_string(),
        main_space_id,
        title,
        message,
        step,
        agent_version: space.agent_version,
        parent_spec,
        caller: stored_caller,
    })
}

/// Open jobs of one Space and of one person (open = `running`, `review`, `applying`, `failed`).
fn open_counts(c: &Connection, owner: &str, main_space: &str) -> rusqlite::Result<(u32, u32)> {
    let in_space: u32 = c.query_row(
        &format!(
            "SELECT COUNT(*) FROM background_jobs WHERE main_space_id = ?1 AND state IN {OPEN_STATES}"
        ),
        [main_space],
        |row| row.get(0),
    )?;
    let for_person: u32 = c.query_row(
        &format!(
            "SELECT COUNT(*) FROM background_jobs WHERE owner_user_id = ?1 AND state IN {OPEN_STATES}"
        ),
        [owner],
        |row| row.get(0),
    )?;
    Ok((in_space, for_person))
}

fn limit_refusal(
    in_space: u32,
    for_person: u32,
    per_space: u32,
    per_person: u32,
) -> Option<String> {
    if in_space >= per_space {
        return Some(refuse(
            "background_limit",
            format!(
                "this Space already has {in_space} open background job(s) (limit {per_space}); \
                 wait for one to be reviewed"
            ),
        ));
    }
    if for_person >= per_person {
        return Some(refuse(
            "background_limit",
            format!(
                "you already have {for_person} open background job(s) (limit {per_person}); \
                 wait for one to be reviewed"
            ),
        ));
    }
    None
}

// ---------------------------------------------------------------------------------------------
// The card (BG-R5)
// ---------------------------------------------------------------------------------------------

/// A plain line of the brief for the card: control characters other than a line break become
/// spaces, so the model's text cannot shape the card around it.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect()
}

/// The text of the start card: the title, the first 300 characters of the brief and the line
/// that files land only after review.
pub fn approval_message(title: &str, message: &str) -> String {
    let brief: String = plain(message).chars().take(CARD_BRIEF_CHARS).collect();
    let more = if message.chars().count() > CARD_BRIEF_CHARS {
        "…"
    } else {
        ""
    };
    format!(
        "Start background job: {title}\n\n{brief}{more}\n\n\
         The files land in this Space only after you review them."
    )
}

/// "Background: <title>" for a run that is a background job's (BG-R9): the name a tool approval
/// of that run carries. `None` for any other run.
pub fn run_title(store: &SqliteWorkflowStore, run_id: &str) -> Option<String> {
    let source = store.run_source(run_id).ok().flatten()?;
    let job_id = source.strip_prefix(SOURCE_PREFIX)?;
    let job = store.get_background_job(job_id).ok().flatten()?;
    Some(format!("Background: {}", job.title))
}

// ---------------------------------------------------------------------------------------------
// Recording the job (BG-R6, R7, R8, R33)
// ---------------------------------------------------------------------------------------------

/// What the tool answers: `{status: "started", backgroundId, threadId}` (BG-R7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub job_id: String,
    pub thread_id: String,
    /// The not-linked line for a `step` that is not on the board (BG-R33); `None` otherwise.
    pub step_note: Option<String>,
}

impl Answer {
    pub fn to_json(&self) -> String {
        json!({
            "status": ANSWER_STARTED,
            "backgroundId": self.job_id,
            "threadId": self.thread_id,
            "note": "The background agent works on this in its own thread. Its changes land in \
                     this Space only after the user reviews them. End your turn now unless \
                     there is other work to do.",
        })
        .to_string()
    }

    /// The tool result: the JSON, then the not-linked line when the step was not on the board.
    pub fn to_text(&self) -> String {
        match &self.step_note {
            Some(note) => format!("{}\n{note}", self.to_json()),
            None => self.to_json(),
        }
    }
}

fn missing_call_id() -> String {
    refuse(
        "background_call_id_missing",
        "the call has no id, so it cannot be told from a repeat; nothing was started",
    )
}

/// The idempotency key of the job's run: the same parent run and call id are one job (BG-R8).
fn run_key(parent_run_id: &str, call: &str) -> String {
    format!("{SOURCE_PREFIX}{parent_run_id}:{call}")
}

/// The job a call recorded before (the same parent run and call id), `None` for a new call.
fn replay(
    store: &SqliteWorkflowStore,
    owner: &str,
    parent_run_id: &str,
    call: &str,
) -> Result<Option<Answer>, String> {
    let c = store
        .connection
        .lock()
        .map_err(|_| unchecked("the store"))?;
    replay_on(&c, owner, parent_run_id, call)
}

fn replay_on(
    c: &Connection,
    owner: &str,
    parent_run_id: &str,
    call: &str,
) -> Result<Option<Answer>, String> {
    let earlier: Option<(String, String)> = c
        .query_row(
            "SELECT j.job_id, j.copy_thread_id FROM runs r \
             JOIN background_jobs j ON j.run_id = r.run_id \
             WHERE r.owner_user_id = ?1 AND r.idempotency_key = ?2",
            params![owner, run_key(parent_run_id, call)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| unchecked("the earlier job"))?;
    Ok(earlier.map(|(job_id, thread_id)| Answer {
        job_id,
        thread_id,
        step_note: None,
    }))
}

/// The request the background run starts from: the main run's agent and pinned version, its
/// budgets, the copy's Space and thread, and the brief as the only user message. Nothing of the
/// main conversation is carried (BG-R7, BG-R9).
fn copy_spec(
    run_id: &str,
    checked: &Checked,
    space_id: &str,
    thread_id: &str,
    start_key: &str,
) -> vam_spec::v1::RunSpec {
    let mut inputs = Struct::default();
    inputs.fields.insert(
        "prompt".to_string(),
        prost_types::Value {
            kind: Some(Kind::StringValue(checked.message.clone())),
        },
    );
    let parent = &checked.parent_spec;
    let agent_ref = vam_spec::v1::ResourceRef {
        resource_id: parent
            .agent_ref
            .as_ref()
            .and_then(|r| r.resource_id.clone())
            .or_else(|| {
                Some(vam_spec::v1::ResourceId {
                    urn: checked.parent_agent_urn.clone(),
                })
            }),
        version: parent.agent_ref.as_ref().and_then(|r| r.version.clone()),
        ..Default::default()
    };
    vam_spec::v1::RunSpec {
        run_id: Some(vam_spec::v1::ResourceId {
            urn: run_id.to_string(),
        }),
        agent_ref: Some(agent_ref),
        workspace_ref_uri: format!("volume://{space_id}"),
        space_id: space_id.to_string(),
        thread_id: thread_id.to_string(),
        thread_ref: thread_id.to_string(),
        inputs: Some(inputs),
        idempotency_key: start_key.to_string(),
        max_duration: parent.max_duration,
        max_financial_budget: parent.max_financial_budget.clone(),
        ..Default::default()
    }
}

fn drive9_layout() -> vam_storage::Drive9Layout {
    vam_storage::Drive9Layout::new(crate::api::drive9_root())
}

/// Answer for a `background_start` call after the approval. `Err` is the text of a typed tool
/// error. A replay (same parent run and call id) gets its first answer back before any check;
/// otherwise the checks decide, and on a pass the job is recorded before the answer and the
/// queue starter is woken to start the run.
pub fn run(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &Struct,
    call_id: &str,
) -> Result<String, String> {
    run_with(store, &drive9_layout(), run_id, args, call_id)
}

pub(crate) fn run_with(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    run_id: &str,
    args: &Struct,
    call_id: &str,
) -> Result<String, String> {
    let call = call_id.trim();
    if call.is_empty() {
        return Err(missing_call_id());
    }
    if let Ok(owner) = store.run_owner_user_id(run_id) {
        let owner = crate::owner::resolved_owner(&owner).to_string();
        if let Some(answer) = replay(store, &owner, run_id, call)? {
            return Ok(answer.to_json());
        }
    }
    let checked = check(store, run_id, args)?;
    let answer = record(
        store,
        layout,
        &checked,
        call,
        MAX_OPEN_PER_SPACE,
        MAX_OPEN_PER_PERSON,
    )?;
    store.queue_wake.notify_one();
    Ok(answer.to_text())
}

/// Records the job in one store step, before the tool answers (BG-R6, R7, R33): the hidden copy
/// Space, a `background` thread in it, the PENDING run with source `background:<job_id>`, the
/// job row, the board link and the `started` event. The caps are counted again inside the same
/// transaction, so two calls at once cannot pass them (BG-R4). The copy's files are written
/// first (a new manifest over the same chunks); a failed record removes that tree again.
pub(crate) fn record(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    checked: &Checked,
    call: &str,
    per_space: u32,
    per_person: u32,
) -> Result<Answer, String> {
    let owner = crate::owner::resolved_owner(&checked.owner_user_id).to_string();
    let job_id = crate::spaces::mint_id(JOB_PREFIX);
    let copy_space_id = crate::spaces::mint_id(crate::spaces::SPACE_PREFIX);
    let run_key = run_key(&checked.parent_run_id, call);
    let start_key = format!("background-start:{}:{call}", checked.parent_run_id);

    // The main Space's latest saved files, read now: the copy and `base_manifest` agree.
    let chunks = vam_storage::ChunkStore::new(layout.clone());
    let manifests = vam_storage::ManifestManager::new(layout.clone(), chunks);
    let base = manifests
        .read_head(&checked.main_space_id)
        .map_err(|_| unchecked("the Space's files"))?
        .unwrap_or_default();
    manifests
        .copy_files_without_vam(&checked.main_space_id, &base, &copy_space_id)
        .map_err(|_| unchecked("the Space's files"))?;
    let remove_copy = || crate::app_retention::remove_space_tree_in(layout, &copy_space_id);

    let mut caller = checked.caller.clone();
    caller.source = Some(crate::api::run_start::RunSource::Background {
        job_id: job_id.clone(),
    });
    caller.credential_id = None;
    caller.not_after = None;
    let caller_json = match serde_json::to_string(&caller) {
        Ok(json) => json,
        Err(_) => {
            remove_copy();
            return Err(unchecked("the person who asked"));
        }
    };

    let recorded = record_in_store(
        store,
        checked,
        &owner,
        &job_id,
        &copy_space_id,
        &base,
        &caller,
        &caller_json,
        &run_key,
        &start_key,
        per_space,
        per_person,
    );
    match recorded {
        Ok(Recorded::New(answer)) => Ok(answer),
        // The same call was recorded in between: its job stands, this copy goes.
        Ok(Recorded::Replay(answer)) => {
            remove_copy();
            Ok(answer)
        }
        Err(e) => {
            remove_copy();
            Err(e)
        }
    }
}

enum Recorded {
    New(Answer),
    Replay(Answer),
}

#[allow(clippy::too_many_arguments)] // one transaction's inputs
fn record_in_store(
    store: &SqliteWorkflowStore,
    checked: &Checked,
    owner: &str,
    job_id: &str,
    copy_space_id: &str,
    base: &str,
    caller: &crate::inbox::QueuedCaller,
    caller_json: &str,
    run_key: &str,
    start_key: &str,
    per_space: u32,
    per_person: u32,
) -> Result<Recorded, String> {
    let c = store
        .connection
        .lock()
        .map_err(|_| unchecked("the store"))?;
    let tx = c
        .unchecked_transaction()
        .map_err(|_| unchecked("the store"))?;
    let db = |_: rusqlite::Error| unchecked("the store");

    // The same call again: the job it recorded, nothing new (BG-R8).
    let call = run_key
        .strip_prefix(&format!("{SOURCE_PREFIX}{}:", checked.parent_run_id))
        .unwrap_or_default();
    if let Some(answer) = replay_on(&tx, owner, &checked.parent_run_id, call)? {
        return Ok(Recorded::Replay(answer));
    }
    // The caps again, under the same lock as the insert (BG-R4).
    let (in_space, for_person) = open_counts(&tx, owner, &checked.main_space_id).map_err(db)?;
    if let Some(over) = limit_refusal(in_space, for_person, per_space, per_person) {
        return Err(over);
    }

    let space = crate::spaces::create_hidden_space_in(
        &tx,
        owner,
        copy_space_id,
        Some(&checked.parent_agent_urn),
        checked.agent_version.as_deref(),
        &format!("Background: {}", checked.title),
        job_id,
    )
    .map_err(|_| unchecked("the copy Space"))?;
    let thread = crate::spaces::create_background_thread_in(
        &tx,
        owner,
        &space.space_id,
        &checked.title,
        &crate::spaces::SubAgentOrigin {
            from_space_id: checked.main_space_id.clone(),
            from_thread_id: checked.main_thread_id.clone(),
            from_run_id: checked.parent_run_id.clone(),
            started_by_agent_urn: checked.parent_agent_urn.clone(),
        },
    )
    .map_err(|_| unchecked("the background thread"))?;

    let run_id = format!(
        "urn:vam:run:local.vam.dev/acme/run-{}",
        crate::spaces::mint_id("b").to_lowercase()
    );
    let spec = copy_spec(
        &run_id,
        checked,
        &space.space_id,
        &thread.thread_id,
        start_key,
    );
    let spec_json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec)
        .map_err(|_| unchecked("the background run"))?;
    let now = crate::catalog::unix_timestamp();
    let source = crate::api::run_start::RunSource::Background {
        job_id: job_id.to_string(),
    }
    .record();
    // A PENDING run with no session, as a delegated child's: readable as a run at once, and
    // adopted by `start_run` when the queue starter starts it.
    tx.execute(
        "INSERT INTO runs (run_id, state, revision, spec_json, session_id, agent_urn, \
         idempotency_key, owner_principal, owner_user_id, source, created_at) \
         VALUES (?1, 'PENDING', 0, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            run_id,
            spec_json,
            checked.parent_agent_urn,
            run_key,
            caller.principal,
            owner,
            source,
            now
        ],
    )
    .map_err(db)?;
    crate::workflow::append_outbox(&tx, &run_id, "vam.v1.run.created", "queued")
        .map_err(|_| unchecked("the background run"))?;
    tx.execute(
        "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id, \
         main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, \
         base_manifest, state, created_at, caller_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            job_id,
            owner,
            checked.parent_agent_urn,
            checked.main_space_id,
            checked.main_thread_id,
            checked.parent_run_id,
            space.space_id,
            thread.thread_id,
            run_id,
            checked.title,
            base,
            STATE_RUNNING,
            now,
            caller_json
        ],
    )
    .map_err(db)?;
    // The step the agent named is linked in the same store step (BG-R33): the job cannot end
    // before the link exists. A step that is not on the board, or a board that cannot be
    // written, leaves the job unlinked and never fails the call.
    let link = crate::task_board::link_in_tx(
        &tx,
        &crate::task_board::HandOff {
            space_id: checked.main_space_id.clone(),
            thread_id: checked.main_thread_id.clone(),
            run_id: checked.parent_run_id.clone(),
            kind: crate::task_board::LINK_BACKGROUND,
            link_id: job_id.to_string(),
            assignee: "background".to_string(),
            label: "background job".to_string(),
        },
        checked.step.as_deref(),
    );
    if link.linked() {
        tx.execute(
            "UPDATE background_jobs SET plan_step = ?2 WHERE job_id = ?1",
            params![job_id, checked.step],
        )
        .map_err(db)?;
    }
    // `started` goes to the parent run's outbox in the same step (BG-R32): ids and state only.
    let payload = json!({
        "jobId": job_id,
        "title": checked.title,
        "threadId": thread.thread_id,
        "state": STATE_RUNNING,
    })
    .to_string();
    crate::workflow::append_outbox(&tx, &checked.parent_run_id, EVENT_STARTED, &payload)
        .map_err(db)?;
    let started_seq = tx.last_insert_rowid();
    tx.commit().map_err(db)?;
    drop(c);

    if let Some(pending) = link.pending {
        pending.publish(store);
    }
    if let Some(bus) = store.event_bus() {
        bus.publish(crate::events::cloud_event_from_raw(
            &checked.parent_run_id,
            started_seq,
            EVENT_STARTED,
            &payload,
        ));
    }
    Ok(Recorded::New(Answer {
        job_id: job_id.to_string(),
        thread_id: thread.thread_id,
        step_note: link.note,
    }))
}

// ---------------------------------------------------------------------------------------------
// Starting the run (BG-R7)
// ---------------------------------------------------------------------------------------------

/// Jobs recorded whose run has not started yet, oldest first: `running` with a PENDING run
/// that has no session. The queue pass starts them, also after a restart.
pub fn jobs_to_start(store: &SqliteWorkflowStore) -> Vec<String> {
    let Ok(c) = store.connection.lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = c.prepare(
        "SELECT j.job_id FROM background_jobs j JOIN runs r ON r.run_id = j.run_id
         WHERE j.state = 'running' AND r.state = 'PENDING' AND r.session_id IS NULL
         ORDER BY j.created_at, j.rowid",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], |row| row.get::<_, String>(0))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// What the starter needs to start a job's run: the caller copy, re-checked now (a revoked key
/// or a deactivated user starts nothing), and the recorded request.
pub struct JobStart {
    pub run_id: String,
    pub caller: crate::api::run_start::RunCaller,
    pub spec: vam_spec::v1::RunSpec,
}

/// Reads and re-checks a recorded job. `None` when it cannot start; the job and its run then
/// say why ([`not_started`]).
pub fn prepare_start(store: &SqliteWorkflowStore, job_id: &str) -> Option<JobStart> {
    let job = store.get_background_job(job_id).ok().flatten()?;
    let caller_json: Option<String> = store.connection.lock().ok().and_then(|c| {
        c.query_row(
            "SELECT caller_json FROM background_jobs WHERE job_id = ?1",
            [job_id],
            |row| row.get(0),
        )
        .ok()
        .flatten()
    });
    let Some(stored) =
        caller_json.and_then(|j| serde_json::from_str::<crate::inbox::QueuedCaller>(&j).ok())
    else {
        not_started(store, &job, "the background run has no caller to start as");
        return None;
    };
    let caller = match stored.to_caller(store) {
        Ok(caller) => caller,
        Err(e) => {
            not_started(
                store,
                &job,
                &format!("the background run was not started: {e}"),
            );
            return None;
        }
    };
    let spec = store
        .get_run_spec_context(&job.run_id)
        .ok()
        .and_then(|(json, _, _)| json)
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        });
    let Some(spec) = spec else {
        not_started(store, &job, "the background run's request is unreadable");
        return None;
    };
    Some(JobStart {
        run_id: job.run_id,
        caller,
        spec,
    })
}

/// A job whose run cannot start: its PENDING run ends FAILED with the message and the job reads
/// `failed`. Review and Discard of a failed job are a later wave.
pub fn not_started(store: &SqliteWorkflowStore, job: &JobRow, message: &str) {
    tracing::warn!("background: {}: not started: {message}", job.job_id);
    if let Err(e) = store.fail_queued_run(&job.run_id, message) {
        tracing::warn!("background: {}: run not failed: {e}", job.job_id);
    }
    if let Ok(c) = store.connection.lock() {
        let _ = c.execute(
            "UPDATE background_jobs SET state = ?2 WHERE job_id = ?1 AND state = 'running'",
            params![job.job_id, STATE_FAILED],
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------------------------

/// `children` entries of a main thread's jobs, oldest first (BG-R15):
/// `{kind: "background", jobId, spaceId, threadId, label, agentUrn, agentLabel, state}`.
pub fn children_json(
    store: &SqliteWorkflowStore,
    owner: &str,
    main_thread_id: &str,
) -> Vec<serde_json::Value> {
    let owner = crate::owner::resolved_owner(owner).to_string();
    let rows = match store.list_background_jobs_for_thread(main_thread_id) {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("background: jobs of {main_thread_id} not read: {e}");
            return Vec::new();
        }
    };
    rows.into_iter()
        .filter(|row| crate::owner::resolved_owner(&row.owner_user_id) == owner)
        .map(|row| {
            let label = store
                .get_thread(&row.owner_user_id, &row.copy_space_id, &row.copy_thread_id)
                .ok()
                .map(|t| t.label)
                .filter(|l| !l.trim().is_empty())
                .unwrap_or_else(|| row.title.clone());
            json!({
                "kind": "background",
                "jobId": row.job_id,
                "spaceId": row.copy_space_id,
                "threadId": row.copy_thread_id,
                "label": label,
                "agentUrn": row.agent_urn,
                "agentLabel": crate::delegation::agent_label(store, &row.owner_user_id, &row.agent_urn),
                "state": row.state,
            })
        })
        .collect()
}

/// The jobs a run started, for its receipt (BG-R35): title and job id.
pub fn receipt_facts(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Vec<crate::receipt::BackgroundJobFact> {
    let Ok(c) = store.connection.lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = c.prepare(
        "SELECT job_id, title FROM background_jobs WHERE parent_run_id = ?1
         ORDER BY created_at, rowid",
    ) else {
        return Vec::new();
    };
    stmt.query_map([run_id], |row| {
        Ok(crate::receipt::BackgroundJobFact {
            job_id: row.get(0)?,
            title: row.get(1)?,
        })
    })
    .map(|rows| rows.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

/// The main Space a hidden copy reads memory as (BG-R13): the copy's own job row names it.
/// `None` for any Space that is not a copy.
pub fn main_space_of_copy(store: &SqliteWorkflowStore, space_id: &str) -> Option<String> {
    let c = store.connection.lock().ok()?;
    c.query_row(
        "SELECT main_space_id FROM background_jobs WHERE copy_space_id = ?1",
        [space_id],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::run_start::RunSource;
    use prost_types::Value;
    use vam_spec::v1::{AgentSpec, ResourceId};

    const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/assistant";
    const KID: &str = "urn:vam:agent:local.vam.dev/acme/kid";
    const MAIN_RUN: &str = "run-main";

    fn spec(urn: &str, label: &str) -> AgentSpec {
        AgentSpec {
            resource_id: Some(ResourceId {
                urn: urn.to_string(),
            }),
            display_name: label.to_string(),
            description: "background test".to_string(),
            role: "assistant".to_string(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".to_string()),
            ),
            ..Default::default()
        }
    }

    fn args(pairs: &[(&str, &str)]) -> Struct {
        let mut out = Struct::default();
        for (key, value) in pairs {
            out.fields.insert(
                (*key).to_string(),
                Value {
                    kind: Some(Kind::StringValue((*value).to_string())),
                },
            );
        }
        out
    }

    fn good() -> Struct {
        args(&[("title", "Match invoices"), ("message", "Do the matching.")])
    }

    /// A store with user `u1`, the assistant agent and a person's live run `MAIN_RUN` in the
    /// assistant's default Space, thread `th_main`.
    fn world() -> (SqliteWorkflowStore, String) {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        store.create_user("u1", "u1").unwrap();
        for (urn, label) in [(AGENT, "Assistant"), (KID, "Kid")] {
            store.put_agent_with_owner(&spec(urn, label), "u1").unwrap();
        }
        let space = store
            .default_space("u1", Some(AGENT), crate::spaces::DefaultKind::Released, "A")
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE spaces SET agent_version = '1.0.0' WHERE space_id = ?1",
                [&space.space_id],
            )
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO threads (space_id, thread_id, label, state, created_via, \
                 created_at) VALUES (?1, 'th_main', 't', 'live', 'api', 1)",
                [&space.space_id],
            )
            .unwrap();
        add_run(&store, MAIN_RUN, None, &space.space_id);
        (store, space.space_id)
    }

    fn add_run(store: &SqliteWorkflowStore, run_id: &str, source: Option<&str>, space_id: &str) {
        let run_spec = vam_spec::v1::RunSpec {
            space_id: space_id.to_string(),
            thread_id: "th_main".to_string(),
            agent_ref: Some(vam_spec::v1::ResourceRef {
                resource_id: Some(ResourceId {
                    urn: AGENT.to_string(),
                }),
                version: Some(vam_spec::v1::Version {
                    major: 1,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &run_spec).unwrap();
        let caller = crate::inbox::QueuedCaller {
            key_id: String::new(),
            name: String::new(),
            principal: "u1".to_string(),
            scopes: Vec::new(),
            owner_user_id: "u1".to_string(),
            role: "member".to_string(),
            session_token: true,
            source: None,
            credential_id: None,
            not_after: None,
        };
        let c = store.connection.lock().unwrap();
        c.execute(
            "INSERT INTO runs (run_id, state, revision, spec_json, agent_urn, owner_user_id, \
             source) VALUES (?1, 'RUNNING', 1, ?2, ?3, 'u1', ?4)",
            params![run_id, json, AGENT, source],
        )
        .unwrap();
        c.execute(
            "INSERT OR REPLACE INTO run_requests (run_id, requested_by_user_id, surface, \
             created_at, caller_json) VALUES (?1, 'u1', 'api', 1, ?2)",
            params![run_id, serde_json::to_string(&caller).unwrap()],
        )
        .unwrap();
    }

    /// A main Space with saved files: one under `workspace/`, one under the host's `.vam/`.
    fn layout_with_files(
        dir: &std::path::Path,
        space: &str,
    ) -> (
        vam_storage::Drive9Layout,
        String,
        vam_storage::MerkleManifest,
    ) {
        let layout = vam_storage::Drive9Layout::new(dir);
        let chunks = vam_storage::ChunkStore::new(layout.clone());
        let manifests = vam_storage::ManifestManager::new(layout.clone(), chunks.clone());
        let mut main = vam_storage::MerkleManifest::new(space.to_string(), None);
        for (path, body) in [
            (".vam/threads/th_main/log", "the main conversation"),
            ("workspace/notes.txt", "notes"),
        ] {
            let hash = chunks.put_chunk(body.as_bytes()).unwrap();
            main.files.push(vam_storage::ManifestFile {
                path: path.to_string(),
                size_bytes: body.len() as u64,
                mode_permissions: 0o100644,
                chunks: vec![hash],
            });
        }
        let head = manifests.commit_manifest(&main).unwrap();
        manifests.write_head(space, &head).unwrap();
        (layout, head, main)
    }

    fn counts(store: &SqliteWorkflowStore) -> [i64; 5] {
        let c = store.connection.lock().unwrap();
        [
            "spaces",
            "threads",
            "runs",
            "background_jobs",
            "workflow_outbox",
        ]
        .map(|t| {
            c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap()
        })
    }

    fn insert_job(
        store: &SqliteWorkflowStore,
        job: &str,
        main_space: &str,
        owner: &str,
        state: &str,
    ) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id, \
                 main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, \
                 state, created_at) VALUES (?1, ?2, ?3, ?4, 'th_main', 'r', ?5, 'th', ?6, 't', \
                 ?7, 1)",
                params![
                    job,
                    owner,
                    AGENT,
                    main_space,
                    format!("sp_copy_{job}"),
                    format!("run_{job}"),
                    state
                ],
            )
            .unwrap();
    }

    fn record_one(
        store: &SqliteWorkflowStore,
        layout: &vam_storage::Drive9Layout,
        a: &Struct,
        call: &str,
    ) -> Answer {
        let checked = check(store, MAIN_RUN, a).unwrap();
        record(
            store,
            layout,
            &checked,
            call,
            MAX_OPEN_PER_SPACE,
            MAX_OPEN_PER_PERSON,
        )
        .unwrap()
    }

    #[test]
    fn background_jobs_table_and_hidden_column_added() {
        let (store, _) = world();
        let c = store.connection.lock().unwrap();
        let columns = |table: &str| -> Vec<String> {
            let mut stmt = c.prepare(&format!("PRAGMA table_info({table})")).unwrap();
            stmt.query_map([], |r| r.get::<_, String>(1))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        for want in [
            "job_id",
            "owner_user_id",
            "agent_urn",
            "main_space_id",
            "main_thread_id",
            "parent_run_id",
            "copy_space_id",
            "copy_thread_id",
            "run_id",
            "title",
            "base_manifest",
            "state",
            "plan_step",
            "changed_files",
            "conflicts",
            "review_approval_id",
            "created_at",
            "review_at",
            "decided_at",
        ] {
            assert!(
                columns("background_jobs").iter().any(|c| c == want),
                "{want}"
            );
        }
        assert!(columns("spaces").iter().any(|c| c == "hidden_for_job"));
        // A node that made its tables earlier gets both on its next start.
        c.execute_batch(
            "DROP TABLE background_jobs; ALTER TABLE spaces DROP COLUMN hidden_for_job;",
        )
        .unwrap();
        assert!(!columns("spaces").iter().any(|c| c == "hidden_for_job"));
        crate::spaces::initialize_schema(&c).unwrap();
        initialize_schema(&c).unwrap();
        initialize_schema(&c).unwrap();
        assert!(columns("spaces").iter().any(|c| c == "hidden_for_job"));
        assert!(columns("background_jobs")
            .iter()
            .any(|c| c == "caller_json"));
    }

    #[test]
    fn background_start_input_limits() {
        let (store, _) = world();
        let before = counts(&store);
        let long_title = "t".repeat(MAX_TITLE_CHARS + 1);
        let long_message = "m".repeat(MAX_MESSAGE_BYTES + 1);
        let long_step = "s".repeat(65);
        let cases: Vec<(Struct, &str)> = vec![
            (args(&[("message", "m")]), "title"),
            (args(&[("title", ""), ("message", "m")]), "title"),
            (args(&[("title", "  "), ("message", "m")]), "title"),
            (
                args(&[("title", long_title.as_str()), ("message", "m")]),
                "title",
            ),
            (args(&[("title", "a\nb"), ("message", "m")]), "control"),
            (args(&[("title", "t")]), "message"),
            (args(&[("title", "t"), ("message", "")]), "message"),
            (
                args(&[("title", "t"), ("message", long_message.as_str())]),
                "message",
            ),
            (
                args(&[
                    ("title", "t"),
                    ("message", "m"),
                    ("step", long_step.as_str()),
                ]),
                "step",
            ),
        ];
        for (a, names) in cases {
            let err = check(&store, MAIN_RUN, &a).unwrap_err();
            assert!(err.starts_with("background_invalid:"), "{err}");
            assert!(err.contains(names), "{err} should name {names}");
            assert_eq!(counts(&store), before, "a refusal wrote rows: {err}");
        }
        // A non-string argument is invalid too, and the limits themselves pass.
        let mut bad = good();
        bad.fields.insert(
            "title".into(),
            Value {
                kind: Some(Kind::NumberValue(1.0)),
            },
        );
        assert!(check(&store, MAIN_RUN, &bad)
            .unwrap_err()
            .starts_with("background_invalid:"));
        let max_title = "t".repeat(MAX_TITLE_CHARS);
        let max_message = "m".repeat(MAX_MESSAGE_BYTES);
        let max_step = "s".repeat(64);
        assert!(check(
            &store,
            MAIN_RUN,
            &args(&[
                ("title", max_title.as_str()),
                ("message", max_message.as_str()),
                ("step", max_step.as_str())
            ])
        )
        .is_ok());
    }

    #[test]
    fn delegated_child_cannot_start_background() {
        let (store, space) = world();
        for (run, source) in [
            ("run-child", "delegate:run-main"),
            ("run-report", "report:run-child"),
            ("run-bg", "background:bg_x"),
            ("run-other", "broker:something.else"),
        ] {
            add_run(&store, run, Some(source), &space);
            let before = counts(&store);
            let err = check(&store, run, &good()).unwrap_err();
            assert!(err.starts_with("background_not_here:"), "{source}: {err}");
            assert_eq!(not_here_refusal(&store, run), Some(err));
            assert_eq!(counts(&store), before);
        }
        assert_eq!(not_here_refusal(&store, MAIN_RUN), None);
        assert!(not_here_refusal(&store, "no-such-run").is_some());
    }

    #[test]
    fn background_caps_per_space_and_person() {
        let (store, space) = world();
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        // Open states count; closed ones do not.
        insert_job(&store, "bg_1", &space, "u1", STATE_RUNNING);
        insert_job(&store, "bg_closed_a", &space, "u1", STATE_APPLIED);
        insert_job(&store, "bg_closed_b", &space, "u1", STATE_DISCARDED);
        insert_job(&store, "bg_closed_c", &space, "u1", STATE_EXPIRED);
        assert!(check(&store, MAIN_RUN, &good()).is_ok());
        insert_job(&store, "bg_2", &space, "u1", STATE_FAILED);
        let err = check(&store, MAIN_RUN, &good()).unwrap_err();
        assert!(
            err.starts_with("background_limit:") && err.contains("Space"),
            "{err}"
        );
        // No card, no rows: `check` is all the gate does before the card.
        // A job in review or applying counts as well.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE background_jobs SET state = 'review' WHERE job_id = 'bg_2'",
                [],
            )
            .unwrap();
        assert!(check(&store, MAIN_RUN, &good()).is_err());
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE background_jobs SET state = 'discarded' WHERE job_id = 'bg_2'",
                [],
            )
            .unwrap();
        assert!(check(&store, MAIN_RUN, &good()).is_ok());

        // The same caps again inside the record: a check that passed before another job was
        // recorded cannot record a third.
        let stale = check(&store, MAIN_RUN, &good()).unwrap();
        insert_job(&store, "bg_3", &space, "u1", STATE_RUNNING);
        let before = counts(&store);
        let err = record(
            &store,
            &layout,
            &stale,
            "call-x",
            MAX_OPEN_PER_SPACE,
            MAX_OPEN_PER_PERSON,
        )
        .unwrap_err();
        assert!(err.starts_with("background_limit:"), "{err}");
        assert_eq!(counts(&store), before, "a refused record wrote rows");

        // Four open jobs across Spaces fill the person's cap.
        for n in 0..4 {
            insert_job(
                &store,
                &format!("bg_p{n}"),
                &format!("sp_other{n}"),
                "u1",
                STATE_RUNNING,
            );
        }
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE background_jobs SET state = 'discarded' WHERE main_space_id = ?1",
                [&space],
            )
            .unwrap();
        let err = check(&store, MAIN_RUN, &good()).unwrap_err();
        assert!(
            err.starts_with("background_limit:") && err.contains("you already"),
            "{err}"
        );
        // Another person's jobs do not count against this one.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE background_jobs SET owner_user_id = 'u2' WHERE job_id LIKE 'bg_p%'",
                [],
            )
            .unwrap();
        assert!(check(&store, MAIN_RUN, &good()).is_ok());
    }

    #[test]
    fn copy_space_head_is_main_head() {
        let (store, space) = world();
        let dir = tempfile::tempdir().unwrap();
        let (layout, head, main) = layout_with_files(dir.path(), &space);
        let a = args(&[
            ("title", "Match invoices"),
            ("message", "Do the matching."),
            ("step", "2"),
        ]);
        let answer = record_one(&store, &layout, &a, "call-1");
        assert!(answer.job_id.starts_with(JOB_PREFIX));
        let job = store.get_background_job(&answer.job_id).unwrap().unwrap();
        assert_eq!(job.state, STATE_RUNNING);
        assert_eq!(job.base_manifest, head);
        assert_eq!(job.main_space_id, space);
        assert_eq!(job.main_thread_id, "th_main");
        assert_eq!(job.parent_run_id, MAIN_RUN);
        assert_eq!(job.owner_user_id, "u1");
        assert_eq!(job.agent_urn, AGENT);
        assert_eq!(answer.thread_id, job.copy_thread_id);

        // The copy Space: hidden for the job, the main Space's owner, agent and pin.
        let copy = store.get_space("u1", &job.copy_space_id).unwrap();
        assert_eq!(copy.hidden_for_job.as_deref(), Some(job.job_id.as_str()));
        assert_eq!(copy.agent_urn.as_deref(), Some(AGENT));
        assert_eq!(copy.agent_version.as_deref(), Some("1.0.0"));
        assert!(!copy.is_default);
        // Its HEAD holds the main Space's files over the same chunks, without `.vam/`.
        let chunks = vam_storage::ChunkStore::new(layout.clone());
        let manifests = vam_storage::ManifestManager::new(layout.clone(), chunks);
        let copy_head = manifests.read_head(&copy.space_id).unwrap().unwrap();
        let copy_manifest = manifests.get_manifest(&copy.space_id, &copy_head).unwrap();
        assert_eq!(copy_manifest.files_hash(), main.files_hash());
        assert!(copy_manifest
            .files
            .iter()
            .all(|f| !f.path.starts_with(".vam")));
        assert_eq!(copy_manifest.files.len(), 1);
        // The main Space is untouched.
        assert_eq!(
            manifests.read_head(&space).unwrap().as_deref(),
            Some(head.as_str())
        );

        // The thread and the run (BG-R7): origin background, source `background:<job>`, the
        // brief as the only message.
        let thread = store
            .get_thread("u1", &copy.space_id, &job.copy_thread_id)
            .unwrap();
        assert_eq!(thread.origin_kind(), crate::spaces::OriginKind::Background);
        assert_eq!(thread.origin_space_id.as_deref(), Some(space.as_str()));
        assert_eq!(thread.origin_run_id.as_deref(), Some(MAIN_RUN));
        let (state, source, owner): (String, Option<String>, String) = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT state, source, owner_user_id FROM runs WHERE run_id = ?1",
                [&job.run_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(state, "PENDING");
        assert_eq!(source, Some(format!("{SOURCE_PREFIX}{}", job.job_id)));
        assert_eq!(owner, "u1");
        let run_spec = store
            .get_run_spec_context(&job.run_id)
            .unwrap()
            .0
            .and_then(|j| {
                vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &j)
                    .ok()
            })
            .unwrap();
        assert_eq!(run_spec.space_id, copy.space_id);
        assert_eq!(run_spec.thread_id, job.copy_thread_id);
        let prompt = run_spec
            .inputs
            .unwrap()
            .fields
            .get("prompt")
            .and_then(|v| match &v.kind {
                Some(Kind::StringValue(s)) => Some(s.clone()),
                _ => None,
            });
        assert_eq!(prompt.as_deref(), Some("Do the matching."));
        assert_eq!(
            run_spec.agent_ref.unwrap().version.map(|v| v.major),
            Some(1),
            "the pinned version of the main run"
        );
        // The caller copy starts the run as the same person, as a background run.
        let stored: crate::inbox::QueuedCaller = serde_json::from_str(
            &store
                .connection
                .lock()
                .unwrap()
                .query_row(
                    "SELECT caller_json FROM background_jobs WHERE job_id = ?1",
                    [&job.job_id],
                    |r| r.get::<_, String>(0),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(stored.owner_user_id, "u1");
        assert_eq!(
            stored.source,
            Some(RunSource::Background {
                job_id: job.job_id.clone()
            })
        );
        assert_eq!(jobs_to_start(&store), vec![job.job_id.clone()]);
    }

    #[test]
    fn background_start_replay_starts_one_job() {
        let (store, space) = world();
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        let first = run_with(&store, &layout, MAIN_RUN, &good(), "call-1").unwrap();
        let after_first = counts(&store);
        let again = run_with(&store, &layout, MAIN_RUN, &good(), "call-1").unwrap();
        let first: serde_json::Value = serde_json::from_str(&first).unwrap();
        let again: serde_json::Value = serde_json::from_str(&again).unwrap();
        assert_eq!(first["status"], "started");
        assert_eq!(first["backgroundId"], again["backgroundId"]);
        assert_eq!(first["threadId"], again["threadId"]);
        assert_eq!(counts(&store), after_first, "a replay recorded more rows");
        // Another call id is another job.
        let other = run_with(&store, &layout, MAIN_RUN, &good(), "call-2").unwrap();
        let other: serde_json::Value = serde_json::from_str(&other).unwrap();
        assert_ne!(first["backgroundId"], other["backgroundId"]);
        // A call with no id cannot be told from a repeat.
        let err = run_with(&store, &layout, MAIN_RUN, &good(), " ").unwrap_err();
        assert!(err.starts_with("background_call_id_missing:"), "{err}");
        // The same call recorded in between by another path (the in-transaction replay): one job.
        let checked = check(&store, MAIN_RUN, &good()).unwrap_err();
        assert!(checked.starts_with("background_limit:"), "{checked}");
    }

    #[test]
    fn hidden_space_cannot_be_named() {
        let (store, space) = world();
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        let answer = record_one(&store, &layout, &good(), "call-1");
        let job = store.get_background_job(&answer.job_id).unwrap().unwrap();
        // Not in the Space list, nor in the default ids.
        let listed: Vec<String> = store
            .list_spaces("u1", None, None, 50)
            .unwrap()
            .into_iter()
            .map(|s| s.space_id)
            .collect();
        assert_eq!(listed, vec![space.clone()]);
        assert!(store
            .list_spaces("u1", Some(AGENT), None, 50)
            .unwrap()
            .iter()
            .all(|s| s.space_id != job.copy_space_id));
        // A run start that names it is told it is not found, whoever asks...
        let req = |job_id: Option<&'static str>| crate::spaces::PlaceRequest {
            owner: "u1",
            space_id: &job.copy_space_id,
            thread_id: &job.copy_thread_id,
            thread_label: "",
            space_label: "",
            agent_urn: Some(AGENT),
            kind: crate::spaces::DefaultKind::Released,
            job_id,
        };
        assert!(matches!(
            crate::spaces::resolve_place(&store, &req(None)),
            Err(OrchestratorError::NotFound(_))
        ));
        let other_job: &'static str = "bg_other";
        assert!(matches!(
            crate::spaces::resolve_place(&store, &req(Some(other_job))),
            Err(OrchestratorError::NotFound(_))
        ));
        // ... except the job's own run.
        let own: &'static str = Box::leak(job.job_id.clone().into_boxed_str());
        assert!(crate::spaces::resolve_place(&store, &req(Some(own))).is_ok());
        // A delegation naming the background thread is told the thread is not found.
        assert!(store
            .find_child_thread("u1", AGENT, &job.copy_thread_id)
            .unwrap()
            .is_none());
        // The owner's thread read and stop by id still work: the Space is found by id.
        assert!(store.get_space("u1", &job.copy_space_id).is_ok());
        assert!(store
            .get_thread("u1", &job.copy_space_id, &job.copy_thread_id)
            .is_ok());
    }

    #[test]
    fn background_run_reads_main_space_memory() {
        let (store, space) = world();
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        let answer = record_one(&store, &layout, &good(), "call-1");
        let job = store.get_background_job(&answer.job_id).unwrap().unwrap();
        let caller = crate::caller_context::stamp_caller_context(
            &store,
            "sess-none",
            &job.run_id,
            Some(AGENT),
            None,
        )
        .unwrap();
        // The copy Space reads as its main Space; the person and agent are the main run's.
        assert_eq!(caller.space_id, space);
        assert_ne!(caller.space_id, job.copy_space_id);
        assert_eq!(caller.user_id, "u1");
        assert_eq!(caller.agent_urn, AGENT);
        assert_eq!(caller.run_source, format!("{SOURCE_PREFIX}{}", job.job_id));
        // The main run itself is unchanged.
        let main = crate::caller_context::stamp_caller_context(
            &store,
            "sess-none",
            MAIN_RUN,
            Some(AGENT),
            None,
        )
        .unwrap();
        assert_eq!(main.space_id, space);
        assert_eq!(main.run_source, "");
    }

    #[test]
    fn background_job_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("vamd.db");
        let space;
        let job;
        {
            let store = SqliteWorkflowStore::open(&db).unwrap();
            store.initialize_catalog_schema().unwrap();
            store.create_user("u1", "u1").unwrap();
            store
                .put_agent_with_owner(&spec(AGENT, "Assistant"), "u1")
                .unwrap();
            let main = store
                .default_space("u1", Some(AGENT), crate::spaces::DefaultKind::Released, "A")
                .unwrap();
            space = main.space_id.clone();
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO threads (space_id, thread_id, label, state, created_via, \
                     created_at) VALUES (?1, 'th_main', 't', 'live', 'api', 1)",
                    [&space],
                )
                .unwrap();
            add_run(&store, MAIN_RUN, None, &space);
            let files = tempfile::tempdir().unwrap();
            let (layout, _, _) = layout_with_files(files.path(), &space);
            job = record_one(&store, &layout, &good(), "call-1").job_id;
        }
        // vamd restarts: the job is still `running`, its run still waits to be started, and the
        // queue pass that runs when vamd starts finds it.
        let store = SqliteWorkflowStore::open(&db).unwrap();
        let row = store.get_background_job(&job).unwrap().unwrap();
        assert_eq!(row.state, STATE_RUNNING);
        assert_eq!(jobs_to_start(&store), vec![job.clone()]);
        let start = prepare_start(&store, &job).expect("the job can start again");
        assert_eq!(start.run_id, row.run_id);
        assert!(matches!(
            start.caller.source,
            RunSource::Background { ref job_id } if *job_id == job
        ));
        assert_eq!(start.spec.space_id, row.copy_space_id);
        // Once its run has a session the job is no longer waiting to start.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET state = 'RUNNING', session_id = 's1' WHERE run_id = ?1",
                [&row.run_id],
            )
            .unwrap();
        assert!(jobs_to_start(&store).is_empty());
        assert_eq!(
            store.get_background_job(&job).unwrap().unwrap().state,
            STATE_RUNNING
        );
    }

    #[test]
    fn origin_kind_background_parses() {
        use crate::spaces::OriginKind;
        assert_eq!(
            OriginKind::parse_strict("background").unwrap(),
            OriginKind::Background
        );
        assert_eq!(OriginKind::Background.as_str(), "background");
        assert!(OriginKind::parse_strict("backgrounds").is_err());
        // A thread read answers where the job came from.
        let (store, space) = world();
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        let answer = record_one(&store, &layout, &good(), "call-1");
        let job = store.get_background_job(&answer.job_id).unwrap().unwrap();
        let row = store
            .get_thread("u1", &job.copy_space_id, &job.copy_thread_id)
            .unwrap();
        let origin = crate::delegation::origin_json(&store, &row, "u1", false);
        assert_eq!(
            origin,
            serde_json::json!({
                "kind": "background",
                "fromSpaceId": space,
                "fromThreadId": "th_main",
                "fromRunId": MAIN_RUN,
            })
        );
        // The main thread lists the job as a child.
        let children = crate::delegation::children_json(&store, "u1", "th_main");
        assert_eq!(children.as_array().unwrap().len(), 1);
        let child = &children[0];
        assert_eq!(child["kind"], "background");
        assert_eq!(child["jobId"], job.job_id);
        assert_eq!(child["spaceId"], job.copy_space_id);
        assert_eq!(child["threadId"], job.copy_thread_id);
        assert_eq!(child["label"], "Match invoices");
        assert_eq!(child["agentUrn"], AGENT);
        assert_eq!(child["agentLabel"], "Assistant");
        assert_eq!(child["state"], "running");
        // Another person's thread lists nothing.
        assert!(crate::delegation::children_json(&store, "u2", "th_main")
            .as_array()
            .unwrap()
            .is_empty());
    }

    fn board(store: &SqliteWorkflowStore, space: &str) {
        let steps = vam_spec::call_check::check_todo_items(&serde_json::json!({
            "todos": [
                {"id": "1", "content": "gather the figures", "status": "pending"},
                {"id": "2", "content": "tidy the notes", "status": "pending"},
            ]
        }))
        .unwrap();
        let scope = crate::task_board::BoardScope {
            space_id: space.to_string(),
            thread_id: "th_main".to_string(),
            run_id: MAIN_RUN.to_string(),
        };
        crate::task_board::apply_todo_write(store, &scope, &steps)
            .unwrap()
            .unwrap();
    }

    #[test]
    fn thread_read_shows_background_link() {
        let (store, space) = world();
        board(&store, &space);
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        let a = args(&[
            ("title", "Tidy"),
            ("message", "Tidy the notes."),
            ("step", "2"),
        ]);
        let answer = record_one(&store, &layout, &a, "call-1");
        assert!(answer.step_note.is_none());
        let plan =
            crate::task_board::plan_for_read(&store, &space, "th_main", || serde_json::json!(null));
        let items = plan["items"].as_array().unwrap();
        assert_eq!(items[1]["id"], "2");
        assert_eq!(items[1]["status"], "in_progress");
        assert_eq!(
            items[1]["link"],
            serde_json::json!({"kind": "background", "id": answer.job_id})
        );
        assert_eq!(items[1]["assignee"], "background");
        assert!(items[0].get("link").is_none_or(|l| l.is_null()));
        // The host's own line and snapshot are in the parent run's outbox, and so is `started`.
        let events = store.read_outbox(0).unwrap();
        let line = events
            .iter()
            .filter(|e| e.event_type == crate::task_board::EVENT_STEP)
            .map(|e| serde_json::from_str::<serde_json::Value>(&e.payload).unwrap())
            .next_back()
            .unwrap();
        assert_eq!(line["by"], "host");
        assert_eq!(line["line"], "Step 2 started: background job");
        let started = events
            .iter()
            .find(|e| e.event_type == EVENT_STARTED)
            .expect("a started event");
        assert_eq!(started.run_id, MAIN_RUN);
        let payload: serde_json::Value = serde_json::from_str(&started.payload).unwrap();
        assert_eq!(payload["jobId"], answer.job_id);
        assert_eq!(payload["threadId"], answer.thread_id);
        assert_eq!(payload["state"], "running");
        assert_eq!(payload.as_object().unwrap().len(), 4, "ids and state only");
        let job = store.get_background_job(&answer.job_id).unwrap().unwrap();
        assert_eq!(job.plan_step.as_deref(), Some("2"));
    }

    #[test]
    fn background_start_unknown_step_goes_unlinked() {
        let (store, space) = world();
        board(&store, &space);
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        let a = args(&[("title", "Tidy"), ("message", "Tidy."), ("step", "9")]);
        let text = run_with(&store, &layout, MAIN_RUN, &a, "call-1").unwrap();
        let (json_line, note) = text.split_once('\n').expect("a note line");
        assert_eq!(note, "step \"9\" is not on the board, not linked");
        let answer: serde_json::Value = serde_json::from_str(json_line).unwrap();
        assert_eq!(answer["status"], "started");
        let job = store
            .get_background_job(answer["backgroundId"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(job.plan_step, None);
        let plan =
            crate::task_board::plan_for_read(&store, &space, "th_main", || serde_json::json!(null));
        assert!(plan["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i.get("link").is_none_or(|l| l.is_null())));
        // No step at all: no note.
        let plain = run_with(&store, &layout, MAIN_RUN, &good(), "call-2").unwrap();
        assert!(!plain.contains('\n'));
    }

    #[test]
    fn receipt_lists_background_jobs() {
        let (store, space) = world();
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        let first = record_one(&store, &layout, &good(), "call-1");
        let second = record_one(
            &store,
            &layout,
            &args(&[("title", "Second"), ("message", "Again.")]),
            "call-2",
        );
        let facts = crate::delegation::receipt_facts(&store, MAIN_RUN);
        assert_eq!(
            facts.background,
            vec![
                crate::receipt::BackgroundJobFact {
                    job_id: first.job_id,
                    title: "Match invoices".into()
                },
                crate::receipt::BackgroundJobFact {
                    job_id: second.job_id,
                    title: "Second".into()
                },
            ]
        );
        // A run that started none carries none.
        assert!(crate::delegation::receipt_facts(&store, "run-other")
            .background
            .is_empty());
    }

    #[test]
    fn a_tool_approval_of_a_background_run_names_the_job() {
        let (store, space) = world();
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = layout_with_files(dir.path(), &space);
        let answer = record_one(&store, &layout, &good(), "call-1");
        let job = store.get_background_job(&answer.job_id).unwrap().unwrap();
        assert_eq!(
            run_title(&store, &job.run_id).as_deref(),
            Some("Background: Match invoices")
        );
        assert_eq!(run_title(&store, MAIN_RUN), None);
    }

    #[test]
    fn the_start_card_shows_title_brief_and_the_review_line() {
        let long = "x".repeat(400);
        let text = approval_message("Match invoices", &long);
        assert!(text.contains("Match invoices"));
        assert!(text.contains(&"x".repeat(300)) && !text.contains(&"x".repeat(301)));
        assert!(text.contains("only after you review"));
        let short = approval_message("T", "short brief\u{7}bell");
        assert!(short.contains("short brief bell") && !short.contains('…'));
    }
}
