//! An open of an app made of files, and a stay (full-apps FA-R150 to FA-R158, FA-R165, FA-R168,
//! FA-R169). The route (`api/page_calls.rs`) checks the scope, the body and the page.
//!
//! An open wakes the app's machine, asks the core for one look with the files of the published
//! version, and draws the page from what it says. The steps, in order:
//!
//! 1. Who may open (as a press), and the rate of this route.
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
use vam_spec::small_app::{is_small_app, page_data};
use vam_storage::Cause;

use crate::api::rate_limit::PerUserLimiter;
use crate::app_call::{
    self, busy_reply, core_refusal, data_before_a_start, data_in_the_session, has_data, let_in,
    machine_for_open, may_press, node_layout, off_the_runtime, pinned_manifest, unanswered, NotNow,
    SessionNeed, Target, BY_VAM, OPEN_CAP,
};
use crate::app_call_page::{node_theme, with_page, DRAW_BUDGET};
use crate::app_data::{CheckpointOutcome, Permit};
use crate::app_queue::{queues, Busy, KeptLook, Opening, ScreenKey, HEAD_WAIT};
use crate::data_sets::saving::Why;
use crate::manager::SessionManager;
use crate::page_calls::{status, Reply};
use crate::page_publish::{self, AppData};
use crate::page_share::Level;
use crate::pages::PageRow;
use crate::small_app::{self, Answered, OPEN_LOOK_GRACE};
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
            session_id: self.session_id.clone(),
            began: self.began,
        }
    }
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
    let task = tokio::spawn(async move {
        let started = std::time::Instant::now();
        match looked(&job).await {
            Ok(seen) => drawn(&job.store, seen, started).await,
            Err(reply) => reply,
        }
    });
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
            .then_some(ScreenKey);
        let opening = queues().open_turn_or_kept(&space, key, until).await;
        let seen = match opening.map_err(busy)? {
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
                tokio::time::sleep_until(again.min(until)).await;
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
    let target = machine_for_open(&need).await.map_err(|not| match not {
        NotNow::Later => NotSeen::Later,
        NotNow::No(reply) => NotSeen::No(reply),
    })?;
    // Opens count as use, also one that fails from here on (FA-R166).
    store
        .app_use
        .opened(&target.session_id, crate::spaces::now());
    data_in_the_session(store, &layout, &page, &manifest, &target.session_id)?;
    let has_data = has_data(store, &layout, &page)?;
    let version = store
        .get_page_version(&page.page_id, page.current_version)
        .map_err(|_| app_call::storage_unavailable())?
        .ok_or_else(app_call::storage_unavailable)?;
    // The files of the published version, never those of the workspace (FA-R40).
    let files = off_the_runtime(|| {
        small_app::pinned_files(&layout, &page.space_id, &version.manifest_hash)
    })
    .map_err(|why| {
        tracing::warn!(page = %page.page_id, why, "the published files were not read");
        app_call::storage_unavailable()
    })?;
    // Nothing is saved after a look (FA-R41), also not by what an earlier request left open in a
    // run's machine.
    store.app_data.take_back(&target.session_id);
    let began = tokio::time::Instant::now();
    let data = look(store, &page, &target, files, has_data).await;
    store
        .app_use
        .opened(&target.session_id, crate::spaces::now());
    let data = data?;
    Ok(Seen {
        page,
        manifest_hash: version.manifest_hash,
        data,
        session_id: target.session_id,
        cold_start: target.cold_start,
        began,
    })
}

/// One look at the app's data, and the one prepare that a look can ask for (FA-R153).
async fn look(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    target: &Target,
    files: Files,
    has_data: bool,
) -> Result<Value, Reply> {
    let asked = CoreAsk::Look {
        data_folder: String::new(),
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
    prepare(store, page, target, files, has_data, needs).await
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
) -> Result<Value, Reply> {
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
        small_app::prepare(store, target, &page.path, files, has_data, permit).await;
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
    // Without data, the changes are saved and a question failed after them (FA-R44).
    screen(answered).ok_or_else(|| {
        core_refusal(Some(CoreError {
            code: code::APP_FAULTS.to_string(),
            message: small_app::saved_unseen(&core),
        }))
    })
}

/// The data of an answer, as a page keeps and draws it.
fn screen(answered: Answered) -> Option<Value> {
    let state = answered.answer.state?;
    Some(page_data(state, &answered.core.more))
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
        began: _,
    } = seen;
    let reply = Reply::ok(json!({
        "status": status::OK,
        "coldStart": cold_start,
        "durationMs": started.elapsed().as_millis() as u64,
    }));
    let draw = page_publish::read_app_rendered_guarded(
        node_layout(),
        page.space_id.clone(),
        manifest_hash,
        page.path.clone(),
        AppData::Call(data),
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
