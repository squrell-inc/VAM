//! Who may change an app's data when: the Space's turn, the check that no agent has the
//! workspace, and its write lock (DS-R316, DS-R319 to R321, DS-R344).

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{params, OptionalExtension};
use tokio::time::Instant;
use vam_storage::Drive9Layout;

use super::{Changer, Refusal, Restored, Target};
use crate::app_queue::{Hold, SpaceQueues, Turn};
use crate::data_sets::daily::{MoveGuard, CHANGE_LOCK_HOLDER};
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::data_sets::State;
use crate::error::OrchestratorError;
use crate::outside_action_confirm::SYSTEM_RUN_PREFIX;
use crate::pages::PageRow;
use crate::session::LiveSession;
use crate::workflow::SqliteWorkflowStore;

/// How long a run that is just ending may take to let go of the workspace, as for a press.
pub(crate) const LET_GO: Duration = Duration::from_secs(15);
/// How often vamd looks for a log to empty.
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// How often it tries again to finish the deletes that were cut off (DS-R340).
const FINISH_EVERY: Duration = Duration::from_secs(3600);

/// What an agent does in a workspace that is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doing {
    Running,
    Paused,
    Ending,
}

/// A workspace that an agent has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InUse {
    pub run_id: Option<String>,
    pub doing: Doing,
}

impl InUse {
    /// Why, and what to do, in plain words (DS-R344).
    pub fn text(&self) -> &'static str {
        match self.doing {
            Doing::Running => {
                "an agent is working in this workspace; wait until it has finished, or stop its \
                 run, then try again"
            }
            Doing::Paused => {
                "an agent's run in this workspace is paused; let it go on and finish, or stop \
                 that run, then try again"
            }
            Doing::Ending => {
                "an agent's run in this workspace is just ending; wait until it has finished, \
                 then try again"
            }
        }
    }
}

/// The run that has the workspace, if one does. A machine that sleeps between runs, a background
/// agent on its own copy, and an outside action that waits for a yes don't count.
pub fn in_use(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
) -> Result<Option<InUse>, OrchestratorError> {
    if let Some(live) = store.live_session_on_workspace(space_id)? {
        if live.origin != "app" {
            let run_id = store.find_run_id_for_session(&live.session_id)?;
            let doing = if crate::app_call::run_is_ending(store, &live.session_id) {
                Doing::Ending
            } else {
                match run_id.as_deref().map(|run| store.get_run_state(run)) {
                    Some(Ok(state)) => doing_of(&state),
                    _ => Doing::Running,
                }
            };
            return Ok(Some(InUse { run_id, doing }));
        }
    }
    let run: Option<(String, String)> = {
        let conn = store.pages_conn()?;
        conn.query_row(
            "SELECT run_id, state FROM runs
             WHERE space_id = ?1 AND state IN ('PENDING', 'RUNNING', 'SUSPENDING', 'PAUSED')
               AND substr(run_id, 1, length(?2)) <> ?2
             ORDER BY rowid LIMIT 1",
            params![space_id, SYSTEM_RUN_PREFIX],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    };
    if let Some((run_id, state)) = run {
        return Ok(Some(InUse {
            run_id: Some(run_id),
            doing: doing_of(&state),
        }));
    }
    let waits = match store.resume_holding_workspace(space_id)? {
        Some(run_id) => Some(run_id),
        None => store.workspace_reservation(space_id)?.map(|r| r.run_id),
    };
    if waits.is_some() {
        return Ok(Some(InUse {
            run_id: waits,
            doing: Doing::Paused,
        }));
    }
    // Its run has its end, and its files are not settled yet.
    let holder = vam_storage::read_workspace_lock_holder(layout, space_id)
        .ok()
        .flatten()
        .filter(|holder| store.session_ends.settle_pending(holder));
    if let Some(session_id) = holder {
        return Ok(Some(InUse {
            run_id: store.find_run_id_for_session(&session_id)?,
            doing: Doing::Ending,
        }));
    }
    Ok(None)
}

pub(crate) fn doing_of(state: &str) -> Doing {
    match state {
        "PAUSED" | "SUSPENDING" => Doing::Paused,
        state if crate::receipt::is_terminal(state) => Doing::Ending,
        _ => Doing::Running,
    }
}

/// The write lock of a Space, given back when this is dropped.
struct WriteLock {
    layout: Drive9Layout,
    space_id: String,
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        let (layout, space_id) = (&self.layout, &self.space_id);
        let gone = vam_storage::release_workspace_lock(layout, space_id, Some(CHANGE_LOCK_HOLDER));
        if let Err(e) = gone {
            tracing::error!(space_id, "the write lock was not given back: {e}");
        }
    }
}

/// A workspace that nobody else works in until this is dropped. The fields go in this order.
#[must_use = "the workspace is free again when this is dropped"]
pub struct Held {
    _lock: WriteLock,
    _moving: MoveGuard,
    _line: Line,
}

/// The place in the Space's line that a [`Held`] has: a call's turn, or the Space for one alone.
enum Line {
    Turn { _turn: Turn },
    Alone { _hold: Hold },
}

/// Ends the app session of a Space, as the idle sweep does: session id, Space.
pub trait EndAppSession: Send + Sync + 'static {
    fn end(
        &self,
        session_id: String,
        space_id: String,
    ) -> impl Future<Output = Result<(), OrchestratorError>> + Send;
}

/// The node's session manager as the one that ends app sessions.
#[derive(Clone)]
pub struct Machines {
    pub manager: crate::manager::SessionManager,
    pub layout: Drive9Layout,
}

impl EndAppSession for Machines {
    async fn end(&self, session_id: String, space_id: String) -> Result<(), OrchestratorError> {
        crate::app_idle::end_app_session(&self.manager, &self.layout, &session_id, &space_id).await
    }
}

/// Changes an app's data for the routes. A change goes on when its caller hangs up (DS-R321).
pub struct Changes<E> {
    pub store: Arc<SqliteWorkflowStore>,
    pub layout: Drive9Layout,
    pub queues: &'static SpaceQueues,
    pub machines: E,
}

impl<E: EndAppSession + Clone> Clone for Changes<E> {
    fn clone(&self) -> Self {
        Self {
            store: Arc::clone(&self.store),
            layout: self.layout.clone(),
            queues: self.queues,
            machines: self.machines.clone(),
        }
    }
}

impl<E: EndAppSession + Clone> Changes<E> {
    /// Goes back to version `number` of the page's data.
    pub async fn go_back(
        &self,
        page: PageRow,
        number: u64,
        who: String,
    ) -> Result<Restored, Refusal> {
        let me = self.clone();
        detached(async move {
            let page = {
                let me = me.clone();
                blocking(move || {
                    Changer::new(&me.store, &me.layout).can_go_back(&page, number)?;
                    Ok(page)
                })
                .await?
            };
            let (held, _) = me
                .hold_where(&page.page_id, &page.space_id, &who, Some(&page.page_id))
                .await?;
            blocking(move || {
                let _held = held;
                // Read again: the app may have moved while this waited (team-apps TA-R8), or
                // have been passed on, and then the caller is not its owner (TA-R204).
                let owner = page.owner_user_id;
                let page = me.store.get_page_any_owner(&page.page_id)?;
                let page = page.filter(|page| page.owner_user_id == owner);
                let page = page.ok_or(Refusal::NotFound)?;
                Changer::new(&me.store, &me.layout).go_back(&page, number, &who)
            })
            .await
        })
        .await
    }

    /// Deletes a page's data, or the page with its data. A delete that was cut off is finished,
    /// also when the page itself is gone already.
    pub async fn delete(
        &self,
        page_id: String,
        space_id: String,
        kind: RemovalKind,
        asker: Asker,
    ) -> Result<(), Refusal> {
        let me = self.clone();
        detached(async move {
            // The caller read the page before this began.
            let space_id = me.where_is(&page_id)?.unwrap_or(space_id);
            let target = {
                let (me, page_id) = (me.clone(), page_id.clone());
                let space_id = space_id.clone();
                blocking(move || {
                    crate::app_retention::removing::refuse_data_of(&me.store, &space_id)?;
                    if let Some(mark) = me.store.started_removal(&page_id)? {
                        return Ok(Target::Data {
                            folder: mark.folder,
                        });
                    }
                    match me.store.get_page_any_owner(&page_id)? {
                        Some(page) => Changer::new(&me.store, &me.layout).target(&page, kind),
                        None => Ok(Target::PageOnly),
                    }
                })
                .await?
            };
            // An app's own place goes with its app, so its machine ends first (team-apps TA-R15).
            let in_place = me.store.is_app_place(&space_id)?;
            let (held, space_id) = match target {
                // As before there was app data: also while an agent works (DS-R333).
                Target::PageOnly if !in_place => (None, space_id),
                _ => {
                    let held = me.hold_where(&page_id, &space_id, &asker.user_id, None);
                    let (held, space_id) = held.await?;
                    (Some(held), space_id)
                }
            };
            blocking(move || {
                // Its removal may have failed while this waited (DS-R444).
                crate::app_retention::removing::refuse_data_of(&me.store, &space_id)?;
                // It may have been passed on while this waited (team-apps TA-R204): an old owner
                // deletes nothing of the new one. An admin's delete of data goes on.
                if !asker.as_admin {
                    let page = me.store.get_page_any_owner(&page_id)?;
                    if page.is_some_and(|page| {
                        crate::owner::resolved_owner(&page.owner_user_id) != asker.user_id
                    }) {
                        return Err(Refusal::NotFound);
                    }
                }
                let changer = Changer::new(&me.store, &me.layout);
                match held {
                    Some(_held) => changer.delete(&page_id, kind, &asker),
                    None => changer.delete_page_only(&page_id),
                }
            })
            .await
        })
        .await
    }

    /// Waits for the Space and keeps everyone else out of it. An idle app machine is ended first.
    /// With `must_save`, a page whose last changes could not be saved then refuses (DS-R316).
    pub async fn hold(&self, space_id: &str, must_save: Option<&str>) -> Result<Held, Refusal> {
        self.hold_for(space_id, None, must_save).await
    }

    /// [`Self::hold`] that says who waits: in an app's own place each person has their own share
    /// of the line (team-apps TA-R58).
    async fn hold_for(
        &self,
        space_id: &str,
        who: Option<&str>,
        must_save: Option<&str>,
    ) -> Result<Held, Refusal> {
        if crate::app_idle::app_sessions_stopping() {
            return Err(Refusal::Busy);
        }
        let turn = if self.store.is_app_place(space_id)? {
            let who = who.map(crate::owner::resolved_owner);
            self.queues.place_turn(space_id, who, Instant::now()).await
        } else {
            self.queues.call_turn(space_id).await
        };
        let line = Line::Turn {
            _turn: turn.map_err(|_| Refusal::Busy)?,
        };
        let deadline = Instant::now() + LET_GO;
        self.hold_in(line, space_id, must_save, deadline).await
    }

    /// [`Self::hold`] for a move (team-apps TA-R6): the Space for one alone, so that what waits in
    /// its line goes after it however long the line is. The wait for the line and for a run that
    /// is just ending end together at `deadline`.
    pub(crate) async fn hold_for_move(
        &self,
        space_id: &str,
        must_save: &str,
        deadline: Instant,
    ) -> Result<Held, Refusal> {
        if crate::app_idle::app_sessions_stopping() {
            return Err(Refusal::Busy);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let hold = self.queues.hold_alone(space_id, left).await;
        let line = Line::Alone {
            _hold: hold.map_err(|_| Refusal::Busy)?,
        };
        self.hold_in(line, space_id, Some(must_save), deadline)
            .await
    }

    /// [`Self::hold`] of the workspace that the page is in once it is held: a move may have taken
    /// it elsewhere while this waited (team-apps TA-R8). Answers the workspace too.
    async fn hold_where(
        &self,
        page_id: &str,
        space_id: &str,
        who: &str,
        must_save: Option<&str>,
    ) -> Result<(Held, String), Refusal> {
        let mut space = space_id.to_string();
        loop {
            // A refusal of the workspace that the app has left says nothing about the app.
            let held = self.hold_for(&space, Some(who), must_save).await;
            match self.where_is(page_id)? {
                Some(now) if now != space => {
                    drop(held);
                    space = now;
                }
                _ => return held.map(|held| (held, space)),
            }
        }
    }

    /// The workspace that the page is in, or that its cut-off delete works in.
    fn where_is(&self, page_id: &str) -> Result<Option<String>, Refusal> {
        if let Some(page) = self.store.get_page_any_owner(page_id)? {
            return Ok(Some(page.space_id));
        }
        Ok(self.store.started_removal(page_id)?.map(|m| m.space_id))
    }

    async fn hold_in(
        &self,
        line: Line,
        space_id: &str,
        must_save: Option<&str>,
        deadline: Instant,
    ) -> Result<Held, Refusal> {
        if let Some(live) = self.settled(space_id, deadline).await? {
            if live.origin == "app" {
                let ended = self.machines.end(live.session_id, space_id.to_string());
                ended.await.map_err(|e| {
                    tracing::error!(space_id, "the app's machine could not be stopped: {e}");
                    Refusal::Busy
                })?;
                let set = must_save.map(|page| self.store.data_set_of_page(page));
                if let Some(set) = set.transpose()?.flatten() {
                    if set.state == State::NotSaved {
                        return Err(Refusal::NotSaved(known_reason(set.state_reason.as_deref())));
                    }
                }
            }
        }
        let free = || match in_use(&self.store, &self.layout, space_id)? {
            Some(in_use) => Err(Refusal::InUse(in_use)),
            None => Ok(()),
        };
        free()?;
        let moving = self
            .store
            .space_moves
            .begin_move(space_id)
            .ok_or(Refusal::Busy)?;
        crate::manager::reclaim_stale_workspace_lock_at(
            &self.store,
            &self.layout,
            space_id,
            CHANGE_LOCK_HOLDER,
        );
        vam_storage::acquire_workspace_lock(&self.layout, space_id, CHANGE_LOCK_HOLDER)
            .map_err(|_| Refusal::Busy)?;
        let lock = WriteLock {
            layout: self.layout.clone(),
            space_id: space_id.to_string(),
        };
        free()?;
        Ok(Held {
            _lock: lock,
            _moving: moving,
            _line: line,
        })
    }

    /// The live session of the Space, after a run that is just ending had its time.
    async fn settled(
        &self,
        space_id: &str,
        deadline: Instant,
    ) -> Result<Option<LiveSession>, Refusal> {
        loop {
            let ending = matches!(
                in_use(&self.store, &self.layout, space_id)?,
                Some(InUse {
                    doing: Doing::Ending,
                    ..
                })
            );
            if !ending || Instant::now() >= deadline {
                return Ok(self.store.live_session_on_workspace(space_id)?);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// The register's word for why data was not saved.
pub(crate) fn known_reason(reason: Option<&str>) -> &'static str {
    use crate::data_sets::Reason as R;
    [
        R::OverBytes,
        R::OverEntries,
        R::Timeout,
        R::ReadFailed,
        R::DiskFull,
        R::VersionMoved,
        R::FolderMissing,
    ]
    .into_iter()
    .map(R::as_str)
    .find(|word| Some(*word) == reason)
    .unwrap_or("storage_failed")
}

/// Runs work to its end, also when the caller is gone.
pub(crate) async fn detached<T: Send + 'static>(
    work: impl Future<Output = Result<T, Refusal>> + Send + 'static,
) -> Result<T, Refusal> {
    tokio::spawn(work).await.unwrap_or_else(|e| {
        tracing::error!("a change to app data stopped before its end: {e}");
        Err(Refusal::Storage)
    })
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|e| {
        tracing::error!("a change to app data stopped before its end: {e}");
        Err(Refusal::Storage)
    })
}

/// [`Changes::hold`] for work that nobody waits for: `None` when anyone is in the workspace, an
/// app's idle machine included.
pub fn hold_if_free(
    store: &Arc<SqliteWorkflowStore>,
    layout: &Drive9Layout,
    queues: &SpaceQueues,
    space_id: &str,
) -> Result<Option<Held>, OrchestratorError> {
    let Some(moving) = store.space_moves.begin_move(space_id) else {
        return Ok(None);
    };
    let Some(turn) = queues.try_idle_turn(space_id) else {
        return Ok(None);
    };
    if store.live_session_on_workspace(space_id)?.is_some()
        || in_use(store, layout, space_id)?.is_some()
    {
        return Ok(None);
    }
    let holder = CHANGE_LOCK_HOLDER;
    crate::manager::reclaim_stale_workspace_lock_at(store, layout, space_id, holder);
    if vam_storage::acquire_workspace_lock(layout, space_id, holder).is_err() {
        return Ok(None);
    }
    Ok(Some(Held {
        _lock: WriteLock {
            layout: layout.clone(),
            space_id: space_id.to_string(),
        },
        _moving: moving,
        _line: Line::Turn { _turn: turn },
    }))
}

/// Finishes every delete that was cut off, in the Spaces that are free now. A Space in use keeps
/// its app's data out of use until the next try.
pub fn finish_where_free(
    store: &Arc<SqliteWorkflowStore>,
    layout: &Drive9Layout,
    queues: &SpaceQueues,
) -> Result<(), OrchestratorError> {
    if store.is_degraded() {
        return Ok(());
    }
    let marks = store.started_removals()?.into_iter();
    let spaces: BTreeSet<String> = marks.map(|mark| mark.space_id).collect();
    for space_id in spaces {
        let Some(_held) = hold_if_free(store, layout, queues, &space_id)? else {
            continue;
        };
        super::finish_in_space(store, layout, &space_id);
    }
    Ok(())
}

/// Tries now and then to finish what was cut off and to empty the database's log, for as long as
/// vamd runs.
pub async fn run(store: Arc<SqliteWorkflowStore>, layout: Drive9Layout) {
    let mut looks = tokio::time::interval(LOOK_EVERY);
    looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // vamd has just tried, at its start.
    let mut tried = Instant::now();
    loop {
        looks.tick().await;
        let finish = tried.elapsed() >= FINISH_EVERY;
        if finish {
            tried = Instant::now();
        }
        let (store, layout) = (Arc::clone(&store), layout.clone());
        let look = tokio::task::spawn_blocking(move || {
            if finish {
                let queues = crate::app_queue::queues();
                if let Err(e) = finish_where_free(&store, &layout, queues) {
                    tracing::error!("deletes of app data that were cut off: {e}");
                }
            }
            if store.log_to_empty.load(Ordering::Relaxed) {
                store.empty_log();
            }
        });
        if look.await.is_err() {
            tracing::error!("a look at deleted app data stopped before its end");
        }
    }
}
