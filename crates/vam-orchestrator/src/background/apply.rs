//! Background agents, BG1 W3: Apply as a host step (spec BG-R22, R24 to R27, R32, R34, R36).
//!
//! Roshan chose Apply as a host step (design question 1): no model call. The owner's APPROVED on
//! a job in `review` goes through [`approve`]: the job becomes `applying`, the gate is settled
//! and the decision is answered at once. [`apply_pending`], called first in the queue pass
//! (`api/queue.rs`), then applies each `applying` job whose main Space has no live task and no
//! reservation, holding the Space's reservation while it writes so no new task can start on the
//! HEAD it is about to replace.
//!
//! An apply never writes a file's bytes: the copy's chunks are already in the shared chunk store,
//! so it composes a new manifest for the main Space from main's own HEAD manifest and the
//! changes the three-way compare lists (`vam_storage::apply_changes`: only those paths, each
//! checked, nothing under `.vam/`). The order is the spec's: the new manifest first, then the
//! snapshot, then HEAD last, by compare-and-set against the HEAD the compare read. When main
//! moved, the whole step is computed again. A crash before the HEAD move leaves the Space
//! unchanged and the job `applying`; one after it leaves the new HEAD and the job `applying`,
//! which the next pass finishes ([`Intent`] names the HEAD the apply meant to write).
//!
//! A conflict (or a set of changes that cannot be written) writes nothing: the job returns to
//! `review` and a new gate is raised with the new lists. `review_at` and the expiry stay.

use super::review::{
    append_json, compare_at, display_path, end_gate, event_run, final_reply, insert_gate,
    job_event, listing_of_changes, listing_of_paths, now, owner_may_run, plural, publish,
    review_card, CardFacts, Decision, Emitted, GateEnd, GateRow, EVENT_RECORD, REVIEW_SECS,
    REVIEW_STEP,
};
use super::*;
use crate::app_idle::{put_app_away, PutAway};
use crate::app_queue::SpaceQueues;
use crate::page_data::turn::EndAppSession;
use std::time::Duration;
use vam_storage::{
    apply_changes, ApplyError, Change, ChunkStore, Drive9Layout, ManifestManager, MerkleManifest,
};

/// The apply wrote its files into the main Space (BG-R26, R32).
pub const EVENT_APPLIED: &str = "vam.v1.background.applied";

/// How long the apply holds the main Space's reservation. It is released as soon as the apply
/// ends; the limit only bounds a crash, after which the retry refreshes it.
const RESERVE_SECS: i64 = 120;

/// How many times one apply computes again because main's HEAD moved under it.
const ROUNDS: usize = 3;

/// The card line of a job whose agent its owner may no longer run (BG-R27).
pub const REVOKED_LINE: &str =
    "Apply is not available: you may no longer use this agent. Reject discards the job.";

/// The answer to APPROVED on a failed job (BG-R17).
pub(super) const FAILED_REFUSAL: &str = "the background job failed, so only Discard is taken";

/// The reason a card gives when the changes cannot be written as they are.
const CANNOT_WRITE: &str = "these changes cannot be written into the Space as they are";

// ---------------------------------------------------------------------------------------------
// APPROVED (BG-R21, R22, R27)
// ---------------------------------------------------------------------------------------------

/// APPROVED on a job's review gate, after the owner and revision checks: the job leaves `review`
/// for `applying` and the gate is settled in one store step, then the queue pass is woken. The
/// refusals leave the gate open: a failed job takes only Discard, and a job whose agent its
/// owner may no longer run says so on the card (BG-R27).
pub(super) fn approve(
    store: &SqliteWorkflowStore,
    job: &JobRow,
    d: &Decision<'_>,
) -> Result<(), OrchestratorError> {
    if job.state == STATE_FAILED {
        return Err(OrchestratorError::InvalidContract(FAILED_REFUSAL.into()));
    }
    if job.state != STATE_REVIEW {
        return Err(OrchestratorError::ApprovalAlreadyDecided(
            d.request_id.to_string(),
        ));
    }
    if !owner_may_run(store, job)? {
        note_on_card(store, d.request_id, REVOKED_LINE);
        return Err(OrchestratorError::PermissionDenied(REVOKED_LINE.into()));
    }
    let at = now();
    {
        let c = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = c.unchecked_transaction()?;
        let moved = tx.execute(
            "UPDATE background_jobs SET state = 'applying'
             WHERE job_id = ?1 AND state = 'review' AND review_approval_id = ?2",
            params![job.job_id, d.request_id],
        )?;
        if moved == 0 {
            return Err(OrchestratorError::ApprovalAlreadyDecided(
                d.request_id.to_string(),
            ));
        }
        end_gate(
            &tx,
            d.request_id,
            &GateEnd::Approved {
                principal: d.principal,
                user_id: d.user_id,
                surface: d.surface,
            },
            at,
        )?;
        tx.commit()?;
    }
    store.queue_wake.notify_one();
    Ok(())
}

/// Puts `line` at the head of an open gate's card text and in its data, once: the reason a
/// decision was refused (BG-R27). A store failure only loses the note; the refusal stands.
pub(super) fn note_on_card(store: &SqliteWorkflowStore, request_id: &str, line: &str) {
    let Ok(c) = store.connection.lock() else {
        return;
    };
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT approval_message, requested_args_json FROM approvals
             WHERE request_id = ?1 AND decision IS NULL",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((message, data)) = row else {
        return;
    };
    if message.contains(line) {
        return;
    }
    let mut data: serde_json::Value = serde_json::from_str(&data).unwrap_or_else(|_| json!({}));
    if let Some(out) = data.as_object_mut() {
        out.insert("applyRefused".to_string(), json!(line));
    }
    let _ = c.execute(
        "UPDATE approvals SET approval_message = ?2, requested_args_json = ?3
         WHERE request_id = ?1 AND decision IS NULL",
        params![request_id, format!("{line}\n\n{message}"), data.to_string()],
    );
}

// ---------------------------------------------------------------------------------------------
// The queue pass (BG-R22)
// ---------------------------------------------------------------------------------------------

/// What one try of an apply came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The job is not (or no longer) `applying`.
    NotApplying,
    /// A task holds the main Space (or a parked run's reservation): try on the next pass.
    Waiting,
    /// Nothing was written: the job is back in `review` with a new gate.
    Reopened,
    /// The files are in the main Space; the count.
    Applied(usize),
    /// Something failed that a later try may get past; the job stays `applying`.
    Retry(String),
}

/// Jobs the owner approved, oldest decision first.
fn jobs_to_apply(store: &SqliteWorkflowStore) -> Vec<String> {
    let Ok(c) = store.connection.lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = c.prepare(
        "SELECT j.job_id FROM background_jobs j
         LEFT JOIN approvals a ON a.request_id = j.review_approval_id
         WHERE j.state = 'applying' ORDER BY IFNULL(a.decided_at, 0), j.rowid",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], |row| row.get::<_, String>(0))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// How long an apply waits for a press that runs in the main Space: the queue pass that calls it
/// is one for the whole node.
const PRESS_WAIT: Duration = Duration::from_secs(2);

/// Applies every `applying` job whose main Space is free. Called first in the queue pass, so a
/// job that waited for a task is applied before the pass starts queued work on that Space, and
/// once when vamd starts, which retries a job a crash left `applying` (BG-R25). Returns how many
/// were applied.
pub async fn apply_pending<E: EndAppSession + Clone>(
    store: &SqliteWorkflowStore,
    queues: &SpaceQueues,
    machines: &E,
) -> usize {
    apply_pending_with(store, &drive9_layout(), queues, machines).await
}

pub(crate) async fn apply_pending_with<E: EndAppSession + Clone>(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    queues: &SpaceQueues,
    machines: &E,
) -> usize {
    static QUIET_UNTIL: std::sync::Mutex<Option<std::collections::HashMap<String, i64>>> =
        std::sync::Mutex::new(None);
    let mut applied = 0;
    for job_id in jobs_to_apply(store) {
        // A job that failed to apply is tried again, but not every pass.
        let quiet = QUIET_UNTIL
            .lock()
            .ok()
            .and_then(|m| m.as_ref().and_then(|m| m.get(&job_id).copied()))
            .is_some_and(|until| until > now());
        if quiet {
            continue;
        }
        match apply_away(store, layout, queues, machines, &job_id).await {
            Outcome::Applied(_) => applied += 1,
            Outcome::Retry(why) => {
                tracing::warn!("background: {job_id}: not applied, will retry: {why}");
                if let Ok(mut m) = QUIET_UNTIL.lock() {
                    m.get_or_insert_with(Default::default)
                        .insert(job_id, now() + 30);
                }
            }
            Outcome::NotApplying | Outcome::Waiting | Outcome::Reopened => {}
        }
    }
    applied
}

/// [`apply_one`] with the app's machine put away and the main Space held until the files are
/// written (FA-R164). A job that has to wait for an agent ends no machine.
async fn apply_away<E: EndAppSession + Clone>(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    queues: &SpaceQueues,
    machines: &E,
    job_id: &str,
) -> Outcome {
    let job = match store.get_background_job(job_id) {
        Ok(Some(job)) if job.state == STATE_APPLYING => job,
        Ok(_) => return Outcome::NotApplying,
        Err(e) => return Outcome::Retry(e.to_string()),
    };
    match main_is_free(store, &job) {
        Ok(true) => {}
        Ok(false) => return Outcome::Waiting,
        Err(e) => return Outcome::Retry(e.to_string()),
    }
    let space = &job.main_space_id;
    match put_app_away(store, queues, machines, space, PRESS_WAIT, false).await {
        Ok(PutAway::Free(_hold)) => {
            #[cfg(test)]
            assert!(queues.held_alone(space), "written without the hold");
            apply_one(store, layout, job_id)
        }
        // Without the hold nothing is written: a press could start a machine meanwhile.
        Ok(PutAway::Working(_) | PutAway::Stuck(_))
        | Err(OrchestratorError::AgentRunning { .. }) => Outcome::Waiting,
        Err(e) => Outcome::Retry(e.to_string()),
    }
}

/// No agent's session, no run waiting for its resume, no active reservation. A reservation of
/// this job's own run is its own, left by a crash.
fn main_is_free(store: &SqliteWorkflowStore, job: &JobRow) -> Result<bool, OrchestratorError> {
    let holder = crate::api::inbox::holding_run_on(store, &job.main_space_id)?;
    Ok(holder.is_none_or(|run| run == job.run_id))
}

/// Holds the main Space's reservation for the job's (ended) run until dropped.
struct Held<'a> {
    store: &'a SqliteWorkflowStore,
    run_id: &'a str,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.store.release_run_reservation(self.run_id) {
            tracing::warn!(
                "background: reservation of {} not released: {e}",
                self.run_id
            );
        }
    }
}

/// One try at one job: waits while a task holds the main Space, otherwise holds the Space's
/// reservation and writes (open question 11).
pub(crate) fn apply_one(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job_id: &str,
) -> Outcome {
    apply_one_hooked(store, layout, job_id, &|_| {})
}

/// [`apply_one`] with a test seam: `before_head_move` runs in each round of the write, after the
/// snapshot and just before HEAD moves, with the round's number.
pub(crate) fn apply_one_hooked(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job_id: &str,
    before_head_move: &dyn Fn(usize),
) -> Outcome {
    let job = match store.get_background_job(job_id) {
        Ok(Some(job)) if job.state == STATE_APPLYING => job,
        Ok(_) => return Outcome::NotApplying,
        Err(e) => return Outcome::Retry(e.to_string()),
    };
    match main_is_free(store, &job) {
        Ok(true) => {}
        Ok(false) => return Outcome::Waiting,
        Err(e) => return Outcome::Retry(e.to_string()),
    }
    // A reservation that ran out blocks nothing, but the table keeps one row per Space.
    if let Ok(c) = store.connection.lock() {
        let _ = c.execute(
            "DELETE FROM run_reservations WHERE workspace_id = ?1 AND expires_at <= ?2",
            params![job.main_space_id, now()],
        );
    }
    if store
        .reserve_workspace(&job.main_space_id, &job.run_id, now() + RESERVE_SECS)
        .is_err()
    {
        return Outcome::Waiting;
    }
    let _held = Held {
        store,
        run_id: &job.run_id,
    };
    // A task may have started between the first look and the reservation.
    match main_is_free(store, &job) {
        Ok(true) => {}
        Ok(false) => return Outcome::Waiting,
        Err(e) => return Outcome::Retry(e.to_string()),
    }
    write(store, layout, &job, before_head_move)
}

// ---------------------------------------------------------------------------------------------
// The write (BG-R24, R25)
// ---------------------------------------------------------------------------------------------

/// What an apply meant to do, kept in the job's `changed_files` before HEAD moves, so a retry
/// after a crash can tell that the HEAD already moved and how many files it carried.
struct Intent {
    to: String,
    files: usize,
}

fn read_intent(job: &JobRow) -> Option<Intent> {
    let v: serde_json::Value = serde_json::from_str(job.changed_files.as_deref()?).ok()?;
    let at = v.get("applying")?;
    Some(Intent {
        to: at.get("to")?.as_str()?.to_string(),
        files: at.get("files")?.as_u64()? as usize,
    })
}

fn write(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job: &JobRow,
    before_head_move: &dyn Fn(usize),
) -> Outcome {
    let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let intent = read_intent(job);
    for round in 0..ROUNDS {
        let head = match manifests.read_head(&job.main_space_id) {
            Ok(head) => head,
            Err(e) => return Outcome::Retry(format!("main HEAD not read: {e}")),
        };
        // A crash after HEAD moved: the new HEAD is the one this apply meant to write.
        if let (Some(intent), Some(head)) = (&intent, &head) {
            if &intent.to == head {
                return finish(store, layout, job, intent.files);
            }
        }
        let found = match compare_at(store, &manifests, job, head.as_deref()) {
            Ok(found) => found,
            Err(e) => return Outcome::Retry(format!("files not compared: {e}")),
        };
        if !found.conflicts.is_empty() {
            return reopen(store, job, found.changes, found.conflicts, None);
        }
        if found.changes.is_empty() {
            return finish(store, layout, job, 0);
        }
        let composed = match compose(store, &manifests, job, head.as_deref(), &found.changes) {
            Ok(Ok(composed)) => composed,
            Ok(Err(paths)) => return reopen(store, job, found.changes, paths, Some(CANNOT_WRITE)),
            Err(why) => return Outcome::Retry(why),
        };
        // 1. The new manifest, written whole before anything points at it.
        let new_hash = match manifests.commit_manifest(&composed) {
            Ok(hash) => hash,
            Err(e) => return Outcome::Retry(format!("manifest not written: {e}")),
        };
        // 2. Say what is about to happen, so a crash after step 4 can be finished.
        if let Err(e) = note_intent(store, job, &found.changes, &new_hash) {
            return Outcome::Retry(format!("intent not recorded: {e}"));
        }
        // 3. The snapshot of the main Space at the new manifest.
        let snapshot = format!("snap-{}", crate::api::uuid_like());
        if let Err(e) = crate::manager::record_workspace_snapshot(
            store,
            &job.job_id,
            &job.main_space_id,
            &snapshot,
            &new_hash,
            None,
            None,
        ) {
            return Outcome::Retry(format!("snapshot not recorded: {e}"));
        }
        // 4. HEAD last, only if it is still the HEAD this round read.
        before_head_move(round);
        match manifests.compare_and_set_head(&job.main_space_id, head.as_deref(), &new_hash) {
            Ok(true) => return finish(store, layout, job, found.changes.len()),
            Ok(false) => continue, // main moved: compute again
            Err(e) => return Outcome::Retry(format!("HEAD not moved: {e}")),
        }
    }
    Outcome::Retry("the main Space kept changing under the apply".into())
}

/// The main Space's new manifest: main's own HEAD manifest with the changes applied, a child of
/// it. `Ok(Err(paths))` when the changes cannot be written (the paths to show on the card);
/// `Err(text)` when a manifest could not be read.
fn compose(
    store: &SqliteWorkflowStore,
    manifests: &ManifestManager,
    job: &JobRow,
    head: Option<&str>,
    changes: &[Change],
) -> Result<Result<MerkleManifest, Vec<String>>, String> {
    let main_files = match head {
        Some(hash) => {
            manifests
                .get_manifest(&job.main_space_id, hash)
                .map_err(|e| format!("main manifest not read: {e}"))?
                .files
        }
        None => Vec::new(),
    };
    let copy_head = manifests
        .read_head(&job.copy_space_id)
        .map_err(|e| format!("copy HEAD not read: {e}"))?
        .ok_or_else(|| "the copy has no HEAD".to_string())?;
    let copy_files = manifests
        .get_manifest(&job.copy_space_id, &copy_head)
        .map_err(|e| format!("copy manifest not read: {e}"))?
        .files;
    match apply_changes(&main_files, &copy_files, changes) {
        Ok(files) => {
            let mut manifest =
                MerkleManifest::new(job.main_space_id.clone(), head.map(str::to_string));
            manifest.files = files;
            // The main Space's HEAD never gets app data back (DS-R235).
            let folders = store
                .folders_outside_head(&job.main_space_id)
                .map_err(|e| format!("the register of app data was not read: {e}"))?;
            manifest.leave_out(&folders);
            Ok(Ok(manifest))
        }
        Err(ApplyError::Collision(paths)) => Ok(Err(paths)),
        Err(ApplyError::UnsafePath(p) | ApplyError::MissingInCopy(p)) => Ok(Err(vec![p])),
    }
}

/// Writes the apply's intent into the job's `changed_files` (the listing stays as it was, with
/// one more key).
fn note_intent(
    store: &SqliteWorkflowStore,
    job: &JobRow,
    changes: &[Change],
    to: &str,
) -> Result<(), OrchestratorError> {
    let mut listing = listing_of_changes(changes);
    if let Some(out) = listing.as_object_mut() {
        out.insert(
            "applying".to_string(),
            json!({ "to": to, "files": changes.len() }),
        );
    }
    let c = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    c.execute(
        "UPDATE background_jobs SET changed_files = ?2 WHERE job_id = ?1 AND state = 'applying'",
        params![job.job_id, listing.to_string()],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Conflicts: back to review (BG-R24)
// ---------------------------------------------------------------------------------------------

/// Nothing was written. In one store step the job returns to `review` with the new lists, a new
/// gate is raised with the old expiry (`review_at` + 7 days) and `review_ready` is written
/// again. The board step stays `blocked`. `note` is a line of host words for the card.
fn reopen(
    store: &SqliteWorkflowStore,
    job: &JobRow,
    changes: Vec<Change>,
    conflicts: Vec<String>,
    note: Option<&str>,
) -> Outcome {
    let at = now();
    let review_at = job.review_at.unwrap_or(at);
    let expires_at = review_at.saturating_add(REVIEW_SECS);
    let changed = listing_of_changes(&changes);
    let conflict_list = listing_of_paths(&conflicts);
    let (mut text, mut data) = review_card(&CardFacts {
        title: &job.title,
        failed: false,
        reply: &final_reply(store, &job.run_id),
        changed: &changed,
        conflicts: &conflict_list,
        expires_at,
    });
    let line = note.map_or_else(
        || {
            "Apply did not run: the Space changed these files since the review, so nothing was written."
                .to_string()
        },
        |why| format!("Apply did not run: {why}. Nothing was written."),
    );
    text = format!("{line}\n\n{text}");
    if let Some(out) = data.as_object_mut() {
        out.insert("reopened".to_string(), json!(line));
    }
    let digest = crate::events::args_digest_from_json(&data);
    let result = (|| -> Result<Vec<Emitted>, OrchestratorError> {
        let c = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = c.unchecked_transaction()?;
        // A new request id for each reopen; the first gate stays as the record of the decision.
        let n: i64 = tx.query_row(
            "SELECT COUNT(*) FROM approvals WHERE run_id = ?1 AND step_id = ?2",
            params![job.run_id, REVIEW_STEP],
            |r| r.get(0),
        )?;
        let request_id = format!("{}/gate/{REVIEW_STEP}/{n}", job.run_id);
        let moved = tx.execute(
            "UPDATE background_jobs SET state = 'review', changed_files = ?2, conflicts = ?3,
                    review_approval_id = ?4
             WHERE job_id = ?1 AND state = 'applying'",
            params![
                job.job_id,
                changed.to_string(),
                conflict_list.to_string(),
                request_id
            ],
        )?;
        if moved == 0 {
            return Ok(Vec::new());
        }
        insert_gate(
            &tx,
            job,
            &GateRow {
                request_id: &request_id,
                text: &text,
                data: &data,
                digest: &digest,
                at,
                expires_at,
            },
        )?;
        crate::notifications::record_for_approval(&tx, &request_id)?;
        let run = event_run(&tx, job);
        let event = append_json(
            &tx,
            &run,
            super::review::EVENT_REVIEW_READY,
            &job_event(
                job,
                STATE_REVIEW,
                json!({ "changedFiles": changed["total"], "conflicts": conflict_list["total"] }),
            ),
        )?;
        tx.commit()?;
        Ok(vec![event])
    })();
    match result {
        Ok(events) if events.is_empty() => Outcome::NotApplying,
        Ok(events) => {
            publish(store, events);
            Outcome::Reopened
        }
        Err(e) => Outcome::Retry(format!("review not reopened: {e}")),
    }
}

// ---------------------------------------------------------------------------------------------
// Applied (BG-R26, R32, R34, R36)
// ---------------------------------------------------------------------------------------------

/// The files are in the main Space. In one store step the job becomes `applied` with
/// `decided_at`, the `applied` event and the host record are written, and the copy's rows go;
/// then the copy's tree goes and the board step is `completed`. The files count is the number of
/// files the apply wrote. `Outcome::NotApplying` when the job was no longer `applying`.
fn finish(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job: &JobRow,
    files: usize,
) -> Outcome {
    let at = now();
    let result = (|| -> Result<Option<Vec<Emitted>>, OrchestratorError> {
        let c = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = c.unchecked_transaction()?;
        let moved = tx.execute(
            "UPDATE background_jobs SET state = 'applied', decided_at = ?2
             WHERE job_id = ?1 AND state = 'applying'",
            params![job.job_id, at],
        )?;
        if moved == 0 {
            return Ok(None);
        }
        let by: Option<String> = tx
            .query_row(
                "SELECT decided_by_user_id FROM approvals
                 WHERE run_id = ?1 AND step_id = ?2 AND decision = 'APPROVED'
                 ORDER BY decided_at DESC, rowid DESC LIMIT 1",
                params![job.run_id, REVIEW_STEP],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let run = event_run(&tx, job);
        let mut events = vec![append_json(
            &tx,
            &run,
            EVENT_APPLIED,
            &job_event(job, STATE_APPLIED, json!({ "files": files })),
        )?];
        events.push(append_json(
            &tx,
            &run,
            EVENT_RECORD,
            &json!({
                "jobId": job.job_id,
                "threadId": job.copy_thread_id,
                "title": job.title,
                "state": STATE_APPLIED,
                "by": by.as_deref().unwrap_or("host"),
                "at": at,
                "files": files,
                "line": record_line(job, by.as_deref(), files, at),
            }),
        )?);
        // The background run ended before the review opened, so the copy goes now.
        super::review::drop_copy_rows_in(&tx, &job.copy_space_id)?;
        tx.commit()?;
        Ok(Some(events))
    })();
    match result {
        Ok(Some(events)) => {
            crate::app_retention::remove_space_tree_in(store, layout, &job.copy_space_id);
            publish(store, events);
            crate::task_board::on_background_state(store, job, STATE_APPLIED);
            Outcome::Applied(files)
        }
        Ok(None) => Outcome::NotApplying,
        Err(e) => Outcome::Retry(format!("applied state not recorded: {e}")),
    }
}

/// The host record's line (BG-R36): who applied it, when, the title and the files count.
fn record_line(job: &JobRow, by: Option<&str>, files: usize, at: i64) -> String {
    let title = crate::task_board::line_text(&job.title, 80);
    let who = by.map_or_else(String::new, |by| format!(" by {}", display_path(by)));
    format!(
        "Background job \"{title}\" applied{who} at {at} (unix seconds): {}",
        plural(files, "file", "files")
    )
}
