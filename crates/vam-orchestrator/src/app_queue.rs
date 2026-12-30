//! The per-Space turn of a page app call (AP-R17, AP-R25, AP-R26; design `pages-apps.md` 2).
//!
//! One Space has one machine and one workspace, so one thing at a time touches it from the
//! app side: a running call, an idle sweep that is ending the app session, or a run start that
//! is ending it. This module is that one turn, plus the line of calls waiting for it.
//!
//! * [`SpaceQueues::call_turn`]: a call takes the turn at once when nothing holds it and nobody
//!   waits, else it joins the line. At most [`MAX_WAITING`] wait; the next is [`Busy::Full`].
//!   The line is first in, first out. A waiter waits at most [`HEAD_WAIT`] **once it is next
//!   in line** (its wait for the call ahead of it); a waiter further back waits for the ones in
//!   front, so five slow calls in a row all run and only the sixth is refused. A waiter that
//!   gives up, or whose future is dropped, leaves the line and wakes the others.
//! * [`SpaceQueues::run_start`]: a run start in the Space lets the running call finish, then
//!   holds the Space (no waiting call takes the turn) until its guard drops. It has priority
//!   over the line. Waiting calls go on afterwards and find the run's session.
//! * [`SpaceQueues::hold_alone`]: for work that writes the Space's files or ends its app
//!   session. It holds the line like a run start and takes the turn too, so only one at a time,
//!   and never while a run is starting.
//! * [`SpaceQueues::open_turn`]: an open of an app goes last (FA-R159). It takes the turn only
//!   when nothing holds or blocks the line and nobody waits, and never takes a place in it.
//!   While it has the turn, one call more than [`MAX_WAITING`] may wait, and the front one's
//!   [`HEAD_WAIT`] begins when the open is over (FA-R160). A run start and a hold wait for it
//!   as for a call.
//! * [`SpaceQueues::try_idle_turn`]: the idle sweep takes the turn only if nobody holds it, runs
//!   or waits. It never waits, so a sweep can neither delay a call nor deadlock with one.
//!
//! Lock order. Each Space has one `std::sync::Mutex` over a small state; it is never held
//! across an `.await` and nothing else is taken while it is held (the Notify wake is the only
//! call out, and it takes no lock of ours). The map of Spaces has its own mutex, held only to
//! find or add a slot, never together with a slot's. Callers take the turn first and the
//! store's connection lock after, never the other way round: the store never calls in here.
//! A [`Turn`], an [`OpenTurn`], a [`RunStartGuard`] and a [`Hold`] release on drop, so a task that is cancelled or panics
//! cannot leave the Space held, and every wait is bounded, so the line cannot get stuck.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

/// Calls that may wait behind the running one (AP-R17).
pub const MAX_WAITING: usize = 4;
/// How long a waiter that is next in line waits for the call ahead (AP-R17).
pub const HEAD_WAIT: Duration = Duration::from_secs(15);

/// Why a call did not get the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    /// The line already holds [`MAX_WAITING`] calls.
    Full,
    /// The call was next in line for [`HEAD_WAIT`] and the Space stayed held.
    Timeout,
}

#[derive(Default)]
struct State {
    /// A call, an open, a sweep or a run start's own work holds the turn.
    busy: bool,
    /// What holds the turn is an open: calls wait behind it without their clock (FA-R160).
    open: bool,
    /// Run starts and holds on the line: no waiting call takes the turn while this is above zero.
    blocked: u32,
    /// The part of `blocked` that is run-start guards: no hold starts while this is above zero.
    run_starts: u32,
    /// The line, front first, by waiter id.
    waiting: VecDeque<u64>,
    next_id: u64,
}

struct Slot {
    state: Mutex<State>,
    /// Woken (all waiters) whenever `busy`, `blocked` or the line's front may have changed.
    changed: Notify,
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The Spaces' turns. One per node (see [`queues`]); tests make their own.
pub struct SpaceQueues {
    map: Mutex<HashMap<String, Arc<Slot>>>,
    max_waiting: usize,
    head_wait: Duration,
}

impl Default for SpaceQueues {
    fn default() -> Self {
        Self::new(MAX_WAITING, HEAD_WAIT)
    }
}

/// The node's queues.
pub fn queues() -> &'static SpaceQueues {
    static QUEUES: OnceLock<SpaceQueues> = OnceLock::new();
    QUEUES.get_or_init(SpaceQueues::default)
}

/// The turn of a Space. Dropping it gives the turn to the next waiter.
#[must_use = "the turn is released when this is dropped"]
pub struct Turn {
    slot: Arc<Slot>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.slot.lock().busy = false;
        self.slot.changed.notify_waiters();
    }
}

/// The turn of an open. Dropping it gives the turn to the next.
#[must_use = "the turn is released when this is dropped"]
pub struct OpenTurn {
    slot: Arc<Slot>,
}

impl Drop for OpenTurn {
    fn drop(&mut self) {
        let mut st = self.slot.lock();
        st.busy = false;
        st.open = false;
        drop(st);
        self.slot.changed.notify_waiters();
    }
}

/// A block on the line. Dropping it lets the waiting calls go on.
struct Block {
    slot: Arc<Slot>,
}

impl Block {
    fn new(slot: &Arc<Slot>) -> Self {
        slot.lock().blocked += 1;
        Block { slot: slot.clone() }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        let mut st = self.slot.lock();
        st.blocked = st.blocked.saturating_sub(1);
        drop(st);
        self.slot.changed.notify_waiters();
    }
}

/// A run start's hold on a Space. Dropping it lets the waiting calls and holds go on.
#[must_use = "the Space is held until this is dropped"]
pub struct RunStartGuard {
    block: Block,
}

impl RunStartGuard {
    fn new(block: Block) -> Self {
        block.slot.lock().run_starts += 1;
        RunStartGuard { block }
    }
}

impl Drop for RunStartGuard {
    fn drop(&mut self) {
        // The block drops after this and wakes the waiters.
        let mut st = self.block.slot.lock();
        st.run_starts = st.run_starts.saturating_sub(1);
    }
}

/// The Space for one alone: the turn and the block on the line. Dropping it gives both back.
#[must_use = "the Space is held until this is dropped"]
pub struct Hold {
    // In this order: the turn goes back first, while the line is still blocked.
    turn: Turn,
    block: Block,
}

impl Hold {
    /// Gives the turn back and keeps the line blocked. No other hold starts until the guard
    /// drops.
    pub fn into_run_start(self) -> RunStartGuard {
        let Hold { turn, block } = self;
        // The guard counts before the turn is free: no hold gets in between.
        let guard = RunStartGuard::new(block);
        drop(turn);
        guard
    }
}

/// A place in the line. Dropped while still queued (the call gave up, or its future was
/// cancelled), it leaves the line and wakes the others so the next can become the front.
struct Waiter<'a> {
    slot: &'a Arc<Slot>,
    id: u64,
    queued: bool,
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        if self.queued {
            self.slot.lock().waiting.retain(|w| *w != self.id);
            self.slot.changed.notify_waiters();
        }
    }
}

impl SpaceQueues {
    pub fn new(max_waiting: usize, head_wait: Duration) -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
            max_waiting,
            head_wait,
        }
    }

    fn slot(&self, space_id: &str) -> Arc<Slot> {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 1024 {
            // A slot nobody holds (no turn, no guard, no waiter) has the map as its only owner.
            map.retain(|_, s| Arc::strong_count(s) > 1);
        }
        map.entry(space_id.to_string())
            .or_insert_with(|| {
                Arc::new(Slot {
                    state: Mutex::new(State::default()),
                    changed: Notify::new(),
                })
            })
            .clone()
    }

    /// The turn for one call: at once, or after the calls ahead of it (AP-R17).
    pub async fn call_turn(&self, space_id: &str) -> Result<Turn, Busy> {
        let slot = self.slot(space_id);
        let me = {
            let mut st = slot.lock();
            if !st.busy && st.blocked == 0 && st.waiting.is_empty() {
                st.busy = true;
                return Ok(Turn { slot: slot.clone() });
            }
            // An open takes no call's place (FA-R160).
            if st.waiting.len() >= self.max_waiting + usize::from(st.open) {
                return Err(Busy::Full);
            }
            let id = st.next_id;
            st.next_id += 1;
            st.waiting.push_back(id);
            id
        };
        let mut waiter = Waiter {
            slot: &slot,
            id: me,
            queued: true,
        };
        let mut front_since: Option<Instant> = None;
        loop {
            // Created before the state is read: a wake that lands in between is not lost.
            let woken = slot.changed.notified();
            let (is_front, behind_open) = {
                let mut st = slot.lock();
                let front = st.waiting.front() == Some(&me);
                if front && !st.busy && st.blocked == 0 {
                    st.waiting.pop_front();
                    st.busy = true;
                    waiter.queued = false;
                    drop(st);
                    // The next waiter is the front now and starts its own clock.
                    slot.changed.notify_waiters();
                    return Ok(Turn { slot: slot.clone() });
                }
                (front, st.open)
            };
            if is_front && behind_open {
                // The wait for the call ahead begins when the open is over (FA-R160).
                front_since = None;
                woken.await;
            } else if is_front {
                let since = *front_since.get_or_insert_with(Instant::now);
                let left = self.head_wait.saturating_sub(since.elapsed());
                if left.is_zero() {
                    return Err(Busy::Timeout);
                }
                let _ = tokio::time::timeout(left, woken).await;
            } else {
                woken.await;
            }
        }
    }

    /// The turn for one open of an app, after all else (FA-R159): taken only when nothing
    /// holds or blocks the line and nobody waits there, and never with a place in the line. It
    /// waits until `until`, so an open can try again within the same time.
    pub async fn open_turn(&self, space_id: &str, until: Instant) -> Result<OpenTurn, Busy> {
        let slot = self.slot(space_id);
        loop {
            let woken = slot.changed.notified();
            {
                let mut st = slot.lock();
                if !st.busy && st.blocked == 0 && st.waiting.is_empty() {
                    st.busy = true;
                    st.open = true;
                    drop(st);
                    return Ok(OpenTurn { slot: slot.clone() });
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, woken).await.is_err() {
                return Err(Busy::Timeout);
            }
        }
    }

    /// Holds the Space for a run start: waits for the running call, if any, to finish (up to
    /// `max_wait`), and from then no waiting call takes the turn until the guard drops. The
    /// hold starts at once, so calls that arrive meanwhile queue behind the run start.
    pub async fn run_start(
        &self,
        space_id: &str,
        max_wait: Duration,
    ) -> Result<RunStartGuard, Busy> {
        let slot = self.slot(space_id);
        let guard = RunStartGuard::new(Block::new(&slot));
        let deadline = Instant::now() + max_wait;
        loop {
            let woken = slot.changed.notified();
            if !slot.lock().busy {
                return Ok(guard);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, woken).await.is_err() {
                // The guard drops here and the waiting calls go on.
                return Err(Busy::Timeout);
            }
        }
    }

    /// Holds the Space for one alone: blocks the line at once, as [`SpaceQueues::run_start`]
    /// does, waits (up to `max_wait`) until the turn is free and no run is starting, and takes
    /// the turn.
    ///
    /// The order: a hold is for writers and for a run start's own preparing. It goes after every
    /// [`RunStartGuard`], also one that was made from a hold with [`Hold::into_run_start`], so a
    /// writer that waited finds the run's session. A hold that still waits is no run-start
    /// guard: a run start never waits for itself, and of two run starts one gets the hold and
    /// the other waits until that one's guard drops. No cycle can form as long as whoever has a
    /// [`RunStartGuard`] never asks for a hold of the same Space.
    pub async fn hold_alone(&self, space_id: &str, max_wait: Duration) -> Result<Hold, Busy> {
        let slot = self.slot(space_id);
        // A future that is dropped here gives the block back with this.
        let block = Block::new(&slot);
        let deadline = Instant::now() + max_wait;
        loop {
            let woken = slot.changed.notified();
            {
                let mut st = slot.lock();
                if !st.busy && st.run_starts == 0 {
                    st.busy = true;
                    drop(st);
                    let turn = Turn { slot: slot.clone() };
                    return Ok(Hold { turn, block });
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, woken).await.is_err() {
                return Err(Busy::Timeout);
            }
        }
    }

    /// True while a call, an open, a sweep, a run start or a hold has the Space, or a call waits
    /// for it.
    pub fn is_held(&self, space_id: &str) -> bool {
        let slot = self.slot(space_id);
        let st = slot.lock();
        st.busy || st.blocked > 0 || !st.waiting.is_empty()
    }

    /// The turn for the idle sweep, or `None` when a call runs or waits or a run is starting:
    /// the sweep tries again at its next tick and never waits.
    pub fn try_idle_turn(&self, space_id: &str) -> Option<Turn> {
        let slot = self.slot(space_id);
        let mut st = slot.lock();
        if st.busy || st.blocked > 0 || !st.waiting.is_empty() {
            return None;
        }
        st.busy = true;
        drop(st);
        Some(Turn { slot })
    }

    /// Whether a [`Hold`] is what has the Space now: the write of a writer must happen so.
    #[cfg(test)]
    pub(crate) fn held_alone(&self, space_id: &str) -> bool {
        let slot = self.slot(space_id);
        let st = slot.lock();
        st.busy && !st.open && st.blocked > st.run_starts
    }

    #[cfg(test)]
    pub(crate) fn waiting(&self, space_id: &str) -> usize {
        self.slot(space_id).lock().waiting.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// Lets the spawned tasks run until they all wait.
    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_free_space_gives_the_turn_at_once_and_one_call_runs_at_a_time() {
        let q = SpaceQueues::default();
        let t = q.call_turn("sp").await.unwrap();
        assert!(q.try_idle_turn("sp").is_none());
        // Another Space is independent.
        assert!(q.try_idle_turn("other").is_some());
        drop(t);
        assert!(q.try_idle_turn("sp").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn four_wait_in_order_and_the_next_is_refused_as_full() {
        let q = Arc::new(SpaceQueues::default());
        let running = q.call_turn("sp").await.unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut tasks = Vec::new();
        for i in 0..MAX_WAITING {
            let (q, order) = (q.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let turn = q.call_turn("sp").await.unwrap();
                order.lock().unwrap().push(i);
                // Holding the turn for a moment: nobody else may run meanwhile.
                tokio::time::sleep(secs(1)).await;
                drop(turn);
            }));
            settle().await;
        }
        assert_eq!(q.waiting("sp"), MAX_WAITING);
        // The fifth waiter is refused without waiting.
        assert_eq!(q.call_turn("sp").await.err(), Some(Busy::Full));
        assert_eq!(q.waiting("sp"), MAX_WAITING);
        drop(running);
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3]);
        assert_eq!(q.waiting("sp"), 0);
        assert!(q.try_idle_turn("sp").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn five_slow_calls_in_a_row_all_run_because_each_wait_is_for_the_call_ahead() {
        // The busy scenario: one runs 4 s, four wait; the last starts 16 s in, past one
        // 15 s wait, and still runs.
        let q = Arc::new(SpaceQueues::default());
        let started = Instant::now();
        let mut tasks = Vec::new();
        for _ in 0..5 {
            let q = q.clone();
            tasks.push(tokio::spawn(async move {
                let turn = q.call_turn("sp").await.expect("every one of the five runs");
                tokio::time::sleep(secs(4)).await;
                drop(turn);
            }));
            settle().await;
        }
        let sixth = q.call_turn("sp").await;
        assert_eq!(sixth.err(), Some(Busy::Full));
        for t in tasks {
            t.await.unwrap();
        }
        assert!(started.elapsed() >= secs(20));
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiter_next_in_line_gives_up_after_fifteen_seconds_and_the_next_takes_over() {
        let q = Arc::new(SpaceQueues::default());
        let long = q.call_turn("sp").await.unwrap();
        let first = {
            let q = q.clone();
            tokio::spawn(async move { q.call_turn("sp").await.err() })
        };
        settle().await;
        let second = {
            let q = q.clone();
            tokio::spawn(async move { q.call_turn("sp").await.err() })
        };
        settle().await;
        // The first waiter was next in line for 15 s: it is refused, and leaves the line.
        assert_eq!(first.await.unwrap(), Some(Busy::Timeout));
        assert_eq!(q.waiting("sp"), 1);
        // The second is now the front and gets its own 15 s; the turn comes free before.
        tokio::time::sleep(secs(5)).await;
        drop(long);
        assert_eq!(second.await.unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiter_that_is_cancelled_leaves_the_line_and_the_queue_is_not_stuck() {
        let q = Arc::new(SpaceQueues::default());
        let running = q.call_turn("sp").await.unwrap();
        let gone = {
            let q = q.clone();
            tokio::spawn(async move {
                let _turn = q.call_turn("sp").await;
            })
        };
        settle().await;
        let next = {
            let q = q.clone();
            tokio::spawn(async move { q.call_turn("sp").await.map(|_| ()).err() })
        };
        settle().await;
        assert_eq!(q.waiting("sp"), 2);
        // The client of the front waiter hangs up.
        gone.abort();
        let _ = gone.await;
        settle().await;
        assert_eq!(q.waiting("sp"), 1);
        drop(running);
        assert_eq!(next.await.unwrap(), None);
        assert!(q.try_idle_turn("sp").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_task_that_panics_while_holding_the_turn_frees_it() {
        let q = Arc::new(SpaceQueues::default());
        let t = {
            let q = q.clone();
            tokio::spawn(async move {
                let _turn = q.call_turn("sp").await.unwrap();
                panic!("handler task failed");
            })
        };
        assert!(t.await.is_err());
        assert!(q.call_turn("sp").await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_start_waits_for_the_running_call_then_holds_the_space_ahead_of_the_line() {
        let q = Arc::new(SpaceQueues::default());
        let running = q.call_turn("sp").await.unwrap();
        let waiting_call = {
            let q = q.clone();
            tokio::spawn(async move { q.call_turn("sp").await.map(|_| ()).err() })
        };
        settle().await;
        let start = {
            let q = q.clone();
            tokio::spawn(async move { q.run_start("sp", secs(60)).await })
        };
        settle().await;
        // Neither has the turn while the call runs.
        assert!(!start.is_finished());
        drop(running);
        let guard = start.await.unwrap().expect("the run start gets the Space");
        settle().await;
        // The waiting call did not jump in: the run start holds the Space.
        assert!(!waiting_call.is_finished());
        assert!(q.try_idle_turn("sp").is_none());
        drop(guard);
        assert_eq!(waiting_call.await.unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn two_holds_go_one_after_the_other_before_the_waiting_calls() {
        let q = Arc::new(SpaceQueues::default());
        let running = q.call_turn("sp").await.unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut tasks = Vec::new();
        for i in 0..MAX_WAITING {
            let (q, order) = (q.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let _turn = q.call_turn("sp").await.unwrap();
                order.lock().unwrap().push(format!("call {i}"));
            }));
            settle().await;
        }
        for _ in 0..2 {
            let (q, order) = (q.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let hold = q.hold_alone("sp", secs(60)).await.unwrap();
                order.lock().unwrap().push("hold in".to_string());
                tokio::time::sleep(secs(1)).await;
                order.lock().unwrap().push("hold out".to_string());
                drop(hold);
            }));
            settle().await;
        }
        assert!(order.lock().unwrap().is_empty());
        drop(running);
        for t in tasks {
            t.await.unwrap();
        }
        let order = order.lock().unwrap();
        assert_eq!(order[..4], ["hold in", "hold out", "hold in", "hold out"]);
        assert_eq!(order[4..], ["call 0", "call 1", "call 2", "call 3"]);
        assert!(!q.is_held("sp"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_start_waits_for_a_hold_and_a_hold_made_a_run_start_keeps_the_line() {
        let q = Arc::new(SpaceQueues::default());
        let hold = q.hold_alone("sp", secs(1)).await.unwrap();
        assert!(q.is_held("sp"));
        assert!(q.try_idle_turn("sp").is_none());
        let start = {
            let q = q.clone();
            tokio::spawn(async move { q.run_start("sp", secs(60)).await })
        };
        settle().await;
        assert!(!start.is_finished());
        let guard = hold.into_run_start();
        let other = start.await.unwrap().expect("the turn is free again");
        drop(other);
        // The line stays blocked for the run start the hold became.
        let call = {
            let q = q.clone();
            tokio::spawn(async move { q.call_turn("sp").await.map(|_| ()).err() })
        };
        settle().await;
        assert!(!call.is_finished());
        drop(guard);
        assert_eq!(call.await.unwrap(), None);
    }

    /// A hold on its way, and the order it came to.
    fn spawn_hold(
        q: &Arc<SpaceQueues>,
        max_wait: Duration,
    ) -> tokio::task::JoinHandle<Result<Hold, Busy>> {
        let q = q.clone();
        tokio::spawn(async move { q.hold_alone("sp", max_wait).await })
    }

    #[tokio::test(start_paused = true)]
    async fn a_hold_waits_for_every_run_start_guard() {
        let q = Arc::new(SpaceQueues::default());
        // A guard made from a hold, as a run start has it until its session exists.
        let guard = q.hold_alone("sp", secs(1)).await.unwrap().into_run_start();
        let writer = spawn_hold(&q, secs(60));
        settle().await;
        assert!(!writer.is_finished(), "the run is still starting");
        drop(guard);
        let hold = writer.await.unwrap().expect("after the run start");
        assert!(q.held_alone("sp"));
        drop(hold);
        // And one from `run_start`.
        let guard = q.run_start("sp", secs(1)).await.unwrap();
        assert!(!q.held_alone("sp"));
        let writer = spawn_hold(&q, secs(60));
        settle().await;
        assert!(!writer.is_finished());
        drop(guard);
        drop(writer.await.unwrap().expect("after the run start"));
        assert!(!q.is_held("sp"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_hold_that_gives_up_behind_a_run_start_leaves_nothing_behind() {
        let q = Arc::new(SpaceQueues::default());
        let guard = q.hold_alone("sp", secs(1)).await.unwrap().into_run_start();
        assert_eq!(q.hold_alone("sp", secs(5)).await.err(), Some(Busy::Timeout));
        drop(guard);
        assert!(!q.is_held("sp"));
    }

    #[tokio::test(start_paused = true)]
    async fn two_run_starts_and_a_writer_go_one_after_the_other() {
        let q = Arc::new(SpaceQueues::default());
        // All three wait behind a press, each with its own block on the line.
        let press = q.call_turn("sp").await.unwrap();
        let first = spawn_hold(&q, secs(60));
        settle().await;
        let second = spawn_hold(&q, secs(60));
        let writer = spawn_hold(&q, secs(60));
        settle().await;
        drop(press);
        settle().await;
        // One of them gets the hold: none waits for its own block or for the others'.
        let mut waiting = vec![first, second, writer];
        for left in [2, 1, 0] {
            let done = waiting
                .iter()
                .position(|t| t.is_finished())
                .expect("one goes");
            let hold = waiting.swap_remove(done).await.unwrap().unwrap();
            // It is a run start now: the others wait until its guard drops.
            let guard = hold.into_run_start();
            settle().await;
            assert_eq!(waiting.len(), left);
            assert!(waiting.iter().all(|t| !t.is_finished()), "{left}");
            drop(guard);
            settle().await;
        }
        assert!(!q.is_held("sp"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_hold_that_times_out_or_is_dropped_frees_the_line() {
        let q = Arc::new(SpaceQueues::default());
        let running = q.call_turn("sp").await.unwrap();
        let waiting_call = {
            let q = q.clone();
            tokio::spawn(async move { q.call_turn("sp").await.map(|_| ()).err() })
        };
        settle().await;
        assert_eq!(q.hold_alone("sp", secs(5)).await.err(), Some(Busy::Timeout));
        // A caller that goes away while it waits for the turn.
        let gone = {
            let q = q.clone();
            tokio::spawn(async move {
                let _hold = q.hold_alone("sp", secs(60)).await;
            })
        };
        settle().await;
        gone.abort();
        let _ = gone.await;
        drop(running);
        assert_eq!(waiting_call.await.unwrap(), None);
        // A holder that is cancelled gives back the turn and the block.
        let holder = {
            let q = q.clone();
            tokio::spawn(async move {
                let _hold = q.hold_alone("sp", secs(1)).await.unwrap();
                std::future::pending::<()>().await;
            })
        };
        settle().await;
        assert!(q.is_held("sp"));
        holder.abort();
        let _ = holder.await;
        assert!(!q.is_held("sp"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_start_that_cannot_get_the_space_in_time_lets_the_line_go_on() {
        let q = Arc::new(SpaceQueues::default());
        let running = q.call_turn("sp").await.unwrap();
        let waiting_call = {
            let q = q.clone();
            tokio::spawn(async move { q.call_turn("sp").await.map(|_| ()).err() })
        };
        settle().await;
        let refused = q.run_start("sp", secs(5)).await.err();
        assert_eq!(refused, Some(Busy::Timeout));
        drop(running);
        assert_eq!(waiting_call.await.unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_idle_sweep_never_waits_and_never_takes_a_busy_space() {
        let q = SpaceQueues::default();
        let turn = q.try_idle_turn("sp").expect("a free Space");
        // A call that arrives while the sweep ends the session waits for it.
        let q = Arc::new(q);
        let call = {
            let q = q.clone();
            tokio::spawn(async move { q.call_turn("sp").await.map(|_| ()).err() })
        };
        settle().await;
        assert!(!call.is_finished());
        assert!(q.try_idle_turn("sp").is_none());
        drop(turn);
        assert_eq!(call.await.unwrap(), None);
        // A run start in progress also keeps the sweep out.
        let q2 = SpaceQueues::default();
        let guard = q2.run_start("sp", secs(1)).await.unwrap();
        assert!(q2.try_idle_turn("sp").is_none());
        drop(guard);
        assert!(q2.try_idle_turn("sp").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn two_calls_never_hold_the_turn_together() {
        let q = Arc::new(SpaceQueues::default());
        let inside = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let max = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..5 {
            let (q, inside, max) = (q.clone(), inside.clone(), max.clone());
            tasks.push(tokio::spawn(async move {
                let turn = q.call_turn("sp").await.unwrap();
                let now = inside.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                max.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(secs(1)).await;
                inside.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                drop(turn);
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(max.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// The turn of an open that waits at most as long as a call does.
    fn spawn_open(q: &Arc<SpaceQueues>) -> tokio::task::JoinHandle<Result<OpenTurn, Busy>> {
        let q = q.clone();
        tokio::spawn(async move { q.open_turn("sp", Instant::now() + HEAD_WAIT).await })
    }

    /// A press that takes `takes`, and notes its name when it has the turn.
    fn spawn_press(
        q: &Arc<SpaceQueues>,
        order: &Arc<Mutex<Vec<String>>>,
        name: &str,
        takes: Duration,
    ) -> tokio::task::JoinHandle<Result<(), Busy>> {
        let (q, order, name) = (q.clone(), order.clone(), name.to_string());
        tokio::spawn(async move {
            let _turn = q.call_turn("sp").await?;
            order.lock().unwrap().push(name);
            tokio::time::sleep(takes).await;
            Ok(())
        })
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_goes_after_four_waiting_presses_and_takes_none_of_their_places() {
        let q = Arc::new(SpaceQueues::default());
        let running = q.call_turn("sp").await.unwrap();
        let open = spawn_open(&q);
        settle().await;
        assert_eq!(q.waiting("sp"), 0, "an open is not in the line");
        let order = Arc::new(Mutex::new(Vec::new()));
        let presses: Vec<_> = (0..MAX_WAITING)
            .map(|i| spawn_press(&q, &order, &format!("press {i}"), secs(1)))
            .collect();
        settle().await;
        assert_eq!(q.waiting("sp"), MAX_WAITING, "all four have a place");
        drop(running);
        let turn = open.await.unwrap().expect("after the four");
        assert_eq!(order.lock().unwrap().len(), MAX_WAITING);
        for t in presses {
            t.await.unwrap().unwrap();
        }
        drop(turn);
        assert!(!q.is_held("sp"));
    }

    #[tokio::test(start_paused = true)]
    async fn five_presses_wait_behind_an_open_of_forty_seconds_and_all_run() {
        let q = Arc::new(SpaceQueues::default());
        let open = q.open_turn("sp", Instant::now()).await.expect("free");
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut presses = Vec::new();
        for i in 0..=MAX_WAITING {
            presses.push(spawn_press(&q, &order, &format!("press {i}"), secs(1)));
            settle().await;
        }
        assert_eq!(q.waiting("sp"), MAX_WAITING + 1);
        assert_eq!(q.call_turn("sp").await.err(), Some(Busy::Full), "a sixth");
        // Longer than a press waits: its clock has not begun.
        tokio::time::sleep(secs(40)).await;
        assert_eq!(q.waiting("sp"), MAX_WAITING + 1);
        drop(open);
        for t in presses {
            t.await.unwrap().expect("none ran out of time");
        }
        assert_eq!(
            *order.lock().unwrap(),
            ["press 0", "press 1", "press 2", "press 3", "press 4"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn without_an_open_the_line_holds_four_again() {
        let q = Arc::new(SpaceQueues::default());
        drop(q.open_turn("sp", Instant::now()).await.unwrap());
        let running = q.call_turn("sp").await.unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        for i in 0..MAX_WAITING {
            spawn_press(&q, &order, &format!("press {i}"), secs(1));
        }
        settle().await;
        assert_eq!(q.call_turn("sp").await.err(), Some(Busy::Full));
        drop(running);
    }

    #[tokio::test(start_paused = true)]
    async fn a_press_behind_a_slow_press_after_an_open_has_fifteen_seconds_from_its_start() {
        let q = Arc::new(SpaceQueues::default());
        let open = q.open_turn("sp", Instant::now()).await.unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let slow = spawn_press(&q, &order, "slow", secs(20));
        settle().await;
        let behind = spawn_press(&q, &order, "behind", secs(1));
        settle().await;
        tokio::time::sleep(secs(40)).await;
        let over = Instant::now();
        drop(open);
        assert_eq!(behind.await.unwrap(), Err(Busy::Timeout));
        assert_eq!(over.elapsed().as_secs(), HEAD_WAIT.as_secs());
        slow.await.unwrap().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_gives_up_at_its_time_behind_a_long_press() {
        let q = Arc::new(SpaceQueues::default());
        let _long = q.call_turn("sp").await.unwrap();
        let started = Instant::now();
        let refused = q.open_turn("sp", started + HEAD_WAIT).await.err();
        assert_eq!(refused, Some(Busy::Timeout));
        assert_eq!(started.elapsed().as_secs(), HEAD_WAIT.as_secs());
        assert_eq!(q.waiting("sp"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn two_opens_go_one_after_the_other() {
        let q = Arc::new(SpaceQueues::default());
        let running = q.call_turn("sp").await.unwrap();
        let mut opens = [spawn_open(&q), spawn_open(&q)].into_iter();
        let (a, b) = (opens.next().unwrap(), opens.next().unwrap());
        settle().await;
        drop(running);
        settle().await;
        assert!(a.is_finished() != b.is_finished(), "one has the turn");
        let (first, second) = if a.is_finished() { (a, b) } else { (b, a) };
        let turn = first.await.unwrap().unwrap();
        assert!(!second.is_finished());
        drop(turn);
        drop(second.await.unwrap().expect("after the first"));
        assert!(!q.is_held("sp"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_start_waits_for_an_open_and_goes_before_all_that_wait() {
        let q = Arc::new(SpaceQueues::default());
        let open = q.open_turn("sp", Instant::now()).await.unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let next_open = spawn_open(&q);
        let press = spawn_press(&q, &order, "press", secs(1));
        settle().await;
        let start = {
            let q = q.clone();
            tokio::spawn(async move { q.run_start("sp", secs(60)).await })
        };
        let hold = spawn_hold(&q, secs(60));
        settle().await;
        assert!(!start.is_finished() && !hold.is_finished(), "the open runs");
        drop(open);
        let guard = start.await.unwrap().expect("after the open");
        settle().await;
        assert!(!press.is_finished() && !next_open.is_finished());
        assert!(!hold.is_finished(), "the run is starting");
        drop(guard);
        drop(hold.await.unwrap().expect("after the run start"));
        press.await.unwrap().unwrap();
        drop(next_open.await.unwrap().expect("last"));
        assert!(!q.is_held("sp"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_hold_waits_for_an_open_and_is_not_taken_for_one() {
        let q = Arc::new(SpaceQueues::default());
        let open = q.open_turn("sp", Instant::now()).await.unwrap();
        assert!(q.is_held("sp"));
        assert!(q.try_idle_turn("sp").is_none());
        let writer = spawn_hold(&q, secs(60));
        settle().await;
        assert!(!writer.is_finished());
        assert!(!q.held_alone("sp"), "an open has the turn");
        drop(open);
        let hold = writer.await.unwrap().expect("after the open");
        assert!(q.held_alone("sp"));
        drop(hold);
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_that_is_dropped_gives_everything_back() {
        let q = Arc::new(SpaceQueues::default());
        // While it waits for its turn.
        let running = q.call_turn("sp").await.unwrap();
        let waiting = spawn_open(&q);
        settle().await;
        waiting.abort();
        let _ = waiting.await;
        drop(running);
        assert!(!q.is_held("sp"));
        // While it has the turn: the press behind it goes on.
        let holder = {
            let q = q.clone();
            tokio::spawn(async move {
                let _open = q.open_turn("sp", Instant::now()).await.unwrap();
                std::future::pending::<()>().await;
            })
        };
        settle().await;
        let order = Arc::new(Mutex::new(Vec::new()));
        let press = spawn_press(&q, &order, "press", secs(1));
        settle().await;
        assert!(!press.is_finished());
        holder.abort();
        let _ = holder.await;
        press.await.unwrap().unwrap();
        assert!(!q.is_held("sp"));
    }
}
