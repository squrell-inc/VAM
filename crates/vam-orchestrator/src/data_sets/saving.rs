//! What a session does to the histories of the apps it holds: a save after a press, at an end, and
//! before a machine sleeps.
//!
//! `app-data.json` beside the session names the version its folder was made from. A save is only
//! allowed on top of that version, so a machine with older data can never cover newer data
//! (DS-R224). The number a save is about to add is noted there just before it becomes final, which
//! is how a save whose own note was lost to a kill is known again (DS-R225).

use vam_storage::app_data_state::{
    app_data_path, read_session_data, saved_folder, write_held_data, HeldData, HeldSet, LastSave,
    Saving, SessionData,
};
use vam_storage::{
    Cause, DataFrom, DataLimits, DataUsage, HistoryFile, SaveOutcome, SaveRules, VersionFacts,
    WorkspaceManager,
};

use super::moving::NO_LIMITS;
use super::{histories, now_ms, Reason, State, HISTORY_WAIT};
use crate::workflow::SqliteWorkflowStore;

/// What a new version says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Why {
    pub cause: Cause,
    pub who: String,
    pub press: Option<String>,
}

/// One save of one data set.
pub struct Save<'a> {
    pub from: DataFrom,
    pub why: &'a Why,
    /// The run and its newest turn commit that this state of the folder belongs to.
    pub at: Option<LastSave>,
    pub limits: DataLimits,
    /// Asked when only the last step is left; `false` gives the save up (DS-R223).
    pub may_finish: &'a dyn Fn() -> bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    pub outcome: SaveOutcome,
    pub read: DataUsage,
}

/// A session and the data sets it holds.
#[derive(Clone, Copy)]
pub struct DataSession<'a> {
    pub store: &'a SqliteWorkflowStore,
    pub wm: &'a WorkspaceManager,
    pub space_id: &'a str,
    pub session_id: &'a str,
}

/// How the folders of an ending session were kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EndSaves {
    /// The data sets that could not be saved, and why.
    pub not_saved: Vec<(HeldSet, Reason)>,
    /// Folders whose last save is newer than the state the other files went back to.
    pub kept: Vec<Kept>,
}

impl EndSaves {
    /// Whether the session's files hold app data that is nowhere else, so that they must stay
    /// (DS-R237). A folder the agent removed holds none.
    pub fn files_must_stay(&self) -> bool {
        self.not_saved
            .iter()
            .any(|(_, reason)| !matches!(reason, Reason::FolderMissing | Reason::FolderReplaced))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// As manifests name it.
    pub folder: String,
    /// When the version was saved.
    pub saved_at_ms: u64,
}

/// Where an end takes app data from (the spec's table of ends).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndFrom {
    /// The machine ended by itself: its folder as it is.
    Live(Option<LastSave>),
    /// The newest complete turn commit's own copy, if it is newer than the last save.
    Turn(Option<LastSave>),
    /// The machine of an app died: only what was saved counts.
    Nothing,
}

/// Writes a data set's state. Only a log line when that fails: the save itself stands.
pub fn note_state(store: &SqliteWorkflowStore, id: &str, failed: Option<Reason>) {
    let state = match failed {
        None => State::Safe,
        Some(reason) if reason.is_unreadable() => State::Unreadable,
        Some(_) => State::NotSaved,
    };
    if store.set_data_set_state(id, state, failed).is_err() {
        tracing::error!(page = id, "the state of an app's data could not be noted");
    }
    store.tell_about_app_data(id, state);
}

fn is_newer(turn: &LastSave, last: Option<&LastSave>) -> bool {
    last.is_none_or(|last| last.run != turn.run || turn.round > last.round)
}

impl DataSession<'_> {
    /// The data sets this session holds. A session of an older VAM holds none (DS-R257).
    pub fn held(&self) -> Result<HeldData, Reason> {
        match read_session_data(self.wm.layout(), self.session_id)? {
            SessionData::Held(held) => Ok(held),
            SessionData::Old(_) => Ok(HeldData::default()),
        }
    }

    fn write(&self, held: &HeldData) -> Result<(), Reason> {
        Ok(write_held_data(self.wm.layout(), self.session_id, held)?)
    }

    /// Runs `body` while no other save, move or publish works in this Space (DS-R227).
    pub fn alone<R>(&self, body: impl FnOnce() -> R) -> R {
        self.store.data_set_locks.with(self.space_id, body)
    }

    /// Saves the folder of one data set on top of the version this session holds, and notes in
    /// the register how that went. `None` for a data set whose history could not be read when the
    /// session began, because nothing in its folder is kept (DS-R229), and for one whose page is
    /// gone.
    pub fn save(&self, id: &str, save: &Save<'_>) -> Result<Option<Saved>, Reason> {
        self.alone(|| {
            let mut held = self.held()?;
            // Its page is gone, and its folder is an ordinary one again (DS-R203).
            if self.store.data_set_of_page(id)?.is_none() {
                return Ok(None);
            }
            let Some(version) = held.get(id).ok_or(Reason::StorageFailed)?.version else {
                return Ok(None);
            };
            let saved = self.save_held(&mut held, id, version, save);
            self.note(id, saved.as_ref().err().copied());
            saved.map(Some)
        })
    }

    /// [`DataSession::save`] that notes nothing: for a caller whose `may_finish` says no.
    pub(super) fn compare(&self, id: &str, save: &Save<'_>) -> Result<Option<SaveOutcome>, Reason> {
        self.alone(|| {
            let mut held = self.held()?;
            if self.store.data_set_of_page(id)?.is_none() {
                return Ok(None);
            }
            let Some(version) = held.get(id).ok_or(Reason::StorageFailed)?.version else {
                return Ok(None);
            };
            let saved = self.save_held(&mut held, id, version, save)?;
            Ok(Some(saved.outcome))
        })
    }

    /// [`note_state`] for a data set of this session.
    pub fn note(&self, id: &str, failed: Option<Reason>) {
        note_state(self.store, id, failed);
    }

    fn save_held(
        &self,
        held: &mut HeldData,
        id: &str,
        version: u64,
        save: &Save<'_>,
    ) -> Result<Saved, Reason> {
        let before = held.clone();
        let mut history = histories(self.wm.layout()).open(id, HISTORY_WAIT)?;
        let version = match held.get_mut(id) {
            Some(set) => own_newest(set, &mut history, version)?,
            None => return Err(Reason::StorageFailed),
        };
        let facts = VersionFacts {
            at_ms: now_ms(),
            cause: save.why.cause,
            who: save.why.who.clone(),
            press: save.why.press.clone(),
            app_version: self.store.current_page_version(id)?.map(|v| v.to_string()),
        };
        let folder = saved_folder(&held.get(id).ok_or(Reason::StorageFailed)?.folder);
        let mut write_failed = None;
        // The number of the version the history was about to add.
        let mut adding = None;
        let mut last_question = |number: u64| {
            if !(save.may_finish)() {
                return false;
            }
            if let Some(set) = held.get_mut(id) {
                set.saving = Some(Saving {
                    number,
                    at_ms: facts.at_ms,
                    who: facts.who.clone(),
                    press: facts.press.clone(),
                    save: save.at.clone(),
                });
            }
            write_failed = self.write(held).err();
            adding = write_failed.is_none().then_some(number);
            write_failed.is_none()
        };
        let rules = SaveRules {
            base: Some(version),
            last_question: Some(&mut last_question),
        };
        let done = self
            .wm
            .with_data_input(self.session_id, save.from, &folder, |input| {
                history.save_with(rules, input, &save.limits, &facts)
            });
        // Before anything below can fail: the history may have the version all the same.
        if let Some(number) = adding {
            let added = done.is_ok()
                || history
                    .newest()
                    .map_or(true, |newest| newest.number == number);
            if added {
                self.store.raise_change_no(id);
            }
        }
        if let Some(reason) = write_failed {
            return Err(reason);
        }
        let saved = match done {
            Ok(report) => Saved {
                outcome: report.outcome,
                read: report.read,
            },
            Err(e) => match Reason::from(e) {
                // An app that has no data yet has no folder either (DS-R219).
                Reason::FolderMissing if history.files(version)?.1.is_empty() => Saved {
                    outcome: SaveOutcome::Unchanged(version),
                    read: DataUsage::default(),
                },
                reason => return Err(reason),
            },
        };
        let (SaveOutcome::Added(number) | SaveOutcome::Unchanged(number)) = saved.outcome;
        if let Some(set) = held.get_mut(id) {
            set.version = Some(number);
            set.last_save = save.at.clone();
            set.saving = None;
        }
        if *held != before {
            // The version is on disk. Without this note it is known by `saving`.
            if self.write(held).is_err() {
                tracing::warn!(page = id, version = number, "a saved version was not noted");
            }
        }
        Ok(saved)
    }

    /// Saves what the ending session still has. Doing it twice adds nothing the second time
    /// (DS-R230). `why` says what an unsaved change came from.
    pub fn save_at_end(&self, from: &EndFrom, why: &Why) -> Result<EndSaves, Reason> {
        let mut saves = EndSaves::default();
        let held = match read_session_data(self.wm.layout(), self.session_id)? {
            SessionData::Held(held) => held,
            SessionData::Old(_) => return Ok(saves),
        };
        // Every start writes the note. A tree without one is made for the conversation of a parked
        // run's end, and never had an app's files.
        if app_data_path(self.wm.layout(), self.session_id).exists() {
            saves.not_saved = self.not_held(&held)?;
        }
        for set in held.sets {
            if set.version.is_none() || saves.not_saved.iter().any(|(s, _)| s.id == set.id) {
                continue;
            }
            let set = self.settled(&set.id)?;
            let (from, at) = match from {
                EndFrom::Live(at) => (DataFrom::Live, at.clone()),
                EndFrom::Turn(Some(turn)) if is_newer(turn, set.last_save.as_ref()) => {
                    // The commit is older than the app's data set, or had no copy of it.
                    if !self.wm.has_turn_copy(self.session_id, turn.round) {
                        continue;
                    }
                    (DataFrom::Turn(turn.round), Some(turn.clone()))
                }
                EndFrom::Turn(_) => {
                    if set.last_save.is_some() {
                        saves.kept.extend(self.kept(&set));
                    }
                    continue;
                }
                EndFrom::Nothing => continue,
            };
            let save = Save {
                from,
                why,
                at,
                limits: NO_LIMITS,
                may_finish: &|| true,
            };
            if let Err(reason) = self.save(&set.id, &save) {
                tracing::error!(
                    page = %set.id,
                    folder = %set.folder,
                    version = set.version,
                    reason = reason.as_str(),
                    "an app's data was not saved when its session ended"
                );
                saves.not_saved.push((set, reason));
            }
        }
        Ok(saves)
    }

    /// The data sets that the register has and the session's own note doesn't, or has in another
    /// folder: a publish was cut off between the two. No file list has their files, so the
    /// session's own must stay (DS-R237).
    fn not_held(&self, held: &HeldData) -> Result<Vec<(HeldSet, Reason)>, Reason> {
        let sets = self.store.data_sets_in_space(self.space_id)?.into_iter();
        let unknown = sets.filter(|set| held.get(&set.id).is_none_or(|h| h.folder != set.folder));
        Ok(unknown
            .map(|set| {
                tracing::error!(
                    page = %set.id, folder = %set.folder,
                    "an app's data set is not known to its ending session"
                );
                let set = HeldSet {
                    id: set.id,
                    folder: set.folder,
                    version: None,
                    last_save: None,
                    saving: None,
                };
                (set, Reason::StorageFailed)
            })
            .collect())
    }

    /// The data set with a `saving` entry taken over or dropped.
    fn settled(&self, id: &str) -> Result<HeldSet, Reason> {
        self.alone(|| {
            let mut held = self.held()?;
            let set = held.get_mut(id).ok_or(Reason::StorageFailed)?;
            if let (Some(version), Some(_)) = (set.version, &set.saving) {
                let known = histories(self.wm.layout())
                    .open(id, HISTORY_WAIT)
                    .map_err(Reason::from)
                    .and_then(|mut history| own_newest(set, &mut history, version));
                let set = set.clone();
                if known.is_ok() {
                    self.write(&held)?;
                }
                return Ok(set);
            }
            Ok(set.clone())
        })
    }

    fn kept(&self, set: &HeldSet) -> Option<Kept> {
        let mut history = histories(self.wm.layout())
            .open(&set.id, HISTORY_WAIT)
            .ok()?;
        let newest = history.newest().ok()?;
        Some(Kept {
            folder: saved_folder(&set.folder),
            saved_at_ms: u64::try_from(newest.facts.at_ms).unwrap_or(0),
        })
    }
}

/// The version `set` really holds: the noted one, or the one a cut-off save added. An error when
/// the newest version is someone else's.
fn own_newest(set: &mut HeldSet, history: &mut HistoryFile, version: u64) -> Result<u64, Reason> {
    let newest = history.newest()?;
    if let Some(saving) = set.saving.take() {
        let own = newest.number == saving.number
            && newest.facts.at_ms == saving.at_ms
            && newest.facts.who == saving.who
            && newest.facts.press == saving.press;
        if own {
            set.version = Some(newest.number);
            set.last_save = saving.save;
            return Ok(newest.number);
        }
    }
    if newest.number == version {
        Ok(version)
    } else {
        Err(Reason::VersionMoved)
    }
}
