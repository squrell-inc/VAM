//! A press of an app made of files (full-apps FA-R43 to FA-R46): the request to the core with the
//! files of the version, what the core's answer is on the route, and a press that waited while
//! the app was published again.
//!
//! A person must not press twice for one change. So a failure after which the change is or may
//! be saved says so; the words say that nothing was changed only when the core said so.

use std::time::Duration;

use serde_json::{Map, Value};
use vam_spec::app_core::{code, CoreAsk};
use vam_spec::app_output::{clip_chars, read_answer, read_core, HandlerAnswer, MAX_MESSAGE_CHARS};
use vam_spec::app_press::PressedBy;
use vam_spec::small_app::{page_data, saved_but, unseen};
use vam_spec::v1::{RunAppHandlerRequest, RunAppHandlerResponse};

use super::{
    action_in, app_busy, app_folder_in, error_verdict, guest_workspace_root, has_data, input_for,
    interpret, machine_unavailable, node_layout, off_the_runtime, pinned_manifest,
    storage_unavailable, worked, CallContext, CallJob, Target, Verdict,
};
use crate::driver::AppHandlerCallError;
use crate::page_calls::{status, Reply};
use crate::pages::PageRow;
use crate::small_app::{self, NoAnswer, CANT_RUN};
use crate::workflow::SqliteWorkflowStore;

/// Said after every failure that may have left the press's change saved.
pub(crate) const MAY_BE_SAVED: &str =
    "Your change may have been saved. Look before you press again.";
/// The message of a saved press whose answer names no question (FA-R44).
const SAVED_UNSEEN: &str = "Saved, but the screen could not be updated";
/// The refusal of a press on a button that began to ask while the press waited (FA-R46).
const NOW_ASKS: &str = "this button now asks first; nothing was changed, press it again";

/// `reply` with [`MAY_BE_SAVED`] after its words. An agent's press is told by its own answer.
pub(super) fn may_be_saved(mut reply: Reply, by_agent: bool) -> Reply {
    if by_agent {
        return reply;
    }
    if let Some(Value::String(message)) = reply.body.get_mut("message") {
        let end = if message.ends_with(['.', '?', '!']) {
            ""
        } else {
            "."
        };
        *message = format!("{message}{end} {MAY_BE_SAVED}");
    }
    reply
}

/// The request of a press of an app made of files, and how long the host waits for it: the core
/// with the files of the version, never those of the workspace (FA-R40). `Err` is the answer of
/// a press that was not sent.
pub(super) async fn request(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    target: &Target,
) -> Result<(RunAppHandlerRequest, Duration), Reply> {
    let layout = node_layout();
    let has_data = has_data(store, &layout, ctx)?;
    let version = store
        .get_page_version(&ctx.page.page_id, ctx.page.current_version)
        .map_err(|_| storage_unavailable())?
        .ok_or_else(storage_unavailable)?;
    let files =
        off_the_runtime(|| small_app::pinned_files(&layout, &ctx.space_id, &version.manifest_hash))
            .map_err(|why| {
                tracing::warn!(page = %ctx.page.page_id, why, "the published files were not read");
                storage_unavailable()
            })?;
    // An old runtime can't read a long request, so a machine is greeted first (FA-R33).
    small_app::greet(target).await.map_err(not_greeted)?;
    let ask = CoreAsk::Press {
        data_folder: String::new(),
        action: ctx.action.clone(),
        values: ctx.input.clone(),
    };
    let root = guest_workspace_root(&target.session_id);
    let cwd = app_folder_in(&root, &ctx.page.path);
    small_app::request(&cwd, files, ask, has_data).map_err(not_greeted)
}

/// The answer of a press whose machine could not be asked for the core. Nothing was sent that
/// could save.
fn not_greeted(no: NoAnswer) -> Reply {
    match no {
        NoAnswer::CantRun => machine_unavailable(CANT_RUN),
        NoAnswer::Hung(why) => Reply::error(504, "DeadlineExceeded", "handler_timeout", why),
        // A check has no data folder, so it is never answered as for missing data.
        NoAnswer::Unreachable(why) => machine_unavailable(why),
        NoAnswer::NoData => machine_unavailable("the app's machine answered as for data"),
    }
}

/// What a press of an app made of files is when the guest did not answer it.
pub(super) fn no_answer(err: AppHandlerCallError, by_agent: bool) -> Verdict {
    match err {
        // A runtime that does not know the core, or has none: nothing ran (FA-R33).
        AppHandlerCallError::Guest { code: 12 | 13, .. } => {
            Verdict::capacity(machine_unavailable(CANT_RUN))
        }
        // Nothing was sent, or the guest refused the request before anything ran.
        AppHandlerCallError::Dial(_) | AppHandlerCallError::Guest { .. } => error_verdict(err),
        // The request was sent, and what became of it is not known.
        AppHandlerCallError::Timeout(_)
        | AppHandlerCallError::Transport(_)
        | AppHandlerCallError::Protocol(_)
        | AppHandlerCallError::MachineUnavailable(_) => {
            let mut verdict = error_verdict(err);
            verdict.reply = may_be_saved(verdict.reply, by_agent);
            verdict
        }
    }
}

/// Turns the core's answer into the press's (FA-R44).
pub(super) fn answer(
    ctx: &CallContext,
    cold_start: bool,
    by_agent: bool,
    resp: &RunAppHandlerResponse,
) -> Verdict {
    // The status, the exit code and the printed lines, as for every app.
    let mut verdict = interpret(ctx, cold_start, resp);
    match read_answer(resp) {
        HandlerAnswer::Refused { code, message } => match code.as_str() {
            code::TOO_SLOW => {
                verdict.status = status::TIMEOUT;
                verdict.reply = Reply::error(504, "DeadlineExceeded", "handler_timeout", message);
            }
            code::BUSY => {
                verdict.status = status::FAILED;
                verdict.reply = app_busy("the app's data is busy, try again soon");
            }
            // `refused`, `app_faults`, `damaged` and `too_much_data`: the app's own error.
            _ => {}
        },
        HandlerAnswer::Worked { result, state } => {
            let core = read_core(resp).unwrap_or_default();
            let (mut result, state) = match state {
                Some(Value::Object(state)) => (result, Some(page_data(state, &core.more))),
                // Saved, and a question failed after it: the words say so first.
                _ => (result, None),
            };
            if state.is_none() {
                let words = unseen(&core).map_or_else(
                    || SAVED_UNSEEN.to_string(),
                    |(question, why)| saved_but(&question, why),
                );
                if !result.is_object() {
                    result = Value::Object(Map::new());
                }
                result["message"] = Value::String(clip_chars(&words, MAX_MESSAGE_CHARS));
            }
            return worked(ctx, cold_start, resp, result, state);
        }
        // More than an answer may hold is an answer that can't be read.
        HandlerAnswer::OutputTooLarge => {
            let words = "the app's answer is too long to read";
            let reply = Reply::error(422, "InvalidArgument", "handler_bad_output", words);
            verdict.reply = may_be_saved(reply, by_agent);
        }
        // Killed by the guest, ended with a code, or no answer: any of them may follow a save.
        HandlerAnswer::TimedOut
        | HandlerAnswer::Exited { .. }
        | HandlerAnswer::BadOutput { .. } => {
            verdict.reply = may_be_saved(verdict.reply, by_agent);
        }
    }
    verdict
}

/// Whether `page` was published again while a press of it waited in the line, as an app made of
/// files (FA-R46). The press then runs the new version: the button and the values are looked at
/// again, and a button that began to ask first is refused. The agent and the rate are not looked
/// at again. `Err` is the refusal.
pub(super) async fn published_since(
    job: &CallJob,
    ctx: &mut CallContext,
    page: PageRow,
) -> Result<(), Reply> {
    if !vam_spec::small_app::is_small_app(&page.path)
        || page.current_version == ctx.page.current_version
    {
        return Ok(());
    }
    let manifest = pinned_manifest(&job.store, &page).await?;
    action_in(&manifest, &job.action)?;
    let input = input_for(&manifest, &job.action, &job.input)?;
    let by_person = matches!(ctx.by, PressedBy::Person { .. });
    let began_to_ask = !ctx.manifest.asks_first(&job.action) && manifest.asks_first(&job.action);
    if by_person && began_to_ask {
        return Err(
            Reply::error(400, "InvalidArgument", "input_invalid", NOW_ASKS)
                .with("field", Value::String(String::new())),
        );
    }
    job.store
        .move_app_call_to_version(&ctx.call_id, page.current_version)
        .map_err(|_| storage_unavailable())?;
    ctx.page = page;
    ctx.manifest = manifest;
    ctx.input = input;
    Ok(())
}
