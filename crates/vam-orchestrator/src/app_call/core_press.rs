//! A press of an app made of files (full-apps FA-R43 to FA-R46, FA-R75, FA-R76): the request to
//! the core with the files of the version, what the core's answer is on the route, the changes that
//! run before a press on older data, and a press that waited while the app was published again.
//!
//! A person must not press twice for one change. So a failure after which the change is or may
//! be saved says so; the words say that nothing was changed only when the core said so.

use std::time::Duration;

use serde_json::{Map, Value};
use vam_spec::app_core::{code, By, CoreAsk, CoreError, Needs};
use vam_spec::app_files::{self, Files, PERSON_PARAM};
use vam_spec::app_output::{
    clip_chars, read_answer, read_core, HandlerAnswer, MAX_APP_CODE_CHARS, MAX_MESSAGE_CHARS,
};
use vam_spec::app_place;
use vam_spec::app_press::PressedBy;
use vam_spec::small_app::page_data;
use vam_spec::v1::{RunAppHandlerRequest, RunAppHandlerResponse};
use vam_storage::Cause;

use super::{
    action_in, app_busy, app_folder_in, by_agent, data_missing, end, error_verdict,
    guest_workspace_root, has_data, input_for, interpret, machine_unavailable, may_press_marked,
    node_layout, off_the_runtime, pinned_manifest, press_place, storage_unavailable, worked,
    CallContext, CallJob, Target, Verdict, GUEST_GRACE,
};
use crate::app_data::Permit;
use crate::app_manifest::AppManifest;
use crate::data_sets::saving::Why;
use crate::driver::AppHandlerCallError;
use crate::page_calls::{status, Finish, Reply};
use crate::pages::PageRow;
use crate::small_app::{self, NoAnswer, CANT_RUN};
use crate::workflow::SqliteWorkflowStore;

/// Said after every failure that may have left the press's change saved.
pub(crate) const MAY_BE_SAVED: &str =
    "Your change may have been saved. Look before you press again.";
/// What a press is told whose core asks for the changes again after they ran (FA-R75).
const ASKS_AGAIN: &str = "the app's data still needs its changes after they ran, so the button \
     was not pressed";
/// Said after the core's words of a change that fails on the data (FA-R75).
const GO_NEWER: &str = "Go to newer data in the history, or delete the data.";
/// Who the history names for changes that a press or an open set off (FA-R76, FA-R153).
pub(crate) const BY_VAM: &str = "vam";
/// The refusal of a press on a button that began to ask while the press waited (FA-R46).
const NOW_ASKS: &str = "this button now asks first; nothing was changed, press it again";

/// What a press is told whose answer names another place than it asked for (FA-R266).
const WRONG_PLACE: &str = "the app's answer names another place than the press asked for";

/// The refusal of a button that asks now and did not when it was seen (FA-R46, FA-R260).
pub(super) fn now_asks() -> Reply {
    Reply::error(400, "InvalidArgument", "input_invalid", NOW_ASKS)
        .with("field", Value::String(String::new()))
}

/// `reply` with [`MAY_BE_SAVED`] after its words. An agent's press is told by its own answer.
pub(super) fn may_be_saved(mut reply: Reply, by_agent: bool) -> Reply {
    reply.unsure = true;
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

/// What the prepare of missing changes takes: the files of the version and whether the app has
/// data, as the press was sent with them.
pub(super) struct Again {
    files: Files,
    has_data: bool,
    may_move: bool,
}

impl Again {
    /// Whether the pressed action can call `app.go`: it is in JavaScript (FA-R289). The published
    /// files say so, not the machine.
    pub(super) fn may_move(&self) -> bool {
        self.may_move
    }
}

/// See [`Again::may_move`]. The files are only read for an app with screens and logic.
fn may_move(manifest: &AppManifest, files: &Files, action: &str) -> bool {
    app_place::first(&manifest.value).is_some()
        && files.keys().any(|name| name.starts_with("logic/"))
        && app_files::read(files).is_ok_and(|app| {
            app.actions
                .iter()
                .any(|a| a.name == action && a.logic.is_some())
        })
}

/// The request of a press of an app made of files, how long the host waits for it, and what a
/// prepare before a second press takes: the core with the files of the version, never those of
/// the workspace (FA-R40). `Err` is the answer of a press that was not sent.
pub(super) async fn request(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    target: &Target,
) -> Result<(RunAppHandlerRequest, Duration, Again), Reply> {
    let layout = node_layout();
    let has_data = has_data(store, &layout, &ctx.page)?;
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
        by: Some(if by_agent(ctx) { By::Agent } else { By::Person }),
        at: ctx.at.clone(),
        person: person(store, &ctx.caller, &files)?,
    };
    let root = guest_workspace_root(&target.session_id);
    let cwd = app_folder_in(&root, &ctx.page.path);
    let (request, wait) =
        small_app::request(&cwd, files.clone(), ask, has_data, GUEST_GRACE).map_err(not_greeted)?;
    let may_move = off_the_runtime(|| may_move(&ctx.manifest, &files, &ctx.action));
    let again = Again {
        files,
        has_data,
        may_move,
    };
    Ok((request, wait, again))
}

/// What `:person` is in this press: whoever presses now, for an agent's press its person
/// (TA-R179). A press that needs it and can't name the person is not sent.
fn person(
    store: &SqliteWorkflowStore,
    caller: &str,
    files: &Files,
) -> Result<Option<String>, Reply> {
    match crate::run_person::name_of(store, caller) {
        Ok(name) => Ok(Some(name)),
        Err(e) => {
            let needed = files
                .get("actions.sql")
                .is_some_and(|sql| sql.contains(PERSON_PARAM));
            match needed {
                true => {
                    tracing::warn!("who pressed was not read: {e}");
                    Err(storage_unavailable())
                }
                false => Ok(None),
            }
        }
    }
}

/// The answer of a press whose machine could not be asked for the core. Nothing was sent that
/// could save.
fn not_greeted(no: NoAnswer) -> Reply {
    match no {
        NoAnswer::CantRun => machine_unavailable(CANT_RUN),
        NoAnswer::Hung(why) => Reply::error(504, "DeadlineExceeded", "handler_timeout", why),
        // A check has no data folder, so it is never answered as for missing data.
        NoAnswer::Unreachable(why) | NoAnswer::Bad { why, .. } => machine_unavailable(why),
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

/// Whether the core did not press because change files have not run on the data (FA-R66).
pub(super) fn needs_changes(resp: &RunAppHandlerResponse) -> bool {
    let needs = matches!(
        read_answer(resp),
        HandlerAnswer::Refused { code, .. } if code == code::NEEDS_PREPARE
    );
    needs && read_core(resp).is_some_and(|core| core.needs == Some(Needs::Changes))
}

/// Runs the missing changes on the app's data with one prepare, before the press that asked for
/// them (FA-R75). Its save is a version of its own; when that save fails, the press goes on and
/// its own save holds both (FA-R76). `Err` is what the press is when the prepare failed: it does
/// not run.
pub(super) async fn run_changes(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    target: &Target,
    again: Again,
) -> Result<(), Verdict> {
    let permit = Permit {
        page_id: ctx.page.page_id.clone(),
        why: Why {
            cause: Cause::TablesChanged,
            who: BY_VAM.to_string(),
            press: None,
        },
    };
    let Again {
        files, has_data, ..
    } = again;
    let (answered, _) =
        small_app::prepare(store, target, &ctx.page.path, files, has_data, None, permit).await;
    match answered {
        Ok(answered) if answered.answer.ok => Ok(()),
        Ok(answered) => Err(not_run(answered.answer.error)),
        Err(no) => Err(not_prepared(no)),
    }
}

/// The press whose prepare the core refused (FA-R44, FA-R75).
fn not_run(error: Option<CoreError>) -> Verdict {
    let reply = core_refusal(error);
    let status = match reply.error_code() {
        Some("handler_timeout") => status::TIMEOUT,
        Some("app_error") => status::APP_ERROR,
        _ => status::FAILED,
    };
    Verdict::failed(status, reply)
}

/// The answer for what the core refused to do, for a press and an open (FA-R75, FA-R155).
pub(crate) fn core_refusal(error: Option<CoreError>) -> Reply {
    let Some(CoreError { code, message }) = error else {
        return bad_output("the core's answer can't be read".to_string()).reply;
    };
    match code.as_str() {
        code::TOO_SLOW => Reply::error(504, "DeadlineExceeded", "handler_timeout", message),
        code::BUSY => busy(),
        _ => {
            let words = if code == code::CHANGE_FAILED {
                format!("{message} {GO_NEWER}")
            } else {
                message
            };
            let app_code = clip_chars(&code, MAX_APP_CODE_CHARS);
            // The route says the same of every app that refused.
            let refused = HandlerAnswer::Refused {
                code: app_code.clone(),
                message: words.clone(),
            };
            let text = refused.error_text(0).unwrap_or_default();
            Reply::error(422, "InvalidArgument", "app_error", text)
                .with("appCode", Value::String(app_code))
                .with("appMessage", Value::String(words))
        }
    }
}

/// The press whose prepare got no answer. The press never ran, so nothing of it may be saved.
fn not_prepared(no: NoAnswer) -> Verdict {
    let kept: fn(Reply) -> Verdict = match &no {
        NoAnswer::CantRun | NoAnswer::Unreachable(_) => Verdict::capacity,
        NoAnswer::NoData => |reply| Verdict::failed(status::REFUSED, reply),
        NoAnswer::Hung(_) => |reply| Verdict::failed(status::TIMEOUT, reply),
        NoAnswer::Bad { .. } => |reply| Verdict::failed(status::FAILED, reply),
    };
    kept(unanswered(no))
}

/// The answer for a core that gave no answer to a prepare, for a press and an open. It never
/// says that something may be saved.
pub(crate) fn unanswered(no: NoAnswer) -> Reply {
    match no {
        NoAnswer::CantRun => machine_unavailable(CANT_RUN),
        NoAnswer::NoData => data_missing(),
        NoAnswer::Hung(why) => error_verdict(AppHandlerCallError::Timeout(why)).reply,
        NoAnswer::Unreachable(why) => machine_unavailable(why),
        NoAnswer::Bad { exit_code: 0, why } => bad_output(why).reply,
        NoAnswer::Bad { exit_code, .. } => {
            let exited = HandlerAnswer::Exited { code: exit_code };
            let words = exited.error_text(0).unwrap_or_default();
            Reply::error(422, "InvalidArgument", "handler_exit", words)
        }
    }
}

fn bad_output(words: String) -> Verdict {
    let reply = Reply::error(422, "InvalidArgument", "handler_bad_output", words);
    Verdict::failed(status::FAILED, reply)
}

fn busy() -> Reply {
    app_busy("the app's data is busy, try again soon")
}

/// Ends the row of a press that did not run because its changes did not (FA-R75).
pub(super) fn end_unpressed(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    target: &Target,
    verdict: Verdict,
) -> Reply {
    // An agent whose failed press names a machine is told that it may have saved. This one never
    // ran; only the app's own error, which says why, keeps the machine.
    let sent = !by_agent(ctx) || verdict.status == status::APP_ERROR;
    if !sent {
        let _ = store.set_agent_press_session(&ctx.call_id, None);
    }
    end(
        store,
        &ctx.call_id,
        &Finish {
            status: verdict.status,
            error_code: verdict.reply.error_code(),
            exit_code: None,
            stderr_tail: None,
            session_id: sent.then_some(target.session_id.as_str()),
            cold_start: target.cold_start,
            release_key: false,
        },
        &verdict.reply,
    );
    verdict.reply
}

/// Turns the core's answer into the press's (FA-R44).
pub(super) fn answer(
    ctx: &CallContext,
    cold_start: bool,
    by_agent: bool,
    may_move: bool,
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
                verdict.reply = busy();
            }
            // The first such answer of a press gets a prepare; this one came after it (FA-R75).
            code::NEEDS_PREPARE if needs_changes(resp) => {
                return bad_output(ASKS_AGAIN.to_string());
            }
            // `refused`, `app_faults`, `damaged` and `too_much_data`: the app's own error.
            _ => {}
        },
        HandlerAnswer::Worked { result, state } => {
            let core = read_core(resp).unwrap_or_default();
            let shown = matches!(state, Some(Value::Object(_)));
            let place =
                press_place::answered(&ctx.manifest.value, ctx.at.as_ref(), &core, shown, may_move);
            let Ok((gone, at)) = place else {
                let mut wrong = bad_output(WRONG_PLACE.to_string());
                wrong.reply = may_be_saved(wrong.reply, by_agent);
                return wrong;
            };
            let (mut result, state) = match state {
                Some(Value::Object(state)) if !gone => {
                    (result, Some(page_data(state, &core.more, &core.pages)))
                }
                // Gone, or saved and a question failed after it.
                _ => (result, None),
            };
            // The words say so first, when a question failed after the save.
            if state.is_none() && !gone {
                let words = small_app::saved_unseen(&core);
                if !result.is_object() {
                    result = Value::Object(Map::new());
                }
                result["message"] = Value::String(clip_chars(&words, MAX_MESSAGE_CHARS));
            }
            let mut saved = worked(ctx, cold_start, resp, result, state);
            if let Some(at) = at {
                saved.reply = saved.reply.with("at", at);
            }
            if gone {
                saved.reply = saved.reply.with("gone", Value::Bool(true));
            }
            return saved;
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
/// files (FA-R46), or as any app when the press names the version it saw (FA-R260). The press then
/// runs the new version: the button, the values and the place are looked at again, and a button
/// that began to ask first is refused. The agent and the rate are not looked at again. Published
/// again or not, who may press a button for approvers only is asked here, by the version that runs
/// and before its values (team-apps TA-R171). `Err` is the refusal.
pub(super) async fn published_since(
    job: &CallJob,
    ctx: &mut CallContext,
    page: PageRow,
) -> Result<(), Reply> {
    if (!vam_spec::small_app::is_small_app(&page.path) && job.version.is_none())
        || page.current_version == ctx.page.current_version
    {
        return may_press_marked(&job.store, &page, &job.caller, &ctx.manifest, &job.action);
    }
    let manifest = pinned_manifest(&job.store, &page).await?;
    action_in(&manifest, &job.action)?;
    may_press_marked(&job.store, &page, &job.caller, &manifest, &job.action)?;
    let input = input_for(&manifest, &job.action, &job.input)?;
    let by_person = matches!(ctx.by, PressedBy::Person { .. });
    // A press that names its version is measured from that one, not from here. A button for
    // approvers only is marked "asks first" for older readers alone.
    let began_to_ask = job.version.is_none()
        && !ctx.manifest.asks_first(&job.action)
        && manifest.asks_first(&job.action)
        && !manifest.approvers_only(&job.action);
    if by_person && began_to_ask {
        return Err(now_asks());
    }
    job.store
        .move_app_call_to_version(&ctx.call_id, page.current_version)
        .map_err(|_| storage_unavailable())?;
    ctx.at = press_place::fitting(&manifest, job.at.as_ref());
    ctx.page = page;
    ctx.manifest = manifest;
    ctx.input = input;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TA-R179: a button that writes `:person` is not sent for a person who can't be named.
    #[test]
    fn a_press_that_needs_the_person_is_not_sent_without_one() {
        let store = SqliteWorkflowStore::open(":memory:").unwrap();
        let files = |sql: &str| Files::from([("actions.sql".to_string(), sql.to_string())]);
        let refused = person(&store, "nobody", &files("select :person")).unwrap_err();
        assert_eq!(refused.http_status, 503);
        assert_eq!(person(&store, "nobody", &files("select 1")).unwrap(), None);
    }
}
