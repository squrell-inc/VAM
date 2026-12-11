//! The task board: the host's record of the agent's `todo_write` plan (TB-R7 to R15).
//!
//! One `run_plans` row per step, keyed `(space_id, thread_id, step_id)`. vamd writes it, and only
//! after Cedar allowed the call and the call check passed (`security.rs`). The guest keeps its own
//! note in `.vam/agent/todos.json`; the board is what the thread read and the events show.
//!
//! Rules this module keeps:
//!
//! - **Board text is data.** `content`, `note` and the assignee name are stored and returned. No
//!   permission, routing or link is ever read from them. `link_kind` and `link_id` are written by
//!   vamd code paths only (a hand-off, [`link_in_tx`], TB-R26); a `todo_write` upsert never
//!   touches them.
//! - **One transaction.** A write upserts every step, bumps the version, reads the board back and
//!   appends its events to the outbox, all in one SQLite transaction on the store's one
//!   connection, so two writers cannot lose each other's update. The in-process event bus is told
//!   after the commit.
//! - **Scoped.** Every read and write names the Space and the thread; the Space comes from the
//!   session's own row, never from the guest.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use vam_spec::call_check::{
    check_todo_items, todo_board_full_error, CallError, TodoStep, TODO_STEPS_MAX,
    TODO_WRITE_OK_PREFIX,
};
use vam_storage::thread_log::{records_without_rollbacks, Part, Record, MAIN_LANE};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The longest `step` an agent may name in a hand-off call, in characters (TB-R25). A step id is
/// short; a longer text is refused before anything is stored.
pub const STEP_REF_MAX_CHARS: usize = 64;

/// Outbox event: the whole board after a write (TB-R10).
pub const EVENT_SNAPSHOT: &str = "vam.v1.plan.snapshot";
/// Outbox event: one step that started, finished, was blocked or canceled (TB-R11).
pub const EVENT_STEP: &str = "vam.v1.plan.step";

/// The longest piece of step text a plan line carries, in chars (TB-R11).
const LINE_TEXT_MAX: usize = 120;

/// The board a call writes to, all of it from host records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardScope {
    pub space_id: String,
    pub thread_id: String,
    pub run_id: String,
}

/// One step as the board holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardStep {
    pub id: String,
    pub position: i64,
    pub content: String,
    pub state: String,
    pub assignee: String,
    pub note: Option<String>,
    pub agent_state: String,
    pub link: Option<(String, String)>,
    /// Unix seconds of the last write to the row (agent or host).
    pub updated_at: i64,
}

/// A thread's board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    pub version: i64,
    pub steps: Vec<BoardStep>,
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_plans (
            space_id TEXT NOT NULL,
            thread_id TEXT NOT NULL,
            step_id TEXT NOT NULL,
            position INTEGER NOT NULL,
            content TEXT NOT NULL,
            state TEXT NOT NULL,
            assignee TEXT NOT NULL DEFAULT 'self',
            note TEXT,
            agent_state TEXT NOT NULL,
            link_kind TEXT,
            link_id TEXT,
            version INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (space_id, thread_id, step_id)
        );
        CREATE INDEX IF NOT EXISTS idx_run_plans_thread
            ON run_plans(space_id, thread_id, position);",
    )?;
    Ok(())
}

/// Deletes the board rows of a Space (same transaction as the Space's other rows, TB-R14), and
/// the plan events its runs left in the outbox: they carry the step text and notes, and the
/// run-events endpoint would still serve them. The run rows and every other event stay.
pub(crate) fn delete_rows_of_space(
    connection: &Connection,
    space_id: &str,
) -> Result<(), OrchestratorError> {
    // Before the board rows go: `run_plans.run_id` also names the runs that wrote them.
    connection.execute(
        "DELETE FROM workflow_outbox
         WHERE event_type IN (?2, ?3)
           AND (run_id IN (SELECT run_id FROM runs WHERE space_id = ?1)
                OR run_id IN (SELECT run_id FROM run_plans WHERE space_id = ?1))",
        params![space_id, EVENT_SNAPSHOT, EVENT_STEP],
    )?;
    connection.execute(
        "DELETE FROM run_plans WHERE space_id = ?1",
        params![space_id],
    )?;
    Ok(())
}

/// The board a session's `todo_write` writes to: the session's Space, the thread of its bound run
/// and that run. `None` when the session has no run or workspace yet (nothing is mirrored then).
pub fn scope_for_session(store: &SqliteWorkflowStore, session_id: &str) -> Option<BoardScope> {
    let run_id = store.find_run_id_for_session(session_id).ok().flatten()?;
    let (space_id, thread_id) =
        crate::run_checkpoint::thread_scope_for_session(store, session_id, &run_id).ok()?;
    Some(BoardScope {
        space_id,
        thread_id,
        run_id,
    })
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn read_steps(
    conn: &Connection,
    space_id: &str,
    thread_id: &str,
) -> Result<Vec<BoardStep>, OrchestratorError> {
    let mut statement = conn.prepare(
        "SELECT step_id, position, content, state, assignee, note, agent_state, link_kind, link_id,
                updated_at
         FROM run_plans WHERE space_id = ?1 AND thread_id = ?2
         ORDER BY position ASC, step_id ASC",
    )?;
    let rows = statement.query_map(params![space_id, thread_id], |row| {
        let link_kind: Option<String> = row.get(7)?;
        let link_id: Option<String> = row.get(8)?;
        Ok(BoardStep {
            id: row.get(0)?,
            position: row.get(1)?,
            content: row.get(2)?,
            state: row.get(3)?,
            assignee: row.get(4)?,
            note: row.get::<_, Option<String>>(5)?.filter(|n| !n.is_empty()),
            agent_state: row.get(6)?,
            link: link_kind.zip(link_id),
            updated_at: row.get(9)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn board_version(
    conn: &Connection,
    space_id: &str,
    thread_id: &str,
) -> Result<i64, OrchestratorError> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM run_plans WHERE space_id = ?1 AND thread_id = ?2",
        params![space_id, thread_id],
        |row| row.get(0),
    )?)
}

/// The thread's board, or `None` when it has no rows.
pub fn read_board(
    store: &SqliteWorkflowStore,
    space_id: &str,
    thread_id: &str,
) -> Result<Option<Board>, OrchestratorError> {
    let conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let steps = read_steps(&conn, space_id, thread_id)?;
    if steps.is_empty() {
        return Ok(None);
    }
    let version = board_version(&conn, space_id, thread_id)?;
    Ok(Some(Board { version, steps }))
}

/// The thread read's `plan` from the board (TB-R12): `seq` is the board version, `items` follow
/// `position`. All of it is the agent's text, returned as data.
pub fn board_plan_json(board: &Board) -> Value {
    let items: Vec<Value> = board
        .steps
        .iter()
        .map(|step| {
            let mut item = json!({
                "id": step.id,
                "content": step.content,
                "status": step.state,
                "assignee": step.assignee,
                "agentState": step.agent_state,
            });
            if let Some(note) = &step.note {
                item["note"] = json!(note);
            }
            if let Some((kind, id)) = &step.link {
                item["link"] = json!({"kind": kind, "id": id});
            }
            item
        })
        .collect();
    json!({"seq": board.version, "items": items})
}

/// The thread's `plan` for a read: the board when the thread has rows, else `fallback` (the log
/// fold, TB-R12). A board that cannot be read falls back too: the read never fails for it.
pub fn plan_for_read(
    store: &SqliteWorkflowStore,
    space_id: &str,
    thread_id: &str,
    fallback: impl FnOnce() -> Value,
) -> Value {
    match read_board(store, space_id, thread_id) {
        Ok(Some(board)) => board_plan_json(&board),
        Ok(None) => fallback(),
        Err(e) => {
            tracing::warn!(space_id, thread_id, "task board not read: {e}");
            fallback()
        }
    }
}

fn snapshot_payload(thread_id: &str, board: &Board) -> Value {
    let steps: Vec<Value> = board
        .steps
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "content": s.content,
                "state": s.state,
                "assignee": s.assignee,
                "note": s.note,
                "agentState": s.agent_state,
            })
        })
        .collect();
    json!({"threadId": thread_id, "version": board.version, "steps": steps})
}

fn cut(text: &str) -> String {
    let one_line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    one_line.chars().take(LINE_TEXT_MAX).collect()
}

/// The plan line for a step that changed to `to` (TB-R11). The words are vamd's; only the step's
/// own text is filled in, cut to 120 chars. `n` is the step's position, `total` the board's size.
pub fn step_line(
    to: &str,
    n: i64,
    total: usize,
    content: &str,
    note: Option<&str>,
) -> Option<String> {
    Some(match to {
        "in_progress" => format!("Started step {n} of {total}: {}", cut(content)),
        "completed" => format!("Step {n} done: {}", cut(content)),
        "blocked" => format!(
            "Step {n} blocked: {}",
            cut(note.filter(|s| !s.is_empty()).unwrap_or(content))
        ),
        "canceled" => format!("Step {n} canceled: {}", cut(content)),
        _ => return None,
    })
}

/// An event written in the transaction, told to the event bus after the commit.
struct Appended {
    seq: i64,
    event_type: &'static str,
    payload: String,
}

fn append_event(
    conn: &Connection,
    run_id: &str,
    event_type: &'static str,
    payload: &Value,
) -> Result<Appended, OrchestratorError> {
    let payload = payload.to_string();
    conn.execute(
        "INSERT INTO workflow_outbox (run_id, event_type, payload) VALUES (?1, ?2, ?3)",
        params![run_id, event_type, payload],
    )?;
    Ok(Appended {
        seq: conn.last_insert_rowid(),
        event_type,
        payload,
    })
}

fn publish(store: &SqliteWorkflowStore, run_id: &str, events: Vec<Appended>) {
    if let Some(bus) = store.event_bus() {
        for event in events {
            bus.publish(crate::events::cloud_event_from_raw(
                run_id,
                event.seq,
                event.event_type,
                &event.payload,
            ));
        }
    }
}

/// What a written board looks like to the caller: the board after the write and the steps whose
/// state changed to one a line is written for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub board: Board,
    pub changed: Vec<StepChange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepChange {
    pub step_id: String,
    pub from: Option<String>,
    pub to: String,
    pub line: String,
}

/// Why a board write did not happen.
#[derive(Debug)]
pub enum BoardError {
    /// The merged board would be over the cap (TB-R5).
    Refused(CallError),
    Store(OrchestratorError),
}

impl From<OrchestratorError> for BoardError {
    fn from(e: OrchestratorError) -> Self {
        BoardError::Store(e)
    }
}

impl From<rusqlite::Error> for BoardError {
    fn from(e: rusqlite::Error) -> Self {
        BoardError::Store(e.into())
    }
}

/// The assignee a `todo_write` leaves on a row: a linked step keeps the one vamd set when the
/// agent writes `self` (the default), so the agent's early tick does not erase who has the step
/// (TB-R26). Any other assignee the agent writes stands.
fn kept_assignee<'a>(old: &'a BoardStep, written: &'a str) -> &'a str {
    if old.link.is_some() && written == "self" {
        &old.assignee
    } else {
        written
    }
}

/// Merges duplicate ids inside one call: the first occurrence fixes the order, the last one the
/// text, as the guest's merge by id does.
fn dedupe(steps: &[TodoStep]) -> Vec<&TodoStep> {
    let mut order: Vec<&TodoStep> = Vec::new();
    for step in steps {
        match order.iter().position(|s| s.id == step.id) {
            Some(i) => order[i] = step,
            None => order.push(step),
        }
    }
    order
}

/// The cap check of TB-R5 against the stored board: how many steps it would hold after `steps`.
pub fn check_board_cap(
    store: &SqliteWorkflowStore,
    scope: &BoardScope,
    steps: &[TodoStep],
) -> Result<(), CallError> {
    let conn = match store.connection.lock() {
        Ok(conn) => conn,
        Err(_) => return Ok(()),
    };
    let Ok(existing) = read_steps(&conn, &scope.space_id, &scope.thread_id) else {
        return Ok(());
    };
    let known: HashSet<&str> = existing.iter().map(|s| s.id.as_str()).collect();
    let new = dedupe(steps)
        .into_iter()
        .filter(|s| !known.contains(s.id.as_str()))
        .count();
    if existing.len() + new > TODO_STEPS_MAX {
        return Err(todo_board_full_error(existing.len() + new));
    }
    Ok(())
}

/// Writes an allowed, checked `todo_write` call to the board (TB-R8, R10, R11): one transaction,
/// one SQL upsert per step. Returns `Ok(None)` when nothing is written: a call with no items, or
/// one that changes no step.
///
/// The caller has run Cedar and [`check_todo_items`]; this function trusts neither the guest nor
/// the text: it only stores it.
pub fn apply_todo_write(
    store: &SqliteWorkflowStore,
    scope: &BoardScope,
    steps: &[TodoStep],
) -> Result<Option<Applied>, BoardError> {
    if steps.is_empty() {
        return Ok(None);
    }
    let conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let tx = conn.unchecked_transaction()?;
    let before = read_steps(&tx, &scope.space_id, &scope.thread_id)?;
    let previous: HashMap<&str, &BoardStep> = before.iter().map(|s| (s.id.as_str(), s)).collect();
    let merged = dedupe(steps);
    let new = merged
        .iter()
        .filter(|s| !previous.contains_key(s.id.as_str()))
        .count();
    if before.len() + new > TODO_STEPS_MAX {
        return Err(BoardError::Refused(todo_board_full_error(
            before.len() + new,
        )));
    }
    // A call that changes nothing writes nothing: no version, no events. A task resumed after an
    // approval asks for the same call again, and the model may repeat a plan it already wrote.
    let unchanged = merged.iter().all(|step| {
        previous.get(step.id.as_str()).is_some_and(|old| {
            old.content == step.content
                && kept_assignee(old, &step.assignee) == old.assignee
                && old.note == step.note
                && old.agent_state == step.status
        })
    });
    if unchanged {
        return Ok(None);
    }
    let version = board_version(&tx, &scope.space_id, &scope.thread_id)? + 1;
    let now = now_secs();
    let mut next_position = before.iter().map(|s| s.position).max().unwrap_or(0);
    let mut moves: Vec<(String, Option<String>, String)> = Vec::new();
    for step in &merged {
        let old = previous.get(step.id.as_str());
        let position = match old {
            Some(old) => old.position,
            None => {
                next_position += 1;
                next_position
            }
        };
        // A step linked to a delegation or request keeps its host state; the agent's tick is
        // kept in `agent_state` (TB-R8). Only the stored row decides, never the text.
        tx.execute(
            "INSERT INTO run_plans
               (space_id, thread_id, step_id, position, content, state, assignee, note,
                agent_state, link_kind, link_id, version, run_id, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?6, NULL, NULL, ?9, ?10, ?11)
             ON CONFLICT(space_id, thread_id, step_id) DO UPDATE SET
               content = excluded.content,
               state = CASE WHEN run_plans.link_kind IS NOT NULL
                            THEN run_plans.state ELSE excluded.state END,
               assignee = CASE WHEN run_plans.link_kind IS NOT NULL AND excluded.assignee = 'self'
                               THEN run_plans.assignee ELSE excluded.assignee END,
               note = excluded.note,
               agent_state = excluded.agent_state,
               version = excluded.version,
               run_id = excluded.run_id,
               updated_at = excluded.updated_at",
            params![
                scope.space_id,
                scope.thread_id,
                step.id,
                position,
                step.content,
                step.status,
                step.assignee,
                step.note,
                version,
                scope.run_id,
                now,
            ],
        )?;
        let kept_state = old
            .filter(|o| o.link.is_some())
            .map(|o| o.state.as_str())
            .unwrap_or(step.status);
        let from = old.map(|o| o.state.clone());
        if from.as_deref() != Some(kept_state) {
            moves.push((step.id.clone(), from, kept_state.to_string()));
        }
    }
    let steps_after = read_steps(&tx, &scope.space_id, &scope.thread_id)?;
    let board = Board {
        version,
        steps: steps_after,
    };
    let total = board.steps.len();
    let mut changed = Vec::new();
    for (step_id, from, to) in moves {
        let Some(row) = board.steps.iter().find(|s| s.id == step_id) else {
            continue;
        };
        let Some(line) = step_line(&to, row.position, total, &row.content, row.note.as_deref())
        else {
            continue;
        };
        changed.push(StepChange {
            step_id,
            from,
            to,
            line,
        });
    }
    let mut events = vec![append_event(
        &tx,
        &scope.run_id,
        EVENT_SNAPSHOT,
        &snapshot_payload(&scope.thread_id, &board),
    )?];
    for change in &changed {
        events.push(append_event(
            &tx,
            &scope.run_id,
            EVENT_STEP,
            &json!({
                "threadId": scope.thread_id,
                "stepId": change.step_id,
                "from": change.from,
                "to": change.to,
                "by": "agent",
                "line": change.line,
            }),
        )?);
    }
    tx.commit()?;
    drop(conn);
    publish(store, &scope.run_id, events);
    Ok(Some(Applied { board, changed }))
}

// ---------------------------------------------------------------------------
// Rollback rebuild (TB-R13)

/// The steps the remaining log still holds, in the order the agent first named them, merged by id
/// like the guest tool (the later call's text wins). A call counts only if the guest applied it:
/// its result starts with the guest's success text and its items pass the call check. A call
/// Cedar denied or the check refused has another result, so it never reaches the board this way.
pub fn fold_log_steps(records: &[Record]) -> Vec<TodoStep> {
    let main = records_without_rollbacks(records, MAIN_LANE);
    let mut results: HashMap<String, String> = HashMap::new();
    for record in &main {
        let Some(message) = record.message() else {
            continue;
        };
        for part in &message.parts {
            if let Part::ToolResult {
                tool_use_id,
                content,
            } = part
            {
                let text: String = content
                    .iter()
                    .filter_map(|p| match p {
                        Part::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                results.insert(tool_use_id.clone(), text);
            }
        }
    }
    let mut folded: Vec<TodoStep> = Vec::new();
    for record in &main {
        let Some(message) = record.message() else {
            continue;
        };
        for part in &message.parts {
            let Part::ToolUse {
                id,
                name,
                arguments,
            } = part
            else {
                continue;
            };
            if name != "todo_write"
                || !results
                    .get(id.as_str())
                    .is_some_and(|r| r.starts_with(TODO_WRITE_OK_PREFIX))
            {
                continue;
            }
            let Ok(args) = serde_json::from_str::<Value>(arguments) else {
                continue;
            };
            let Ok(steps) = check_todo_items(&args) else {
                continue;
            };
            for step in steps {
                match folded.iter().position(|s| s.id == step.id) {
                    Some(i) => folded[i] = step,
                    None => folded.push(step),
                }
            }
        }
    }
    folded.truncate(TODO_STEPS_MAX);
    folded
}

/// Rebuilds a thread's board from `steps` (the remaining log, TB-R13): rows for steps no longer
/// present go, rows that remain keep their link columns and host `state` if linked, and one
/// `plan.snapshot` is appended. A thread with no board rows is left alone (it reads from the
/// log). Returns the board written, if any.
pub fn rebuild_from_steps(
    store: &SqliteWorkflowStore,
    scope: &BoardScope,
    steps: &[TodoStep],
) -> Result<Option<Board>, OrchestratorError> {
    let conn = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let tx = conn.unchecked_transaction()?;
    let before = read_steps(&tx, &scope.space_id, &scope.thread_id)?;
    if before.is_empty() {
        return Ok(None);
    }
    let version = board_version(&tx, &scope.space_id, &scope.thread_id)? + 1;
    let now = now_secs();
    let keep: HashSet<&str> = steps.iter().map(|s| s.id.as_str()).collect();
    for old in &before {
        if !keep.contains(old.id.as_str()) {
            tx.execute(
                "DELETE FROM run_plans WHERE space_id = ?1 AND thread_id = ?2 AND step_id = ?3",
                params![scope.space_id, scope.thread_id, old.id],
            )?;
        }
    }
    for (index, step) in steps.iter().enumerate() {
        tx.execute(
            "INSERT INTO run_plans
               (space_id, thread_id, step_id, position, content, state, assignee, note,
                agent_state, link_kind, link_id, version, run_id, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?6, NULL, NULL, ?9, ?10, ?11)
             ON CONFLICT(space_id, thread_id, step_id) DO UPDATE SET
               position = excluded.position,
               content = excluded.content,
               state = CASE WHEN run_plans.link_kind IS NOT NULL
                            THEN run_plans.state ELSE excluded.state END,
               assignee = CASE WHEN run_plans.link_kind IS NOT NULL AND excluded.assignee = 'self'
                               THEN run_plans.assignee ELSE excluded.assignee END,
               note = excluded.note,
               agent_state = excluded.agent_state,
               version = excluded.version,
               run_id = excluded.run_id,
               updated_at = excluded.updated_at",
            params![
                scope.space_id,
                scope.thread_id,
                step.id,
                index as i64 + 1,
                step.content,
                step.status,
                step.assignee,
                step.note,
                version,
                scope.run_id,
                now,
            ],
        )?;
    }
    let board = Board {
        version,
        steps: read_steps(&tx, &scope.space_id, &scope.thread_id)?,
    };
    let event = append_event(
        &tx,
        &scope.run_id,
        EVENT_SNAPSHOT,
        &snapshot_payload(&scope.thread_id, &board),
    )?;
    tx.commit()?;
    drop(conn);
    publish(store, &scope.run_id, vec![event]);
    Ok(Some(board))
}

/// Rebuilds the board of the thread `scope` names from the log after a Stop with rollback. Only
/// when the rollback removed `todo_write` calls (the caller checks). A failure is logged: the
/// stop is already recorded and the next `todo_write` merges again.
pub fn rebuild_after_rollback(store: &SqliteWorkflowStore, scope: &BoardScope, records: &[Record]) {
    let steps = fold_log_steps(records);
    if let Err(e) = rebuild_from_steps(store, scope, &steps) {
        tracing::warn!(
            space_id = %scope.space_id,
            thread_id = %scope.thread_id,
            "task board not rebuilt after a rollback: {e}"
        );
    }
}

// ---------------------------------------------------------------------------
// Hand-offs: link a step and move it from host rows (TB-R26 to R31)

/// `link_kind` of a step handed to another agent; `link_id` is the child run id.
pub const LINK_DELEGATION: &str = "delegation";
/// `link_kind` of a step asked of a colleague; `link_id` is the request id.
pub const LINK_REQUEST: &str = "request";
/// `link_kind` of a step given to a background job; `link_id` is the job id (BG-R33).
pub const LINK_BACKGROUND: &str = "background";

/// The longest label or reason a host line carries, in chars (TB-R29).
const HOST_TEXT_MAX: usize = 80;
/// The longest id the not-linked line echoes, in chars.
const STEP_ECHO_MAX: usize = 64;

/// `text` as one plain line cut to `max` chars (control characters become spaces).
pub(crate) fn line_text(text: &str, max: usize) -> String {
    cut(text)
        .chars()
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// `agent:<label>` for a step handed to an agent: the label with each run of white space turned
/// into `_` and cut to 64 chars, so it fits the assignee form of TB-R4.
pub fn agent_assignee(label: &str) -> String {
    let token = label.split_whitespace().collect::<Vec<_>>().join("_");
    let token: String = token.chars().filter(|c| !c.is_control()).take(64).collect();
    format!("agent:{}", if token.is_empty() { "agent" } else { &token })
}

/// `person:<user id>` for a step asked of a colleague (id cut to 64 chars).
pub fn person_assignee(user_id: &str) -> String {
    let id: String = user_id
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    format!("person:{id}")
}

/// The line a tool result carries for a `step` that is not on the board (TB-R27). The id is the
/// model's text: control characters go and it is cut, so it cannot shape the line.
pub fn not_linked_note(step: &str) -> String {
    let id: String = step
        .chars()
        .filter(|c| !c.is_control())
        .take(STEP_ECHO_MAX)
        .collect();
    format!("step \"{id}\" is not on the board, not linked")
}

/// A hand-off just recorded: the board it names, who made it and what it links.
#[derive(Debug, Clone)]
pub struct HandOff {
    pub space_id: String,
    pub thread_id: String,
    pub run_id: String,
    /// [`LINK_DELEGATION`], [`LINK_REQUEST`] or [`LINK_BACKGROUND`].
    pub kind: &'static str,
    /// The child run id or the request id.
    pub link_id: String,
    /// `agent:<label>` or `person:<user id>`, written when the agent left the step `self`.
    pub assignee: String,
    /// The agent's or person's name as the line shows it.
    pub label: String,
}

/// Events written in a transaction, told to the event bus once it has committed.
pub struct Pending {
    run_id: String,
    events: Vec<Appended>,
}

impl Pending {
    pub fn publish(self, store: &SqliteWorkflowStore) {
        publish(store, &self.run_id, self.events);
    }
}

/// What a hand-off's `step` came to.
#[derive(Default)]
pub struct StepLink {
    /// Events to publish after the commit; `Some` only when the step was linked.
    pub pending: Option<Pending>,
    /// Added to the tool result: the not-linked line for a step that is not on the board.
    pub note: Option<String>,
}

impl StepLink {
    pub fn linked(&self) -> bool {
        self.pending.is_some()
    }
}

/// Links `step` to a hand-off on the caller's transaction (TB-R26, R27, R28). A step on the
/// calling thread's board gets the link, `in_progress`, the assignee when the agent left it
/// `self`, a new board version and the host's `plan.snapshot` and `plan.step`; the newest
/// hand-off to name a step is the one it follows. A step that is not on the board, a missing
/// `step`, or any board failure leaves the hand-off unlinked and never fails it: bookkeeping
/// does not block work.
pub fn link_in_tx(tx: &Connection, hand_off: &HandOff, step: Option<&str>) -> StepLink {
    let Some(step) = step.map(str::trim).filter(|s| !s.is_empty()) else {
        return StepLink::default();
    };
    if tx.execute_batch("SAVEPOINT hand_off_link").is_err() {
        return StepLink::default();
    }
    match link_step(tx, hand_off, step) {
        Ok(Some(pending)) => {
            let _ = tx.execute_batch("RELEASE hand_off_link");
            StepLink {
                pending: Some(pending),
                note: None,
            }
        }
        Ok(None) => {
            let _ = tx.execute_batch("RELEASE hand_off_link");
            StepLink {
                pending: None,
                note: Some(not_linked_note(step)),
            }
        }
        Err(e) => {
            tracing::warn!(
                space_id = %hand_off.space_id,
                thread_id = %hand_off.thread_id,
                "hand-off step not linked: {e}"
            );
            let _ = tx.execute_batch("ROLLBACK TO hand_off_link; RELEASE hand_off_link");
            StepLink::default()
        }
    }
}

fn link_step(
    tx: &Connection,
    hand_off: &HandOff,
    step_id: &str,
) -> Result<Option<Pending>, OrchestratorError> {
    let before = read_steps(tx, &hand_off.space_id, &hand_off.thread_id)?;
    let Some(old) = before.iter().find(|s| s.id == step_id) else {
        return Ok(None);
    };
    let version = board_version(tx, &hand_off.space_id, &hand_off.thread_id)? + 1;
    // The agent's own assignee stands; only a step left `self` is given to the hand-off's target.
    let assignee = if old.assignee == "self" {
        hand_off.assignee.as_str()
    } else {
        old.assignee.as_str()
    };
    tx.execute(
        "UPDATE run_plans SET link_kind = ?4, link_id = ?5, assignee = ?6, state = 'in_progress',
                version = ?7, run_id = ?8, updated_at = ?9
         WHERE space_id = ?1 AND thread_id = ?2 AND step_id = ?3",
        params![
            hand_off.space_id,
            hand_off.thread_id,
            step_id,
            hand_off.kind,
            hand_off.link_id,
            assignee,
            version,
            hand_off.run_id,
            now_secs(),
        ],
    )?;
    let board = Board {
        version,
        steps: read_steps(tx, &hand_off.space_id, &hand_off.thread_id)?,
    };
    let total = board.steps.len();
    let line = if hand_off.kind == LINK_BACKGROUND {
        // BG-R34: the host's own words only, no step text.
        format!(
            "Step {} started: {}",
            old.position,
            line_text(&hand_off.label, HOST_TEXT_MAX)
        )
    } else {
        step_line("in_progress", old.position, total, &old.content, None)
            .map(|line| format!("{line} ({})", line_text(&hand_off.label, HOST_TEXT_MAX)))
            .unwrap_or_default()
    };
    let events = host_events(
        tx,
        &hand_off.run_id,
        &hand_off.thread_id,
        &board,
        step_id,
        Some(old.state.as_str()),
        "in_progress",
        &line,
    )?;
    Ok(Some(Pending {
        run_id: hand_off.run_id.clone(),
        events,
    }))
}

/// `plan.snapshot` then one `plan.step` with `by: "host"` (TB-R26, R31).
#[allow(clippy::too_many_arguments)] // one event pair's fields
fn host_events(
    tx: &Connection,
    run_id: &str,
    thread_id: &str,
    board: &Board,
    step_id: &str,
    from: Option<&str>,
    to: &str,
    line: &str,
) -> Result<Vec<Appended>, OrchestratorError> {
    Ok(vec![
        append_event(
            tx,
            run_id,
            EVENT_SNAPSHOT,
            &snapshot_payload(thread_id, board),
        )?,
        append_event(
            tx,
            run_id,
            EVENT_STEP,
            &json!({
                "threadId": thread_id,
                "stepId": step_id,
                "from": from,
                "to": to,
                "by": "host",
                "line": line,
            }),
        )?,
    ])
}

/// Where a host tick writes its events: the parent run's outbox while that run lives, else the
/// run that last wrote the board (TB-R31).
fn tick_run(
    conn: &Connection,
    parent_run_id: &str,
    space_id: &str,
    thread_id: &str,
) -> Result<String, OrchestratorError> {
    let parent_state: Option<String> = conn
        .query_row(
            "SELECT state FROM runs WHERE run_id = ?1",
            params![parent_run_id],
            |row| row.get(0),
        )
        .ok();
    if parent_state
        .as_deref()
        .is_some_and(|state| !crate::receipt::is_terminal(state))
    {
        return Ok(parent_run_id.to_string());
    }
    let last_writer: Option<String> = conn
        .query_row(
            "SELECT run_id FROM run_plans WHERE space_id = ?1 AND thread_id = ?2
             ORDER BY version DESC, updated_at DESC LIMIT 1",
            params![space_id, thread_id],
            |row| row.get(0),
        )
        .ok();
    Ok(last_writer.unwrap_or_else(|| parent_run_id.to_string()))
}

/// What a linked step becomes when vamd's own row for it moves.
struct Tick {
    to: &'static str,
    /// The line for step position `n`, built only from vamd's words, a label and a host reason.
    line: Box<dyn Fn(i64) -> String>,
}

/// Moves the step linked to `(kind, link_id)` on the thread's board to `tick.to` (TB-R29 to R31):
/// `agent_state` stays, the version bumps, and `plan.snapshot` and `plan.step` (`by: "host"`) go
/// to the parent run's outbox. No link on the board (a newer hand-off took the step, an
/// unlinked hand-off, no board) is no move. A failure is logged and never blocks the caller.
fn move_linked(
    store: &SqliteWorkflowStore,
    space_id: &str,
    thread_id: &str,
    parent_run_id: &str,
    kind: &str,
    link_id: &str,
    tick: Tick,
) {
    let outcome = (|| -> Result<Option<(String, Vec<Appended>)>, OrchestratorError> {
        let conn = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = conn.unchecked_transaction()?;
        let before = read_steps(&tx, space_id, thread_id)?;
        let Some(old) = before.iter().find(|s| {
            s.link
                .as_ref()
                .is_some_and(|(k, id)| k == kind && id == link_id)
        }) else {
            return Ok(None);
        };
        let run_id = tick_run(&tx, parent_run_id, space_id, thread_id)?;
        let version = board_version(&tx, space_id, thread_id)? + 1;
        tx.execute(
            "UPDATE run_plans SET state = ?4, version = ?5, run_id = ?6, updated_at = ?7
             WHERE space_id = ?1 AND thread_id = ?2 AND step_id = ?3",
            params![
                space_id,
                thread_id,
                old.id,
                tick.to,
                version,
                run_id,
                now_secs()
            ],
        )?;
        let board = Board {
            version,
            steps: read_steps(&tx, space_id, thread_id)?,
        };
        let line = (tick.line)(old.position);
        let events = host_events(
            &tx,
            &run_id,
            thread_id,
            &board,
            &old.id,
            Some(old.state.as_str()),
            tick.to,
            &line,
        )?;
        tx.commit()?;
        Ok(Some((run_id, events)))
    })();
    match outcome {
        Ok(Some((run_id, events))) => publish(store, &run_id, events),
        Ok(None) => {}
        Err(e) => tracing::warn!(
            space_id,
            thread_id,
            link_id,
            "linked step not moved from its {kind} row: {e}"
        ),
    }
}

/// A linked delegation changed state (TB-R29): `done` completes the step, `failed` and
/// `not_started` fail it with the host's short reason, `queued` keeps it in progress with a
/// waiting line. Other states, and a delegation that links no step, do nothing. Nothing from the
/// child's report goes into a line.
pub fn on_delegation_state(
    store: &SqliteWorkflowStore,
    child_run_id: &str,
    new_state: &str,
    reason: &str,
) {
    use crate::delegation::{STATE_DONE, STATE_FAILED, STATE_NOT_STARTED, STATE_QUEUED};
    if ![STATE_DONE, STATE_FAILED, STATE_NOT_STARTED, STATE_QUEUED].contains(&new_state) {
        return;
    }
    let Ok(Some(row)) = store.get_delegation(child_run_id) else {
        return;
    };
    let label = line_text(
        &crate::delegation::agent_label(store, &row.owner_user_id, &row.agent_urn),
        HOST_TEXT_MAX,
    );
    let reason = line_text(reason, HOST_TEXT_MAX);
    let tick = match new_state {
        STATE_DONE => Tick {
            to: "completed",
            line: Box::new(move |n| format!("Step {n} done by {label}")),
        },
        STATE_QUEUED => Tick {
            to: "in_progress",
            line: Box::new(move |n| format!("Step {n} waiting: {label} is busy")),
        },
        _ => Tick {
            to: "failed",
            line: Box::new(move |n| {
                if reason.is_empty() {
                    format!("Step {n} failed: {label}")
                } else {
                    format!("Step {n} failed: {label} {reason}")
                }
            }),
        },
    };
    move_linked(
        store,
        &row.parent_space_id,
        &row.parent_thread_id,
        &row.parent_run_id,
        LINK_DELEGATION,
        child_run_id,
        tick,
    );
}

/// A linked job moved (BG-R34), set directly from its own row, as TB3's host ticks do: review
/// ready (and a conflict reopen) is `blocked` with `Review ready`; sent back for changes is
/// `in_progress` with `changes asked` (BG-R50); applied is `completed`;
/// discarded, expired and failed are `canceled`. `agent_state` stays. Other states, and a job
/// that links no step, do nothing. Only vamd's words go into a line, never the agent's.
pub fn on_background_state(
    store: &SqliteWorkflowStore,
    job: &crate::background::JobRow,
    new_state: &str,
) {
    use crate::background::{
        STATE_APPLIED, STATE_DISCARDED, STATE_EXPIRED, STATE_FAILED, STATE_REVIEW, STATE_RUNNING,
    };
    let tick = match new_state {
        STATE_RUNNING => Tick {
            to: "in_progress",
            line: Box::new(|n| format!("Step {n} in progress: changes asked")),
        },
        STATE_REVIEW => Tick {
            to: "blocked",
            line: Box::new(|n| format!("Step {n} blocked: Review ready")),
        },
        STATE_APPLIED => Tick {
            to: "completed",
            line: Box::new(|n| format!("Step {n} done: background job applied")),
        },
        STATE_DISCARDED | STATE_EXPIRED | STATE_FAILED => {
            let word = new_state.to_string();
            Tick {
                to: "canceled",
                line: Box::new(move |n| format!("Step {n} canceled: background job {word}")),
            }
        }
        _ => return,
    };
    move_linked(
        store,
        &job.main_space_id,
        &job.main_thread_id,
        &job.parent_run_id,
        LINK_BACKGROUND,
        &job.job_id,
        tick,
    );
}

/// A request ended (TB-R30): `replied` completes the linked step, `declined` and `expired` block
/// it, `closed` leaves it as it is. The colleague's reply or reason never goes into a line.
pub fn on_request_end(store: &SqliteWorkflowStore, row: &crate::requests::RequestRow) {
    use crate::requests::{STATE_DECLINED, STATE_EXPIRED, STATE_REPLIED};
    if ![STATE_REPLIED, STATE_DECLINED, STATE_EXPIRED].contains(&row.state.as_str()) {
        return;
    }
    let label = store
        .connection
        .lock()
        .ok()
        .and_then(|c| crate::users::person_on(&c, &row.to_user_id))
        .map(|p| p.label)
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "a colleague".to_string());
    let label = line_text(&label, HOST_TEXT_MAX);
    let tick = match row.state.as_str() {
        STATE_REPLIED => Tick {
            to: "completed",
            line: Box::new(move |n| format!("Step {n}: {label} replied")),
        },
        STATE_DECLINED => Tick {
            to: "blocked",
            line: Box::new(move |n| format!("Step {n} blocked: {label} declined")),
        },
        _ => Tick {
            to: "blocked",
            line: Box::new(move |n| format!("Step {n} blocked: {label} request expired")),
        },
    };
    move_linked(
        store,
        &row.from_space_id,
        &row.from_thread_id,
        &row.from_run_id,
        LINK_REQUEST,
        &row.request_id,
        tick,
    );
}

#[cfg(test)]
mod tests;
