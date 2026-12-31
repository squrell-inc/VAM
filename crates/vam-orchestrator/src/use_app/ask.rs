//! Questions about an app's data (UA-R80 to UA-R96). VAM never opens the database: it sends the
//! query to the machine of the agent's own run, or of a shared app's own place, where `vam-ask`
//! reads it. Nothing is stored about
//! a question, and neither the query nor the rows go into a log.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::json;
use vam_spec::app_ask::{AppDatabase, AskAnswer, Rows, Stop, Stopped, Tables, ASK_LIMIT};
use vam_spec::v1::AskAppDataRequest;

use super::answer::Answer;
use super::press::{own_machine, Call};
use super::shared;
use super::{not_changed, refused, reply_fault, Place, Published};
use crate::api::rate_limit::PerUserLimiter;
use crate::app_call::{
    app_folder_in, check_rate, data_in_the_session, guest_workspace_root, peek_rate, run_is_ending,
    Target,
};
use crate::app_queue::{queues, Turn};
use crate::driver::{self, AppHandlerCallError, VAM_CODE_UNIMPLEMENTED};
use crate::page_calls::Reply;
use crate::workflow::SqliteWorkflowStore;

/// How long VAM waits for the machine from the question's turn on (UA-R85): longer than the
/// machine takes, and shorter than a press next in line waits.
pub(crate) const MACHINE_WAIT: Duration = Duration::from_secs(12);
/// How long a reading waits for the list of tables, the line included (UA-R96).
const TABLES_WAIT: Duration = Duration::from_secs(5);
/// Why a reading has no tables while its app's line is full or slow.
pub(super) const TABLES_BUSY: &str = "the app is busy, read it again soon";
/// How often VAM looks whether the run was stopped meanwhile.
const LOOK_AT_RUN: Duration = Duration::from_millis(250);
/// The pause before another try to reach the machine.
const DIAL_PAUSE: Duration = Duration::from_millis(200);

const UPDATE_IMAGE: &str = "the machine image must be updated before agents can ask an app's data";

/// A question that passed its checks.
#[derive(Debug, Clone)]
pub(crate) struct Question {
    pub app: Published,
    pub query: String,
}

/// Questions are counted apart from presses, by agents and by people (UA-R84).
fn rate_limiter() -> &'static PerUserLimiter {
    static LIMITER: OnceLock<PerUserLimiter> = OnceLock::new();
    LIMITER.get_or_init(PerUserLimiter::new)
}

fn too_many(reply: &Reply) -> String {
    refused(
        "rate_limited",
        format_args!(
            "too many questions to this app in a minute, wait {} seconds; let one query count and add",
            reply.retry_after.unwrap_or(1)
        ),
    )
}

impl Question {
    /// The checks that come before any card (UA-R81). Counts nothing.
    pub(super) fn check(place: &Place, app: Published, query: String) -> Result<Self, Answer> {
        if app.manifest.data_folder.is_none() {
            return Err(refused(
                "app_no_database",
                "the app has no dataFolder, so it keeps no database: read the app for its data",
            )
            .into());
        }
        peek_rate(
            rate_limiter(),
            &place.owner,
            &app.page.page_id,
            Instant::now(),
        )
        .map_err(|reply| too_many(&reply))?;
        Ok(Question { app, query })
    }
}

/// Waits until the run of `call` is stopped or ends.
pub(super) async fn run_ended(store: &SqliteWorkflowStore, session_id: &str) {
    loop {
        tokio::time::sleep(LOOK_AT_RUN).await;
        if run_is_ending(store, session_id) {
            return;
        }
    }
}

/// Runs one question, and drops it when the run is stopped (UA-R82).
pub(super) async fn run(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    question: Question,
) -> Answer {
    let page = &question.app.page;
    if let Err(reply) = check_rate(rate_limiter(), &place.owner, &page.page_id, Instant::now()) {
        return Answer::refusal(not_changed(too_many(&reply)));
    }
    let asked = async {
        let (_turn, target) = if question.app.shared.is_some() {
            shared::for_question(store, call, place, &question.app)
                .await
                .map_err(Answer::refusal)?
        } else {
            in_the_runs_machine(store, call, &question.app).await?
        };
        ask_machine(&target, &question.app, Some(&question.query), MACHINE_WAIT)
            .await
            .map_err(|e| Answer::refusal(not_changed(no_answer(&e))))
    };
    let asked = tokio::select! {
        asked = asked => asked,
        () = run_ended(store, call.session_id) => {
            return Answer::refusal(not_changed(refused(
                "run_ended",
                "the run was stopped or has ended",
            )))
        }
    };
    match asked {
        Err(fault) => fault,
        Ok(AskAnswer::Rows(rows)) => answered(&question.query, &rows),
        Ok(AskAnswer::Stopped(stopped)) => stopped_answer(&stopped, file(&question.app)),
        Ok(AskAnswer::Tables(_)) => Answer::refusal(not_changed(no_answer(
            &AppHandlerCallError::Protocol(String::new()),
        ))),
    }
}

/// The turn of the run's workspace and its machine, with the app's data in it.
async fn in_the_runs_machine(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    app: &Published,
) -> Result<(Turn, Target), Answer> {
    let page = &app.page;
    let Ok(turn) = queues().call_turn(&page.space_id).await else {
        return Err(Answer::refusal(busy()));
    };
    // Looked at only now: the question may have waited in line for a while.
    let target = own_machine(store, call.session_id, call.run_id, &page.space_id)
        .map_err(|reply| Answer::refusal(not_changed(reply_fault(&reply))))?;
    data_in_the_session(
        store,
        &super::layout(),
        page,
        &app.manifest,
        &target.session_id,
    )
    .map_err(|reply| Answer::refusal(not_changed(reply_fault(&reply))))?;
    Ok((turn, target))
}

pub(super) fn busy() -> String {
    not_changed(refused(
        "query_busy",
        "the app was busy the whole time, ask again soon",
    ))
}

/// The file that the published version names. A `database` that breaks a rule counts as missing
/// (UA-R97).
fn file(app: &Published) -> Option<&str> {
    database(app)?.file.as_deref()
}

fn database(app: &Published) -> Option<&AppDatabase> {
    app.manifest.database.as_ref().ok()?.as_ref()
}

/// Asks the machine, which may take [`ASK_LIMIT`] at most. `query` is `None` for the tables.
async fn ask_machine(
    target: &Target,
    app: &Published,
    query: Option<&str>,
    wait: Duration,
) -> Result<AskAnswer, AppHandlerCallError> {
    let started = Instant::now();
    let vsock = vam_core::jail::vsock_uds_path(&target.vm_id);
    let folder = app_folder_in(&guest_workspace_root(&target.session_id), &app.page.path);
    let notes = database(app)
        .filter(|_| query.is_none())
        .and_then(|d| serde_json::to_vec(&d.tables).ok());
    let mut request = AskAppDataRequest {
        cwd: folder.to_string_lossy().into_owned(),
        data_folder: app.manifest.data_folder.clone().unwrap_or_default(),
        file: file(app).unwrap_or_default().to_string(),
        query: query.unwrap_or_default().to_string(),
        notes_json: notes.unwrap_or_default(),
        timeout: None,
    };
    let asked = async {
        let mut dials = 0;
        loop {
            let left = ASK_LIMIT.min(wait).saturating_sub(started.elapsed());
            request.timeout = Some(prost_types::Duration {
                seconds: left.as_secs() as i64,
                nanos: left.subsec_nanos() as i32,
            });
            let answer = driver::ask_app_data_on_guest(&vsock, &request, wait).await;
            dials += 1;
            // A dial that fails sent nothing, so it may be tried again while the guest settles.
            if !matches!(answer, Err(AppHandlerCallError::Dial(_))) || dials > 10 {
                return answer;
            }
            tokio::time::sleep(DIAL_PAUSE).await;
        }
    };
    tokio::time::timeout(wait, asked)
        .await
        .unwrap_or_else(|_| Err(AppHandlerCallError::Timeout(String::new())))
}

/// Why the machine gave no answer, for a question.
fn no_answer(e: &AppHandlerCallError) -> String {
    match e {
        AppHandlerCallError::Timeout(_) => refused(
            "query_busy",
            "the machine did not answer in time, ask again soon",
        ),
        e if is_too_old(e) => refused("machine_unavailable", UPDATE_IMAGE),
        _ => refused(
            "machine_unavailable",
            "the machine could not run the query, try again soon",
        ),
    }
}

/// Whether the machine does not know the request, or has no `vam-ask`.
fn is_too_old(e: &AppHandlerCallError) -> bool {
    matches!(e, AppHandlerCallError::Guest { code, .. } if *code == VAM_CODE_UNIMPLEMENTED)
}

/// UA-R91.
fn answered(query: &str, rows: &Rows) -> Answer {
    let ours = match (rows.cut, rows.rows.is_empty()) {
        (false, _) => "The query's answer from the app's data:",
        (true, false) => {
            "There was more than fits, so do not add up this list: let the query count and add. \
             The first rows:"
        }
        (true, true) => {
            "The first row alone is too big for an answer: choose fewer or shorter columns."
        }
    };
    let body = json!({
        "query": query,
        "columns": rows.columns,
        "rows": rows.rows,
        "cut": rows.cut,
    });
    Answer::of(ours, body.to_string())
}

/// UA-R86, UA-R88 to UA-R90, UA-R92. What SQLite or the app says stands in the app's part.
fn stopped_answer(stopped: &Stopped, file: Option<&str>) -> Answer {
    let (code, reason) = match stopped.why {
        Stop::NoFile => (
            "app_no_database",
            "the app has no SQLite file yet: press a button first",
        ),
        Stop::FileMissing => (
            "app_no_database",
            "the file that `database.file` names is not there: press a button first, or publish \
             the app again with the right file",
        ),
        Stop::FileOther => (
            "app_no_database",
            "the file that `database.file` names is not a SQLite file: publish the app again with \
             the right one",
        ),
        Stop::SeveralFiles => (
            "app_no_database",
            "the app has several SQLite files: publish the app again with `database.file` set to \
             one",
        ),
        Stop::TooManyEntries => (
            "app_no_database",
            "the data folder holds over 1,000 files, too many to look for the database: publish \
             the app again with `database.file` set",
        ),
        Stop::NoStatement => ("query_not_allowed", "there is no query in it"),
        Stop::SeveralStatements => (
            "query_not_allowed",
            "it holds more than one statement, send one",
        ),
        Stop::NotReading => (
            "query_not_allowed",
            "only one SELECT that reads is allowed; to change data, press a button of the app",
        ),
        Stop::Pragma => (
            "query_not_allowed",
            "PRAGMA and the pragma_ functions are not allowed; read the app for its tables",
        ),
        Stop::Parameter => (
            "query_not_allowed",
            "a parameter such as ?1 has no value here, write the value into the query",
        ),
        Stop::ZeroCharacter => ("query_not_allowed", "it holds a zero character"),
        Stop::SearchTable => (
            "query_not_allowed",
            "search tables (FTS5, R-Tree) can't be asked, ask the other tables",
        ),
        Stop::Sqlite => ("query_failed", "SQLite could not run the query"),
        Stop::TooSlow => (
            "query_too_slow",
            "it ran for over 5 seconds and was stopped: ask for less, such as a shorter period or \
             fewer joined tables",
        ),
        Stop::KeptChanging => (
            "query_busy",
            "the data kept changing while it was read, ask again soon",
        ),
        Stop::OutOfTime => (
            "query_busy",
            "there was no time left for it, ask again soon",
        ),
        Stop::CopyTooLarge => (
            "query_failed",
            "a write was cut off, and the database is over 256 MiB, too large to repair a copy: \
             press a button first, which lets SQLite repair the file",
        ),
        Stop::CopyNoRoom => (
            "query_failed",
            "a write was cut off, and there is no room to repair a copy: press a button first, \
             which lets SQLite repair the file",
        ),
    };
    let (label, detail) = match stopped.why {
        Stop::FileMissing | Stop::FileOther => ("`database.file`", file.unwrap_or_default()),
        Stop::SeveralFiles => ("The files", stopped.detail.as_str()),
        _ => ("SQLite's message", stopped.detail.as_str()),
    };
    let mut ours = not_changed(refused(code, reason));
    if !detail.is_empty() {
        ours.push_str(&format!(". {label}:"));
    }
    Answer {
        ours,
        app: detail.to_string(),
        failed: true,
        words: None,
    }
}

// ---- the tables of a reading (UA-R94 to UA-R96) ---------------------------------------------

/// The app's tables, or the words that say why they can't be listed. `None` for an app without a
/// data folder; the machine is not asked then.
pub(super) async fn tables(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    app: &Published,
) -> Option<Result<Tables, &'static str>> {
    app.manifest.data_folder.as_ref()?;
    let started = Instant::now();
    let listed = async {
        let _turn = queues()
            .call_turn(&app.page.space_id)
            .await
            .map_err(|_| TABLES_BUSY)?;
        let target = own_machine(store, call.session_id, call.run_id, &app.page.space_id).map_err(
            |reply| {
                if reply.error_code() == Some("run_ended") {
                    "the run was stopped or has ended"
                } else {
                    "VAM could not read its records"
                }
            },
        )?;
        list_tables(store, &target, app, started).await
    };
    Some(within_the_tables_wait(listed).await)
}

/// `listed`, given up after [`TABLES_WAIT`].
pub(super) async fn within_the_tables_wait(
    listed: impl std::future::Future<Output = Result<Tables, &'static str>>,
) -> Result<Tables, &'static str> {
    tokio::time::timeout(TABLES_WAIT, listed)
        .await
        .unwrap_or(Err(TABLES_BUSY))
}

/// Asks `target` for the app's tables, with what is left of the wait that began at `started`.
/// The caller holds the turn.
pub(super) async fn list_tables(
    store: &SqliteWorkflowStore,
    target: &Target,
    app: &Published,
    started: Instant,
) -> Result<Tables, &'static str> {
    data_in_the_session(
        store,
        &super::layout(),
        &app.page,
        &app.manifest,
        &target.session_id,
    )
    .map_err(|_| "the app's data can't be used right now")?;
    let left = TABLES_WAIT.saturating_sub(started.elapsed());
    match ask_machine(target, app, None, left).await {
        Ok(AskAnswer::Tables(tables)) => Ok(tables),
        Ok(AskAnswer::Stopped(stopped)) => Err(no_tables(stopped.why)),
        Err(AppHandlerCallError::Timeout(_)) => Err(TABLES_BUSY),
        Err(e) if is_too_old(&e) => Err(UPDATE_IMAGE),
        Ok(AskAnswer::Rows(_)) | Err(_) => Err("the machine could not list them"),
    }
}

fn no_tables(why: Stop) -> &'static str {
    match why {
        Stop::NoFile => "there is no database yet, press a button first",
        Stop::FileMissing => "the file that `database.file` names is not there yet",
        Stop::FileOther => "the file that `database.file` names is not a SQLite file",
        Stop::SeveralFiles => {
            "the app has several SQLite files, publish it again with `database.file` set"
        }
        Stop::TooManyEntries => {
            "the data folder holds over 1,000 files, publish the app again with `database.file` set"
        }
        Stop::TooSlow | Stop::KeptChanging | Stop::OutOfTime => {
            "the app is busy, read it again soon"
        }
        Stop::CopyTooLarge | Stop::CopyNoRoom => {
            "a write was cut off, press a button first, which lets SQLite repair the file"
        }
        _ => "the database can't be read, its file may be damaged",
    }
}
