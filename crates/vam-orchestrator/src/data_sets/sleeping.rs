//! App data of a machine that sleeps: which versions its disk was at, and whether they are still
//! the newest ones when it is to be woken (DS-R240 to R242).

use vam_storage::app_data_state::{
    read_session_data, write_held_data, HeldData, LastSave, SessionData,
};
use vam_storage::{DataFrom, Drive9Layout, SaveOutcome};

use super::moving::NO_LIMITS;
use super::saving::{DataSession, EndFrom, Save, Why};
use super::{histories, Reason, HISTORY_WAIT};
use crate::workflow::SqliteWorkflowStore;

/// Whether a machine that holds what `recorded` says may be woken: it must be the newest version
/// of every data set of the workspace, and of no other. A record without versions is too old.
pub fn may_wake(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    recorded: Option<&str>,
) -> bool {
    let Some(held) = recorded.and_then(|json| serde_json::from_str::<HeldData>(json).ok()) else {
        return false;
    };
    let Ok(sets) = store.data_sets_in_space(space_id) else {
        return false;
    };
    held.sets.len() == sets.len()
        && sets.iter().all(|set| {
            let newest = histories(layout)
                .open(&set.id, HISTORY_WAIT)
                .and_then(|mut history| history.newest());
            held.get(&set.id).is_some_and(|held| {
                held.folder == set.folder
                    && held.version.is_some()
                    && newest.is_ok_and(|newest| Some(newest.number) == held.version)
            })
        })
}

/// Makes a session hold the versions of the kept disk it wakes on, and answers what it held
/// before, for a wake that fails.
pub fn take_over(
    layout: &Drive9Layout,
    session_id: &str,
    recorded: Option<&str>,
) -> Result<HeldData, Reason> {
    let recorded = recorded
        .and_then(|json| serde_json::from_str(json).ok())
        .ok_or(Reason::StorageFailed)?;
    let fresh = match read_session_data(layout, session_id)? {
        SessionData::Held(held) => held,
        SessionData::Old(_) => return Err(Reason::StorageFailed),
    };
    write_held_data(layout, session_id, &recorded)?;
    Ok(fresh)
}

impl DataSession<'_> {
    /// The machine is paused at the end of its run: saves what its newest turn commit has, and
    /// answers whether the folders are now what the session's versions hold. A folder that
    /// differs may have changes the machine has not written out yet, so nothing is saved from it.
    pub fn ready_to_sleep(&self, newest: Option<LastSave>, why: &Why) -> Result<bool, Reason> {
        let saves = self.save_at_end(&EndFrom::Turn(newest), why)?;
        if let Some((_, reason)) = saves.not_saved.first() {
            return Err(*reason);
        }
        for set in self.held()?.sets {
            let only_compare = Save {
                from: DataFrom::Live,
                why,
                at: set.last_save.clone(),
                limits: NO_LIMITS,
                may_finish: &|| false,
            };
            match self.compare(&set.id, &only_compare) {
                Ok(Some(SaveOutcome::Unchanged(_)) | None) => {}
                Ok(Some(SaveOutcome::Added(_))) | Err(Reason::Timeout) => return Ok(false),
                Err(reason) => return Err(reason),
            }
        }
        Ok(true)
    }
}
