//! The publish to a shared app, in the app's own place (team-apps TA-R138 to TA-R141). The files
//! are the run's, of the save the card was for. The app, its line and its machine are the
//! place's: the run's own machine is asked nothing about the app.
//!
//! [`enter`] takes the app's place in its line and starts its machine. [`still`] is asked at the
//! turn, after the start and right before the version is stored: the run goes on, the person may
//! still publish, and the app is as the card showed it. The rest of the publish is that of any app
//! made of files, pointed at the place.

use std::sync::Arc;

use vam_storage::Drive9Layout;

use super::card::{self, PublishPlan};
use super::{fault, in_the_line, typed, PublishError, RunContext};
use crate::app_call::{self, SessionNeed, Target, SESSION_CAP};
use crate::app_queue::{queues, Turn};
use crate::manager::SessionManager;
use crate::page_calls::Reply;
use crate::page_share::Level;
use crate::pages::PageRow;
use crate::whose_words::{pause_for_outside_words, AppRef, Cause};
use crate::workflow::SqliteWorkflowStore;

const RUN_ENDED: &str = "run_ended: the run was stopped or has ended";
const NO_MACHINE: &str = "page_not_saved: the app's machine could not be started";
const NODE_FULL: &str =
    "page_not_saved: this node is running its most sessions; publish again soon";
const NO_DATA: &str =
    "page_not_saved: the app's data can't be used right now, so nothing was published";

/// The call that publishes to a shared app, and what its person said yes to.
pub(super) struct Call<'a> {
    pub store: &'a SqliteWorkflowStore,
    pub ctx: &'a RunContext,
    pub session_id: &'a str,
    pub run_id: &'a str,
    pub call_id: &'a str,
    /// The linked folder in the run's workspace.
    pub folder: &'a str,
    pub plan: &'a PublishPlan,
}

/// The app as it is now, if this call may still publish to it (TA-R138, TA-R141).
pub(super) fn still(call: &Call<'_>) -> Result<(PageRow, app_call::MayPress), PublishError> {
    let Call {
        store, ctx, plan, ..
    } = call;
    let unread = || fault("page_not_saved: the publish could not be checked");
    let changed = || typed(card::CHANGED);
    crate::use_app::press::own_machine(store, call.session_id, call.run_id, &ctx.space_id)
        .map_err(|_| typed(RUN_ENDED))?;
    store
        .refuse_if_space_is_going(&ctx.space_id)
        .map_err(|e| typed(format!("page_not_saved: {e}")))?;
    let page = store
        .get_page_any_owner(&plan.page_id)
        .map_err(|_| unread())?
        .ok_or_else(changed)?;
    let may = app_call::may_press(store, &page, &ctx.owner, Level::Change, |page| {
        page.kind == "app"
    })
    .map_err(|reply| match card::no_level(&reply) {
        Some(words) => typed(words),
        None => unread(),
    })?;
    store
        .refuse_if_space_is_going(&page.space_id)
        .map_err(|e| typed(format!("page_not_saved: {e}")))?;
    let linked = store
        .linked_app(&ctx.space_id, call.folder)
        .map_err(|_| unread())?
        .filter(|linked| {
            linked.link.page_id == plan.page_id
                && linked.link.space_id == ctx.space_id
                && !linked.being_made
        })
        .ok_or_else(changed)?;
    if linked.link.base_version != plan.base || page.current_version != plan.base {
        return Err(typed(card::not_the_newest(store, &page, plan.base)));
    }
    let people = store.reach_of_app(&page.page_id).map_err(|_| unread())?;
    // The app can have been passed on since the card (TA-R137).
    if !plan.opens.is_empty() && ctx.owner != page.owner_user_id {
        return Err(typed(card::only_the_owner(&plan.opens)));
    }
    // Fewer people need no new card.
    if page.title != plan.app_title || people > plan.people {
        return Err(changed());
    }
    Ok((page, may))
}

/// Marks the chat as holding the words of the app, before a refusal or a warning that came from
/// its data is answered (TA-R109).
pub(super) fn mark_words(call: &Call<'_>) -> Result<(), PublishError> {
    let cause = Cause::AppWords(Some(AppRef::of(&call.plan.page_id)));
    pause_for_outside_words(call.store, call.session_id, cause).map_err(|e| {
        tracing::error!("the words of a shared app were not marked: {e}");
        fault("page_not_saved: the publish could not be checked")
    })
}

/// Why the place gave no machine, as the agent is told.
fn no_machine(reply: Reply) -> PublishError {
    let code = reply.error_code().unwrap_or_default();
    tracing::warn!(code, "a shared app was not published: no machine");
    typed(match code {
        "node_full" => NODE_FULL,
        "app_data_unavailable" => NO_DATA,
        "app_busy" => in_the_line::BUSY,
        _ => NO_MACHINE,
    })
}

/// [`take_place`] for the publish of `call`.
pub(super) async fn enter(
    call: &Call<'_>,
    store: &Arc<SqliteWorkflowStore>,
    manager: &SessionManager,
    layout: &Drive9Layout,
    place: &str,
) -> Result<(Turn, Target), PublishError> {
    let into = Place {
        store,
        manager,
        layout,
        place,
        person: &call.ctx.owner,
        label: format!("app-publish-{}", call.call_id),
    };
    take_place(into, || still(call), no_machine).await
}

/// The place of a shared app, and who waits for it.
pub(super) struct Place<'a> {
    pub store: &'a Arc<SqliteWorkflowStore>,
    pub manager: &'a SessionManager,
    pub layout: &'a Drive9Layout,
    pub place: &'a str,
    pub person: &'a str,
    /// Names the session's run label.
    pub label: String,
}

/// Waits in the line of the app's place as the person, then starts its machine if it sleeps.
/// `still` is asked at the turn and again after the start. Must run in a task of its own: a start
/// that is dropped half way leaves a session that never boots.
pub(super) async fn take_place<E>(
    at: Place<'_>,
    still: impl Fn() -> Result<(PageRow, app_call::MayPress), E>,
    refused: impl Fn(Reply) -> E,
) -> Result<(Turn, Target), E> {
    let Place { store, layout, .. } = at;
    let began = tokio::time::Instant::now();
    let turn = queues()
        .place_turn(at.place, Some(at.person), began)
        .await
        .map_err(|busy| refused(app_call::busy_reply(busy)))?;
    let (page, may) = still()?;
    let manifest = app_call::pinned_manifest(store, &page)
        .await
        .map_err(&refused)?;
    app_call::data_before_a_start(store, layout, &page, &manifest)
        .await
        .map_err(&refused)?;
    let target = app_call::ensure_session_for(&SessionNeed {
        store,
        manager: at.manager,
        space_id: &page.space_id,
        owner: &may.owner,
        agent: &may.agent,
        label: at.label,
        cap: SESSION_CAP,
    })
    .await
    .map_err(&refused)?;
    // The start was a wait too.
    let (page, _) = still()?;
    app_call::data_in_the_session(store, layout, &page, &manifest, &target.session_id)
        .map_err(&refused)?;
    Ok((turn, target))
}
