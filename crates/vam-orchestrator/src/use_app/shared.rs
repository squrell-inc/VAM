//! Shared apps (team-apps TA-R100 to TA-R112): an app in its own place on which the person has a
//! level, their own ones included. Which of them a name leads to, what the agent and the card
//! call them, and the mark that their words leave on a chat.
//!
//! The level is read from the store on every call by [`page_share::page_access`], the one gate,
//! and kept nowhere. An app without a level reads as one that doesn't exist.

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};

use super::answer::{self, Answer};
use super::card::one_line;
use super::{
    apps, folder, plain_path, published, refused, unavailable, Cleared, Place, Published,
    MAX_LISTED,
};
use crate::app_call::may_press;
use crate::page_share::{self, Access, Caller, Level};
use crate::pages::PageRow;
use crate::whose_words::{AppRef, Cause, Verdict};
use crate::workflow::SqliteWorkflowStore;

/// More shared apps than one node holds; the store asks for a limit.
const ALL_SHARED: usize = 10_000;
/// Longest name of an owner that is shown, in characters.
const MAX_OWNER_CHARS: usize = 80;
/// Longest title of a shared app that is shown, in characters.
const MAX_TITLE_CHARS: usize = 200;
/// Why a reading of a shared app lists no tables.
pub(super) const ASLEEP: &str = "the app's machine is asleep";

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
    pub(super) fn said(&self) -> String {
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

fn by(store: &SqliteWorkflowStore, page: &PageRow, level: Level) -> Shared {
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

/// The app that moved out of the folder `name` of this workspace, if the person may still see it.
fn moved_from(
    store: &SqliteWorkflowStore,
    place: &Place,
    name: &str,
) -> Result<Option<(PageRow, Option<Shared>)>, String> {
    let links = store
        .links_of_space(&place.space_id)
        .map_err(|_| unavailable())?;
    // The newest first: a folder may have been used again after its app was deleted.
    for link in links.into_iter().rev() {
        let Some(rest) = name.strip_prefix(&link.path) else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with('/') {
            continue;
        }
        let access = page_share::page_access(store, &caller(&place.owner), &link.page_id)
            .map_err(|_| unavailable())?;
        let (page, level) = match access {
            Some(Access::Owner(page)) => (page, None),
            Some(Access::Viewer(page, Some(level))) => (page, Some(level)),
            _ => continue,
        };
        // Not by a name that is another file in that folder.
        let file = page.path.rsplit_once('/').map_or("", |(_, file)| file);
        if !rest.is_empty() && &rest[1..] != file {
            continue;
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

fn not_found() -> Answer {
    refused(
        "app_not_found",
        "there is no app of that name; call use_app with nothing to list them",
    )
    .into()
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
    if let Some(moved) = moved_from(store, place, path)? {
        return Ok(moved);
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
pub(super) fn open(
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

// ---- may the person press (TA-R105) ---------------------------------------------------------

/// The person's gate for a press in the app's place. Who has no level any more is told what a
/// wrong name is told.
pub(super) fn may_press_it(
    store: &SqliteWorkflowStore,
    place: &Place,
    page: &PageRow,
) -> Result<(), Answer> {
    match may_press(store, page, &place.owner, Level::Use, |p| p.kind == "app") {
        Ok(_) => Ok(()),
        Err(reply) if reply.error_code() == Some("page_not_found") => Err(not_found()),
        Err(reply) => Err(super::reply_fault(&reply).into()),
    }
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
    pub(super) fn words(&self) -> Option<Cause> {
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
            Cleared::Read(app) => Some(app),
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
