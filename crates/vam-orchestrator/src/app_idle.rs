//! Ending an app session (AP-R25, AP-R26): the idle sweep and the run start.
//!
//! An app session is the machine vamd starts for a call when the Space has none (`origin =
//! 'app'`). What ends it goes through the Space's turn (`app_queue`), so nothing can race a
//! call:
//!
//! * [`sweep_idle_app_sessions`] (a ~10 s tick in `vamd`): an app session with no run and no call,
//!   open or counted stay (`app_use`) for `VAMD_APP_IDLE_SECS` (default 300) is committed and
//!   ended. It takes the turn only if it is free (`try_idle_turn`), checks the session is still idle under the turn, and touches
//!   only `origin = 'app'` sessions: a run's session is never ended here.
//! * [`put_app_away`]: who writes the workspace's files waits for the running call, holds the
//!   Space alone, then ends the app session, committing the workspace. The hold is kept until the
//!   write is done, so no call starts a machine on the old files. A file, a version of the
//!   agent and an approved background job do this.
//! * [`hold_space_for_run_start`]: a run start does the same before the run boots. It then
//!   gives the turn back and keeps the line blocked until the run's session row exists, so no
//!   call starts a new app session in between.
//!
//! * [`end_live_app_sessions_for_shutdown`]: vamd on SIGTERM or SIGINT ends every live app
//!   session the same way (after the running call, if any, finishes), so a graceful stop leaves
//!   no machine, state directory or socket behind and every app workspace is committed. A killed
//!   vamd leaves them to its next start's settle.
//!
//! Ending is `SessionManager::terminate_session` (the full end: it commits the workspace tree
//! and releases the workspace lock), then the lock release the idle-TTL sweep also does.

use std::future::Future;
use std::time::Duration;

use rusqlite::params;

use crate::app_queue::{queues, Hold, RunStartGuard, SpaceQueues};
use crate::error::OrchestratorError;
use crate::manager::SessionManager;
use crate::page_data::turn::{EndAppSession, Machines};
use crate::receipt::TERMINAL_STATES;
use crate::session::LiveSession;
use crate::ttl::IdleSession;
use crate::workflow::SqliteWorkflowStore;

/// `VAMD_APP_IDLE_SECS` default (design question 5). An open app sends a stay every 2 minutes,
/// so under 120 it sleeps between two stays.
pub const DEFAULT_APP_IDLE_SECS: u64 = 300;
/// How often the daemon looks for idle app sessions.
pub const SWEEP_TICK: Duration = Duration::from_secs(10);
/// The longest a run start waits for a running call to finish: a handler's longest run, its
/// boot and the guest grace, with room.
pub const RUN_START_WAIT: Duration = Duration::from_secs(90);

/// `VAMD_APP_IDLE_SECS`: seconds an app session may sit with no call, open or counted stay and
/// no run. Unset, blank, zero or not a number gives 300.
pub fn app_idle_secs() -> u64 {
    parse_idle_secs(std::env::var("VAMD_APP_IDLE_SECS").ok().as_deref())
}

fn parse_idle_secs(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v >= 1)
        .unwrap_or(DEFAULT_APP_IDLE_SECS)
}

impl SqliteWorkflowStore {
    /// App sessions (`origin = 'app'`) with no run whose newest activity (the session's own
    /// update, the end of the newest call on it, or the newest open or counted stay, `app_use`)
    /// is at least `idle_secs` old at `now`. `only` limits the answer to one session (the sweep's check under the turn).
    pub fn idle_app_sessions(
        &self,
        now: i64,
        idle_secs: u64,
        only: Option<&str>,
    ) -> Result<Vec<IdleSession>, OrchestratorError> {
        let cutoff = now.saturating_sub(i64::try_from(idle_secs).unwrap_or(i64::MAX));
        let terminal = TERMINAL_STATES
            .iter()
            .map(|s| format!("'{s}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT s.session_id, s.workspace_id
             FROM sessions s
             WHERE s.origin = 'app'
               AND s.observed_state NOT IN ('TERMINATING', 'TERMINATED', 'FAILED')
               AND s.desired_state != 'TERMINATED'
               AND (?2 IS NULL OR s.session_id = ?2)
               AND MAX(
                     s.updated_at,
                     s.created_at,
                     COALESCE((SELECT MAX(COALESCE(c.finished_at, c.created_at))
                               FROM page_app_calls c WHERE c.session_id = s.session_id), 0)
                   ) <= ?1
               AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.session_id = s.session_id
                                 AND r.state NOT IN ({terminal}))
               AND NOT EXISTS (SELECT 1 FROM page_app_calls c
                               WHERE c.space_id = s.workspace_id AND c.status = 'running')
             ORDER BY s.updated_at"
        );
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![cutoff, only], |row| {
            Ok(IdleSession {
                session_id: row.get(0)?,
                workspace_id: row.get(1)?,
            })
        })?;
        let mut idle = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(OrchestratorError::Database)?;
        // An open or a counted stay is use too (FA-R166).
        idle.retain(|s| {
            let last = self.app_use.last(&s.session_id);
            last.is_none_or(|at| at <= cutoff)
        });
        Ok(idle)
    }
}

impl SqliteWorkflowStore {
    /// Whether a run that has not ended is bound to the session. An app session has one while
    /// an outside action of vamd's own uses its machine or waits there for a yes.
    pub(crate) fn session_has_live_run(&self, session_id: &str) -> Result<bool, OrchestratorError> {
        let terminal = TERMINAL_STATES
            .iter()
            .map(|s| format!("'{s}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE session_id = ?1
                              AND state NOT IN ({terminal}))"
        );
        let conn = self.spaces_conn()?;
        Ok(conn.query_row(&sql, [session_id], |row| row.get(0))?)
    }

    /// Every app session (`origin = 'app'`) that is not ended or ending, idle or not.
    pub fn live_app_sessions(&self) -> Result<Vec<IdleSession>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(
            "SELECT session_id, workspace_id FROM sessions
             WHERE origin = 'app'
               AND observed_state NOT IN ('TERMINATING', 'TERMINATED', 'FAILED')
               AND desired_state != 'TERMINATED'
             ORDER BY updated_at",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(IdleSession {
                session_id: row.get(0)?,
                workspace_id: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(OrchestratorError::Database)
    }
}

/// Ends the idle app sessions through `end` and returns how many it ended. A Space whose turn
/// is held (a call runs or waits, or a run is starting) is skipped until the next tick, and a
/// session that a call touched between the first look and the turn is left alone.
pub async fn sweep_idle_app_sessions_with<F, Fut>(
    store: &SqliteWorkflowStore,
    spaces: &SpaceQueues,
    now: i64,
    idle_secs: u64,
    mut end: F,
) -> Result<usize, OrchestratorError>
where
    F: FnMut(IdleSession) -> Fut,
    Fut: Future<Output = Result<(), OrchestratorError>>,
{
    let mut ended = 0usize;
    for idle in store.idle_app_sessions(now, idle_secs, None)? {
        let Some(_turn) = spaces.try_idle_turn(&idle.workspace_id) else {
            continue;
        };
        // Under the turn no call can start; look again at what a call may have just changed.
        if store
            .idle_app_sessions(now, idle_secs, Some(&idle.session_id))?
            .is_empty()
        {
            continue;
        }
        let session_id = idle.session_id.clone();
        match end(idle).await {
            Ok(()) => ended += 1,
            Err(e) => tracing::error!(
                "[orchestrator] app idle: failed to end session '{session_id}', will retry: {e}"
            ),
        }
    }
    Ok(ended)
}

/// Ends every live app session through `end`, all at once, each under its Space's turn (a
/// running call finishes first, up to `call_wait`; no new call starts meanwhile). Returns how
/// many ended. A Space whose call does not finish in time is left, and so is a session `end`
/// fails on: both are logged.
pub async fn end_live_app_sessions_with<F, Fut>(
    store: &SqliteWorkflowStore,
    spaces: &SpaceQueues,
    call_wait: Duration,
    end: F,
) -> Result<usize, OrchestratorError>
where
    F: Fn(IdleSession) -> Fut,
    Fut: Future<Output = Result<(), OrchestratorError>>,
{
    let jobs = store.live_app_sessions()?.into_iter().map(|live| {
        let end = &end;
        async move {
            let _turn = match spaces.run_start(&live.workspace_id, call_wait).await {
                Ok(guard) => guard,
                Err(_) => {
                    tracing::warn!(
                        "[orchestrator] shutdown: app session '{}' not ended, a call is still running",
                        live.session_id
                    );
                    return false;
                }
            };
            let session_id = live.session_id.clone();
            match end(live).await {
                Ok(()) => true,
                Err(e) => {
                    tracing::error!(
                        "[orchestrator] shutdown: failed to end app session '{session_id}': {e}"
                    );
                    false
                }
            }
        }
    });
    Ok(futures_util::future::join_all(jobs)
        .await
        .into_iter()
        .filter(|ended| *ended)
        .count())
}

/// vamd's graceful stop: commits and ends every live app session (AP-R26, shutdown).
/// Set once vamd starts its graceful stop: no call may boot a new app session after it
/// (AP-R26), so a call queued behind the shutdown cannot leave a machine behind.
static STOPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True once the graceful stop has begun.
pub fn app_sessions_stopping() -> bool {
    STOPPING.load(std::sync::atomic::Ordering::SeqCst)
}

pub async fn end_live_app_sessions_for_shutdown(
    store: &SqliteWorkflowStore,
    manager: &SessionManager,
    layout: &vam_storage::Drive9Layout,
    call_wait: Duration,
) -> Result<usize, OrchestratorError> {
    STOPPING.store(true, std::sync::atomic::Ordering::SeqCst);
    end_live_app_sessions_with(store, queues(), call_wait, |live| async move {
        end_app_session(manager, layout, &live.session_id, &live.workspace_id).await
    })
    .await
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Commits the workspace and ends an app session, then releases the workspace lock it held
/// (a failed terminate keeps the lock, as the other sweeps do).
pub async fn end_app_session(
    manager: &SessionManager,
    layout: &vam_storage::Drive9Layout,
    session_id: &str,
    workspace_id: &str,
) -> Result<(), OrchestratorError> {
    manager.terminate_session(session_id.to_string()).await?;
    if !workspace_id.is_empty() {
        if let Err(e) = vam_storage::release_workspace_lock(layout, workspace_id, Some(session_id))
        {
            tracing::error!(
                "[orchestrator] app session end: workspace '{workspace_id}' lock of '{session_id}' not released: {e}"
            );
        }
    }
    Ok(())
}

/// The daemon's idle sweep, once.
pub async fn sweep_idle_app_sessions(
    store: &SqliteWorkflowStore,
    manager: &SessionManager,
    layout: &vam_storage::Drive9Layout,
    idle_secs: u64,
) -> Result<usize, OrchestratorError> {
    sweep_idle_app_sessions_with(store, queues(), now_secs(), idle_secs, |idle| async move {
        end_app_session(manager, layout, &idle.session_id, &idle.workspace_id).await
    })
    .await
}

/// What [`put_app_away`] found. Only [`PutAway::Free`] holds the Space.
pub(crate) enum PutAway {
    /// No machine is in the workspace, and nobody else gets the Space until the hold is dropped.
    Free(Hold),
    /// A run's machine is there, or the app's with a live run on it, which only a run start ends.
    Working(LiveSession),
    /// The app's machine could not be ended.
    Stuck(LiveSession),
}

/// Holds `space_id` alone and ends the app session in it, if any, committing the workspace. A
/// running press finishes first, up to `max_wait`: then `Err(AgentRunning)`.
pub(crate) async fn put_app_away<E: EndAppSession + Clone>(
    store: &SqliteWorkflowStore,
    queues: &SpaceQueues,
    machines: &E,
    space_id: &str,
    max_wait: Duration,
    for_a_run: bool,
) -> Result<PutAway, OrchestratorError> {
    let hold = loop {
        match queues.hold_alone(space_id, max_wait).await {
            Ok(hold) => break hold,
            // The daily move of app data has the Space, and the run waits for it (DS-R260).
            Err(_) if for_a_run && store.space_moves.is_moving(space_id) => {}
            Err(_) => {
                return Err(OrchestratorError::AgentRunning {
                    workspace_id: space_id.to_string(),
                    session_id: String::new(),
                    run_id: "unknown".to_string(),
                })
            }
        }
    };
    let Some(live) = store.live_session_on_workspace(space_id)? else {
        return Ok(PutAway::Free(hold));
    };
    if live.origin != "app" || (!for_a_run && store.session_has_live_run(&live.session_id)?) {
        return Ok(PutAway::Working(live));
    }
    // In its own task, which owns the hold: a caller that goes away leaves neither a machine
    // half ended nor the Space free while it still is there.
    let (machines, session_id) = (machines.clone(), live.session_id.clone());
    let space = space_id.to_string();
    let ending = tokio::spawn(async move {
        let ended = machines.end(session_id, space).await;
        (ended, hold)
    });
    match ending.await {
        Ok((Ok(()), hold)) => Ok(PutAway::Free(hold)),
        Ok((Err(e), _)) => {
            tracing::error!("app session '{}' not ended: {e}", live.session_id);
            Ok(PutAway::Stuck(live))
        }
        Err(e) => {
            tracing::error!("app session '{}' not ended: {e}", live.session_id);
            Ok(PutAway::Stuck(live))
        }
    }
}

/// What a run start gets from [`hold_space_for_run_start`].
pub enum RunHold {
    /// Go on. Keep the guard until the run's session row exists; `None` when a run's machine is
    /// live (nothing to end).
    Free(Option<RunStartGuard>),
    /// The app's machine could not be ended: the run must not start a second machine on the
    /// same files. Answer this refusal.
    Stuck(OrchestratorError),
}

/// A run is about to start in `space_id` (AP-R25): [`put_app_away`], then the turn is given
/// back and the line stays blocked. Waiting calls start after the guard drops and find the
/// run's session. `Err` when a call did not finish in [`RUN_START_WAIT`]: the run start answers
/// busy as it would for a live run.
pub async fn hold_space_for_run_start(
    store: &SqliteWorkflowStore,
    manager: &SessionManager,
    space_id: &str,
) -> Result<RunHold, OrchestratorError> {
    // A live run's machine: no app session can be there, and a call inside it must not delay
    // a steer or a queued message. The run start goes on as it does today.
    if store
        .live_session_on_workspace(space_id)?
        .is_some_and(|live| live.origin != "app")
    {
        return Ok(RunHold::Free(None));
    }
    let machines = Machines {
        manager: manager.clone(),
        layout: crate::manager::drive9_layout(),
    };
    let away = put_app_away(store, queues(), &machines, space_id, RUN_START_WAIT, true).await?;
    Ok(match away {
        PutAway::Free(hold) => RunHold::Free(Some(hold.into_run_start())),
        PutAway::Working(_) => RunHold::Free(None),
        PutAway::Stuck(live) => RunHold::Stuck(OrchestratorError::AgentRunning {
            workspace_id: space_id.to_string(),
            run_id: store
                .find_run_id_for_session(&live.session_id)?
                .unwrap_or_else(|| "unknown".to_string()),
            session_id: live.session_id,
        }),
    })
}

/// Made-up app machines for the tests of what puts one away.
#[cfg(test)]
pub(crate) mod made_up {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use crate::error::OrchestratorError;
    use crate::page_data::turn::EndAppSession;

    type OnEnd = dyn Fn(&str) -> Result<(), OrchestratorError> + Send + Sync;

    #[derive(Clone)]
    pub(crate) struct Machines {
        pub ended: Arc<Mutex<Vec<String>>>,
        /// How long an end takes.
        pub takes: Duration,
        on_end: Arc<OnEnd>,
    }

    impl Machines {
        pub(crate) fn new(
            on_end: impl Fn(&str) -> Result<(), OrchestratorError> + Send + Sync + 'static,
        ) -> Self {
            Self {
                ended: Arc::default(),
                takes: Duration::ZERO,
                on_end: Arc::new(on_end),
            }
        }

        /// Machines that can't be ended.
        pub(crate) fn stuck() -> Self {
            Self::new(|_| Err(OrchestratorError::StorageUnavailable))
        }

        pub(crate) fn ended(&self) -> Vec<String> {
            self.ended.lock().unwrap().clone()
        }
    }

    impl EndAppSession for Machines {
        async fn end(&self, session: String, _space: String) -> Result<(), OrchestratorError> {
            tokio::time::sleep(self.takes).await;
            (self.on_end)(&session)?;
            self.ended.lock().unwrap().push(session);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::made_up::Machines as MadeUp;
    use super::*;
    use crate::session::ObservedState;
    use std::sync::Arc;

    #[test]
    fn the_idle_limit_defaults_to_300_and_takes_a_positive_number() {
        assert_eq!(parse_idle_secs(None), 300);
        assert_eq!(parse_idle_secs(Some("")), 300);
        assert_eq!(parse_idle_secs(Some("0")), 300);
        assert_eq!(parse_idle_secs(Some("-4")), 300);
        assert_eq!(parse_idle_secs(Some("soon")), 300);
        assert_eq!(parse_idle_secs(Some(" 5 ")), 5);
    }

    fn app_session(store: &SqliteWorkflowStore, id: &str, ws: &str, updated_at: i64) {
        let _ = store.create_user_with_role("u", "u", crate::users::UserRole::Member);
        store
            .create_app_session(id, &format!("k-{id}"), &format!("vm-{id}"), ws, "u", 64)
            .unwrap();
        for state in [ObservedState::Booting, ObservedState::Running] {
            store.update_observed_state(id, state).unwrap();
        }
        set_updated(store, id, updated_at);
    }

    fn set_updated(store: &SqliteWorkflowStore, id: &str, at: i64) {
        store
            .spaces_conn()
            .unwrap()
            .execute(
                "UPDATE sessions SET updated_at = ?2, created_at = ?2 WHERE session_id = ?1",
                params![id, at],
            )
            .unwrap();
    }

    fn ids(v: Vec<IdleSession>) -> Vec<String> {
        v.into_iter().map(|s| s.session_id).collect()
    }

    const NOW: i64 = 2_000_000_000;

    #[test]
    fn only_app_sessions_with_no_run_and_no_recent_call_are_idle() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        app_session(&store, "idle", "ws-1", NOW - 600);
        app_session(&store, "fresh", "ws-2", NOW - 10);
        app_session(&store, "called", "ws-3", NOW - 600);
        app_session(&store, "has-run", "ws-4", NOW - 600);
        // A run's own session, long idle, is not an app session: this sweep never sees it.
        store
            .create_session_with_owner("run-sess", None, "vm-run", "ws-5", "default", "u")
            .unwrap();
        for state in [ObservedState::Booting, ObservedState::Running] {
            store.update_observed_state("run-sess", state).unwrap();
        }
        set_updated(&store, "run-sess", NOW - 6000);

        // "called": its newest call ended 20 s ago.
        let conn = store.spaces_conn().unwrap();
        conn.execute(
            "INSERT INTO page_app_calls (call_id, kind, page_id, version, space_id, session_id, \
             user_id, action, status, cold_start, created_at, finished_at) \
             VALUES ('pc_1', 'app_call', 'pg', 1, 'ws-3', 'called', 'u', 'add', 'ok', 0, ?1, ?2)",
            params![NOW - 25, NOW - 20],
        )
        .unwrap();
        // "has-run": a live run on the session.
        conn.execute(
            "INSERT INTO runs (run_id, state, revision, session_id) \
             VALUES ('run-1', 'RUNNING', 1, 'has-run')",
            [],
        )
        .unwrap();
        drop(conn);

        let idle = ids(store.idle_app_sessions(NOW, 300, None).unwrap());
        assert!(idle.contains(&"idle".to_string()), "{idle:?}");
        assert!(!idle.contains(&"fresh".to_string()));
        assert!(!idle.contains(&"called".to_string()));
        assert!(!idle.contains(&"run-sess".to_string()), "{idle:?}");
        assert!(!idle.contains(&"has-run".to_string()));
        // 5 s limit: the call that ended 20 s ago no longer counts, a 10 s old session does.
        let idle = ids(store.idle_app_sessions(NOW, 5, None).unwrap());
        assert!(idle.contains(&"fresh".to_string()));
        assert!(idle.contains(&"called".to_string()));
        assert!(!idle.contains(&"run-sess".to_string()));
        // `only` narrows to one.
        assert_eq!(
            ids(store.idle_app_sessions(NOW, 5, Some("fresh")).unwrap()),
            vec!["fresh".to_string()]
        );
    }

    #[test]
    fn a_running_call_keeps_the_sessions_of_its_space_from_being_idle() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        app_session(&store, "s", "ws-1", NOW - 600);
        store
            .begin_app_call(&crate::page_calls::NewCall {
                page_id: "pg",
                version: 1,
                space_id: "ws-1",
                user_id: "u",
                action: "slow",
                key: Some("k"),
                input_sha256: "h",
                input_bytes: 2,
                agent_run: None,
            })
            .unwrap();
        assert!(store.idle_app_sessions(NOW, 300, None).unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_sweep_ends_idle_app_sessions_and_skips_a_space_whose_turn_is_held() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        app_session(&store, "a", "ws-a", NOW - 600);
        app_session(&store, "b", "ws-b", NOW - 600);
        app_session(&store, "c", "ws-c", NOW - 600);
        let spaces = SpaceQueues::default();
        // A call holds ws-b; a run start holds ws-c.
        let _call = spaces.call_turn("ws-b").await.unwrap();
        let _start = spaces
            .run_start("ws-c", Duration::from_secs(1))
            .await
            .unwrap();
        let ended = std::sync::Mutex::new(Vec::new());
        let n = sweep_idle_app_sessions_with(&store, &spaces, NOW, 300, |idle| {
            ended.lock().unwrap().push(idle.session_id);
            async { Ok(()) }
        })
        .await
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(*ended.lock().unwrap(), vec!["a".to_string()]);
        // The turn is free again once the end is done: a call can take it.
        assert!(spaces.try_idle_turn("ws-a").is_some());
    }

    #[tokio::test]
    async fn a_failed_end_is_not_counted_and_the_session_is_tried_again() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        app_session(&store, "a", "ws-a", NOW - 600);
        let spaces = SpaceQueues::default();
        let n = sweep_idle_app_sessions_with(&store, &spaces, NOW, 300, |_| async {
            Err(OrchestratorError::StorageUnavailable)
        })
        .await
        .unwrap();
        assert_eq!(n, 0);
        assert_eq!(store.idle_app_sessions(NOW, 300, None).unwrap().len(), 1);
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn closing(store: &Arc<SqliteWorkflowStore>) -> MadeUp {
        let store = store.clone();
        MadeUp::new(move |id| store.update_observed_state(id, ObservedState::Terminated))
    }

    fn run_on(store: &SqliteWorkflowStore, run: &str, state: &str, session: &str) {
        store
            .spaces_conn()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, state, revision, session_id) VALUES (?1, ?2, 1, ?3)",
                params![run, state, session],
            )
            .unwrap();
    }

    #[tokio::test]
    async fn putting_away_ends_the_apps_machine_and_holds_the_space() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let queues = SpaceQueues::default();
        let machines = closing(&store);
        app_session(&store, "app", "ws-app", NOW);
        for space in ["ws-asleep", "ws-app"] {
            let away = put_app_away(&store, &queues, &machines, space, secs(1), false)
                .await
                .unwrap();
            let PutAway::Free(hold) = away else {
                panic!("{space}");
            };
            assert!(queues.try_idle_turn(space).is_none(), "{space}");
            drop(hold);
            assert!(!queues.is_held(space), "{space}");
        }
        assert_eq!(machines.ended(), ["app"]);
    }

    #[tokio::test]
    async fn a_run_or_a_machine_that_cannot_be_ended_gives_the_space_back() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let queues = SpaceQueues::default();
        let machines = closing(&store);
        store
            .create_user_with_role("u", "u", crate::users::UserRole::Member)
            .unwrap();
        store
            .create_session_with_owner("run-sess", None, "vm-run", "ws-run", "default", "u")
            .unwrap();
        let away = put_app_away(&store, &queues, &machines, "ws-run", secs(1), true)
            .await
            .unwrap();
        assert!(matches!(away, PutAway::Working(live) if live.session_id == "run-sess"));
        assert!(!queues.is_held("ws-run"));

        app_session(&store, "stuck", "ws-stuck", NOW);
        let stuck = MadeUp::stuck();
        let away = put_app_away(&store, &queues, &stuck, "ws-stuck", secs(1), false)
            .await
            .unwrap();
        assert!(matches!(away, PutAway::Stuck(live) if live.session_id == "stuck"));
        assert!(!queues.is_held("ws-stuck"));
        assert!(machines.ended().is_empty());
    }

    #[tokio::test]
    async fn only_a_run_start_ends_an_app_machine_with_a_live_run_on_it() {
        // An outside action keeps a run on the app's machine while it waits for a yes.
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let queues = SpaceQueues::default();
        let machines = closing(&store);
        app_session(&store, "app", "ws", NOW);
        run_on(&store, "sys-1", "PAUSED", "app");
        let away = put_app_away(&store, &queues, &machines, "ws", secs(1), false)
            .await
            .unwrap();
        assert!(matches!(away, PutAway::Working(_)));
        assert!(machines.ended().is_empty());
        let away = put_app_away(&store, &queues, &machines, "ws", secs(1), true)
            .await
            .unwrap();
        assert!(matches!(away, PutAway::Free(_)));
        assert_eq!(machines.ended(), ["app"]);
    }

    #[tokio::test(start_paused = true)]
    async fn putting_away_waits_for_a_running_press() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let queues = SpaceQueues::default();
        let machines = closing(&store);
        app_session(&store, "app", "ws", NOW);
        let press = queues.call_turn("ws").await.unwrap();
        // One that does not end in time: nothing is put away.
        let late = put_app_away(&store, &queues, &machines, "ws", secs(2), false).await;
        assert!(matches!(late, Err(OrchestratorError::AgentRunning { .. })));
        assert!(machines.ended().is_empty());
        let ((), away) = tokio::join!(
            async {
                tokio::time::sleep(secs(1)).await;
                assert!(machines.ended().is_empty());
                drop(press);
            },
            put_app_away(&store, &queues, &machines, "ws", secs(90), false)
        );
        assert!(matches!(away.unwrap(), PutAway::Free(_)));
        assert_eq!(machines.ended(), ["app"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_that_goes_away_leaves_the_space_held_until_the_machine_is_gone() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let queues = SpaceQueues::default();
        let mut machines = closing(&store);
        machines.takes = secs(10);
        app_session(&store, "app", "ws", NOW);
        let gone = tokio::time::timeout(
            secs(1),
            put_app_away(&store, &queues, &machines, "ws", secs(90), false),
        )
        .await;
        assert!(gone.is_err());
        assert!(queues.is_held("ws"), "the machine is still there");
        assert!(machines.ended().is_empty());
        tokio::time::sleep(secs(20)).await;
        assert_eq!(machines.ended(), ["app"]);
        assert!(!queues.is_held("ws"), "no hold for ever");
    }

    #[tokio::test(start_paused = true)]
    async fn a_writer_waits_for_a_run_start_and_then_finds_its_run() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let queues = SpaceQueues::default();
        let machines = closing(&store);
        store
            .create_user_with_role("u", "u", crate::users::UserRole::Member)
            .unwrap();
        app_session(&store, "app", "ws", NOW);
        let away = put_app_away(&store, &queues, &machines, "ws", secs(1), true)
            .await
            .unwrap();
        let PutAway::Free(hold) = away else {
            panic!("the run start gets the Space");
        };
        // As `hold_space_for_run_start` does: the run has no session row yet.
        let gate = hold.into_run_start();
        let ((), writer) = tokio::join!(
            async {
                tokio::time::sleep(secs(10)).await;
                store
                    .create_session_with_owner("run-sess", None, "vm-run", "ws", "default", "u")
                    .unwrap();
                drop(gate);
            },
            put_app_away(&store, &queues, &machines, "ws", secs(90), false)
        );
        assert!(matches!(writer.unwrap(), PutAway::Working(live) if live.session_id == "run-sess"));
        assert!(!queues.is_held("ws"));
    }

    #[tokio::test]
    async fn a_run_start_whose_app_machine_stays_is_refused() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        app_session(&store, "app", "ws-stays", NOW);
        // Nothing answers the manager: the end fails.
        let (manager, rx) = SessionManager::new(
            store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_vm, _cid| -> Box<dyn vam_core::Vmm> { unreachable!("no VM boots here") }),
        );
        drop(rx);
        let held = hold_space_for_run_start(&store, &manager, "ws-stays")
            .await
            .unwrap();
        let RunHold::Stuck(refusal) = held else {
            panic!("the run must not go on");
        };
        assert!(matches!(
            refusal,
            OrchestratorError::AgentRunning { session_id, .. } if session_id == "app"
        ));
        assert!(!queues().is_held("ws-stays"));
    }

    #[tokio::test]
    async fn shutdown_ends_every_live_app_session_after_a_running_call() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        // Fresh sessions too: the shutdown does not wait for idleness.
        app_session(&store, "a", "ws-a", NOW);
        app_session(&store, "b", "ws-b", NOW);
        app_session(&store, "gone", "ws-gone", NOW);
        store
            .update_observed_state("gone", ObservedState::Terminated)
            .unwrap();
        // A run's own session is not an app session.
        store
            .create_session_with_owner("run-sess", None, "vm-run", "ws-r", "default", "u")
            .unwrap();
        let spaces = std::sync::Arc::new(SpaceQueues::default());
        // A call holds ws-b and lets go shortly after: the shutdown waits for it.
        let call = spaces.call_turn("ws-b").await.unwrap();
        let release = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            drop(call);
        });
        let ended = std::sync::Mutex::new(Vec::new());
        let n = end_live_app_sessions_with(&store, &spaces, Duration::from_secs(5), |live| {
            ended.lock().unwrap().push(live.session_id);
            async { Ok(()) }
        })
        .await
        .unwrap();
        release.await.unwrap();
        assert_eq!(n, 2);
        let mut got = ended.into_inner().unwrap();
        got.sort();
        assert_eq!(got, vec!["a".to_string(), "b".to_string()]);
    }

    #[tokio::test]
    async fn shutdown_leaves_a_space_whose_call_outlasts_the_wait_and_counts_only_ends() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        app_session(&store, "a", "ws-a", NOW);
        app_session(&store, "b", "ws-b", NOW);
        let spaces = SpaceQueues::default();
        let _call = spaces.call_turn("ws-b").await.unwrap();
        let n = end_live_app_sessions_with(&store, &spaces, Duration::from_millis(50), |live| {
            let fail = live.session_id == "zzz";
            async move {
                if fail {
                    Err(OrchestratorError::StorageUnavailable)
                } else {
                    Ok(())
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(n, 1);
        let n = end_live_app_sessions_with(&store, &spaces, Duration::from_secs(1), |_| async {
            Err(OrchestratorError::StorageUnavailable)
        })
        .await
        .unwrap();
        assert_eq!(n, 0);
    }
}
