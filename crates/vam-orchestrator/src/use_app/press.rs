//! Running a cleared `use_app` call (UA-R30 to UA-R35). A press takes the same path as a press by
//! the person: one at a time per workspace, the same time limit and the same saving of data. It
//! differs in where it may run, which is only the machine of the agent's own run, and in being
//! counted and recorded apart. A shared app's press runs in the app's own place instead, and
//! counts with the person's ([`shared::press`]).

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use prost_types::Struct;
use serde_json::json;
use vam_spec::app_press::PressedBy;

use super::answer::{self, Answer};
use super::ask;
use super::shared;
use super::{
    earlier_press, is_copy, is_question, not_changed, not_here, not_pressed, parse, place,
    press_hash, press_key, refused, reply_fault, unavailable, CheckedPress, Cleared, Place,
    Published, Request,
};
use crate::api::rate_limit::PerUserLimiter;
use crate::app_call::{
    self, busy_reply, check_rate, data_in_the_session, forward, refuse, run_is_ending, CallContext,
    Target,
};
use crate::app_queue::queues;
use crate::page_calls::{status, Begun, CallRow, Finish, NewCall, Reply};
use crate::page_publish;
use crate::page_share::Level;
use crate::session::ObservedState;
use crate::workflow::SqliteWorkflowStore;

/// How long a repeat waits for the first press, past the longest time a press may take.
const REPEAT_WAIT_EXTRA: Duration = Duration::from_secs(120);

/// The call as the machine sent it, with the session and the run that VAM knows it by.
pub(crate) struct Call<'a> {
    pub session_id: &'a str,
    pub run_id: &'a str,
    pub call_id: &'a str,
    pub args_digest: &'a str,
    pub args: &'a Struct,
}

/// Runs one call and gives the text for the model, and whether it failed.
pub(crate) async fn run(store: &SqliteWorkflowStore, call: &Call<'_>) -> (String, bool) {
    let answer = answer(store, call).await.unwrap_or_else(Answer::refusal);
    (
        answer.text(store, call.session_id, call.run_id),
        answer.failed,
    )
}

async fn answer(store: &SqliteWorkflowStore, call: &Call<'_>) -> Result<Answer, String> {
    let place = place(store, call.run_id).ok_or_else(not_here)?;
    let asking = is_question(call.args);
    if !asking {
        if let Some(row) = earlier_press(store, call.run_id, call.call_id).map_err(not_pressed)? {
            return repeat(store, call, &place, row).await;
        }
    }
    let cleared = store
        .use_app
        .take(call.session_id, call.call_id, call.args_digest);
    // Before anything is answered, pressed or asked (TA-R109).
    if let Some(cleared) = &cleared {
        shared::mark(store, call.session_id, cleared.words()).map_err(|fault| {
            if is_copy(call.args) {
                return crate::app_copy::not_copied(fault);
            }
            match (asking, call.args.fields.contains_key("button")) {
                (true, _) => not_changed(fault),
                (false, true) => not_pressed(fault),
                (false, false) => fault,
            }
        })?;
    }
    match cleared {
        Some(Cleared::Fault(fault)) => Ok(fault),
        Some(Cleared::List) => {
            let apps = super::apps(store, &place)?;
            let listed = shared::list(&apps, &shared::all(store, &place)?);
            shared::mark(store, call.session_id, listed.words)?;
            Ok(listed)
        }
        Some(Cleared::Read(app, None)) => read(store, call, &place, *app).await,
        Some(Cleared::Read(app, Some(at))) => {
            Ok(super::place::read(store, call, &place, *app, at).await)
        }
        Some(Cleared::Copy(app)) => Ok(crate::app_copy::take(store, call, &place, *app).await),
        Some(Cleared::Ask(question)) => Ok(ask::run(store, call, &place, *question).await),
        Some(Cleared::Press(press)) => Ok(run_press(store, call, &place, *press).await),
        // The gate saw a row that is gone, or VAM restarted since the check.
        Some(Cleared::Repeat) | None => {
            let changed = refused(
                "app_changed",
                "VAM no longer has the version it checked for this call, call again",
            );
            Err(if is_copy(call.args) {
                crate::app_copy::not_copied(changed)
            } else if asking {
                not_changed(changed)
            } else {
                not_pressed(changed)
            })
        }
    }
}

/// The app with the data a page open would use now (AP-R35) and the tables of its database
/// (UA-R94). Starts no app logic.
async fn read(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: Published,
) -> Result<Answer, String> {
    let tables = match app.shared {
        Some(_) => shared::tables(store, call, place, &app).await,
        None => ask::tables(store, call, &app).await,
    };
    // After a card or the line the person may have lost the app (TA-R107).
    if app.shared.is_some() {
        shared::check_again(store, &shared::Asker::new(call, place), &app, Level::Look)
            .map_err(|reply| not_changed(super::reply_fault(&reply)))?;
    }
    let data = crate::app_call_page::open_data(store, &app.page).map_err(|_| unavailable())?;
    let layout = super::layout();
    tokio::task::spawn_blocking(move || {
        let data = page_publish::app_data_value(
            &layout,
            &app.page,
            app.manifest.snapshot.as_deref(),
            data,
        )
        .map_err(|e| {
            tracing::warn!("app {} data not readable: {e}", app.page.page_id);
            unavailable()
        })?;
        Ok(answer::read(&app, data, tables, None))
    })
    .await
    .map_err(|_| unavailable())?
}

// ---- a press --------------------------------------------------------------------------------

/// The agents' presses and reads of a place, counted apart from the person's (UA-R32).
pub(super) fn rate_limiter() -> &'static PerUserLimiter {
    static LIMITER: OnceLock<PerUserLimiter> = OnceLock::new();
    LIMITER.get_or_init(PerUserLimiter::new)
}

pub(super) fn too_many_presses(mut reply: Reply) -> Reply {
    reply.body["message"] = json!(
        "too many presses of this app in a minute; if the button takes a list, send many rows in one press"
    );
    reply
}

/// Ends the row of a press whose task was dropped before it had an answer, so that a repeat of
/// the call is told and does not wait.
pub(super) struct RowGuard<'a> {
    pub(super) store: &'a SqliteWorkflowStore,
    pub(super) call_id: String,
}

impl Drop for RowGuard<'_> {
    fn drop(&mut self) {
        // A row that already ended is left alone.
        let mut reply = Reply::error(
            503,
            "Unavailable",
            "machine_unavailable",
            "the press was cut short because the machine or VAM stopped",
        );
        reply.unsure = true;
        let cut_short = Finish {
            status: status::FAILED,
            error_code: Some("machine_unavailable"),
            exit_code: None,
            stderr_tail: None,
            session_id: None,
            cold_start: false,
            release_key: false,
        };
        let _ = self
            .store
            .finish_app_call(&self.call_id, &cut_short, &reply);
    }
}

async fn run_press(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    press: CheckedPress,
) -> Answer {
    let page = &press.app.page;
    let new = NewCall {
        page_id: &page.page_id,
        version: page.current_version,
        space_id: &page.space_id,
        user_id: &place.owner,
        action: &press.button,
        key: Some(&press_key(call.run_id, call.call_id)),
        input_sha256: &press.input_sha256,
        input_bytes: press.input_bytes,
        agent_run: Some(call.run_id),
    };
    // `page` is the one that the gate checked.
    let begun = store.begin_checked_app_call(&new, Some(&page.owner_user_id));
    let call_id = match begun {
        Ok(Begun::New { call_id }) => call_id,
        Ok(Begun::Existing(row)) => {
            return repeat(store, call, place, *row)
                .await
                .unwrap_or_else(Answer::refusal)
        }
        Err(_) => return Answer::refusal(not_pressed(unavailable())),
    };
    // The files of a shared app's place are not the agent's, so no path of them is named.
    let shared = press.app.shared.is_some();
    let snapshot =
        answer::snapshot_file(page, press.app.manifest.snapshot.as_deref()).filter(|_| !shared);
    let refusal = if shared {
        shared::press(store, call, place, press, &call_id).await
    } else {
        let guard = RowGuard {
            store,
            call_id: call_id.clone(),
        };
        go(store, call, place, press, &guard.call_id).await
    };
    match (store.app_call(&call_id), refusal) {
        (Ok(Some(row)), _) => answer::pressed(&row, snapshot.as_deref(), shared),
        // A refused press over the limit leaves no row (team-apps TA-R172).
        (Ok(None), Some(reply)) => Answer::refusal(not_pressed(reply_fault(&reply))),
        // The press may have run and its record can't be read.
        _ => Answer::refusal(format!("{}; {}", unavailable(), answer::MAY_HAVE_SAVED)),
    }
}

/// Runs the press and ends its row. Gives the answer of one that was refused.
async fn go(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    press: CheckedPress,
    call_id: &str,
) -> Option<Reply> {
    let page = press.app.page;
    let agent = match app_call::runnable_agent(store, &page) {
        Ok(agent) => agent,
        Err(reply) => return Some(refuse(store, call_id, reply)),
    };
    if let Err(reply) = check_rate(rate_limiter(), &place.owner, &page.page_id, Instant::now()) {
        return Some(refuse(store, call_id, too_many_presses(reply)));
    }
    let _turn = match queues().call_turn(&page.space_id).await {
        Ok(turn) => turn,
        Err(busy) => return Some(refuse(store, call_id, busy_reply(busy))),
    };
    // Looked at only now: the press may have waited in line for a while.
    let target = match own_machine(store, call.session_id, call.run_id, &page.space_id) {
        Ok(target) => target,
        Err(reply) => return Some(refuse(store, call_id, reply)),
    };
    // The workspace may be going by now, as an open looks again (DS-R444).
    if let Err(reply) = app_call::runnable_agent(store, &page) {
        return Some(refuse(store, call_id, reply));
    }
    match store.get_page_any_owner(&page.page_id) {
        // Not either when a share moved the app meanwhile: no agent reaches it there.
        Ok(Some(now))
            if now.current_version == page.current_version && now.space_id == page.space_id => {}
        Ok(_) => {
            return Some(refuse(
                store,
                call_id,
                Reply::error(
                    409,
                    "FailedPrecondition",
                    "app_changed",
                    "the app was published again or deleted since VAM checked this press, call again",
                ),
            ));
        }
        Err(_) => return Some(refuse(store, call_id, app_call::storage_unavailable())),
    }
    let session = &target.session_id;
    if let Err(reply) =
        data_in_the_session(store, &super::layout(), &page, &press.app.manifest, session)
    {
        return Some(refuse(store, call_id, reply));
    }
    let ctx = CallContext {
        call_id: call_id.to_string(),
        space_id: page.space_id.clone(),
        owner: place.owner.clone(),
        caller: place.owner.clone(),
        agent,
        manifest: press.app.manifest,
        action: press.button,
        input: press.input,
        at: press.at,
        started: Instant::now(),
        by: PressedBy::Agent {
            name: agent_name(store, place),
        },
        page,
    };
    unsent(forward(store, &ctx, &target).await)
}

/// What `forward` answered, if it can have left no row: only a row that is gone is answered from
/// this, a refusal of the press before it was sent.
pub(super) fn unsent(reply: Reply) -> Option<Reply> {
    matches!(
        reply.error_code(),
        Some("app_data_unavailable" | "approvers_only")
    )
    .then_some(reply)
}

/// The name of the run's agent, or "" when it can't be read (UA-R30).
pub(super) fn agent_name(store: &SqliteWorkflowStore, place: &Place) -> String {
    store
        .get_agent_record_admitted(&place.agent_urn, &place.owner, true)
        .ok()
        .and_then(|record| record.spec)
        .map(|spec| spec.display_name.trim().to_string())
        .unwrap_or_default()
}

/// The machine of the agent's own run, and no other (UA-R31): a run that was stopped or has ended
/// presses nothing.
pub(crate) fn own_machine(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    space_id: &str,
) -> Result<Target, Reply> {
    let bound = store
        .find_run_id_for_session(session_id)
        .map_err(|_| app_call::storage_unavailable())?;
    let live = store
        .live_session_on_workspace(space_id)
        .map_err(|_| app_call::storage_unavailable())?;
    live.filter(|live| {
        live.session_id == session_id
            && live.state == ObservedState::Running
            && bound.as_deref() == Some(run_id)
            && !run_is_ending(store, session_id)
    })
    .map(|live| Target {
        session_id: live.session_id,
        vm_id: live.vm_id,
        cold_start: false,
    })
    .ok_or_else(run_has_ended)
}

pub(super) fn run_has_ended() -> Reply {
    Reply::error(
        409,
        "FailedPrecondition",
        "run_ended",
        "the run was stopped or has ended",
    )
}

// ---- the same call again (UA-R33) -----------------------------------------------------------

/// The first answer of a call that was already made, once there is one.
async fn repeat(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    mut row: CallRow,
) -> Result<Answer, String> {
    // What was sent has been deleted, so this can't be told from another press.
    if row.input_sha256.is_none() {
        return Err(format!(
            "{}; {}",
            refused(
                "app_bad_request",
                "this call id was already used, and what it sent is deleted"
            ),
            answer::MAY_HAVE_SAVED
        ));
    }
    let same = match parse(call.args) {
        Ok(Request::Press {
            app,
            button,
            values,
            at,
        }) => {
            let hash = press_hash(&app, &button, &values, at.as_ref());
            row.input_sha256.as_deref() == Some(hash.as_str())
        }
        _ => false,
    };
    if !same {
        return Err(not_pressed(refused(
            "app_bad_request",
            "this call id was already used for another press",
        )));
    }
    // The stored answer holds the app's words too.
    let placed = store
        .is_app_place(&row.space_id)
        .map_err(|_| format!("{}; {}", unavailable(), answer::MAY_HAVE_SAVED))?;
    // Who has lost the level gets no stored answer, and the chat no mark (TA-R107).
    if placed {
        shared::may_repeat(store, place, &row)?;
    }
    let words = row
        .page_id
        .as_deref()
        .filter(|_| placed)
        .map(shared::words_of);
    shared::mark(store, call.session_id, words)
        .map_err(|fault| format!("{fault}; {}", answer::MAY_HAVE_SAVED))?;
    let deadline = Instant::now()
        + Duration::from_secs(crate::app_manifest::call_max_secs())
        + REPEAT_WAIT_EXTRA;
    while row.status == status::RUNNING {
        if Instant::now() >= deadline {
            return Err(format!(
                "{}; {}",
                refused("app_busy", "this press is still running"),
                answer::MAY_HAVE_SAVED
            ));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let may_have_saved = || format!("{}; {}", unavailable(), answer::MAY_HAVE_SAVED);
        row = match store.app_call(&row.call_id) {
            Ok(Some(next)) => next,
            // The app is there and the row is not: a refused press over the limit (team-apps
            // TA-R172).
            Ok(None) if app_is_there(store, &row) => {
                return Err(not_pressed(refused(
                    "rate_limited",
                    "the press was refused, as were many of this app in the last minute",
                )))
            }
            _ => return Err(may_have_saved()),
        };
    }
    // And the level may have gone while this waited.
    if placed {
        shared::may_repeat(store, place, &row)?;
    }
    let snapshot = snapshot_of(store, &row).filter(|_| !placed);
    Ok(answer::pressed(&row, snapshot.as_deref(), placed))
}

/// Whether the app that `row` was made for still exists.
fn app_is_there(store: &SqliteWorkflowStore, row: &CallRow) -> bool {
    let page = row.page_id.as_deref();
    page.is_some_and(|id| matches!(store.get_page_any_owner(id), Ok(Some(_))))
}

/// The data file of the app version a press ran on.
fn snapshot_of(store: &SqliteWorkflowStore, row: &CallRow) -> Option<String> {
    let page = store.get_page_any_owner(row.page_id.as_deref()?).ok()??;
    let version = store.get_page_version(&page.page_id, row.version?).ok()??;
    let manifest =
        app_call::read_pinned_manifest(&super::layout(), &page, &version.manifest_hash).ok()?;
    answer::snapshot_file(&page, manifest.snapshot.as_deref())
}
