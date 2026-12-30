//! The clock of an app that is open (FA-R165 to FA-R167): when the app's machine was last
//! opened, and when a stay last counted. Kept in memory, by session: a restart of vamd ends the
//! app machines anyway. Times are unix seconds that the caller gives; nothing here reads a
//! clock.
//!
//! The idle sweep (`app_idle`) counts both as use, beside the presses on the session. Neither
//! goes into the workspace's line (`app_queue`), and a stay asks the machine nothing.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{params, OptionalExtension};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// How long after the last press or open on a machine its stays still count (FA-R167).
pub(crate) const STAYS_COUNT_FOR_SECS: i64 = 30 * 60;

#[derive(Debug, Default, Clone, Copy)]
struct Used {
    opened: Option<i64>,
    stayed: Option<i64>,
}

/// The opens and counted stays, by session id.
#[derive(Default)]
pub(crate) struct AppUse {
    sessions: Mutex<HashMap<String, Used>>,
}

impl AppUse {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Used>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An open used this session's machine.
    #[allow(dead_code)] // The open calls it (FA-6.13).
    pub(crate) fn opened(&self, session_id: &str, now: i64) {
        let mut sessions = self.lock();
        let used = sessions.entry(session_id.to_string()).or_default();
        used.opened = used.opened.max(Some(now));
    }

    fn stayed(&self, session_id: &str, now: i64) {
        let mut sessions = self.lock();
        let used = sessions.entry(session_id.to_string()).or_default();
        used.stayed = used.stayed.max(Some(now));
    }

    fn last_open(&self, session_id: &str) -> Option<i64> {
        self.lock().get(session_id).and_then(|used| used.opened)
    }

    /// The newest open or counted stay on this session.
    pub(crate) fn last(&self, session_id: &str) -> Option<i64> {
        let used = self.lock().get(session_id).copied()?;
        used.opened.max(used.stayed)
    }

    pub(crate) fn forget(&self, session_id: &str) {
        self.lock().remove(session_id);
    }
}

impl SqliteWorkflowStore {
    /// A stay for the workspace `space_id` at `now` (FA-R165). It counts when the app's machine
    /// is awake there and its last press or open, else its start, is at most
    /// [`STAYS_COUNT_FOR_SECS`] ago (FA-R167). True: it counted. It never starts a machine and
    /// never waits.
    #[allow(dead_code)] // The route calls it (FA-6.12).
    pub(crate) fn note_stay(&self, space_id: &str, now: i64) -> Result<bool, OrchestratorError> {
        let machine: Option<(String, i64, Option<i64>)> = {
            let conn = self.spaces_conn()?;
            conn.query_row(
                "SELECT s.session_id, s.created_at,
                        (SELECT MAX(COALESCE(c.finished_at, c.created_at))
                         FROM page_app_calls c WHERE c.session_id = s.session_id)
                 FROM sessions s
                 WHERE s.workspace_id = ?1 AND s.origin = 'app'
                   AND s.observed_state = 'RUNNING' AND s.desired_state != 'TERMINATED'
                 ORDER BY s.created_at DESC, s.rowid DESC LIMIT 1",
                params![space_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
        };
        let Some((session_id, started, pressed)) = machine else {
            return Ok(false);
        };
        let used = pressed
            .max(self.app_use.last_open(&session_id))
            .unwrap_or(started);
        if now.saturating_sub(used) > STAYS_COUNT_FOR_SECS {
            return Ok(false);
        }
        self.app_use.stayed(&session_id, now);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::ObservedState;

    const START: i64 = 2_000_000_000;
    const MIN: i64 = 60;

    /// An app machine of `ws` that started at `at` and runs.
    fn machine(store: &SqliteWorkflowStore, id: &str, ws: &str, at: i64) {
        let _ = store.create_user_with_role("u", "u", crate::users::UserRole::Member);
        store
            .create_app_session(id, &format!("k-{id}"), &format!("vm-{id}"), ws, "u", 64)
            .unwrap();
        for state in [ObservedState::Booting, ObservedState::Running] {
            store.update_observed_state(id, state).unwrap();
        }
        sql(
            store,
            &format!(
                "UPDATE sessions SET created_at = {at}, updated_at = {at} WHERE session_id = '{id}'"
            ),
        );
    }

    fn sql(store: &SqliteWorkflowStore, sql: &str) {
        store.spaces_conn().unwrap().execute(sql, []).unwrap();
    }

    fn pressed(store: &SqliteWorkflowStore, call: &str, page: &str, session: &str, at: i64) {
        store
            .spaces_conn()
            .unwrap()
            .execute(
                "INSERT INTO page_app_calls (call_id, kind, page_id, version, space_id, session_id,
                 user_id, action, status, cold_start, created_at, finished_at)
                 VALUES (?1, 'app_call', ?2, 1, 'ws', ?3, 'u', 'add', 'ok', 0, ?4, ?4)",
                params![call, page, session, at],
            )
            .unwrap();
    }

    fn idle(store: &SqliteWorkflowStore, now: i64) -> bool {
        !store.idle_app_sessions(now, 300, None).unwrap().is_empty()
    }

    fn stay(store: &SqliteWorkflowStore, now: i64) -> bool {
        store.note_stay("ws", now).unwrap()
    }

    /// FA-R165.
    #[test]
    fn a_stay_counts_only_for_an_app_machine_that_is_awake() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        assert!(!stay(&store, START), "a sleeping machine");
        assert!(store.live_session_on_workspace("ws").unwrap().is_none());
        // A run's machine.
        let _ = store.create_user_with_role("u", "u", crate::users::UserRole::Member);
        store
            .create_session_with_owner("run", None, "vm-run", "ws", "default", "u")
            .unwrap();
        for state in [ObservedState::Booting, ObservedState::Running] {
            store.update_observed_state("run", state).unwrap();
        }
        assert!(!stay(&store, START));
        assert_eq!(store.app_use.last("run"), None);
        sql(&store, "UPDATE sessions SET observed_state = 'TERMINATED'");
        // The app's machine that is made, and one that is put away.
        machine(&store, "app", "ws", START);
        for set in [
            "observed_state = 'CREATING'",
            "observed_state = 'TERMINATING'",
            "observed_state = 'TERMINATED'",
            "observed_state = 'RUNNING', desired_state = 'TERMINATED'",
        ] {
            sql(
                &store,
                &format!("UPDATE sessions SET {set} WHERE session_id = 'app'"),
            );
            assert!(!stay(&store, START), "{set}");
            assert_eq!(store.app_use.last("app"), None, "{set}");
        }
        sql(
            &store,
            "UPDATE sessions SET desired_state = 'RUNNING' WHERE session_id = 'app'",
        );
        assert!(!store.note_stay("other", START).unwrap());
        assert!(stay(&store, START));
        assert_eq!(store.app_use.last("app"), Some(START));
    }

    /// FA-R165: a press that runs is use, and a stay beside it counts.
    #[test]
    fn a_stay_while_a_press_runs_counts() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        machine(&store, "app", "ws", START - 60 * MIN);
        pressed(&store, "pc_1", "pg", "app", START);
        sql(
            &store,
            "UPDATE page_app_calls SET status = 'running', finished_at = NULL",
        );
        assert!(stay(&store, START + 1));
    }

    /// FA-R166.
    #[test]
    fn the_machine_sleeps_five_minutes_after_the_newest_of_press_open_and_stay() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        machine(&store, "app", "ws", START);
        assert!(!idle(&store, START + 299));
        assert!(idle(&store, START + 300));
        pressed(&store, "pc_1", "pg", "app", START + 100);
        assert!(!idle(&store, START + 399));
        assert!(idle(&store, START + 400));
        store.app_use.opened("app", START + 200);
        assert!(!idle(&store, START + 499));
        assert!(idle(&store, START + 500));
        assert!(stay(&store, START + 300));
        assert!(!idle(&store, START + 599));
        assert!(idle(&store, START + 600));
        // The sweep asks for one session under the turn, and sees the same.
        let one = |now| store.idle_app_sessions(now, 300, Some("app")).unwrap();
        assert!(one(START + 599).is_empty());
        assert_eq!(one(START + 600).len(), 1);
        // An older time than what is noted changes nothing.
        store.app_use.opened("app", START);
        assert_eq!(store.app_use.last("app"), Some(START + 300));
        store.app_use.forget("app");
        assert_eq!(store.app_use.last("app"), None);
    }

    /// FA-R167.
    #[test]
    fn stays_count_for_thirty_minutes_after_the_last_press_or_open() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        machine(&store, "app", "ws", START - 60 * MIN);
        pressed(&store, "pc_1", "pg", "app", START);
        assert!(stay(&store, START + 29 * MIN));
        assert!(stay(&store, START + 30 * MIN));
        // A stay does not move the count on.
        assert!(!stay(&store, START + 31 * MIN));
        assert_eq!(store.app_use.last("app"), Some(START + 30 * MIN));
        assert!(idle(&store, START + 35 * MIN));
        // An open starts it anew, and so does a press: also one on the other app there.
        store.app_use.opened("app", START + 40 * MIN);
        assert!(stay(&store, START + 69 * MIN));
        assert!(!stay(&store, START + 71 * MIN));
        pressed(&store, "pc_2", "pg-other", "app", START + 80 * MIN);
        assert!(stay(&store, START + 109 * MIN));
        assert!(!stay(&store, START + 111 * MIN));
    }

    /// Open question 4 of the plan: a machine that an outside action started.
    #[test]
    fn a_machine_with_no_press_and_no_open_counts_from_its_start() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        machine(&store, "app", "ws", START);
        assert!(stay(&store, START + 29 * MIN));
        assert!(!stay(&store, START + 31 * MIN));
    }
}
