//! What the publish of an app made of files does in its place in the Space's line (full-apps
//! FA-R35, FA-R36, FA-R38): a look with the new files at the app's own data, the changed tables,
//! and after the version is stored a prepare, the one request of a publish that saves.

use serde_json::Value;
use vam_spec::app_core::{code, CoreAsk, Needs};
use vam_spec::app_files::sql::{cut, tokens, Kind};
use vam_spec::app_files::Files;
use vam_storage::app_data_state::{read_session_data, SessionData};
use vam_storage::{Cause, Drive9Layout};

use super::{fault, typed, PublishError};
use crate::app_data::{CheckpointOutcome, NotDurable, Permit};
use crate::app_queue::{queues, Turn};
use crate::data_sets::reading;
use crate::data_sets::saving::Why;
use crate::pages::PageRow;
use crate::small_app::{self, Answered, NoAnswer, CANT_RUN};
use crate::workflow::SqliteWorkflowStore;

/// The publish that can't look at the data now (FA-R35).
const BUSY: &str = "page_not_saved: the app is busy; publish again in a few seconds";
/// Why the app was not tried or prepared on a machine that has lost its data (DS-R238).
const DATA_MISSING: &str = "the data is missing from the agent's machine";
/// The publish of other tables for an app with data (FA-R36).
const TABLES_CHANGED: &str = "page_refused: tables.sql changed, but the app already has data. \
     VAM can't change tables that hold data yet. Put the old tables back, or ask the owner to \
     delete the app's data first.";
const TABLES_SQL: &str = "tables.sql";
/// Only an app made of files pins it.
const LAYOUT: &str = "app.blocks";

/// The publish that asks, and the app it is for.
pub(super) struct Publishing<'a> {
    pub store: &'a SqliteWorkflowStore,
    pub layout: &'a Drive9Layout,
    pub session_id: &'a str,
    pub run_id: &'a str,
    pub space_id: &'a str,
    pub path: &'a str,
}

/// What the look found, for a publish that goes on.
#[derive(Debug, Default)]
pub(super) struct Looked {
    pub warning: Option<String>,
    /// The data of the new questions, when they ran.
    pub data: Option<Value>,
    /// The app has data and the machine does not have it (DS-R238).
    pub data_missing: bool,
}

/// What a look says about the app's data.
#[derive(Debug, PartialEq)]
enum Data {
    /// It can't be read, is damaged or needs a repair: why.
    Unusable(String),
    /// The app has data and the run's machine does not have it (DS-R238).
    Missing,
    /// There is none yet, or it has no tables.
    NoTables,
    /// The questions ran.
    Seen(Option<Value>),
    /// A question failed, gave too much or took too long: the core's words.
    Failed(Vec<String>),
    Busy,
    /// Anything else, no answer too: nothing is known of the data.
    Unknown,
}

/// The app's place in the Space's line (AP-R17).
pub(super) async fn turn(space_id: &str) -> Result<Turn, PublishError> {
    queues().call_turn(space_id).await.map_err(|_| typed(BUSY))
}

/// Looks at the app's data with the new `files` and says whether the publish goes on (FA-R35,
/// FA-R36). `page` is the page as it is published now. The caller holds the Space's turn.
pub(super) async fn look(
    at: &Publishing<'_>,
    page: Option<&PageRow>,
    files: &Files,
) -> Result<Looked, PublishError> {
    // Asked of vamd first: the machine shows an empty folder for data that can't be read.
    let held = page.map(|page| held_data(at, &page.page_id));
    let data = match held {
        Some(None) => Data::Unusable("the data can't be read".to_string()),
        _ => ask_to_look(at, files, held == Some(Some(true))).await,
    };
    if data == Data::Busy {
        return Err(typed(BUSY));
    }
    if data != Data::NoTables {
        if let Some(page) = page {
            if tables_changed(at, page, files, held != Some(Some(false)))? {
                return Err(typed(TABLES_CHANGED));
            }
        }
    }
    Ok(match data {
        Data::Failed(lines) => return Err(super::refused(&lines)),
        Data::Unusable(why) => Looked {
            warning: Some(not_tried(&why)),
            ..Looked::default()
        },
        Data::Missing => Looked {
            warning: Some(not_tried(DATA_MISSING)),
            data_missing: true,
            ..Looked::default()
        },
        Data::Seen(data) => Looked {
            data,
            ..Looked::default()
        },
        Data::NoTables | Data::Busy | Data::Unknown => Looked::default(),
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
        read_session_data(at.layout, at.session_id),
        Ok(SessionData::Held(held))
            if held.get(page_id).is_some_and(|set| set.version.is_some())
    );
    if !held {
        return None;
    }
    reading::has_database(at.layout, &set).ok()
}

async fn ask_to_look(at: &Publishing<'_>, files: &Files, has_data: bool) -> Data {
    let machine =
        crate::use_app::press::own_machine(at.store, at.session_id, at.run_id, at.space_id);
    let Ok(target) = machine else {
        return Data::Unknown;
    };
    // Nothing is saved after a look (FA-R41), also not by what an earlier request left open.
    at.store.app_data.take_back(&target.session_id);
    let ask = CoreAsk::Look {
        data_folder: String::new(),
    };
    judge(small_app::ask(&target, at.path, files.clone(), ask, has_data).await)
}

fn judge(answered: Result<Answered, NoAnswer>) -> Data {
    let Answered { answer, core } = match answered {
        Ok(answered) => answered,
        Err(NoAnswer::NoData) => return Data::Missing,
        Err(_) => return Data::Unknown,
    };
    if answer.ok {
        let data = answer
            .state
            .map(|state| vam_spec::small_app::page_data(state, &core.more));
        return Data::Seen(data);
    }
    let Some(error) = answer.error else {
        return Data::Unknown;
    };
    match error.code.as_str() {
        code::NEEDS_PREPARE => match core.needs {
            Some(Needs::Tables) => Data::NoTables,
            // Missing changes: W6 sends a trial. Until then, as data that must be repaired.
            Some(Needs::Repair | Needs::Changes) => Data::Unusable(error.message),
            None => Data::Unknown,
        },
        code::DAMAGED | code::REFUSED => Data::Unusable(error.message),
        code::BUSY => Data::Busy,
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

/// The statements of a `tables.sql`, each as its words without comments and spaces.
fn statements(tables: &str) -> Option<Vec<Vec<(Kind, String)>>> {
    let parts = cut(tables, false).ok()?;
    parts
        .iter()
        .flat_map(|part| &part.statements)
        .map(|sql| {
            let words = tokens(&sql.text).ok()?;
            let comment = |kind| matches!(kind, Kind::LineComment | Kind::BlockComment);
            let code = words.into_iter().filter(|word| !comment(word.kind));
            Some(
                code.map(|word| (word.kind, word.text.to_string()))
                    .collect(),
            )
        })
        .collect()
}

/// Whether the statements of the new `tables.sql` differ from the published ones (FA-R36).
/// With no published app left to compare with, they count as changed if the page `may_have_data`.
fn tables_changed(
    at: &Publishing<'_>,
    page: &PageRow,
    files: &Files,
    may_have_data: bool,
) -> Result<bool, PublishError> {
    let unread = |why: String| {
        tracing::warn!(page = %page.page_id, why, "the published files were not read");
        fault("page_not_saved: the published app could not be read")
    };
    let Some(hash) = app_version_of(at, page).map_err(unread)? else {
        return Ok(may_have_data);
    };
    let published = small_app::pinned_files(at.layout, at.space_id, &hash).map_err(unread)?;
    let text = |files: &Files| statements(files.get(TABLES_SQL).map_or("", String::as_str));
    Ok(text(&published) != text(files))
}

/// The stored files of the newest version that was published as an app. The page may show a
/// card or a document since, while the data is still that app's. `None`: no version that is
/// kept was one.
fn app_version_of(at: &Publishing<'_>, page: &PageRow) -> Result<Option<String>, String> {
    let versions = at.store.list_page_versions(&page.page_id);
    for version in versions.map_err(|e| e.to_string())? {
        let files =
            crate::page_publish::read_app_files(at.layout, at.space_id, &version.manifest_hash)?;
        if files.iter().any(|(name, _)| name == LAYOUT) {
            return Ok(Some(version.manifest_hash));
        }
    }
    Ok(None)
}

/// Sends the prepare that makes the tables and the picture, and allows the one save that follows
/// it (FA-R38). Gives the warning of a prepare that failed. Without a data set, and with one that
/// can't be used, nothing is sent. The caller holds the Space's turn.
pub(super) async fn prepare(at: &Publishing<'_>, page_id: &str, files: Files) -> Option<String> {
    if !matches!(at.store.data_set_of_page(page_id), Ok(Some(_))) {
        return None;
    }
    let has_data = held_data(at, page_id)?;
    let failed = |why: &str| {
        tracing::warn!(page = page_id, why, "an app was not prepared");
        Some(format!(
            "The app is published, but VAM could not make its tables and screen: {why}"
        ))
    };
    let machine =
        crate::use_app::press::own_machine(at.store, at.session_id, at.run_id, at.space_id);
    let Ok(target) = machine else {
        return failed("the run's machine is not there");
    };
    let permit = Permit {
        page_id: page_id.to_string(),
        why: Why {
            cause: Cause::AgentEdit,
            who: at.run_id.to_string(),
            press: None,
        },
    };
    let gate = &at.store.app_data;
    let answered = {
        let _allowed = gate.allow_save_while(&target.session_id, permit);
        let ask = CoreAsk::Prepare {
            data_folder: String::new(),
        };
        small_app::ask(&target, at.path, files, ask, has_data).await
    };
    let answer = match answered {
        Ok(answered) => answered.answer,
        Err(NoAnswer::NoData) => return failed(DATA_MISSING),
        Err(NoAnswer::CantRun) => return failed(CANT_RUN),
        Err(NoAnswer::Hung(_) | NoAnswer::Unreachable(_)) => {
            return failed("the machine gave no answer")
        }
    };
    if !answer.ok {
        let words = answer.error.map(|error| error.message);
        return failed(words.as_deref().unwrap_or("the app's core said no"));
    }
    // The machine asks for a save also when nothing changed, and that one is durable too, at the
    // version that was there.
    match gate.outcome(&target.session_id) {
        Some(CheckpointOutcome::Durable { .. }) => None,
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
        judge(Ok(Answered { answer, core }))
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
                Data::Unusable(why()),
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
            assert_eq!(judge(Err(no_answer)), Data::Unknown);
        }
    }

    #[test]
    fn only_comments_and_spaces_of_tables_may_change() {
        let old = "-- a note\ncreate table a (x integer, y text default 'a;--b');\n\
                   create index i on a (x);";
        let same = "create table a(x integer,y text default 'a;--b') /* more */ ;\n\n\
                    create index i on a(x) -- for the list\n;\n-- end";
        assert_eq!(statements(old), statements(same));
        for other in [
            "create table a (x integer, y text default 'a;-- b'); create index i on a (x);",
            "create table a (x integer, y text default 'a;--b');",
            "create table a (x integer, y text default 'a;--b', z); create index i on a (x);",
            "create table a (x text, y text default 'a;--b'); create index i on a (x);",
            "",
        ] {
            assert_ne!(statements(old), statements(other), "{other}");
        }
    }
}
