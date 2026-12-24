//! One call of a page app, from the gate to the answer (AP-R8 to AP-R14, AP-R18 to AP-R20,
//! AP-R22, AP-R23, AP-R27, AP-R31 to AP-R33, AP-R49, AP-R50; design `pages-apps.md` 4.1, 4.2, 4.5).
//!
//! The route (`api/page_calls.rs`) checks the scope, reads the body and the page, then hands the
//! call to [`handle`]. The steps, in order:
//!
//! 1. [`handle`]: write the call row, or find the caller's row for this key and replay it.
//! 2. [`gate`]: kind, owner, agent, pinned manifest, action, input. A refusal ends the row.
//! 3. [`admit`]: the Space's turn (`app_queue`: one call at a time, 4 waiting, `app_busy` for
//!    the next), then [`ensure_session`] (a live run's session, or a live app session, or a new
//!    app session from the golden snapshot), then [`forward`] over vsock `RunAppHandler`.
//! 4. [`after_successful_call`]: the one place that runs after a handler said `ok: true` and
//!    before the answer is written, still inside the Space's turn.
//!
//! The gate also holds the input cap (64 KiB, 413) and the rate limit (30 a minute per user per
//! page, burst 10, 429), both before the input check (AP-R15, AP-R16). Lane 5c extends
//! [`after_successful_call`]: `forward` allows the guest's data checkpoint
//! (`AppDataGate::mark_handler_ran`) before it dials, and the hook turns vamd's record of that
//! checkpoint into the reply's `durable`.
//!
//! A call that finds a run live in the Space goes into that run's session and is listed on the
//! run's receipt ([`receipt_lines`], AP-R24). A run start and the idle sweep end an app session
//! through the same turn (`app_idle`), so neither races a call.
//!
//! The row never holds the input, only its hash and size. The call runs in its own task, so a
//! caller that hangs up does not leave a `running` row behind.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use vam_spec::app_press::{handler_stdin, PressedBy};
use vam_spec::v1::{RunAppHandlerRequest, RunAppHandlerResponse};


use crate::api::rate_limit::PerUserLimiter;
use crate::app_manifest::{self, AppManifest};
use crate::app_queue::{queues, Busy, Turn};
use crate::driver::{self, AppHandlerCallError};
use crate::error::OrchestratorError;
use crate::manager::SessionManager;
use crate::page_calls::{
    check_input, clip_chars, input_hash, status, tail_text, Begun, CallRow, Finish, NewCall, Reply,
    MAX_APP_MESSAGE_CHARS, MAX_MESSAGE_CHARS, STDERR_TAIL_BYTES,
};
use crate::pages::PageRow;
use crate::session::{AppSessionError, LiveSession, ObservedState};
use crate::workflow::SqliteWorkflowStore;

/// The node's cap of live sessions an app session counts in (AP-R22).
pub use crate::golden_queue::SESSION_CAP;
/// `Retry-After` of a capacity refusal, in seconds (AP-R23).
pub const RETRY_AFTER_SECS: u64 = 10;
/// How long a replay waits for the first call to end, past the longest handler time.
const REPLAY_WAIT_EXTRA: Duration = Duration::from_secs(120);
/// How long the host waits for the guest past the handler's own limit.
const GUEST_GRACE: Duration = Duration::from_secs(10);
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
    pub owner: String,
    pub agent: vam_spec::v1::AgentSpec,
    /// The manifest pinned by the page version the call runs against.
    pub manifest: AppManifest,
    pub action: String,
    /// The converted input the handler gets.
    pub input: Map<String, Value>,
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
        match begin(&job) {
            Err(reply) => return reply,
            Ok(Begun::Existing(row)) => match replay(&job, *row).await {
                Some(reply) => return reply,
                None => continue,
            },
            Ok(Begun::New { call_id }) => {
                let task = {
                    let job = job.clone();
                    let call_id = call_id.clone();
                    tokio::spawn(async move { run_new(&job, &call_id).await })
                };
                return match task.await {
                    // The task took and dropped the Space's turn: the page is drawn after it
                    // (PL-R3), and only here, never on the replay path (PL-R4).
                    Ok(reply) => crate::app_call_page::attach_page(&job, reply).await,
                    Err(_) => {
                        let reply = Reply::error(
                            500,
                            "Internal",
                            "internal_error",
                            "the call stopped unexpectedly",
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

pub(crate) fn storage_unavailable() -> Reply {
    Reply::error(
        503,
        "Unavailable",
        "storage_unavailable",
        "workflow storage is unavailable",
    )
    .retry_after(RETRY_AFTER_SECS)
}

fn begin(job: &CallJob) -> Result<Begun, Reply> {
    let (hash, bytes) = input_hash(&job.action, &job.input);
    job.store
        .begin_app_call(&NewCall {
            page_id: &job.page.page_id,
            version: job.page.current_version,
            space_id: &job.page.space_id,
            user_id: crate::owner::resolved_owner(&job.caller),
            action: &job.action,
            key: job.key.as_deref(),
            input_sha256: &hash,
            input_bytes: bytes,
            agent_run: None,
        })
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
            release_key: false,
        },
        &reply,
    );
    reply
}

/// The answer to a retry: the first call's, or 409 when the input differs (AP-R18, AP-R19).
/// `None` when the first call freed its key while this one waited: the caller starts over.
async fn replay(job: &CallJob, row: CallRow) -> Option<Reply> {
    let (hash, _) = input_hash(&job.action, &job.input);
    if row.input_sha256.as_deref() != Some(hash.as_str()) {
        return Some(Reply::error(
            409,
            "AlreadyExists",
            "idempotency_conflict",
            "this Idempotency-Key was used with another action or input",
        ));
    }
    let deadline =
        Instant::now() + Duration::from_secs(app_manifest::call_max_secs()) + REPLAY_WAIT_EXTRA;
    let mut row = row;
    while row.status == status::RUNNING {
        if Instant::now() >= deadline {
            return Some(
                Reply::error(
                    503,
                    "Unavailable",
                    "machine_unavailable",
                    "the first call with this key is still running",
                )
                .retry_after(RETRY_AFTER_SECS),
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        row = match job.store.app_call(&row.call_id) {
            Ok(Some(r)) => r,
            _ => return Some(storage_unavailable()),
        };
    }
    row.idempotency_key.as_ref()?;
    Some(row.reply().unwrap_or_else(|| {
        Reply::error(
            409,
            "AlreadyExists",
            "idempotency_conflict",
            "the stored reply for this Idempotency-Key has expired",
        )
    }))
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
        Err(reply) => return refuse(store, call_id, reply),
    };
    admit(job, &ctx).await
}

// ---- the gate -------------------------------------------------------------------------------

/// Kind, owner, agent, the pinned manifest, the action and the input. The first rule broken
/// is the answer (AP-R11 to AP-R14).
async fn gate(job: &CallJob, call_id: &str) -> Result<CallContext, Reply> {
    let page = &job.page;
    let owner = page.owner_user_id.clone();
    if crate::owner::resolved_owner(&job.caller) != owner {
        return Err(Reply::error(
            403,
            "PermissionDenied",
            "owner_only",
            "only the owner of the Space can call its app",
        ));
    }
    if page.kind != "app" {
        return Err(Reply::error(
            404,
            "NotFound",
            "not_an_app",
            "this page is not an app",
        ));
    }
    let space = match job.store.get_space(&owner, &page.space_id) {
        Ok(space) => space,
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
    let agent = runnable_agent_of(&job.store, page, &space)?;

    let manifest = pinned_manifest(&job.store, page).await?;
    if !manifest.actions.iter().any(|a| a == &job.action) {
        return Err(Reply::error(
            404,
            "NotFound",
            "action_not_found",
            format!("the app has no action `{}`", job.action),
        ));
    }
    // Caps and rate before the input check (AP-R15, AP-R16): the cap costs the caller no token.
    let (_, input_bytes) = input_hash(&job.action, &job.input);
    check_input_cap(input_bytes)?;
    check_rate(
        rate_limiter(),
        &owner,
        &page.page_id,
        std::time::Instant::now(),
    )?;
    let defs = manifest
        .value
        .pointer(&format!(
            "/actions/{}/input",
            app_manifest::pointer_segment(&job.action)
        ))
        .cloned();
    let raw = job.input.as_object().cloned().unwrap_or_default();
    let input = check_input(defs.as_ref(), &raw).map_err(|e| {
        Reply::error(400, "InvalidArgument", "input_invalid", e.message)
            .with("field", Value::String(e.field))
    })?;
    let by = pressed_by_person(&job.store, &owner);
    Ok(CallContext {
        call_id: call_id.to_string(),
        page: page.clone(),
        space_id: page.space_id.clone(),
        owner,
        agent,
        manifest,
        action: job.action.clone(),
        input,
        by,
        started: Instant::now(),
    })
}

/// The agent of the page's Space, when the page's owner may still run it.
pub(crate) fn runnable_agent(
    store: &SqliteWorkflowStore,
    page: &PageRow,
) -> Result<vam_spec::v1::AgentSpec, Reply> {
    let space = store
        .get_space(&page.owner_user_id, &page.space_id)
        .map_err(|_| storage_unavailable())?;
    runnable_agent_of(store, page, &space)
}

fn runnable_agent_of(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    space: &crate::spaces::SpaceRow,
) -> Result<vam_spec::v1::AgentSpec, Reply> {
    let agent_urn = space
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
    let Some(agent_urn) = agent_urn else {
        return Err(not_runnable());
    };
    match store.get_agent_visible(&agent_urn, &page.owner_user_id, false) {
        Ok(agent) => Ok(agent),
        Err(
            OrchestratorError::NotFound(_)
            | OrchestratorError::PermissionDenied(_)
            | OrchestratorError::AgentAccessRequired { .. },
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
            &format!("{user_id}\u{0}{page_id}"),
            CALLS_PER_MINUTE,
            CALL_BURST,
            "app_call",
            now,
        )
        .map_err(|refusal| {
            Reply::error(
                429,
                "ResourceExhausted",
                "rate_limited",
                "too many calls on this page, try again soon",
            )
            .retry_after(refusal.retry_after_secs)
        })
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
    let page = page.clone();
    tokio::task::spawn_blocking(move || {
        read_pinned_manifest(
            &crate::manager::drive9_layout(),
            &page,
            &version.manifest_hash,
        )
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

// The Space's turn is `app_queue` (one call at a time, 4 waiting, 15 s at the front).

/// What a call needs from the machine it runs on.
pub struct Target {
    pub session_id: String,
    pub vm_id: String,
    pub cold_start: bool,
}

async fn admit(job: &CallJob, ctx: &CallContext) -> Reply {
    let _turn: Turn = match queues().call_turn(&ctx.space_id).await {
        Ok(turn) => turn,
        Err(busy) => {
            // Never ran: a refusal. The row keeps its key, so a retry replays this answer.
            return refuse(&job.store, &ctx.call_id, busy_reply(busy));
        }
    };
    let target = match ensure_session(job, ctx).await {
        Ok(t) => t,
        Err(reply) => {
            return finish_capacity(&job.store, ctx, None, false, reply);
        }
    };
    forward(&job.store, ctx, &target).await
}

/// The `app_busy` answer of a press that did not get the Space's turn (AP-R17).
pub(crate) fn busy_reply(busy: Busy) -> Reply {
    app_busy(match busy {
        Busy::Full => "this app already has calls waiting, try again soon",
        Busy::Timeout => "the app stayed busy for too long, try again soon",
    })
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
    })
    .await
}

/// [`ensure_session`] for any caller that holds the Space's turn: an app call, or the confirm
/// of an outside action (OA-R19). No handler is called here.
pub(crate) async fn ensure_session_for(need: &SessionNeed<'_>) -> Result<Target, Reply> {
    let store = need.store;
    let live = settled_live_session(store, need.space_id).await?;
    if let Some(live) = live {
        if live.origin == "app" {
            return if live.state == ObservedState::Running {
                Ok(Target {
                    session_id: live.session_id,
                    vm_id: live.vm_id,
                    cold_start: false,
                })
            } else {
                Err(machine_unavailable("the app machine is not ready"))
            };
        }
        // A run is live in the Space: the call goes into that run's session (AP-R24).
        return join_run_session(store, need.space_id, live).await;
    }
    // A run waiting for its resume, or a parked run's reservation, holds the Space too.
    match crate::api::inbox::holding_run_on(store, need.space_id) {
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
            ObservedState::Running => {
                return Ok(Target {
                    session_id: live.session_id,
                    vm_id: live.vm_id,
                    cold_start: false,
                })
            }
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
async fn settled_live_session(
    store: &SqliteWorkflowStore,
    space_id: &str,
) -> Result<Option<LiveSession>, Reply> {
    let deadline = Instant::now() + RUN_LET_GO;
    loop {
        let live = store
            .live_session_on_workspace(space_id)
            .map_err(|_| storage_unavailable())?;
        let ending = live
            .as_ref()
            .is_some_and(|l| l.origin != "app" && run_is_ending(store, &l.session_id));
        if !ending || Instant::now() >= deadline {
            return Ok(live);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn start_session(need: &SessionNeed<'_>) -> Result<Target, Reply> {
    let store = need.store;
    // The agent's image and a VM size inside the operator's caps, as a run of it would get.
    let image = crate::node_base::resolve_run_image(store, need.agent).map_err(|e| {
        machine_unavailable(format!("the agent's machine image is unavailable: {e}"))
    })?;
    let session_id = crate::spaces::mint_id("sess-app-");
    let vm_id = format!("vm-{session_id}");
    match store.create_app_session(
        &session_id,
        &need.label,
        &vm_id,
        need.space_id,
        need.owner,
        SESSION_CAP,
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
            Some(need.label.clone()),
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
fn guest_workspace_root(session_id: &str) -> PathBuf {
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
    let folder = app_folder(&ctx.page.path);
    let cwd = if folder.is_empty() {
        workspace_root.to_path_buf()
    } else {
        workspace_root.join(folder)
    };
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
    }
}

/// Runs the handler on `target` and ends the call's row. The caller holds the Space's turn.
pub(crate) async fn forward(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    target: &Target,
) -> Reply {
    let req = handler_request(ctx, &guest_workspace_root(&target.session_id));
    // The guest checkpoints the data folders after the handler, before it answers (DF-R7,
    // DF-R30). vamd allows that one checkpoint now, and forgets the previous call's outcome, so
    // the outcome read after the answer is this call's (DF-R10, DF-R13).
    store.app_data.mark_handler_ran(&target.session_id);
    // The row of a press by the agent names the machine from here on: what the agent is told when
    // the press fails, after a restart too, and the receipt go by that (UA-R35, UA-R39).
    if by_agent(ctx) {
        if let Err(e) = store.set_agent_press_session(&ctx.call_id, Some(&target.session_id)) {
            tracing::warn!("press {} not marked as sent: {e}", ctx.call_id);
            return finish_capacity(store, ctx, None, false, storage_unavailable());
        }
    }
    let vsock = vam_core::jail::vsock_uds_path(&target.vm_id);
    let wait = Duration::from_secs(ctx.manifest.timeout_secs) + GUEST_GRACE;
    // A dial that fails sent nothing, so it may be tried again while the guest settles.
    let mut answer = driver::run_app_handler_on_guest(&vsock, &req, wait).await;
    for _ in 0..10 {
        if !matches!(answer, Err(AppHandlerCallError::Dial(_))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        answer = driver::run_app_handler_on_guest(&vsock, &req, wait).await;
    }
    let unsent_press = by_agent(ctx) && matches!(answer, Err(AppHandlerCallError::Dial(_)));
    if unsent_press {
        let _ = store.set_agent_press_session(&ctx.call_id, None);
    }
    let verdict = match answer {
        Ok(resp) => interpret(ctx, target.cold_start, &resp),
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

/// What the call is when the guest did not answer it. A machine that died or a connection
/// that broke mid-call is `failed` with a stored 503 (AP-R34), and the key stays: a retry
/// replays this answer instead of running the call again.
fn error_verdict(err: AppHandlerCallError) -> Verdict {
    match err {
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
            json!({
                "callId": c.call_id,
                "pageId": c.page_id,
                "version": c.version,
                "action": c.action,
                "status": c.status,
                "by": by,
                "reportedBy": "guest",
                "note": note,
            })
        })
        .collect()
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
    use crate::app_data::NotDurable;
    if !matches!(
        reason,
        NotDurable::OverBytes
            | NotDurable::OverEntries
            | NotDurable::Timeout
            | NotDurable::ReadFailed
    ) {
        return;
    }
    if !matches!(store.find_run_id_for_session(&target.session_id), Ok(None)) {
        return;
    }
    let Ok(Some(version)) = store.get_page_version(&ctx.page.page_id, ctx.page.current_version)
    else {
        return;
    };
    let dirs = vam_storage::app_data_state::read_app_data_state(
        &crate::manager::drive9_layout(),
        &target.session_id,
    )
    .map(|state| state.dirs)
    .unwrap_or_default();
    crate::app_data::emit_checkpoint_failed(store, &version.run_id, reason, &dirs);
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
    if resp.timed_out {
        return verdict(
            status::TIMEOUT,
            Reply::error(
                504,
                "DeadlineExceeded",
                "handler_timeout",
                format!(
                    "the handler ran longer than {} seconds and was stopped",
                    ctx.manifest.timeout_secs
                ),
            ),
            None,
        );
    }
    if resp.stdout_truncated {
        return verdict(
            status::FAILED,
            Reply::error(
                413,
                "InvalidArgument",
                "output_too_large",
                "the handler wrote more output than a call may return",
            ),
            None,
        );
    }
    let with_tail = |reply: Reply| reply.with("stderrTail", Value::String(tail.clone()));
    if resp.exit_code != 0 {
        return verdict(
            status::FAILED,
            with_tail(Reply::error(
                422,
                "InvalidArgument",
                "handler_exit",
                format!("the handler exited with code {}", resp.exit_code),
            )),
            None,
        );
    }
    let bad_output = |why: &str| {
        with_tail(Reply::error(
            422,
            "InvalidArgument",
            "handler_bad_output",
            format!("the handler's output is not the contract JSON: {why}"),
        ))
    };
    let parsed: Option<Map<String, Value>> = serde_json::from_slice::<Value>(&resp.stdout)
        .ok()
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        });
    let Some(out) = parsed else {
        return verdict(
            status::FAILED,
            bad_output("stdout is not one JSON object"),
            None,
        );
    };
    match out.get("ok").and_then(Value::as_bool) {
        Some(false) => {
            let err = out.get("error").and_then(Value::as_object);
            let text = |k: &str| err.and_then(|e| e.get(k)).and_then(Value::as_str);
            let (Some(code), Some(message)) = (text("code"), text("message")) else {
                return verdict(
                    status::FAILED,
                    bad_output("`error` needs a `code` and a `message`"),
                    None,
                );
            };
            verdict(
                status::APP_ERROR,
                Reply::error(
                    422,
                    "InvalidArgument",
                    "app_error",
                    "the app refused the call",
                )
                .with("appCode", Value::String(clip_chars(code, 100)))
                .with(
                    "appMessage",
                    Value::String(clip_chars(message, MAX_APP_MESSAGE_CHARS)),
                ),
                None,
            )
        }
        Some(true) => {
            let mut result = match out.get("result") {
                None | Some(Value::Null) => Value::Object(Map::new()),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => {
                    return verdict(
                        status::FAILED,
                        bad_output("`result` is not an object"),
                        None,
                    )
                }
            };
            if let Some(Value::String(m)) = result.get("message") {
                let clipped = clip_chars(m, MAX_MESSAGE_CHARS);
                result["message"] = Value::String(clipped);
            }
            let state = match out.get("state") {
                None | Some(Value::Null) => None,
                Some(v @ Value::Object(_)) => Some(v.clone()),
                Some(_) => {
                    return verdict(status::FAILED, bad_output("`state` is not an object"), None)
                }
            };
            if !resp.snapshot_error.is_empty() {
                return verdict(status::FAILED, bad_output(&resp.snapshot_error), None);
            }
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
            verdict(status::OK, Reply::ok(body), Some(CallOk { result, state }))
        }
        None => verdict(
            status::FAILED,
            bad_output("`ok` is not true or false"),
            None,
        ),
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
            agent: vam_spec::v1::AgentSpec::default(),
            manifest,
            action: "add".into(),
            input: Map::new(),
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
        store.app_data.mark_handler_ran("sess-app-1");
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
        assert!(
            durable_after(
                &store,
                Some(CheckpointOutcome::Durable {
                    manifest_hash: "m".into()
                })
            )
            .await
        );
        for outcome in [
            NotDurable::OverEntries,
            NotDurable::OverBytes,
            NotDurable::Timeout,
            NotDurable::ReadFailed,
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
        assert!(
            durable_after(
                &store,
                Some(CheckpointOutcome::Durable {
                    manifest_hash: "m".into()
                })
            )
            .await
        );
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
            })
            .unwrap();
        c.page.page_id = published.page_id;
        c.page.current_version = published.version;
        store.app_data.mark_handler_ran("sess-app-1");
        let ticket = store.app_data.begin("sess-app-1").unwrap();
        store.app_data.finish(
            "sess-app-1",
            ticket,
            CheckpointOutcome::NotDurable(NotDurable::OverEntries),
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
}
