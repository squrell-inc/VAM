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
//!   vamd code paths only (none exist in TB1); a `todo_write` upsert never touches them.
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
};
use vam_storage::thread_log::{records_without_rollbacks, Part, Record, MAIN_LANE};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// Outbox event: the whole board after a write (TB-R10).
pub const EVENT_SNAPSHOT: &str = "vam.v1.plan.snapshot";
/// Outbox event: one step that started, finished, was blocked or canceled (TB-R11).
pub const EVENT_STEP: &str = "vam.v1.plan.step";

/// The longest piece of step text a plan line carries, in chars (TB-R11).
const LINE_TEXT_MAX: usize = 120;
/// What the guest's `todo_write` answers a call it applied with. The rebuild after a rollback
/// keeps only calls that got it (a refused or denied call has another result).
const TODO_WRITE_OK_PREFIX: &str = "Merged ";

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

/// Deletes the board rows of a Space (same transaction as the Space's other rows, TB-R14).
pub(crate) fn delete_rows_of_space(
    connection: &Connection,
    space_id: &str,
) -> Result<(), OrchestratorError> {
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

fn read_steps(
    conn: &Connection,
    space_id: &str,
    thread_id: &str,
) -> Result<Vec<BoardStep>, OrchestratorError> {
    let mut statement = conn.prepare(
        "SELECT step_id, position, content, state, assignee, note, agent_state, link_kind, link_id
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
                && old.assignee == step.assignee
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
               assignee = excluded.assignee,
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
               assignee = excluded.assignee,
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

#[cfg(test)]
mod tests;
