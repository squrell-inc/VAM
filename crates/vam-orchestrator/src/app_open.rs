//! An open of an app made of files, and a stay (full-apps FA-R150 to FA-R158, FA-R165, FA-R168,
//! FA-R169). The route (`api/page_calls.rs`) checks the scope, the body and the page.
//!
//! An open wakes the app's machine, asks the core for one look with the files of the published
//! version, and draws the page from what it says. An app with screens is opened at a place, its
//! first screen when none is asked for (FA-R255, FA-R256). The steps, in order:
//!
//! 1. Who may open (as a press), the rate of this route, and the place against the published
//!    version, so that a wrong one starts no machine.
//! 2. The open's place, last in the Space's line (`app_queue`). In it: the page, the Space and
//!    who may open are read again, then the data, the machine ([`machine_for_open`]) and the look.
//!    A run's machine that is on its way up or away gives the place back, and the open tries
//!    again. All of that waiting ends after [`OPEN_WAIT`].
//! 3. A look that says that tables, changes or a repair are missing gets one prepare, the one
//!    request of an open that saves (FA-R153).
//! 4. The place goes back, and the page is drawn.
//!
//! An app in its own place keeps what a good look saw for the next opens (team-apps TA-R56,
//! TA-R57): they check who asks, draw from it and take no place and ask no machine. `app_queue`
//! drops it when anyone but an open takes the place.
//!
//! An open writes no call row, so it is on no receipt (FA-R158). It runs in its own task, so a
//! caller that hangs up does not leave a machine half started (FA-R169).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use vam_spec::app_core::{code, CoreAsk, CoreError, Needs};
use vam_spec::app_files::Files;
use vam_spec::app_place::{self, At};
use vam_spec::small_app::{is_small_app, page_data};
use vam_storage::{Cause, Drive9Layout};

use crate::api::rate_limit::PerUserLimiter;
use crate::app_call::{
    self, busy_reply, core_refusal, data_before_a_start, data_in_the_session, has_data, let_in,
    machine_for_open, may_press, node_layout, off_the_runtime, pinned_manifest, unanswered, NotNow,
    SessionNeed, Target, BY_VAM, OPEN_CAP,
};
use crate::app_call_page::{node_theme, with_page, DRAW_BUDGET};
use crate::app_data::{CheckpointOutcome, Permit};
use crate::app_manifest::AppManifest;
use crate::app_queue::{queues, Busy, KeptLook, Opening, ScreenKey, HEAD_WAIT};
use crate::data_sets::saving::Why;
use crate::manager::SessionManager;
use crate::page_calls::{status, Reply};
use crate::page_publish::{self, AppData};
use crate::page_share::Level;
use crate::pages::PageRow;
use crate::small_app::{self, Answered, OPEN_LOOK_GRACE};
use crate::timing::{app_cold, app_finish, app_part, app_timed, AppPart, AppTimer};
use crate::workflow::SqliteWorkflowStore;

/// Opens and stays a minute, per user per page (FA-R168).
pub(crate) const OPENS_PER_MINUTE: u32 = 120;
/// Opens and stays a user may send at once on a page before the rate applies (FA-R168).
pub(crate) const OPEN_BURST: u32 = 20;
/// How long an open waits for its place, and for a run's machine, in all (FA-R159).
const OPEN_WAIT: Duration = HEAD_WAIT;
/// How long an open that gave its place back waits before it asks again.
const AGAIN_AFTER: Duration = Duration::from_millis(100);

/// An open that reached the route: the checked page and who asks.
pub(crate) struct OpenJob {
    pub store: Arc<SqliteWorkflowStore>,
    pub manager: SessionManager,
    pub page: PageRow,
    /// The authenticated caller's owner id.
    pub caller: String,
    /// The `at` of the body, as it was sent.
    pub at: Option<Value>,
}

/// What an open saw: the data, and the version and machine it saw them with.
pub(crate) struct Seen {
    /// The page as it was in the open's place; its `current_version` is the one looked at.
    page: PageRow,
    manifest_hash: String,
    /// The data by question, as a page keeps and draws it.
    data: Value,
    session_id: String,
    cold_start: bool,
    /// The place that was looked at, of an app with screens.
    place: Option<Place>,
    /// When the look began: what a kept answer's age counts from (team-apps TA-R57).
    began: tokio::time::Instant,
}

impl Seen {
    /// What of this is kept for the next opens.
    fn to_keep(&self) -> KeptLook {
        KeptLook {
            version: self.page.current_version,
            manifest_hash: self.manifest_hash.clone(),
            data: self.data.clone(),
            place: self.place.clone(),
            session_id: self.session_id.clone(),
            began: self.began,
        }
    }
}

/// A place that a machine was asked for and answered: as it is drawn, and as the answer of a
/// route says it, with the title of the screen.
#[derive(Clone)]
pub(crate) struct Place {
    pub at: At,
    pub told: Value,
}

/// The place that a request asks for in one version.
struct Asked {
    /// The `page.json` that the version pins.
    routes: Value,
    /// `sent`, or the first screen. `None`: an app without screens.
    at: Option<At>,
}

/// Why an open has no data (yet).
enum NotSeen {
    /// Give the place back and try again.
    Later,
    /// The app is in this workspace now: go on in its line.
    Moved(String),
    No(Reply),
}

impl From<Reply> for NotSeen {
    fn from(reply: Reply) -> Self {
        NotSeen::No(reply)
    }
}

/// Opens an app: its answer, never an error. The work runs in a task of its own.
pub(crate) async fn open(job: OpenJob) -> Reply {
    if let Err(reply) = at_the_door(&job.store, &job.page, &job.caller) {
        return reply;
    }
    // Refused before a machine starts (FA-R255). The place is checked again in the open's turn.
    if job.at.is_some() {
        if let Err(reply) = asked(&job.store, &job.page, job.at.as_ref()) {
            return reply;
        }
    }
    let timer = AppTimer::start("open", &job.page.page_id);
    let task = tokio::spawn(app_timed(timer.clone(), async move {
        let started = std::time::Instant::now();
        let reply = match looked(&job).await {
            Ok(seen) => drawn(&job.store, seen, started).await,
            Err(reply) => reply,
        };
        app_finish(&timer, reply.http_status);
        reply
    }));
    task.await.unwrap_or_else(|_| {
        Reply::error(
            500,
            "Internal",
            "internal_error",
            "the open stopped unexpectedly",
        )
    })
}

/// A stay (FA-R165): `None` is the 204, also when there is no machine it could keep awake.
/// It never starts a machine, never waits and asks the machine nothing.
pub(crate) fn stay(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    caller: &str,
    now: i64,
) -> Option<Reply> {
    if let Err(reply) = at_the_door(store, page, caller) {
        return Some(reply);
    }
    match store.note_stay(&page.space_id, now) {
        Ok(_) => None,
        Err(e) => {
            tracing::warn!(page = %page.page_id, "a stay was not noted: {e}");
            Some(app_call::storage_unavailable())
        }
    }
}

/// The place that `sent` names in the version of `page` that is published, checked against the
/// routes that it pins.
fn asked(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    sent: Option<&Value>,
) -> Result<(String, Asked), Reply> {
    let version = store
        .get_page_version(&page.page_id, page.current_version)
        .map_err(|_| app_call::storage_unavailable())?
        .ok_or_else(app_call::storage_unavailable)?;
    let routes = off_the_runtime(|| {
        page_publish::read_app_file(
            &node_layout(),
            &page.space_id,
            &version.manifest_hash,
            crate::app_manifest::MANIFEST_FILE,
        )
    })
    .ok()
    .flatten()
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    .ok_or_else(|| {
        tracing::warn!(page = %page.page_id, "the published page.json was not read");
        app_call::storage_unavailable()
    })?;
    let at = match sent {
        Some(sent) => Some(app_place::check(&routes, sent).map_err(|wrong| {
            let words = format!("{} {}", wrong.field, wrong.words);
            Reply::error(400, "InvalidArgument", "input_invalid", words)
                .with("field", Value::String(wrong.field))
        })?),
        None => app_place::first(&routes),
    };
    Ok((version.manifest_hash, Asked { routes, at }))
}

/// The place that the machine answered, `told`, if it is to be believed (FA-R266): it passes
/// FA-R255 for the version that ran and differs from the place `asked` for in nothing but the
/// value `page`. Its title comes from the pinned `page.json`. `Ok(None)`: an app without screens,
/// and no place. `Err`: the answer is damaged.
pub(crate) fn believed(
    routes: &Value,
    asked: Option<&At>,
    told: Option<&At>,
) -> Result<Option<Place>, ()> {
    let (asked, told) = match (asked, told) {
        (None, None) => return Ok(None),
        (Some(asked), Some(told)) => (asked, told),
        _ => return Err(()),
    };
    let sent = serde_json::to_value(told).map_err(|_| ())?;
    let at = app_place::check(routes, &sent).map_err(|_| ())?;
    // A whole number is compared exactly, so that no other record passes for the one asked for.
    let same =
        |a: &Value, b: &Value| a == b || (a.is_f64() || b.is_f64()) && a.as_f64() == b.as_f64();
    let values = at.values.len() == asked.values.len()
        && asked.values.iter().all(|(name, asked)| {
            at.values.get(name).is_some_and(|got| {
                same(asked, got) || name == "page" && asked.is_i64() && got.is_i64()
            })
        });
    if !values || at.screen != asked.screen || told.menu != asked.menu || at.back != asked.back {
        return Err(());
    }
    let told = told_of(routes, &at);
    Ok(Some(Place { at, told }))
}

/// `at` as an answer names it, with the title from the pinned `page.json`.
pub(crate) fn told_of(routes: &Value, at: &At) -> Value {
    json!({
        "screen": &at.screen,
        "title": app_place::title(routes, &at.screen),
        "values": &at.values,
        "menu": &at.menu,
        "back": at.back,
    })
}

/// Whether `page` is an app that can be opened: an old app has no look (FA-R150).
fn opens(page: &PageRow) -> bool {
    page.kind == "app" && is_small_app(&page.path)
}

/// Who may open and keep awake (FA-R150), then the rate of this route (FA-R168).
fn at_the_door(store: &SqliteWorkflowStore, page: &PageRow, caller: &str) -> Result<(), Reply> {
    let caller = may_press(store, page, caller, Level::Look, opens)?.caller;
    check_open_rate(limiter(), &caller, &page.page_id, std::time::Instant::now())
}

/// The buckets of opens and stays. A press has its own, so neither counts for the other.
fn limiter() -> &'static PerUserLimiter {
    static LIMITER: OnceLock<PerUserLimiter> = OnceLock::new();
    LIMITER.get_or_init(PerUserLimiter::new)
}

fn check_open_rate(
    limiter: &PerUserLimiter,
    user_id: &str,
    page_id: &str,
    now: std::time::Instant,
) -> Result<(), Reply> {
    limiter
        .try_take_burst(
            &app_call::rate_key(user_id, page_id),
            OPENS_PER_MINUTE,
            OPEN_BURST,
            "app_open",
            now,
        )
        .map_err(app_call::rate_limited)
}

/// Waits for the open's place and looks, within [`OPEN_WAIT`] for all the waiting (FA-R159).
/// In an app's own place an earlier look may answer in its stead (team-apps TA-R56).
pub(crate) async fn looked(job: &OpenJob) -> Result<Seen, Reply> {
    let until = tokio::time::Instant::now() + OPEN_WAIT;
    // After a wait, who is no longer let in is told that and not that the app is busy
    // (team-apps TA-R45).
    let busy = |why| match let_in(&job.store, &job.page.page_id, &job.caller, Level::Look) {
        Ok(_) => busy_reply(why),
        Err(reply) => reply,
    };
    let mut space = job.page.space_id.clone();
    loop {
        // Only in an app's own place does nothing change without a turn there.
        let in_place = job.store.is_app_place(&space);
        let key = in_place
            .map_err(|_| app_call::storage_unavailable())?
            .then(|| ScreenKey::of(job.at.as_ref()));
        let asked_at = std::time::Instant::now();
        let opening = queues().open_turn_or_kept(&space, key.clone(), until).await;
        let opening = opening.map_err(busy)?;
        app_part(AppPart::Line, asked_at);
        let seen = match opening {
            Opening::Turn(turn) => {
                let seen = in_the_turn(job, &space).await;
                // Kept while the place is still this open's. A look that failed is not.
                if let (Some(key), Ok(seen)) = (key, &seen) {
                    turn.keep(key, seen.to_keep());
                }
                drop(turn);
                seen
            }
            Opening::Kept(look) => match from_kept(job, &space, &look) {
                Ok(Some(seen)) => Ok(seen),
                // Of a version that is not the published one: look again.
                Ok(None) => {
                    queues().forget(&space, &look);
                    continue;
                }
                Err(not) => Err(not),
            },
        };
        match seen {
            Ok(seen) => return Ok(seen),
            Err(NotSeen::No(reply)) => return Err(reply),
            // The app moved: on in its new line, within the same time (team-apps TA-R9).
            Err(NotSeen::Moved(to)) => space = to,
            Err(NotSeen::Later) => {
                let again = tokio::time::Instant::now() + AGAIN_AFTER;
                let waiting = std::time::Instant::now();
                tokio::time::sleep_until(again.min(until)).await;
                app_part(AppPart::Line, waiting);
                // A free place is given after the time too, so the time is looked at here.
                if tokio::time::Instant::now() >= until {
                    return Err(busy(Busy::Timeout));
                }
            }
        }
    }
}

/// The answer to an open from what an earlier one saw (team-apps TA-R56): no place in the line,
/// no machine, and it counts as an open for the machine's sleep. `None`: what is kept is of
/// another version than the published one.
fn from_kept(job: &OpenJob, space: &str, look: &KeptLook) -> Result<Option<Seen>, NotSeen> {
    let store = &job.store;
    let page = store
        .get_page_any_owner(&job.page.page_id)
        .map_err(|_| app_call::storage_unavailable())?
        .ok_or_else(crate::page_data::page_not_found)?;
    if page.space_id != space {
        return Err(NotSeen::Moved(page.space_id));
    }
    // Asked right before the answer, so after any wait (TA-R45).
    may_press(store, &page, &job.caller, Level::Look, opens)?;
    if page.current_version != look.version {
        return Ok(None);
    }
    store.app_use.opened(&look.session_id, crate::spaces::now());
    Ok(Some(Seen {
        page,
        manifest_hash: look.manifest_hash.clone(),
        data: look.data.clone(),
        place: look.place.clone(),
        session_id: look.session_id.clone(),
        cold_start: false,
        began: look.began,
    }))
}

/// What an open does in its place in the line of `space`. All is read again: it may have waited.
async fn in_the_turn(job: &OpenJob, space: &str) -> Result<Seen, NotSeen> {
    let store = &job.store;
    let page = store
        .get_page_any_owner(&job.page.page_id)
        .map_err(|_| app_call::storage_unavailable())?
        .ok_or_else(crate::page_data::page_not_found)?;
    if page.space_id != space {
        return Err(NotSeen::Moved(page.space_id));
    }
    // Asked at the turn, so after any wait (team-apps TA-R45).
    let may = may_press(store, &page, &job.caller, Level::Look, opens)?;
    // The version may be a newer one than at the door, so the place is checked against it.
    let (manifest_hash, place) = asked(store, &page, job.at.as_ref())?;
    let manifest = pinned_manifest(store, &page).await?;
    let layout = node_layout();
    data_before_a_start(store, &layout, &page, &manifest).await?;
    let need = SessionNeed {
        store,
        manager: &job.manager,
        space_id: &page.space_id,
        owner: &may.owner,
        agent: &may.agent,
        label: crate::spaces::mint_id("app-open-"),
        cap: OPEN_CAP,
    };
    let starting = std::time::Instant::now();
    let target = machine_for_open(&need).await.map_err(|not| match not {
        NotNow::Later => NotSeen::Later,
        NotNow::No(reply) => NotSeen::No(reply),
    });
    app_part(AppPart::Machine, starting);
    let target = target?;
    if target.cold_start {
        app_cold();
    }
    // Opens count as use, also one that fails from here on (FA-R166).
    store
        .app_use
        .opened(&target.session_id, crate::spaces::now());
    // What was not sent is left to the core, which takes the first screen then.
    let sent = job.at.as_ref().and(place.at.clone());
    let began = tokio::time::Instant::now();
    let looked = look_in(
        store,
        &layout,
        &page,
        &manifest,
        &manifest_hash,
        &target,
        sent,
    )
    .await;
    store
        .app_use
        .opened(&target.session_id, crate::spaces::now());
    let (data, told) = looked?;
    let place = believed(&place.routes, place.at.as_ref(), told.as_ref()).map_err(|()| {
        tracing::warn!(page = %page.page_id, "the core answered another place than asked for");
        bad_output("the core's answer is for another place than the one asked for")
    })?;
    Ok(Seen {
        page,
        manifest_hash,
        data,
        session_id: target.session_id,
        cold_start: target.cold_start,
        place,
        began,
    })
}

/// The look of an open, once there is a machine: the data of the place `sent`, and the place
/// that the core says it is of, which the caller has to check with [`believed`]. The machine
/// holds the app's data, and the files are those of the version stored as `manifest_hash`. The
/// caller holds the Space's turn. An agent's `use_app` calls it too, on its run's own machine.
pub(crate) async fn look_in(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    page: &PageRow,
    manifest: &AppManifest,
    manifest_hash: &str,
    target: &Target,
    sent: Option<At>,
) -> Result<(Value, Option<At>), Reply> {
    data_in_the_session(store, layout, page, manifest, &target.session_id)?;
    let has_data = has_data(store, layout, page)?;
    // The files of the published version, never those of the workspace (FA-R40).
    let files = off_the_runtime(|| small_app::pinned_files(layout, &page.space_id, manifest_hash))
        .map_err(|why| {
            tracing::warn!(page = %page.page_id, why, "the published files were not read");
            app_call::storage_unavailable()
        })?;
    // Nothing is saved after a look (FA-R41), also not by what an earlier request left open in a
    // run's machine.
    store.app_data.take_back(&target.session_id);
    look(store, page, target, files, has_data, sent).await
}

/// One look at the app's data, and the one prepare that a look can ask for (FA-R153).
async fn look(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    target: &Target,
    files: Files,
    has_data: bool,
    at: Option<At>,
) -> Result<(Value, Option<At>), Reply> {
    let asked = CoreAsk::Look {
        data_folder: String::new(),
        at: at.clone(),
    };
    let answered = small_app::ask_within(
        target,
        &page.path,
        files.clone(),
        asked,
        has_data,
        OPEN_LOOK_GRACE,
    )
    .await
    .map_err(unanswered)?;
    if answered.answer.ok {
        return screen(answered).ok_or_else(|| bad_output("the core's answer has no data"));
    }
    if !asks_for_a_prepare(answered.answer.error.as_ref()) {
        return Err(refused(answered.answer.error));
    }
    let Some(needs) = answered.core.needs else {
        return Err(bad_output(
            "the core does not say what the app's data needs",
        ));
    };
    prepare(store, page, target, files, has_data, needs, at).await
}

/// Sends the prepare that makes the tables, runs the missing changes or repairs, and allows the
/// one save that follows it, by VAM and by no press. A save that fails is only logged: the next
/// press or the end of the machine saves (DS-R226).
async fn prepare(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    target: &Target,
    files: Files,
    has_data: bool,
    needs: Needs,
    at: Option<At>,
) -> Result<(Value, Option<At>), Reply> {
    let permit = Permit {
        page_id: page.page_id.clone(),
        why: Why {
            cause: match needs {
                Needs::Repair => Cause::AgentEdit,
                Needs::Tables | Needs::Changes => Cause::TablesChanged,
            },
            who: BY_VAM.to_string(),
            press: None,
        },
    };
    let (answered, saved) =
        small_app::prepare(store, target, &page.path, files, has_data, at, permit).await;
    let answered = answered.map_err(unanswered)?;
    if !answered.answer.ok {
        // The changes are not asked for twice.
        if asks_for_a_prepare(answered.answer.error.as_ref()) {
            return Err(bad_output(
                "the app's data still needs a prepare after one ran",
            ));
        }
        return Err(refused(answered.answer.error));
    }
    if !matches!(saved, Some(CheckpointOutcome::Durable { .. })) {
        tracing::warn!(page = %page.page_id, ?saved, "what an open prepared was not saved");
    }
    let core = answered.core.clone();
    // The record can be gone only after the changes ran (FA-R257).
    if core.gone {
        return Err(core_refusal(Some(CoreError {
            code: code::NOT_THERE.to_string(),
            message: "This is no longer here.".to_string(),
        })));
    }
    // Without data, the changes are saved and a question failed after them (FA-R44).
    screen(answered).ok_or_else(|| {
        core_refusal(Some(CoreError {
            code: code::APP_FAULTS.to_string(),
            message: small_app::saved_unseen(&core),
        }))
    })
}

/// The data of an answer, as a page keeps and draws it, and the place that it says it is of.
fn screen(answered: Answered) -> Option<(Value, Option<At>)> {
    let state = answered.answer.state?;
    let data = page_data(state, &answered.core.more, &answered.core.pages);
    Some((data, answered.core.at))
}

fn asks_for_a_prepare(error: Option<&CoreError>) -> bool {
    error.is_some_and(|error| error.code == code::NEEDS_PREPARE)
}

/// What the core refused, in the codes of a press. A change that failed has a code of its own
/// on an open (FA-R155).
fn refused(error: Option<CoreError>) -> Reply {
    let mut reply = core_refusal(error);
    if reply.body.get("appCode").and_then(Value::as_str) == Some(code::CHANGE_FAILED) {
        reply.body["errorCode"] = json!("app_change_failed");
    }
    reply
}

fn bad_output(words: &str) -> Reply {
    Reply::error(422, "InvalidArgument", "handler_bad_output", words)
}

/// The answer of an open that worked (FA-R154), with the page drawn from the data of the look
/// and the blocks of the version it looked at. Holds no place in the line.
pub(crate) async fn drawn(
    store: &Arc<SqliteWorkflowStore>,
    seen: Seen,
    started: std::time::Instant,
) -> Reply {
    let Seen {
        page,
        manifest_hash,
        data,
        session_id,
        cold_start,
        place,
        began: _,
    } = seen;
    let mut reply = Reply::ok(json!({
        "status": status::OK,
        "coldStart": cold_start,
        "durationMs": started.elapsed().as_millis() as u64,
    }));
    let at = place.map(|place| {
        reply.body["at"] = place.told;
        place.at
    });
    let draw = page_publish::read_app_rendered_guarded(
        node_layout(),
        page.space_id.clone(),
        manifest_hash,
        page.path.clone(),
        AppData::Call(data),
        at,
        node_theme(store),
    );
    let draw = async { draw.await.map(|drawn| drawn.map_err(String::from)) };
    let reply = with_page(
        reply,
        &page.page_id,
        page.current_version,
        DRAW_BUDGET,
        draw,
    )
    .await;
    // An open is over when its answer is ready (FA-R166).
    store.app_use.opened(&session_id, crate::spaces::now());
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::auth::app_key_allows;
    use crate::data_sets::test_node::Node;
    use crate::page_share::Audience;
    use axum::http::Method;

    /// FA-R168.
    #[test]
    fn opens_and_stays_have_20_at_once_then_120_a_minute() {
        let limiter = PerUserLimiter::new();
        let now = std::time::Instant::now();
        for n in 0..OPEN_BURST {
            assert!(
                check_open_rate(&limiter, "u", "pg", now).is_ok(),
                "call {n}"
            );
        }
        let reply = check_open_rate(&limiter, "u", "pg", now).expect_err("the 21st at once");
        assert_eq!(
            (reply.http_status, reply.error_code()),
            (429, Some("rate_limited"))
        );
        assert!(reply.retry_after.is_some());
        // Another page and another user have buckets of their own.
        assert!(check_open_rate(&limiter, "u", "other", now).is_ok());
        assert!(check_open_rate(&limiter, "v", "pg", now).is_ok());
        // Two a second come back: 120 more in a minute, and no more.
        let half = Duration::from_millis(500);
        for n in 1..=120 {
            let at = now + half * n;
            assert!(check_open_rate(&limiter, "u", "pg", at).is_ok(), "call {n}");
        }
        assert!(check_open_rate(&limiter, "u", "pg", now + half * 120).is_err());
    }

    /// FA-R266: what is believed of a place that the machine answers.
    #[test]
    fn a_machines_place_is_believed_only_for_the_place_asked_for() {
        let routes = json!({
            "screens": {
                "people": {"title": "People", "menu": true, "values": {
                    "q": {"type": "string", "default": ""},
                    "page": {"type": "integer", "default": 1},
                }},
                "person": {"title": "Person", "menu": false, "values": {
                    "id": {"type": "integer", "required": true},
                }},
            },
            "first": "people",
        });
        let at = |sent: Value| app_place::check(&routes, &sent).expect("a place");
        let asked = at(json!({"screen": "people", "values": {"page": 9}}));
        let answered = |told: At| believed(&routes, Some(&asked), Some(&told));

        // The last page was given in place of the one asked for.
        let last = at(json!({"screen": "people", "values": {"page": 3}}));
        let place = answered(last).ok().flatten().expect("believed");
        assert_eq!(
            place.told,
            json!({"screen": "people", "title": "People", "values": {"q": "", "page": 3},
                   "menu": "people", "back": false})
        );
        for other in [
            json!({"screen": "people", "values": {"q": "a", "page": 9}}),
            json!({"screen": "people", "values": {"page": 9}, "back": true}),
            json!({"screen": "person", "values": {"id": 1}, "menu": "people"}),
        ] {
            assert!(answered(at(other.clone())).is_err(), "{other}");
        }
        let mut unknown = asked.clone();
        unknown.screen = "nobody".to_string();
        assert!(answered(unknown).is_err());
        let mut unmarked = asked.clone();
        unmarked.menu = None;
        assert!(answered(unmarked).is_err());

        let record = at(json!({"screen": "person", "values": {"id": 9_007_199_254_740_993_i64}}));
        let other = at(json!({"screen": "person", "values": {"id": 9_007_199_254_740_992_i64}}));
        assert!(believed(&routes, Some(&record), Some(&other)).is_err());
        // An older core answers no place, and an app without screens has none.
        assert!(believed(&routes, Some(&asked), None).is_err());
        assert!(believed(&json!({}), None, Some(&asked)).is_err());
        assert!(matches!(believed(&json!({}), None, None), Ok(None)));
    }

    /// TA-R45: an open that gets no turn asks again who it answers.
    #[tokio::test(start_paused = true)]
    async fn an_open_without_a_turn_is_not_found_after_access_ended() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let role = crate::users::UserRole::Publisher;
        node.store
            .create_user_with_role("bob", "bob", role)
            .unwrap();
        node.to_own_place(&page);
        let mut page = node.store.get_page_any_owner(&page).unwrap().unwrap();
        let (owner, id) = (page.owner_user_id.clone(), page.page_id.clone());
        let share = |audience: &str, people: &[&str]| {
            let people: Vec<String> = people.iter().map(|p| p.to_string()).collect();
            let store = &node.store;
            assert!(store
                .set_page_audience(&owner, &id, audience, &people)
                .unwrap());
        };
        let to = Audience {
            audience: "users".into(),
            org_level: None,
            people: vec![("bob".to_string(), Some(Level::Look)).into()],
        };
        assert!(node.store.save_page_audience(&owner, &id, &to).unwrap());
        // A line of its own, so that no other test waits behind it.
        page.space_id = "sp_no_turn".into();
        let (manager, _stopped) = SessionManager::new(
            node.store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        let job = OpenJob {
            store: node.store.clone(),
            manager,
            page,
            caller: "bob".into(),
            at: None,
        };
        let _held = queues().call_turn("sp_no_turn").await.unwrap();
        let reply = looked(&job).await.err().expect("no turn");
        assert_eq!(reply.error_code(), Some("app_busy"));
        let (reply, ()) = tokio::join!(looked(&job), async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            share("owner", &[]);
        });
        let reply = reply.err().expect("no turn");
        assert_eq!(
            (reply.http_status, reply.error_code()),
            (404, Some("page_not_found"))
        );
    }

    /// FA-R150: the allowlist of an App key has no row for the route.
    #[test]
    fn an_app_key_may_not_open() {
        for path in ["/v1/pages/pg_x/open", "/v1/pages/pg_x/calls"] {
            assert!(!app_key_allows(&Method::POST, path, "app_1"), "{path}");
        }
    }
}
