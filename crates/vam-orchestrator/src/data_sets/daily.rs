//! The daily job: moves the apps that no start or publish has moved (DS-R258 to R260).
//!
//! It takes one Space at a time and only a free one. While it has a Space, a run start there
//! waits ([`SpaceMoves::begin_start`]), a press waits in the Space's line (`app_queue`), and other
//! Spaces go on.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::OptionalExtension;
use tokio::sync::Notify;
use vam_storage::Drive9Layout;

use super::moving::Mover;
use super::now_ms;
use super::starting::report_moves;
use crate::app_queue::SpaceQueues;
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The holder of the write lock of a Space the job works on. A lock with this name and no such work
/// was left by a vamd that died.
pub const LOCK_HOLDER: &str = "daily-app-data-move";
/// The same for going back and deleting (DS-R321).
pub const CHANGE_LOCK_HOLDER: &str = "app-data-change";

/// Whether a write lock's holder is work on a Space's app data and not a session.
pub fn is_lock_holder(holder: &str) -> bool {
    [LOCK_HOLDER, CHANGE_LOCK_HOLDER].contains(&holder)
}

/// The time between two finished jobs.
const EVERY_MS: i64 = 24 * 60 * 60 * 1000;
/// How long after its start vamd first looks whether the job is due.
pub const FIRST_LOOK: Duration = Duration::from_secs(60);
/// How often it looks after that.
pub const LOOK_EVERY: Duration = Duration::from_secs(600);

#[derive(Debug, Default)]
struct Held {
    /// Machines being started, by Space.
    starting: HashMap<String, usize>,
    /// The Spaces the job works on now, and those where a person's data goes back or is deleted.
    moving: HashSet<String>,
}

/// Keeps the daily job and the starts of machines apart, for each Space on its own.
#[derive(Debug, Default)]
pub struct SpaceMoves {
    held: Mutex<Held>,
    changed: Notify,
}

/// A machine start. The job leaves the Space alone until this is dropped.
#[must_use = "the start is over when this is dropped"]
pub struct StartGuard {
    moves: Arc<SpaceMoves>,
    space_id: String,
}

impl Drop for StartGuard {
    fn drop(&mut self) {
        let mut held = self.moves.lock();
        if let Some(n) = held.starting.get_mut(&self.space_id) {
            *n -= 1;
            if *n == 0 {
                held.starting.remove(&self.space_id);
            }
        }
    }
}

/// Work on a Space's app data. No machine is started there until this is dropped.
pub(crate) struct MoveGuard {
    moves: Arc<SpaceMoves>,
    space_id: String,
}

impl Drop for MoveGuard {
    fn drop(&mut self) {
        self.moves.lock().moving.remove(&self.space_id);
        self.moves.changed.notify_waiters();
    }
}

impl SpaceMoves {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Waits until the job is done with the Space, then keeps it away.
    pub async fn begin_start(self: &Arc<Self>, space_id: &str) -> StartGuard {
        loop {
            // Made before the look, so a wake in between is not lost.
            let woken = self.changed.notified();
            {
                let mut held = self.lock();
                if !held.moving.contains(space_id) {
                    *held.starting.entry(space_id.to_string()).or_default() += 1;
                    break;
                }
            }
            woken.await;
        }
        StartGuard {
            moves: Arc::clone(self),
            space_id: space_id.to_string(),
        }
    }

    /// [`Self::begin_start`] that never waits: `None` while the job has the Space.
    pub(crate) fn try_begin_start(self: &Arc<Self>, space_id: &str) -> Option<StartGuard> {
        let mut held = self.lock();
        if held.moving.contains(space_id) {
            return None;
        }
        *held.starting.entry(space_id.to_string()).or_default() += 1;
        drop(held);
        Some(StartGuard {
            moves: Arc::clone(self),
            space_id: space_id.to_string(),
        })
    }

    pub(crate) fn begin_move(self: &Arc<Self>, space_id: &str) -> Option<MoveGuard> {
        let mut held = self.lock();
        if held.starting.contains_key(space_id) || held.moving.contains(space_id) {
            return None;
        }
        held.moving.insert(space_id.to_string());
        Some(MoveGuard {
            moves: Arc::clone(self),
            space_id: space_id.to_string(),
        })
    }

    /// Whether the job works on this Space now.
    pub fn is_moving(&self, space_id: &str) -> bool {
        self.lock().moving.contains(space_id)
    }
}

/// The job may start: none has finished in the last 24 hours. A last time that lies ahead means
/// the clock was set back, and counts as none.
fn is_due(last_ms: Option<i64>, now_ms: i64) -> bool {
    last_ms.is_none_or(|last| last > now_ms || now_ms - last >= EVERY_MS)
}

impl SqliteWorkflowStore {
    fn daily_move_finished_at(&self) -> Result<Option<i64>, OrchestratorError> {
        let sql = "SELECT finished_at FROM data_set_daily_job WHERE id = 1";
        Ok(self
            .pages_conn()?
            .query_row(sql, [], |r| r.get(0))
            .optional()?)
    }

    fn note_daily_move(&self, finished_ms: i64) -> Result<(), OrchestratorError> {
        self.pages_conn()?.execute(
            "INSERT INTO data_set_daily_job (id, finished_at) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET finished_at = ?1",
            [finished_ms],
        )?;
        Ok(())
    }

    fn spaces_with_apps(&self) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn
            .prepare("SELECT DISTINCT space_id FROM pages WHERE kind = 'app' ORDER BY space_id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// What a job needs.
pub struct DailyJob<'a> {
    pub store: &'a Arc<SqliteWorkflowStore>,
    pub layout: &'a Drive9Layout,
    pub queues: &'a SpaceQueues,
}

impl DailyJob<'_> {
    /// Runs the job if it is due at `now_ms`, and answers the Spaces it looked through. It
    /// blocks for as long as the moves take.
    pub fn run_if_due(&self, now_ms: i64) -> Result<Option<HashSet<String>>, OrchestratorError> {
        if self.store.is_degraded() || !is_due(self.store.daily_move_finished_at()?, now_ms) {
            return Ok(None);
        }
        let mut done = HashSet::new();
        for space_id in self.store.spaces_with_apps()? {
            match self.move_if_free(&space_id) {
                Ok(true) => {
                    done.insert(space_id);
                }
                Ok(false) => {
                    tracing::debug!(space_id, "in use, its app data is moved another day")
                }
                Err(e) => tracing::warn!(space_id, "daily move of app data: {e}"),
            }
        }
        self.store.note_daily_move(now_ms)?;
        Ok(Some(done))
    }

    fn move_if_free(&self, space_id: &str) -> Result<bool, OrchestratorError> {
        let store = self.store;
        if crate::background::main_space_of_copy(store, space_id).is_some() {
            return Ok(false);
        }
        let Some(_moving) = store.space_moves.begin_move(space_id) else {
            return Ok(false);
        };
        // No press waits or runs, no run is starting, and none begins until this is dropped.
        let Some(_turn) = self.queues.try_idle_turn(space_id) else {
            return Ok(false);
        };
        // An app's machine that only waits for presses holds no run, and has the files all
        // the same.
        if crate::api::inbox::holding_run_on(store, space_id)?.is_some()
            || store.live_session_on_workspace(space_id)?.is_some()
            || crate::suspend::sleeps_in(store, space_id)?
        {
            return Ok(false);
        }
        crate::manager::reclaim_stale_workspace_lock_at(store, self.layout, space_id, LOCK_HOLDER);
        if vam_storage::acquire_workspace_lock(self.layout, space_id, LOCK_HOLDER).is_err() {
            return Ok(false);
        }
        let moved = Mover::new(store, self.layout).move_space(space_id);
        vam_storage::release_workspace_lock(self.layout, space_id, Some(LOCK_HOLDER))
            .map_err(|e| OrchestratorError::Core(e.to_string()))?;
        match moved {
            Ok(moved) => report_moves(store, None, &moved.apps),
            Err(reason) => {
                let reason = reason.as_str();
                tracing::warn!(space_id, reason, "the apps of a workspace were not moved");
            }
        }
        Ok(true)
    }
}

/// Looks now and then whether the job is due, for as long as vamd runs.
pub async fn run(store: Arc<SqliteWorkflowStore>, layout: Drive9Layout) {
    tokio::time::sleep(FIRST_LOOK).await;
    let mut looks = tokio::time::interval(LOOK_EVERY);
    looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        looks.tick().await;
        let (store, layout) = (Arc::clone(&store), layout.clone());
        let job = tokio::task::spawn_blocking(move || {
            let queues = crate::app_queue::queues();
            DailyJob {
                store: &store,
                layout: &layout,
                queues,
            }
            .run_if_due(now_ms())
        });
        match job.await {
            Ok(Ok(Some(done))) => {
                tracing::info!(spaces = done.len(), "daily move of app data finished")
            }
            Ok(Ok(None)) => {}
            Ok(Err(e)) => tracing::error!("daily move of app data: {e}"),
            Err(_) => tracing::error!("daily move of app data stopped before its end"),
        }
    }
}
