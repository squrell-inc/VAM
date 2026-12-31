//! `POST /v1/pages/{id}/versions/restore` (team-apps TA-R146 to TA-R149): who may go back, the
//! key, the rate and the call row. The version itself is made in `page_publish/restore.rs`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::app_call::{self, rate_limiter};
use crate::manager::SessionManager;
use crate::page_calls::{
    input_hash, status, Begun, CallRow, Finish, NewCall, Reply, KIND_VERSION_RESTORE,
};
use crate::page_publish::restore::{self, GoingBack};
use crate::page_share::Level;
use crate::pages::PageRow;
use crate::workflow::SqliteWorkflowStore;

/// How long a repeat waits for the first request with its key.
const REPLAY_WAIT: Duration = Duration::from_secs(300);
/// Refusals that say "try later": they free the key, so a retry with it runs again. So does a
/// level or an access that ended while the request waited.
const TRY_LATER: [&str; 8] = [
    "rate_limited",
    "node_full",
    "machine_unavailable",
    "app_busy",
    "storage_unavailable",
    "app_data_unavailable",
    "level_too_low",
    "page_not_found",
];

pub(crate) struct RestoreJob {
    pub store: Arc<SqliteWorkflowStore>,
    pub manager: SessionManager,
    pub page_id: String,
    pub caller: String,
    pub key: Option<String>,
    pub version: i64,
    /// The newest version that the person saw.
    pub newest: Option<i64>,
}

/// The shared app of files, when `caller` may change it now: the first of the checks that fails
/// is the answer.
pub(crate) fn may_go_back(
    store: &SqliteWorkflowStore,
    page_id: &str,
    caller: &str,
) -> Result<PageRow, Reply> {
    let page = app_call::let_in(store, page_id, caller, Level::Change).map_err(|reply| {
        match reply.error_code() {
            Some("level_too_low") => Reply::error(
                403,
                "PermissionDenied",
                "level_too_low",
                "your level on this app does not let you change it",
            ),
            // Someone who may read a shared page that is no app.
            Some("owner_only") => not_an_app(),
            _ => reply,
        }
    })?;
    if page.kind != "app" || !vam_spec::small_app::is_small_app(&page.path) {
        return Err(not_an_app());
    }
    match store.is_app_place(&page.space_id) {
        Ok(true) => Ok(page),
        Ok(false) => Err(Reply::error(
            409,
            "FailedPrecondition",
            "not_shared",
            "the app is still in a workspace",
        )),
        Err(_) => Err(app_call::storage_unavailable()),
    }
}

fn not_an_app() -> Reply {
    Reply::error(404, "NotFound", "not_an_app", "this page is not an app")
}

/// Runs one request to its answer.
pub(crate) async fn go_back(job: RestoreJob) -> Reply {
    let Some(key) = job.key.clone() else {
        return Reply::error(
            400,
            "InvalidArgument",
            "idempotency_key_missing",
            "Idempotency-Key header is required",
        );
    };
    let job = Arc::new(job);
    // A key that a "try later" released can come free while a repeat waits on it: run again.
    for _ in 0..3 {
        let page = match may_go_back(&job.store, &job.page_id, &job.caller) {
            Ok(page) => page,
            Err(reply) => return reply,
        };
        let input = json!({ "version": job.version, "newest": job.newest });
        let (hash, bytes) = input_hash(KIND_VERSION_RESTORE, &input);
        let begun = job.store.begin_call_of_kind(
            KIND_VERSION_RESTORE,
            &NewCall {
                page_id: &page.page_id,
                version: job.version,
                space_id: &page.space_id,
                user_id: crate::owner::resolved_owner(&job.caller),
                action: KIND_VERSION_RESTORE,
                key: Some(&key),
                input_sha256: &hash,
                input_bytes: bytes,
                agent_run: None,
            },
            None,
        );
        match begun {
            Err(e) => {
                tracing::warn!("restore row not written: {e}");
                return app_call::storage_unavailable();
            }
            Ok(Begun::Existing(row)) => match replay(&job, *row, &hash).await {
                Some(reply) => return reply,
                None => continue,
            },
            Ok(Begun::New { call_id }) => {
                // In a task of its own: a start that is dropped half way never boots.
                let task = {
                    let (job, call_id) = (job.clone(), call_id.clone());
                    tokio::spawn(async move { run(&job, &page, &call_id).await })
                };
                return match task.await {
                    Ok(reply) => reply,
                    Err(_) => {
                        let reply = Reply::error(
                            500,
                            "Internal",
                            "internal_error",
                            "the request stopped unexpectedly",
                        );
                        end(&job.store, &call_id, &reply);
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
        "the request could not be started, try again",
    )
    .retry_after(10)
}

/// The first answer again, to who may still change the app. `None`: the key is free again.
async fn replay(job: &RestoreJob, mut row: CallRow, hash: &str) -> Option<Reply> {
    if row.input_sha256.as_deref() != Some(hash) {
        return Some(Reply::error(
            409,
            "AlreadyExists",
            "idempotency_conflict",
            "this Idempotency-Key was used with another input",
        ));
    }
    let deadline = tokio::time::Instant::now() + REPLAY_WAIT;
    while row.status == status::RUNNING && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
        row = match job.store.app_call(&row.call_id) {
            Ok(Some(row)) => row,
            _ => return Some(app_call::storage_unavailable()),
        };
    }
    // The person may have lost the level while this repeat waited.
    if let Err(reply) = may_go_back(&job.store, &job.page_id, &job.caller) {
        return Some(reply);
    }
    row.idempotency_key.as_ref()?;
    Some(row.reply().unwrap_or_else(|| {
        let (code, words) = if row.status == status::RUNNING {
            ("machine_unavailable", "the first request is still running")
        } else {
            ("idempotency_conflict", "the stored reply has expired")
        };
        let http = if row.status == status::RUNNING {
            503
        } else {
            409
        };
        Reply::error(http, "Unavailable", code, words)
    }))
}

async fn run(job: &RestoreJob, page: &PageRow, call_id: &str) -> Reply {
    let caller = crate::owner::resolved_owner(&job.caller);
    let rate = app_call::check_rate(
        rate_limiter(),
        caller,
        &page.page_id,
        std::time::Instant::now(),
    );
    let layout = app_call::node_layout();
    let at = GoingBack {
        store: &job.store,
        manager: &job.manager,
        layout: &layout,
        page,
        caller,
        call_id,
        version: job.version,
    };
    let done = match rate {
        Ok(()) => restore::put(at, || still(job)).await,
        Err(reply) => Err(reply),
    };
    done.unwrap_or_else(|reply| {
        end(&job.store, call_id, &reply);
        reply
    })
}

/// The app as it is now, if this request may still make a version of it.
fn still(job: &RestoreJob) -> Result<(PageRow, app_call::MayPress), Reply> {
    let store = &job.store;
    let page = may_go_back(store, &job.page_id, &job.caller)?;
    let may = app_call::may_press(store, &page, &job.caller, Level::Change, |page| {
        page.kind == "app"
    })?;
    store
        .refuse_if_space_is_going(&page.space_id)
        .map_err(|_| app_call::storage_unavailable())?;
    if job.newest.is_some_and(|seen| seen != page.current_version) {
        return Err(restore::changed());
    }
    if job.version == page.current_version {
        return Err(Reply::error(
            400,
            "InvalidArgument",
            "input_invalid",
            "that is the newest version",
        )
        .with("field", "version".into()));
    }
    match store.get_page_version(&page.page_id, job.version) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return Err(Reply::error(
                404,
                "NotFound",
                "version_not_found",
                "VAM no longer has this version",
            ))
        }
        Err(_) => return Err(app_call::storage_unavailable()),
    }
    // Only the owner changes who may press a button for approvers (TA-R137).
    if crate::owner::resolved_owner(&job.caller) != page.owner_user_id {
        let opens = restore::opened(store, &app_call::node_layout(), &page, job.version)?;
        if !opens.is_empty() {
            return Err(Reply::error(
                403,
                "PermissionDenied",
                "owner_only",
                format!(
                    "only the owner can change who may press this: {}",
                    opens.join(", ")
                ),
            ));
        }
    }
    Ok((page, may))
}

fn end(store: &SqliteWorkflowStore, call_id: &str, reply: &Reply) {
    let finish = Finish {
        status: status::REFUSED,
        error_code: reply.error_code(),
        exit_code: None,
        stderr_tail: None,
        session_id: None,
        cold_start: false,
        release_key: reply
            .error_code()
            .is_some_and(|code| TRY_LATER.contains(&code)),
    };
    if let Err(e) = store.finish_app_call(call_id, &finish, reply) {
        tracing::warn!("restore {call_id} row not ended: {e}");
    }
}
