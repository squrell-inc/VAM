//! How a session's workspace ends (AR-2.6, AR-2.8).
//!
//! Three rules hold the ordering together:
//!
//! 1. **One owner of the end.** A run being dispatched is *tracked*. A stop
//!    request kills the VM only ([`crate::manager::TerminateMode::VmOnly`]) and
//!    leaves the tree and the workspace lock; the run's finalizer then writes
//!    the end of the conversation and calls the full terminate, which settles
//!    the workspace. The stop endpoint waits for that settlement. Nothing else
//!    writes into the tree between the VM kill and the settlement.
//! 2. **Stop rolls back to the last complete turn commit** (decision 12): HEAD
//!    becomes that commit's files plus the tree's host `.vam/`, on both
//!    backends (a microVM's commit is a private copy of its image, read at the
//!    stop; an unreadable copy falls back to the previous complete commit). Every
//!    other end commits the live tree as before.
//! 3. **Work is never discarded.** A commit that fails moves the tree to
//!    `drive9/kept/` and records it; nothing in `sessions/` is deleted.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{params, OptionalExtension};
use tokio::sync::watch;
use vam_storage::app_data_state::{
    read_session_data, AppDataState, HeldSet, LastSave, SessionData,
};
use vam_storage::{Cause, PreparedEnd, WorkspaceManager};

use crate::data_sets::saving::{DataSession, EndFrom, EndSaves, Why};
use crate::data_sets::Reason;
use crate::error::OrchestratorError;
use crate::events::{
    TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED, TYPE_WORKSPACE_APP_DATA_KEPT,
    TYPE_WORKSPACE_COMMIT_FAILED,
};
use crate::workflow::SqliteWorkflowStore;

/// How long a stop request waits for the run's finalizer to settle the
/// workspace before it answers `stop_pending`.
pub const STOP_SETTLE_TIMEOUT: Duration = Duration::from_secs(60);

/// What the finalizer writes into the conversation about the files the end
/// commit holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSummary {
    pub files_hash: String,
    /// `live` (the tree as it is) or `turn_commit` (rolled back to a commit).
    pub base: &'static str,
    pub dropped: vam_storage::DroppedSummary,
    /// The data folders a stop kept from their checkpoint (DF-R21). They are in neither list
    /// of `dropped`.
    pub kept_data: Vec<KeptData>,
}

/// A data folder a `Stopped` end kept from its checkpoint instead of rolling it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptData {
    pub dir: String,
    /// When the checkpoint was taken (`taken_at_ms` of `app-data.json`).
    pub checkpoint_at_ms: u64,
}

/// How long the end waits for a data checkpoint pointer write that had already begun.
const CHECKPOINT_SEAL_WAIT: Duration = Duration::from_secs(5);

/// What the run's finalizer fixed before it wrote the end of the task: the
/// files the end commit holds, and how the tree is dealt with afterwards.
#[derive(Debug, Clone)]
pub struct EndPlan {
    pub prepared: PreparedEnd,
    pub disposition: Disposition,
    /// Remove (or, after a stop, move the rolled-back files out of) the session
    /// tree once HEAD reads back. Only a finalizer sets it: never a sweep that
    /// parks a paused or warm session.
    pub reclaim: bool,
    /// Files of the session hold app data that could not be saved: they are kept, not removed
    /// (DS-R237).
    pub data_not_saved: bool,
}

/// Where a stop's time went on the host (the `stop settled` line).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StopTiming {
    pub prepare_end_ms: u128,
    /// Reading the turn copy into a manifest (zero for a directory guest).
    pub resolve_ms: u128,
    /// Scanning the live image for the rolled-back list.
    pub scan_ms: u128,
}

#[derive(Debug)]
struct EndEntry {
    stop_requested: AtomicBool,
    settle_pending: AtomicBool,
    /// The finalizer has taken over: a stop now waits for it instead.
    finalizing: AtomicBool,
    /// Makes "a stop begins" and "the end is taken over" exclusive: whichever takes it first wins.
    arbiter: Mutex<()>,
    plan: Mutex<Option<EndPlan>>,
    done: watch::Sender<bool>,
}

/// The reason and error a run carries when the user stopped it (AR-3.7, Q7).
pub const STOPPED_REASON: &str = "stopped";
pub const STOPPED_BY_USER: &str = "stopped by user";

/// The stored result of a run the user stopped.
pub fn stopped_result_json() -> String {
    serde_json::json!({ "error": STOPPED_BY_USER, "reason": STOPPED_REASON }).to_string()
}

/// Sessions with a run being dispatched, and what is pending for each.
#[derive(Debug, Default)]
pub struct SessionEnds {
    map: Mutex<HashMap<String, Arc<EndEntry>>>,
    timings: Mutex<HashMap<String, StopTiming>>,
    /// Runs whose user stop is recorded (AR-3.7). Recorded before anything else is
    /// done for the stop, kept until the run's terminal state is written: whatever
    /// the guest reports after it cannot change the reason.
    run_stops: Mutex<HashSet<String>>,
    /// One stop at a time per run: a second stop waits, then reads the end.
    run_stop_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Sessions whose suspend teardown (SU-R2, SU-R18) found the VMM still there after its
    /// shutdown. Every later teardown of such a session must confirm the exit too before it
    /// releases the CID or settles the workspace; the mark goes once an exit is confirmed. Kept
    /// apart from the per-dispatch entries above, so the end of a run never clears it.
    unconfirmed_exits: Mutex<HashSet<String>>,
    /// Sessions whose machine died: their live files are never a version of an app's data
    /// (DS-R232).
    guests_gone: Mutex<HashSet<String>>,
}

impl SessionEnds {
    /// The machine of `session_id` died before its end began.
    pub fn mark_guest_gone(&self, session_id: &str) {
        let mut gone = self.guests_gone.lock().unwrap_or_else(|p| p.into_inner());
        gone.insert(session_id.to_string());
    }

    pub(crate) fn forget_guest(&self, session_id: &str) {
        let mut gone = self.guests_gone.lock().unwrap_or_else(|p| p.into_inner());
        gone.remove(session_id);
    }

    pub fn guest_gone(&self, session_id: &str) -> bool {
        let gone = self.guests_gone.lock().unwrap_or_else(|p| p.into_inner());
        gone.contains(session_id)
    }

    /// Marks `session_id` as having a VMM whose exit was not confirmed after a suspend teardown.
    pub fn mark_exit_unconfirmed(&self, session_id: &str) {
        if let Ok(mut set) = self.unconfirmed_exits.lock() {
            set.insert(session_id.to_string());
        }
    }

    /// Whether a suspend teardown of `session_id` left its VMM's exit unconfirmed. A poisoned
    /// lock answers `true`: the teardown then confirms the exit, which is the safe side.
    pub fn exit_unconfirmed(&self, session_id: &str) -> bool {
        self.unconfirmed_exits
            .lock()
            .map(|set| set.contains(session_id))
            .unwrap_or(true)
    }

    /// The VMM of `session_id` is confirmed gone.
    pub fn clear_exit_unconfirmed(&self, session_id: &str) {
        if let Ok(mut set) = self.unconfirmed_exits.lock() {
            set.remove(session_id);
        }
    }

    /// Records the user's stop of `run_id`. `true` for the first record.
    pub fn record_run_stop(&self, run_id: &str) -> bool {
        self.run_stops
            .lock()
            .map(|mut set| set.insert(run_id.to_string()))
            .unwrap_or(false)
    }

    pub fn run_stop_recorded(&self, run_id: &str) -> bool {
        self.run_stops
            .lock()
            .map(|set| set.contains(run_id))
            .unwrap_or(false)
    }

    /// Forgets the record once the run has its terminal state.
    pub fn clear_run_stop(&self, run_id: &str) {
        if let Ok(mut set) = self.run_stops.lock() {
            set.remove(run_id);
        }
        if let Ok(mut locks) = self.run_stop_locks.lock() {
            locks.remove(run_id);
        }
    }

    /// The lock one stop of the run holds while it works.
    pub fn run_stop_lock(&self, run_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .run_stop_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(run_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// The user's stop wins over what the guest reports after it: any end but a
    /// success becomes FAILED `stopped`. A run that had already succeeded keeps
    /// its success (Phase 2).
    pub fn apply_stop_precedence(
        &self,
        run_id: &str,
        state: &str,
        result_json: &str,
    ) -> (String, String) {
        if state != "SUCCEEDED" && self.run_stop_recorded(run_id) {
            return ("FAILED".to_string(), stopped_result_json());
        }
        (state.to_string(), result_json.to_string())
    }

    fn entry(&self, session_id: &str) -> Option<Arc<EndEntry>> {
        self.map.lock().ok()?.get(session_id).cloned()
    }

    /// Registers a session whose run is being dispatched. Only a tracked
    /// session can be stopped with a rollback, because only then is there a
    /// finalizer to settle it.
    pub fn track(&self, session_id: &str) {
        if let Ok(mut map) = self.map.lock() {
            map.entry(session_id.to_string()).or_insert_with(|| {
                Arc::new(EndEntry {
                    stop_requested: AtomicBool::new(false),
                    settle_pending: AtomicBool::new(false),
                    finalizing: AtomicBool::new(false),
                    arbiter: Mutex::new(()),
                    plan: Mutex::new(None),
                    done: watch::channel(false).0,
                })
            });
        }
    }

    /// Ends tracking and wakes any waiter.
    pub fn forget(&self, session_id: &str) {
        let removed = self.map.lock().ok().and_then(|mut m| m.remove(session_id));
        if let Some(entry) = removed {
            entry.settle_pending.store(false, Ordering::SeqCst);
            let _ = entry.done.send(true);
        }
    }

    /// Marks the session stopped by request. `false` when the session is not
    /// tracked (no finalizer would settle it); the caller then ends it the
    /// old way.
    pub fn begin_stop(&self, session_id: &str) -> bool {
        let Some(entry) = self.entry(session_id) else {
            return false;
        };
        let _arbiter = entry
            .arbiter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entry.finalizing.load(Ordering::SeqCst) {
            // The run has ended; its finalizer is settling the workspace.
            return false;
        }
        entry.stop_requested.store(true, Ordering::SeqCst);
        entry.settle_pending.store(true, Ordering::SeqCst);
        entry.done.send_replace(false);
        true
    }

    /// The run's finalizer takes over the end of the session: the workspace is
    /// settled once, by it. Later stops wait instead of starting another end.
    pub fn begin_finalize(&self, session_id: &str) {
        if let Some(entry) = self.entry(session_id) {
            let _arbiter = entry
                .arbiter
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            entry.finalizing.store(true, Ordering::SeqCst);
            entry.settle_pending.store(true, Ordering::SeqCst);
            entry.done.send_replace(false);
        }
    }

    /// The end of a session whose guest died is taken over, to pick the task up again
    /// (E10 Phase 4). Atomic with [`begin_stop`](Self::begin_stop): `false` when a stop of the
    /// session began first (the stop wins), or when the session is not tracked. On `true` the
    /// session is marked as being ended, so a stop that comes now waits for the settle, and no
    /// new turn commit is taken (`stop_requested` reads true so the end rolls back like a stop).
    pub fn begin_interrupt(&self, session_id: &str) -> bool {
        let Some(entry) = self.entry(session_id) else {
            return false;
        };
        let _arbiter = entry
            .arbiter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entry.stop_requested.load(Ordering::SeqCst) || entry.finalizing.load(Ordering::SeqCst) {
            return false;
        }
        entry.finalizing.store(true, Ordering::SeqCst);
        entry.stop_requested.store(true, Ordering::SeqCst);
        entry.settle_pending.store(true, Ordering::SeqCst);
        entry.done.send_replace(false);
        true
    }

    /// A run is being dispatched on this session (a stop of it is settled by its finalizer).
    pub fn is_tracked(&self, session_id: &str) -> bool {
        self.entry(session_id).is_some()
    }

    pub fn is_finalizing(&self, session_id: &str) -> bool {
        self.entry(session_id)
            .map(|e| e.finalizing.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    /// Remembers where a stop's host time went, for the stop endpoint to log.
    pub fn set_stop_timing(&self, session_id: &str, timing: StopTiming) {
        if let Ok(mut map) = self.timings.lock() {
            map.insert(session_id.to_string(), timing);
        }
    }

    pub fn take_stop_timing(&self, session_id: &str) -> Option<StopTiming> {
        self.timings.lock().ok()?.remove(session_id)
    }

    /// Stores the finalizer's plan for the settle that follows.
    pub fn set_plan(&self, session_id: &str, plan: EndPlan) {
        if let Some(entry) = self.entry(session_id) {
            if let Ok(mut slot) = entry.plan.lock() {
                *slot = Some(plan);
            }
        }
    }

    pub fn take_plan(&self, session_id: &str) -> Option<EndPlan> {
        self.entry(session_id)?.plan.lock().ok()?.take()
    }

    pub fn stop_requested(&self, session_id: &str) -> bool {
        self.entry(session_id)
            .map(|e| e.stop_requested.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    /// The run finished before the stop took effect: the end is a normal one.
    /// The workspace is still settled (the VM is gone), but live.
    pub fn demote_stop(&self, session_id: &str) {
        if let Some(entry) = self.entry(session_id) {
            entry.stop_requested.store(false, Ordering::SeqCst);
        }
    }

    /// A stop took the VM down and the tree has not been settled yet.
    pub fn settle_pending(&self, session_id: &str) -> bool {
        self.entry(session_id)
            .map(|e| e.settle_pending.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    /// The workspace of the session has been settled (committed or kept).
    pub fn finish_settle(&self, session_id: &str) {
        if let Some(entry) = self.entry(session_id) {
            entry.settle_pending.store(false, Ordering::SeqCst);
            let _ = entry.done.send(true);
        }
    }

    /// Waits until the session is settled or forgotten. `true` when it is.
    pub async fn wait_settled(&self, session_id: &str, timeout: Duration) -> bool {
        let Some(entry) = self.entry(session_id) else {
            return true;
        };
        let mut rx = entry.done.subscribe();
        if *rx.borrow() || !entry.settle_pending.load(Ordering::SeqCst) {
            return true;
        }
        tokio::time::timeout(timeout, async {
            loop {
                if *rx.borrow() {
                    return true;
                }
                if rx.changed().await.is_err() {
                    // Forgotten: the finalizer is done.
                    return true;
                }
            }
        })
        .await
        .unwrap_or(false)
    }
}

/// Keeps a session tracked for the life of a run's dispatch and forgets it on
/// drop, on every exit path.
pub struct RunTracking {
    store: Arc<SqliteWorkflowStore>,
    session_id: String,
    run_id: String,
}

impl RunTracking {
    pub fn new(store: Arc<SqliteWorkflowStore>, session_id: &str, run_id: &str) -> Self {
        store.session_ends.track(session_id);
        store.defer_run_result(run_id);
        // A stop recorded before this session was tracked (a resume the stop raced
        // with) applies to it at once; the stop handler takes the VM down.
        if store.session_ends.run_stop_recorded(run_id) {
            store.session_ends.begin_stop(session_id);
        }
        Self {
            store,
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
        }
    }
}

impl Drop for RunTracking {
    fn drop(&mut self) {
        // Whatever path ended the dispatch, a staged result is never lost.
        if let Err(e) = self.store.publish_run_result(&self.run_id, None) {
            tracing::error!("staged result of run {} not published: {e}", self.run_id);
        }
        self.store.session_ends.forget(&self.session_id);
    }
}

/// How a session's workspace is committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Commit the live tree (success, failure, park, expiry).
    Live,
    /// A stop: HEAD is the last complete turn commit's files plus the host
    /// `.vam/`, on either backend.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettleOutcome {
    Committed(String),
    /// The commit failed and the tree is now at `drive9/kept/<kept_id>`.
    Kept {
        kept_id: String,
        error: String,
    },
    /// The commit failed and the tree could not be moved either. It is still
    /// under `sessions/`, untouched.
    KeepFailed {
        error: String,
    },
    /// Nothing was materialized.
    NoTree,
}

/// A tree kept after a failed commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptRecord {
    pub session_id: String,
    pub workspace_id: String,
    pub run_id: String,
    pub kept_id: String,
    pub error: String,
    pub attempts: u32,
}

/// The workspace on both sides of a run (a receipt pin for E12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunWorkspaceHeads {
    pub run_id: String,
    pub head_before: String,
    pub files_hash_before: String,
    pub head_after: Option<String>,
    pub files_hash_after: Option<String>,
}

impl SqliteWorkflowStore {
    /// From now until [`publish_run_result`](Self::publish_run_result), the
    /// run's terminal state is staged, not written.
    pub fn defer_run_result(&self, run_id: &str) {
        if let Ok(mut map) = self.deferred_runs.lock() {
            map.entry(run_id.to_string()).or_insert(None);
        }
    }

    /// Stages a terminal result if the run is deferring. `true` when staged.
    pub(crate) fn stage_run_result(&self, run_id: &str, state: &str, result_json: &str) -> bool {
        match self.deferred_runs.lock() {
            Ok(mut map) => match map.get_mut(run_id) {
                Some(slot) => {
                    *slot = Some((state.to_string(), result_json.to_string()));
                    true
                }
                None => false,
            },
            Err(_) => false,
        }
    }

    /// The result staged for a run, if any.
    pub fn staged_run_result(&self, run_id: &str) -> Option<(String, String)> {
        self.deferred_runs.lock().ok()?.get(run_id)?.clone()
    }

    /// Ends deferral and writes the staged terminal result (or `replacement`,
    /// for a run whose workspace could not be committed). Returns the state
    /// written, or `None` when nothing was staged and no replacement given.
    pub fn publish_run_result(
        &self,
        run_id: &str,
        replacement: Option<(&str, &str)>,
    ) -> Result<Option<String>, OrchestratorError> {
        let staged = self
            .deferred_runs
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?
            .remove(run_id)
            .flatten();
        let (state, json) = match (replacement, staged) {
            (Some((state, json)), _) => (state.to_string(), json.to_string()),
            (None, Some(staged)) => staged,
            (None, None) => return Ok(None),
        };
        self.complete_run_with_result_now(run_id, &state, &json)?;
        Ok(Some(state))
    }

    /// Records the HEAD a run started from. The first call wins: a resumed run
    /// keeps its original start.
    pub fn record_run_head_before(
        &self,
        run_id: &str,
        session_id: &str,
        head_before: &str,
        files_hash_before: &str,
    ) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "INSERT OR IGNORE INTO run_workspace_heads
                (run_id, session_id, head_before, files_hash_before, updated_at)
             VALUES (?1, ?2, ?3, ?4, strftime('%s','now'))",
            params![run_id, session_id, head_before, files_hash_before],
        )?;
        Ok(())
    }

    /// Records the HEAD a run left, after its end commit.
    pub fn record_run_head_after(
        &self,
        run_id: &str,
        head_after: &str,
        files_hash_after: &str,
    ) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "UPDATE run_workspace_heads SET head_after = ?2, files_hash_after = ?3,
                updated_at = strftime('%s','now') WHERE run_id = ?1",
            params![run_id, head_after, files_hash_after],
        )?;
        Ok(())
    }

    pub fn run_workspace_heads(
        &self,
        run_id: &str,
    ) -> Result<Option<RunWorkspaceHeads>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(connection
            .query_row(
                "SELECT run_id, head_before, files_hash_before, head_after, files_hash_after
                 FROM run_workspace_heads WHERE run_id = ?1",
                [run_id],
                |row| {
                    Ok(RunWorkspaceHeads {
                        run_id: row.get(0)?,
                        head_before: row.get(1)?,
                        files_hash_before: row.get(2)?,
                        head_after: row.get(3)?,
                        files_hash_after: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn record_workspace_kept(
        &self,
        session_id: &str,
        workspace_id: &str,
        run_id: &str,
        kept_id: &str,
        error: &str,
    ) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "INSERT INTO workspace_kept
                (session_id, workspace_id, run_id, kept_id, error, attempts, state, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, 'kept', strftime('%s','now'))
             ON CONFLICT(session_id) DO UPDATE SET
                kept_id = excluded.kept_id, error = excluded.error,
                attempts = attempts + 1",
            params![session_id, workspace_id, run_id, kept_id, error],
        )?;
        Ok(())
    }

    pub fn kept_for_session(
        &self,
        session_id: &str,
    ) -> Result<Option<KeptRecord>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(connection
            .query_row(
                "SELECT session_id, workspace_id, run_id, kept_id, error, attempts
                 FROM workspace_kept WHERE session_id = ?1",
                [session_id],
                |row| {
                    Ok(KeptRecord {
                        session_id: row.get(0)?,
                        workspace_id: row.get(1)?,
                        run_id: row.get(2)?,
                        kept_id: row.get(3)?,
                        error: row.get(4)?,
                        attempts: row.get::<_, i64>(5)? as u32,
                    })
                },
            )
            .optional()?)
    }
}

/// The error text with the host's Drive9 root replaced, so an event or a run
/// result never names a host path.
pub fn scrub_host_paths(text: &str, wm: &WorkspaceManager) -> String {
    let root = wm.layout().sessions_dir();
    match root.parent().and_then(|p| p.to_str()) {
        Some(root) if !root.is_empty() => text.replace(root, "<drive9>"),
        _ => text.to_string(),
    }
}

/// Payload of `vam.v1.workspace.commit_failed`. It names a kept id, never a
/// host path.
pub fn commit_failed_payload(
    workspace_id: &str,
    session_id: &str,
    run_id: &str,
    kept_id: Option<&str>,
    error: &str,
    phase: &str,
) -> serde_json::Value {
    serde_json::json!({
        "workspace_id": workspace_id,
        "session_id": session_id,
        "run_id": run_id,
        "kept_id": kept_id,
        "error": error,
        "phase": phase,
        "reason": crate::turn_commit::RUN_ERROR_STORAGE_COMMIT_FAILED,
    })
}

/// Emits the commit-failed event on the run's outbox, if the run is known.
pub fn emit_commit_failed(store: &SqliteWorkflowStore, run_id: &str, payload: &serde_json::Value) {
    if run_id.is_empty() {
        return;
    }
    if let Err(e) =
        store.append_outbox_event(run_id, TYPE_WORKSPACE_COMMIT_FAILED, &payload.to_string())
    {
        tracing::error!("failed to emit {TYPE_WORKSPACE_COMMIT_FAILED}: {e}");
    }
}

/// Fixes the files of a session's end commit: the one place a plan is made,
/// whether the run's finalizer asks (`prepare_session_end`) or a settle with no
/// plan does (a dead tree at startup).
///
/// * A live end reads the live tree (or image).
/// * A stop resolves the newest complete turn commit to a manifest (a microVM's
///   deferred `image:<round>` token is read from its private copy; an unreadable
///   copy falls back to the previous complete commit, with `commit_failed`
///   raised for the bad one) and takes it as the base. With no complete commit
///   the base is the HEAD the run started from.
///
/// Blocking. An error here means the files of the end could not be fixed; the
/// settle then keeps the whole session tree.
pub fn plan_end(
    store: &SqliteWorkflowStore,
    wm: &WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
    disposition: Disposition,
    reclaim: bool,
) -> Result<(EndPlan, PreparedSummary), vam_storage::Drive9Error> {
    let started = std::time::Instant::now();
    let mut timing = StopTiming::default();
    let run_id = store
        .find_run_id_for_session(session_id)
        .map_err(|e| vam_storage::Drive9Error::Layout(e.to_string()))?
        .unwrap_or_default();
    // A save still in flight must not add a version after this end.
    store.app_data.seal(session_id, CHECKPOINT_SEAL_WAIT);
    let mut overlay = None;
    let mut base_round = None;
    let (base, label) = if disposition == Disposition::Stopped {
        let resolving = std::time::Instant::now();
        let resolved = if run_id.is_empty() {
            None
        } else {
            crate::turn_commit::resolve_stop_base_round(
                store,
                wm,
                &run_id,
                session_id,
                workspace_id,
            )?
        };
        timing.resolve_ms = resolving.elapsed().as_millis();
        base_round = resolved.as_ref().map(|(_, round)| *round);
        overlay = stop_data_overlay(wm, session_id, base_round);
        (
            vam_storage::EndBase::TurnCommit(resolved.map(|(hash, _)| hash)),
            "turn_commit",
        )
    } else {
        (vam_storage::EndBase::Live, "live")
    };
    // App data first, HEAD second: a cut between the two loses nothing (DS-R230).
    let saves = save_app_data(
        store,
        wm,
        session_id,
        workspace_id,
        &run_id,
        disposition,
        base_round,
    );
    let prepared = wm.prepare_end_with_data(
        session_id,
        workspace_id,
        base,
        overlay.as_ref().map(|(overlay, _)| overlay),
    )?;
    let mut kept_data = match overlay.as_ref() {
        Some((_, checkpoint_at_ms)) => {
            report_data_end(store, &run_id, &prepared, Some(*checkpoint_at_ms))
        }
        None => Vec::new(),
    };
    kept_data.extend(saves.kept.iter().map(|kept| KeptData {
        dir: kept.folder.clone(),
        checkpoint_at_ms: kept.saved_at_ms,
    }));
    timing.scan_ms = prepared.scan_ms;
    timing.prepare_end_ms = started.elapsed().as_millis();
    if disposition == Disposition::Stopped {
        store.session_ends.set_stop_timing(session_id, timing);
    }
    let summary = PreparedSummary {
        files_hash: prepared.files_hash.clone(),
        base: label,
        dropped: prepared.dropped.clone(),
        kept_data,
    };
    Ok((
        EndPlan {
            prepared,
            disposition,
            reclaim,
            data_not_saved: saves.files_must_stay(),
        },
        summary,
    ))
}

/// The answer of [`save_app_data`] when it can't tell what there is to save: the session's files
/// stay.
fn data_not_looked_at(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    reason: Reason,
) -> EndSaves {
    tracing::error!(
        session = session_id,
        reason = reason.as_str(),
        "the app data of an ending session was not looked at"
    );
    emit_run_event(
        store,
        run_id,
        TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED,
        &crate::app_data::end_failed_payload(&[]).to_string(),
    );
    let unknown = HeldSet {
        id: String::new(),
        folder: String::new(),
        version: None,
        last_save: None,
        saving: None,
    };
    EndSaves {
        not_saved: vec![(unknown, reason)],
        kept: Vec::new(),
    }
}

/// Saves the app data of an ending session, whose machine is down, and writes the events of it.
fn save_app_data(
    store: &SqliteWorkflowStore,
    wm: &WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
    run_id: &str,
    disposition: Disposition,
    base_round: Option<u32>,
) -> EndSaves {
    let at_round = |round| LastSave {
        run: run_id.to_string(),
        round,
    };
    let has_run = !run_id.is_empty();
    let gone = store.session_ends.guest_gone(session_id);
    let from = if disposition == Disposition::Stopped {
        EndFrom::Turn(base_round.map(at_round))
    } else if !gone {
        let newest = || store.max_turn_commit_round(run_id).unwrap_or(0);
        EndFrom::Live(has_run.then(|| at_round(newest())))
    } else if has_run {
        match store.last_complete_turn_commit(run_id, session_id) {
            Ok(row) => EndFrom::Turn(row.map(|row| at_round(row.round))),
            Err(_) => return data_not_looked_at(store, session_id, run_id, Reason::StorageFailed),
        }
    } else {
        EndFrom::Nothing
    };
    let why = match store.app_data.press(session_id).filter(|_| !has_run) {
        // A change in the machine of an app that no press saved came from the last one.
        Some(press) => Why {
            cause: Cause::Press,
            who: press.caller,
            press: Some(press.call_id),
        },
        None => Why {
            cause: Cause::AgentEdit,
            who: if has_run { run_id } else { "vam" }.to_string(),
            press: None,
        },
    };
    let session = DataSession {
        store,
        wm,
        space_id: workspace_id,
        session_id,
    };
    let saves = match session.save_at_end(&from, &why) {
        Ok(saves) => saves,
        Err(reason) => data_not_looked_at(store, session_id, run_id, reason),
    };
    if has_run && saves.not_saved.is_empty() {
        // A machine that is being put to sleep is woken only with the newest data (DS-R240).
        let recorded = session
            .held()
            .ok()
            .map(|held| crate::suspend::record_app_data(store, run_id, &held));
        if !matches!(recorded, Some(Ok(_))) {
            tracing::warn!(
                session = session_id,
                "the versions of app data not recorded"
            );
        }
    }
    for (set, reason) in saves.not_saved.iter().filter(|(set, _)| !set.id.is_empty()) {
        emit_run_event(
            store,
            run_id,
            TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED,
            &crate::app_data::end_save_failed_payload(*reason, set).to_string(),
        );
    }
    for kept in &saves.kept {
        emit_run_event(
            store,
            run_id,
            TYPE_WORKSPACE_APP_DATA_KEPT,
            &crate::app_data::kept_payload(&kept.folder, kept.saved_at_ms).to_string(),
        );
    }
    saves
}

/// What a session of an older VAM noted about its data folders. `None` for any other session,
/// whose app data has its own histories (DS-R257).
fn old_state(
    wm: &WorkspaceManager,
    session_id: &str,
) -> Result<Option<AppDataState>, vam_storage::Drive9Error> {
    match read_session_data(wm.layout(), session_id)? {
        SessionData::Old(state) => Ok(Some(state)),
        SessionData::Held(_) => Ok(None),
    }
}

fn emit_run_event(store: &SqliteWorkflowStore, run_id: &str, event_type: &str, payload: &str) {
    if run_id.is_empty() {
        return;
    }
    if let Err(e) = store.append_outbox_event(run_id, event_type, payload) {
        tracing::error!("failed to emit {event_type}: {e}");
    }
}

/// The data checkpoint a `Stopped` end of an older VAM's session lays over the base (DF-R15): the checkpoint of
/// `app-data.json` when it is at least as new as the base's turn commit (`base_round`; the
/// base is newer only when its round is higher), with its `taken_at_ms`. `None` leaves the base
/// as it is: no data folders, no checkpoint, or a newer base. A state file that cannot be read
/// is the same as an unreadable checkpoint (DF-R19): the base's copy is used, the end-phase
/// failure event is written, and the end goes on.
fn stop_data_overlay(
    wm: &WorkspaceManager,
    session_id: &str,
    base_round: Option<u32>,
) -> Option<(vam_storage::DataOverlay, u64)> {
    let state = match old_state(wm, session_id) {
        Ok(state) => state?,
        Err(e) => {
            // [`save_app_data`] writes the event.
            tracing::error!(
                session = session_id,
                "app-data.json is unreadable at the end; the base's data folders are used: {e}"
            );
            return None;
        }
    };
    let checkpoint = state.checkpoint?;
    if state.dirs.is_empty() || !checkpoint.is_newer_than_base(base_round) {
        return None;
    }
    Some((
        vam_storage::DataOverlay {
            manifest_hash: checkpoint.manifest_hash,
            dirs: state.dirs,
        },
        checkpoint.taken_at_ms,
    ))
}

/// Writes the events of a data overlay's outcome and returns the folders it kept: one
/// `app_data_kept` per kept folder when `announce_kept` has the checkpoint time (a `Stopped`
/// end, DF-R31), one end-phase `app_data_checkpoint_failed` per folder whose checkpoint could
/// not be read (DF-R19).
fn report_data_end(
    store: &SqliteWorkflowStore,
    run_id: &str,
    prepared: &vam_storage::PreparedEnd,
    announce_kept: Option<u64>,
) -> Vec<KeptData> {
    for dir in &prepared.data_fell_back {
        emit_run_event(
            store,
            run_id,
            TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED,
            &crate::app_data::end_failed_payload(std::slice::from_ref(dir)).to_string(),
        );
    }
    let Some(checkpoint_at_ms) = announce_kept else {
        return Vec::new();
    };
    prepared
        .data_kept
        .iter()
        .map(|dir| {
            emit_run_event(
                store,
                run_id,
                TYPE_WORKSPACE_APP_DATA_KEPT,
                &crate::app_data::kept_payload(dir, checkpoint_at_ms).to_string(),
            );
            KeptData {
                dir: dir.clone(),
                checkpoint_at_ms,
            }
        })
        .collect()
}

/// The end of an older VAM's dead tree that no running run owns (DF-R16): committed live as ever, but each
/// data folder is replaced by its checkpoint from `app-data.json`. `None` when there is nothing
/// to replace (no `app-data.json`, no data folders, a null checkpoint) or the plan could not be
/// made: the end is then committed the old way, unchanged. A checkpoint that cannot be read
/// keeps the live copy of that folder and writes the end-phase failure event.
pub fn plan_dead_tree_data(
    store: &SqliteWorkflowStore,
    wm: &WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
) -> Option<EndPlan> {
    let state = match old_state(wm, session_id) {
        Ok(state) => state?,
        Err(e) => {
            tracing::error!(
                session = session_id,
                "app-data.json of a dead tree is unreadable; its data folders are committed as they are: {e}"
            );
            return None;
        }
    };
    let checkpoint = state.checkpoint?;
    if state.dirs.is_empty() {
        return None;
    }
    let overlay = vam_storage::DataOverlay {
        manifest_hash: checkpoint.manifest_hash,
        dirs: state.dirs,
    };
    let prepared = match wm.prepare_end_with_data(
        session_id,
        workspace_id,
        vam_storage::EndBase::Live,
        Some(&overlay),
    ) {
        Ok(prepared) => prepared,
        Err(e) => {
            tracing::warn!(
                session = session_id,
                "the dead tree's data checkpoint could not be planned; it is committed as it is: {e}"
            );
            return None;
        }
    };
    let run_id = store
        .find_run_id_for_session(session_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    report_data_end(store, &run_id, &prepared, None);
    Some(EndPlan {
        prepared,
        disposition: Disposition::Live,
        reclaim: true,
        data_not_saved: false,
    })
}

/// The end of an older VAM's app session (no run) whose guest died while vamd was running: settled like a
/// dead tree at restart (DF-R16), the live tree committed with each data folder replaced by its
/// newest checkpoint. DF-R15/DF-R16 change, option B, approved by Roshan 2026-12-09. `None` for a session a
/// run owns or one that is not an app session (a run's own end plans itself), and when there is
/// no checkpoint to lay over the tree: the end is then committed as it always was. A checkpoint
/// read still in flight is sealed first, so the pointer is read once and trusted.
pub fn plan_dead_app_session(
    store: &SqliteWorkflowStore,
    wm: &WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
) -> Option<EndPlan> {
    if !is_app_session(store, session_id) {
        return None;
    }
    store.app_data.seal(session_id, CHECKPOINT_SEAL_WAIT);
    plan_dead_tree_data(store, wm, session_id, workspace_id)
}

/// Commits (or, if that fails, keeps) the session's tree and releases the
/// workspace lock. Blocking: callers run it on a blocking thread.
///
/// If the run's finalizer fixed an [`EndPlan`] (the files and their hash, written
/// into the conversation before this), HEAD is composed from it. Otherwise the
/// end is planned here, the old way. A failed commit never calls `discard`: the
/// tree moves to `kept/`, a `workspace_kept` row and the `commit_failed` event
/// record it, and the run's finalizer ends the run `storage_commit_failed`.
pub fn settle_workspace(
    store: &SqliteWorkflowStore,
    wm: &WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
    disposition: Disposition,
) -> SettleOutcome {
    let plan = store.session_ends.take_plan(session_id);
    // Nobody plans the end of an app's session, and nothing reads its files after it.
    let reclaim = is_app_session(store, session_id);
    settle_with_plan(
        store,
        wm,
        session_id,
        workspace_id,
        disposition,
        plan,
        reclaim,
    )
}

/// Whether the session served an app, not a run.
fn is_app_session(store: &SqliteWorkflowStore, session_id: &str) -> bool {
    matches!(store.find_run_id_for_session(session_id), Ok(None))
        && matches!(store.session_origin(session_id).as_deref(), Ok("app"))
}

/// [`settle_workspace`] with the plan given, and `reclaim_unplanned` for an end
/// nobody planned (a dead session settled at startup): the tree is reclaimed
/// after the commit like a finalizer's.
pub fn settle_with_plan(
    store: &SqliteWorkflowStore,
    wm: &WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
    disposition: Disposition,
    plan: Option<EndPlan>,
    reclaim_unplanned: bool,
) -> SettleOutcome {
    let materialized = wm.layout().session_dir(session_id).join("materialized");
    if !materialized.exists() {
        if let Err(e) = wm.discard(session_id, workspace_id) {
            tracing::error!(
                "failed to discard unmaterialized workspace '{workspace_id}' for session '{session_id}': {e:?}"
            );
        }
        return SettleOutcome::NoTree;
    }
    let looked_up = store.find_run_id_for_session(session_id);

    let stopped_rollback = disposition == Disposition::Stopped;
    // A stop nobody planned (a dead session settled at startup) is planned here,
    // the same way the finalizer plans one. If that fails the commit fails and
    // the tree is kept whole.
    // The same when its run can't be looked up: its turn commits hold app data.
    let (run_id, mut planning_error) = match looked_up {
        Ok(run_id) => (run_id.unwrap_or_default(), None),
        Err(e) if plan.is_none() => (
            String::new(),
            Some(vam_storage::Drive9Error::Layout(e.to_string())),
        ),
        Err(_) => (String::new(), None),
    };
    let plan = match plan {
        None if stopped_rollback => {
            match plan_end(
                store,
                wm,
                session_id,
                workspace_id,
                disposition,
                reclaim_unplanned,
            ) {
                Ok((plan, _summary)) => Some(plan),
                Err(e) => {
                    planning_error = Some(e);
                    None
                }
            }
        }
        other => other,
    };
    // The manifest whose files the end commit holds, when it is not the live
    // tree: what a stop's rolled-back files are measured against.
    let mut base_for_diff: Option<String> = None;
    let mut data_not_saved = false;
    let committed = if let Some(error) = planning_error {
        Err(error)
    } else if let Some(plan) = plan.as_ref() {
        base_for_diff = plan.prepared.base_manifest.clone();
        data_not_saved = plan.data_not_saved;
        wm.finish_end(session_id, workspace_id, &plan.prepared)
            .and_then(|hash| wm.release_lock(workspace_id, session_id).map(|_| hash))
    } else {
        store.app_data.seal(session_id, CHECKPOINT_SEAL_WAIT);
        let saves = save_app_data(
            store,
            wm,
            session_id,
            workspace_id,
            &run_id,
            disposition,
            None,
        );
        data_not_saved = saves.files_must_stay();
        wm.commit_and_release(session_id, workspace_id)
    };

    match committed {
        Ok(hash) => {
            let _ = store.update_active_manifest_hash(session_id, &hash);
            // DF-R23: a refresh failure never fails the end.
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            if let Err(e) = crate::page_publish::refresh_app_snapshots(
                store,
                wm.layout(),
                workspace_id,
                &hash,
                now_ms,
            ) {
                tracing::warn!(
                    session = session_id,
                    "app snapshot refresh failed (the last good ones stay): {e}"
                );
            }
            if stopped_rollback && !run_id.is_empty() {
                let _ = store.fail_pending_turn_commits(
                    &run_id,
                    session_id,
                    "the task was stopped before the commit completed",
                );
            }
            if !run_id.is_empty() {
                let files_hash = wm
                    .manifest_files_hash(workspace_id, &hash)
                    .unwrap_or_default();
                let _ = store.record_run_head_after(&run_id, &hash, &files_hash);
            }
            let reclaim = plan
                .as_ref()
                .map(|p| p.reclaim)
                .unwrap_or(reclaim_unplanned);
            if reclaim && data_not_saved {
                match wm.keep_session(session_id, workspace_id) {
                    Ok(kept_id) => tracing::error!(
                        session = session_id,
                        "app data of this session is not saved; its files are at kept/{kept_id}"
                    ),
                    Err(e) => tracing::error!(
                        session = session_id,
                        "app data of this session is not saved, and its files stay under \
                         sessions/: {}",
                        scrub_host_paths(&e.to_string(), wm)
                    ),
                }
            } else if reclaim {
                match wm.reclaim_session_tree(
                    session_id,
                    workspace_id,
                    &hash,
                    base_for_diff.as_deref(),
                    stopped_rollback,
                    plan.as_ref().and_then(|p| p.prepared.rolled_back.clone()),
                    vam_storage::ROLLED_BACK_KEEP_CAP_BYTES,
                ) {
                    Ok(report) => {
                        if report.kept_files > 0 || report.skipped_over_cap > 0 {
                            tracing::info!(
                                session = session_id,
                                kept = report.kept_files,
                                kept_bytes = report.kept_bytes,
                                skipped = report.skipped_over_cap,
                                "rolled-back files moved to kept/"
                            );
                        }
                    }
                    Err(e) => tracing::warn!(
                        session = session_id,
                        "session tree not reclaimed (it stays for gc): {e}"
                    ),
                }
            }
            SettleOutcome::Committed(hash)
        }
        Err(commit_err) => {
            let error = scrub_host_paths(&commit_err.to_string(), wm);
            tracing::error!(
                "workspace commit failed for session '{session_id}' ({workspace_id}): {error}; keeping the tree"
            );
            match wm.keep_session(session_id, workspace_id) {
                Ok(kept_id) => {
                    if let Err(e) = store.record_workspace_kept(
                        session_id,
                        workspace_id,
                        &run_id,
                        &kept_id,
                        &error,
                    ) {
                        tracing::error!("failed to record the kept tree '{kept_id}': {e}");
                    }
                    emit_commit_failed(
                        store,
                        &run_id,
                        &commit_failed_payload(
                            workspace_id,
                            session_id,
                            &run_id,
                            Some(&kept_id),
                            &error,
                            "session_end",
                        ),
                    );
                    SettleOutcome::Kept { kept_id, error }
                }
                Err(keep_err) => {
                    let keep_error = scrub_host_paths(&keep_err.to_string(), wm);
                    tracing::error!(
                        "could not keep the tree of session '{session_id}' either: {keep_error}; it stays under sessions/"
                    );
                    emit_commit_failed(
                        store,
                        &run_id,
                        &commit_failed_payload(
                            workspace_id,
                            session_id,
                            &run_id,
                            None,
                            &format!("{error}; keeping the tree failed: {keep_error}"),
                            "session_end",
                        ),
                    );
                    SettleOutcome::KeepFailed {
                        error: format!("{error}; {keep_error}"),
                    }
                }
            }
        }
    }
}

/// What the host needs to end a parked run itself.
#[derive(Debug, Clone)]
pub struct ParkedEnd {
    pub session_id: String,
    pub run_id: String,
    pub user_prompt: String,
    pub thread_ref: String,
    pub model: String,
    /// `None`: the user stopped the run. `Some(reason)`: the host ends it as failed for that
    /// reason (a run that crashed or restarted too often to be resumed again).
    pub failure: Option<String>,
}

/// Ends the user-stopped run that is parked on an approval whose VM is gone, on the host
/// (AR-3.7): no VM is booted. The conversation gets "Not run: stopped by user" for the
/// calls the approval held back and `task_end: stopped`, HEAD is the last complete turn
/// commit's files plus the conversation, and the session tree is reclaimed.
///
/// The tree to write into is the workspace's host `.vam/` read from HEAD
/// ([`WorkspaceManager::materialize_host_dir`]), unless the session still holds the
/// workspace lock over a tree (a stop took its VM down first): that tree is settled as it is.
pub async fn end_parked_on_host(
    store: &Arc<SqliteWorkflowStore>,
    wm: &Arc<WorkspaceManager>,
    end: ParkedEnd,
) -> Result<SettleOutcome, OrchestratorError> {
    let session = store.load_session(&end.session_id)?;
    if crate::manager::session_is_warm(&session) {
        return Err(OrchestratorError::Conflict(format!(
            "session '{}' is still live",
            end.session_id
        )));
    }
    let workspace_id = session.workspace_id.clone();
    let core =
        |e: vam_storage::Drive9Error| OrchestratorError::Core(scrub_host_paths(&e.to_string(), wm));
    // 1. The tree the conversation is written into.
    {
        let (wm, sid, ws) = (wm.clone(), end.session_id.clone(), workspace_id.clone());
        tokio::task::spawn_blocking(move || -> Result<(), vam_storage::Drive9Error> {
            let tree = wm.layout().session_dir(&sid).join("materialized");
            let holds = wm.lock_holder(&ws)?.as_deref() == Some(sid.as_str());
            if holds && tree.is_dir() {
                return Ok(());
            }
            wm.materialize_host_dir(&sid, &ws).map(|_| ())
        })
        .await
        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))?
        .map_err(core)?;
    }
    // 2. The files of the end commit, fixed first so the conversation can name their hash.
    let (plan, summary) = {
        let (store, wm, sid, ws) = (
            store.clone(),
            wm.clone(),
            end.session_id.clone(),
            workspace_id.clone(),
        );
        tokio::task::spawn_blocking(move || {
            plan_end(&store, &wm, &sid, &ws, Disposition::Stopped, true)
        })
        .await
        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))?
        .map_err(core)?
    };
    // 3. The end of the conversation.
    let recorder = crate::thread_recorder::ThreadRecorder::new(
        end.session_id.clone(),
        store.clone(),
        wm.layout().clone(),
    );
    if end.failure.is_none() {
        recorder.mark_user_stop();
    }
    recorder.set_end_commit(
        &summary.files_hash,
        summary.base,
        &summary.dropped,
        &summary.kept_data,
    );
    let log_head = match end.failure.as_deref() {
        None => recorder.record_stop().await,
        Some(reason) => recorder.record_interrupted("failed", reason).await,
    };
    // 4. The timeline turn every end writes.
    {
        let tree = wm
            .layout()
            .session_dir(&end.session_id)
            .join("materialized");
        let events = store
            .read_outbox_for_run(&end.run_id, 0)
            .unwrap_or_default();
        let trajectory = crate::trajectory::summarize_trajectory(&events);
        let head_before = store
            .run_workspace_heads(&end.run_id)
            .ok()
            .flatten()
            .map(|h| h.head_before)
            .unwrap_or_default();
        let log_range = match (recorder.run_first_seq(), &log_head) {
            (Some(from), Some(head)) => Some(vam_storage::TurnLogRange {
                seq_from: from,
                seq_to: head.seq,
                head_digest: head.digest.clone(),
            }),
            _ => None,
        };
        let turn_workspace = vam_storage::TurnWorkspace {
            head_before: head_before.clone(),
            files_hash: summary.files_hash.clone(),
        };
        if let Err(e) = vam_storage::append_turn_full(
            &tree,
            &end.thread_ref,
            &end.run_id,
            &end.user_prompt,
            if end.failure.is_none() {
                "(the task was stopped)"
            } else {
                "(the task did not finish)"
            },
            if end.model.is_empty() {
                "unknown"
            } else {
                &end.model
            },
            &head_before,
            None,
            Some(&trajectory),
            log_range.as_ref(),
            Some(&turn_workspace),
        ) {
            tracing::error!("[orchestrator] timeline append failed: {e}");
        }
    }
    // 5. HEAD, the lock, the tree.
    let (store_c, wm_c, sid, ws) = (
        store.clone(),
        wm.clone(),
        end.session_id.clone(),
        workspace_id,
    );
    let outcome = tokio::task::spawn_blocking(move || {
        settle_with_plan(
            &store_c,
            &wm_c,
            &sid,
            &ws,
            Disposition::Stopped,
            Some(plan),
            false,
        )
    })
    .await
    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))?;
    store.remove_thread_recorder(&end.session_id);
    Ok(outcome)
}

/// How long a dead session's VMM gets to exit before its image is read.
pub const DEAD_VMM_EXIT_WAIT: Duration = Duration::from_secs(5);

/// Waits until the VMM `pid` is gone, but only while it is still the process the
/// session recorded (`start_time` is field 22 of `/proc/<pid>/stat`): a reused
/// pid is somebody else. A zombie counts as gone. `true` when it is gone.
pub async fn wait_for_vmm_exit(pid: u32, start_time: Option<u64>, timeout: Duration) -> bool {
    let started = std::time::Instant::now();
    loop {
        if !vmm_still_running(pid, start_time) {
            return true;
        }
        if started.elapsed() >= timeout {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn vmm_still_running(pid: u32, start_time: Option<u64>) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    // `pid (comm) S ... starttime ...`: fields after the last ')'.
    let Some(rest) = stat.rsplit(')').next() else {
        return false;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if matches!(fields.first().copied(), Some("Z") | Some("X")) {
        return false;
    }
    match (
        start_time,
        fields.get(19).and_then(|f| f.parse::<u64>().ok()),
    ) {
        (Some(recorded), Some(actual)) => recorded == actual,
        // Without a recorded start time the pid cannot be told from a reused one.
        _ => false,
    }
}

/// What a restart does with the run of a dead session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeadRunFate {
    /// The run was not being worked on (it had ended, or it is parked).
    NotRunning,
    /// It waits to be picked up on a new session.
    Resume,
    /// The user's stop is marked: it ends `stopped`.
    Stopped,
    /// It never began (nothing in the conversation): it ends as it always did.
    Failed,
}

/// Settles the trees [`crate::reconcile`] found over a dead session's lock.
///
/// A run that was being worked on waits to be resumed on a new session (`run_resume`, reason
/// `vamd_restarted`): its workspace is rolled back to its last complete turn commit like a
/// stop (decision 12) and its conversation keeps the model's last decided round open. One whose
/// stop is marked ends `stopped`; one that never began (nothing in its conversation) ends
/// `FAILED` `vamd_restarted` as before. Any other
/// tree (the run had ended, or there was no run) is committed as it is. A
/// commit that fails keeps the tree. Either way the tree is reclaimed once
/// HEAD reads back. Returns how many sessions were settled.
pub async fn settle_dead_trees(
    store: &Arc<SqliteWorkflowStore>,
    wm: &Arc<WorkspaceManager>,
    trees: &[crate::reconcile::DeadTree],
) -> usize {
    let mut settled = 0;
    for tree in trees {
        if let Some(pid) = tree.vmm_pid {
            if !wait_for_vmm_exit(pid, tree.vmm_start_time, DEAD_VMM_EXIT_WAIT).await {
                tracing::warn!(
                    session = %tree.session_id,
                    "the dead session's VMM is still running after {:?}; settling anyway",
                    DEAD_VMM_EXIT_WAIT
                );
            }
        }
        let run_id = store
            .find_run_id_for_session(&tree.session_id)
            .ok()
            .flatten();
        let running = run_id.as_ref().is_some_and(|run| {
            store
                .get_run_state(run)
                .map(|state| {
                    !matches!(
                        state.to_ascii_uppercase().as_str(),
                        "SUCCEEDED" | "FAILED" | "CANCELLED" | "TIMED_OUT" | "REJECTED" | "PAUSED"
                    )
                })
                .unwrap_or(false)
        });
        // What becomes of a run that was being worked on (E10 Phase 4): it waits to be picked up
        // again on a new session, unless the user's stop is marked or it never began (nothing in
        // the log), which end it as before.
        let mut fate = DeadRunFate::NotRunning;
        if running {
            let recorder = crate::thread_recorder::ThreadRecorder::new(
                tree.session_id.clone(),
                store.clone(),
                wm.layout().clone(),
            );
            let stopped = run_id
                .as_deref()
                .is_some_and(|run| store.run_stop_known(run));
            if stopped {
                recorder.mark_user_stop();
                recorder.record_stop().await;
                fate = DeadRunFate::Stopped;
            } else if recorder.run_has_task_start().await {
                recorder.record_interrupted_for_resume().await;
                fate = DeadRunFate::Resume;
            } else {
                recorder
                    .record_interrupted("interrupted", "vamd_restarted")
                    .await;
                fate = DeadRunFate::Failed;
            }
        }
        let disposition = if running {
            Disposition::Stopped
        } else {
            Disposition::Live
        };
        store.session_ends.mark_guest_gone(&tree.session_id);
        let (store_c, wm_c, session, workspace) = (
            store.clone(),
            wm.clone(),
            tree.session_id.clone(),
            tree.workspace_id.clone(),
        );
        let outcome = tokio::task::spawn_blocking(move || {
            // A running run takes the stop path, which lays the checkpoint over its base
            // itself (DF-R15); a tree no run owns is committed live with each data folder
            // replaced by its checkpoint (DF-R16).
            let plan = if disposition == Disposition::Live {
                plan_dead_tree_data(&store_c, &wm_c, &session, &workspace)
            } else {
                None
            };
            settle_with_plan(
                &store_c,
                &wm_c,
                &session,
                &workspace,
                disposition,
                plan,
                true,
            )
        })
        .await;
        match outcome {
            Ok(SettleOutcome::Kept { ref kept_id, .. }) => {
                tracing::error!(
                    session = %tree.session_id,
                    "the dead session's workspace could not be committed; kept as '{kept_id}'"
                );
            }
            Ok(_) => {}
            Err(e) => {
                tracing::error!(session = %tree.session_id, "settling a dead tree panicked: {e}");
                continue;
            }
        }
        if let Some(run) = run_id.as_ref().filter(|_| running) {
            let kept = matches!(
                outcome,
                Ok(SettleOutcome::Kept { .. }) | Ok(SettleOutcome::KeepFailed { .. })
            );
            if fate == DeadRunFate::Resume && kept {
                fate = DeadRunFate::Failed;
            }
            if fate == DeadRunFate::Resume {
                match store.mark_resume_pending(
                    run,
                    crate::resume_store::REASON_VAMD_RESTARTED,
                    &tree.workspace_id,
                    &tree.session_id,
                ) {
                    Ok(crate::resume_store::PendingOutcome::Pending) => {
                        // Its active time stops while it waits.
                        let _ = store.end_active_segment(run, crate::catalog::unix_timestamp());
                        tracing::info!(%run, "the run waits to be resumed after the restart");
                    }
                    Ok(crate::resume_store::PendingOutcome::Stopped) => {
                        fate = DeadRunFate::Stopped;
                    }
                    Err(e) => {
                        tracing::error!(%run, "run not marked for resume after the restart: {e}");
                        fate = DeadRunFate::Failed;
                    }
                }
            }
            let json = match fate {
                DeadRunFate::Resume | DeadRunFate::NotRunning => None,
                DeadRunFate::Stopped => Some(stopped_result_json()),
                DeadRunFate::Failed => Some(
                    serde_json::json!({
                        "error": "vamd restarted while the task was running",
                        "reason": "vamd_restarted",
                    })
                    .to_string(),
                ),
            };
            if let Some(json) = json {
                if fate == DeadRunFate::Stopped {
                    store.session_ends.record_run_stop(run);
                }
                if let Err(e) = store.complete_run_with_result(run, "FAILED", &json) {
                    tracing::error!(%run, "run not completed after the restart: {e}");
                }
            }
        }
        settled += 1;
    }
    settled
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_storage::Drive9Backend;

    #[test]
    fn only_a_tracked_session_can_be_stopped() {
        let ends = SessionEnds::default();
        assert!(!ends.begin_stop("s1"));
        ends.track("s1");
        assert!(!ends.stop_requested("s1"));
        assert!(ends.begin_stop("s1"));
        assert!(ends.stop_requested("s1"));
        assert!(ends.settle_pending("s1"));
        ends.finish_settle("s1");
        assert!(!ends.settle_pending("s1"));
        ends.forget("s1");
        assert!(!ends.stop_requested("s1"));
    }

    #[test]
    fn a_finished_run_demotes_a_stop_to_a_live_end() {
        let ends = SessionEnds::default();
        ends.track("s1");
        ends.begin_stop("s1");
        ends.demote_stop("s1");
        assert!(!ends.stop_requested("s1"));
        assert!(
            ends.settle_pending("s1"),
            "the tree still has to be settled"
        );
    }

    #[tokio::test]
    async fn a_waiter_wakes_on_settle_and_times_out_otherwise() {
        let ends = Arc::new(SessionEnds::default());
        // Not tracked: nothing to wait for.
        assert!(ends.wait_settled("none", Duration::from_millis(10)).await);

        ends.track("s1");
        ends.begin_stop("s1");
        assert!(!ends.wait_settled("s1", Duration::from_millis(30)).await);

        let waiter = {
            let ends = ends.clone();
            tokio::spawn(async move { ends.wait_settled("s1", Duration::from_secs(5)).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        ends.finish_settle("s1");
        assert!(waiter.await.expect("join"));
    }

    #[tokio::test]
    async fn forgetting_a_session_wakes_its_waiters() {
        let ends = Arc::new(SessionEnds::default());
        ends.track("s1");
        ends.begin_stop("s1");
        let waiter = {
            let ends = ends.clone();
            tokio::spawn(async move { ends.wait_settled("s1", Duration::from_secs(5)).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        ends.forget("s1");
        assert!(waiter.await.expect("join"));
    }

    #[test]
    fn the_commit_failed_payload_names_a_kept_id_not_a_path() {
        let payload = commit_failed_payload("ws", "s1", "run", Some("s1"), "disk full", "x");
        assert_eq!(payload["kept_id"], "s1");
        assert_eq!(payload["reason"], "storage_commit_failed");
        assert!(!payload.to_string().contains('/'));
    }

    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-settle";

    struct Rig {
        _dir: tempfile::TempDir,
        store: SqliteWorkflowStore,
        wm: WorkspaceManager,
    }

    fn rig(backend: Drive9Backend) -> Rig {
        let dir = tempfile::tempdir().expect("dir");
        let wm = match backend {
            Drive9Backend::Directory => {
                vam_storage::open_workspace_manager_with(dir.path(), backend).expect("wm")
            }
            Drive9Backend::Ext4Image => {
                let layout = vam_storage::Drive9Config::new(dir.path()).layout();
                let chunks = vam_storage::ChunkStore::new(layout.clone());
                let manifests = vam_storage::ManifestManager::new(layout.clone(), chunks.clone());
                let cache =
                    vam_storage::CacheManager::new(layout.clone(), chunks.clone()).expect("cache");
                WorkspaceManager::new(
                    layout,
                    chunks,
                    manifests,
                    cache,
                    Box::new(vam_storage::MockImageIo),
                )
            }
        };
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .persist_run_spec(
                RUN,
                r#"{"inputs":{"prompt":"go"}}"#,
                Some("s1"),
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .expect("run");
        Rig {
            _dir: dir,
            store,
            wm,
        }
    }

    fn materialize(r: &Rig, session: &str, ws: &str) -> std::path::PathBuf {
        r.wm.materialize(
            session,
            ws,
            &vam_storage::StorageProfile::new("t".into(), 8 * 1024 * 1024),
            None,
            None,
            None,
        )
        .expect("materialize")
    }

    fn head_paths(r: &Rig, ws: &str) -> Vec<String> {
        let layout = r.wm.layout().clone();
        let chunks = vam_storage::ChunkStore::new(layout.clone());
        let manifests = vam_storage::ManifestManager::new(layout, chunks);
        let head = manifests.read_head(ws).expect("head").expect("some head");
        manifests
            .get_manifest(ws, &head)
            .expect("manifest")
            .files
            .into_iter()
            .map(|f| f.path)
            .collect()
    }

    #[test]
    fn a_live_end_commits_the_tree_and_releases_the_lock() {
        let r = rig(Drive9Backend::Directory);
        let tree = materialize(&r, "s1", "ws");
        std::fs::write(tree.join("workspace/a.txt"), b"a").expect("write");
        let outcome = settle_workspace(&r.store, &r.wm, "s1", "ws", Disposition::Live);
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        assert!(head_paths(&r, "ws").contains(&"workspace/a.txt".to_string()));
        assert_eq!(r.wm.lock_holder("ws").expect("lock"), None);
    }

    #[test]
    fn a_stop_rolls_files_back_to_the_last_complete_turn_commit() {
        let r = rig(Drive9Backend::Directory);
        let tree = materialize(&r, "s1", "ws");
        std::fs::write(tree.join("workspace/note.txt"), b"kiwi-42").expect("write");
        let manifest = r.wm.snapshot_tree_manifest("s1", "ws").expect("snapshot");
        r.store
            .record_turn_commit_pending(RUN, "s1", 1, 3, &"aa".repeat(32), &"bb".repeat(32))
            .expect("pending");
        r.store
            .set_turn_commit_manifest(RUN, 1, &manifest)
            .expect("manifest");
        r.store
            .match_turn_commit_tail(RUN, &"bb".repeat(32), 4, &"cc".repeat(32))
            .expect("boundary");
        // A second round that never completed, and a cut-off write.
        r.store
            .record_turn_commit_pending(RUN, "s1", 2, 5, &"aa".repeat(32), &"dd".repeat(32))
            .expect("pending 2");
        std::fs::write(tree.join("workspace/partial.txt"), b"half").expect("write");
        std::fs::create_dir_all(tree.join(".vam/threads/t")).expect("dir");
        std::fs::write(tree.join(".vam/threads/t/timeline.jsonl"), b"{}\n").expect("write");

        let outcome = settle_workspace(&r.store, &r.wm, "s1", "ws", Disposition::Stopped);
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let paths = head_paths(&r, "ws");
        assert!(paths.contains(&"workspace/note.txt".to_string()));
        assert!(!paths.contains(&"workspace/partial.txt".to_string()));
        assert!(paths.contains(&".vam/threads/t/timeline.jsonl".to_string()));
        assert_eq!(r.wm.lock_holder("ws").expect("lock"), None);
        assert_eq!(
            r.store.turn_commit(RUN, 2).expect("read").map(|(s, _)| s),
            Some(crate::turn_commit::TurnCommitState::Failed)
        );
        assert_eq!(
            r.store.turn_commit(RUN, 1).expect("read").map(|(s, _)| s),
            Some(crate::turn_commit::TurnCommitState::Complete)
        );
    }

    #[test]
    fn a_stop_with_no_complete_commit_keeps_the_head_files_and_the_conversation() {
        let r = rig(Drive9Backend::Directory);
        let tree = materialize(&r, "s0", "ws");
        std::fs::write(tree.join("workspace/before.txt"), b"1").expect("write");
        settle_workspace(&r.store, &r.wm, "s0", "ws", Disposition::Live);
        let tree = materialize(&r, "s1", "ws");
        std::fs::write(tree.join("workspace/after.txt"), b"2").expect("write");
        std::fs::create_dir_all(tree.join(".vam")).expect("dir");
        std::fs::write(tree.join(".vam/log"), b"x").expect("write");
        settle_workspace(&r.store, &r.wm, "s1", "ws", Disposition::Stopped);
        let paths = head_paths(&r, "ws");
        assert!(paths.contains(&"workspace/before.txt".to_string()));
        assert!(!paths.contains(&"workspace/after.txt".to_string()));
        assert!(paths.contains(&".vam/log".to_string()));
    }

    #[test]
    fn the_image_backend_rolls_back_on_a_stop_like_the_directory_backend() {
        // No complete turn commit: the stop keeps the HEAD the run started from
        // (here none, so no files) and the host `.vam/`, not the live image.
        let r = rig(Drive9Backend::Ext4Image);
        let tree = materialize(&r, "s1", "ws");
        std::fs::create_dir_all(tree.join(".vam")).expect("dir");
        std::fs::write(tree.join(".vam/log"), b"x").expect("write");
        let outcome = settle_workspace(&r.store, &r.wm, "s1", "ws", Disposition::Stopped);
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let paths = head_paths(&r, "ws");
        // The mock image holds one file; it is not in HEAD after a stop.
        assert!(!paths.contains(&"extracted.txt".to_string()), "{paths:?}");
        assert!(paths.contains(&".vam/log".to_string()));
    }

    #[test]
    fn a_failed_commit_keeps_the_tree_records_it_and_raises_the_event_without_a_path() {
        let r = rig(Drive9Backend::Directory);
        let tree = materialize(&r, "s1", "ws");
        std::fs::write(tree.join("workspace/work.txt"), b"precious").expect("write");
        // HEAD cannot be read: the commit fails.
        std::fs::create_dir_all(r.wm.layout().head_path("ws")).expect("break head");

        let outcome = settle_workspace(&r.store, &r.wm, "s1", "ws", Disposition::Live);
        let SettleOutcome::Kept { kept_id, error } = outcome else {
            panic!("expected the tree to be kept, got {outcome:?}");
        };
        assert_eq!(kept_id, "s1");
        assert!(!error.contains(r.wm.layout().sessions_dir().to_str().expect("utf8")));
        // Nothing was deleted: the work is under kept/, outside sessions/.
        assert!(!r.wm.layout().session_dir("s1").exists());
        assert_eq!(
            std::fs::read(
                r.wm.layout()
                    .kept_session_dir("s1")
                    .join("materialized/workspace/work.txt")
            )
            .expect("kept file"),
            b"precious"
        );
        assert_eq!(r.wm.lock_holder("ws").expect("lock"), None);
        let row = r.store.kept_for_session("s1").expect("read").expect("row");
        assert_eq!(
            (row.kept_id.as_str(), row.workspace_id.as_str()),
            ("s1", "ws")
        );
        let events = r.store.read_outbox_for_run(RUN, 0).expect("events");
        let raised: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == TYPE_WORKSPACE_COMMIT_FAILED)
            .collect();
        assert_eq!(raised.len(), 1);
        let payload: serde_json::Value = serde_json::from_str(&raised[0].payload).expect("json");
        assert_eq!(payload["kept_id"], "s1");
        assert_eq!(payload["reason"], "storage_commit_failed");
        assert_eq!(payload["workspace_id"], "ws");
        assert!(!raised[0]
            .payload
            .contains(r.wm.layout().sessions_dir().to_str().expect("utf8")));
        assert!(r.wm.layout().kept_session_dir("s1").exists());
    }

    #[test]
    fn nothing_materialized_settles_as_no_tree() {
        let r = rig(Drive9Backend::Directory);
        let outcome = settle_workspace(&r.store, &r.wm, "ghost", "ws", Disposition::Live);
        assert_eq!(outcome, SettleOutcome::NoTree);
    }

    #[test]
    fn a_finalizing_session_cannot_be_stopped_and_keeps_its_plan_for_the_settle() {
        let ends = SessionEnds::default();
        ends.track("s1");
        ends.begin_finalize("s1");
        assert!(ends.is_finalizing("s1"));
        assert!(ends.settle_pending("s1"));
        assert!(
            !ends.begin_stop("s1"),
            "the run has ended; nothing to interrupt"
        );
        assert!(!ends.stop_requested("s1"));
        assert!(ends.take_plan("s1").is_none());
        ends.set_plan(
            "s1",
            EndPlan {
                prepared: PreparedEnd {
                    base_manifest: None,
                    files_hash: "f".repeat(64),
                    dropped: Default::default(),
                    rolled_back: None,
                    refresh_template: true,
                    data_kept: vec![],
                    data_fell_back: vec![],
                    scan_ms: 0,
                },
                disposition: Disposition::Live,
                reclaim: true,
                data_not_saved: false,
            },
        );
        assert_eq!(
            ends.take_plan("s1").unwrap().prepared.files_hash,
            "f".repeat(64)
        );
        assert!(ends.take_plan("s1").is_none(), "a plan is used once");
    }

    #[test]
    fn a_planned_live_end_writes_head_records_both_sides_and_reclaims_the_tree() {
        let r = rig(Drive9Backend::Directory);
        let tree = materialize(&r, "s1", "ws");
        r.store
            .record_run_head_before(
                RUN,
                "s1",
                "",
                &vam_storage::MerkleManifest::empty_files_hash(),
            )
            .unwrap();
        std::fs::write(tree.join("workspace/a.txt"), b"a").unwrap();
        let prepared =
            r.wm.prepare_end("s1", "ws", vam_storage::EndBase::Live)
                .unwrap();
        // The conversation is written after the files are fixed.
        std::fs::create_dir_all(tree.join(".vam/threads/t")).unwrap();
        std::fs::write(
            tree.join(".vam/threads/t/timeline.jsonl"),
            prepared.files_hash.as_bytes(),
        )
        .unwrap();
        let files_hash = prepared.files_hash.clone();
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            "s1",
            "ws",
            Disposition::Live,
            Some(EndPlan {
                prepared,
                disposition: Disposition::Live,
                reclaim: true,
                data_not_saved: false,
            }),
            false,
        );
        let SettleOutcome::Committed(head) = outcome else {
            panic!("{outcome:?}");
        };
        let heads = r.store.run_workspace_heads(RUN).unwrap().unwrap();
        assert_eq!(heads.head_after.as_deref(), Some(head.as_str()));
        assert_eq!(heads.files_hash_after.as_deref(), Some(files_hash.as_str()));
        assert_eq!(heads.head_before, "");
        assert!(head_paths(&r, "ws").contains(&".vam/threads/t/timeline.jsonl".to_string()));
        assert!(
            !r.wm.layout().session_dir("s1").exists(),
            "the tree is reclaimed"
        );
        assert_eq!(r.wm.lock_holder("ws").unwrap(), None);
    }

    #[test]
    fn a_planned_stop_keeps_only_the_rolled_back_files_and_a_sweep_never_reclaims() {
        let r = rig(Drive9Backend::Directory);
        let tree = materialize(&r, "s1", "ws");
        std::fs::write(tree.join("workspace/note.txt"), b"kiwi").unwrap();
        let turn = r.wm.snapshot_tree_manifest("s1", "ws").unwrap();
        std::fs::write(tree.join("workspace/partial.txt"), b"half").unwrap();
        let prepared =
            r.wm.prepare_end("s1", "ws", vam_storage::EndBase::TurnCommit(Some(turn)))
                .unwrap();
        assert_eq!(prepared.dropped.entries.len(), 1);
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            "s1",
            "ws",
            Disposition::Stopped,
            Some(EndPlan {
                prepared,
                disposition: Disposition::Stopped,
                reclaim: true,
                data_not_saved: false,
            }),
            false,
        );
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let paths = head_paths(&r, "ws");
        assert!(paths.contains(&"workspace/note.txt".to_string()));
        assert!(!paths.contains(&"workspace/partial.txt".to_string()));
        let kept = r.wm.layout().kept_session_dir("s1").join("rolled-back");
        assert_eq!(
            std::fs::read(kept.join("workspace/partial.txt")).unwrap(),
            b"half"
        );
        assert!(!kept.join("workspace/note.txt").exists());
        assert!(!r.wm.layout().session_dir("s1").exists());

        // An end nobody planned (a sweep parking a session) leaves the tree.
        let tree = materialize(&r, "s2", "ws2");
        std::fs::write(tree.join("workspace/b.txt"), b"b").unwrap();
        let outcome = settle_workspace(&r.store, &r.wm, "s2", "ws2", Disposition::Live);
        assert!(matches!(outcome, SettleOutcome::Committed(_)));
        assert!(r.wm.layout().session_dir("s2").exists());
    }

    #[test]
    fn a_tree_that_cannot_be_committed_is_kept_whole_and_never_reclaimed() {
        let r = rig(Drive9Backend::Directory);
        let tree = materialize(&r, "s1", "ws");
        std::fs::write(tree.join("workspace/work.txt"), b"precious").unwrap();
        let prepared =
            r.wm.prepare_end("s1", "ws", vam_storage::EndBase::Live)
                .unwrap();
        std::fs::create_dir_all(r.wm.layout().head_path("ws")).unwrap();
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            "s1",
            "ws",
            Disposition::Live,
            Some(EndPlan {
                prepared,
                disposition: Disposition::Live,
                reclaim: true,
                data_not_saved: false,
            }),
            false,
        );
        assert!(matches!(outcome, SettleOutcome::Kept { .. }), "{outcome:?}");
        assert!(r
            .wm
            .layout()
            .kept_session_dir("s1")
            .join("materialized/workspace/work.txt")
            .exists());
    }

    #[test]
    fn a_runs_terminal_state_is_staged_and_published_once_with_an_optional_replacement() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store
            .persist_run_spec(RUN, "{}", Some("s1"), "urn:vam:agent:t", None, "u")
            .unwrap();
        store.update_run_state(RUN, "RUNNING").unwrap();
        store.defer_run_result(RUN);
        store
            .complete_run_with_result(RUN, "SUCCEEDED", r#"{"answer":"ok"}"#)
            .unwrap();
        assert_eq!(
            store.get_run_state(RUN).unwrap(),
            "RUNNING",
            "not reported yet"
        );
        assert_eq!(
            store.staged_run_result(RUN),
            Some(("SUCCEEDED".into(), r#"{"answer":"ok"}"#.into()))
        );
        // The workspace could not be committed: the run does not report success.
        let published = store
            .publish_run_result(
                RUN,
                Some(("FAILED", r#"{"reason":"storage_commit_failed"}"#)),
            )
            .unwrap();
        assert_eq!(published.as_deref(), Some("FAILED"));
        assert_eq!(store.get_run_state(RUN).unwrap(), "FAILED");
        let events = store.read_outbox_for_run(RUN, 0).unwrap();
        assert!(
            !events
                .iter()
                .any(|e| e.event_type == "vam.v1.run.state" && e.payload == "SUCCEEDED"),
            "SUCCEEDED was never announced"
        );
        // Deferral ended: results are written directly again; nothing to publish twice.
        assert_eq!(store.publish_run_result(RUN, None).unwrap(), None);
        store.complete_run_with_result(RUN, "FAILED", "{}").unwrap();
    }

    #[test]
    fn dropping_the_tracking_publishes_a_staged_result() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        store
            .persist_run_spec(RUN, "{}", Some("s1"), "urn:vam:agent:t", None, "u")
            .unwrap();
        store.update_run_state(RUN, "RUNNING").unwrap();
        {
            let _tracking = RunTracking::new(store.clone(), "s1", RUN);
            store
                .complete_run_with_result(RUN, "SUCCEEDED", "{}")
                .unwrap();
            assert_eq!(store.get_run_state(RUN).unwrap(), "RUNNING");
        }
        assert_eq!(store.get_run_state(RUN).unwrap(), "SUCCEEDED");
        assert!(!store.session_ends.is_finalizing("s1"));
    }

    #[test]
    fn run_workspace_heads_keep_the_first_start_and_fill_in_the_end() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        assert!(store.run_workspace_heads(RUN).unwrap().is_none());
        store.record_run_head_before(RUN, "s1", "h0", "f0").unwrap();
        store
            .record_run_head_before(RUN, "s2", "other", "other")
            .unwrap();
        let heads = store.run_workspace_heads(RUN).unwrap().unwrap();
        assert_eq!(
            (heads.head_before.as_str(), heads.files_hash_before.as_str()),
            ("h0", "f0")
        );
        assert_eq!(heads.head_after, None);
        store.record_run_head_after(RUN, "h1", "f1").unwrap();
        let heads = store.run_workspace_heads(RUN).unwrap().unwrap();
        assert_eq!(heads.head_after.as_deref(), Some("h1"));
        assert_eq!(heads.files_hash_after.as_deref(), Some("f1"));
    }

    /// A session that died holding a tree, whose task had begun (its `task_start` is in the
    /// conversation): one finished round committed, one cut off.
    async fn dead_tree_of_a_begun_task(
        r: Rig,
    ) -> (
        tempfile::TempDir,
        Arc<SqliteWorkflowStore>,
        Arc<WorkspaceManager>,
        Vec<crate::reconcile::DeadTree>,
    ) {
        r.store
            .create_session("s1", None, "vm-s1", "ws", "default")
            .unwrap();
        let store = Arc::new(r.store);
        let wm = Arc::new(r.wm);
        let tree = wm
            .materialize(
                "s1",
                "ws",
                &vam_storage::StorageProfile::new("t".into(), 8 * 1024 * 1024),
                None,
                None,
                None,
            )
            .unwrap();
        std::fs::write(tree.join("workspace/note.txt"), b"kiwi").unwrap();
        let turn = wm.snapshot_tree_manifest("s1", "ws").unwrap();
        store
            .record_turn_commit_pending(RUN, "s1", 1, 3, &"aa".repeat(32), &"bb".repeat(32))
            .unwrap();
        store.set_turn_commit_manifest(RUN, 1, &turn).unwrap();
        store
            .match_turn_commit_tail(RUN, &"bb".repeat(32), 4, &"cc".repeat(32))
            .unwrap();
        std::fs::write(tree.join("workspace/partial.txt"), b"half").unwrap();
        store.update_run_state(RUN, "RUNNING").unwrap();
        // The task began: its conversation holds `task_start`.
        let recorder = crate::thread_recorder::ThreadRecorder::new(
            "s1".to_string(),
            store.clone(),
            wm.layout().clone(),
        );
        recorder
            .record_task_start("go", "mock", "d", false, None)
            .await;
        assert!(recorder.run_has_task_start().await);
        let trees = vec![crate::reconcile::DeadTree {
            session_id: "s1".into(),
            workspace_id: "ws".into(),
            vmm_pid: None,
            vmm_start_time: None,
        }];
        (r._dir, store, wm, trees)
    }

    #[tokio::test]
    async fn a_restart_leaves_a_running_task_waiting_to_resume_with_its_work_rolled_back() {
        let (_dir, store, wm, trees) =
            dead_tree_of_a_begun_task(rig(Drive9Backend::Directory)).await;
        assert_eq!(settle_dead_trees(&store, &wm, &trees).await, 1);

        // Not failed: the run keeps running and waits for the resume pass.
        assert_eq!(store.get_run_state(RUN).unwrap(), "RUNNING");
        assert!(store.get_run_result_json(RUN).unwrap().is_none());
        let row = store.resume_row(RUN).unwrap().expect("a resume row");
        assert_eq!(
            (row.state, row.reason.as_str(), row.workspace_id.as_str()),
            (
                crate::resume_store::ResumeState::Pending,
                "vamd_restarted",
                "ws"
            )
        );
        assert_eq!(row.prior_session_id, "s1");
        assert_eq!(
            store.resume_holding_workspace("ws").unwrap().as_deref(),
            Some(RUN)
        );
        // The files are the last finished step; the lock is free for the new session.
        let head = wm.head("ws").unwrap().unwrap();
        let layout = wm.layout().clone();
        let manifest =
            vam_storage::ManifestManager::new(layout.clone(), vam_storage::ChunkStore::new(layout))
                .get_manifest("ws", &head)
                .unwrap();
        let paths: Vec<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"workspace/note.txt"));
        assert!(!paths.contains(&"workspace/partial.txt"), "{paths:?}");
        assert_eq!(wm.lock_holder("ws").unwrap(), None);
    }

    #[tokio::test]
    async fn a_restart_after_the_users_stop_ends_the_run_stopped_and_never_resumes_it() {
        let (_dir, store, wm, trees) =
            dead_tree_of_a_begun_task(rig(Drive9Backend::Directory)).await;
        // The stop was recorded, then vamd died before the run's end was written. The memory of
        // the stop is gone with the process; the database keeps it.
        store.persist_run_stop(RUN).unwrap();
        assert!(!store.session_ends.run_stop_recorded(RUN));
        assert_eq!(settle_dead_trees(&store, &wm, &trees).await, 1);

        assert_eq!(store.get_run_state(RUN).unwrap(), "FAILED");
        let result = store.get_run_result_json(RUN).unwrap().unwrap();
        assert!(result.contains("stopped"), "{result}");
        assert!(store.resume_row(RUN).unwrap().is_none());
        assert!(store.resume_holding_workspace("ws").unwrap().is_none());
    }

    #[tokio::test]
    async fn a_restart_leaves_a_parked_run_parked_and_resumes_nothing() {
        let (_dir, store, wm, trees) =
            dead_tree_of_a_begun_task(rig(Drive9Backend::Directory)).await;
        store.update_run_state(RUN, "PAUSED").unwrap();
        assert_eq!(settle_dead_trees(&store, &wm, &trees).await, 1);
        assert_eq!(store.get_run_state(RUN).unwrap(), "PAUSED");
        assert!(store.resume_row(RUN).unwrap().is_none());
    }

    #[tokio::test]
    async fn dead_trees_are_settled_a_running_run_ends_vamd_restarted_and_work_is_rolled_back() {
        let r = rig(Drive9Backend::Directory);
        let store = Arc::new(r.store);
        let wm = Arc::new(r.wm);
        // The session was working: one finished (committed) round, one cut off.
        let tree = wm
            .materialize(
                "s1",
                "ws",
                &vam_storage::StorageProfile::new("t".into(), 8 * 1024 * 1024),
                None,
                None,
                None,
            )
            .unwrap();
        std::fs::write(tree.join("workspace/note.txt"), b"kiwi").unwrap();
        let turn = wm.snapshot_tree_manifest("s1", "ws").unwrap();
        store
            .record_turn_commit_pending(RUN, "s1", 1, 3, &"aa".repeat(32), &"bb".repeat(32))
            .unwrap();
        store.set_turn_commit_manifest(RUN, 1, &turn).unwrap();
        store
            .match_turn_commit_tail(RUN, &"bb".repeat(32), 4, &"cc".repeat(32))
            .unwrap();
        std::fs::write(tree.join("workspace/partial.txt"), b"half").unwrap();
        store.update_run_state(RUN, "RUNNING").unwrap();

        let trees = vec![crate::reconcile::DeadTree {
            session_id: "s1".into(),
            workspace_id: "ws".into(),
            vmm_pid: None,
            vmm_start_time: None,
        }];
        assert_eq!(settle_dead_trees(&store, &wm, &trees).await, 1);

        assert_eq!(store.get_run_state(RUN).unwrap(), "FAILED");
        let result = store.get_run_result_json(RUN).unwrap().unwrap();
        assert!(result.contains("vamd_restarted"), "{result}");
        let head = wm.head("ws").unwrap().unwrap();
        let layout = wm.layout().clone();
        let manifest =
            vam_storage::ManifestManager::new(layout.clone(), vam_storage::ChunkStore::new(layout))
                .get_manifest("ws", &head)
                .unwrap();
        let paths: Vec<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"workspace/note.txt"));
        assert!(!paths.contains(&"workspace/partial.txt"), "{paths:?}");
        assert_eq!(wm.lock_holder("ws").unwrap(), None);
        assert!(!wm.layout().session_dir("s1").exists());
        assert!(wm
            .layout()
            .kept_session_dir("s1")
            .join("rolled-back/workspace/partial.txt")
            .exists());
        // A second pass finds nothing to do.
        assert_eq!(settle_dead_trees(&store, &wm, &[]).await, 0);
    }

    #[tokio::test]
    async fn a_dead_tree_whose_run_had_ended_is_committed_as_it_is() {
        let r = rig(Drive9Backend::Directory);
        let store = Arc::new(r.store);
        let wm = Arc::new(r.wm);
        let tree = wm
            .materialize(
                "s1",
                "ws",
                &vam_storage::StorageProfile::new("t".into(), 8 * 1024 * 1024),
                None,
                None,
                None,
            )
            .unwrap();
        std::fs::write(tree.join("workspace/done.txt"), b"d").unwrap();
        store.update_run_state(RUN, "SUCCEEDED").unwrap();
        let trees = vec![crate::reconcile::DeadTree {
            session_id: "s1".into(),
            workspace_id: "ws".into(),
            vmm_pid: None,
            vmm_start_time: None,
        }];
        assert_eq!(settle_dead_trees(&store, &wm, &trees).await, 1);
        assert_eq!(
            store.get_run_state(RUN).unwrap(),
            "SUCCEEDED",
            "its state is not rewritten"
        );
        let head = wm.head("ws").unwrap().unwrap();
        let layout = wm.layout().clone();
        let files: Vec<String> =
            vam_storage::ManifestManager::new(layout.clone(), vam_storage::ChunkStore::new(layout))
                .get_manifest("ws", &head)
                .unwrap()
                .files
                .into_iter()
                .map(|f| f.path)
                .collect();
        assert!(files.contains(&"workspace/done.txt".to_string()));
    }

    #[test]
    fn a_recorded_user_stop_wins_over_what_the_guest_reports_after_it() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        store
            .persist_run_spec(RUN, "{}", Some("s1"), "urn:vam:agent:t", None, "u")
            .unwrap();
        store.update_run_state(RUN, "RUNNING").unwrap();
        {
            let _tracking = RunTracking::new(store.clone(), "s1", RUN);
            assert!(store.session_ends.record_run_stop(RUN));
            assert!(!store.session_ends.record_run_stop(RUN), "recorded once");
            // The guest's loop detector, then its iteration cap, report after the stop.
            store
                .complete_run_with_result(RUN, "FAILED", r#"{"error":"loop_detected: run x5"}"#)
                .unwrap();
            store
                .complete_run_with_result(RUN, "FAILED", r#"{"error":"iteration cap"}"#)
                .unwrap();
            assert_eq!(
                store.staged_run_result(RUN),
                Some(("FAILED".into(), stopped_result_json()))
            );
        }
        assert_eq!(store.get_run_state(RUN).unwrap(), "FAILED");
        let result: serde_json::Value =
            serde_json::from_str(&store.get_run_result_json(RUN).unwrap().unwrap()).unwrap();
        assert_eq!(result["error"], "stopped by user");
        assert_eq!(result["reason"], "stopped");
        assert!(
            !store.session_ends.run_stop_recorded(RUN),
            "the record ends with the run's terminal state"
        );
    }

    #[test]
    fn a_run_that_had_already_succeeded_keeps_its_success_after_a_stop() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        store
            .persist_run_spec(RUN, "{}", Some("s1"), "urn:vam:agent:t", None, "u")
            .unwrap();
        store.update_run_state(RUN, "RUNNING").unwrap();
        store.session_ends.record_run_stop(RUN);
        store
            .complete_run_with_result(RUN, "SUCCEEDED", r#"{"answer":"ok"}"#)
            .unwrap();
        assert_eq!(store.get_run_state(RUN).unwrap(), "SUCCEEDED");
    }

    #[test]
    fn a_stop_recorded_before_a_resume_is_tracked_applies_to_its_session() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        store.session_ends.record_run_stop(RUN);
        let _tracking = RunTracking::new(store.clone(), "s9", RUN);
        assert!(store.session_ends.stop_requested("s9"));
        assert!(store.session_ends.settle_pending("s9"));
    }

    #[tokio::test]
    async fn a_second_stop_waits_for_the_first() {
        let ends = Arc::new(SessionEnds::default());
        let first = ends.run_stop_lock(RUN);
        let held = first.lock().await;
        let ends2 = ends.clone();
        let second = tokio::spawn(async move {
            let lock = ends2.run_stop_lock(RUN);
            let _g = lock.lock().await;
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!second.is_finished());
        drop(held);
        second.await.unwrap();
    }

    #[tokio::test]
    async fn a_parked_run_the_user_stopped_is_ended_on_the_host_with_no_vm() {
        let r = rig(Drive9Backend::Directory);
        let store = Arc::new(r.store);
        let wm = Arc::new(r.wm);
        store
            .create_session("s1", None, "vm-s1", "ws", "default")
            .unwrap();
        // One finished round (note.txt), then work the park committed but no turn commit holds.
        let tree = wm
            .materialize(
                "s1",
                "ws",
                &vam_storage::StorageProfile::new("t".into(), 8 * 1024 * 1024),
                None,
                None,
                None,
            )
            .unwrap();
        std::fs::write(tree.join("workspace/note.txt"), b"kiwi").unwrap();
        let turn = wm.snapshot_tree_manifest("s1", "ws").unwrap();
        store
            .record_turn_commit_pending(RUN, "s1", 1, 3, &"aa".repeat(32), &"bb".repeat(32))
            .unwrap();
        store.set_turn_commit_manifest(RUN, 1, &turn).unwrap();
        store
            .match_turn_commit_tail(RUN, &"bb".repeat(32), 4, &"cc".repeat(32))
            .unwrap();
        std::fs::write(tree.join("workspace/partial.txt"), b"half").unwrap();
        // The keep-warm window lapsed: the session was terminated and committed live.
        wm.commit_and_release("s1", "ws").unwrap();
        for state in [
            crate::session::ObservedState::Booting,
            crate::session::ObservedState::Running,
            crate::session::ObservedState::Terminated,
        ] {
            store.update_observed_state("s1", state).unwrap();
        }
        store.update_run_state(RUN, "PAUSED").unwrap();
        assert!(head_paths_of(&wm, "ws").contains(&"workspace/partial.txt".to_string()));

        let outcome = end_parked_on_host(
            &store,
            &wm,
            ParkedEnd {
                session_id: "s1".into(),
                run_id: RUN.into(),
                user_prompt: "go".into(),
                thread_ref: "main".into(),
                model: "mock".into(),
                failure: None,
            },
        )
        .await
        .unwrap();
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let paths = head_paths_of(&wm, "ws");
        assert!(
            paths.contains(&"workspace/note.txt".to_string()),
            "{paths:?}"
        );
        assert!(
            !paths.contains(&"workspace/partial.txt".to_string()),
            "files are at the last complete turn commit: {paths:?}"
        );
        assert_eq!(wm.lock_holder("ws").unwrap(), None);
        assert!(!wm.layout().session_dir("s1").exists(), "tree reclaimed");
        // The conversation ends `stopped`, written by the host.
        let layout = wm.layout().clone();
        let chunks = vam_storage::ChunkStore::new(layout.clone());
        let manifests = vam_storage::ManifestManager::new(layout, chunks.clone());
        use vam_storage::thread_log::{HeadThreadReader, ThreadLogReader};
        let records = HeadThreadReader::new(&manifests, &chunks, "ws")
            .read("main", 0, usize::MAX)
            .unwrap()
            .records;
        let end = records.iter().rev().find(|r| r.kind == "task_end").unwrap();
        assert_eq!(end.body.as_ref().unwrap()["outcome"], "stopped");
    }

    fn head_paths_of(wm: &WorkspaceManager, ws: &str) -> Vec<String> {
        let layout = wm.layout().clone();
        let chunks = vam_storage::ChunkStore::new(layout.clone());
        let manifests = vam_storage::ManifestManager::new(layout, chunks);
        let head = manifests.read_head(ws).unwrap().unwrap();
        manifests
            .get_manifest(ws, &head)
            .unwrap()
            .files
            .into_iter()
            .map(|f| f.path)
            .collect()
    }

    #[test]
    fn a_kept_row_round_trips_and_counts_attempts() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .record_workspace_kept("s1", "ws", "run", "s1", "disk full")
            .expect("record");
        let kept = store.kept_for_session("s1").expect("read").expect("row");
        assert_eq!(kept.kept_id, "s1");
        assert_eq!(kept.attempts, 1);
        store
            .record_workspace_kept("s1", "ws", "run", "s1-1", "still full")
            .expect("record again");
        let kept = store.kept_for_session("s1").expect("read").expect("row");
        assert_eq!(kept.kept_id, "s1-1");
        assert_eq!(kept.attempts, 2);
        assert!(store.kept_for_session("none").expect("read").is_none());
    }
}

/// The end of a session that has data folders (AD-5c.7, AD-5c.8): a `Stopped` end keeps each
/// data folder from its checkpoint when that is at least as new as the base, a clean end and an
/// unplanned live end do not.
#[cfg(test)]
mod app_data_end_tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use vam_storage::app_data_state::{write_app_data_state, AppDataCheckpoint, AppDataState};
    use vam_storage::{DataLimits, Drive9Backend};

    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-app-data-end";
    const DATA: &str = "workspace/app/data";
    const TAKEN_AT: u64 = 1_700_000_000_123;

    struct Rig {
        _dir: tempfile::TempDir,
        store: Arc<SqliteWorkflowStore>,
        wm: Arc<WorkspaceManager>,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().expect("dir");
        let wm = vam_storage::open_workspace_manager_with(dir.path(), Drive9Backend::Directory)
            .expect("wm");
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .persist_run_spec(
                RUN,
                r#"{"inputs":{"prompt":"go"}}"#,
                Some("s1"),
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .expect("run");
        Rig {
            _dir: dir,
            store: Arc::new(store),
            wm: Arc::new(wm),
        }
    }

    fn put(tree: &Path, rel: &str, body: &[u8]) {
        let path = tree.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, body).expect("write");
    }

    fn turn_commit(r: &Rig, round: u32) {
        let manifest = r.wm.snapshot_tree_manifest("s1", "ws").expect("snapshot");
        let tail = format!("{round:02x}").repeat(32);
        r.store
            .record_turn_commit_pending(RUN, "s1", round, 3, &"aa".repeat(32), &tail)
            .expect("pending");
        r.store
            .set_turn_commit_manifest(RUN, round, &manifest)
            .expect("manifest");
        r.store
            .match_turn_commit_tail(RUN, &tail, 4, &"cc".repeat(32))
            .expect("boundary");
    }

    /// Takes a data checkpoint of the session tree as it is now and moves the pointer to it,
    /// stamped with `turn_round`.
    fn checkpoint(r: &Rig, turn_round: u32) {
        let ck =
            r.wm.checkpoint_data(
                "s1",
                "ws",
                &[DATA.to_string()],
                &DataLimits {
                    max_bytes: 1 << 20,
                    max_entries: 100,
                },
            )
            .expect("checkpoint");
        r.wm.record_data_checkpoint(
            "ws",
            "s1",
            AppDataCheckpoint {
                manifest_hash: ck.manifest_hash,
                taken_at_ms: TAKEN_AT,
                turn_round,
            },
        )
        .expect("pointer");
    }

    fn start_state(r: &Rig) {
        write_app_data_state(
            r.wm.layout(),
            "s1",
            &AppDataState {
                dirs: vec![DATA.to_string()],
                checkpoint: None,
            },
        )
        .expect("app-data.json");
    }

    /// Turn commit 1 holds `data/a.txt` and `note.txt`; then the data changes (`a.txt` goes,
    /// `b.txt` comes) and is checkpointed with `turn_round`; then more work follows: a file
    /// outside the folder and one inside it.
    fn session(r: &Rig, turn_round: u32) -> PathBuf {
        let tree =
            r.wm.materialize(
                "s1",
                "ws",
                &vam_storage::StorageProfile::new("t".into(), 8 * 1024 * 1024),
                None,
                None,
                None,
            )
            .expect("materialize");
        put(&tree, "workspace/app/data/a.txt", b"a-at-the-turn");
        put(&tree, "workspace/note.txt", b"kiwi");
        turn_commit(r, 1);
        start_state(r);
        std::fs::remove_file(tree.join("workspace/app/data/a.txt")).expect("rm");
        put(&tree, "workspace/app/data/b.txt", b"b-checkpointed");
        checkpoint(r, turn_round);
        put(&tree, "workspace/partial.txt", b"half");
        put(&tree, "workspace/app/data/late.txt", b"late");
        tree
    }

    fn head_paths(r: &Rig) -> Vec<String> {
        let head = r.wm.head("ws").expect("head").expect("some head");
        let layout = r.wm.layout().clone();
        vam_storage::ManifestManager::new(layout.clone(), vam_storage::ChunkStore::new(layout))
            .get_manifest("ws", &head)
            .expect("manifest")
            .files
            .into_iter()
            .map(|f| f.path)
            .collect()
    }

    fn events(r: &Rig, event_type: &str) -> Vec<serde_json::Value> {
        r.store
            .read_outbox_for_run(RUN, 0)
            .expect("outbox")
            .iter()
            .filter(|e| e.event_type == event_type)
            .map(|e| serde_json::from_str(&e.payload).expect("json"))
            .collect()
    }

    fn has(paths: &[String], p: &str) -> bool {
        paths.iter().any(|x| x == p)
    }

    fn stop(r: &Rig) -> (PreparedSummary, SettleOutcome) {
        let (plan, summary) =
            plan_end(&r.store, &r.wm, "s1", "ws", Disposition::Stopped, true).expect("plan");
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            "s1",
            "ws",
            Disposition::Stopped,
            Some(plan),
            false,
        );
        (summary, outcome)
    }

    #[test]
    fn a_stop_keeps_the_checkpointed_folder_and_rolls_back_the_rest() {
        let r = rig();
        session(&r, 1);
        let (summary, outcome) = stop(&r);
        let SettleOutcome::Committed(head) = outcome else {
            panic!("{outcome:?}");
        };
        let paths = head_paths(&r);
        // The folder is the checkpoint's: b.txt came, a.txt went, late.txt never was.
        assert!(has(&paths, "workspace/app/data/b.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/a.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/late.txt"), "{paths:?}");
        // Outside it the stop rolled back to the turn commit.
        assert!(has(&paths, "workspace/note.txt"));
        assert!(!has(&paths, "workspace/partial.txt"), "{paths:?}");
        // The conversation's commit record matches the files HEAD holds.
        assert_eq!(
            r.wm.manifest_files_hash("ws", &head).expect("hash"),
            summary.files_hash
        );
        // The summary lists the kept folder and the rolled-back file, not the folder's files.
        assert_eq!(
            summary.kept_data,
            vec![KeptData {
                dir: DATA.into(),
                checkpoint_at_ms: TAKEN_AT
            }]
        );
        let dropped: Vec<&str> = summary
            .dropped
            .entries
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(dropped, vec!["workspace/partial.txt"]);
        let kept = events(&r, TYPE_WORKSPACE_APP_DATA_KEPT);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["dir"], DATA);
        assert_eq!(kept[0]["checkpointAt"], TAKEN_AT);
        assert!(events(&r, TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED).is_empty());
        assert_eq!(r.wm.lock_holder("ws").expect("lock"), None);
    }

    #[test]
    fn a_stop_nobody_planned_keeps_the_folder_the_same_way() {
        let r = rig();
        session(&r, 1);
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            "s1",
            "ws",
            Disposition::Stopped,
            None,
            true,
        );
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/b.txt"));
        assert!(!has(&paths, "workspace/partial.txt"));
    }

    #[test]
    fn a_newer_turn_commit_wins_over_the_checkpoint() {
        let r = rig();
        // The checkpoint was taken before turn commit 1 (round 0): the base is newer.
        session(&r, 0);
        let (summary, outcome) = stop(&r);
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/a.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/b.txt"), "{paths:?}");
        assert!(summary.kept_data.is_empty());
        assert!(events(&r, TYPE_WORKSPACE_APP_DATA_KEPT).is_empty());
        // The folder rolled back like any other file: its later writes are in the list.
        assert!(summary
            .dropped
            .entries
            .iter()
            .any(|e| e.path == "workspace/app/data/late.txt"));
    }

    #[test]
    fn no_checkpoint_leaves_the_base_copy_and_no_event() {
        let r = rig();
        let tree = session(&r, 1);
        // The pointer was never moved.
        start_state(&r);
        put(&tree, "workspace/app/data/b2.txt", b"x");
        let (summary, _) = stop(&r);
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/a.txt"));
        assert!(!has(&paths, "workspace/app/data/b.txt"));
        assert!(summary.kept_data.is_empty());
        assert!(events(&r, TYPE_WORKSPACE_APP_DATA_KEPT).is_empty());
        assert!(events(&r, TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED).is_empty());
    }

    /// The checkpoint's chunk is gone: the end uses the base's copy, writes the end-phase failure
    /// event, and finishes.
    #[test]
    fn an_unreadable_checkpoint_falls_back_to_the_base_and_the_end_finishes() {
        let r = rig();
        session(&r, 1);
        let state = vam_storage::app_data_state::read_app_data_state(r.wm.layout(), "s1")
            .expect("state")
            .checkpoint
            .expect("checkpoint");
        let layout = r.wm.layout().clone();
        let manifests =
            vam_storage::ManifestManager::new(layout.clone(), vam_storage::ChunkStore::new(layout));
        let manifest = manifests
            .get_manifest("ws", &state.manifest_hash)
            .expect("m");
        for file in &manifest.files {
            for chunk in &file.chunks {
                std::fs::remove_file(r.wm.layout().chunk_path(chunk)).expect("rm chunk");
            }
        }
        let (summary, outcome) = stop(&r);
        let SettleOutcome::Committed(head) = outcome else {
            panic!("{outcome:?}");
        };
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/a.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/b.txt"), "{paths:?}");
        assert!(summary.kept_data.is_empty());
        assert_eq!(
            r.wm.manifest_files_hash("ws", &head).expect("hash"),
            summary.files_hash
        );
        let failed = events(&r, TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert_eq!(failed[0]["phase"], "end");
        assert_eq!(failed[0]["reason"], "read_failed");
        assert_eq!(failed[0]["dirs"], serde_json::json!([DATA]));
        assert!(events(&r, TYPE_WORKSPACE_APP_DATA_KEPT).is_empty());
    }

    #[test]
    fn an_unreadable_app_data_json_uses_the_base_and_never_blocks_the_end() {
        let r = rig();
        session(&r, 1);
        std::fs::write(
            vam_storage::app_data_state::app_data_path(r.wm.layout(), "s1"),
            b"{not json",
        )
        .expect("corrupt");
        let (summary, outcome) = stop(&r);
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/a.txt"));
        assert!(summary.kept_data.is_empty());
        let failed = events(&r, TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0]["phase"], "end");
    }

    /// DF-R17 regression: a clean end commits the live tree, data folders included, whatever
    /// the pointer says.
    #[test]
    fn a_live_end_with_a_pointer_commits_the_live_data() {
        let r = rig();
        session(&r, 1);
        let outcome = settle_workspace(&r.store, &r.wm, "s1", "ws", Disposition::Live);
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/late.txt"), "{paths:?}");
        assert!(has(&paths, "workspace/app/data/b.txt"));
        assert!(!has(&paths, "workspace/app/data/a.txt"));
        assert!(has(&paths, "workspace/partial.txt"));
        assert!(events(&r, TYPE_WORKSPACE_APP_DATA_KEPT).is_empty());
    }

    /// An in-flight checkpoint read at the stop is abandoned before the pointer is read: it can
    /// never move the pointer afterwards.
    #[test]
    fn a_stop_abandons_a_checkpoint_read_still_in_flight() {
        let r = rig();
        session(&r, 1);
        r.store
            .app_data
            .mark_handler_ran("s1", crate::app_data::test_press("page"));
        let ticket = r.store.app_data.begin("s1").expect("a read begins");
        let (plan, summary) =
            plan_end(&r.store, &r.wm, "s1", "ws", Disposition::Stopped, true).expect("plan");
        assert!(
            !r.store.app_data.claim_write("s1", ticket),
            "the late read may not move the pointer"
        );
        assert_eq!(r.store.app_data.late_reads("s1"), 1);
        r.store
            .app_data
            .mark_handler_ran("s1", crate::app_data::test_press("page"));
        assert!(
            r.store.app_data.begin("s1").is_none(),
            "no new checkpoint after the stop read the pointer"
        );
        // The end used the pointer it found.
        assert_eq!(summary.kept_data.len(), 1);
        assert!(plan.prepared.data_kept == vec![DATA.to_string()]);
    }

    // ---- DF-R15/DF-R16 option B (approved 2026-12-09): a dead app session ------------------

    /// The rig's session `s1` as an app session: it has a row with `origin = 'app'` and the run
    /// is not bound to it.
    fn make_app_session(r: &Rig) {
        let connection = r.store.connection.lock().expect("lock");
        connection
            .execute(
                "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id,
                    workspace_id, storage_profile_id, created_at, updated_at, origin)
                 VALUES ('s1', 'RUNNING', 'RUNNING', 'vm-s1', 'ws', 'profile', 0, 0, 'app')",
                [],
            )
            .expect("session row");
        connection
            .execute(
                "UPDATE runs SET session_id = 'elsewhere' WHERE run_id = ?1",
                [RUN],
            )
            .expect("unbind the run");
    }

    #[test]
    fn a_dead_app_session_commits_the_live_tree_with_each_data_folder_from_its_checkpoint() {
        let r = rig();
        session(&r, 1);
        make_app_session(&r);
        crate::manager::settle_and_report(&r.store, &r.wm, "s1", "ws", true);
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/b.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/late.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/a.txt"), "{paths:?}");
        // Outside the folder the live tree is committed, as for a dead tree at restart.
        assert!(has(&paths, "workspace/partial.txt"), "{paths:?}");
        assert!(has(&paths, "workspace/note.txt"), "{paths:?}");
        assert_eq!(r.wm.lock_holder("ws").expect("lock"), None);
    }

    #[test]
    fn an_app_session_that_ends_with_its_guest_alive_commits_the_live_data_as_ever() {
        let r = rig();
        session(&r, 1);
        make_app_session(&r);
        crate::manager::settle_and_report(&r.store, &r.wm, "s1", "ws", false);
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/late.txt"), "{paths:?}");
        assert!(has(&paths, "workspace/app/data/b.txt"), "{paths:?}");
    }

    #[test]
    fn the_files_of_an_app_session_go_when_it_ends() {
        for guest_gone in [false, true] {
            let r = rig();
            session(&r, 1);
            make_app_session(&r);
            crate::manager::settle_and_report(&r.store, &r.wm, "s1", "ws", guest_gone);
            assert!(!r.wm.layout().session_dir("s1").exists());
        }
    }

    #[test]
    fn a_dead_app_session_with_no_checkpoint_commits_the_live_tree_unchanged() {
        let r = rig();
        let tree = session(&r, 1);
        start_state(&r);
        put(&tree, "workspace/app/data/live.txt", b"live");
        make_app_session(&r);
        assert!(plan_dead_app_session(&r.store, &r.wm, "s1", "ws").is_none());
        crate::manager::settle_and_report(&r.store, &r.wm, "s1", "ws", true);
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/late.txt"), "{paths:?}");
        assert!(has(&paths, "workspace/app/data/live.txt"), "{paths:?}");
    }

    #[test]
    fn a_dead_run_session_or_a_session_that_is_not_an_app_is_not_planned_here() {
        // A session a run owns: the run's own end plans it.
        let r = rig();
        session(&r, 1);
        assert!(plan_dead_app_session(&r.store, &r.wm, "s1", "ws").is_none());
        // No run, but not an app session either.
        let r = rig();
        session(&r, 1);
        {
            let connection = r.store.connection.lock().expect("lock");
            connection
                .execute(
                    "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id,
                        workspace_id, storage_profile_id, created_at, updated_at)
                     VALUES ('s1', 'RUNNING', 'RUNNING', 'vm-s1', 'ws', 'profile', 0, 0)",
                    [],
                )
                .expect("session row");
            connection
                .execute(
                    "UPDATE runs SET session_id = 'elsewhere' WHERE run_id = ?1",
                    [RUN],
                )
                .expect("unbind");
        }
        assert!(plan_dead_app_session(&r.store, &r.wm, "s1", "ws").is_none());
    }

    #[test]
    fn a_dead_app_session_seals_the_gate_so_a_late_checkpoint_cannot_move_the_pointer() {
        let r = rig();
        session(&r, 1);
        make_app_session(&r);
        let before = vam_storage::app_data_state::read_app_data_state(r.wm.layout(), "s1")
            .expect("state")
            .checkpoint
            .expect("checkpoint");
        r.store
            .app_data
            .mark_handler_ran("s1", crate::app_data::test_press("page"));
        let ticket = r.store.app_data.begin("s1").expect("ticket");
        assert!(plan_dead_app_session(&r.store, &r.wm, "s1", "ws").is_some());
        assert!(
            !r.store.app_data.claim_write("s1", ticket),
            "the read in flight lost the right to move the pointer"
        );
        let after = vam_storage::app_data_state::read_app_data_state(r.wm.layout(), "s1")
            .expect("state")
            .checkpoint
            .expect("checkpoint");
        assert_eq!(before.manifest_hash, after.manifest_hash);
    }

    fn dead(r: &Rig) -> Vec<crate::reconcile::DeadTree> {
        let _ = r;
        vec![crate::reconcile::DeadTree {
            session_id: "s1".into(),
            workspace_id: "ws".into(),
            vmm_pid: None,
            vmm_start_time: None,
        }]
    }

    /// DF-R16: no running run, a checkpoint: committed live, the data folder replaced.
    #[tokio::test]
    async fn a_restart_commits_a_dead_tree_live_with_each_data_folder_from_its_checkpoint() {
        let r = rig();
        session(&r, 1);
        r.store.update_run_state(RUN, "SUCCEEDED").expect("state");
        assert_eq!(settle_dead_trees(&r.store, &r.wm, &dead(&r)).await, 1);
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/b.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/late.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/a.txt"));
        // Outside the folder the live tree is committed as today.
        assert!(has(&paths, "workspace/partial.txt"), "{paths:?}");
        assert!(has(&paths, "workspace/note.txt"));
        assert_eq!(r.wm.lock_holder("ws").expect("lock"), None);
        assert_eq!(
            r.store.get_run_state(RUN).expect("state"),
            "SUCCEEDED",
            "the run is not rewritten"
        );
        assert!(events(&r, TYPE_WORKSPACE_APP_DATA_KEPT).is_empty());
    }

    /// No `app-data.json`, or a null checkpoint: unchanged.
    #[tokio::test]
    async fn a_restart_with_no_checkpoint_commits_the_dead_tree_unchanged() {
        for write_state in [false, true] {
            let r = rig();
            let tree = session(&r, 1);
            let path = vam_storage::app_data_state::app_data_path(r.wm.layout(), "s1");
            if write_state {
                start_state(&r);
            } else {
                std::fs::remove_file(path).expect("rm");
            }
            put(&tree, "workspace/app/data/live.txt", b"live");
            r.store.update_run_state(RUN, "SUCCEEDED").expect("state");
            assert_eq!(settle_dead_trees(&r.store, &r.wm, &dead(&r)).await, 1);
            let paths = head_paths(&r);
            assert!(has(&paths, "workspace/app/data/late.txt"), "{paths:?}");
            assert!(has(&paths, "workspace/app/data/live.txt"));
            assert!(has(&paths, "workspace/partial.txt"));
        }
    }

    /// An unreadable checkpoint on a dead tree keeps the live copy of the folder and finishes.
    #[tokio::test]
    async fn a_restart_with_an_unreadable_checkpoint_commits_the_live_folder_and_raises_the_event()
    {
        let r = rig();
        session(&r, 1);
        let state =
            vam_storage::app_data_state::read_app_data_state(r.wm.layout(), "s1").expect("state");
        std::fs::remove_file(
            r.wm.layout()
                .manifest_path("ws", &state.checkpoint.expect("ck").manifest_hash),
        )
        .expect("rm manifest");
        r.store.update_run_state(RUN, "SUCCEEDED").expect("state");
        assert_eq!(settle_dead_trees(&r.store, &r.wm, &dead(&r)).await, 1);
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/late.txt"), "{paths:?}");
        let failed = events(&r, TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert_eq!(failed[0]["phase"], "end");
        assert_eq!(r.wm.lock_holder("ws").expect("lock"), None);
    }

    /// DF-R15 for a restart with a running run: the stop path.
    #[tokio::test]
    async fn a_restart_with_a_running_run_ends_stopped_keeping_the_checkpointed_folder() {
        let r = rig();
        session(&r, 1);
        r.store.update_run_state(RUN, "RUNNING").expect("state");
        assert_eq!(settle_dead_trees(&r.store, &r.wm, &dead(&r)).await, 1);
        let paths = head_paths(&r);
        assert!(has(&paths, "workspace/app/data/b.txt"), "{paths:?}");
        assert!(!has(&paths, "workspace/app/data/late.txt"));
        assert!(!has(&paths, "workspace/partial.txt"), "{paths:?}");
        assert!(has(&paths, "workspace/note.txt"));
        let kept = events(&r, TYPE_WORKSPACE_APP_DATA_KEPT);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["checkpointAt"], TAKEN_AT);
    }
}

/// A stop on the image backend, against real ext4 images: the guest is simulated
/// by writing into the session image with `debugfs -w`.
#[cfg(test)]
mod ext4_stop_tests {
    use super::*;
    use crate::turn_commit::{image_token, ImageTurnCommitter, TurnCommitRequest, TurnCommitter};
    use vam_storage::{
        CacheManager, ChunkStore, Drive9Config, E2fsImageIo, ManifestManager, StorageProfile,
    };

    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-ext4-stop";
    const SESSION: &str = "s1";

    fn have_tools() -> bool {
        ["mke2fs", "debugfs"].iter().all(|t| {
            std::process::Command::new(t)
                .arg("-V")
                .output()
                .map(|o| o.status.success() || !o.stderr.is_empty())
                .unwrap_or(false)
        })
    }

    macro_rules! need_tools {
        () => {
            if !have_tools() {
                eprintln!("skipping: mke2fs or debugfs is not installed");
                return;
            }
        };
    }

    struct Real {
        dir: tempfile::TempDir,
        store: Arc<SqliteWorkflowStore>,
        wm: Arc<WorkspaceManager>,
    }

    fn real() -> Real {
        let dir = tempfile::tempdir().expect("dir");
        let layout = Drive9Config::new(dir.path()).layout();
        let chunks = ChunkStore::new(layout.clone());
        let manifests = ManifestManager::new(layout.clone(), chunks.clone());
        let cache = CacheManager::new(layout.clone(), chunks.clone()).expect("cache");
        let wm = Arc::new(WorkspaceManager::new(
            layout,
            chunks,
            manifests,
            cache,
            Box::new(E2fsImageIo::new()),
        ));
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .persist_run_spec(
                RUN,
                r#"{"inputs":{"prompt":"go"}}"#,
                Some(SESSION),
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .expect("run");
        Real {
            dir,
            store: Arc::new(store),
            wm,
        }
    }

    fn start_session(r: &Real) -> std::path::PathBuf {
        let tree =
            r.wm.materialize(
                SESSION,
                "ws",
                &StorageProfile::new("t".into(), 8 * 1024 * 1024),
                None,
                None,
                None,
            )
            .expect("materialize");
        // The host's conversation.
        std::fs::create_dir_all(tree.join(".vam/threads/t")).expect("dir");
        std::fs::write(tree.join(".vam/threads/t/log"), b"conversation").expect("log");
        tree
    }

    fn guest_write(r: &Real, guest_path: &str, body: &[u8]) {
        let image = r.wm.layout().session_image_path(SESSION);
        let host = r.dir.path().join("guest-src");
        std::fs::write(&host, body).expect("src");
        if let Some((dir, _)) = guest_path.rsplit_once('/') {
            let mut cur = String::new();
            for part in dir.split('/') {
                cur = format!("{cur}/{part}");
                let _ = std::process::Command::new("debugfs")
                    .args(["-w", "-R", &format!("mkdir {cur}")])
                    .arg(&image)
                    .output();
            }
        }
        let _ = std::process::Command::new("debugfs")
            .args(["-w", "-R", &format!("rm {guest_path}")])
            .arg(&image)
            .output();
        let out = std::process::Command::new("debugfs")
            .args([
                "-w",
                "-R",
                &format!("write {} {guest_path}", host.display()),
            ])
            .arg(&image)
            .output()
            .expect("debugfs");
        assert!(out.status.success(), "{:?}", out.stderr);
    }

    /// The commit a round takes: the host copy, then the two halves recorded.
    fn take_turn(r: &Real, round: u32) {
        let committer = ImageTurnCommitter::new(r.wm.clone(), r.store.clone());
        let handle = committer
            .snapshot(&TurnCommitRequest {
                workspace_id: "ws".into(),
                session_id: SESSION.into(),
                run_id: RUN.into(),
                round,
                messages_digest: "ab".repeat(32),
                wrote_files: true,
            })
            .expect("snapshot");
        assert_eq!(handle.0, image_token(round));
        let tail = format!("{round:02x}").repeat(32);
        r.store
            .record_turn_commit_pending(RUN, SESSION, round, round as u64, &"cd".repeat(32), &tail)
            .expect("pending");
        r.store
            .set_turn_commit_manifest(RUN, round, &handle.0)
            .expect("token");
        r.store
            .match_turn_commit_tail(RUN, &tail, round as u64 + 1, &"bb".repeat(32))
            .expect("boundary");
    }

    fn head_files(r: &Real) -> std::collections::BTreeMap<String, Vec<u8>> {
        let layout = r.wm.layout().clone();
        let chunks = ChunkStore::new(layout.clone());
        let manifests = ManifestManager::new(layout, chunks.clone());
        let head = manifests.read_head("ws").expect("head").expect("some head");
        manifests
            .get_manifest("ws", &head)
            .expect("manifest")
            .files
            .iter()
            .map(|f| {
                let mut bytes = Vec::new();
                for c in &f.chunks {
                    bytes.extend(chunks.get_chunk(c).expect("chunk"));
                }
                (f.path.clone(), bytes)
            })
            .collect()
    }

    fn session_with_one_finished_round_and_a_cut_off_write(r: &Real) {
        start_session(r);
        guest_write(r, "workspace/note.txt", b"kiwi-42");
        take_turn(r, 1);
        guest_write(r, "workspace/partial.txt", b"half");
    }

    #[test]
    fn an_ext4_stop_rolls_back_to_the_last_complete_commit_and_partial_goes_to_kept() {
        need_tools!();
        let r = real();
        session_with_one_finished_round_and_a_cut_off_write(&r);

        let (plan, summary) =
            plan_end(&r.store, &r.wm, SESSION, "ws", Disposition::Stopped, true).expect("plan");
        assert_eq!(summary.base, "turn_commit");
        assert_eq!(summary.dropped.count, 1, "{:?}", summary.dropped);
        assert_eq!(summary.dropped.entries[0].path, "workspace/partial.txt");
        assert!(!plan.prepared.refresh_template);
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            SESSION,
            "ws",
            Disposition::Stopped,
            Some(plan),
            false,
        );
        let SettleOutcome::Committed(head) = outcome else {
            panic!("{outcome:?}");
        };

        let files = head_files(&r);
        assert_eq!(files["workspace/note.txt"], b"kiwi-42");
        assert!(
            !files.contains_key("workspace/partial.txt"),
            "{:?}",
            files.keys()
        );
        // The host `.vam/` came from the session tree, composed in without a
        // backup copy anywhere.
        assert_eq!(files[".vam/threads/t/log"], b"conversation");
        // The stop left the golden template alone.
        assert!(!r.wm.layout().template_path("ws", &head, "none").exists());
        // The rolled-back file is in kept/, the tree and its copies are gone.
        let kept =
            r.wm.layout()
                .kept_session_dir(SESSION)
                .join("rolled-back/workspace/partial.txt");
        assert_eq!(std::fs::read(kept).expect("kept"), b"half");
        assert!(!r.wm.layout().session_dir(SESSION).exists());
        assert_eq!(r.wm.lock_holder("ws").expect("lock"), None);
        // The commit row holds the real manifest hash now, not the token.
        let row = r
            .store
            .last_complete_turn_commit(RUN, SESSION)
            .expect("read")
            .expect("row");
        assert!(crate::turn_commit::parse_image_token(&row.manifest_hash).is_none());
    }

    /// DF-R15 on the image backend: the checkpoint is read from the frozen image, and the stop
    /// keeps that folder while the rest rolls back to the turn commit.
    #[test]
    fn an_ext4_stop_keeps_the_checkpointed_data_folder_and_rolls_back_the_rest() {
        need_tools!();
        use vam_storage::app_data_state::{write_app_data_state, AppDataCheckpoint, AppDataState};
        let r = real();
        start_session(&r);
        let data = "workspace/app/data".to_string();
        write_app_data_state(
            r.wm.layout(),
            SESSION,
            &AppDataState {
                dirs: vec![data.clone()],
                checkpoint: None,
            },
        )
        .expect("state");
        guest_write(&r, "workspace/app/data/a.txt", b"a-at-the-turn");
        guest_write(&r, "workspace/note.txt", b"kiwi-42");
        take_turn(&r, 1);
        // After the turn commit the app wrote data, and a checkpoint froze the image.
        guest_write(&r, "workspace/app/data/a.txt", b"a-checkpointed");
        guest_write(&r, "workspace/app/data/b.txt", b"b-checkpointed");
        let ck =
            r.wm.checkpoint_data(
                SESSION,
                "ws",
                std::slice::from_ref(&data),
                &vam_storage::DataLimits {
                    max_bytes: 1 << 20,
                    max_entries: 100,
                },
            )
            .expect("checkpoint");
        r.wm.record_data_checkpoint(
            "ws",
            SESSION,
            AppDataCheckpoint {
                manifest_hash: ck.manifest_hash,
                taken_at_ms: 1_700_000_000_123,
                turn_round: 1,
            },
        )
        .expect("pointer");
        // Later work, never checkpointed.
        guest_write(&r, "workspace/app/data/late.txt", b"late");
        guest_write(&r, "workspace/partial.txt", b"half");

        let (plan, summary) =
            plan_end(&r.store, &r.wm, SESSION, "ws", Disposition::Stopped, true).expect("plan");
        assert_eq!(
            summary.kept_data,
            vec![KeptData {
                dir: data.clone(),
                checkpoint_at_ms: 1_700_000_000_123
            }]
        );
        let dropped: Vec<&str> = summary
            .dropped
            .entries
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(dropped, vec!["workspace/partial.txt"]);
        assert!(!plan.prepared.refresh_template);
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            SESSION,
            "ws",
            Disposition::Stopped,
            Some(plan),
            false,
        );
        let SettleOutcome::Committed(head) = outcome else {
            panic!("{outcome:?}");
        };
        let files = head_files(&r);
        assert_eq!(files["workspace/app/data/a.txt"], b"a-checkpointed");
        assert_eq!(files["workspace/app/data/b.txt"], b"b-checkpointed");
        assert!(!files.contains_key("workspace/app/data/late.txt"));
        assert!(!files.contains_key("workspace/partial.txt"));
        assert_eq!(files["workspace/note.txt"], b"kiwi-42");
        assert_eq!(files[".vam/threads/t/log"], b"conversation");
        assert_eq!(
            r.wm.manifest_files_hash("ws", &head).expect("hash"),
            summary.files_hash
        );
    }

    #[test]
    fn a_stop_nobody_planned_is_planned_by_the_settle_the_same_way() {
        need_tools!();
        let r = real();
        session_with_one_finished_round_and_a_cut_off_write(&r);
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            SESSION,
            "ws",
            Disposition::Stopped,
            None,
            true,
        );
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        let files = head_files(&r);
        assert!(files.contains_key("workspace/note.txt"));
        assert!(!files.contains_key("workspace/partial.txt"));
        assert!(r
            .wm
            .layout()
            .kept_session_dir(SESSION)
            .join("rolled-back/workspace/partial.txt")
            .exists());
    }

    #[test]
    fn an_unreadable_newest_copy_falls_back_to_the_previous_commit_and_raises_the_event() {
        need_tools!();
        let r = real();
        start_session(&r);
        guest_write(&r, "workspace/note.txt", b"first");
        take_turn(&r, 1);
        // Round 2's copy is taken straight from the image (as a committer that
        // keeps both would) and then damaged.
        guest_write(&r, "workspace/note.txt", b"second");
        r.wm.snapshot_turn_image(SESSION, 2, &vam_storage::SnapshotLimits::default())
            .expect("copy 2");
        let tail = "02".repeat(32);
        r.store
            .record_turn_commit_pending(RUN, SESSION, 2, 2, &"cd".repeat(32), &tail)
            .unwrap();
        r.store.set_turn_commit_manifest(RUN, 2, "image:2").unwrap();
        r.store
            .match_turn_commit_tail(RUN, &tail, 3, &"bb".repeat(32))
            .unwrap();
        std::fs::write(
            r.wm.layout().session_turn_image_path(SESSION, 2),
            vec![0xffu8; 1 << 20],
        )
        .unwrap();

        let outcome = settle_workspace(&r.store, &r.wm, SESSION, "ws", Disposition::Stopped);
        assert!(
            matches!(outcome, SettleOutcome::Committed(_)),
            "{outcome:?}"
        );
        assert_eq!(head_files(&r)["workspace/note.txt"], b"first");
        assert_eq!(
            r.store.turn_commit(RUN, 2).unwrap().map(|(s, _)| s),
            Some(crate::turn_commit::TurnCommitState::Failed)
        );
        let events = r.store.read_outbox_for_run(RUN, 0).unwrap();
        assert!(events
            .iter()
            .any(|e| e.event_type == TYPE_WORKSPACE_COMMIT_FAILED));
    }

    #[test]
    fn a_stop_that_cannot_read_its_copy_keeps_the_whole_tree() {
        need_tools!();
        let r = real();
        start_session(&r);
        guest_write(&r, "workspace/note.txt", b"first");
        take_turn(&r, 1);
        // An I/O error, not corruption: the copy is gone.
        std::fs::remove_file(r.wm.layout().session_turn_image_path(SESSION, 1)).unwrap();
        let outcome = settle_workspace(&r.store, &r.wm, SESSION, "ws", Disposition::Stopped);
        let SettleOutcome::Kept { kept_id, error } = outcome else {
            panic!("expected the tree to be kept, got {outcome:?}");
        };
        assert_eq!(kept_id, SESSION);
        assert!(!error.contains(r.dir.path().to_str().unwrap()), "{error}");
        assert!(r
            .wm
            .layout()
            .kept_session_dir(SESSION)
            .join("drive9.ext4")
            .is_file());
    }

    #[test]
    fn a_live_end_refreshes_the_template_after_reading_the_live_image() {
        need_tools!();
        let r = real();
        start_session(&r);
        guest_write(&r, "workspace/live.txt", b"all of it");
        let (plan, summary) =
            plan_end(&r.store, &r.wm, SESSION, "ws", Disposition::Live, true).expect("plan");
        assert_eq!(summary.base, "live");
        assert!(plan.prepared.refresh_template);
        let outcome = settle_with_plan(
            &r.store,
            &r.wm,
            SESSION,
            "ws",
            Disposition::Live,
            Some(plan),
            false,
        );
        let SettleOutcome::Committed(head) = outcome else {
            panic!("{outcome:?}");
        };
        assert!(r.wm.layout().template_path("ws", &head, "none").is_file());
        assert_eq!(head_files(&r)["workspace/live.txt"], b"all of it");
    }

    #[tokio::test]
    async fn a_dead_tree_in_vm_mode_is_settled_from_the_surviving_copies() {
        need_tools!();
        let r = real();
        session_with_one_finished_round_and_a_cut_off_write(&r);
        r.store.update_run_state(RUN, "RUNNING").unwrap();
        let trees = vec![crate::reconcile::DeadTree {
            session_id: SESSION.into(),
            workspace_id: "ws".into(),
            vmm_pid: None,
            vmm_start_time: None,
        }];
        assert_eq!(settle_dead_trees(&r.store, &r.wm, &trees).await, 1);

        assert_eq!(r.store.get_run_state(RUN).unwrap(), "FAILED");
        let files = head_files(&r);
        assert_eq!(files["workspace/note.txt"], b"kiwi-42");
        assert!(!files.contains_key("workspace/partial.txt"));
        assert_eq!(files[".vam/threads/t/log"], b"conversation");
        assert!(r
            .wm
            .layout()
            .kept_session_dir(SESSION)
            .join("rolled-back/workspace/partial.txt")
            .exists());
        assert!(!r.wm.layout().session_dir(SESSION).exists());
    }

    #[tokio::test]
    async fn the_settle_waits_for_a_dead_sessions_vmm_to_exit_while_its_start_time_matches() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep");
        let pid = child.id();
        let start = crate::reconcile::get_process_start_time(pid).expect("start time");
        let killer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            let _ = child.kill();
            let _ = child.wait();
        });
        let started = std::time::Instant::now();
        assert!(wait_for_vmm_exit(pid, Some(start), Duration::from_secs(10)).await);
        assert!(
            started.elapsed() >= Duration::from_millis(300),
            "{:?}",
            started.elapsed()
        );
        killer.join().unwrap();
    }

    #[tokio::test]
    async fn a_reused_pid_a_gone_process_and_a_timeout_are_told_apart() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep");
        let pid = child.id();
        let start = crate::reconcile::get_process_start_time(pid).expect("start time");
        // Another start time: the pid is somebody else's now, nothing to wait for.
        let t = std::time::Instant::now();
        assert!(wait_for_vmm_exit(pid, Some(start + 1), Duration::from_secs(5)).await);
        assert!(t.elapsed() < Duration::from_secs(1));
        // No recorded start time: the same.
        assert!(wait_for_vmm_exit(pid, None, Duration::from_secs(5)).await);
        // Still the recorded process: the wait times out.
        let t = std::time::Instant::now();
        assert!(!wait_for_vmm_exit(pid, Some(start), Duration::from_millis(200)).await);
        assert!(t.elapsed() >= Duration::from_millis(200));
        let _ = child.kill();
        let _ = child.wait();
        // Gone (reaped): immediately true.
        assert!(wait_for_vmm_exit(pid, Some(start), Duration::from_secs(5)).await);
    }
}

/// Ends of sessions that hold app data with a history (the spec's table of ends, DS-R229 to R238).
#[cfg(test)]
mod data_set_end_tests {
    use super::*;
    use crate::data_sets::test_node::{Node, QUOTA};
    use crate::data_sets::tests::SPACE;
    use crate::data_sets::{Reason, State};

    const S: &str = "sess-end";
    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-end";
    const A: &str = "apps/bills/data/a";

    fn running(data: &[(&str, &[u8])]) -> (Node, String) {
        let (node, page) = Node::with_bills(data);
        node.start(S, Some(RUN));
        (node, page)
    }

    fn a(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        vec![("a".to_string(), bytes.to_vec())]
    }

    fn causes(node: &Node, page: &str) -> Vec<Cause> {
        node.versions(page)
            .into_iter()
            .map(|(_, cause)| cause)
            .collect()
    }

    #[test]
    fn a_run_that_ends_by_itself_saves_the_agents_edit() {
        let (node, page) = running(&[("a", b"one")]);
        node.write(S, A, b"by the agent");
        node.write(S, "notes.md", b"new notes");
        let (_, done) = node.end(S, Disposition::Live);
        assert!(matches!(done, SettleOutcome::Committed(_)), "{done:?}");
        assert_eq!(node.newest(&page), a(b"by the agent"));
        let newest = node.history(&page).newest().unwrap().facts;
        assert_eq!((newest.cause, newest.who.as_str()), (Cause::AgentEdit, RUN));
        assert_eq!(node.head(), ["apps/bills/page.json", "notes.md"]);
        assert!(!node.wm.layout().session_dir(S).exists());
    }

    #[test]
    fn the_version_is_saved_before_head_moves() {
        let (node, page) = running(&[("a", b"one")]);
        node.write(S, A, b"two");
        node.write(S, "notes.md", b"new notes");
        let head = node.head_hash();
        // Cut here: the plan is made, HEAD is not moved.
        plan_end(&node.store, &node.wm, S, SPACE, Disposition::Live, true).unwrap();
        assert_eq!(node.newest(&page), a(b"two"));
        assert_eq!(node.head_hash(), head);
        // The end done again finds the version and moves HEAD.
        let (_, done) = node.end(S, Disposition::Live);
        assert!(matches!(done, SettleOutcome::Committed(_)), "{done:?}");
        assert_ne!(node.head_hash(), head);
        assert_eq!(node.versions(&page).len(), 2);
    }

    #[test]
    fn an_end_done_twice_adds_one_version() {
        for how in [Disposition::Live, Disposition::Stopped] {
            let (node, page) = running(&[("a", b"one")]);
            node.write(S, A, b"two");
            node.turn(S, RUN, 1);
            for _ in 0..3 {
                plan_end(&node.store, &node.wm, S, SPACE, how, true).unwrap();
            }
            node.end(S, how);
            assert_eq!(node.versions(&page).len(), 2, "{how:?}");
            assert_eq!(node.newest(&page), a(b"two"));
        }
    }

    /// Presses are saved after turn commit 1, and more is written after them.
    async fn stopped() -> (Node, String, PreparedSummary) {
        let (node, page) = running(&[("a", b"one")]);
        node.write(S, "notes.md", b"of turn 1");
        node.turn(S, RUN, 1);
        for bytes in [b"press 1", b"press 2"] {
            node.write(S, A, bytes);
            assert!(node.press(S, Some(RUN), &page, "call").await.accepted);
        }
        node.write(S, A, b"half written by the agent");
        node.write(S, "apps/bills/data/late", b"late");
        node.write(S, "notes.md", b"after turn 1");
        node.write(S, "draft.md", b"draft");
        let (summary, done) = node.end(S, Disposition::Stopped);
        assert!(matches!(done, SettleOutcome::Committed(_)), "{done:?}");
        (node, page, summary)
    }

    #[tokio::test]
    async fn a_stop_keeps_saved_presses_and_rolls_back_the_rest() {
        let (node, page, summary) = stopped().await;
        assert_eq!(node.newest(&page), a(b"press 2"));
        assert_eq!(
            causes(&node, &page),
            [Cause::Press, Cause::Press, Cause::MovedIn]
        );
        assert_eq!(node.head(), ["apps/bills/page.json", "notes.md"]);
        let kept = node.events(RUN, TYPE_WORKSPACE_APP_DATA_KEPT);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["dir"], "workspace/apps/bills/data");
        assert_eq!(
            kept[0]["checkpointAt"],
            summary.kept_data[0].checkpoint_at_ms
        );
        // The next start brings the presses back.
        node.start("sess-next", None);
        assert_eq!(node.read("sess-next", A).unwrap(), b"press 2");
        assert_eq!(node.read("sess-next", "notes.md").unwrap(), b"of turn 1");
    }

    #[tokio::test]
    async fn data_files_are_in_neither_list() {
        let (node, _, summary) = stopped().await;
        let dropped = summary.dropped.entries.iter();
        let mut dropped: Vec<&str> = dropped.map(|e| e.path.as_str()).collect();
        dropped.sort_unstable();
        assert_eq!(dropped, ["workspace/draft.md", "workspace/notes.md"]);
        assert_eq!(summary.kept_data.len(), 1);
        let kept = node
            .wm
            .layout()
            .kept_session_dir(S)
            .join("rolled-back/workspace");
        assert!(kept.join("draft.md").exists());
        assert!(!kept.join("apps").exists());
    }

    /// A turn commit newer than the last press wins, and brings the agent's own edit.
    #[tokio::test]
    async fn a_stop_after_a_newer_turn_commit_keeps_the_turns_edit() {
        let (node, page) = running(&[("a", b"one")]);
        node.turn(S, RUN, 1);
        node.write(S, A, b"press");
        assert!(node.press(S, Some(RUN), &page, "call").await.accepted);
        node.write(S, A, b"of turn 2");
        node.turn(S, RUN, 2);
        node.write(S, A, b"after turn 2");
        node.end(S, Disposition::Stopped);
        assert_eq!(node.newest(&page), a(b"of turn 2"));
        assert_eq!(
            causes(&node, &page),
            [Cause::AgentEdit, Cause::Press, Cause::MovedIn]
        );
        assert!(node.events(RUN, TYPE_WORKSPACE_APP_DATA_KEPT).is_empty());
    }

    #[tokio::test]
    async fn a_dead_guests_live_folder_is_never_a_version() {
        // With a run: the newest complete turn commit counts.
        let (node, page) = running(&[("a", b"one")]);
        node.write(S, A, b"of turn 1");
        node.turn(S, RUN, 1);
        node.write(S, A, b"torn");
        node.store.session_ends.mark_guest_gone(S);
        node.end(S, Disposition::Live);
        assert_eq!(node.newest(&page), a(b"of turn 1"));

        // An app's session: only what was saved counts.
        for pressed in [true, false] {
            let (node, page) = Node::with_bills(&[("a", b"one")]);
            node.start(S, None);
            if pressed {
                node.write(S, A, b"pressed");
                assert!(node.press(S, None, &page, "call").await.accepted);
            }
            node.write(S, A, b"torn");
            crate::manager::settle_and_report(&node.store, &node.wm, S, SPACE, true);
            let want: &[u8] = if pressed { b"pressed" } else { b"one" };
            assert_eq!(node.newest(&page), a(want));
        }
    }

    #[test]
    fn ending_a_parked_run_twice_adds_nothing() {
        let (node, page) = running(&[("a", b"one")]);
        node.write(S, A, b"of turn 1");
        node.turn(S, RUN, 1);
        node.write(S, A, b"after turn 1");
        // Parked: the machine's own files are saved, and the tree stays.
        let live = Disposition::Live;
        settle_workspace(&node.store, &node.wm, S, SPACE, live);
        assert_eq!(node.newest(&page), a(b"after turn 1"));
        // Settled again, now as a stop with turn commit 1 as its base.
        node.end(S, Disposition::Stopped);
        assert_eq!(node.newest(&page), a(b"after turn 1"));
        assert_eq!(node.versions(&page).len(), 2);
    }

    /// The machine is gone, and its files with it: only the conversation gets an end.
    #[tokio::test]
    async fn a_parked_run_without_a_machine_ends_with_no_word_about_app_data() {
        let (node, page) = running(&[("a", b"one")]);
        node.write(S, A, b"before the wait");
        node.end(S, Disposition::Live);
        node.wm.discard(S, SPACE).unwrap();
        assert!(!node.wm.layout().session_dir(S).exists());
        let end = ParkedEnd {
            session_id: S.into(),
            run_id: RUN.into(),
            user_prompt: "go".into(),
            thread_ref: "main".into(),
            model: "mock".into(),
            failure: None,
        };
        end_parked_on_host(&node.store, &node.wm, end)
            .await
            .unwrap();
        assert_eq!(node.newest(&page), a(b"before the wait"));
        assert_eq!(node.versions(&page).len(), 2);
        assert_eq!(node.row(&page).unwrap().state, State::Safe);
        assert!(!node.wm.layout().kept_session_dir(S).exists());
        let failed = "vam.v1.workspace.app_data_checkpoint_failed";
        assert!(node.events(RUN, failed).is_empty());
    }

    /// Turn rounds count per run: round 2 of the second run is newer than round 7 of the first.
    #[tokio::test]
    async fn a_follow_up_run_on_the_same_machine_keeps_its_own_edits() {
        const SECOND: &str = "urn:vam:run:local.vam.dev/acme/run-second";
        let (node, page) = running(&[("a", b"one")]);
        node.turn(S, RUN, 7);
        node.write(S, A, b"press in the first run");
        assert!(node.press(S, Some(RUN), &page, "call").await.accepted);
        assert_eq!(node.held_set(S, &page).last_save, Some(Node::at(RUN, 7)));
        // The next run goes on with the same machine.
        let unbind = "UPDATE runs SET session_id = 'before' WHERE run_id = ?1";
        let conn = node.store.connection.lock().unwrap();
        conn.execute(unbind, [RUN]).unwrap();
        drop(conn);
        node.add_run(S, SECOND);
        node.write(S, A, b"by the second run");
        node.turn(S, SECOND, 2);
        node.end(S, Disposition::Stopped);
        assert_eq!(node.newest(&page), a(b"by the second run"));
    }

    #[test]
    fn a_failed_save_at_the_end_keeps_the_session_files() {
        let (node, page) = running(&[("a", b"one")]);
        node.write(S, A, b"not saved");
        node.write(S, "notes.md", b"new notes");
        // Another session saved meanwhile, so this one's files have no place in the history.
        node.add_version(&page, &crate::data_sets::tests::files(&[("a", b"newer")]));
        let (_, done) = node.end(S, Disposition::Live);
        assert!(matches!(done, SettleOutcome::Committed(_)), "{done:?}");
        assert_eq!(node.newest(&page), a(b"newer"));
        let row = node.row(&page).unwrap();
        assert_eq!(
            (row.state, row.state_reason.as_deref()),
            (State::NotSaved, Some("version_moved"))
        );
        // The other files are in HEAD, and the session's files stay whole.
        assert_eq!(node.head(), ["apps/bills/page.json", "notes.md"]);
        let kept = node.wm.layout().kept_session_dir(S);
        let file = kept.join("materialized/workspace").join(A);
        assert_eq!(std::fs::read(file).unwrap(), b"not saved");
        let failed = node.events(RUN, TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0]["phase"], "end");
        assert_eq!(failed[0]["reason"], "version_moved");
    }

    #[test]
    fn a_removed_folder_comes_back() {
        for link in [false, true] {
            let (node, page) = running(&[("a", b"one")]);
            let folder = node.tree(S).join("apps/bills/data");
            std::fs::remove_dir_all(&folder).unwrap();
            if link {
                std::os::unix::fs::symlink("/etc", &folder).unwrap();
            }
            node.end(S, Disposition::Live);
            assert_eq!(node.versions(&page).len(), 1);
            let row = node.row(&page).unwrap();
            assert_eq!(
                (row.state, row.state_reason.as_deref()),
                (State::NotSaved, Some("folder_missing"))
            );
            assert_eq!(node.head(), ["apps/bills/page.json", "notes.md"]);
            // Nothing of the app's data is in the session's files, so they need not stay.
            assert!(!node.wm.layout().session_dir(S).exists());
            assert!(!node.wm.layout().kept_session_dir(S).exists());
            node.start("sess-next", None);
            assert_eq!(node.read("sess-next", A).unwrap(), b"one");
        }
    }

    #[tokio::test]
    async fn nothing_written_over_unreadable_data_is_kept() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.damage(&page);
        node.start(S, Some(RUN));
        let folder = node.tree(S).join("apps/bills/data");
        let names = std::fs::read_dir(&folder).unwrap();
        let names: Vec<_> = names.map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [crate::data_sets::starting::NOTE_FILE]);
        let told = node.events(RUN, crate::events::TYPE_WORKSPACE_APP_DATA_UNREADABLE);
        assert_eq!(told.len(), 1);
        assert_eq!(told[0]["reason"], "damaged");

        node.write(S, A, b"a new database");
        node.press(S, Some(RUN), &page, "call").await;
        assert!(!node.outcome(S).unwrap().durable());
        node.end(S, Disposition::Live);
        assert_eq!(
            std::fs::read(node.history_path(&page)).unwrap(),
            b"not a history"
        );
        assert_eq!(node.row(&page).unwrap().state, State::Unreadable);
        assert_eq!(node.head(), ["apps/bills/page.json", "notes.md"]);
        let failed = node.events(RUN, TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED);
        assert!(
            failed.is_empty(),
            "it was reported at the start: {failed:?}"
        );
    }

    /// A session of an older VAM has data folders and no versions. It ends as it did then, and the
    /// next start moves what it left in HEAD (DS-R257).
    #[test]
    fn an_old_session_ends_by_the_old_rules_then_moves() {
        use vam_storage::app_data_state::{write_app_data_state, AppDataCheckpoint, AppDataState};
        let node = Node::new();
        let page = node.publish("bills", Some("data"));
        node.set_head(&crate::data_sets::tests::files(&[(A, b"one")]));
        node.add_session(S, Some(RUN));
        let profile = vam_storage::StorageProfile::new("t".into(), QUOTA);
        node.wm
            .materialize(S, SPACE, &profile, None, None, None)
            .unwrap();
        let folder = "workspace/apps/bills/data".to_string();
        let mut old = AppDataState {
            dirs: vec![folder.clone()],
            checkpoint: None,
        };
        node.turn(S, RUN, 1);
        node.write(S, A, b"pressed");
        let limits = crate::data_sets::moving::NO_LIMITS;
        let saved = node
            .wm
            .checkpoint_data(S, SPACE, &[folder], &limits)
            .unwrap();
        old.checkpoint = Some(AppDataCheckpoint {
            manifest_hash: saved.manifest_hash,
            taken_at_ms: 1,
            turn_round: 1,
        });
        write_app_data_state(node.wm.layout(), S, &old).unwrap();
        node.write(S, A, b"after the press");
        node.end(S, Disposition::Stopped);
        assert_eq!(node.head(), [A], "in HEAD, as an older VAM leaves it");
        assert_eq!(node.row(&page), None);

        node.start("sess-next", None);
        assert_eq!(node.newest(&page), a(b"pressed"));
        assert_eq!(node.read("sess-next", A).unwrap(), b"pressed");
        assert!(node.head().is_empty());
    }

    #[test]
    fn a_reason_in_the_way_of_the_end_is_not_a_missing_folder() {
        let set = HeldSet {
            id: "page".into(),
            folder: "f".into(),
            version: Some(1),
            last_save: None,
            saving: None,
        };
        let saves = |reason| EndSaves {
            not_saved: vec![(set.clone(), reason)],
            kept: Vec::new(),
        };
        assert!(saves(Reason::DiskFull).files_must_stay());
        assert!(!saves(Reason::FolderMissing).files_must_stay());
        assert!(!EndSaves::default().files_must_stay());
    }
}
