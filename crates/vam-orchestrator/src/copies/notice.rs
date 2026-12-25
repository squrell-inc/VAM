//! When copies have failed for an hour, and what the operator and the admins are told (DS-R638 to
//! R641).

use rusqlite::{params, Connection, Transaction};

use super::records::status_in;
use super::Code;
use crate::data_sets::now_ms;
use crate::error::OrchestratorError;
use crate::notifications::{record_copies_stopped, resolve_copies_stopped, CopiesNotice};
use crate::workflow::SqliteWorkflowStore;

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// The apps that wait after a failed try. One whose data can't be read doesn't count: its owner
/// was told already.
const WAITING: &str = "first_failed_at IS NOT NULL AND files_gone = 0
    AND (problem IS NOT 'data_unreadable' OR removal IS NOT NULL)
    AND set_name IN (SELECT name FROM data_copy_sets WHERE state <> 'left')";

/// Adds `elapsed_ms` of the running clock to everything that waits, works out the state, and sends
/// or clears the notice.
pub(crate) fn look(store: &SqliteWorkflowStore, elapsed_ms: i64) {
    let done = store.durably(|conn| {
        let tx = conn.transaction()?;
        let told = look_in(&tx, elapsed_ms);
        match told {
            Ok(()) => tx.commit().map(|()| Ok(())),
            Err(e) => Ok(Err(e)),
        }
    });
    if let Err(e) = done.and_then(|told| told) {
        tracing::error!("the state of the copies isn't noted: {e}");
    }
}

/// Copies were turned off: nobody has to do anything any more.
pub(crate) fn resolve(store: &SqliteWorkflowStore) {
    look(store, 0);
}

fn look_in(tx: &Transaction<'_>, elapsed: i64) -> Result<(), OrchestratorError> {
    let Some(status) = status_in(tx)? else {
        return Ok(());
    };
    if !status.settings.enabled {
        return clear(tx);
    }
    let since = status.since_notice_ms.map(|ms| ms + elapsed);
    if status.state == "taken_over" {
        return tell(tx, since, &CopiesNotice::TakenOver);
    }
    if elapsed > 0 {
        tx.execute(
            "UPDATE node_copies_settings SET failing_ms = failing_ms + ?1
             WHERE failed_rounds > 0",
            [elapsed],
        )?;
        tx.execute(
            &format!("UPDATE data_copies SET waiting_ms = waiting_ms + ?1 WHERE {WAITING}"),
            [elapsed],
        )?;
        tx.execute(
            "UPDATE data_copy_sets SET waiting_ms = waiting_ms + ?1
             WHERE problem IS NOT NULL AND state <> 'left'",
            [elapsed],
        )?;
    }
    let failing_ms: i64 = tx.query_row(
        "SELECT failing_ms FROM node_copies_settings WHERE id = 1",
        [],
        |r| r.get(0),
    )?;
    let longest: i64 = tx.query_row(
        &format!(
            "SELECT max(
                (SELECT coalesce(max(waiting_ms), 0) FROM data_copies WHERE {WAITING}),
                (SELECT coalesce(max(waiting_ms), 0) FROM data_copy_sets
                 WHERE problem IS NOT NULL AND state <> 'left'))"
        ),
        [],
        |r| r.get(0),
    )?;
    let state = if failing_ms.max(longest) >= HOUR_MS {
        "stopped"
    } else if status.failed_rounds > 0 {
        "failing"
    } else {
        "working"
    };
    tx.execute(
        "UPDATE node_copies_settings SET state = ?1, state_since = ?2 WHERE id = 1 AND state <> ?1",
        params![state, now_ms()],
    )?;
    if state == "stopped" {
        let notice = stopped(tx, status.last_error.map(|e| e.code))?;
        return tell(tx, since, &notice);
    }
    if state == "working" && nothing_waits(tx)? {
        if !super::restored::has_newer(tx)? {
            return clear(tx);
        }
        // Once: it stays open until somebody gives the old copy up.
        if !super::restored::newer_is_told(tx)? {
            return tell(tx, None, &CopiesNotice::NewerInOldCopy);
        }
    }
    // The state may flicker while something still waits. The open notice then keeps its time.
    set_since(tx, since)
}

fn nothing_waits(tx: &Connection) -> rusqlite::Result<bool> {
    tx.query_row(
        &format!(
            "SELECT NOT EXISTS (SELECT 1 FROM data_copies WHERE {WAITING})
                AND NOT EXISTS (SELECT 1 FROM data_copy_sets
                    WHERE problem IS NOT NULL AND state <> 'left')"
        ),
        [],
        |r| r.get(0),
    )
}

fn stopped(tx: &Connection, last_error: Option<String>) -> Result<CopiesNotice, OrchestratorError> {
    let count = |which: &str| -> rusqlite::Result<i64> {
        let sql = format!("SELECT count(DISTINCT page_id) FROM data_copies WHERE {which}");
        tx.query_row(&sql, [], |r| r.get(0))
    };
    let waiting = count(WAITING)?;
    let deletions = count(
        "(removal IS NOT NULL OR leaving) AND files_gone = 0 AND folder IS NOT NULL
         AND set_name IN (SELECT name FROM data_copy_sets WHERE state <> 'left')",
    )?;
    let code = match last_error {
        Some(code) => Some(code),
        None => tx.query_row(
            &format!(
                "SELECT coalesce(
                    (SELECT problem FROM data_copy_sets
                     WHERE problem IS NOT NULL AND state <> 'left' LIMIT 1),
                    (SELECT problem FROM data_copies WHERE {WAITING}
                     ORDER BY waiting_ms DESC LIMIT 1))"
            ),
            [],
            |r| r.get(0),
        )?,
    };
    Ok(CopiesNotice::Stopped {
        why: why(code.as_deref().and_then(Code::parse)),
        apps: waiting,
        deletions: deletions > 0,
    })
}

/// Why, in VAM's own words.
pub(crate) fn why(code: Option<Code>) -> &'static str {
    match code {
        Some(Code::Unreachable) => "The storage can't be reached.",
        Some(Code::NotTrusted) => "The storage's certificate isn't trusted.",
        Some(Code::Redirected) => "The storage sends VAM to another address.",
        Some(Code::Refused) => "The storage refuses VAM's access key or password.",
        Some(Code::BucketMissing) => "The storage says the bucket isn't there.",
        Some(Code::WrongRegion) => "The region in the settings is wrong.",
        Some(Code::ClockWrong) => "The clock of the VAM machine is wrong.",
        Some(Code::CantDelete) => "The storage doesn't let VAM delete files.",
        Some(Code::PasswordMissing) => "The storage password isn't stored in VAM any more.",
        Some(Code::CheckCodeChanged) => {
            "The stored check code of the recovery key is missing or was changed."
        }
        Some(Code::DiskFull) => "The disk of the VAM machine is too full to prepare a copy.",
        Some(Code::ListChanged) => {
            "The copies were changed by something other than this machine, so VAM leaves them alone."
        }
        Some(Code::DataWentBack) => {
            "The data on this machine is older than the copy, so VAM leaves the copy alone."
        }
        Some(Code::RecordsMissing) => {
            "VAM lost some of its own records, so it leaves the copies alone."
        }
        Some(Code::NewerInOldCopy) => {
            "The copy this VAM was restored from has changes that this machine doesn't have."
        }
        Some(Code::TooLarge) => "A single change in an app is too large to copy.",
        _ => "The storage answers with an error.",
    }
}

fn tell(
    tx: &Connection,
    since: Option<i64>,
    notice: &CopiesNotice,
) -> Result<(), OrchestratorError> {
    if since.is_some_and(|ms| ms < DAY_MS) {
        return set_since(tx, since);
    }
    resolve_copies_stopped(tx, "superseded")?;
    record_copies_stopped(tx, notice)?;
    super::restored::note_told(tx, matches!(notice, CopiesNotice::NewerInOldCopy))?;
    set_since(tx, Some(0))
}

fn clear(tx: &Connection) -> Result<(), OrchestratorError> {
    resolve_copies_stopped(tx, "working")?;
    set_since(tx, None)
}

fn set_since(tx: &Connection, since: Option<i64>) -> Result<(), OrchestratorError> {
    tx.execute(
        "UPDATE node_copies_settings SET since_notice_ms = ?1
         WHERE id = 1 AND since_notice_ms IS NOT ?1",
        [since],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
