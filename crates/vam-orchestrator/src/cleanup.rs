//! The daily clean-up: old versions of app data, copies from before the move, pieces nothing uses,
//! and the last traces of data that somebody deleted.
//!
//! Two rules carry it. Nothing is removed because of a date alone: days are counted by VAM itself
//! ([`clock`]). And nothing is removed because something is missing: deleted data is known by its
//! mark in `data_removals`, never by a row that isn't there (DS-R412).
//!
//! It logs no file name, no folder and no byte of app data (DS-R411).
//!
//! Spec: `spec/features/data-sets/4-cleanup.md`.

pub mod clock;
mod copies;
mod evidence;
mod items;
mod leftovers;
mod moved;
pub mod pieces;
mod thinning;

#[cfg(test)]
pub(crate) mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use tokio::time::Instant;
use vam_storage::Drive9Layout;

use crate::app_queue::{SpaceQueues, Turn};
use crate::data_sets::removals::Removal;
use crate::data_sets::{histories, now_ms, DataSet, Reason, State, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::page_data::turn::hold_if_free;
use crate::workflow::SqliteWorkflowStore;
use clock::{Clocks, Counted, DAY_MS};

pub(crate) use copies::{folders_of, write_list};
pub(crate) use pieces::note_lists;

/// How long most things wait: 30 counted days (DS-R405).
const WAIT_MS: i64 = 30 * DAY_MS;
/// How often VAM counts time and looks for a history over the size limit.
const COUNT_EVERY: Duration = Duration::from_secs(60);
/// How long after its start vamd looks for the first time.
const FIRST_LOOK: Duration = Duration::from_secs(10);
/// How often a workspace that was in use, or a pass that failed, is tried again (DS-R414).
const RETRY_EVERY: Duration = Duration::from_secs(3600);

/// The setting of the size limit per history (DS-R415).
pub const MAX_BYTES_ENV: &str = "VAMD_APP_DATA_HISTORY_MAX_BYTES";
const DEFAULT_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const LEAST_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// What the events of the clean-up are written on: no run did it.
const NODE: &str = "node";

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(clock::SCHEMA)?;
    connection.execute_batch(thinning::SCHEMA)?;
    connection.execute_batch(items::SCHEMA)?;
    Ok(())
}

/// The size limit per history from its setting, and whether the setting was refused.
fn max_bytes_of(setting: Option<&str>) -> (u64, bool) {
    let Some(setting) = setting else {
        return (DEFAULT_MAX_BYTES, false);
    };
    match setting.trim().parse::<u64>() {
        Ok(bytes) if bytes >= LEAST_MAX_BYTES => (bytes, false),
        _ => (DEFAULT_MAX_BYTES, true),
    }
}

/// Reads the size limit per history (DS-R415).
pub fn max_bytes() -> u64 {
    let (bytes, refused) = max_bytes_of(std::env::var(MAX_BYTES_ENV).ok().as_deref());
    if refused {
        tracing::warn!(
            "{MAX_BYTES_ENV} is not a whole number of at least {LEAST_MAX_BYTES}; \
             the limit is {DEFAULT_MAX_BYTES} bytes"
        );
    }
    bytes
}

/// What a pass has just done, for a test that watches or kills it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// A history was noted and thinned.
    Thinned,
    /// The own place of a deleted app is gone.
    PlaceRemoved,
    /// The pieces of the lists that will go are noted, on disk.
    Noted,
    /// A list that replaces another one is on disk with its pieces.
    Replaced,
    /// HEAD and its list are forced to disk.
    HeadOnDisk,
    /// The newest snapshot row names HEAD.
    SnapshotPointed,
    ListRemoved,
    ImageRemoved,
    DiskCopyRemoved,
    AsideRemoved,
    KeptRemoved,
    CachedFileRemoved,
    PieceRemoved,
    MarkRemoved,
    /// The pass is noted as finished.
    Finished,
}

impl Step {
    pub const ALL: [Step; 15] = [
        Step::Thinned,
        Step::PlaceRemoved,
        Step::Noted,
        Step::Replaced,
        Step::HeadOnDisk,
        Step::SnapshotPointed,
        Step::ListRemoved,
        Step::ImageRemoved,
        Step::DiskCopyRemoved,
        Step::AsideRemoved,
        Step::KeptRemoved,
        Step::CachedFileRemoved,
        Step::PieceRemoved,
        Step::MarkRemoved,
        Step::Finished,
    ];
}

/// Where the clean-up looks beside the store and the workspaces.
#[derive(Debug, Clone)]
pub struct Places {
    /// The telemetry files, of every tenant.
    pub spool: PathBuf,
    /// The snapshots made through the API.
    pub snapshots: PathBuf,
}

impl Places {
    pub fn in_node(spool: &std::path::Path) -> Self {
        Self {
            spool: spool.to_path_buf(),
            snapshots: crate::manager::snapshot_root(),
        }
    }
}

/// What a pass removed and what it kept, in numbers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// Thing to number.
    pub removed: BTreeMap<&'static str, u64>,
    /// Reason to number of things that stay for now.
    pub kept: BTreeMap<&'static str, u64>,
    /// Bytes of pieces, cached files, disk images and disk copies.
    pub bytes: u64,
    /// Workspaces in use, to be tried again every hour.
    pub in_use: BTreeSet<String>,
}

impl Cleaned {
    fn removed(&mut self, what: &'static str, n: u64) {
        if n > 0 {
            *self.removed.entry(what).or_default() += n;
        }
    }

    fn kept(&mut self, why: &'static str) {
        *self.kept.entry(why).or_default() += 1;
    }
}

/// One pass, or one try at what a pass left.
pub struct Cleaner<'a> {
    pub store: &'a Arc<SqliteWorkflowStore>,
    pub layout: &'a Drive9Layout,
    pub queues: &'a SpaceQueues,
    pub places: &'a Places,
    pub max_bytes: u64,
    pub counted: Counted,
    /// Today's date, UTC, milliseconds.
    pub date_ms: i64,
    pub watch: &'a dyn Fn(Step),
}

impl Cleaner<'_> {
    /// Cleans the whole node (DS-R406 to R411). It blocks for as long as that takes.
    pub fn pass(&self) -> Result<Cleaned, OrchestratorError> {
        let mut done = Cleaned::default();
        if self.store.is_degraded() {
            return Ok(done);
        }
        // Every table is read before anything goes: one that can't be read ends the pass here.
        let marks = self.store.all_marks()?;
        let sets = self.store.all_data_sets()?;
        items::check(self.store)?;

        for set in &sets {
            if marks.iter().any(|m| m.page_id == set.id && !m.done) {
                done.kept("deleting");
                continue;
            }
            self.thin(set, &mut done);
        }
        // Before the workspaces: what a place held is then looked for no more.
        self.clean_places(&mut done)?;
        let mut clear = BTreeSet::new();
        for space in self.spaces(&sets, &marks)? {
            self.clean_space(&space, &mut done, &mut clear);
        }
        for step in [Self::clean_kept, Self::report_orphans, Self::clean_moves] {
            if let Err(e) = step(self, &mut done) {
                tracing::error!("a part of the clean-up failed: {e}");
                done.kept("failed");
            }
        }
        self.clean_pieces(&mut done)?;
        self.keep_marks_of_moved(&mut clear)?;
        self.remove_marks(&clear, &mut done)?;
        self.report(&done);
        self.store.note_finished_pass(self.counted.ms)?;
        (self.watch)(Step::Finished);
        Ok(done)
    }

    /// Tries the workspaces again that a pass found in use.
    pub fn retry(&self, spaces: &BTreeSet<String>) -> Result<Cleaned, OrchestratorError> {
        let mut done = Cleaned::default();
        if self.store.is_degraded() {
            return Ok(done);
        }
        self.clean_places(&mut done)?;
        let marks = self.store.all_marks()?;
        let sets = self.store.all_data_sets()?;
        for space in spaces {
            for set in sets.iter().filter(|set| &set.space_id == space) {
                if !marks.iter().any(|m| m.page_id == set.id && !m.done) {
                    self.thin(set, &mut done);
                }
            }
            // The marks go in the next pass, which looks at their pieces.
            self.clean_space(space, &mut done, &mut BTreeSet::new());
            if !self.store.links_of_space(space)?.is_empty() {
                self.clean_moved(space, &mut done)?;
            }
        }
        if done != Cleaned::default() {
            self.report(&done);
        }
        Ok(done)
    }

    fn spaces(
        &self,
        sets: &[DataSet],
        marks: &[Removal],
    ) -> Result<BTreeSet<String>, OrchestratorError> {
        let mut spaces: BTreeSet<String> = sets.iter().map(|set| set.space_id.clone()).collect();
        spaces.extend(marks.iter().map(|mark| mark.space_id.clone()));
        // What an app that moved out left there (team-apps TA-R18).
        spaces.extend(self.store.moved_from()?);
        // Of a workspace that was deleted there may be only this mark left.
        spaces.extend(self.store.deleted_spaces()?);
        for space in items::spaces(self.store)? {
            let main = crate::background::main_space_of_copy(self.store, &space);
            spaces.insert(main.unwrap_or(space));
        }
        Ok(spaces)
    }

    /// Removes the places whose app is gone (team-apps TA-R15): what a delete that was stopped
    /// left, and that of an app without data.
    fn clean_places(&self, done: &mut Cleaned) -> Result<(), OrchestratorError> {
        for place in self.store.dead_places()? {
            // Held until the place is gone: no machine starts there meanwhile.
            let Some(_held) = hold_if_free(self.store, self.layout, self.queues, &place)? else {
                done.kept("in_use");
                done.in_use.insert(place);
                continue;
            };
            let removed =
                crate::app_place::removal::remove_if_dead(self.store, self.layout, &place);
            if matches!(removed, Ok(true)) {
                (self.watch)(Step::PlaceRemoved);
            }
            if let Err(e) = removed {
                tracing::error!("the own place of a deleted app was not removed: {e}");
                done.kept("failed");
                done.in_use.insert(place);
            }
        }
        Ok(())
    }

    /// What a move left behind (team-apps TA-R7): the lists of the versions in the workspace
    /// that an app moved out of, and the folder of a move that never got its row.
    fn clean_moves(&self, done: &mut Cleaned) -> Result<(), OrchestratorError> {
        for space in self.store.moved_from()? {
            self.clean_moved(&space, done)?;
        }
        crate::app_move::remove_left_places(self.store, self.layout, false);
        Ok(())
    }

    /// The lists go while the workspace is held, so no publish there is between its list and
    /// its row.
    fn clean_moved(&self, space_id: &str, done: &mut Cleaned) -> Result<(), OrchestratorError> {
        if !crate::app_move::has_unused_lists(self.store, self.layout, space_id) {
            return Ok(());
        }
        let held = hold_if_free(self.store, self.layout, self.queues, space_id)?;
        if held.is_none() {
            done.kept("in_use");
            done.in_use.insert(space_id.to_string());
            return Ok(());
        }
        crate::app_move::remove_unused_lists(self.store, self.layout, space_id);
        Ok(())
    }

    /// The turn of the workspace that the app is in once it is had: it may have moved while this
    /// waited (team-apps TA-R8). `None` when the turn does not come.
    fn wait_for_turn_of(&self, set_id: &str, space_id: &str) -> Option<Turn> {
        let mut space = space_id.to_string();
        loop {
            let turn = self.wait_for_turn(&space)?;
            match self.store.data_set_of_page(set_id) {
                Ok(Some(now)) if now.space_id != space => space = now.space_id,
                _ => return Some(turn),
            }
        }
    }

    /// The workspace's turn for app calls, waited for like a press does (DS-R414).
    fn wait_for_turn(&self, space_id: &str) -> Option<Turn> {
        // In an app's own place it is one of those who wait, and no person (team-apps TA-R58).
        let in_place = self.store.is_app_place(space_id).ok()?;
        let turn = async {
            if in_place {
                self.queues.place_turn(space_id, None, Instant::now()).await
            } else {
                self.queues.call_turn(space_id).await
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => runtime.block_on(turn).ok(),
            Err(_) => tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .ok()?
                .block_on(turn)
                .ok(),
        }
    }

    /// Notes what a history has and removes the versions whose time has come.
    fn thin(&self, set: &DataSet, done: &mut Cleaned) {
        let Some(_turn) = self.wait_for_turn_of(&set.id, &set.space_id) else {
            done.kept("in_use");
            done.in_use.insert(set.space_id.clone());
            return;
        };
        match self.thin_with_turn(&set.id) {
            Ok(removed) => {
                done.removed("versions", removed);
                (self.watch)(Step::Thinned);
            }
            Err(reason) => {
                self.note_unreadable(&set.id, reason);
                done.kept(match reason.is_unreadable() {
                    true => "unreadable",
                    false => "failed",
                });
                if !reason.is_unreadable() {
                    done.in_use.insert(set.space_id.clone());
                }
            }
        }
    }

    fn thin_with_turn(&self, id: &str) -> Result<u64, Reason> {
        // A delete may have begun since the marks were read.
        if self.store.started_removal(id)?.is_some() {
            return Ok(0);
        }
        let mut history = histories(self.layout).open(id, HISTORY_WAIT)?;
        let versions = history.versions()?;
        let versions: Vec<_> = versions.iter().map(|v| (v.number, v.facts.at_ms)).collect();
        let notes = {
            let mut conn = self.store.pages_conn()?;
            let failed = OrchestratorError::from;
            let before = thinning::read_notes(&conn, id).map_err(failed)?;
            let notes = thinning::add_note(&before, &versions, self.counted);
            thinning::write_notes(&mut conn, id, &notes).map_err(failed)?;
            notes
        };
        let may_go = thinning::may_go(&notes, &versions, self.counted, self.date_ms);
        let by_age = history.thin_listed(self.date_ms, u64::MAX, &may_go)?;
        let by_size = history.trim(self.max_bytes, self.max_bytes / 10 * 8)?;
        Ok((by_age.removed.len() + by_size.removed.len()) as u64)
    }

    /// A history that can't be read keeps everything (DS-R413).
    fn note_unreadable(&self, id: &str, reason: Reason) {
        let reason_text = reason.as_str();
        if !reason.is_unreadable() {
            tracing::warn!(
                page = id,
                reason = reason_text,
                "app data was not cleaned up"
            );
            return;
        }
        tracing::error!(page = id, reason = reason_text, "app data can't be read");
        let noted = self
            .store
            .set_data_set_state(id, State::Unreadable, Some(reason));
        if let Err(e) = noted {
            tracing::error!(page = id, "the state of app data was not written: {e}");
        }
    }

    /// Removes the oldest versions of the histories that a save has made too big, without waiting
    /// for the next pass (DS-R416). `tried` remembers those that can't get smaller.
    pub fn trim_big(
        &self,
        tried: &mut HashMap<String, (u64, SystemTime)>,
    ) -> Result<u64, OrchestratorError> {
        if self.store.is_degraded() {
            return Ok(0);
        }
        let mut removed = 0;
        for set in self.store.all_data_sets()? {
            let Ok(meta) = std::fs::metadata(self.layout.data_set_path(&set.id)) else {
                continue;
            };
            let now = (
                meta.len(),
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            );
            if now.0 <= self.max_bytes || tried.get(&set.id) == Some(&now) {
                continue;
            }
            let Some(_turn) = self.wait_for_turn_of(&set.id, &set.space_id) else {
                continue;
            };
            if self.store.started_removal(&set.id)?.is_some() {
                continue;
            }
            let trimmed = histories(self.layout)
                .open(&set.id, HISTORY_WAIT)
                .and_then(|mut h| h.trim(self.max_bytes, self.max_bytes / 10 * 8));
            match trimmed {
                Ok(report) => {
                    let versions = report.removed.len();
                    removed += versions as u64;
                    let (page, bytes) = (&set.id, report.file_bytes);
                    tracing::info!(page, versions, bytes, "app data over its size limit");
                }
                Err(e) => self.note_unreadable(&set.id, e.into()),
            }
            if let Ok(meta) = std::fs::metadata(self.layout.data_set_path(&set.id)) {
                let after = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                tried.insert(set.id, (meta.len(), after));
            }
        }
        Ok(removed)
    }

    /// The event has numbers and reasons, and nothing that names an app's files (DS-R411).
    fn report(&self, done: &Cleaned) {
        let facts = serde_json::json!({
            "removed": done.removed,
            "bytes": done.bytes,
            "kept": done.kept,
            "workspacesInUse": done.in_use.len(),
        });
        tracing::info!(%facts, "clean-up of app data");
        self.event(crate::events::TYPE_WORKSPACE_APP_DATA_CLEANED, &facts);
    }

    fn event(&self, kind: &str, facts: &serde_json::Value) {
        if let Err(e) = self
            .store
            .append_outbox_event(NODE, kind, &facts.to_string())
        {
            tracing::error!(kind, "an event of the clean-up was not written: {e}");
        }
    }
}

/// Counts time and cleans up for as long as vamd runs.
pub async fn run(store: Arc<SqliteWorkflowStore>, layout: Drive9Layout, places: Places) {
    let max_bytes = max_bytes();
    let work = Arc::new(std::sync::Mutex::new(Work::default()));
    count(&store);
    tokio::time::sleep(FIRST_LOOK).await;
    let mut looks = tokio::time::interval(COUNT_EVERY);
    looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        looks.tick().await;
        let counter = {
            // A long pass must not stop the counting: a jump of the date would go unseen.
            let store = Arc::clone(&store);
            tokio::spawn(async move {
                let mut minutes = tokio::time::interval(COUNT_EVERY);
                loop {
                    minutes.tick().await;
                    let store = Arc::clone(&store);
                    let _ = tokio::task::spawn_blocking(move || count(&store)).await;
                }
            })
        };
        let look = {
            let (store, layout) = (Arc::clone(&store), layout.clone());
            let (places, work) = (places.clone(), Arc::clone(&work));
            tokio::task::spawn_blocking(move || {
                let mut work = work.lock().unwrap_or_else(|p| p.into_inner());
                look(&store, &layout, &places, max_bytes, &mut work);
            })
        };
        if look.await.is_err() {
            tracing::error!("the clean-up of app data stopped before its end");
        }
        counter.abort();
    }
}

/// What the clean-up remembers between two looks.
#[derive(Default)]
struct Work {
    in_use: BTreeSet<String>,
    /// When the pass, or the workspaces it left, may be tried again.
    not_before: Option<Instant>,
    tried: HashMap<String, (u64, SystemTime)>,
}

fn count(store: &SqliteWorkflowStore) -> Option<Counted> {
    if store.is_degraded() {
        return None;
    }
    store
        .count_time(&clock::SystemClocks as &dyn Clocks)
        .unwrap_or_else(|e| {
            tracing::error!("time was not counted: {e}");
            None
        })
}

fn look(
    store: &Arc<SqliteWorkflowStore>,
    layout: &Drive9Layout,
    places: &Places,
    max_bytes: u64,
    work: &mut Work,
) {
    let Some(counted) = count(store) else {
        return;
    };
    let cleaner = Cleaner {
        store,
        layout,
        queues: crate::app_queue::queues(),
        places,
        max_bytes,
        counted,
        date_ms: now_ms(),
        watch: &|_| {},
    };
    if let Err(e) = cleaner.trim_big(&mut work.tried) {
        tracing::error!("app data over its size limit: {e}");
    }
    if work.not_before.is_some_and(|at| Instant::now() < at) {
        return;
    }
    let done = match counted.pass_is_due() {
        true => cleaner.pass(),
        false if !work.in_use.is_empty() => cleaner.retry(&work.in_use),
        false => return,
    };
    work.not_before = Some(Instant::now() + RETRY_EVERY);
    match done {
        Ok(done) => work.in_use = done.in_use,
        Err(e) => tracing::error!("the clean-up of app data ended early: {e}"),
    }
}

fn sync(path: &Path) -> std::io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}
