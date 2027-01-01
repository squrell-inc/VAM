//! The page drawn again after an ok app call (PL-R1 to PL-R7, PL-R17, PL-R18; design
//! `page-live-update.md` 2 and 3).
//!
//! [`crate::app_call::handle`] calls [`attach_page`] on the first-call path only, after the
//! call's task has returned: the Space's turn (`app_queue`) was taken and dropped inside that
//! task, so the draw never holds it (PL-R3). The reply stored on the call row is written before
//! this runs, so a replay of the same `Idempotency-Key` answers without `page` (PL-R4).
//!
//! The drawing is the one a page open uses (`page_publish::read_app_rendered`, AP-R35), with the
//! node theme and the clock, so `page.clean` equals the owner's `GET /v1/pages/{id}` `version.clean`
//! made at the same moment (PL-R18). Anything that keeps the page from being drawn (a draw error,
//! over 5 s, the page gone, a `clean` over 1 MiB) answers the call as it is, without `page`, and
//! writes a warning (PL-R6).

use std::future::Future;
use std::time::Duration;

use serde_json::{json, Value};
use vam_spec::app_place::At;
use vam_spec::small_app::is_small_app;

use crate::app_call::{has_screens, node_layout, CallJob};
use crate::error::OrchestratorError;
use crate::page_calls::{status, Reply};
use crate::page_publish::{self, AppData, StoredVersion};
use crate::pages::PageRow;
use crate::workflow::SqliteWorkflowStore;

/// The most a drawn `clean` may weigh as serialized JSON, 1 MiB (PL-R6).
pub const MAX_PAGE_BYTES: usize = 1024 * 1024;
/// How long the draw may take (PL-R6), the budget a page open has too.
pub const DRAW_BUDGET: Duration = Duration::from_secs(5);

/// The data a page open uses (AP-R35): while a session is live in the Space, the newest
/// successful call's `state`; otherwise the newest version of the app's data, the kept snapshot, or
/// (an app with no data folder) the workspace HEAD. The page
/// open route and [`attach_page`] both read it here.
pub(crate) fn open_data(
    store: &SqliteWorkflowStore,
    page: &PageRow,
) -> Result<AppData, OrchestratorError> {
    // Someone deleted it, and that is being finished (DS-R340).
    if store.started_removal(&page.page_id)?.is_some() {
        return Ok(AppData::Nothing);
    }
    let live = store.live_session_on_workspace(&page.space_id)?.is_some();
    // The call state is read only while a session is live: a page open then costs one query.
    let call_state = if live {
        // For an app made of files only a press of the current version counts: an older one
        // has the data of older questions (FA-R47).
        let version = is_small_app(&page.path).then_some(page.current_version);
        store.newest_call_state(&page.page_id, version)?
    } else {
        None
    };
    if call_state.is_none() {
        let layout = node_layout();
        if let Ok(newest) = page_publish::data_set_snapshot(store, &layout, page)? {
            let kept = || serde_json::from_str(page.snapshot_manifest.as_deref()?).ok();
            // A bad file or a history that can't be read leaves the last good picture.
            return Ok(newest.or_else(kept).map_or(AppData::Head, AppData::Stored));
        }
    }
    Ok(AppData::pick(
        live,
        call_state,
        page.snapshot_manifest.as_deref(),
    ))
}

/// The data the answer's page is drawn with: the handler's own `state` when it returned one
/// (PL-R2), else what a page open would use at that moment (PL-R17).
pub(crate) fn answer_data(
    handler_state: Option<&Value>,
    open: impl FnOnce() -> Result<AppData, OrchestratorError>,
) -> Result<AppData, OrchestratorError> {
    match handler_state {
        Some(state) => Ok(AppData::Call(state.clone())),
        None => open(),
    }
}

/// The node theme with the clock, as a page open builds it.
pub(crate) fn node_theme(store: &SqliteWorkflowStore) -> vam_spec::blocks::Theme {
    store
        .node_theme()
        .map(|(t, _)| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let mut theme = vam_spec::blocks::Theme::new(&t.locale, &t.currency, now);
            theme.accents = t.app_accents;
            theme.motion = t.motion;
            theme
        })
        .unwrap_or_default()
}

/// `true` for a reply that gets a page: 200 with `status: ok` (PL-R1, PL-R5).
fn is_ok(reply: &Reply) -> bool {
    reply.http_status == 200 && reply.body.get("status").and_then(Value::as_str) == Some(status::OK)
}

/// The `page` field from what the draw gave, or `None` (with a warning) when there is none to
/// give: a draw error, a panic or timeout, or a `clean` over [`MAX_PAGE_BYTES`] (PL-R6).
pub(crate) fn page_field(
    page_id: &str,
    version: i64,
    drawn: Result<Result<StoredVersion, String>, ()>,
) -> Option<Value> {
    let stored = match drawn {
        Ok(Ok(stored)) => stored,
        Ok(Err(e)) => {
            tracing::warn!("page {page_id} version {version} not drawn for the call answer: {e}");
            return None;
        }
        Err(()) => {
            tracing::warn!(
                "page {page_id} version {version} not drawn for the call answer: over {} s or failed",
                DRAW_BUDGET.as_secs()
            );
            return None;
        }
    };
    let bytes = serde_json::to_vec(&stored.clean).map_or(usize::MAX, |b| b.len());
    if bytes > MAX_PAGE_BYTES {
        tracing::warn!(
            "page {page_id} version {version} drawn for the call answer is {bytes} bytes, over {MAX_PAGE_BYTES}"
        );
        return None;
    }
    Some(json!({ "version": version, "clean": stored.clean }))
}

/// Adds `page` to an ok first-call reply (PL-R1). Any other reply is returned as it is (PL-R5).
pub async fn attach_page(job: &CallJob, reply: Reply) -> Reply {
    if !is_ok(&reply) {
        return reply;
    }
    let page_id = job.page.page_id.clone();
    // A press that waited while the app was published ran a newer version (FA-R46), which its
    // row names.
    let version = match reply.body.get("callId").and_then(Value::as_str) {
        // So did one of another app that named the version it saw (FA-R260).
        Some(call_id) if is_small_app(&job.page.path) || job.version.is_some() => job
            .store
            .app_call(call_id)
            .ok()
            .flatten()
            .and_then(|row| row.version),
        _ => None,
    };
    let version = version.unwrap_or(job.page.current_version);
    let store = job.store.clone();
    let state = reply.body.get("state").cloned();
    let at = reply.body.get("at").cloned();
    let at: Option<At> = at.and_then(|at| serde_json::from_value(at).ok());
    // A place that is gone, or saved and not shown, has no page: the first screen would look
    // like a jump (FA-R259).
    let not_shown = state.is_none() && at.is_none() && is_small_app(&job.page.path);
    if not_shown && has_screens(&store, job, version) {
        return reply;
    }
    let draw = async move {
        // The page row is read again: a page deleted since the call has nothing to draw.
        let page = match store.get_page_any_owner(&page_id) {
            Ok(Some(page)) => page,
            Ok(None) => return Ok(Err("the page was deleted".to_string())),
            Err(e) => return Ok(Err(format!("page not readable: {e}"))),
        };
        let row = match store.get_page_version(&page.page_id, version) {
            Ok(Some(row)) => row,
            Ok(None) => return Ok(Err("the version was deleted".to_string())),
            Err(e) => return Ok(Err(format!("version not readable: {e}"))),
        };
        let data = match answer_data(state.as_ref(), || open_data(&store, &page)) {
            Ok(data) => data,
            Err(e) => return Ok(Err(format!("page data not readable: {e}"))),
        };
        page_publish::read_app_rendered_guarded(
            node_layout(),
            page.space_id.clone(),
            row.manifest_hash,
            page.path.clone(),
            data,
            at,
            node_theme(&store),
        )
        .await
        .map(|drawn| drawn.map_err(String::from))
    };
    with_page(reply, &job.page.page_id, version, DRAW_BUDGET, draw).await
}

/// Runs `draw` within `budget` and puts its `page` on `reply` when there is one.
pub(crate) async fn with_page<F>(
    mut reply: Reply,
    page_id: &str,
    version: i64,
    budget: Duration,
    draw: F,
) -> Reply
where
    F: Future<Output = Result<Result<StoredVersion, String>, ()>>,
{
    let started = std::time::Instant::now();
    let drawn = tokio::time::timeout(budget, draw).await.unwrap_or(Err(()));
    crate::timing::app_part(crate::timing::AppPart::Drawing, started);
    if let Some(page) = page_field(page_id, version, drawn) {
        if let Some(map) = reply.body.as_object_mut() {
            map.insert("page".to_string(), page);
        }
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_queue::queues;

    fn ok_reply() -> Reply {
        Reply::ok(
            json!({ "callId": "pc_1", "status": "ok", "result": {}, "state": { "count": 2 } }),
        )
    }

    fn stored(body: &str) -> StoredVersion {
        StoredVersion {
            html: String::new(),
            clean: json!({
                "format": "blocks/1", "title": "Counter", "lang": "en", "css": "",
                "body": body, "assets": [], "fonts": [], "actions": [], "warnings": [],
            }),
            assets: vec![],
        }
    }

    #[tokio::test]
    async fn an_ok_reply_gets_the_page_with_its_version_and_clean() {
        let out = with_page(ok_reply(), "pg_1", 3, DRAW_BUDGET, async {
            Ok(Ok(stored("<p>Count is 2</p>")))
        })
        .await;
        assert_eq!(out.body["page"]["version"], 3);
        assert_eq!(out.body["page"]["clean"]["body"], "<p>Count is 2</p>");
        assert_eq!(out.body["status"], "ok");
    }

    #[tokio::test]
    async fn page_calls_answers_without_page_when_the_draw_fails() {
        let out = with_page(ok_reply(), "pg_1", 1, DRAW_BUDGET, async {
            Ok(Err("the page was deleted".to_string()))
        })
        .await;
        assert!(out.body.get("page").is_none());
        assert_eq!(out.http_status, 200);
        assert_eq!(out.body["status"], "ok");
        let panicked = with_page(ok_reply(), "pg_1", 1, DRAW_BUDGET, async { Err(()) }).await;
        assert!(panicked.body.get("page").is_none());
    }

    #[tokio::test]
    async fn page_calls_answers_without_page_when_the_draw_times_out() {
        let out = with_page(ok_reply(), "pg_1", 1, Duration::from_millis(50), async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(Ok(stored("late")))
        })
        .await;
        assert!(out.body.get("page").is_none());
        assert_eq!(out.body["status"], "ok");
    }

    #[tokio::test]
    async fn page_calls_answers_without_page_when_the_page_is_over_1_mib() {
        let big = "x".repeat(MAX_PAGE_BYTES);
        let out = with_page(ok_reply(), "pg_1", 1, DRAW_BUDGET, async move {
            Ok(Ok(stored(&big)))
        })
        .await;
        assert!(out.body.get("page").is_none());
        // Just under the cap is kept.
        let fits = "x".repeat(MAX_PAGE_BYTES - 1024);
        let out = with_page(ok_reply(), "pg_1", 1, DRAW_BUDGET, async move {
            Ok(Ok(stored(&fits)))
        })
        .await;
        assert!(out.body.get("page").is_some());
    }

    #[test]
    fn page_calls_draws_with_the_handler_state_when_it_returned_one() {
        let data = answer_data(Some(&json!({ "count": 2 })), || {
            panic!("a page open's data is not read when the handler returned state")
        })
        .unwrap();
        assert_eq!(data, AppData::Call(json!({ "count": 2 })));
    }

    #[test]
    fn page_calls_draws_with_the_page_open_data_when_the_call_returned_no_state() {
        let open = AppData::Stored(json!({ "count": 7 }));
        let want = open.clone();
        let data = answer_data(None, move || Ok(open)).unwrap();
        assert_eq!(data, want);
    }

    #[test]
    fn only_an_ok_200_gets_a_page() {
        assert!(is_ok(&ok_reply()));
        assert!(!is_ok(&Reply::error(
            422,
            "InvalidArgument",
            "app_error",
            "no"
        )));
        assert!(!is_ok(&Reply::ok(json!({ "status": "failed" }))));
    }

    /// PL-R3: the draw never holds the Space's turn, so a second call takes it while the first
    /// call's page is still being drawn. `handle` calls [`attach_page`] only after the call's own
    /// task (which took and dropped the turn in `admit`) has returned.
    #[tokio::test]
    async fn page_calls_a_second_call_takes_the_spaces_turn_while_the_first_page_is_drawn() {
        let space = "sp_pl_r3_turn";
        // The first call: takes the turn, answers, and drops the turn, as `admit` does.
        let first = {
            let _turn = queues().call_turn(space).await.expect("first call's turn");
            ok_reply()
        };
        let (drawing_tx, drawing_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let drawing = tokio::spawn(async move {
            with_page(first, "pg_1", 1, DRAW_BUDGET, async move {
                let _ = drawing_tx.send(());
                let _ = release_rx.await;
                Ok(Ok(stored("drawn")))
            })
            .await
        });
        drawing_rx.await.expect("the draw started");
        // The second call gets the turn at once while the draw is still running.
        let second = tokio::time::timeout(Duration::from_millis(500), queues().call_turn(space))
            .await
            .expect("the second call was not kept waiting by the draw");
        assert!(second.is_ok());
        drop(second);
        let _ = release_tx.send(());
        let out = drawing.await.unwrap();
        assert_eq!(out.body["page"]["clean"]["body"], "drawn");
    }
}
