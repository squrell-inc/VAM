//! Sharing an app moves it into its own place (team-apps TA-R1, TA-R4 to TA-R9), and what a move
//! that was cut off left behind is removed (TA-R7).
//!
//! One transaction takes the app over (`Move::in_the_step`). Before it, the file lists of all kept
//! versions are copied into the new folder and forced to disk. So a stop at any moment leaves the
//! app whole in one place: the old one until the commit, the new one after it. Nothing is ever
//! undone. What the other place keeps goes at the next start or in the daily clean-up.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::{params, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use vam_storage::Drive9Layout;

use crate::app_place::{add_link_in, make_place_in, new_place_id, Link};
use crate::app_retention::removing::{refuse_data_of, space_is_going_in};
use crate::data_sets::moving::Mover;
use crate::data_sets::pressing::DELETING;
use crate::data_sets::starting::report_moves;
use crate::data_sets::{histories, page_folder, State, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::outside_action_confirm::SYSTEM_RUN_PREFIX;
use crate::page_calls::Reply;
use crate::page_data::turn::{
    blocking, detached, doing_of, known_reason, Changes, Doing, EndAppSession, InUse, LET_GO,
};
use crate::page_data::{Changer, Refusal};
use crate::page_publish::{delete_manifest, manifest_file_name, MANIFEST_PREFIX};
use crate::page_share::set_page_audience_in;
use crate::pages::PageRow;
use crate::workflow::SqliteWorkflowStore;

#[cfg(test)]
mod tests;

/// Marks the folder of a place until its app is in it.
const MARKER: &str = ".moving-app";
/// A list on its way into a place. A name that starts with a dot is no list.
const COPYING: &str = ".tmp-move-";

/// The moments of a move that a test can watch, or stop it at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveStep {
    /// The old workspace is held, and nothing is written yet.
    Held,
    /// One more list is in the new folder.
    Copied,
    /// All lists are forced to disk.
    Listed,
    /// The step is about to be written. `false` stands for a commit that failed.
    Commit,
    /// The step is written. `false` stands for an answer that says it may not be.
    Committed,
    /// The app is in its place. What the old workspace slept with is still on disk.
    Moved,
}

/// `false` stops the move there, as a failure or a stop of VAM would.
pub(crate) type Watch = Arc<dyn Fn(MoveStep) -> bool + Send + Sync>;

/// Makes the audience changes of one page take effect one after the other, in the order they
/// came (TA-R8). Taken before the line of any workspace.
#[derive(Debug, Default)]
pub(crate) struct AudienceOrder(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl AudienceOrder {
    async fn turn(&self, page_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
            // One that somebody holds or waits for has more than this reference.
            map.retain(|_, lock| Arc::strong_count(lock) > 1);
            Arc::clone(map.entry(page_id.to_string()).or_default())
        };
        lock.lock_owned().await
    }
}

impl<E: EndAppSession + Clone> Changes<E> {
    /// Stores who a page is shared with. A small app that is shared for the first time moves into
    /// its own place in the same step (TA-R1). Once it is there, and for `owner`, only the
    /// audience changes (TA-R10). A change that comes while a move runs takes effect after it, so
    /// the move never overwrites it (TA-R8). The change goes on when the caller hangs up.
    pub(crate) async fn share(
        &self,
        page: PageRow,
        audience: String,
        users: Vec<String>,
    ) -> Result<(), Refusal> {
        self.share_watched(page, audience, users, Arc::new(|_| true))
            .await
    }

    pub(crate) async fn share_watched(
        &self,
        page: PageRow,
        audience: String,
        users: Vec<String>,
        watch: Watch,
    ) -> Result<(), Refusal> {
        let me = self.clone();
        detached(async move {
            let deadline = Instant::now() + LET_GO;
            let _turn = me.store.audience_order.turn(&page.page_id).await;
            // Read again: this may have waited, behind a move too.
            let now = me.store.get_page_any_owner(&page.page_id)?;
            let now = now.ok_or(Refusal::NotFound)?;
            let moves = now.kind == "app"
                && audience != "owner"
                && !me.store.is_app_place(&now.space_id)?;
            if !moves {
                let owner = &now.owner_user_id;
                return match me
                    .store
                    .set_page_audience(owner, &now.page_id, &audience, &users)?
                {
                    true => Ok(()),
                    false => Err(Refusal::NotFound),
                };
            }
            let held = me
                .hold_for_move(&now.space_id, &now.page_id, deadline)
                .await;
            blocking(move || {
                // And once more: it may have been published or deleted meanwhile.
                let now = me.store.get_page_any_owner(&page.page_id)?;
                let now = now.ok_or(Refusal::NotFound)?;
                let _held = held?;
                let moving = Move {
                    store: &me.store,
                    layout: &me.layout,
                    watch: &watch,
                };
                moving.carry_out(&now, &audience, &users)
            })
            .await
        })
        .await
    }
}

/// The answer of the audience route for a move that was refused (TA-R4, TA-R5).
pub(crate) fn refused(store: &SqliteWorkflowStore, caller: &str, refusal: &Refusal) -> Reply {
    let Refusal::InUse(in_use) = refusal else {
        return refusal.reply(store, caller);
    };
    let message = "an agent is working in the app's workspace. Share it when the agent is done";
    let reply = Reply::error(409, "Aborted", "app_in_use", message);
    let run = in_use.run_id.as_ref();
    match run.filter(|run| store.require_run_owner(run, caller).is_ok()) {
        Some(run) => reply.with("runId", serde_json::json!(run)),
        None => reply,
    }
}

/// Answers the second it is called in, once that second is over. A saved file list says to the
/// second when it was made, and one made at or before the second of a move is from before it
/// (TA-R17). So the move is written in a later second than the one it names: what an agent
/// writes in the old workspace after it is never taken for data from before.
fn end_of_second() -> i64 {
    let second = crate::spaces::now();
    while crate::spaces::now() == second {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    second
}

/// One move. Its caller holds the old workspace.
struct Move<'a> {
    store: &'a SqliteWorkflowStore,
    layout: &'a Drive9Layout,
    watch: &'a Watch,
}

impl Move<'_> {
    fn reached(&self, step: MoveStep) -> Result<(), Refusal> {
        match (self.watch)(step) {
            true => Ok(()),
            false => Err(Refusal::Storage),
        }
    }

    fn carry_out(&self, page: &PageRow, audience: &str, users: &[String]) -> Result<(), Refusal> {
        self.reached(MoveStep::Held)?;
        if self.store.is_degraded() {
            return Err(Refusal::Storage);
        }
        let old = page.space_id.as_str();
        refuse_data_of(self.store, old)?;
        if self.store.started_removal(&page.page_id)?.is_some() {
            return Err(Refusal::Unavailable(DELETING));
        }
        self.store.home_of_page(page)?;
        let (folder, _) = page.path.rsplit_once('/').ok_or(Refusal::Storage)?;
        self.move_data(page)?;

        let mut kept: Vec<(i64, String)> = self
            .store
            .list_page_versions(&page.page_id)?
            .into_iter()
            .map(|version| (version.version, version.manifest_hash))
            .collect();
        kept.sort();
        let place = new_place_id();
        // Nobody knows the id, but the clean-up finds the folder: it leaves a move's one alone.
        let _filling = self
            .store
            .space_moves
            .begin_move(&place)
            .ok_or(Refusal::Busy)?;
        self.copy_lists(old, &place, &kept).map_err(|e| {
            tracing::error!(page = %page.page_id, "the published versions were not copied: {e}");
            Refusal::Storage
        })?;
        self.reached(MoveStep::Listed)?;

        let made_at = end_of_second();
        let link = Link {
            space_id: old.to_string(),
            path: folder.to_string(),
            page_id: page.page_id.clone(),
            base_version: page.current_version,
            made_at,
        };
        let slept = self.store.data_set_locks.with(old, || {
            self.write_step(page, &place, &link, &kept, audience, users)
        })?;
        if (self.watch)(MoveStep::Moved) {
            for dir in &slept {
                crate::suspend::remove_taken(dir);
            }
            forget_marker(self.layout, &place);
        }
        Ok(())
    }

    /// Takes the data out of the old workspace's saved files, as a start would, and refuses an app
    /// whose data can't be read or would stay behind (TA-R5).
    fn move_data(&self, page: &PageRow) -> Result<(), Refusal> {
        let apps = self.store.apps_in_space(&page.space_id)?;
        let app = apps.into_iter().find(|app| app.page_id == page.page_id);
        let app = app.ok_or(Refusal::Storage)?;
        let data = page_folder(self.layout, &app).map_err(|_| Refusal::Storage)?;
        let mover = Mover::new(self.store, self.layout);
        // Files behind a link are ordinary ones (DS-R215): they would not go with the app.
        if let Some(data) = data {
            let linked = mover.in_head(&page.space_id, &data);
            if linked.map_err(|_| Refusal::Storage)?.link
                && self.store.data_set_of_page(&page.page_id)?.is_none()
            {
                return Err(Refusal::Unavailable("not_moved"));
            }
        }
        let moved = mover
            .move_space(&page.space_id)
            .map_err(|reason| Refusal::NotSaved(reason.as_str()))?;
        report_moves(self.store, None, &moved.apps);
        // The move above only warns when it can't take a folder out of HEAD, and after the step
        // nothing here would try again (TA-R17, TA-R18).
        let old = page.space_id.as_str();
        let cut = self
            .store
            .data_set_locks
            .with(old, || mover.finish_cuts(old));
        cut.map_err(|reason| {
            let reason = reason.as_str();
            tracing::error!(page = %page.page_id, reason, "the old copy of the data stayed");
            Refusal::Storage
        })?;
        if let Some(set) = self.store.data_set_of_page(&page.page_id)? {
            // The last changes are not in its history, however long ago that was (TA-R5). The
            // next save that works clears this.
            if set.state == State::NotSaved {
                return Err(Refusal::NotSaved(known_reason(set.state_reason.as_deref())));
            }
            return histories(self.layout)
                .open(&page.page_id, HISTORY_WAIT)
                .and_then(|mut history| history.check_newest())
                .map(|_| ())
                .map_err(Refusal::of_history);
        }
        match Changer::new(self.store, self.layout).why_no_row(page)? {
            // It has no data.
            Refusal::NotFound => Ok(()),
            why => Err(why),
        }
    }

    /// Copies `page-<hash>` of every kept version byte for byte, reads each back against its
    /// name, and forces the files and their folders to disk. A list is never written again from
    /// its parts: it holds the old workspace's id, and its name is its checksum.
    fn copy_lists(&self, from: &str, to: &str, kept: &[(i64, String)]) -> io::Result<()> {
        let folder = self.layout.workspace_dir(to);
        fs::create_dir_all(&folder)?;
        File::create(folder.join(MARKER))?.sync_all()?;
        let lists = self.layout.manifests_dir(to);
        fs::create_dir_all(&lists)?;
        let hashes: BTreeSet<&String> = kept.iter().map(|(_, hash)| hash).collect();
        for hash in hashes {
            let name = manifest_file_name(hash);
            let bytes = read_list(&self.layout.manifest_path(from, &name), hash)?;
            let copying = lists.join(format!("{COPYING}{name}"));
            let mut file = File::create(&copying)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            let to_name = self.layout.manifest_path(to, &name);
            fs::rename(&copying, &to_name)?;
            read_list(&to_name, hash)?;
            if !(self.watch)(MoveStep::Copied) {
                return Err(io::Error::other("stopped"));
            }
        }
        for dir in [lists, folder, self.layout.workspaces_dir()] {
            File::open(dir)?.sync_all()?;
        }
        Ok(())
    }

    /// Writes the step and answers the folders of the old workspace's sleeping machines. When the
    /// database answers an error, where the page is says what happened.
    fn write_step(
        &self,
        page: &PageRow,
        place: &str,
        link: &Link,
        kept: &[(i64, String)],
        audience: &str,
        users: &[String],
    ) -> Result<Vec<PathBuf>, Refusal> {
        let written = match (self.watch)(MoveStep::Commit) {
            true => self.store.durably(|conn| {
                let tx = conn.transaction()?;
                let done = self.in_the_step(&tx, page, place, link, kept, audience, users);
                if done.is_ok() {
                    tx.commit()?;
                }
                Ok(done)
            }),
            false => Err(OrchestratorError::StorageUnavailable),
        };
        let written = match written {
            Ok(_) if !(self.watch)(MoveStep::Committed) => {
                Err(OrchestratorError::StorageUnavailable)
            }
            written => written,
        };
        written.unwrap_or_else(|e| {
            tracing::error!(page = %page.page_id, "the move of an app answered an error: {e}");
            let now = self.store.get_page_any_owner(&page.page_id)?;
            if now.is_none_or(|now| now.space_id != place) {
                return Err(Refusal::Storage);
            }
            // The app is in its place: forced to disk before anyone hears so.
            self.store.durably::<()>(|_| Ok(()))?;
            Ok(Vec::new())
        })
    }

    /// The one commit of a move (TA-R6). It looks again at all that could have changed.
    #[allow(clippy::too_many_arguments)]
    fn in_the_step(
        &self,
        tx: &Transaction<'_>,
        page: &PageRow,
        place: &str,
        link: &Link,
        kept: &[(i64, String)],
        audience: &str,
        users: &[String],
    ) -> Result<Vec<PathBuf>, Refusal> {
        let sql = |e: rusqlite::Error| Refusal::from(OrchestratorError::from(e));
        let (id, old) = (page.page_id.as_str(), page.space_id.as_str());
        let now: Option<(String, i64)> = tx
            .query_row(
                "SELECT space_id, current_version FROM pages WHERE page_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sql)?;
        let Some(now) = now else {
            return Err(Refusal::NotFound);
        };
        let versions: Vec<(i64, String)> = tx
            .prepare(
                "SELECT version, manifest_hash FROM page_versions WHERE page_id = ?1
                 ORDER BY version, manifest_hash",
            )
            .and_then(|mut stmt| {
                stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .map_err(sql)?;
        // A version whose list is not in the place.
        if now != (old.to_string(), page.current_version) || versions != kept {
            return Err(Refusal::Busy);
        }
        if space_is_going_in(tx, old).map_err(sql)? {
            return Err(Refusal::Unavailable(DELETING));
        }
        let deleting: bool = tx
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM data_removals WHERE page_id = ?1
                     AND state = 'started' AND kind IN ('data', 'app'))",
                [id],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if deleting {
            return Err(Refusal::Unavailable(DELETING));
        }
        if let Some(in_use) = in_use_in(tx, old).map_err(sql)? {
            return Err(Refusal::InUse(in_use));
        }
        make_place_in(tx, place, &page.owner_user_id, id).map_err(sql)?;
        for table in ["pages", "data_sets"] {
            let update = format!("UPDATE {table} SET space_id = ?2 WHERE page_id = ?1");
            tx.execute(&update, params![id, place]).map_err(sql)?;
        }
        add_link_in(tx, link)?;
        if !set_page_audience_in(tx, &page.owner_user_id, id, audience, users)? {
            return Err(Refusal::NotFound);
        }
        Ok(crate::suspend::take_rows_of_space(tx, old)?)
    }
}

/// What [`crate::page_data::turn::in_use`] asks of the database, inside the step. A background
/// agent on its own copy and an outside action that waits for a yes don't count, as there.
fn in_use_in(tx: &Transaction<'_>, space_id: &str) -> rusqlite::Result<Option<InUse>> {
    let live: Option<String> = tx
        .query_row(
            "SELECT session_id FROM sessions
             WHERE workspace_id = ?1 AND observed_state NOT IN ('TERMINATED', 'FAILED')",
            [space_id],
            |r| r.get(0),
        )
        .optional()?;
    let run: Option<(String, String)> = tx
        .query_row(
            "SELECT run_id, state FROM runs
             WHERE space_id = ?1 AND state IN ('PENDING', 'RUNNING', 'SUSPENDING', 'PAUSED')
               AND substr(run_id, 1, length(?2)) <> ?2
             ORDER BY rowid LIMIT 1",
            params![space_id, SYSTEM_RUN_PREFIX],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((run_id, state)) = run {
        return Ok(Some(InUse {
            run_id: Some(run_id),
            doing: doing_of(&state),
        }));
    }
    let waits: Option<String> = tx
        .query_row(
            "SELECT run_id FROM run_reservations WHERE workspace_id = ?1",
            [space_id],
            |r| r.get(0),
        )
        .optional()?;
    if waits.is_some() {
        return Ok(Some(InUse {
            run_id: waits,
            doing: Doing::Paused,
        }));
    }
    Ok(live.map(|_| InUse {
        run_id: None,
        doing: Doing::Running,
    }))
}

/// The bytes of a list, when they are those its name says.
fn read_list(path: &Path, hash: &str) -> io::Result<Vec<u8>> {
    let bytes = fs::read(path)?;
    if format!("{:x}", Sha256::digest(&bytes)) != hash {
        return Err(io::Error::other("a file list is not what its name says"));
    }
    Ok(bytes)
}

fn forget_marker(layout: &Drive9Layout, space_id: &str) {
    let marker = layout.workspace_dir(space_id).join(MARKER);
    if let Err(e) = fs::remove_file(marker) {
        if e.kind() != io::ErrorKind::NotFound {
            tracing::warn!(space_id, "the mark of a move was not removed: {e}");
        }
    }
}

// ---- what a stop leaves (TA-R7) -------------------------------------------------------------

/// The lists of a workspace that no page of that workspace uses. A lookup that fails keeps the
/// list.
fn unused_lists(store: &SqliteWorkflowStore, layout: &Drive9Layout, space_id: &str) -> Vec<String> {
    let Ok(files) = fs::read_dir(layout.manifests_dir(space_id)) else {
        return Vec::new();
    };
    files
        .flatten()
        .filter_map(|file| {
            let name = file.file_name().to_str()?.to_string();
            let hash = name.strip_prefix(MANIFEST_PREFIX)?.to_string();
            matches!(list_is_used_in(store, space_id, &hash), Ok(false)).then_some(hash)
        })
        .collect()
}

fn list_is_used_in(
    store: &SqliteWorkflowStore,
    space_id: &str,
    hash: &str,
) -> Result<bool, OrchestratorError> {
    Ok(store.pages_conn()?.query_row(
        "SELECT EXISTS (SELECT 1 FROM page_versions v JOIN pages p ON p.page_id = v.page_id
             WHERE v.manifest_hash = ?1 AND p.space_id = ?2)",
        params![hash, space_id],
        |r| r.get(0),
    )?)
}

/// Whether [`remove_unused_lists`] would find something.
pub(crate) fn has_unused_lists(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
) -> bool {
    !unused_lists(store, layout, space_id).is_empty()
}

/// Removes the page lists of a workspace that no page of it uses, also those that an app left
/// there when it moved out. Nothing may publish there meanwhile: the caller holds the workspace,
/// or vamd is starting. Returns how many went.
pub(crate) fn remove_unused_lists(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
) -> usize {
    let unused = unused_lists(store, layout, space_id);
    for hash in &unused {
        delete_manifest(store, layout, space_id, hash);
    }
    unused.len()
}

/// Removes the folder of a move that never got its row. One whose move still runs is left alone.
/// At a start, when nothing else works on a workspace, a folder that was made and got nothing goes
/// too.
pub(crate) fn remove_left_places(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    at_start: bool,
) {
    let Ok(folders) = fs::read_dir(layout.workspaces_dir()) else {
        return;
    };
    for folder in folders.flatten() {
        let name = folder.file_name();
        let Some(space_id) = name.to_str() else {
            continue;
        };
        let marked = folder.path().join(MARKER).exists();
        if !marked && !at_start {
            continue;
        }
        // Taken before the row is looked for: a move that runs has it until its row is there.
        let Some(_free) = store.space_moves.begin_move(space_id) else {
            continue;
        };
        let has_row: Result<bool, _> = store.pages_conn().and_then(|conn| {
            let sql = "SELECT EXISTS (SELECT 1 FROM spaces WHERE space_id = ?1)
                           OR EXISTS (SELECT 1 FROM pages WHERE space_id = ?1)";
            Ok(conn.query_row(sql, [space_id], |r| r.get(0))?)
        });
        match has_row {
            Ok(true) if marked => forget_marker(layout, space_id),
            Ok(false) if marked => {
                remove_unused_lists(store, layout, space_id);
                if let Err(e) = fs::remove_dir_all(folder.path()) {
                    tracing::warn!(space_id, "the folder of a move was not removed: {e}");
                }
            }
            // Only an empty folder goes so.
            Ok(false) => drop(fs::remove_dir(folder.path())),
            _ => {}
        }
    }
}
