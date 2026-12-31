//! Shared apps (team-apps TA-R100 to TA-R112): an app in its own place on which the person has a
//! level, their own ones included. Which of them a name leads to, what the agent and the card
//! call them, and the mark that their words leave on a chat.
//!
//! The level is read from the store on every call by [`page_share::page_access`], the one gate,
//! and kept nowhere. An app without a level reads as one that doesn't exist.

use std::sync::Arc;
use std::time::Instant;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};
use vam_spec::app_ask::Tables;
use vam_spec::app_press::PressedBy;

use super::answer::{self, Answer};
use super::ask;
use super::card::one_line;
use super::press::{
    agent_name, own_machine, run_has_ended, too_many_presses, unsent, Call, RowGuard,
};
use super::{
    apps, folder, not_changed, not_pressed, plain_path, published, refused, unavailable,
    CheckedPress, Cleared, Place, Published, MAX_LISTED,
};
use crate::app_call::{
    self, busy_reply, check_rate, data_before_a_start, data_in_the_session, ensure_session_for,
    forward, let_in, may_press, refuse, CallContext, MayPress, SessionNeed, Target, OPEN_CAP,
    RETRY_AFTER_SECS, SESSION_CAP,
};
use crate::app_queue::{queues, Busy, Turn};
use crate::manager::SessionManager;
use crate::page_calls::{CallRow, Reply};
use crate::page_share::{self, Access, Caller, Level};
use crate::pages::PageRow;
use crate::session::ObservedState;
use crate::whose_words::{AppRef, Cause, Verdict};
use crate::workflow::SqliteWorkflowStore;

/// More shared apps than one node holds; the store asks for a limit.
const ALL_SHARED: usize = 10_000;
/// Longest name of an owner that is shown, in characters.
const MAX_OWNER_CHARS: usize = 80;
/// Longest title of a shared app that is shown, in characters.
const MAX_TITLE_CHARS: usize = 200;
/// Why a reading of a shared app lists no tables.
const ASLEEP: &str = "the app's machine is asleep";

/// Whose shared app it is, and what the person may do with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shared {
    Own,
    By { owner: String, level: Level },
}

impl Shared {
    fn level(&self) -> &'static str {
        match self {
            Shared::Own => "owner",
            Shared::By { level, .. } => level.as_str(),
        }
    }

    /// What a card and a list of names say after the title or the id.
    pub(crate) fn said(&self) -> String {
        match self {
            Shared::Own => "your shared app".to_string(),
            Shared::By { owner, .. } => format!("shared by {}", owner.replace('"', "'")),
        }
    }

    /// The app in a list or a reading. Its title and its owner's name are words of others, so
    /// this goes into the app's part of an answer.
    pub(super) fn fields(&self, page: &PageRow) -> Map<String, Value> {
        let owner = match self {
            Shared::Own => "you",
            Shared::By { owner, .. } => owner,
        };
        let title = one_line(&page.title, MAX_TITLE_CHARS);
        Map::from_iter([
            ("app".to_string(), json!(page.page_id)),
            ("title".to_string(), json!(title)),
            ("shared".to_string(), json!(true)),
            ("owner".to_string(), json!(owner)),
            ("level".to_string(), json!(self.level())),
        ])
    }
}

// ---- which apps (TA-R100 to TA-R102) --------------------------------------------------------

pub(crate) fn by(store: &SqliteWorkflowStore, page: &PageRow, level: Level) -> Shared {
    let owner = one_line(&store.shown_name(&page.owner_user_id), MAX_OWNER_CHARS);
    Shared::By {
        owner: if owner.is_empty() {
            "a colleague".to_string()
        } else {
            owner
        },
        level,
    }
}

fn caller(person: &str) -> Caller<'_> {
    Caller {
        user_id: person,
        app_key: false,
    }
}

/// The shared apps of the run's person, newest first.
pub(super) fn all(
    store: &SqliteWorkflowStore,
    place: &Place,
) -> Result<Vec<(PageRow, Shared)>, String> {
    let others = store
        .list_shared_apps(&caller(&place.owner), None, ALL_SHARED)
        .map_err(|_| unavailable())?;
    let own = store
        .list_own_placed_apps(&place.owner)
        .map_err(|_| unavailable())?;
    let mut all: Vec<(PageRow, Shared)> = others
        .into_iter()
        .map(|(page, level)| {
            let shared = by(store, &page, level);
            (page, shared)
        })
        .chain(own.into_iter().map(|page| (page, Shared::Own)))
        .collect();
    all.sort_by_key(|(page, _)| std::cmp::Reverse(page.seq));
    Ok(all)
}

/// The app that the folder `name` of this workspace is linked to (it moved out of it, or a copy
/// was taken into it), if the person may still see it.
fn linked_from(
    store: &SqliteWorkflowStore,
    place: &Place,
    name: &str,
) -> Result<Option<(PageRow, Option<Shared>)>, String> {
    let linked = |folder: &str| {
        store
            .linked_app(&place.space_id, folder)
            .map_err(|_| unavailable())
    };
    // By the folder, or by a file in it.
    let parent = name.rsplit_once('/').map(|(folder, _)| folder);
    let found = match linked(name)? {
        Some(app) => Some((app.link, "")),
        None => match parent {
            Some(folder) => linked(folder)?.map(|app| (app.link, &name[folder.len()..])),
            None => None,
        },
    };
    if let Some((link, rest)) = found {
        let access = page_share::page_access(store, &caller(&place.owner), &link.page_id)
            .map_err(|_| unavailable())?;
        let (page, level) = match access {
            Some(Access::Owner(page)) => (page, None),
            Some(Access::Viewer(page, Some(level))) => (page, Some(level)),
            _ => return Ok(None),
        };
        // Not by a name that is another file in that folder.
        let file = page.path.rsplit_once('/').map_or("", |(_, file)| file);
        if !rest.is_empty() && &rest[1..] != file {
            return Ok(None);
        }
        let placed = store
            .is_app_place(&page.space_id)
            .map_err(|_| unavailable())?;
        let shared = placed.then(|| match level {
            Some(level) => by(store, &page, level),
            None => Shared::Own,
        });
        return Ok(Some((page, shared)));
    }
    Ok(None)
}

/// The one text for a wrong name, an app without a level and one whose level went away.
pub(crate) const NO_SUCH_APP: &str =
    "there is no app of that name; call use_app with nothing to list them";

fn not_found() -> Answer {
    refused("app_not_found", NO_SUCH_APP).into()
}

/// Finds an app: among the workspace's by folder, the path of its `page.json` or its page id,
/// then by the folder that a moved app left here, then among the shared ones by page id, and last
/// by title among all of them (TA-R102).
pub(super) fn find(
    store: &SqliteWorkflowStore,
    place: &Place,
    name: &str,
) -> Result<(PageRow, Option<Shared>), Answer> {
    let mut own = apps(store, place)?;
    let path = plain_path(name);
    let at = own
        .iter()
        .position(|a| folder(a) == path)
        .or_else(|| own.iter().position(|a| a.path == path))
        .or_else(|| own.iter().position(|a| a.page_id == name));
    if let Some(at) = at {
        return Ok((own.swap_remove(at), None));
    }
    if let Some(linked) = linked_from(store, place, path)? {
        return Ok(linked);
    }
    let mut shared = all(store, place)?;
    if let Some(at) = shared.iter().position(|(page, _)| page.page_id == name) {
        let (page, how) = shared.swap_remove(at);
        return Ok((page, Some(how)));
    }
    let title = name.to_lowercase();
    let mut same: Vec<(PageRow, Option<Shared>)> = own
        .into_iter()
        .map(|page| (page, None))
        .chain(shared.into_iter().map(|(page, how)| (page, Some(how))))
        .filter(|(page, _)| page.title.to_lowercase() == title)
        .collect();
    match same.len() {
        0 => Err(not_found()),
        1 => Ok(same.remove(0)),
        _ => Err(unclear(&same)),
    }
}

/// Two apps with one title: what to call each.
fn unclear(same: &[(PageRow, Option<Shared>)]) -> Answer {
    let names: Vec<String> = same
        .iter()
        .map(|(page, shared)| match shared {
            None => folder(page).to_string(),
            Some(shared) => format!("{} ({})", page.page_id, shared.said()),
        })
        .collect();
    let how = if same.iter().all(|(_, shared)| shared.is_none()) {
        "name one by its folder"
    } else {
        "name one by its folder, or a shared one by the id before its brackets"
    };
    let of_others = same
        .iter()
        .any(|(_, shared)| matches!(shared, Some(Shared::By { .. })));
    // Whoever wrote the apps named the folders, and whoever shares them named themselves.
    Answer {
        ours: refused(
            "app_unclear",
            format_args!("more than one app has that title, {how}"),
        ),
        app: one_line(&names.join(", "), 1000),
        failed: true,
        words: of_others.then_some(Cause::AppWords(None)),
    }
}

/// [`find`], with the published version. A fault after the app was found carries its words.
pub(crate) fn open(
    store: &SqliteWorkflowStore,
    place: &Place,
    name: &str,
) -> Result<Published, Answer> {
    let (page, shared) = find(store, place, name)?;
    let words = shared.as_ref().map(|_| words_of(&page.page_id));
    let mut app = published(store, page).map_err(|ours| Answer {
        words,
        ..Answer::refusal(ours)
    })?;
    app.shared = shared;
    Ok(app)
}

/// The list: the workspace's apps, then the shared ones, [`MAX_LISTED`] in all (TA-R101).
pub(super) fn list(own: &[PageRow], shared: &[(PageRow, Shared)]) -> Answer {
    if shared.is_empty() {
        return answer::list(own);
    }
    let mut named: Vec<Value> = own
        .iter()
        .take(MAX_LISTED)
        .map(|a| json!({ "app": folder(a), "title": a.title }))
        .collect();
    let shown = &shared[..shared.len().min(MAX_LISTED - named.len())];
    named.extend(
        shown
            .iter()
            .map(|(page, how)| Value::Object(how.fields(page))),
    );
    let total = own.len() + shared.len();
    let mut ours = if total > MAX_LISTED {
        format!("There are {total} apps; these are the first {MAX_LISTED}.")
    } else {
        "The apps you can use.".to_string()
    };
    ours.push_str(
        " Those of this workspace come first, then the shared apps, newest first in each. Call \
         use_app with `app` to read one. A shared app's `level` says what you may do: look: read \
         and ask. use, change: also press.",
    );
    let of_others = shown
        .iter()
        .any(|(_, how)| matches!(how, Shared::By { .. }));
    Answer {
        words: of_others.then_some(Cause::AppWords(None)),
        ..Answer::of(ours, json!({ "apps": named }).to_string())
    }
}

// ---- may the person (TA-R105, TA-R107) ------------------------------------------------------

fn no_such_app() -> Reply {
    Reply::error(404, "NotFound", "app_not_found", NO_SUCH_APP)
}

/// The person's gate for the app now. Who has no level any more is told what a wrong name is
/// told.
fn level_now(
    store: &SqliteWorkflowStore,
    person: &str,
    page: &PageRow,
    need: Level,
) -> Result<MayPress, Reply> {
    may_press(store, page, person, need, |p| p.kind == "app").map_err(|reply| {
        match reply.error_code() {
            Some("page_not_found" | "owner_only") => no_such_app(),
            _ => reply,
        }
    })
}

/// Before any card.
pub(super) fn may_press_it(
    store: &SqliteWorkflowStore,
    place: &Place,
    page: &PageRow,
) -> Result<(), Answer> {
    level_now(store, &place.owner, page, Level::Use)
        .map(drop)
        .map_err(|reply| super::reply_fault(&reply).into())
}

/// Before the stored answer of a call that was already made: a press needed "use" (TA-R107).
pub(super) fn may_repeat(
    store: &SqliteWorkflowStore,
    place: &Place,
    row: &CallRow,
) -> Result<(), String> {
    let allowed = match row.page_id.as_deref() {
        Some(page_id) => let_in(store, page_id, &place.owner, Level::Use).map(drop),
        None => Err(no_such_app()),
    };
    allowed.map_err(|reply| {
        let fault = match reply.error_code() {
            Some("page_not_found" | "owner_only") => no_such_app(),
            _ => reply,
        };
        let fault = super::reply_fault(&fault);
        // The first call may have reached the app.
        if row.session_id.is_some() {
            format!("{fault}; {}", answer::MAY_HAVE_SAVED)
        } else {
            not_pressed(fault)
        }
    })
}

/// Who asks, apart from the call, so that a task of its own can hold it.
pub(crate) struct Asker {
    session_id: String,
    run_id: String,
    place: Place,
}

impl Asker {
    pub(crate) fn new(call: &Call<'_>, place: &Place) -> Self {
        Asker {
            session_id: call.session_id.to_string(),
            run_id: call.run_id.to_string(),
            place: place.clone(),
        }
    }
}

/// What is asked again after any wait, in this order (TA-R107): the run goes on (in its own
/// machine, never the app's), the person still has the level, and the app is the checked version
/// in the checked place.
pub(crate) fn check_again(
    store: &SqliteWorkflowStore,
    asker: &Asker,
    app: &Published,
    need: Level,
) -> Result<MayPress, Reply> {
    own_machine(
        store,
        &asker.session_id,
        &asker.run_id,
        &asker.place.space_id,
    )?;
    let may = level_now(store, &asker.place.owner, &app.page, need)?;
    match store.get_page_any_owner(&app.page.page_id) {
        Ok(Some(now))
            if now.current_version == app.page.current_version
                && now.space_id == app.page.space_id =>
        {
            Ok(may)
        }
        Ok(Some(_)) => Err(Reply::error(
            409,
            "FailedPrecondition",
            "app_changed",
            "the app was published again since VAM checked this call, call again",
        )),
        Ok(None) => Err(no_such_app()),
        Err(_) => Err(app_call::storage_unavailable()),
    }
}

// ---- the app's place: its line and its machine (TA-R104, TA-R105, TA-R108) ------------------

/// Why a call got no machine.
pub(super) enum NoMachine {
    Busy(Busy),
    No(Reply),
}

impl From<Reply> for NoMachine {
    fn from(reply: Reply) -> Self {
        NoMachine::No(reply)
    }
}

/// The app's machine, in the call's turn.
pub(super) struct There {
    pub(super) turn: Turn,
    pub(super) target: Target,
    pub(super) may: MayPress,
}

/// Where no manager runs, no machine can be started.
pub(super) fn no_manager() -> Reply {
    Reply::error(
        503,
        "Unavailable",
        "machine_unavailable",
        "the app's machine could not be started",
    )
}

/// Waits in the line of the app's place as the person, then starts its machine if it sleeps,
/// under `cap` places of the node. The run and the person are asked at the turn and again after
/// the start. Runs in a task of its own: a start that is dropped half way leaves a session that
/// never boots.
pub(super) async fn there(
    store: &Arc<SqliteWorkflowStore>,
    manager: &SessionManager,
    asker: &Asker,
    app: &Published,
    need: Level,
    cap: usize,
    label: String,
) -> Result<There, NoMachine> {
    let space = &app.page.space_id;
    let began = tokio::time::Instant::now();
    let turn = tokio::select! {
        turn = queues().place_turn(space, Some(&asker.place.owner), began) => {
            turn.map_err(NoMachine::Busy)?
        }
        () = ask::run_ended(store, &asker.session_id) => return Err(run_has_ended().into()),
    };
    let may = check_again(store, asker, app, need)?;
    let layout = super::layout();
    // The app may have been passed on while this waited (team-apps TA-R201): the data and the
    // machine are those of the owner of now.
    let mut page = app.page.clone();
    page.owner_user_id.clone_from(&may.owner);
    data_before_a_start(store, &layout, &page, &app.manifest).await?;
    let target = ensure_session_for(&SessionNeed {
        store,
        manager,
        space_id: space,
        owner: &may.owner,
        agent: &may.agent,
        label,
        cap,
    })
    .await
    .map_err(|reply| match reply.error_code() {
        // A full node is no news to an agent about the app (TA-R104).
        Some("node_full") => Reply::error(
            503,
            "Unavailable",
            "machine_unavailable",
            "this node is running its most sessions, try again soon",
        )
        .retry_after(RETRY_AFTER_SECS),
        _ => reply,
    })?;
    // The start was a wait too.
    let may = check_again(store, asker, app, need)?;
    page.owner_user_id.clone_from(&may.owner);
    data_in_the_session(store, &layout, &page, &app.manifest, &target.session_id)?;
    Ok(There { turn, target, may })
}

/// Presses in the app's own place, like a press of the person (TA-R105), and ends the row
/// `call_id`. The whole press runs in a task of its own, so a dropped call leaves neither half a
/// machine nor an open row, and a stopped run does not end a press that already runs. Gives the
/// answer of a press that was refused.
pub(super) async fn press(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    press: CheckedPress,
    call_id: &str,
) -> Option<Reply> {
    // Asked again at the press, before anything is counted or a machine started (TA-R173).
    if press.app.manifest.approvers_only(&press.button) {
        let reply = app_call::approvers_only(app_call::PERSON_MUST_PRESS);
        return Some(refuse(store, call_id, reply));
    }
    // One count with the person's own presses in the app (TA-R108).
    let counted = check_rate(
        app_call::rate_limiter(),
        &place.owner,
        &press.app.page.page_id,
        Instant::now(),
    );
    if let Err(reply) = counted {
        return Some(refuse(store, call_id, too_many_presses(reply)));
    }
    let Some((store, manager)) = store.machines() else {
        return Some(refuse(store, call_id, no_manager()));
    };
    let asker = Asker::new(call, place);
    let call_id = call_id.to_string();
    let task = tokio::spawn(async move {
        let guard = RowGuard {
            store: &store,
            call_id,
        };
        press_there(&store, &manager, &asker, press, &guard.call_id).await
    });
    task.await.unwrap_or_else(|e| {
        tracing::error!("a press of a shared app stopped unexpectedly: {e}");
        None
    })
}

async fn press_there(
    store: &Arc<SqliteWorkflowStore>,
    manager: &SessionManager,
    asker: &Asker,
    press: CheckedPress,
    call_id: &str,
) -> Option<Reply> {
    let got = there(
        store,
        manager,
        asker,
        &press.app,
        Level::Use,
        SESSION_CAP,
        format!("app-call-{call_id}"),
    )
    .await;
    let There { turn, target, may } = match got {
        Ok(there) => there,
        Err(why) => {
            let reply = match why {
                NoMachine::Busy(busy) => busy_reply(busy),
                NoMachine::No(reply) => reply,
            };
            return Some(refuse(store, call_id, reply));
        }
    };
    let mut page = press.app.page;
    page.owner_user_id.clone_from(&may.owner);
    let ctx = CallContext {
        call_id: call_id.to_string(),
        space_id: page.space_id.clone(),
        owner: may.owner,
        caller: may.caller,
        agent: may.agent,
        manifest: press.app.manifest,
        action: press.button,
        input: press.input,
        at: press.at,
        started: Instant::now(),
        by: PressedBy::Agent {
            name: agent_name(store, &asker.place),
        },
        page,
    };
    let reply = forward(store, &ctx, &target).await;
    drop(turn);
    unsent(reply)
}

/// The turn and the machine for a question, which any level may ask (TA-R104): started if it
/// sleeps, under the limits of an open. The error is what the agent is told.
pub(super) async fn for_question(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: &Published,
) -> Result<(Turn, Target), String> {
    let fault = |reply: &Reply| not_changed(super::reply_fault(reply));
    let Some((store, manager)) = store.machines() else {
        return Err(fault(&no_manager()));
    };
    let (asker, app) = (Asker::new(call, place), app.clone());
    // Dropped with the call, this goes on until the machine is up, and then gives the turn back.
    let task = tokio::spawn(async move {
        let label = crate::spaces::mint_id("app-ask-");
        let got = there(&store, &manager, &asker, &app, Level::Look, OPEN_CAP, label).await?;
        // Nothing is saved after a look, also not what an earlier request left open.
        store.app_data.take_back(&got.target.session_id);
        Ok((got.turn, got.target))
    });
    match task.await {
        Ok(Ok(got)) => Ok(got),
        Ok(Err(NoMachine::Busy(_))) => Err(ask::busy()),
        Ok(Err(NoMachine::No(reply))) => Err(fault(&reply)),
        Err(e) => {
            tracing::error!("a question of a shared app stopped unexpectedly: {e}");
            Err(not_changed(unavailable()))
        }
    }
}

/// The machine of the app's place, if it is awake.
fn awake(store: &SqliteWorkflowStore, space_id: &str) -> Option<Target> {
    let live = store.live_session_on_workspace(space_id).ok()??;
    let up = live.origin == "app" && live.state == ObservedState::Running;
    up.then_some(Target {
        session_id: live.session_id,
        vm_id: live.vm_id,
        cold_start: false,
    })
}

/// The tables of a shared app for a reading, when its machine is awake; a reading starts none
/// (TA-R103). `None` for an app without a data folder.
pub(super) async fn tables(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: &Published,
) -> Option<Result<Tables, &'static str>> {
    app.manifest.data_folder.as_ref()?;
    let space = &app.page.space_id;
    if awake(store, space).is_none() {
        return Some(Err(ASLEEP));
    }
    let asker = Asker::new(call, place);
    let started = Instant::now();
    let listed = async {
        let began = tokio::time::Instant::now();
        let _turn = queues()
            .place_turn(space, Some(&place.owner), began)
            .await
            .map_err(|_| ask::TABLES_BUSY)?;
        // The reading says why, once this is back.
        check_again(store, &asker, app, Level::Look).map_err(|_| ASLEEP)?;
        let target = awake(store, space).ok_or(ASLEEP)?;
        store.app_data.take_back(&target.session_id);
        ask::list_tables(store, &target, app, started).await
    };
    Some(ask::within_the_tables_wait(listed).await)
}

// ---- other people's words (TA-R109, TA-R111) ------------------------------------------------

/// The mark for the words of one app in its own place.
pub(super) fn words_of(page_id: &str) -> Cause {
    Cause::AppWords(Some(AppRef::of(page_id)))
}

/// Marks the chat for `words` before anything that holds them is answered, pressed or asked.
pub(super) fn mark(
    store: &SqliteWorkflowStore,
    session_id: &str,
    words: Option<Cause>,
) -> Result<(), String> {
    let Some(cause) = words else { return Ok(()) };
    crate::whose_words::pause_for_outside_words(store, session_id, cause).map_err(|e| {
        tracing::error!("the words of a shared app were not marked: {e}");
        unavailable()
    })
}

/// Whether nothing but words of this very app, or of no one app, speaks against the chat: then
/// its free buttons stay free.
pub(super) fn only_its_words(words: &Verdict, page_id: &str) -> bool {
    match words {
        Verdict::Paused(Cause::AppWords(None)) => true,
        Verdict::Paused(Cause::AppWords(Some(app))) => *app == AppRef::of(page_id),
        _ => false,
    }
}

impl Published {
    /// The words that an answer about this app may hold.
    pub(crate) fn words(&self) -> Option<Cause> {
        self.shared.as_ref().map(|_| words_of(&self.page.page_id))
    }

    /// The page id of a shared app, which a yes is held for.
    fn shared_page(&self) -> Option<&str> {
        self.shared.as_ref().map(|_| self.page.page_id.as_str())
    }
}

impl Cleared {
    fn app(&self) -> Option<&Published> {
        match self {
            Cleared::Read(app, _) | Cleared::Copy(app) => Some(app),
            Cleared::Press(press) => Some(&press.app),
            Cleared::Ask(question) => Some(&question.app),
            Cleared::Fault(_) | Cleared::List | Cleared::Repeat => None,
        }
    }

    /// The words to mark before this call runs. A list is marked once it is made.
    pub(super) fn words(&self) -> Option<Cause> {
        match self {
            Cleared::Fault(fault) => fault.words,
            _ => self.app().and_then(Published::words),
        }
    }

    pub(super) fn shared_page(&self) -> Option<&str> {
        self.app().and_then(Published::shared_page)
    }
}

// ---- the card's app (TA-R112) ---------------------------------------------------------------

/// Keeps which shared app a card is about, so that its yes holds for that one alone. Without it
/// the yes doesn't count and the person is asked again.
pub(crate) fn keep_card_app(store: &SqliteWorkflowStore, request_id: &str, cleared: &Cleared) {
    let Some(page_id) = cleared.shared_page() else {
        return;
    };
    let kept = store.connection.lock().ok().map(|conn| {
        conn.execute(
            "UPDATE hitl_pending SET app_page_id = ?2 WHERE request_id = ?1",
            params![request_id, page_id],
        )
    });
    if !matches!(kept, Some(Ok(1))) {
        tracing::warn!("the app of card {request_id} was not kept");
    }
}

/// The last card of this call that got a yes: its text, when it was made and its shared app.
pub(super) fn last_yes(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args_digest: &str,
) -> Option<(String, i64, Option<String>)> {
    let conn = store.connection.lock().ok()?;
    conn.query_row(
        "SELECT approval_message, created_at, app_page_id FROM approvals
         WHERE run_id = ?1 AND tool_name = ?2 AND args_digest = ?3
           AND decision = 'APPROVED'
         ORDER BY created_at DESC, rowid DESC LIMIT 1",
        params![run_id, super::TOOL, args_digest],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .ok()
    .flatten()
}
