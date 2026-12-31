//! One call of a page app, from the gate to the answer (AP-R8 to AP-R14, AP-R18 to AP-R20,
//! AP-R22, AP-R23, AP-R27, AP-R31 to AP-R33, AP-R49, AP-R50; design `pages-apps.md` 4.1, 4.2, 4.5).
//!
//! The route (`api/page_calls.rs`) checks the scope, reads the body and the page, then hands the
//! call to [`handle`]. The steps, in order:
//!
//! 1. [`handle`]: who may press at all ([`at_the_door`], before any row), then write the call
//!    row, or find the caller's row for this key and replay it. A button for approvers only
//!    ([`may_press_marked`]) is asked about here, before a replay, at the turn and where the
//!    press goes to the machine (team-apps TA-R171, TA-R173).
//! 2. [`gate`]: access, kind, agent, pinned manifest, action, input. A refusal ends the row.
//! 3. [`admit`]: the Space's turn (`app_queue`: one call at a time, 4 waiting, `app_busy` for
//!    the next), then [`ensure_session`] (a live run's session, or a live app session, or a new
//!    app session from the golden snapshot), then [`forward`] over vsock `RunAppHandler`.
//!    Access is asked again at the turn, and before a replay gives its stored answer.
//! 4. [`after_successful_call`]: the one place that runs after a handler said `ok: true` and
//!    before the answer is written, still inside the Space's turn.
//!
//! The gate also holds the input cap (64 KiB, 413) and the rate limit (30 a minute per user per
//! page, burst 10, 429), both before the input check (AP-R15, AP-R16). Lane 5c extends
//! [`after_successful_call`]: `forward` allows the guest's data checkpoint
//! (`AppDataGate::allow_save`) before it dials, and the hook turns vamd's record of that
//! checkpoint into the reply's `durable`.
//!
//! A call that finds a run live in the Space goes into that run's session and is listed on the
//! run's receipt ([`receipt_lines`], AP-R24). The idle sweep, a run start and what writes the
//! workspace's files end an app session through the same turn (`app_idle`), so none of them
//! races a call.
//!
//! The row never holds the input, only its hash and size. The call runs in its own task, so a
//! caller that hangs up does not leave a `running` row behind.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use vam_spec::app_output::{read_answer, HandlerAnswer};
use vam_spec::app_press::{handler_stdin, PressedBy};
use vam_spec::v1::{RunAppHandlerRequest, RunAppHandlerResponse};
use vam_storage::app_data_state::{read_session_data, HeldSet, SessionData};

use crate::api::rate_limit::PerUserLimiter;
use crate::app_manifest::{self, AppManifest};
use crate::app_place::Home;
use crate::app_queue::{queues, Busy, Turn};
use crate::data_sets::pressing::{unreadable_word, PressBlock, DELETING};
use crate::data_sets::reading;
use crate::driver::AppHandlerCallError;
use crate::error::OrchestratorError;
use crate::manager::SessionManager;
use crate::page_calls::{
    check_input, input_hash, status, tail_text, Begun, CallRow, Finish, NewCall, Reply,
    STDERR_TAIL_BYTES,
};
use crate::page_share::{self, Access, Caller, Level};
use crate::pages::PageRow;
use crate::session::{AppSessionError, LiveSession, ObservedState};
use crate::small_app;
use crate::timing::{app_cold, app_finish, app_part, app_timed, AppPart, AppTimer};
use crate::workflow::SqliteWorkflowStore;

mod core_press;
mod older_page;
mod press_place;
pub(crate) use core_press::{core_refusal, unanswered, BY_VAM, MAY_BE_SAVED};
pub(crate) use press_place::has_screens;
#[cfg(test)]
pub(crate) mod test_layout;

/// The node's files. A test of a press puts its own node here, for its thread alone.
pub(crate) fn node_layout() -> vam_storage::Drive9Layout {
    #[cfg(test)]
    if let Some(layout) = test_layout::get() {
        return layout;
    }
    crate::manager::drive9_layout()
}

/// The node's cap of live sessions an app session counts in (AP-R22).
pub use crate::golden_queue::SESSION_CAP;
/// `Retry-After` of a capacity refusal, in seconds (AP-R23).
pub const RETRY_AFTER_SECS: u64 = 10;
/// How long a replay waits for the first call to end, past the longest handler time.
const REPLAY_WAIT_EXTRA: Duration = Duration::from_secs(120);
/// How long the host waits for the guest past the handler's own limit.
pub(crate) const GUEST_GRACE: Duration = Duration::from_secs(10);
/// The most stdout the guest returns, 256 KiB (AP-R15, AP-R27); more is 413 `output_too_large`.
/// A response over one 64 KiB vsock frame comes back chunked (`driver::run_app_handler_over`).
/// Equals `vam_runtime::app_handler::MAX_STDOUT_BYTES` (checked by a test below).
pub const MAX_STDOUT_BYTES: u64 = 256 * 1024;
/// The most input a call may carry, 64 KiB of JSON (AP-R15); more is 413 `input_too_large`.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;
/// Calls a minute per user per page (AP-R16).
pub const CALLS_PER_MINUTE: u32 = 30;
/// Calls a user may make at once on a page before the rate applies (AP-R16).
pub const CALL_BURST: u32 = 10;
/// How long a call waits for a run that has ended to let go of the Space.
const RUN_LET_GO: Duration = Duration::from_secs(15);
/// How long a call waits for a run's machine that is still booting.
const RUN_BOOT_WAIT: Duration = Duration::from_secs(15);

/// A call that reached the route: the checked page and what the caller sent.
pub struct CallJob {
    pub store: Arc<SqliteWorkflowStore>,
    pub manager: SessionManager,
    pub page: PageRow,
    /// The authenticated caller's owner id.
    pub caller: String,
    /// `None` when the request had no `Idempotency-Key`.
    pub key: Option<String>,
    pub action: String,
    pub input: Value,
    /// The `at` of the body, as it was sent (FA-R258).
    pub at: Option<Value>,
    /// The version of the page that was pressed (FA-R260).
    pub version: Option<i64>,
}

/// The person behind `user_id`, as the app's logic is told (UA-R12): the display name, else the
/// username, else an empty name when the user cannot be read. It never stops the press.
fn pressed_by_person(store: &SqliteWorkflowStore, user_id: &str) -> PressedBy {
    let name = match store.get_user(user_id) {
        Ok(user) => user
            .display_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(user.username),
        Err(e) => {
            tracing::debug!("app call: the name of who pressed is not readable: {e}");
            String::new()
        }
    };
    PressedBy::Person { name }
}

/// What the gate hands the rest of the call.
pub struct CallContext {
    pub call_id: String,
    pub page: PageRow,
    pub space_id: String,
    /// The page's owner: the machine is theirs.
    pub owner: String,
    /// Who presses: theirs are the rate, the name, the history and the row (team-apps TA-R48).
    pub caller: String,
    pub agent: vam_spec::v1::AgentSpec,
    /// The manifest pinned by the page version the call runs against.
    pub manifest: AppManifest,
    pub action: String,
    /// The converted input the handler gets.
    pub input: Map<String, Value>,
    /// The place that is asked for; none is the first screen (FA-R258).
    pub at: Option<vam_spec::app_place::At>,
    pub by: PressedBy,
    pub started: Instant,
}

fn by_agent(ctx: &CallContext) -> bool {
    matches!(ctx.by, PressedBy::Agent { .. })
}

/// A handler that said `ok: true`.
pub struct CallOk {
    pub result: Value,
    pub state: Option<Value>,
}

/// Runs one call to its answer. Never fails: every refusal and every failure is a [`Reply`]
/// stored on the call's row.
pub async fn handle(job: CallJob) -> Reply {
    let job = Arc::new(job);
    // A key a capacity refusal released can come free while a retry waits on it: run again.
    for _ in 0..3 {
        if let Err(reply) = at_the_door(&job).await {
            return reply;
        }
        match begin(&job, job.key.as_deref()) {
            Err(reply) => return reply,
            Ok(Begun::Existing(row)) => match replay(&job, *row).await {
                Some(reply) => return reply,
                None => continue,
            },
            Ok(Begun::New { call_id }) => {
                let timer = AppTimer::start("press", &job.page.page_id);
                let task = {
                    let job = job.clone();
                    let call_id = call_id.clone();
                    tokio::spawn(app_timed(timer.clone(), async move {
                        run_new(&job, &call_id).await
                    }))
                };
                return match task.await {
                    // The task took and dropped the Space's turn: the page is drawn after it
                    // (PL-R3), and only here, never on the replay path (PL-R4).
                    Ok(reply) => {
                        let drawing = crate::app_call_page::attach_page(&job, reply);
                        let reply = app_timed(timer.clone(), drawing).await;
                        app_finish(&timer, reply.http_status);
                        reply
                    }
                    Err(_) => {
                        let reply = unknown_end(
                            &job.page,
                            Reply::error(
                                500,
                                "Internal",
                                "internal_error",
                                "the call stopped unexpectedly",
                            ),
                        );
                        end(
                            &job.store,
                            &call_id,
                            &Finish {
                                status: status::FAILED,
                                error_code: Some("internal_error"),
                                exit_code: None,
                                stderr_tail: None,
                                session_id: None,
                                cold_start: false,
                                release_key: false,
                            },
                            &reply,
                        );
                        reply
                    }
                };
            }
        }
    }
    Reply::error(
        503,
        "Unavailable",
        "machine_unavailable",
        "the call could not be started, try again",
    )
    .retry_after(RETRY_AFTER_SECS)
}

/// `reply` for a press whose end is not known. One of an app made of files says that its change
/// may be saved.
fn unknown_end(page: &PageRow, reply: Reply) -> Reply {
    if vam_spec::small_app::is_small_app(&page.path) {
        core_press::may_be_saved(reply, false)
    } else {
        reply
    }
}

pub(crate) fn storage_unavailable() -> Reply {
    Reply::error(
        503,
        "Unavailable",
        "storage_unavailable",
        "workflow storage is unavailable",
    )
    .retry_after(RETRY_AFTER_SECS)
}

/// Before the call's row is written and its key looked at (team-apps TA-R46, TA-R49, TA-R171):
/// without access there is no row and no stored answer, and a level that is too low, or a button
/// for approvers only that the caller is none of, leaves a refused row without the key.
pub(crate) async fn at_the_door(job: &CallJob) -> Result<(), Reply> {
    let Err(reply) = still_may_press(job).await else {
        return Ok(());
    };
    match reply.error_code() {
        // Someone who may read a shared page that is no app: the gate says so, on their row.
        Some("owner_only") => Ok(()),
        Some("level_too_low" | APPROVERS_ONLY) => match begin(job, None)? {
            Begun::New { call_id } => Err(refuse(&job.store, &call_id, reply)),
            Begun::Existing(_) => Err(reply),
        },
        _ => Err(reply),
    }
}

/// Whether the caller of `job` has the level to press now.
fn still_let_in(job: &CallJob) -> Result<(), Reply> {
    let_in(&job.store, &job.page.page_id, &job.caller, Level::Use).map(drop)
}

/// Whether the caller of `job` may press this button now: by their level ([`let_in`]) and by the
/// mark that the published version gives the button ([`may_press_marked`]).
async fn still_may_press(job: &CallJob) -> Result<(), Reply> {
    let page = let_in(&job.store, &job.page.page_id, &job.caller, Level::Use)?;
    // The owner may press every button, so no file is read for them.
    if crate::owner::resolved_owner(&job.caller) == page.owner_user_id {
        return Ok(());
    }
    let manifest = pinned_manifest(&job.store, &page).await?;
    may_press_marked(&job.store, &page, &job.caller, &manifest, &job.action)
}

const APPROVERS_ONLY: &str = "approvers_only";
/// What an agent is told that presses a button for approvers only (team-apps TA-R173). What
/// follows it says that nothing was pressed.
pub(crate) const PERSON_MUST_PRESS: &str = "a person must press this button in the app";

/// The answer to a press of a button for approvers only by someone who may not press it.
pub(crate) fn approvers_only(words: &str) -> Reply {
    Reply::error(403, "PermissionDenied", APPROVERS_ONLY, words)
}

/// Whether `caller` may press `action`, when `manifest`, that of the version that would run,
/// marks it for approvers only (team-apps TA-R171): the owner, or a person whom the owner picked
/// and who has "use" or "change" by name. Read from the store now. It is asked after the level
/// ([`let_in`]), which it does not look at again. What can't be read refuses.
pub(crate) fn may_press_marked(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    caller: &str,
    manifest: &AppManifest,
    action: &str,
) -> Result<(), Reply> {
    let caller = crate::owner::resolved_owner(caller);
    if !manifest.approvers_only(action) || caller == page.owner_user_id {
        return Ok(());
    }
    match store.may_approve(&page.page_id, caller) {
        Ok(true) => Ok(()),
        Ok(false) => Err(approvers_only(
            "only the owner and the people they picked as approvers may press this button",
        )),
        Err(e) => {
            tracing::warn!(page = %page.page_id, "who may approve was not read: {e}");
            Err(storage_unavailable())
        }
    }
}

/// Asks once more where a press of a button for approvers only goes to the machine: starting one
/// and running change files take long. An agent never gets there (team-apps TA-R173). `Err` is
/// the answer, and the row has ended.
fn approvers_at_the_machine(store: &SqliteWorkflowStore, ctx: &CallContext) -> Result<(), Reply> {
    if !ctx.manifest.approvers_only(&ctx.action) {
        return Ok(());
    }
    if by_agent(ctx) {
        let reply = approvers_only(PERSON_MUST_PRESS);
        return Err(refuse(store, &ctx.call_id, reply));
    }
    let_in(store, &ctx.page.page_id, &ctx.caller, Level::Use)
        .and_then(|page| may_press_marked(store, &page, &ctx.caller, &ctx.manifest, &ctx.action))
        .map_err(|reply| refuse_and_free(store, &ctx.call_id, reply))
}

/// Whether `caller` is the owner of the page or has at least `need` on the app, read from the
/// store now and kept nowhere (team-apps TA-R45). Gives the page as it is now. Without access the
/// answer is that of a missing page (TA-R46). Someone who may read a shared page that is not an
/// app is told `owner_only`.
pub(crate) fn let_in(
    store: &SqliteWorkflowStore,
    page_id: &str,
    caller: &str,
    need: Level,
) -> Result<PageRow, Reply> {
    let caller = Caller {
        user_id: caller,
        app_key: false,
    };
    match page_share::page_access(store, &caller, page_id) {
        Ok(Some(Access::Owner(page))) => Ok(page),
        Ok(Some(Access::Viewer(page, Some(level)))) if level >= need => Ok(page),
        Ok(Some(Access::Viewer(_, Some(_)))) => Err(Reply::error(
            403,
            "PermissionDenied",
            "level_too_low",
            "your level on this app does not let you press its buttons",
        )),
        Ok(Some(Access::Viewer(_, None))) => Err(Reply::error(
            403,
            "PermissionDenied",
            "owner_only",
            "only the owner of the Space can call its app",
        )),
        Ok(None) => Err(crate::page_data::page_not_found()),
        Err(e) => {
            tracing::warn!(page = %page_id, "who may use the page was not read: {e}");
            Err(storage_unavailable())
        }
    }
}

/// The hash that a press keeps under its key, and the size of its input.
fn hash_of(job: &CallJob) -> (String, i64) {
    crate::page_calls::sent_hash(&job.action, &job.input, job.at.as_ref(), job.version)
}

fn begin(job: &CallJob, key: Option<&str>) -> Result<Begun, Reply> {
    let (hash, bytes) = hash_of(job);
    let call = NewCall {
        page_id: &job.page.page_id,
        version: job.page.current_version,
        space_id: &job.page.space_id,
        user_id: crate::owner::resolved_owner(&job.caller),
        action: &job.action,
        key,
        input_sha256: &hash,
        input_bytes: bytes,
        agent_run: None,
    };
    job.store
        .begin_checked_app_call(&call, Some(&job.page.owner_user_id))
        .map_err(|e| {
            tracing::warn!("app call row not written: {e}");
            storage_unavailable()
        })
}

fn end(store: &SqliteWorkflowStore, call_id: &str, finish: &Finish<'_>, reply: &Reply) {
    if let Err(e) = store.finish_app_call(call_id, finish, reply) {
        tracing::warn!("app call {call_id} row not ended: {e}");
    }
}

/// Ends the row of a call the gate refused.
pub(crate) fn refuse(store: &SqliteWorkflowStore, call_id: &str, reply: Reply) -> Reply {
    refused(store, call_id, reply, false)
}

/// [`refuse`] that frees the key: for a press whose person lost their access or level while it
/// waited, so that the same key works once they have it again (team-apps TA-R45).
fn refuse_and_free(store: &SqliteWorkflowStore, call_id: &str, reply: Reply) -> Reply {
    refused(store, call_id, reply, true)
}

fn refused(store: &SqliteWorkflowStore, call_id: &str, reply: Reply, release_key: bool) -> Reply {
    // One refused press too many in a minute leaves no row (team-apps TA-R172).
    match store.drop_refused_over_the_limit(call_id) {
        Ok(true) => return reply,
        Ok(false) => {}
        Err(e) => tracing::warn!("refused presses were not counted for {call_id}: {e}"),
    }
    end(
        store,
        call_id,
        &Finish {
            status: status::REFUSED,
            error_code: reply.error_code(),
            exit_code: None,
            stderr_tail: None,
            session_id: None,
            cold_start: false,
            release_key,
        },
        &reply,
    );
    reply
}

/// Ends the row of a press that stopped before anything ran. It keeps its key, so a retry replays
/// `reply`. A person who lost their access, level or pick as approver meanwhile is told that
/// instead, and the key is free again (team-apps TA-R45, TA-R171).
async fn refuse_or_free(job: &CallJob, call_id: &str, reply: Reply) -> Reply {
    match still_may_press(job).await {
        // Who was never let in, on a shared page that is no app, keeps the key.
        Err(gone) if gone.error_code() != Some("owner_only") => {
            refuse_and_free(&job.store, call_id, gone)
        }
        _ => refuse(&job.store, call_id, reply),
    }
}

/// The answer to a retry: the first call's, or 409 when the input differs (AP-R18, AP-R19).
/// `None` when the first call freed its key while this one waited: the caller starts over.
async fn replay(job: &CallJob, row: CallRow) -> Option<Reply> {
    let (hash, _) = hash_of(job);
    // Without the hash, what was sent has been deleted: the key still answers 409.
    if row.input_sha256.is_none() {
        return Some(expired_reply());
    }
    if row.input_sha256.as_deref() != Some(hash.as_str()) {
        return Some(Reply::error(
            409,
            "AlreadyExists",
            "idempotency_conflict",
            "this Idempotency-Key was used with another action or input",
        ));
    }
    let wait = Duration::from_secs(app_manifest::call_max_secs()) + REPLAY_WAIT_EXTRA;
    let deadline = tokio::time::Instant::now() + wait;
    let mut row = row;
    while row.status == status::RUNNING {
        if tokio::time::Instant::now() >= deadline {
            // Also not after this long a wait (team-apps TA-R45).
            if let Err(reply) = still_may_press(job).await {
                return Some(reply);
            }
            let reply = machine_unavailable("the first call with this key is still running");
            return Some(unknown_end(&job.page, reply));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        row = match job.store.app_call(&row.call_id) {
            Ok(Some(r)) => r,
            // Taken out as one refused press too many (team-apps TA-R172): start over.
            Ok(None) => return None,
            Err(_) => return Some(storage_unavailable()),
        };
    }
    row.idempotency_key.as_ref()?;
    // The person may have lost their access while this retry waited (team-apps TA-R45), and the
    // button may be for approvers by now (TA-R171).
    if let Err(reply) = still_may_press(job).await {
        return Some(reply);
    }
    Some(row.reply().unwrap_or_else(expired_reply))
}

fn expired_reply() -> Reply {
    Reply::error(
        409,
        "AlreadyExists",
        "idempotency_conflict",
        "the stored reply for this Idempotency-Key has expired",
    )
}

async fn run_new(job: &CallJob, call_id: &str) -> Reply {
    let store = &job.store;
    if job.key.is_none() {
        return refuse(
            store,
            call_id,
            Reply::error(
                400,
                "InvalidArgument",
                "idempotency_key_missing",
                "Idempotency-Key header is required",
            ),
        );
    }
    let ctx = match gate(job, call_id).await {
        Ok(ctx) => ctx,
        Err(reply) => return refuse_or_free(job, call_id, reply).await,
    };
    admit(job, ctx).await
}

// ---- the gate -------------------------------------------------------------------------------

/// Access, kind, agent, the pinned manifest, the action and the input. The first rule broken
/// is the answer (AP-R11 to AP-R14).
pub(crate) async fn gate(job: &CallJob, call_id: &str) -> Result<CallContext, Reply> {
    let page = &job.page;
    let MayPress {
        owner,
        caller,
        agent,
    } = may_press(&job.store, page, &job.caller, Level::Use, |page| {
        page.kind == "app"
    })?;

    let manifest = pinned_manifest(&job.store, page).await?;
    let at = press_place::asked(job, &manifest)?;
    action_in(&manifest, &job.action)?;
    // Caps and rate before the input check (AP-R15, AP-R16): the cap costs the caller no token.
    let (_, input_bytes) = input_hash(&job.action, &job.input);
    check_input_cap(input_bytes)?;
    check_rate(
        rate_limiter(),
        &caller,
        &page.page_id,
        std::time::Instant::now(),
    )?;
    let input = input_for(&manifest, &job.action, &job.input)?;
    let by = pressed_by_person(&job.store, &caller);
    Ok(CallContext {
        call_id: call_id.to_string(),
        page: page.clone(),
        space_id: page.space_id.clone(),
        owner,
        caller,
        agent,
        manifest,
        action: job.action.clone(),
        input,
        at,
        by,
        started: Instant::now(),
    })
}

/// Who [`may_press`] lets in: two people, who are one for the owner (team-apps TA-R48).
pub(crate) struct MayPress {
    /// The page's owner: the machine is theirs.
    pub owner: String,
    /// The person who asks.
    pub caller: String,
    pub agent: vam_spec::v1::AgentSpec,
}

/// Who may press, open and keep awake an app (AP-R11 to AP-R13, FA-R150, team-apps TA-R47): its
/// owner and whoever has at least `need` on it ([`let_in`]), while the page is what `is_app`
/// takes, its Space exists and the Space's agent may still be run by the owner. The first rule
/// broken is the answer. An app in its own place needs no agent (team-apps TA-R11): the agent
/// given for it is empty.
pub(crate) fn may_press(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    caller: &str,
    need: Level,
    is_app: impl Fn(&PageRow) -> bool,
) -> Result<MayPress, Reply> {
    let now = let_in(store, &page.page_id, caller, need)?;
    let caller = crate::owner::resolved_owner(caller).to_string();
    let owner = now.owner_user_id.clone();
    // A level counts for where the app is now: the page in hand can be older than the share.
    let page = if caller == owner { page } else { &now };
    if !is_app(page) {
        return Err(Reply::error(
            404,
            "NotFound",
            "not_an_app",
            "this page is not an app",
        ));
    }
    // A workspace of the owner, or the app's own place.
    let home = match store.home_of_page(page) {
        Ok(home) => home,
        Err(OrchestratorError::NotFound(_)) => {
            return Err(Reply::error(
                404,
                "NotFound",
                "page_not_found",
                "page not found",
            ))
        }
        Err(_) => return Err(storage_unavailable()),
    };
    let agent = runnable_agent_of(store, page, &home)?;
    Ok(MayPress {
        owner,
        caller,
        agent,
    })
}

/// 404 `action_not_found` for a button the app does not have (AP-R14).
fn action_in(manifest: &AppManifest, action: &str) -> Result<(), Reply> {
    if manifest.actions.iter().any(|a| a == action) {
        return Ok(());
    }
    Err(Reply::error(
        404,
        "NotFound",
        "action_not_found",
        format!("the app has no action `{action}`"),
    ))
}

/// The values the app gets for `action`, or 400 `input_invalid` (AP-R11).
fn input_for(
    manifest: &AppManifest,
    action: &str,
    sent: &Value,
) -> Result<Map<String, Value>, Reply> {
    let defs = manifest
        .value
        .pointer(&format!(
            "/actions/{}/input",
            app_manifest::pointer_segment(action)
        ))
        .cloned();
    let raw = sent.as_object().cloned().unwrap_or_default();
    check_input(defs.as_ref(), &raw).map_err(|e| {
        Reply::error(400, "InvalidArgument", "input_invalid", e.message)
            .with("field", Value::String(e.field))
    })
}

/// What an agent is told whose press or question is for an app that has moved into its own place.
pub(crate) fn app_has_moved() -> Reply {
    Reply::error(
        409,
        "FailedPrecondition",
        "app_changed",
        "the app is shared now and has moved, call again",
    )
}

/// The agent of the page's Space, when the page's owner may still run it. For an agent's press:
/// it does not reach an app's own place.
pub(crate) fn runnable_agent(
    store: &SqliteWorkflowStore,
    page: &PageRow,
) -> Result<vam_spec::v1::AgentSpec, Reply> {
    let space = store
        .get_space(&page.owner_user_id, &page.space_id)
        .map_err(|_| match store.is_app_place(&page.space_id) {
            // Moved since VAM read the page (team-apps, phase 4).
            Ok(true) => app_has_moved(),
            _ => storage_unavailable(),
        })?;
    let home = Home {
        space,
        is_place: false,
    };
    runnable_agent_of(store, page, &home)
}

fn runnable_agent_of(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    home: &Home,
) -> Result<vam_spec::v1::AgentSpec, Reply> {
    let agent_urn = home
        .space
        .agent_urn
        .clone()
        .filter(|u| !u.is_empty())
        .or_else(|| Some(page.agent_urn.clone()).filter(|u| !u.is_empty()));
    let not_runnable = || {
        Reply::error(
            403,
            "PermissionDenied",
            "agent_not_runnable",
            "you can no longer run this Space's agent",
        )
    };
    match (
        store.space_is_going(&page.space_id),
        store.space_is_retired(&page.space_id, crate::spaces::now()),
    ) {
        (Ok(false), Ok(false)) => {}
        (Ok(true), _) => return Err(data_blocked(PressBlock::Unavailable(DELETING))),
        (Ok(false), Ok(true)) => return Err(not_runnable()),
        _ => return Err(storage_unavailable()),
    }
    // Asked before the page's agent is looked at: a place has none (TA-R11). The spec names the
    // node's own image and nothing else, so the machine gets that in the default size (TA-R12).
    if home.is_place {
        return Ok(vam_spec::v1::AgentSpec {
            image_ref: crate::node_base::own_image_ref(),
            ..Default::default()
        });
    }
    let Some(agent_urn) = agent_urn else {
        return Err(not_runnable());
    };
    match store.get_agent_visible(&agent_urn, &page.owner_user_id, false) {
        Ok(agent) => Ok(agent),
        // After a restore the agent may not be installed yet (DS-R718).
        Err(OrchestratorError::NotFound(_)) => store
            .restored_agent(&page.page_id, &agent_urn, &page.owner_user_id)
            .map_err(|_| storage_unavailable())?
            .ok_or_else(not_runnable),
        Err(
            OrchestratorError::PermissionDenied(_) | OrchestratorError::AgentAccessRequired { .. },
        ) => Err(not_runnable()),
        Err(_) => Err(storage_unavailable()),
    }
}

/// 413 `input_too_large` over 64 KiB of input (AP-R15). The output side (256 KiB) is
/// [`interpret`]'s `output_too_large`.
pub(crate) fn check_input_cap(input_bytes: i64) -> Result<(), Reply> {
    if input_bytes > MAX_INPUT_BYTES as i64 {
        return Err(Reply::error(
            413,
            "InvalidArgument",
            "input_too_large",
            format!("the input is over {} KiB", MAX_INPUT_BYTES / 1024),
        ));
    }
    Ok(())
}

pub(crate) fn rate_limiter() -> &'static PerUserLimiter {
    static LIMITER: OnceLock<PerUserLimiter> = OnceLock::new();
    LIMITER.get_or_init(PerUserLimiter::new)
}

/// 429 `rate_limited` with `Retry-After` past 30 calls a minute on one page by one user, burst
/// 10 (AP-R16). The bucket is per user and page, in memory and per node.
pub(crate) fn check_rate(
    limiter: &PerUserLimiter,
    user_id: &str,
    page_id: &str,
    now: std::time::Instant,
) -> Result<(), Reply> {
    limiter
        .try_take_burst(
            &rate_key(user_id, page_id),
            CALLS_PER_MINUTE,
            CALL_BURST,
            "app_call",
            now,
        )
        .map_err(rate_limited)
}

/// Whether [`check_rate`] would refuse now. Counts nothing.
pub(crate) fn peek_rate(
    limiter: &PerUserLimiter,
    user_id: &str,
    page_id: &str,
    now: std::time::Instant,
) -> Result<(), Reply> {
    limiter
        .check_burst(
            &rate_key(user_id, page_id),
            CALLS_PER_MINUTE,
            CALL_BURST,
            "app_call",
            now,
        )
        .map_err(rate_limited)
}

pub(crate) fn rate_key(user_id: &str, page_id: &str) -> String {
    format!("{user_id}\u{0}{page_id}")
}

pub(crate) fn rate_limited(refusal: crate::api::rate_limit::Refusal) -> Reply {
    Reply::error(
        429,
        "ResourceExhausted",
        "rate_limited",
        "too many calls on this page, try again soon",
    )
    .retry_after(refusal.retry_after_secs)
}

/// `page.json` from the version the page points at: the manifest pinned at publish, never the
/// live file (design section 6).
pub(crate) async fn pinned_manifest(
    store: &SqliteWorkflowStore,
    page: &PageRow,
) -> Result<AppManifest, Reply> {
    let version = match store.get_page_version(&page.page_id, page.current_version) {
        Ok(Some(v)) => v,
        Ok(None) => {
            return Err(Reply::error(
                404,
                "NotFound",
                "page_not_found",
                "page not found",
            ))
        }
        Err(_) => return Err(storage_unavailable()),
    };
    let (page, layout) = (page.clone(), node_layout());
    tokio::task::spawn_blocking(move || {
        read_pinned_manifest(&layout, &page, &version.manifest_hash)
    })
    .await
    .map_err(|_| storage_unavailable())?
}

/// The `page.json` that the version stored as `manifest_hash` holds. Reads files: call it off
/// the executor, or where a short read is fine.
pub(crate) fn read_pinned_manifest(
    layout: &vam_storage::Drive9Layout,
    page: &PageRow,
    manifest_hash: &str,
) -> Result<AppManifest, Reply> {
    let bytes = crate::page_publish::read_app_file(
        layout,
        &page.space_id,
        manifest_hash,
        app_manifest::MANIFEST_FILE,
    )
    .map_err(|e| {
        tracing::warn!("page {} manifest not readable: {e}", page.page_id);
        storage_unavailable()
    })?;
    let Some(bytes) = bytes else {
        tracing::warn!("page {} version pins no page.json", page.page_id);
        return Err(storage_unavailable());
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| storage_unavailable())?;
    app_manifest::validate(&value).map_err(|e| {
        tracing::warn!(
            "page {} pinned manifest no longer valid: {}",
            page.page_id,
            e.text()
        );
        storage_unavailable()
    })
}

// ---- admit, session, forward ---------------------------------------------------------------

// The Space's turn is `app_queue` (one call at a time; in a workspace 4 waiting, 15 s at the
// front; in an app's own place 30 waiting, 4 of one person, 15 s from joining).

/// What a call needs from the machine it runs on.
pub struct Target {
    pub session_id: String,
    pub vm_id: String,
    pub cold_start: bool,
}

async fn admit(job: &CallJob, mut ctx: CallContext) -> Reply {
    let asked_at = std::time::Instant::now();
    let turn = turn_where_the_app_is(job, &mut ctx).await;
    app_part(AppPart::Line, asked_at);
    let _turn: Turn = match turn {
        Ok(turn) => turn,
        // Never ran: a refusal.
        Err(reply) => return refuse_or_free(job, &ctx.call_id, reply).await,
    };
    // The app may have been deleted while this call waited (DS-R320).
    match job.store.get_page_any_owner(&ctx.page.page_id) {
        // An app made of files may have been published while this call waited (FA-R46).
        Ok(Some(now)) => {
            // Asked at every turn, not only after a move (team-apps TA-R45).
            if let Err(reply) = still_let_in(job) {
                return refuse_and_free(&job.store, &ctx.call_id, reply);
            }
            // It may have been passed on while this waited, also with no new version: the
            // machine and its data are those of the owner of now (team-apps TA-R201).
            ctx.owner.clone_from(&now.owner_user_id);
            ctx.page.owner_user_id.clone_from(&now.owner_user_id);
            if let Err(reply) = core_press::published_since(job, &mut ctx, now).await {
                return match reply.error_code() {
                    Some(APPROVERS_ONLY) => refuse_and_free(&job.store, &ctx.call_id, reply),
                    _ => refuse(&job.store, &ctx.call_id, reply),
                };
            }
            if let Err(reply) = older_page::refused(job, &ctx) {
                return refuse(&job.store, &ctx.call_id, reply);
            }
        }
        Ok(None) => {
            let gone = crate::page_data::page_not_found();
            return refuse(&job.store, &ctx.call_id, gone);
        }
        Err(_) => return refuse(&job.store, &ctx.call_id, storage_unavailable()),
    }
    let layout = node_layout();
    if let Err(reply) = data_before_a_start(&job.store, &layout, &ctx.page, &ctx.manifest).await {
        return refuse(&job.store, &ctx.call_id, reply);
    }
    let starting = std::time::Instant::now();
    let ensured = ensure_session(job, &ctx).await;
    app_part(AppPart::Machine, starting);
    let target = match ensured {
        Ok(t) => {
            if t.cold_start {
                app_cold();
            }
            t
        }
        Err(reply) => {
            return finish_capacity(&job.store, &ctx, None, false, reply);
        }
    };
    if let Err(reply) = older_page::published_while_starting(job, &mut ctx).await {
        return refuse(&job.store, &ctx.call_id, reply);
    }
    let ctx = &ctx;
    if let Err(reply) = data_in_the_session(
        &job.store,
        &layout,
        &ctx.page,
        &ctx.manifest,
        &target.session_id,
    ) {
        return refuse(&job.store, &ctx.call_id, reply);
    }
    forward(&job.store, ctx, &target).await
}

/// The turn of the workspace that the app is in once the press has it. A press that waited while
/// the app moved goes on in the new place's line with what is left of its time, and its row goes
/// with it (team-apps TA-R9).
async fn turn_where_the_app_is(job: &CallJob, ctx: &mut CallContext) -> Result<Turn, Reply> {
    let began = tokio::time::Instant::now();
    // Who waits, in the line of a place (team-apps TA-R58).
    let who = crate::owner::resolved_owner(&job.caller);
    let in_place = job
        .store
        .is_app_place(&ctx.space_id)
        .map_err(|_| storage_unavailable())?;
    let mut turn = if in_place {
        queues().place_turn(&ctx.space_id, Some(who), began).await
    } else {
        queues().call_turn(&ctx.space_id).await
    }
    .map_err(busy_reply)?;
    loop {
        // A page that is gone is told by the caller.
        let now = job
            .store
            .get_page_any_owner(&ctx.page.page_id)
            .map_err(|_| storage_unavailable())?;
        let Some(now) = now.filter(|now| now.space_id != ctx.space_id) else {
            return Ok(turn);
        };
        drop(turn);
        // In its place the app needs no agent, and its machine is its own (TA-R11).
        let may = may_press(&job.store, &now, &job.caller, Level::Use, |page| {
            page.kind == "app"
        })?;
        job.store
            .move_app_call_to_space(&ctx.call_id, &now.space_id)
            .map_err(|_| storage_unavailable())?;
        ctx.agent = may.agent;
        ctx.space_id.clone_from(&now.space_id);
        ctx.page.space_id = now.space_id;
        // A move goes into the app's own place, and the time goes on from `began`.
        turn = queues()
            .place_turn(&ctx.space_id, Some(who), began)
            .await
            .map_err(busy_reply)?;
    }
}

/// The `app_busy` answer of a press that did not get the Space's turn (AP-R17).
pub(crate) fn busy_reply(busy: Busy) -> Reply {
    app_busy(match busy {
        Busy::Full => "this app already has calls waiting, try again soon",
        Busy::Timeout => "the app stayed busy for too long, try again soon",
    })
}

/// 503 `app_data_unavailable` with the reason (DS-R228), or 429 for a machine that an older VAM
/// started (DS-R257). The handler has not run.
fn data_blocked(block: PressBlock) -> Reply {
    match block {
        PressBlock::Unavailable(reason) => Reply::error(
            503,
            "Unavailable",
            "app_data_unavailable",
            "this app's data can't be used right now, so nothing was changed",
        )
        .with("reason", Value::String(reason.to_string())),
        PressBlock::OldSession => app_busy("the app's machine is being updated, try again soon"),
    }
}

/// The press whose app has data that the machine does not have (DS-R238): 503 as for data that
/// can't be used (DS-R228).
fn data_missing() -> Reply {
    Reply::error(
        503,
        "Unavailable",
        "app_data_unavailable",
        "The app's data is missing from the agent's machine. Nothing was changed. It comes back \
         when the agent's work ends.",
    )
    .with("reason", Value::String("missing".to_string()))
}

/// Whether the app has data that the machine must have before its core is started (DS-R238).
/// A history that can't be read refuses the press, as before (DS-R228).
pub(crate) fn has_data(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    page: &PageRow,
) -> Result<bool, Reply> {
    let set = store
        .data_set_of_page(&page.page_id)
        .map_err(|_| storage_unavailable())?;
    let Some(set) = set else {
        return Ok(false);
    };
    off_the_runtime(|| reading::has_database(layout, &set)).map_err(|reason| {
        if reason.is_unreadable() {
            let word = unreadable_word(Some(reason.as_str()));
            data_blocked(PressBlock::Unavailable(word))
        } else {
            storage_unavailable()
        }
    })
}

/// The app's data folder, relative to the workspace.
fn data_folder(ctx: &CallContext) -> Option<String> {
    data_folder_of(&ctx.page, &ctx.manifest)
}

fn data_folder_of(page: &PageRow, manifest: &AppManifest) -> Option<String> {
    let folder = manifest.data_folder.as_deref()?;
    Some(crate::data_sets::in_app(&page.path, folder))
}

/// Refuses a press on unreadable data before a machine is started for it.
pub(crate) async fn data_before_a_start(
    store: &Arc<SqliteWorkflowStore>,
    layout: &vam_storage::Drive9Layout,
    page: &PageRow,
    manifest: &AppManifest,
) -> Result<(), Reply> {
    // The removal of its workspace may have failed while this call waited (DS-R444).
    if store
        .space_is_going(&page.space_id)
        .map_err(|_| storage_unavailable())?
    {
        return Err(data_blocked(PressBlock::Unavailable(DELETING)));
    }
    if data_folder_of(page, manifest).is_none() {
        return Ok(());
    }
    let set = store
        .data_set_of_page(&page.page_id)
        .map_err(|_| storage_unavailable())?;
    let (store, layout) = (store.clone(), layout.clone());
    let page_id = page.page_id.clone();
    let block = tokio::task::spawn_blocking(move || {
        crate::data_sets::pressing::before_a_start(&store, &layout, &page_id, set.as_ref())
    });
    match block.await {
        Ok(Ok(None)) => Ok(()),
        Ok(Ok(Some(block))) => Err(data_blocked(block)),
        _ => Err(storage_unavailable()),
    }
}

/// Refuses a press, or a question of an agent, whose app's data is not in the machine or could not
/// be kept.
pub(crate) fn data_in_the_session(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    page: &PageRow,
    manifest: &AppManifest,
    session_id: &str,
) -> Result<(), Reply> {
    let folder = data_folder_of(page, manifest);
    let block = off_the_runtime(|| {
        let session = read_session_data(layout, session_id)
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        crate::data_sets::pressing::into_a_session(
            store,
            layout,
            &page.space_id,
            &page.page_id,
            folder.as_deref(),
            &session,
        )
    });
    match block {
        Ok(None) => Ok(()),
        Ok(Some(block)) => Err(data_blocked(block)),
        Err(_) => Err(storage_unavailable()),
    }
}

/// Reads files without holding up the other tasks of this thread, where the runtime has more
/// threads than one.
pub(crate) fn off_the_runtime<T>(work: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::current().runtime_flavor() {
        tokio::runtime::RuntimeFlavor::CurrentThread => work(),
        _ => tokio::task::block_in_place(work),
    }
}

/// Ends the row of a call that never reached a handler for want of a machine.
fn finish_capacity(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    session_id: Option<&str>,
    cold_start: bool,
    reply: Reply,
) -> Reply {
    end(
        store,
        &ctx.call_id,
        &Finish {
            status: status::FAILED,
            error_code: reply.error_code(),
            exit_code: None,
            stderr_tail: None,
            session_id,
            cold_start,
            release_key: false,
        },
        &reply,
    );
    reply
}

fn machine_unavailable(message: impl Into<String>) -> Reply {
    Reply::error(503, "Unavailable", "machine_unavailable", message).retry_after(RETRY_AFTER_SECS)
}

pub(crate) fn app_busy(message: impl Into<String>) -> Reply {
    Reply::error(429, "ResourceExhausted", "app_busy", message).retry_after(RETRY_AFTER_SECS)
}

/// What a machine is started for: the Space, its owner and agent, and a label for the session.
pub(crate) struct SessionNeed<'a> {
    pub store: &'a Arc<SqliteWorkflowStore>,
    pub manager: &'a SessionManager,
    pub space_id: &'a str,
    pub owner: &'a str,
    pub agent: &'a vam_spec::v1::AgentSpec,
    /// Names the session's run label (`app-call-<id>`, `outside-action-<id>`).
    pub label: String,
    /// No machine is started while this many places of the node are taken: [`SESSION_CAP`],
    /// and [`OPEN_CAP`] for an open.
    pub cap: usize,
}

/// The machine the call runs on: a live app session of the Space, or a new one from the golden
/// snapshot with `origin = 'app'`, the agent's image and VM size, counted in the node's 64, and
/// no egress grant (AP-R22, AP-R23, AP-R49; `brokers.rs` keys the grant off the origin).
pub async fn ensure_session(job: &CallJob, ctx: &CallContext) -> Result<Target, Reply> {
    ensure_session_for(&SessionNeed {
        store: &job.store,
        manager: &job.manager,
        space_id: &ctx.space_id,
        owner: &ctx.owner,
        agent: &ctx.agent,
        label: format!("app-call-{}", ctx.call_id),
        cap: SESSION_CAP,
    })
    .await
}

/// [`ensure_session`] for any caller that holds the Space's turn: an app call, or the confirm
/// of an outside action (OA-R19). No handler is called here.
pub(crate) async fn ensure_session_for(need: &SessionNeed<'_>) -> Result<Target, Reply> {
    let store = need.store;
    let layout = node_layout();
    let live = settled_live_session(store, &layout, need.space_id, RUN_LET_GO).await?;
    if let Some(live) = live {
        if live.origin == "app" {
            return app_machine(live);
        }
        // A run is live in the Space: the call goes into that run's session (AP-R24).
        return join_run_session(store, need.space_id, live).await;
    }
    start_if_free(need).await
}

/// The places of the node below which an open may still start a machine (FA-R161): a press may
/// use all of [`SESSION_CAP`].
pub(crate) const OPEN_CAP: usize = 56;

/// Why an open got no machine.
#[derive(Debug)]
pub(crate) enum NotNow {
    /// A run's machine is on its way up or away, or the daily move has the Space: give the turn
    /// back and try again.
    Later,
    No(Reply),
}

/// The machine an open looks in (FA-R161, FA-R162). The caller holds the Space's turn as an
/// open, with [`OPEN_CAP`] in `need`. Unlike [`ensure_session_for`] it waits for no run: what
/// that would wait for is [`NotNow::Later`]. It never stops or resumes one.
pub(crate) async fn machine_for_open(need: &SessionNeed<'_>) -> Result<Target, NotNow> {
    let store = need.store;
    let layout = node_layout();
    let live = store
        .live_session_on_workspace(need.space_id)
        .map_err(|_| NotNow::No(storage_unavailable()))?;
    let Some(live) = live else {
        // A start waits while the daily move has the Space, and no open waits in its turn. The
        // guard keeps the move away until the machine is up.
        let Some(_start) = store.space_moves.try_begin_start(need.space_id) else {
            return Err(NotNow::Later);
        };
        if files_are_settling(store, &layout, need.space_id) {
            return Err(NotNow::Later);
        }
        return start_if_free(need).await.map_err(NotNow::No);
    };
    if live.origin == "app" {
        return app_machine(live).map_err(NotNow::No);
    }
    if run_is_ending(store, &live.session_id) {
        return Err(NotNow::Later);
    }
    match live.state {
        ObservedState::Running => Ok(running(live)),
        ObservedState::Creating | ObservedState::Booting | ObservedState::Terminating => {
            Err(NotNow::Later)
        }
        _ => Err(NotNow::No(app_busy("the agent run's machine is not ready"))),
    }
}

/// The machine of `live`, which runs.
fn running(live: LiveSession) -> Target {
    Target {
        session_id: live.session_id,
        vm_id: live.vm_id,
        cold_start: false,
    }
}

/// The app's own machine, if it runs.
fn app_machine(live: LiveSession) -> Result<Target, Reply> {
    if live.state == ObservedState::Running {
        Ok(running(live))
    } else {
        Err(machine_unavailable("the app machine is not ready"))
    }
}

/// Starts the app's machine in a Space with no live session, unless a run holds it.
async fn start_if_free(need: &SessionNeed<'_>) -> Result<Target, Reply> {
    // A run waiting for its resume, or a parked run's reservation, holds the Space too.
    match crate::api::inbox::holding_run_on(need.store, need.space_id) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(app_busy("an agent run holds this Space")),
        Err(_) => return Err(storage_unavailable()),
    }
    if crate::app_idle::app_sessions_stopping() {
        return Err(machine_unavailable("the node is stopping"));
    }
    start_session(need).await
}

/// The machine of a live run, once it is up. A run that is being stopped or finalized is not
/// joined ([`settled_live_session`] waited for it); a machine still booting is waited for.
async fn join_run_session(
    store: &SqliteWorkflowStore,
    space_id: &str,
    mut live: LiveSession,
) -> Result<Target, Reply> {
    let deadline = Instant::now() + RUN_BOOT_WAIT;
    loop {
        if run_is_ending(store, &live.session_id) {
            return Err(app_busy("the agent run in this Space is ending"));
        }
        match live.state {
            ObservedState::Running => return Ok(running(live)),
            ObservedState::Creating | ObservedState::Booting if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                live = match store.live_session_on_workspace(space_id) {
                    Ok(Some(l)) => l,
                    Ok(None) => return Err(app_busy("the agent run in this Space is ending")),
                    Err(_) => return Err(storage_unavailable()),
                };
            }
            _ => return Err(app_busy("the agent run's machine is not ready")),
        }
    }
}

/// A run of this session is over, or being stopped or finalized: its machine goes away.
pub(crate) fn run_is_ending(store: &SqliteWorkflowStore, session_id: &str) -> bool {
    if store.session_ends.is_finalizing(session_id) {
        return true;
    }
    store
        .find_run_id_for_session(session_id)
        .ok()
        .flatten()
        .is_some_and(|run| {
            store.session_ends.run_stop_recorded(&run)
                || store
                    .get_run_state(&run)
                    .is_ok_and(|state| crate::receipt::is_terminal(&state))
        })
}

/// The Space's live session, after a run that has ended had a moment to let go of it (its
/// finalizer commits the workspace and frees it; the call then starts an app session).
///
/// A run whose machine is down already has no live session, while its finalizer still writes the
/// files back and holds the workspace: a machine started now could not have them. After a machine
/// died that takes seconds.
///
/// A machine can be dead before vamd has noticed, and its session still says that it runs. A call
/// sent to it would reach nothing, so it is waited for too: until the run is taken down, and then
/// until the run, which is picked up again (AR-4.5), has its new machine.
async fn settled_live_session(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    space_id: &str,
    let_go: Duration,
) -> Result<Option<LiveSession>, Reply> {
    let deadline = Instant::now() + let_go;
    // The run's session whose machine this call found dead.
    let mut died: Option<String> = None;
    loop {
        let live = store
            .live_session_on_workspace(space_id)
            .map_err(|_| storage_unavailable())?;
        let ending = match &live {
            Some(l) if l.origin == "app" => false,
            Some(l) => {
                let dead = machine_is_dead(store, &l.session_id);
                if dead {
                    died = Some(l.session_id.clone());
                }
                (dead && l.state == ObservedState::Running) || run_is_ending(store, &l.session_id)
            }
            // The run's dispatch tracks its session until the run waits to be resumed.
            None => {
                files_are_settling(store, layout, space_id)
                    || died
                        .as_deref()
                        .is_some_and(|session| store.session_ends.is_tracked(session))
                    || store
                        .resume_holding_workspace(space_id)
                        .map_err(|_| storage_unavailable())?
                        .is_some()
            }
        };
        if !ending {
            return Ok(live);
        }
        if Instant::now() >= deadline {
            return match live {
                Some(_) => Ok(live),
                None => Err(app_busy("the agent run in this Space is ending")),
            };
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The VMM that `session_id` recorded is gone, or has exited and only waits to be reaped. `false`
/// when the session recorded none, or what became of it can't be read.
fn machine_is_dead(store: &SqliteWorkflowStore, session_id: &str) -> bool {
    let Ok(session) = store.load_session(session_id) else {
        return false;
    };
    match (session.vmm_pid, session.vmm_start_time) {
        (Some(pid), Some(started)) => !crate::reconcile::process_runs(pid, started),
        _ => false,
    }
}

/// The workspace is held by a session whose machine is down and whose files are not written back.
fn files_are_settling(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    space_id: &str,
) -> bool {
    matches!(
        vam_storage::read_workspace_lock_holder(layout, space_id),
        Ok(Some(holder)) if store.session_ends.settle_pending(&holder)
    )
}

async fn start_session(need: &SessionNeed<'_>) -> Result<Target, Reply> {
    let store = need.store;
    // The agent's image and a VM size inside the operator's caps, as a run of it would get.
    let image = crate::node_base::resolve_run_image(store, need.agent).map_err(|e| {
        machine_unavailable(format!("the agent's machine image is unavailable: {e}"))
    })?;
    let session_id = crate::spaces::mint_id("sess-app-");
    let vm_id = format!("vm-{session_id}");
    // `POST /v1/sessions` answers with the session that has its idempotency key. A press's label
    // holds the call id, which the caller is told, so in an app's own place the key can't be
    // guessed: no request reads the place's id from it.
    let place = store
        .is_app_place(need.space_id)
        .map_err(|_| storage_unavailable())?;
    let label = if place {
        crate::spaces::mint_id(&format!("{}-", need.label))
    } else {
        need.label.clone()
    };
    match store.create_app_session(
        &session_id,
        &label,
        &vm_id,
        need.space_id,
        need.owner,
        need.cap,
    ) {
        Ok(()) => {}
        Err(AppSessionError::NodeFull) => {
            return Err(Reply::error(
                503,
                "Unavailable",
                "node_full",
                "this node is running its most sessions, try again soon",
            )
            .retry_after(RETRY_AFTER_SECS))
        }
        Err(AppSessionError::Store(e)) => {
            tracing::warn!("app session not created: {e}");
            return Err(storage_unavailable());
        }
    }
    if let Some(image) = image {
        let request = need
            .agent
            .resource_requirements
            .as_ref()
            .map(|r| (r.vcpu_count, r.memory_mib));
        let size = crate::vm_size::SizeClasses::from_env()
            .resolve_floor(request, crate::node_base::image_floor(&image));
        let row = crate::session_image::SessionImage {
            image: image.clone(),
            vcpu: size.size.vcpu,
            mem_mib: size.size.mem_mib,
            clamped: size.clamped,
        };
        if let Err(e) = store.set_session_image(&session_id, &row) {
            fail_session(need, &session_id).await;
            tracing::warn!("app session image not recorded: {e}");
            return Err(storage_unavailable());
        }
        crate::golden_queue::want(&image, row.vcpu, row.mem_mib);
    }
    let booted = need
        .manager
        .create_session(
            session_id.clone(),
            Some(label),
            vm_id.clone(),
            need.space_id.to_string(),
            "default".to_string(),
            None,
        )
        .await;
    if let Err(e) = booted {
        tracing::error!("app session {session_id} failed to boot: {e}");
        fail_session(need, &session_id).await;
        return Err(machine_unavailable(
            "the app's machine could not be started",
        ));
    }
    Ok(Target {
        session_id,
        vm_id,
        cold_start: true,
    })
}

/// Takes a session that did not boot down and marks it failed (AP-R23).
async fn fail_session(need: &SessionNeed<'_>, session_id: &str) {
    let _ = need.manager.terminate_session(session_id.to_string()).await;
    let _ = need
        .store
        .update_observed_state(session_id, ObservedState::Failed);
}

/// The workspace root as the guest sees it (`cwd` of the request is inside it).
pub(crate) fn guest_workspace_root(session_id: &str) -> PathBuf {
    #[cfg(feature = "process-guest")]
    if crate::process_mode::is_active() {
        return crate::manager::drive9_layout()
            .session_dir(session_id)
            .join("materialized")
            .join("workspace");
    }
    let _ = session_id;
    PathBuf::from("/mnt/drive9/workspace")
}

/// The app folder: the directory of the page's `page.json` path.
fn app_folder(page_path: &str) -> &str {
    page_path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

/// Where the machine has the app folder.
pub(crate) fn app_folder_in(workspace_root: &std::path::Path, page_path: &str) -> PathBuf {
    match app_folder(page_path) {
        "" => workspace_root.to_path_buf(),
        folder => workspace_root.join(folder),
    }
}

fn now_rfc3339() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// Builds the `RunAppHandler` request: argv from the pinned manifest, cwd the app folder, the
/// timeout, the output cap (256 KiB) and the snapshot.
pub fn handler_request(
    ctx: &CallContext,
    workspace_root: &std::path::Path,
) -> RunAppHandlerRequest {
    let cwd = app_folder_in(workspace_root, &ctx.page.path);
    RunAppHandlerRequest {
        argv: ctx.manifest.command.clone(),
        cwd: cwd.to_string_lossy().into_owned(),
        stdin: handler_stdin(
            &ctx.call_id,
            &ctx.action,
            &ctx.input,
            &ctx.by,
            &now_rfc3339(),
        ),
        timeout: Some(prost_types::Duration {
            seconds: ctx.manifest.timeout_secs as i64,
            nanos: 0,
        }),
        max_output_bytes: MAX_STDOUT_BYTES,
        snapshot_path: ctx.manifest.snapshot.clone().unwrap_or_default(),
        only_look: false,
        // Set for an app made of files that has data.
        has_data: false,
    }
}

/// Runs the handler on `target` and ends the call's row. The caller holds the Space's turn.
pub(crate) async fn forward(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    target: &Target,
) -> Reply {
    // Before anything of the press is kept or sent (team-apps TA-R171, TA-R173).
    if let Err(reply) = approvers_at_the_machine(store, ctx) {
        return reply;
    }
    // Kept before the machine gets anything of the press; without that it doesn't run
    // (team-apps TA-R182).
    if let Err(reply) = crate::app_values::keep(store, ctx) {
        return finish_capacity(store, ctx, None, target.cold_start, reply);
    }
    let small = vam_spec::small_app::is_small_app(&ctx.page.path);
    // An app made of files has no program of its own: its core is asked (FA-R40).
    let (req, wait, again) = if small {
        match core_press::request(store, ctx, target).await {
            Ok((req, wait, again)) => (req, wait, Some(again)),
            // The press was not sent.
            Err(reply) if reply.error_code() == Some("app_data_unavailable") => {
                return refuse(store, &ctx.call_id, reply)
            }
            Err(reply) => {
                return finish_capacity(store, ctx, None, target.cold_start, reply);
            }
        }
    } else {
        let req = handler_request(ctx, &guest_workspace_root(&target.session_id));
        let wait = Duration::from_secs(ctx.manifest.timeout_secs) + GUEST_GRACE;
        (req, wait, None)
    };
    let may_move = again.as_ref().is_some_and(core_press::Again::may_move);
    allow_the_press_to_save(store, ctx, target);
    // The row of a press by the agent names the machine from here on: what the agent is told when
    // the press fails, after a restart too, and the receipt go by that (UA-R35, UA-R39).
    if by_agent(ctx) {
        if let Err(e) = store.set_agent_press_session(&ctx.call_id, Some(&target.session_id)) {
            tracing::warn!("press {} not marked as sent: {e}", ctx.call_id);
            return finish_capacity(store, ctx, None, false, storage_unavailable());
        }
    }
    let mut answer = small_app::dial(&target.vm_id, &req, wait).await;
    // A press on data that change files have not run on did nothing. They run first, and then the
    // press is sent again, with a permit of its own (FA-R75).
    let older =
        |answer: &Result<_, _>| small && answer.as_ref().is_ok_and(core_press::needs_changes);
    if let Some(again) = again.filter(|_| older(&answer)) {
        if let Err(verdict) = core_press::run_changes(store, ctx, target, again).await {
            return core_press::end_unpressed(store, ctx, target, verdict);
        }
        // The change files may have run for long.
        if let Err(reply) = approvers_at_the_machine(store, ctx) {
            return reply;
        }
        allow_the_press_to_save(store, ctx, target);
        answer = small_app::dial(&target.vm_id, &req, wait).await;
    }
    // Nothing ran on a machine that has lost the app's data: no save is wanted, and an agent's
    // press never reached the app.
    let no_data = matches!(
        answer,
        Err(AppHandlerCallError::Guest {
            code: small_app::NO_DATA,
            ..
        })
    );
    // Nor was anything run for an app made of files whose request was not sent or was refused.
    // After a time-out or a broken link a late save still lands.
    let refused = matches!(
        answer,
        Err(AppHandlerCallError::Dial(_)
            | AppHandlerCallError::Guest { .. }
            | AppHandlerCallError::MachineUnavailable(_))
    );
    if no_data || (small && refused) {
        store.app_data.take_back(&target.session_id);
    }
    let unsent_press =
        by_agent(ctx) && (no_data || matches!(answer, Err(AppHandlerCallError::Dial(_))));
    if unsent_press {
        let _ = store.set_agent_press_session(&ctx.call_id, None);
    }
    // Nothing was pressed by an answer that asks for changes, so nothing of a press is unsaved,
    // and no save is wanted for it.
    if older(&answer) {
        store.app_data.take_back(&target.session_id);
    } else if answer.is_ok() {
        note_a_press_nobody_saved(store, ctx, target);
    }
    let verdict = match answer {
        Ok(resp) if small => {
            core_press::answer(ctx, target.cold_start, by_agent(ctx), may_move, &resp)
        }
        Ok(resp) => interpret(ctx, target.cold_start, &resp),
        Err(e) if small => core_press::no_answer(e, by_agent(ctx)),
        Err(e) => error_verdict(e),
    };
    let mut reply = verdict.reply;
    let mut final_status = verdict.status;
    if let Some(ok) = verdict.ok {
        // Still inside the Space's turn: the checkpoint after this call has been decided.
        match after_successful_call(store, ctx, target, &ok).await {
            Ok(durable) => reply = reply.with("durable", Value::Bool(durable)),
            Err(refusal) => {
                reply = refusal;
                final_status = status::FAILED;
            }
        }
    }
    end(
        store,
        &ctx.call_id,
        &Finish {
            status: final_status,
            error_code: reply.error_code(),
            exit_code: verdict.exit_code,
            stderr_tail: verdict.stderr_tail.as_deref(),
            session_id: (!unsent_press).then_some(target.session_id.as_str()),
            cold_start: target.cold_start,
            release_key: verdict.release_key,
        },
        &reply,
    );
    reply
}

/// The guest checkpoints the data folders after the handler, before it answers (DF-R7, DF-R30).
/// vamd allows that one checkpoint now, and forgets the previous call's outcome, so the outcome
/// read after the answer is this call's (DF-R10, DF-R13).
fn allow_the_press_to_save(store: &SqliteWorkflowStore, ctx: &CallContext, target: &Target) {
    store.app_data.allow_save(
        &target.session_id,
        crate::app_data::Permit {
            page_id: ctx.page.page_id.clone(),
            why: crate::data_sets::saving::Why {
                cause: vam_storage::Cause::Press,
                who: ctx.caller.clone(),
                press: Some(ctx.call_id.clone()),
            },
        },
    );
}

/// What the call is when the guest did not answer it. A machine that died or a connection
/// that broke mid-call is `failed` with a stored 503 (AP-R34), and the key stays: a retry
/// replays this answer instead of running the call again.
fn error_verdict(err: AppHandlerCallError) -> Verdict {
    match err {
        AppHandlerCallError::Guest {
            code: small_app::NO_DATA,
            ..
        } => Verdict::failed(status::REFUSED, data_missing()),
        AppHandlerCallError::Timeout(m) => Verdict::failed(
            status::TIMEOUT,
            Reply::error(504, "DeadlineExceeded", "handler_timeout", m),
        ),
        AppHandlerCallError::MachineUnavailable(m)
        | AppHandlerCallError::Dial(m)
        | AppHandlerCallError::Transport(m)
        | AppHandlerCallError::Protocol(m) => Verdict::capacity(machine_unavailable(m)),
        AppHandlerCallError::Guest { message, .. } => {
            Verdict::capacity(machine_unavailable(message))
        }
    }
}

/// The receipt lines of a run (AP-R24, UA-R39), oldest first, as `{callId, pageId, version,
/// action, status, by, reportedBy, note}`: one per press by the owner that ran in the run's
/// session, and one per press by the run's agent that was handed to a machine of the run, an
/// earlier one included. The guest ran it and reported the result: the receipt says so and does
/// not vouch for what the handler did. Never the input. Empty (the receipt has no `appCalls`)
/// when there is neither.
pub fn receipt_lines(store: &SqliteWorkflowStore, run_id: &str) -> Vec<Value> {
    let session_id = store
        .get_run_spec_context(run_id)
        .ok()
        .and_then(|(_, session, _)| session)
        .unwrap_or_default();
    store
        .app_calls_for_receipt(&session_id, run_id)
        .unwrap_or_default()
        .iter()
        .map(|c| {
            let (by, note) = if c.by_agent {
                ("agent", AGENT_RECEIPT_NOTE)
            } else {
                ("owner", RECEIPT_NOTE)
            };
            let mut line = json!({
                "callId": c.call_id,
                "pageId": c.page_id,
                "version": c.version,
                "action": c.action,
                "status": c.status,
                "by": by,
                "reportedBy": "guest",
                "note": note,
            });
            // A shared app is not the run's own, so its line says which and whose (TA-R106).
            if let Some(page) = shared_page_of(store, c) {
                line["title"] = json!(page.title);
                line["owner"] = json!(store.shown_name(&page.owner_user_id));
            }
            line
        })
        .collect()
}

/// The page of a press in an app's own place, while it exists and the person who pressed may
/// still see it: a title and an owner's name can change after that ends.
fn shared_page_of(store: &SqliteWorkflowStore, call: &CallRow) -> Option<PageRow> {
    let page_id = call.page_id.as_deref()?;
    if !store.is_app_place(&call.space_id).ok()? {
        return None;
    }
    let_in(store, page_id, &call.user_id, Level::Look).ok()
}

/// How a receipt line reads (AP-R24).
pub const RECEIPT_NOTE: &str = "app call by owner, reported by the guest";
/// How the line of a press by the agent reads (UA-R39).
pub const AGENT_RECEIPT_NOTE: &str = "pressed by the agent, reported by the guest";

/// The one function that runs after a handler returned `ok: true` and before the answer is
/// stored, inside the Space's turn. It reads vamd's own record of the data checkpoint the guest
/// took after this call (DF-R13, DF-R14) and returns the reply's `durable`: true only when the
/// checkpoint moved the pointer, false for any other outcome, no data folder and no record
/// included. The guest's word is never used. An `Err` becomes the call's answer and `failed`.
pub async fn after_successful_call(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    target: &Target,
    _ok: &CallOk,
) -> Result<bool, Reply> {
    let outcome = store.app_data.outcome(&target.session_id);
    let durable = outcome
        .as_ref()
        .is_some_and(crate::app_data::CheckpointOutcome::durable);
    if let Some(crate::app_data::CheckpointOutcome::NotDurable(reason)) = outcome {
        write_failed_event_without_a_run(store, ctx, target, reason);
    }
    Ok(durable)
}

/// `app_data_checkpoint_failed` for an app session, which has no run to carry it: the commit
/// handler wrote none. The event goes on the run that published the version the call ran
/// against, so the owner can find it with that run's events.
fn write_failed_event_without_a_run(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    target: &Target,
    reason: crate::app_data::NotDurable,
) {
    let crate::app_data::NotDurable::Failed(reason) = reason else {
        return;
    };
    if !matches!(store.find_run_id_for_session(&target.session_id), Ok(None)) {
        return;
    }
    let Ok(Some(version)) = store.get_page_version(&ctx.page.page_id, ctx.page.current_version)
    else {
        return;
    };
    // A version that no run published has no run to carry the event.
    if version.run_id.is_empty() {
        return;
    }
    if let Some(set) = pressed_set(store, ctx, target) {
        crate::app_data::emit_checkpoint_failed(store, &version.run_id, reason, &set);
    }
}

/// The pressed app's data set, as its session holds it or else from the register.
fn pressed_set(store: &SqliteWorkflowStore, ctx: &CallContext, target: &Target) -> Option<HeldSet> {
    let layout = node_layout();
    let held = match read_session_data(&layout, &target.session_id) {
        Ok(SessionData::Held(held)) => held.get(&ctx.page.page_id).cloned(),
        _ => None,
    };
    let from_register = || {
        let set = store.data_set_of_page(&ctx.page.page_id).ok().flatten()?;
        Some(HeldSet {
            id: set.id,
            folder: set.folder,
            version: None,
            last_save: None,
            saving: None,
        })
    };
    held.or_else(from_register)
}

/// The handler ran, and its data was not saved, but the data set doesn't say so yet: no save ever
/// began, because the machine did not ask or vamd refused the request before it looked at the data
/// (its lease, a run being stopped), or the save broke off before it came to this app. The press
/// may be in the machine only, so the data is `not_saved` until a save works (DS-R226), and a
/// request that still comes is refused.
fn note_a_press_nobody_saved(store: &SqliteWorkflowStore, ctx: &CallContext, target: &Target) {
    use crate::app_data::{CheckpointOutcome, NotDurable};
    if data_folder(ctx).is_none() {
        return;
    }
    let (session_id, page_id) = (&target.session_id, &ctx.page.page_id);
    let never_began = store.app_data.begin(session_id);
    if let Some(ticket) = never_began {
        let failed = NotDurable::Failed(crate::data_sets::Reason::ReadFailed);
        let outcome = CheckpointOutcome::NotDurable(failed);
        store.app_data.finish(session_id, ticket, outcome);
    }
    let reason = match store.app_data.outcome(session_id) {
        Some(CheckpointOutcome::NotDurable(NotDurable::Failed(reason))) => reason,
        Some(CheckpointOutcome::NotDurable(NotDurable::Unavailable)) => {
            crate::data_sets::Reason::StorageFailed
        }
        _ => return,
    };
    // An end closes the gate before it saves, and each of its saves takes this lock. So either
    // the end saves after this and has the last word, or it has begun and this keeps quiet.
    store.data_set_locks.with(&ctx.space_id, || {
        if !store.app_data.is_open(session_id) {
            return;
        }
        // Without a data set the app was deleted meanwhile. Any other state is noted already.
        if let Ok(Some(set)) = store.data_set_of_page(page_id) {
            if set.state == crate::data_sets::State::Safe {
                tracing::warn!(page = %page_id, "no save of an app's data followed a press");
                crate::data_sets::saving::note_state(store, page_id, Some(reason));
            }
        }
    });
    if never_began.is_none() {
        return;
    }
    // A session without a run gets its event from `write_failed_event_without_a_run`.
    if let Ok(Some(run)) = store.find_run_id_for_session(session_id) {
        if let Some(set) = pressed_set(store, ctx, target) {
            crate::app_data::emit_checkpoint_failed(store, &run, reason, &set);
        }
    }
}

// ---- the handler's answer -------------------------------------------------------------------

struct Verdict {
    status: &'static str,
    reply: Reply,
    ok: Option<CallOk>,
    exit_code: Option<i64>,
    stderr_tail: Option<String>,
    release_key: bool,
}

impl Verdict {
    fn failed(status: &'static str, reply: Reply) -> Self {
        Self {
            status,
            reply,
            ok: None,
            exit_code: None,
            stderr_tail: None,
            release_key: false,
        }
    }

    fn capacity(reply: Reply) -> Self {
        Self {
            release_key: false,
            ..Self::failed(status::FAILED, reply)
        }
    }
}

/// Turns the guest's answer into the call's (AP-R31 to AP-R33, design 4.5).
fn interpret(ctx: &CallContext, cold_start: bool, resp: &RunAppHandlerResponse) -> Verdict {
    let tail = tail_text(&resp.stderr_tail, STDERR_TAIL_BYTES);
    let stderr_tail = Some(tail.clone()).filter(|t| !t.is_empty());
    let exit_code = Some(i64::from(resp.exit_code));
    let verdict = |status: &'static str, reply: Reply, ok: Option<CallOk>| Verdict {
        status,
        reply,
        ok,
        exit_code,
        stderr_tail: stderr_tail.clone(),
        release_key: false,
    };
    let answer = read_answer(resp);
    let code = answer.error_code().unwrap_or_default();
    let text = answer
        .error_text(ctx.manifest.timeout_secs)
        .unwrap_or_default();
    let with_tail = |reply: Reply| reply.with("stderrTail", Value::String(tail.clone()));
    match answer {
        HandlerAnswer::TimedOut => verdict(
            status::TIMEOUT,
            Reply::error(504, "DeadlineExceeded", code, text),
            None,
        ),
        HandlerAnswer::OutputTooLarge => verdict(
            status::FAILED,
            Reply::error(413, "InvalidArgument", code, text),
            None,
        ),
        HandlerAnswer::Exited { .. } | HandlerAnswer::BadOutput { .. } => verdict(
            status::FAILED,
            with_tail(Reply::error(422, "InvalidArgument", code, text)),
            None,
        ),
        HandlerAnswer::Refused {
            code: app_code,
            message,
        } => verdict(
            status::APP_ERROR,
            Reply::error(422, "InvalidArgument", code, text)
                .with("appCode", Value::String(app_code))
                .with("appMessage", Value::String(message)),
            None,
        ),
        HandlerAnswer::Worked { result, state } => worked(ctx, cold_start, resp, result, state),
    }
}

/// The verdict of a handler that said `ok: true`.
fn worked(
    ctx: &CallContext,
    cold_start: bool,
    resp: &RunAppHandlerResponse,
    result: Value,
    state: Option<Value>,
) -> Verdict {
    let tail = tail_text(&resp.stderr_tail, STDERR_TAIL_BYTES);
    let duration_ms = ctx.started.elapsed().as_millis() as u64;
    let mut body = json!({
        "callId": ctx.call_id,
        "status": status::OK,
        "result": result,
        "coldStart": cold_start,
        "durationMs": duration_ms,
    });
    if let (Some(s), Some(map)) = (&state, body.as_object_mut()) {
        map.insert("state".to_string(), s.clone());
    }
    Verdict {
        status: status::OK,
        reply: Reply::ok(body),
        ok: Some(CallOk { result, state }),
        exit_code: Some(i64::from(resp.exit_code)),
        stderr_tail: Some(tail).filter(|t| !t.is_empty()),
        release_key: false,
    }
}

// Tests live in `tests` below: the handler's answer and the request shape. The route's gate and
// the session start are covered in `tests/page_calls_api_tests.rs`.
#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> CallContext {
        let manifest = app_manifest::validate(&json!({
            "v": 1, "format": "blocks/1", "page": "page.blocks",
            "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 3 },
            "actions": { "add": { "input": {} } },
            "snapshot": "snapshot.json",
            "schema": { "type": "object" }
        }))
        .unwrap();
        CallContext {
            call_id: "pc_1".into(),
            page: PageRow {
                page_id: "pg_1".into(),
                owner_user_id: "u".into(),
                space_id: "sp_1".into(),
                path: "apps/counter/page.json".into(),
                kind: "app".into(),
                title: "Counter".into(),
                size: None,
                refresh_note: None,
                agent_urn: String::new(),
                agent_version: String::new(),
                origin_thread_id: String::new(),
                current_version: 1,
                created_at: 0,
                updated_at: 0,
                seq: 0,
                template_scope: None,
                audience: "owner".into(),
                snapshot_manifest: None,
                snapshot_at: None,
            },
            space_id: "sp_1".into(),
            owner: "u".into(),
            caller: "colleague".into(),
            agent: vam_spec::v1::AgentSpec::default(),
            manifest,
            action: "add".into(),
            input: Map::new(),
            at: None,
            by: PressedBy::Person {
                name: "Roshan".into(),
            },
            started: Instant::now(),
        }
    }

    fn resp(exit: i32, stdout: &str) -> RunAppHandlerResponse {
        RunAppHandlerResponse {
            exit_code: exit,
            stdout: stdout.as_bytes().to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn an_ok_handler_answers_200_with_result_state_and_cold_start() {
        let v = interpret(
            &ctx(),
            true,
            &resp(
                0,
                r#"{"ok":true,"result":{"message":"Added"},"state":{"count":2}}"#,
            ),
        );
        assert_eq!(v.status, "ok");
        assert_eq!(v.reply.http_status, 200);
        assert_eq!(v.reply.body["status"], "ok");
        assert_eq!(v.reply.body["state"]["count"], 2);
        assert_eq!(v.reply.body["result"]["message"], "Added");
        assert_eq!(v.reply.body["coldStart"], true);
        assert!(v.reply.body["callId"].as_str().unwrap().starts_with("pc_"));
        assert!(v.reply.body.get("durationMs").is_some());
        assert!(v.ok.is_some());
    }

    #[test]
    fn a_long_message_is_cut_to_200_characters() {
        let long = "x".repeat(300);
        let out = format!(r#"{{"ok":true,"result":{{"message":"{long}"}},"state":{{}}}}"#);
        let v = interpret(&ctx(), false, &resp(0, &out));
        assert_eq!(
            v.reply.body["result"]["message"].as_str().unwrap().len(),
            200
        );
    }

    #[test]
    fn ok_false_is_app_error_with_code_and_message_and_no_state() {
        let v = interpret(
            &ctx(),
            false,
            &resp(
                0,
                r#"{"ok":false,"error":{"code":"no_good","message":"The counter said no"}}"#,
            ),
        );
        assert_eq!(v.status, "app_error");
        assert_eq!(v.reply.http_status, 422);
        assert_eq!(v.reply.error_code(), Some("app_error"));
        assert_eq!(v.reply.body["appCode"], "no_good");
        assert_eq!(v.reply.body["appMessage"], "The counter said no");
        assert!(v.reply.body.get("state").is_none());
        assert!(v.ok.is_none());
    }

    #[test]
    fn a_crash_is_handler_exit_with_the_stderr_tail_and_no_state() {
        let mut r = resp(3, "");
        r.stderr_tail = b"boom: the handler crashed\n".to_vec();
        let v = interpret(&ctx(), false, &r);
        assert_eq!(v.reply.http_status, 422);
        assert_eq!(v.reply.error_code(), Some("handler_exit"));
        assert!(v.reply.body["stderrTail"]
            .as_str()
            .unwrap()
            .contains("boom"));
        assert!(v.reply.body.get("state").is_none());
        assert_eq!(v.exit_code, Some(3));
        assert!(v.stderr_tail.unwrap().contains("boom"));
    }

    #[test]
    fn junk_and_odd_shapes_are_handler_bad_output() {
        for out in [
            "this is not json",
            "[1]",
            r#"{"ok":"yes"}"#,
            r#"{"ok":false}"#,
            r#"{"ok":true,"result":3}"#,
            r#"{"ok":true,"state":[]}"#,
        ] {
            let v = interpret(&ctx(), false, &resp(0, out));
            assert_eq!(v.reply.http_status, 422, "{out}");
            assert_eq!(v.reply.error_code(), Some("handler_bad_output"), "{out}");
            assert!(v.ok.is_none(), "{out}");
        }
    }

    #[test]
    fn a_timeout_is_504_and_a_truncated_output_is_413() {
        let mut r = resp(124, "");
        r.timed_out = true;
        let v = interpret(&ctx(), false, &r);
        assert_eq!(v.status, "timeout");
        assert_eq!(v.reply.http_status, 504);
        assert_eq!(v.reply.error_code(), Some("handler_timeout"));
        let mut r = resp(137, "x");
        r.stdout_truncated = true;
        let v = interpret(&ctx(), false, &r);
        assert_eq!(v.reply.http_status, 413);
        assert_eq!(v.reply.error_code(), Some("output_too_large"));
    }

    #[test]
    fn a_failed_snapshot_write_is_not_an_ok_answer() {
        let mut r = resp(0, r#"{"ok":true,"state":{"a":1}}"#);
        r.snapshot_error = "snapshot not written: disk full".into();
        let v = interpret(&ctx(), false, &r);
        assert_eq!(v.reply.error_code(), Some("handler_bad_output"));
    }

    #[test]
    fn the_request_carries_argv_cwd_stdin_timeout_cap_and_snapshot() {
        let mut c = ctx();
        c.input.insert("by".into(), json!(2));
        let req = handler_request(&c, std::path::Path::new("/mnt/drive9/workspace"));
        assert_eq!(req.argv, vec!["python3", "handler.py"]);
        assert_eq!(req.cwd, "/mnt/drive9/workspace/apps/counter");
        assert_eq!(req.snapshot_path, "snapshot.json");
        assert_eq!(req.timeout.as_ref().unwrap().seconds, 3);
        assert_eq!(req.max_output_bytes, 256 * 1024);
        let stdin: Value = serde_json::from_slice(&req.stdin).unwrap();
        assert_eq!(stdin["v"], 1);
        assert_eq!(stdin["action"], "add");
        assert_eq!(stdin["input"]["by"], 2);
        assert_eq!(stdin["callId"], "pc_1");
        assert!(stdin["now"].as_str().unwrap().ends_with('Z'));
        assert_eq!(stdin["by"], json!({ "kind": "person", "name": "Roshan" }));
        // A page at the workspace root runs in the root.
        c.page.path = "page.json".into();
        let req = handler_request(&c, std::path::Path::new("/w"));
        assert_eq!(req.cwd, "/w");
    }

    /// UA-R12: the display name, else the username, else an empty name.
    #[test]
    fn a_person_is_named_by_display_name_then_username_then_nothing() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let name = |id: &str| match pressed_by_person(&store, id) {
            PressedBy::Person { name } => name,
            other => panic!("{other:?}"),
        };
        let make = |username: &str, display: Option<&str>| {
            store
                .create_managed_user_generated_named(
                    username,
                    "pw-secret-1",
                    crate::users::UserRole::Member,
                    display,
                )
                .unwrap()
                .user_id
        };
        assert_eq!(name(&make("carl", Some("Carl C"))), "Carl C");
        assert_eq!(name(&make("dana", None)), "dana");
        assert_eq!(name("no-such-user"), "");
    }

    #[test]
    fn the_output_cap_is_the_guests() {
        assert_eq!(
            MAX_STDOUT_BYTES,
            vam_runtime::app_handler::MAX_STDOUT_BYTES as u64
        );
    }

    #[test]
    fn no_failure_after_the_gate_frees_the_key() {
        let cap = Verdict::capacity(machine_unavailable("x"));
        assert!(!cap.release_key);
        let v = interpret(&ctx(), false, &resp(3, ""));
        assert!(!v.release_key);
    }

    #[test]
    fn input_over_64_kib_is_413_input_too_large_and_64_kib_itself_passes() {
        assert!(check_input_cap(MAX_INPUT_BYTES as i64).is_ok());
        let r = check_input_cap(MAX_INPUT_BYTES as i64 + 1).unwrap_err();
        assert_eq!(r.http_status, 413);
        assert_eq!(r.error_code(), Some("input_too_large"));
        // The size is the input's JSON text, as the row records it.
        let big = json!({ "note": "x".repeat(MAX_INPUT_BYTES) });
        let (_, bytes) = input_hash("add", &big);
        assert_eq!(
            check_input_cap(bytes).unwrap_err().error_code(),
            Some("input_too_large")
        );
    }

    #[test]
    fn handler_output_over_256_kib_is_413_output_too_large() {
        assert_eq!(MAX_STDOUT_BYTES, 256 * 1024);
        let mut r = resp(0, "x");
        r.stdout_truncated = true;
        let v = interpret(&ctx(), false, &r);
        assert_eq!(v.reply.http_status, 413);
        assert_eq!(v.reply.error_code(), Some("output_too_large"));
        assert!(v.ok.is_none());
    }

    #[test]
    fn ten_calls_burst_then_429_rate_limited_with_retry_after_then_30_a_minute() {
        let limiter = PerUserLimiter::new();
        let t0 = std::time::Instant::now();
        for i in 0..CALL_BURST {
            assert!(check_rate(&limiter, "u", "pg_1", t0).is_ok(), "call {i}");
        }
        let r = check_rate(&limiter, "u", "pg_1", t0).unwrap_err();
        assert_eq!(r.http_status, 429);
        assert_eq!(r.error_code(), Some("rate_limited"));
        // One token comes back every 2 s at 30 a minute.
        assert_eq!(r.retry_after, Some(2));
        // Another page and another user have their own bucket.
        assert!(check_rate(&limiter, "u", "pg_2", t0).is_ok());
        assert!(check_rate(&limiter, "v", "pg_1", t0).is_ok());
        // After 2 s one more call passes, then it is refused again.
        let t1 = t0 + Duration::from_secs(2);
        assert!(check_rate(&limiter, "u", "pg_1", t1).is_ok());
        assert!(check_rate(&limiter, "u", "pg_1", t1).is_err());
        // A minute of quiet refills the whole burst, and no more.
        let t2 = t1 + Duration::from_secs(60);
        for _ in 0..CALL_BURST {
            assert!(check_rate(&limiter, "u", "pg_1", t2).is_ok());
        }
        assert!(check_rate(&limiter, "u", "pg_1", t2).is_err());
    }

    #[test]
    fn a_guest_that_dies_mid_call_fails_the_call_and_keeps_its_key() {
        for err in [
            AppHandlerCallError::Transport("connection reset".into()),
            AppHandlerCallError::Protocol("short frame".into()),
            AppHandlerCallError::Dial("no socket".into()),
            AppHandlerCallError::MachineUnavailable("no network rule".into()),
        ] {
            let v = error_verdict(err);
            assert_eq!(v.status, "failed");
            assert_eq!(v.reply.http_status, 503);
            assert_eq!(v.reply.error_code(), Some("machine_unavailable"));
            assert_eq!(v.reply.retry_after, Some(RETRY_AFTER_SECS));
            assert!(!v.release_key);
        }
        let v = error_verdict(AppHandlerCallError::Timeout("late".into()));
        assert_eq!((v.status, v.reply.http_status), ("timeout", 504));
        assert!(!v.release_key);
    }

    #[test]
    fn a_busy_answer_is_429_with_retry_after() {
        let r = app_busy("x");
        assert_eq!(r.http_status, 429);
        assert_eq!(r.error_code(), Some("app_busy"));
        assert_eq!(r.retry_after, Some(RETRY_AFTER_SECS));
    }

    // ---- the checkpoint after a call (DF-R13, DF-R14) -------------------------------------

    use crate::app_data::{CheckpointOutcome, NotDurable};
    use crate::data_sets::Reason;

    fn target() -> Target {
        Target {
            session_id: "sess-app-1".into(),
            vm_id: "vm-1".into(),
            cold_start: false,
        }
    }

    fn ok() -> CallOk {
        CallOk {
            result: json!({}),
            state: None,
        }
    }

    async fn durable_after(
        store: &SqliteWorkflowStore,
        outcome: Option<CheckpointOutcome>,
    ) -> bool {
        store
            .app_data
            .allow_save("sess-app-1", crate::app_data::test_press("page"));
        if let Some(outcome) = outcome {
            let ticket = store.app_data.begin("sess-app-1").expect("ticket");
            store.app_data.finish("sess-app-1", ticket, outcome);
        }
        after_successful_call(store, &ctx(), &target(), &ok())
            .await
            .expect("hook")
    }

    #[tokio::test]
    async fn the_reply_is_durable_only_when_vamds_own_record_says_the_checkpoint_succeeded() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        assert!(durable_after(&store, Some(CheckpointOutcome::Durable { version: 2 })).await);
        for outcome in [
            NotDurable::Failed(Reason::OverEntries),
            NotDurable::Failed(Reason::OverBytes),
            NotDurable::Failed(Reason::Timeout),
            NotDurable::Failed(Reason::ReadFailed),
            NotDurable::Unavailable,
        ] {
            assert!(
                !durable_after(&store, Some(CheckpointOutcome::NotDurable(outcome))).await,
                "{outcome:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_app_call_with_no_data_folder_is_not_durable() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        assert!(
            !durable_after(
                &store,
                Some(CheckpointOutcome::NotDurable(NotDurable::NoDataFolders))
            )
            .await
        );
    }

    #[tokio::test]
    async fn a_call_the_guest_never_checkpointed_is_not_durable_and_never_reads_the_previous_one() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        assert!(durable_after(&store, Some(CheckpointOutcome::Durable { version: 2 })).await);
        // The next call marks a handler run, and the guest says nothing: no record.
        assert!(!durable_after(&store, None).await);
    }

    #[tokio::test]
    async fn an_over_limit_call_in_an_app_session_writes_its_event_on_the_publishing_run() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let mut c = ctx();
        let published = store
            .publish_page_version(&crate::pages::NewVersion {
                owner_user_id: "u",
                space_id: "sp_1",
                path: "apps/counter/page.json",
                kind: "app",
                title: "Counter",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:x",
                agent_version: "1",
                thread_id: "th",
                manifest_hash: "mh",
                source_manifest: None,
                run_id: "run-publisher",
                call_id: "call-1",
                bytes_total: 1,
                asset_count: 0,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap();
        c.page.page_id = published.page_id;
        store
            .add_data_set(
                &crate::data_sets::AppPage {
                    page_id: c.page.page_id.clone(),
                    owner_user_id: "u".into(),
                    space_id: "sp_1".into(),
                    path: "apps/counter/page.json".into(),
                    version: 1,
                    manifest_hash: "mh".into(),
                },
                "apps/counter/data",
                crate::data_sets::State::Safe,
                None,
            )
            .unwrap();
        c.page.current_version = published.version;
        store
            .app_data
            .allow_save("sess-app-1", crate::app_data::test_press("page"));
        let ticket = store.app_data.begin("sess-app-1").unwrap();
        store.app_data.finish(
            "sess-app-1",
            ticket,
            CheckpointOutcome::NotDurable(NotDurable::Failed(Reason::OverEntries)),
        );
        let durable = after_successful_call(&store, &c, &target(), &ok())
            .await
            .unwrap();
        assert!(!durable);
        let events = store.read_outbox_for_run("run-publisher", 0).unwrap();
        let failed: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == crate::events::TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED)
            .collect();
        assert_eq!(failed.len(), 1);
        assert!(failed[0].payload.contains("over_entries"));
    }

    #[test]
    fn a_press_on_a_machine_that_lost_the_data_says_so_and_that_nothing_changed() {
        let v = error_verdict(AppHandlerCallError::Guest {
            code: small_app::NO_DATA,
            message: "the app's data is missing".into(),
        });
        assert_eq!(v.status, "refused");
        assert_eq!(v.reply.http_status, 503);
        assert_eq!(v.reply.error_code(), Some("app_data_unavailable"));
        assert_eq!(v.reply.body["reason"], "missing");
        assert_eq!(v.reply.body["code"], "Unavailable");
        assert_eq!(
            v.reply.body["message"],
            "The app's data is missing from the agent's machine. Nothing was changed. It comes \
             back when the agent's work ends."
        );
    }

    // ---- data that can't be used (DS-R213, R221, R228, R257) ----

    use crate::data_sets::test_node::Node;
    use crate::data_sets::tests::{files, SPACE};

    const S: &str = "sess-app-1";

    /// A call of the app at `apps/<name>/page.json` on this node.
    fn call_of(page_id: &str, name: &str, data_folder: Option<&str>) -> CallContext {
        let mut ctx = ctx();
        ctx.page.page_id = page_id.to_string();
        ctx.page.path = format!("apps/{name}/page.json");
        ctx.page.space_id = SPACE.to_string();
        ctx.space_id = SPACE.to_string();
        ctx.manifest.data_folder = data_folder.map(str::to_string);
        ctx
    }

    async fn before(node: &Node, ctx: &CallContext) -> Result<(), Reply> {
        data_before_a_start(&node.store, node.wm.layout(), &ctx.page, &ctx.manifest).await
    }

    async fn inside(node: &Node, ctx: &CallContext) -> Result<(), Reply> {
        data_in_the_session(&node.store, node.wm.layout(), &ctx.page, &ctx.manifest, S)
    }

    fn refused(reply: Result<(), Reply>) -> (u16, String, String) {
        let reply = reply.expect_err("refused");
        let text = |key: &str| reply.body[key].as_str().unwrap_or_default().to_string();
        (reply.http_status, text("errorCode"), text("reason"))
    }

    fn unavailable(reason: &str) -> (u16, String, String) {
        (503, "app_data_unavailable".into(), reason.into())
    }

    #[tokio::test]
    async fn a_press_on_unreadable_data_is_refused_and_runs_nothing() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let plain = node.publish("plain", None);
        let call = call_of(&page, "bills", Some("data"));
        before(&node, &call).await.unwrap();
        node.damage(&page);
        node.start(S, None);
        // In the machine that was started, and before another one is.
        assert_eq!(
            refused(inside(&node, &call).await),
            unavailable("unreadable")
        );
        assert_eq!(
            refused(before(&node, &call).await),
            unavailable("unreadable")
        );
        // Another app of the Space works.
        let other = call_of(&plain, "plain", None);
        before(&node, &other).await.unwrap();
        inside(&node, &other).await.unwrap();
        // A history of a newer VAM says so.
        let newer = "UPDATE data_sets SET state_reason = 'newer_format'";
        let changed = node
            .store
            .connection
            .lock()
            .unwrap()
            .execute(newer, [])
            .unwrap();
        assert_eq!(changed, 1);
        assert_eq!(
            refused(inside(&node, &call).await),
            unavailable("newer_format")
        );
    }

    /// After a machine died its run has no live session, and its finalizer still holds the files.
    #[tokio::test]
    async fn a_press_waits_for_the_files_of_a_run_whose_machine_is_gone() {
        let (node, _) = Node::with_bills(&[("a", b"one")]);
        let (store, layout) = (&node.store, node.wm.layout());
        node.wm.acquire_lock(SPACE, "sess-dead").unwrap();
        store.session_ends.track("sess-dead");
        // The lock of a session that has nothing left to write back is not waited for.
        let brief = Duration::from_millis(300);
        let live = settled_live_session(store, layout, SPACE, brief).await;
        assert!(live.unwrap().is_none());
        store.session_ends.begin_finalize("sess-dead");
        let busy = settled_live_session(store, layout, SPACE, brief).await;
        assert_eq!(
            busy.expect_err("still settling").error_code(),
            Some("app_busy")
        );
        let settle = async {
            tokio::time::sleep(brief).await;
            node.wm.release_lock(SPACE, "sess-dead").unwrap();
            store.session_ends.finish_settle("sess-dead");
        };
        let started = Instant::now();
        let (live, ()) = tokio::join!(
            settled_live_session(store, layout, SPACE, RUN_LET_GO),
            settle
        );
        assert!(live.unwrap().is_none());
        assert!(started.elapsed() >= brief);
    }

    #[tokio::test]
    async fn a_press_on_an_app_that_could_not_move_is_refused() {
        let node = Node::new();
        let older = node.publish("a", Some("data"));
        let newer = node.publish("a/data/inner", Some("store"));
        let lost = node.publish("lost", Some("data"));
        let head = [
            ("apps/a/data/x", &b"1"[..]),
            ("apps/a/data/inner/store/y", b"2"),
            ("apps/lost/data/z", b"a chunk that will be gone"),
        ];
        let hash = node.set_head(&files(&head));
        let chunks = vam_storage::ChunkStore::new(node.layout.clone());
        let list = vam_storage::ManifestManager::new(node.layout.clone(), chunks)
            .get_manifest(SPACE, &hash)
            .unwrap();
        let gone = list.files.iter().find(|f| f.path.ends_with("/z")).unwrap();
        std::fs::remove_file(node.layout.chunk_path(&gone.chunks[0])).unwrap();
        node.move_all();
        // The machine can't be made of a HEAD with a missing chunk, so only its file is written.
        node.add_session(S, None);
        node.data_session(S).put_in(1 << 20).unwrap();
        inside(&node, &call_of(&older, "a", Some("data")))
            .await
            .unwrap();
        let call = call_of(&newer, "a/data/inner", Some("store"));
        assert_eq!(refused(inside(&node, &call).await), unavailable("overlap"));
        let call = call_of(&lost, "lost", Some("data"));
        assert_eq!(
            refused(inside(&node, &call).await),
            unavailable("move_failed")
        );
    }

    #[tokio::test]
    async fn an_app_has_data_only_when_its_newest_version_holds_a_database() {
        for (files, want) in [
            (&[("app.db", &b"rows"[..])][..], true),
            (&[("app.db", b"")], false),
            (&[("screen.json", b"{}")], false),
            (&[], false),
        ] {
            let (node, page) = Node::with_bills(files);
            let call = call_of(&page, "bills", Some("data"));
            let got = has_data(&node.store, node.wm.layout(), &call.page).unwrap();
            assert_eq!(got, want, "{files:?}");
        }
        // Data that can't be read refuses the press, as it always did (DS-R228).
        let (node, page) = Node::with_bills(&[("app.db", b"rows")]);
        node.damage(&page);
        let call = call_of(&page, "bills", Some("data"));
        let reply = has_data(&node.store, node.wm.layout(), &call.page).expect_err("refused");
        assert_eq!(reply.body["reason"], "unreadable");
    }

    #[tokio::test]
    async fn a_press_into_an_old_session_is_busy() {
        use vam_storage::app_data_state::{write_app_data_state, AppDataState};
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.add_session(S, None);
        let old = AppDataState {
            dirs: vec!["workspace/apps/bills/data".into()],
            checkpoint: None,
        };
        std::fs::create_dir_all(node.wm.layout().session_dir(S)).unwrap();
        write_app_data_state(node.wm.layout(), S, &old).unwrap();
        let call = call_of(&page, "bills", Some("data"));
        let (status, code, _) = refused(inside(&node, &call).await);
        assert_eq!((status, code.as_str()), (429, "app_busy"));
    }

    #[tokio::test]
    async fn a_press_is_allowed_one_save_under_its_own_name() {
        let node = Node::new();
        let page = node.publish("a", Some("data"));
        node.start(S, None);
        let call = call_of(&page, "a", Some("data"));
        let nowhere = Target {
            session_id: S.to_string(),
            vm_id: "no-such-machine".to_string(),
            cold_start: false,
        };
        forward(&node.store, &call, &nowhere).await;
        let permit = node.store.app_data.permit(S).expect("allowed");
        assert_eq!(permit.page_id, page);
        assert_eq!(permit.why.cause, vam_storage::Cause::Press);
        assert_eq!(permit.why.who, call.caller);
        assert_eq!(permit.why.press, Some(call.call_id.clone()));
    }

    #[tokio::test]
    async fn durable_speaks_for_the_pressed_app_only() {
        let node = Node::new();
        let [a, b] = ["a", "b"].map(|name| node.publish(name, Some("data")));
        let plain = node.publish("plain", None);
        let one: &[u8] = b"1";
        node.set_head(&files(&[("apps/a/data/x", one), ("apps/b/data/x", one)]));
        node.start(S, None);
        std::fs::remove_dir_all(node.tree(S).join("apps/b/data")).unwrap();
        let durable = |page: String, name: &'static str, folder: Option<&'static str>| {
            let node = &node;
            async move {
                node.press(S, None, &page, "call").await;
                let call = call_of(&page, name, folder);
                after_successful_call(&node.store, &call, &target(), &ok())
                    .await
                    .unwrap()
            }
        };
        assert!(
            durable(a.clone(), "a", Some("data")).await,
            "nothing changed"
        );
        node.write(S, "apps/a/data/x", b"2");
        assert!(
            durable(a, "a", Some("data")).await,
            "b's failure is not a's"
        );
        assert!(!durable(b, "b", Some("data")).await);
        assert!(
            !durable(plain, "plain", None).await,
            "it has no data folder"
        );
    }

    /// DS-R226: vamd refused the machine's request for a save, or it never came.
    #[tokio::test]
    async fn a_press_nobody_saved_is_shown_as_not_saved() {
        use crate::data_sets::State;
        const RUN: &str = "urn:vam:run:local.vam.dev/acme/paused";
        for run in [Some(RUN), None] {
            let (node, page) = Node::with_bills(&[("a", b"one")]);
            node.start(S, run);
            let call = call_of(&page, "bills", Some("data"));
            let state = || {
                let set = node.store.data_set_of_page(&page).unwrap().unwrap();
                (set.state, set.state_reason)
            };
            // The save was done: nothing to note.
            node.press(S, run, &page, "saved").await;
            note_a_press_nobody_saved(&node.store, &call, &target());
            assert_eq!(state().0, State::Safe);
            // No save began.
            node.write(S, "apps/bills/data/a", b"two");
            node.mark_press(S, &page, "lost");
            note_a_press_nobody_saved(&node.store, &call, &target());
            let durable = after_successful_call(&node.store, &call, &target(), &ok()).await;
            assert!(!durable.unwrap());
            assert_eq!(state(), (State::NotSaved, Some("read_failed".into())));
            if run.is_some() {
                let kind = crate::events::TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED;
                assert_eq!(node.events(RUN, kind).len(), 1);
            }
            // The next save that works has both presses, and says so.
            node.press(S, run, &page, "next").await;
            assert_eq!(state().0, State::Safe);
            assert_eq!(node.newest(&page), [("a".to_string(), b"two".to_vec())]);
            // A save that broke off before it came to the app.
            node.mark_press(S, &page, "cut");
            let ticket = node.store.app_data.begin(S).unwrap();
            let failed = NotDurable::Failed(Reason::StorageFailed);
            let outcome = CheckpointOutcome::NotDurable(failed);
            node.store.app_data.finish(S, ticket, outcome);
            note_a_press_nobody_saved(&node.store, &call, &target());
            assert_eq!(state(), (State::NotSaved, Some("storage_failed".into())));
            node.press(S, run, &page, "again").await;
            // The session's end has begun: what it saves counts, not this note.
            node.mark_press(S, &page, "late");
            node.store.app_data.seal(S, Duration::ZERO);
            note_a_press_nobody_saved(&node.store, &call, &target());
            assert_eq!(state().0, State::Safe);
            node.store.app_data.forget(S);
            note_a_press_nobody_saved(&node.store, &call, &target());
            assert_eq!(state().0, State::Safe);
        }
    }

    /// DS-R318.
    #[tokio::test]
    async fn a_cleared_answer_is_never_run_again() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let (manager, _stopped) = SessionManager::new(
            node.store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        let job = CallJob {
            store: node.store.clone(),
            manager,
            page: node.store.get_page_any_owner(&page).unwrap().unwrap(),
            caller: "alice".into(),
            key: Some("key-1".into()),
            action: "add".into(),
            input: json!({}),
            at: None,
            version: None,
        };
        let Begun::New { call_id } = begin(&job, job.key.as_deref()).unwrap() else {
            panic!("the first press");
        };
        let good = Finish {
            status: status::OK,
            error_code: None,
            exit_code: Some(0),
            stderr_tail: None,
            session_id: Some(S),
            cold_start: false,
            release_key: false,
        };
        let answer = Reply::ok(json!({ "status": "ok", "state": { "count": 1 } }));
        end(&node.store, &call_id, &good, &answer);
        let again = || async {
            let Begun::Existing(row) = begin(&job, job.key.as_deref()).unwrap() else {
                panic!("the key is still taken");
            };
            replay(&job, *row)
                .await
                .expect("an answer, not a new start")
        };
        assert_eq!(again().await.body["state"]["count"], json!(1));

        {
            let conn = node.store.connection.lock().unwrap();
            crate::page_calls::forget_answers_in(&conn, &page).unwrap();
        }
        for _ in 0..2 {
            let reply = again().await;
            assert_eq!(reply.http_status, 409);
            assert_eq!(reply.error_code(), Some("idempotency_conflict"));
            assert!(reply.body.get("state").is_none());
        }
        // The data is deleted, and the hash of what was sent with it: the old key stays taken.
        {
            let conn = node.store.connection.lock().unwrap();
            crate::page_calls::forget_calls_in(&conn, &page).unwrap();
        }
        let rows = node.store.app_calls_for_page(&page).unwrap();
        assert_eq!((rows.len(), &rows[0].input_sha256), (1, &None));
        let reply = again().await;
        assert_eq!(reply.http_status, 409);
        assert_eq!(reply.error_code(), Some("idempotency_conflict"));
        assert!(reply.body["message"].as_str().unwrap().contains("expired"));
    }

    /// A press of "bob", who has "use" on the app of "u".
    fn colleagues_press(node: &Node, page: &str, action: &str) -> CallJob {
        let role = crate::users::UserRole::Publisher;
        let _ = node.store.create_user_with_role("bob", "bob", role);
        let (manager, _stopped) = SessionManager::new(
            node.store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        node.to_own_place(page);
        // Whether the button is for approvers is read from the app's files (TA-R171).
        test_layout::set(Some(node.wm.layout().clone()));
        give_bob(node, page, Some(Level::Use));
        CallJob {
            store: node.store.clone(),
            manager,
            page: node.store.get_page_any_owner(page).unwrap().unwrap(),
            caller: "bob".into(),
            key: Some("key-1".into()),
            action: action.into(),
            input: json!({}),
            at: None,
            version: None,
        }
    }

    fn give_bob(node: &Node, page: &str, level: Option<Level>) {
        let to = page_share::Audience {
            audience: if level.is_some() { "users" } else { "owner" }.into(),
            org_level: None,
            people: level
                .map(|l| ("bob".to_string(), Some(l)).into())
                .into_iter()
                .collect(),
        };
        let owner = node.store.get_page_any_owner(page).unwrap().unwrap();
        let owner = owner.owner_user_id;
        assert!(node.store.save_page_audience(&owner, page, &to).unwrap());
    }

    fn new_row(job: &CallJob) -> String {
        match begin(job, job.key.as_deref()).unwrap() {
            Begun::New { call_id } => call_id,
            Begun::Existing(row) => panic!("the key is taken: {:?}", row.error_code),
        }
    }

    /// TA-R45: access that ends between the door and the gate leaves the key free.
    #[tokio::test]
    async fn access_that_ends_before_the_gate_frees_the_key() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let job = colleagues_press(&node, &page, "add");
        for (level, want) in [
            (None, (404, "page_not_found")),
            (Some(Level::Look), (403, "level_too_low")),
        ] {
            give_bob(&node, &page, Some(Level::Use));
            assert!(at_the_door(&job).await.is_ok());
            let call_id = new_row(&job);
            give_bob(&node, &page, level);
            let reply = run_new(&job, &call_id).await;
            assert_eq!((reply.http_status, reply.error_code().unwrap()), want);
        }
        // Another refusal keeps the key: here the owner's, on a page that is no app.
        let mut job = job;
        job.caller = job.page.owner_user_id.clone();
        job.page.kind = "doc".into();
        let call_id = new_row(&job);
        let reply = run_new(&job, &call_id).await;
        assert_eq!(reply.error_code(), Some("not_an_app"));
        let kept = begin(&job, job.key.as_deref()).unwrap();
        assert!(matches!(kept, Begun::Existing(_)));
    }

    /// TA-R45: a retry that waits past its time asks again who it answers.
    #[tokio::test(start_paused = true)]
    async fn a_retry_that_waited_too_long_is_not_told_after_access_ended() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let job = colleagues_press(&node, &page, "add");
        new_row(&job);
        for (level, want) in [
            (Some(Level::Use), (503, "machine_unavailable")),
            (Some(Level::Look), (403, "level_too_low")),
            (None, (404, "page_not_found")),
        ] {
            give_bob(&node, &page, Some(Level::Use));
            let Begun::Existing(row) = begin(&job, job.key.as_deref()).unwrap() else {
                panic!("the first press still runs");
            };
            let (reply, ()) = tokio::join!(replay(&job, *row), async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                give_bob(&node, &page, level);
            });
            let reply = reply.expect("an answer");
            assert_eq!((reply.http_status, reply.error_code().unwrap()), want);
        }
    }

    /// The same as `a_press_that_was_saved_and_got_no_answer_is_never_run_again` of an app made of
    /// files, for an app with a handler of its own.
    #[tokio::test]
    async fn a_handler_whose_saved_press_got_no_answer_is_never_run_again() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (node, page) = Node::with_bills(&[("rows", b"")]);
        test_layout::set(Some(node.wm.layout().clone()));
        node.start(S, None);
        let (manager, _stopped) = SessionManager::new(
            node.store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        let job = CallJob {
            store: node.store.clone(),
            manager,
            page: node.store.get_page_any_owner(&page).unwrap().unwrap(),
            caller: node
                .store
                .get_page_any_owner(&page)
                .unwrap()
                .unwrap()
                .owner_user_id,
            key: Some("key-1".into()),
            action: "add".into(),
            input: json!({}),
            at: None,
            version: None,
        };
        let mut target = target();
        target.vm_id = format!("saved-no-answer-{}", std::process::id());
        let socket = vam_core::jail::vsock_uds_path(&target.vm_id);
        let _ = std::fs::create_dir_all(socket.parent().unwrap());
        let _ = std::fs::remove_file(&socket);
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let ran = std::sync::atomic::AtomicUsize::new(0);
        // Each request adds a row and has it saved. Then the connection ends.
        let machine = async {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                stream.read_exact(&mut [0u8; 11]).await.unwrap();
                stream.write_all(b"OK 52\n").await.unwrap();
                vam_vsock::frame::Frame::read_from(&mut stream)
                    .await
                    .unwrap();
                let rows = ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                node.write(S, "apps/bills/data/rows", "row\n".repeat(rows).as_bytes());
                assert!(node.save_after_press(S, None).await.accepted);
            }
        };
        let press = async || match begin(&job, job.key.as_deref()).unwrap() {
            Begun::New { call_id } => {
                let mut call = call_of(&page, "bills", Some("data"));
                call.call_id = call_id;
                forward(&node.store, &call, &target).await
            }
            Begun::Existing(row) => replay(&job, *row).await.expect("the first answer"),
        };
        let presses = async {
            // The second comes while the first runs, the third after it.
            let (first, second) = tokio::join!(press(), press());
            (first, second, press().await)
        };
        let (first, second, third) = tokio::select! {
            () = machine => unreachable!(),
            answers = presses => answers,
        };
        let _ = std::fs::remove_file(&socket);
        assert_eq!(first.http_status, 503);
        assert_eq!(first.error_code(), Some("machine_unavailable"));
        assert_eq!((&second.body, &third.body), (&first.body, &first.body));
        assert_eq!(ran.into_inner(), 1);
        assert_eq!(
            node.newest(&page),
            [("rows".to_string(), b"row\n".to_vec())]
        );
    }

    /// The app was deleted while the press waited for its turn.
    #[tokio::test]
    async fn a_press_that_waited_for_a_delete_is_not_found() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let (manager, _stopped) = SessionManager::new(
            node.store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        let job = CallJob {
            store: node.store.clone(),
            manager,
            page: node.store.get_page_any_owner(&page).unwrap().unwrap(),
            caller: "u".into(),
            key: Some("key-1".into()),
            action: "add".into(),
            input: json!({}),
            at: None,
            version: None,
        };
        let Begun::New { call_id } = begin(&job, job.key.as_deref()).unwrap() else {
            panic!("the first press");
        };
        let mut call = call_of(&page, "bills", Some("data"));
        call.call_id = call_id;
        let asker = crate::data_sets::removals::Asker {
            user_id: "u".into(),
            as_admin: false,
        };
        let turn = queues().call_turn(&call.space_id).await.unwrap();
        let (reply, ()) = tokio::join!(admit(&job, call), async {
            tokio::task::yield_now().await;
            crate::page_data::Changer::new(&node.store, node.wm.layout())
                .delete(&page, crate::data_sets::removals::RemovalKind::App, &asker)
                .unwrap();
            drop(turn);
        });
        assert_eq!(reply.http_status, 404);
        assert_eq!(reply.error_code(), Some("page_not_found"));
        assert!(node
            .store
            .live_session_on_workspace(SPACE)
            .unwrap()
            .is_none());
    }

    /// A press on the app that came back with these facts of its agent, which isn't installed.
    fn restored_press(node: &Node, page: &str, facts: Value) -> CallJob {
        let mut page = node.store.get_page_any_owner(page).unwrap().unwrap();
        let store = &node.store;
        let role = crate::users::UserRole::Publisher;
        let _ = store.create_user_with_role("alice", "alice", role);
        let urn = "urn:vam:agent:local.vam.dev/acme/helper";
        let app = store.create_shared_app_once("alice", "k", "n", urn, "1.0.0");
        let (space, _) = store
            .get_or_create_app_space("alice", &app.unwrap().app_id, "c", "l", true)
            .unwrap();
        page.space_id = space.space_id;
        page.agent_urn = urn.into();
        let mut agent = json!({
            "urn": urn,
            "displayName": "Helper", "version": "1.4.0", "ownerUserId": "ben",
            "imageRef": null, "vmSize": {}, "visibility": "org", "accessMode": "approval",
            "userIds": ["alice"], "needs": { "passwords": [], "connections": [] },
        });
        let own = facts.as_object().unwrap().clone();
        agent.as_object_mut().unwrap().extend(own);
        node.store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO restored_agents (page_id, agent_urn, facts_json)
                 VALUES (?1, ?2, ?3)",
                [
                    &page.page_id,
                    agent["urn"].as_str().unwrap(),
                    &agent.to_string(),
                ],
            )
            .unwrap();
        let (manager, _stopped) = SessionManager::new(
            node.store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        CallJob {
            store: node.store.clone(),
            manager,
            page,
            caller: "alice".into(),
            key: None,
            action: "add".into(),
            input: json!({}),
            at: None,
            version: None,
        }
    }

    /// DS-R718.
    #[tokio::test]
    async fn a_person_not_named_in_the_entry_cant_press() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let refused = async |facts| {
            let reply = gate(&restored_press(&node, &page, facts), "pc_1").await;
            let reply = reply.err();
            reply.is_some_and(|r| r.body.to_string().contains("agent_not_runnable"))
        };
        assert!(refused(json!({ "userIds": ["ben"] })).await);
        assert!(refused(json!({ "userIds": [] })).await);
        assert!(refused(json!({ "urn": "urn:vam:agent:local.vam.dev/acme/other" })).await);
        assert!(!refused(json!({ "userIds": ["ben", "alice"] })).await);
    }

    /// DS-R720: the app opens, and only what needs its machine is refused.
    #[tokio::test]
    async fn an_app_without_its_image_opens_and_refuses_presses() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let job = restored_press(&node, &page, json!({ "imageRef": "vam/python:3" }));
        let agent = job
            .store
            .restored_agent(&page, &job.page.agent_urn, "alice");
        let agent = agent.unwrap().unwrap();
        let need = SessionNeed {
            store: &job.store,
            manager: &job.manager,
            space_id: &job.page.space_id,
            owner: "alice",
            agent: &agent,
            label: "app-call-pc_1".into(),
            cap: SESSION_CAP,
        };
        crate::node_base::hold_for_test("vam/base:2");
        let reply = start_session(&need).await.err().unwrap();
        assert_eq!(reply.http_status, 503);
        assert!(reply.body.to_string().contains("vam/python:3"));
        let opened = job.store.get_page_any_owner(&page).unwrap().unwrap();
        assert_eq!(opened.current_version, job.page.current_version);

        // With the image here, the machine is started.
        crate::node_base::hold_for_test("vam/python:3");
        let started = start_session(&need).await.err();
        let missing = started.is_some_and(|r| r.body.to_string().contains("image"));
        assert!(!missing);
    }

    /// Its apps stay for looking after 30 days, and no press runs there (DS-R439). The same for a
    /// workspace that is being removed (DS-R444).
    #[tokio::test]
    async fn a_press_after_the_agent_was_switched_off_is_refused() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let (manager, _stopped) = SessionManager::new(
            node.store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        let role = crate::users::UserRole::Publisher;
        let store = &node.store;
        store.create_user_with_role("alice", "alice", role).unwrap();
        let agent = "urn:vam:agent:local.vam.dev/acme/none";
        let app = store
            .create_shared_app_once("alice", "k", "n", agent, "1.0.0")
            .unwrap()
            .app_id;
        let (space, _) = store
            .get_or_create_app_space("alice", &app, "c", "l", true)
            .unwrap();
        let mut row = store.get_page_any_owner(&page).unwrap().unwrap();
        row.space_id = space.space_id.clone();
        let job = CallJob {
            store: node.store.clone(),
            manager,
            page: row,
            caller: "alice".into(),
            key: None,
            action: "add".into(),
            input: json!({}),
            at: None,
            version: None,
        };
        let answer = async || {
            let reply = gate(&job, "pc_1").await.err().unwrap();
            let words = ["errorCode", "reason", "message"].map(|k| reply.body[k].to_string());
            (reply.http_status, words.join(" "))
        };
        let off = |days: i64| {
            let conn = store.connection.lock().unwrap();
            let at = crate::spaces::now() - days * 24 * 3600;
            conn.execute("UPDATE apps SET deactivated_at = ?1", [at])
                .unwrap();
        };
        // Until then the press goes on to the agent itself, which this node doesn't have.
        let as_before = answer().await;
        off(29);
        assert_eq!(answer().await, as_before);
        off(30);
        let off_for_good = answer().await;
        assert_eq!(off_for_good.0, 403);
        assert!(
            off_for_good.1.contains("agent_not_runnable"),
            "{off_for_good:?}"
        );
        assert!(!store.space_is_retired(&space.space_id, 0).unwrap());

        off(0);
        let mark = |id: &str| {
            let conn = store.connection.lock().unwrap();
            conn.execute(
                "INSERT INTO data_removals (space_id, owner_user_id, kind, state, who, created_at)
                 VALUES (?1, 'alice', 'workspace', 'started', 'alice', 1)",
                [id],
            )
            .unwrap();
        };
        mark(&space.space_id);
        let closed = answer().await;
        assert_eq!(closed.0, 503);
        assert!(closed.1.contains("app_data_unavailable"), "{closed:?}");
        assert!(closed.1.contains("deleting"), "{closed:?}");
        // The same for a press that had waited for its turn, also of an app without data.
        mark(SPACE);
        let call = call_of(&page, "bills", None);
        assert_eq!(refused(before(&node, &call).await), unavailable("deleting"));
    }

    // ---- a machine for an open (FA-R161, FA-R162) ----------------------------------------

    use crate::manager::ManagerCommand;

    /// A node with a manager whose machines are up as soon as they are asked for.
    struct Opening {
        node: Node,
        manager: SessionManager,
        agent: vam_spec::v1::AgentSpec,
    }

    impl Opening {
        fn new() -> Self {
            let (node, _) = Node::with_bills(&[("a", b"one")]);
            test_layout::set(Some(node.wm.layout().clone()));
            let role = crate::users::UserRole::Member;
            let _ = node.store.create_user_with_role("u", "u", role);
            let (manager, mut commands) = SessionManager::new(
                node.store.clone(),
                Arc::new(vam_core::CidAllocator::default()),
                Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
            );
            let store = node.store.clone();
            tokio::spawn(async move {
                while let Some(command) = commands.recv().await {
                    let ManagerCommand::CreateSession {
                        session_id, reply, ..
                    } = command
                    else {
                        panic!("an open only ever starts a machine");
                    };
                    for state in [ObservedState::Booting, ObservedState::Running] {
                        store.update_observed_state(&session_id, state).unwrap();
                    }
                    let _ = reply.send(Ok(()));
                }
            });
            Self {
                node,
                manager,
                agent: Default::default(),
            }
        }

        /// Each need names a session of its own, as a call's id does.
        fn need(&self, cap: usize) -> SessionNeed<'_> {
            SessionNeed {
                store: &self.node.store,
                manager: &self.manager,
                space_id: SPACE,
                owner: "u",
                agent: &self.agent,
                label: crate::spaces::mint_id("app-open-"),
                cap,
            }
        }

        async fn open(&self) -> Result<Target, NotNow> {
            let started = tokio::time::Instant::now();
            let got = machine_for_open(&self.need(OPEN_CAP)).await;
            // It never waits (the clock stands still unless something sleeps).
            assert_eq!(started.elapsed(), Duration::ZERO);
            got
        }

        /// The open is told no, with this status and code.
        async fn refused(&self) -> (u16, String) {
            match self.open().await {
                Err(NotNow::No(reply)) => (
                    reply.http_status,
                    reply.error_code().unwrap_or_default().to_string(),
                ),
                other => panic!("not refused: {:?}", other.map(|t| t.session_id)),
            }
        }

        async fn later(&self) -> bool {
            matches!(self.open().await, Err(NotNow::Later))
        }

        fn sql(&self, sql: &str) {
            let conn = self.node.store.connection.lock().unwrap();
            conn.execute(sql, []).unwrap();
        }

        /// Takes places of the node, in other workspaces, until `n` are taken.
        fn take_places(&self, from: usize, n: usize) {
            for i in from..n {
                let id = format!("other-{i}");
                self.node
                    .store
                    .create_app_session(&id, &id, &id, &id, "u", usize::MAX >> 1)
                    .unwrap();
            }
        }
    }

    fn full() -> (u16, String) {
        (503, "node_full".to_string())
    }

    fn busy() -> (u16, String) {
        (429, "app_busy".to_string())
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_starts_a_machine_below_56_places_and_a_press_below_64() {
        let opening = Opening::new();
        opening.take_places(0, 55);
        let started = opening.open().await.expect("the 56th place");
        assert!(started.cold_start);
        opening.sql(&format!(
            "UPDATE sessions SET observed_state = 'TERMINATED' WHERE session_id = '{}'",
            started.session_id
        ));
        opening.take_places(55, 56);
        assert_eq!(opening.refused().await, full());
        let press = ensure_session_for(&opening.need(SESSION_CAP)).await;
        let press = press.expect("a press may use all 64");
        opening.sql(&format!(
            "UPDATE sessions SET observed_state = 'TERMINATED' WHERE session_id = '{}'",
            press.session_id
        ));
        opening.take_places(56, 64);
        assert_eq!(opening.refused().await, full());
        let press = ensure_session_for(&opening.need(SESSION_CAP)).await;
        assert_eq!(press.err().unwrap().error_code(), Some("node_full"));
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_whose_machine_is_awake_opens_on_a_full_node() {
        let opening = Opening::new();
        let started = opening.open().await.unwrap();
        opening.take_places(1, 64);
        let again = opening.open().await.expect("no new place is needed");
        assert_eq!(again.session_id, started.session_id);
        assert_eq!(again.vm_id, started.vm_id);
        assert!(!again.cold_start);
        // Its machine is not ready: as for a press.
        opening.sql(&format!(
            "UPDATE sessions SET observed_state = 'CREATING' WHERE session_id = '{}'",
            started.session_id
        ));
        let not_ready = (503, "machine_unavailable".to_string());
        assert_eq!(opening.refused().await, not_ready);
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_looks_in_a_runs_machine_or_comes_back_or_is_busy() {
        let opening = Opening::new();
        opening.node.add_session("run", Some("run-1"));
        let target = opening.open().await.unwrap();
        assert_eq!(
            (target.session_id.as_str(), target.cold_start),
            ("run", false)
        );
        for state in ["CREATING", "BOOTING", "TERMINATING"] {
            opening.sql(&format!("UPDATE sessions SET observed_state = '{state}'"));
            assert!(opening.later().await, "{state}");
        }
        opening.sql("UPDATE sessions SET observed_state = 'PAUSED'");
        assert_eq!(opening.refused().await, busy());
        // The run is over, and its machine goes away.
        opening.sql("UPDATE sessions SET observed_state = 'RUNNING'");
        opening.sql("UPDATE runs SET state = 'SUCCEEDED'");
        assert!(opening.later().await);
    }

    /// A microVM can be killed a moment before vamd notices. A press then does not go to it: it
    /// waits until the run is taken down and picked up again, and goes into the new machine.
    #[tokio::test]
    async fn a_press_on_a_run_whose_machine_just_died_waits_for_the_resumed_run() {
        let opening = Opening::new();
        let store = &opening.node.store;
        opening.node.add_session("dead", Some("run-1"));
        store.session_ends.track("dead");
        // Its VMM was killed and is not reaped yet.
        let mut vmm = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let started = crate::reconcile::get_process_start_time(vmm.id()).unwrap();
        opening.sql(&format!(
            "UPDATE sessions SET vmm_pid = {}, vmm_start_time = {started}",
            vmm.id()
        ));
        vmm.kill().unwrap();
        while crate::reconcile::process_runs(vmm.id(), started) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let moment = Duration::from_millis(300);
        // What `resume::interrupt` and the resume pass do, with a gap after each step.
        let resume = async {
            tokio::time::sleep(moment).await;
            assert!(store.session_ends.begin_interrupt("dead"));
            opening.sql("UPDATE sessions SET observed_state = 'TERMINATED'");
            store.session_ends.finish_settle("dead");
            tokio::time::sleep(moment).await;
            store
                .mark_resume_pending("run-1", "guest_crashed", SPACE, "dead")
                .unwrap();
            store.session_ends.forget("dead");
            tokio::time::sleep(moment).await;
            opening.node.add_session("resumed", None);
            opening.sql("UPDATE sessions SET origin = 'run' WHERE session_id = 'resumed'");
            store.set_run_session_id("run-1", "resumed").unwrap();
        };
        let need = opening.need(SESSION_CAP);
        let (target, ()) = tokio::join!(ensure_session_for(&need), resume);
        let target = target.unwrap();
        assert_eq!(
            (target.session_id.as_str(), target.cold_start),
            ("resumed", false)
        );
        vmm.wait().unwrap();
    }

    /// DS-R260: a start waits for the daily move, so an open does not start one then.
    #[tokio::test(start_paused = true)]
    async fn an_open_comes_back_while_the_daily_move_has_the_space() {
        let opening = Opening::new();
        let moves = opening.node.store.space_moves.clone();
        let moving = moves.begin_move(SPACE).expect("a free Space");
        assert!(opening.later().await);
        let store = &opening.node.store;
        assert!(store.live_session_on_workspace(SPACE).unwrap().is_none());
        drop(moving);
        assert!(opening.open().await.unwrap().cold_start);
        // The start let go of the Space again.
        opening.sql("UPDATE sessions SET observed_state = 'TERMINATED'");
        assert!(moves.begin_move(SPACE).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_comes_back_while_files_settle_and_leaves_a_parked_run_parked() {
        let opening = Opening::new();
        let store = &opening.node.store;
        opening.node.wm.acquire_lock(SPACE, "sess-dead").unwrap();
        store.session_ends.track("sess-dead");
        store.session_ends.begin_finalize("sess-dead");
        opening.sql("INSERT INTO runs (run_id, state, revision) VALUES ('parked', 'PAUSED', 1)");
        store.reserve_workspace(SPACE, "parked", i64::MAX).unwrap();
        assert!(opening.later().await, "the files are not written back");
        opening.node.wm.release_lock(SPACE, "sess-dead").unwrap();
        store.session_ends.finish_settle("sess-dead");
        // The run waits without a machine: at once, and nothing of it is touched.
        assert_eq!(opening.refused().await, busy());
        assert_eq!(store.get_run_state("parked").unwrap(), "PAUSED");
        let held = store.active_workspace_reservation(SPACE, 0).unwrap();
        assert_eq!(held.unwrap().run_id, "parked");
        assert!(store.live_session_on_workspace(SPACE).unwrap().is_none());
    }
}
