//! What the publish of an app made of files does in its place in the Space's line (full-apps
//! FA-R35, FA-R38, FA-R73, FA-R74): a look with the new files at the app's own data, a trial of
//! the changes on a copy of it, and after the version is stored a prepare, the one request of a
//! publish that saves.

use serde_json::Value;
use vam_spec::app_core::{code, CoreAsk, Needs};
use vam_spec::app_files::Files;
use vam_storage::app_data_state::{read_session_data, SessionData};
use vam_storage::{Cause, Drive9Layout};

use super::{refused, typed, PublishError};
use crate::app_call::Target;
use crate::app_data::{CheckpointOutcome, NotDurable, Permit};
use crate::app_queue::{queues, Turn};
use crate::data_sets::reading;
use crate::data_sets::saving::Why;
use crate::pages::PageRow;
use crate::small_app::{self, Answered, NoAnswer, Published, CANT_RUN};
use crate::workflow::SqliteWorkflowStore;

/// The publish that can't look at the data now (FA-R35).
pub(super) const BUSY: &str = "page_not_saved: the app is busy; publish again in a few seconds";
/// The publish of new change files that got no answer about the data (FA-R73).
const NOT_TRIED: &str = "page_not_saved: the change could not be tried on the app's data; publish \
     again in a few seconds";
/// The publish of new change files for data that can't be read (FA-R73).
const CANT_TRY: &str =
    "page_refused: the app's data can't be read now, so the change can't be tried";
/// The publish of an app with data and no version left to compare with (FA-R63).
const NOTHING_TO_COMPARE: &str = "page_refused: no published version of this app is left to \
     compare its tables with. Ask the owner to delete the app's data first.";
/// Why the app was not tried or prepared on a machine that has lost its data (DS-R238).
const DATA_MISSING: &str = "the data is missing from the agent's machine";

/// The publish that asks, and the app it is for. The files are always the run's; the app, and
/// the machine that is asked about it, may be somewhere else.
pub(super) struct Publishing<'a> {
    pub store: &'a SqliteWorkflowStore,
    pub layout: &'a Drive9Layout,
    /// The session of the run that publishes.
    pub session_id: &'a str,
    pub run_id: &'a str,
    /// The workspace the app is in.
    pub space_id: &'a str,
    /// The page's path there.
    pub path: &'a str,
    /// The machine of the app's own place (team-apps TA-R138); `None`: the run's own machine,
    /// whose workspace the app is in.
    pub place: Option<&'a Target>,
}

impl Publishing<'_> {
    /// The machine that is asked about the app.
    pub(super) fn machine(&self) -> Option<Target> {
        match self.place {
            Some(place) => Some(Target {
                session_id: place.session_id.clone(),
                vm_id: place.vm_id.clone(),
                cold_start: place.cold_start,
            }),
            None => crate::use_app::press::own_machine(
                self.store,
                self.session_id,
                self.run_id,
                self.space_id,
            )
            .ok(),
        }
    }

    /// The session of that machine.
    fn data_session(&self) -> &str {
        self.place
            .map_or(self.session_id, |place| &place.session_id)
    }
}

/// What the look and the trial found, for a publish that goes on.
#[derive(Debug, Default)]
pub(super) struct Looked {
    pub warning: Option<String>,
    /// The data of the new questions, when they ran.
    pub data: Option<Value>,
    /// The app has data and the machine does not have it (DS-R238).
    pub data_missing: bool,
    pub runs: Runs,
}

/// What the prepare after the publish has to run (FA-R74, FA-R76).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Runs {
    /// Change files that have not run on the data: its save is "tables_changed".
    pub changes: bool,
    /// They passed on a copy of the data.
    pub tried: bool,
}

/// What a look or a trial says about the app's data.
#[derive(Debug, PartialEq)]
enum Data {
    Busy,
    /// There is none yet, or it has no tables.
    NoTables,
    /// A look alone: change files have not run on it.
    Older,
    /// A look alone: it must be repaired first; the core's words.
    Repair(String),
    /// It can't be read or is damaged: why.
    Unusable(String),
    /// The app has data and the run's machine does not have it (DS-R238).
    Missing,
    /// The look or the trial was fine, with the data of the questions when a look ran them.
    Seen(Option<Value>),
    /// A question failed, gave too much or took too long, or the number of changes is wrong: the
    /// core's words.
    Failed(Vec<String>),
    /// The changes failed, lost data or took too long, or there was no room for the copy.
    Unchanged {
        words: String,
        /// The file that failed.
        file: Option<String>,
        no_room: bool,
    },
    /// Anything else, no answer too: nothing is known of the data.
    Unknown,
}

/// The app's place in the Space's line (AP-R17).
pub(super) async fn turn(space_id: &str) -> Result<Turn, PublishError> {
    queues().call_turn(space_id).await.map_err(|_| typed(BUSY))
}

/// Looks at the app's data with the new `files`, tries the changes on a copy of it when they
/// have to run, and says whether the publish goes on (FA-R73). `page` is the page as it is
/// published now, `published` its newest version as an app. The caller holds the Space's turn.
pub(super) async fn look(
    at: &Publishing<'_>,
    page: Option<&PageRow>,
    published: Option<&Published>,
    files: &Files,
) -> Result<Looked, PublishError> {
    // Asked of vamd first: the machine shows an empty folder for data that can't be read.
    let held = page.map(|page| held_data(at, &page.page_id));
    let has_data = held == Some(Some(true));
    let new_changes = small_app::change_count(files) > published.map_or(0, |p| p.changes);
    let mut data = match held {
        Some(None) => Data::Unusable("the data can't be read".to_string()),
        _ => {
            let look = CoreAsk::Look {
                data_folder: String::new(),
                at: None,
            };
            ask(at, files, look, has_data).await.0
        }
    };
    if data == Data::Busy {
        return Err(typed(BUSY));
    }
    // Without a version to compare with, only an app without tables may be published (FA-R63).
    let may_have_data = held.is_some_and(|held| held != Some(false));
    if may_have_data && published.is_none() && data != Data::NoTables {
        return Err(typed(NOTHING_TO_COMPARE));
    }
    let mut runs = Runs {
        changes: data == Data::Older,
        tried: false,
    };
    let repair_with_new = matches!(data, Data::Repair(_)) && new_changes;
    if data == Data::Older || repair_with_new {
        let trial = CoreAsk::Trial {
            data_folder: String::new(),
            copy_folder: String::new(),
            at: None,
        };
        let (tried, ran) = ask(at, files, trial, has_data).await;
        runs.changes |= ran;
        runs.tried = matches!(tried, Data::Seen(_));
        data = tried;
    }
    let looked = by_the_table(data, new_changes, published)?;
    Ok(Looked { runs, ..looked })
}

/// What a look at today's data says of the files of an older version (team-apps TA-R147).
#[derive(Debug)]
pub(super) enum Today {
    Busy,
    /// The first line says the question or button that doesn't fit.
    DoesNotFit(Vec<String>),
    /// The data can't be looked at now.
    CantUse,
    NoAnswer,
}

/// Looks at today's data with `files`, never a trial: an app without data is not asked, as its
/// check was all there is to do. The caller holds the line of the app's place.
pub(super) async fn today(at: &Publishing<'_>, page_id: &str, files: &Files) -> Result<(), Today> {
    match held_data(at, page_id) {
        None => return Err(Today::CantUse),
        Some(false) => return Ok(()),
        Some(true) => {}
    }
    let look = CoreAsk::Look {
        data_folder: String::new(),
        at: None,
    };
    match ask(at, files, look, true).await.0 {
        Data::Seen(_) | Data::NoTables => Ok(()),
        Data::Busy => Err(Today::Busy),
        Data::Failed(lines) => Err(Today::DoesNotFit(lines)),
        Data::Unknown => Err(Today::NoAnswer),
        Data::Older
        | Data::Repair(_)
        | Data::Unusable(_)
        | Data::Missing
        | Data::Unchanged { .. } => Err(Today::CantUse),
    }
}

/// Where the publish goes by what is known of the data: the first line of FA-R73 that fits.
/// `new_changes`: the app has change files that are not published.
fn by_the_table(
    data: Data,
    new_changes: bool,
    published: Option<&Published>,
) -> Result<Looked, PublishError> {
    let warns = |why: &str| Looked {
        warning: Some(not_tried(why)),
        ..Looked::default()
    };
    Ok(match data {
        Data::Busy => return Err(typed(BUSY)),
        Data::NoTables => Looked::default(),
        Data::Unusable(_) | Data::Repair(_) | Data::Missing if new_changes => {
            return Err(typed(CANT_TRY))
        }
        Data::Unusable(why) | Data::Repair(why) => warns(&why),
        Data::Missing => Looked {
            data_missing: true,
            ..warns(DATA_MISSING)
        },
        Data::Seen(data) => Looked {
            data,
            ..Looked::default()
        },
        Data::Failed(lines) => return Err(refused(&lines)),
        Data::Unchanged {
            mut words,
            file,
            no_room,
        } if new_changes => {
            if no_room {
                words.push_str(" The old app stays.");
            }
            let mut lines = vec![words];
            // The owner went back to data that a published change doesn't fit.
            let is_published = |file: String| {
                small_app::is_change(&file)
                    && published.is_some_and(|p| p.files.contains_key(&file))
            };
            if file.is_some_and(is_published) {
                lines.push("go to newer data in the history first".to_string());
            }
            return Err(refused(&lines));
        }
        Data::Unchanged { words, .. } => warns(&words),
        Data::Older | Data::Unknown if new_changes => return Err(typed(NOT_TRIED)),
        Data::Older | Data::Unknown => Looked::default(),
    })
}

fn not_tried(why: &str) -> String {
    format!("VAM could not try the app on its data: {why}")
}

/// What VAM knows of the app's data before the machine is asked: whether there is a database
/// that the machine must have (DS-R238), or `None` when the data can't be used on the run's
/// machine (DS-R229).
fn held_data(at: &Publishing<'_>, page_id: &str) -> Option<bool> {
    if !matches!(at.store.started_removal(page_id), Ok(None)) {
        return None;
    }
    let Some(set) = at.store.data_set_of_page(page_id).ok()? else {
        return Some(false);
    };
    let held = matches!(
        read_session_data(at.layout, at.data_session()),
        Ok(SessionData::Held(held))
            if held.get(page_id).is_some_and(|set| set.version.is_some())
    );
    if !held {
        return None;
    }
    reading::has_database(at.layout, &set).ok()
}

/// Sends a look or a trial to the run's machine. Gives what it says of the data, and whether
/// change files ran on the copy.
async fn ask(at: &Publishing<'_>, files: &Files, ask: CoreAsk, has_data: bool) -> (Data, bool) {
    let Some(target) = at.machine() else {
        return (Data::Unknown, false);
    };
    // Nothing is saved after either (FA-R41), also not by what an earlier request left open.
    at.store.app_data.take_back(&target.session_id);
    let trial = matches!(ask, CoreAsk::Trial { .. });
    // Others' rows are in the data of a shared app: none of them may come back as words.
    let asked = small_app::ask(&target, at.path, files.clone(), ask, has_data);
    let answered = small_app::without_values(at.place.is_some(), asked).await;
    let ran = matches!(&answered, Ok(answered) if !answered.core.changes.is_empty());
    (judge(answered, trial), ran)
}

/// What the answer of a look, or of a `trial`, says about the data.
fn judge(answered: Result<Answered, NoAnswer>, trial: bool) -> Data {
    let Answered { answer, core } = match answered {
        Ok(answered) => answered,
        Err(NoAnswer::NoData) => return Data::Missing,
        Err(_) => return Data::Unknown,
    };
    if answer.ok {
        let data = answer
            .state
            .map(|state| vam_spec::small_app::page_data(state, &core.more, &core.pages));
        return Data::Seen(data);
    }
    let Some(error) = answer.error else {
        return Data::Unknown;
    };
    let unchanged = |words| Data::Unchanged {
        words,
        file: core.faults.first().map(|fault| fault.file.clone()),
        // The one failed change that has no place in a file.
        no_room: error.code == code::CHANGE_FAILED && core.faults.is_empty(),
    };
    match error.code.as_str() {
        code::NEEDS_PREPARE => match core.needs {
            Some(Needs::Tables) => Data::NoTables,
            Some(Needs::Repair) if !trial => Data::Repair(error.message),
            Some(Needs::Changes) if !trial => Data::Older,
            _ => Data::Unknown,
        },
        code::DAMAGED | code::REFUSED => Data::Unusable(error.message),
        code::BUSY => Data::Busy,
        code::CHANGE_FAILED => unchanged(error.message.clone()),
        // A trial says with the files that ran that its changes had passed (FA-R70).
        code::TOO_SLOW if trial && core.changes.is_empty() => unchanged(error.message.clone()),
        // The faults are read from their own list: the message is cut shorter.
        code::APP_FAULTS if !core.faults.is_empty() => {
            Data::Failed(core.faults.iter().map(ToString::to_string).collect())
        }
        code::APP_FAULTS | code::TOO_MUCH_DATA | code::TOO_SLOW => {
            Data::Failed(vec![error.message])
        }
        _ => Data::Unknown,
    }
}

/// Sends the prepare that runs the missing changes, makes the tables and the picture, and allows
/// the one save that follows it (FA-R38, FA-R74). Gives the warning of a prepare that failed.
/// Without a data set, and with one that can't be used, nothing is sent. The caller holds the
/// Space's turn.
pub(super) async fn prepare(
    at: &Publishing<'_>,
    page_id: &str,
    files: Files,
    runs: Runs,
) -> Option<String> {
    if !matches!(at.store.data_set_of_page(page_id), Ok(Some(_))) {
        return None;
    }
    let has_data = held_data(at, page_id)?;
    let failed = |why: &str| {
        tracing::warn!(page = page_id, why, "an app was not prepared");
        Some(if runs.changes && runs.tried {
            let end = if why.ends_with(['.', '?', '!']) {
                ""
            } else {
                "."
            };
            format!(
                "The change worked on a copy, but not yet on the app's data: {why}{end} VAM \
                 tries again at the next press."
            )
        } else {
            format!("The app is published, but VAM could not make its tables and screen: {why}")
        })
    };
    let Some(target) = at.machine() else {
        return failed("the run's machine is not there");
    };
    let permit = Permit {
        page_id: page_id.to_string(),
        why: Why {
            cause: if runs.changes {
                Cause::TablesChanged
            } else {
                Cause::AgentEdit
            },
            who: at.run_id.to_string(),
            press: None,
        },
    };
    let asked = small_app::prepare(at.store, &target, at.path, files, has_data, None, permit);
    let (answered, saved) = small_app::without_values(at.place.is_some(), asked).await;
    let Answered { answer, core } = match answered {
        Ok(answered) => answered,
        Err(NoAnswer::NoData) => return failed(DATA_MISSING),
        Err(NoAnswer::CantRun) => return failed(CANT_RUN),
        Err(NoAnswer::Hung(_) | NoAnswer::Unreachable(_) | NoAnswer::Bad { .. }) => {
            return failed("the machine gave no answer")
        }
    };
    if !answer.ok {
        let words = answer.error.map(|error| error.message);
        return failed(words.as_deref().unwrap_or("the app's core said no"));
    }
    // The machine asks for a save also when nothing changed, and that one is durable too, at the
    // version that was there.
    match saved {
        // The changes are saved, and a question failed after them.
        Some(CheckpointOutcome::Durable { .. }) => (!core.changes.is_empty()
            && answer.state.is_none())
        .then(|| small_app::saved_unseen(&core)),
        Some(CheckpointOutcome::NotDurable(NotDurable::Failed(reason))) => {
            failed(&format!("its data was not saved ({})", reason.as_str()))
        }
        // No save came, or this node can't save.
        None | Some(CheckpointOutcome::NotDurable(_)) => failed("its data was not saved"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vam_spec::app_core::{CoreAnswer, CoreError, CorePart};

    fn answered(error: Option<&str>, core: CorePart) -> Data {
        let answer = CoreAnswer {
            ok: error.is_none(),
            state: error
                .is_none()
                .then(|| json!({"items": []}).as_object().cloned())
                .flatten(),
            error: error.map(|code| CoreError {
                code: code.to_string(),
                message: "why".to_string(),
            }),
            ..Default::default()
        };
        judge(Ok(Answered { answer, core }), false)
    }

    #[test]
    fn each_answer_of_a_look_says_one_thing_about_the_data() {
        let needs = |needs| CorePart {
            needs,
            ..Default::default()
        };
        let plain = CorePart::default;
        let why = || "why".to_string();
        for (error, core, want) in [
            (None, plain(), Data::Seen(Some(json!({"items": []})))),
            (
                Some(code::NEEDS_PREPARE),
                needs(Some(Needs::Tables)),
                Data::NoTables,
            ),
            (
                Some(code::NEEDS_PREPARE),
                needs(Some(Needs::Repair)),
                Data::Repair(why()),
            ),
            (
                Some(code::NEEDS_PREPARE),
                needs(Some(Needs::Changes)),
                Data::Older,
            ),
            (Some(code::NEEDS_PREPARE), plain(), Data::Unknown),
            (Some(code::DAMAGED), plain(), Data::Unusable(why())),
            (Some(code::REFUSED), plain(), Data::Unusable(why())),
            (Some(code::BUSY), plain(), Data::Busy),
            (Some(code::APP_FAULTS), plain(), Data::Failed(vec![why()])),
            (
                Some(code::TOO_MUCH_DATA),
                plain(),
                Data::Failed(vec![why()]),
            ),
            (Some(code::TOO_SLOW), plain(), Data::Failed(vec![why()])),
            (Some("something_new"), plain(), Data::Unknown),
        ] {
            assert_eq!(answered(error, core), want, "{error:?}");
        }
        for no_answer in [NoAnswer::CantRun, NoAnswer::Hung("late".into())] {
            assert_eq!(judge(Err(no_answer), false), Data::Unknown);
        }
    }
}
