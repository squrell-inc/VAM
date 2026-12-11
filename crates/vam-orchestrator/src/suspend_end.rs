//! A run's end that keeps its machine for the thread's next run (SU2: SU-R17..R20, R25).
//!
//! `finalize_run_session` asks [`keep_machine`] before it stops the run's VM. When both switches
//! are on and the run succeeded, the checks pass and the files on disk are exactly the run's newest
//! turn commit, the VM is paused, snapshotted and sealed, and the caller kills it with no guest
//! `Shutdown` and settles the workspace as for any other end. Every other answer is `None`, and the
//! run ends as it always has. The snapshot's row stays `WRITING` until [`Kept::finish`], which runs
//! after the settle because the workspace HEAD the next run must find is only known then.

use crate::manager::{RunEndWriteError, SessionManager};
use crate::suspend::{self, Skip};
use crate::workflow::SqliteWorkflowStore;

/// A between-runs snapshot written and sealed, its row still `WRITING`. Dropping it deletes the
/// snapshot (row and folder), so every early return of the end leaves nothing behind;
/// [`Kept::finish`] is the one way to keep it.
pub(crate) struct Kept<'a> {
    store: &'a SqliteWorkflowStore,
    run_id: String,
    bytes: u64,
    armed: bool,
}

impl Kept<'_> {
    /// The end of the run settled and left the workspace at `head_after`: records it, marks the
    /// snapshot `SUSPENDED` and adds the receipt line. Keeps nothing, and says why on the receipt,
    /// when the end did not leave a HEAD, the user's stop was recorded meanwhile (SU-R25) or the
    /// row cannot be updated.
    pub(crate) fn finish(mut self, head_after: &str) {
        let run_id = self.run_id.clone();
        if head_after.is_empty() || self.store.session_ends.run_stop_recorded(&run_id) {
            tracing::info!("[suspend] run '{run_id}' keeps no snapshot for the next run");
            return;
        }
        match suspend::finish_between_runs(self.store, &run_id, head_after, self.bytes) {
            Ok(true) => {
                self.armed = false;
                suspend::add_note_logged(self.store, &run_id, suspend::NOTE_KEPT_FOR_NEXT_RUN);
                tracing::info!("[suspend] run '{run_id}' kept its machine for the next run");
            }
            Ok(false) => {
                tracing::warn!(
                    "[suspend] run '{run_id}': the snapshot row went away while it was written"
                );
            }
            Err(e) => {
                tracing::warn!(
                    "[suspend] run '{run_id}' keeps no snapshot: its row is not updated: {e}"
                );
                suspend::add_note_logged(
                    self.store,
                    &run_id,
                    &suspend::note_skipped(&Skip::Unavailable(
                        "the snapshot row is not updated".into(),
                    )),
                );
            }
        }
    }
}

impl Drop for Kept<'_> {
    fn drop(&mut self) {
        if self.armed {
            if let Err(e) =
                suspend::delete(self.store, &crate::manager::drive9_root(), &self.run_id)
            {
                tracing::warn!(
                    "[suspend] could not delete the snapshot of run '{}': {e}",
                    self.run_id
                );
            }
        }
    }
}

/// What a run's end asks for.
pub(crate) struct EndRun<'a> {
    pub run_id: &'a str,
    pub session_id: &'a str,
    pub workspace_id: &'a str,
    pub thread_ref: &'a str,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// SU-R18: tries to keep the machine of a run that succeeded. `Some` means the VM is paused with a
/// sealed snapshot beside it: the caller kills it with [`SessionManager::kill_suspended_vm`], ends
/// the run as usual and then calls [`Kept::finish`]. `None` means the VM is running as before and
/// the run ends as today; the reason, when there is one worth telling, is on the run's receipt
/// (SU-R19). Switch off (SU-R17), or a stop already recorded for the run: `None` with no trace.
pub(crate) async fn keep_machine<'a>(
    store: &'a SqliteWorkflowStore,
    manager: &SessionManager,
    run: &EndRun<'_>,
) -> Option<Kept<'a>> {
    let park = store
        .suspend_config()
        .filter(|park| park.settings.between_runs_on())?;
    let run_id = run.run_id;
    if store.session_ends.run_stop_recorded(run_id) {
        return None;
    }
    let skip = |reason: Skip| {
        tracing::info!("[suspend] run '{run_id}' ends the old way: suspend skipped: {reason}");
        suspend::add_note_logged(store, run_id, &suspend::note_skipped(&reason));
        None
    };

    // The run took as many commits as a run may: a file written after the last one is possible.
    match store.count_turn_commits(run_id) {
        Ok(taken) if taken >= crate::turn_commit::MAX_TURN_COMMITS_PER_RUN => {
            return skip(Skip::CommitLimit)
        }
        Ok(_) => {}
        Err(e) => return skip(Skip::Unavailable(format!("turn commits unreadable: {e}"))),
    }
    let session = match store.load_session(run.session_id) {
        Ok(session) => session,
        Err(e) => return skip(Skip::Unavailable(format!("session unreadable: {e}"))),
    };
    let person = match store.run_owner_user_id(run_id) {
        Ok(person) => person,
        Err(e) => return skip(Skip::Unavailable(format!("run owner unreadable: {e}"))),
    };
    let agent = match store.get_run_spec_context(run_id) {
        Ok((_, _, agent)) => agent.unwrap_or_default(),
        Err(e) => return skip(Skip::Unavailable(format!("run spec unreadable: {e}"))),
    };

    let now = now_secs();
    let opened = crate::manager::open_snapshot_write(
        store,
        &park,
        run_id,
        &session,
        park.settings.expires_at(now, None),
        Some(suspend::BetweenRuns {
            thread_ref: run.thread_ref,
            agent_id: &agent,
            workspace_id: run.workspace_id,
            person_id: &person,
        }),
        now,
    )
    .await;
    let (dir, diff) = match opened {
        Ok(opened) => opened,
        Err(reason) => return skip(reason),
    };
    // From here the row and folder exist: the guard deletes them unless the end keeps them.
    let mut kept = Kept {
        store,
        run_id: run_id.to_string(),
        bytes: 0,
        armed: true,
    };
    match manager
        .suspend_run_end(
            run.session_id.to_string(),
            run_id.to_string(),
            dir,
            park.master_key,
            diff,
        )
        .await
    {
        Ok(bytes) => {
            kept.bytes = bytes;
            Some(kept)
        }
        Err(RunEndWriteError::FilesChanged) => skip(Skip::FilesChanged),
        Err(RunEndWriteError::Stopped) => {
            tracing::info!("[suspend] run '{run_id}' was stopped while its snapshot was written; nothing is kept");
            None
        }
        Err(RunEndWriteError::Failed(why)) => {
            tracing::warn!(
                "[suspend] run '{run_id}' ends the old way: the snapshot write failed: {why}"
            );
            skip(Skip::Unavailable("the snapshot write failed".to_string()))
        }
    }
}
