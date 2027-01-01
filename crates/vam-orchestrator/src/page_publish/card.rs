//! The card of a publish to a shared app, and what its yes is for (team-apps TA-R135 to TA-R137,
//! TA-R145). The security gate calls this for kind `app` from a linked folder alone; every other
//! publish goes the way it went.
//!
//! [`of_call`] says whether a call is such a publish, [`decide`] checks it and either shows the
//! card or takes the yes. The yes is kept as a [`PublishPlan`] with the card's row, and holds for
//! that app, base, title, save and number of people or fewer. The publish reads the plan's save,
//! not the newest one. A lookup that fails refuses: it never falls back to a private publish.
//!
//! Only the owner changes who may press a button that is for approvers in the newest version
//! (TA-R137). The plan keeps the buttons the publish would open, and the publish asks again who
//! the owner is, at each wait and in the commit.

use std::collections::HashMap;
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use vam_spec::app_files::Mark;

use super::{newest_save, parse_args, read_with, small_app_job, source_of, Args, BEING_MADE, TOOL};
use crate::app_place::LinkedApp;
use crate::page_share::{Level, Reach};
use crate::pages::PageRow;
use crate::tool_failure::ToolFailure;
use crate::use_app::card::one_line;
use crate::use_app::refused;
use crate::use_app::shared::{self, NO_SUCH_APP};
use crate::workflow::SqliteWorkflowStore;

/// Why the card is locked: there is no "Always" and nothing to change on it.
const LOCKED: &str = "Publishing a shared app asks every time.";
/// How long the gate waits for the saved files of the app.
const READ_WAIT: Duration = Duration::from_secs(5);
const MAX_TITLE: usize = 200;
const MAX_NAME: usize = 80;
/// More publishes than wait between their yes and their run.
const MAX_CLEARED: usize = 512;

const FROM_A_JOB: &str = "page_refused: publish it from the chat, after you applied the job";
const NOT_ITS_APP_FILE: &str = "page_refused: a shared app is published from its app.blocks";
pub(super) const CHANGED: &str =
    "page_refused: the app is not as it was when the person was asked, publish again";
pub(super) const SAVE_GONE: &str =
    "page_refused: the files the person was asked about are gone, publish again";

/// The saved files that a yes is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Save {
    pub session_id: String,
    pub round: u32,
    /// The commit's manifest hash, or its image token.
    pub hash: String,
}

/// What the card showed. The owner of the app is not in it: that is read at each step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PublishPlan {
    pub page_id: String,
    /// The version the folder was made from, which was the newest.
    pub base: i64,
    /// The app's title when the person was asked.
    pub app_title: String,
    /// The title the call gives it.
    pub title: String,
    pub people: Reach,
    pub save: Save,
    /// The buttons for approvers in `base` that the publish would open or take away.
    #[serde(default)]
    pub opens: Vec<String>,
}

/// A publish from a linked folder.
pub(crate) struct Linked {
    /// Whom the run publishes as.
    person: String,
    space_id: String,
    args: Args,
    app: LinkedApp,
}

/// What a checked publish does next.
pub(crate) enum Next {
    /// The person said yes to this.
    Go(PublishPlan),
    Ask {
        message: String,
        locked_reason: &'static str,
        plan: PublishPlan,
    },
}

fn unread() -> ToolFailure {
    ToolFailure::fault("page_not_saved: the publish could not be checked")
}

/// The publish to a shared app that these arguments ask for, `None` for every other publish and
/// for arguments the tool itself refuses. `said_yes`: an approval of this exact call lets it
/// through; one that was given for a shared app never publishes anything else.
pub(crate) fn of_call(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    args_digest: &str,
    args: Option<&prost_types::Struct>,
    said_yes: bool,
) -> Option<Result<Linked, ToolFailure>> {
    if run_id.trim().is_empty() {
        return None;
    }
    let args = parse_args(args?).ok()?;
    let found = find(store, session_id, run_id, &args);
    match found {
        Ok(Some((person, space_id, app))) => Some(Ok(Linked {
            person,
            space_id,
            args,
            app,
        })),
        Ok(None) => {
            if !said_yes {
                return None;
            }
            match last_yes(store, run_id, args_digest) {
                Ok(None) => None,
                // The app was deleted since: the yes was not for an app of this folder's own.
                Ok(Some(_)) => Some(Err(ToolFailure::refused(CHANGED))),
                Err(failure) => Some(Err(failure)),
            }
        }
        Err(failure) => Some(Err(failure)),
    }
}

fn find(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    args: &Args,
) -> Result<Option<(String, String, LinkedApp)>, ToolFailure> {
    if args.kind != "app" {
        return Ok(None);
    }
    let Some((folder, _)) = args.path.rsplit_once('/') else {
        return Ok(None);
    };
    let ctx = super::run_context(store, session_id, run_id).map_err(|_| unread())?;
    let linked = store
        .linked_app(&ctx.space_id, folder)
        .map_err(|_| unread())?;
    Ok(linked.map(|app| (ctx.owner, ctx.space_id, app)))
}

/// Checks the publish before any card (TA-R135, TA-R136, TA-R145), then shows the card or, with
/// `said_yes`, takes the yes if what it was given to still holds (TA-R137).
pub(crate) fn decide(
    store: &SqliteWorkflowStore,
    linked: &Linked,
    session_id: &str,
    run_id: &str,
    args_digest: &str,
    said_yes: bool,
) -> Result<Next, ToolFailure> {
    let page = checked(store, linked)?;
    let people = store.reach_of_app(&page.page_id).map_err(|_| unread())?;
    let now = |save: Save, opens: Vec<String>| PublishPlan {
        page_id: page.page_id.clone(),
        base: linked.app.link.base_version,
        app_title: page.title.clone(),
        title: linked.args.title.clone(),
        people,
        save,
        opens,
    };
    let layout = crate::use_app::layout();
    if said_yes {
        // A yes without a readable plan counts for nothing: the person is asked again.
        if let Some(plan) = last_yes(store, run_id, args_digest)?.flatten() {
            // Fewer people need no new card.
            let held = PublishPlan {
                people: people.max(plan.people),
                ..now(plan.save.clone(), plan.opens.clone())
            };
            if held != plan {
                return Err(ToolFailure::refused(CHANGED));
            }
            let buttons = readable(store, &layout, linked, &plan.save)
                .map_err(|_| ToolFailure::refused(SAVE_GONE))?;
            let (opens, _) = opened(store, &layout, linked, &page, buttons.as_deref())?;
            if opens != plan.opens {
                return Err(ToolFailure::refused(CHANGED));
            }
            return Ok(Next::Go(plan));
        }
    }
    let commit = newest_save(
        store,
        &layout,
        &linked.space_id,
        session_id,
        run_id,
        &linked.args.path,
    )
    .map_err(|e| ToolFailure::refused(e.text()))?;
    let save = Save {
        session_id: commit.session_id,
        round: commit.round,
        hash: commit.manifest_hash,
    };
    let buttons = readable(store, &layout, linked, &save).map_err(ToolFailure::refused)?;
    let (opens, loosened) = opened(store, &layout, linked, &page, buttons.as_deref())?;
    let plan = now(save, opens);
    Ok(Next::Ask {
        message: message(store, linked, &page, &plan, &loosened),
        locked_reason: LOCKED,
        plan,
    })
}

/// The app, if this person may publish this folder to it now.
fn checked(store: &SqliteWorkflowStore, linked: &Linked) -> Result<PageRow, ToolFailure> {
    let LinkedApp {
        link, being_made, ..
    } = &linked.app;
    if *being_made {
        return Err(ToolFailure::refused(BEING_MADE));
    }
    let page = crate::app_call::let_in(store, &link.page_id, &linked.person, Level::Change)
        .map_err(|reply| no_level(&reply).map_or_else(unread, ToolFailure::refused))?;
    // A background job works in a copy of a workspace.
    if link.space_id != linked.space_id
        || crate::background::main_space_of_copy(store, &linked.space_id).is_some()
    {
        return Err(ToolFailure::refused(FROM_A_JOB));
    }
    if link.base_version != page.current_version {
        return Err(ToolFailure::refused(not_the_newest(
            store,
            &page,
            link.base_version,
        )));
    }
    if !vam_spec::small_app::is_small_app(&linked.args.path) {
        return Err(ToolFailure::refused(NOT_ITS_APP_FILE));
    }
    Ok(page)
}

/// The words for a person who may not publish to the app (TA-R135); `None` for another failure.
pub(super) fn no_level(reply: &crate::page_calls::Reply) -> Option<String> {
    match reply.error_code() {
        Some("level_too_low") => Some(refused(
            "level_too_low",
            "your level on this app does not let you publish to it; that takes \"change\"",
        )),
        Some("page_not_found" | "owner_only") => Some(refused("app_not_found", NO_SUCH_APP)),
        _ => None,
    }
}

/// TA-R136's words, with the name of who published when VAM knows it.
pub(super) fn not_the_newest(store: &SqliteWorkflowStore, page: &PageRow, base: i64) -> String {
    let publisher = store
        .get_page_version(&page.page_id, page.current_version)
        .ok()
        .flatten()
        .and_then(|version| version.published_by)
        .map(|person| one_line(&store.shown_name(&person), MAX_NAME))
        .filter(|name| !name.is_empty());
    let by = publisher.map_or(String::new(), |name| format!(" by {name}"));
    format!(
        "page_refused: version {} was published{by} since you took your copy (version {base}). \
         Take a new copy with use_app and make your change there. Your folder stays as it is",
        page.current_version
    )
}

/// The buttons of the saved files by name, and whether each is for approvers.
type Buttons = Vec<(String, bool)>;

/// The buttons that are for approvers in the newest version and would not be with `buttons`: all
/// of them by name, and those that are still there, which anyone who may press can then press.
/// Only the owner may publish that (TA-R137). `buttons` is `None` for files that the reader
/// refuses, which the publish refuses too.
fn opened(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    linked: &Linked,
    page: &PageRow,
    buttons: Option<&[(String, bool)]>,
) -> Result<(Vec<String>, Vec<String>), ToolFailure> {
    let Some(buttons) = buttons else {
        return Ok(Default::default());
    };
    let newest = store
        .get_page_version(&page.page_id, page.current_version)
        .map_err(|_| unread())?
        .ok_or_else(unread)?;
    let newest = crate::app_call::read_pinned_manifest(layout, page, &newest.manifest_hash)
        .map_err(|_| unread())?;
    let mut opens = Vec::new();
    let mut loosened = Vec::new();
    for name in newest.approvers_only_buttons() {
        match buttons.iter().find(|(button, _)| button == name) {
            Some((_, true)) => continue,
            Some((_, false)) => loosened.push(name.to_string()),
            None => {}
        }
        opens.push(name.to_string());
    }
    if !opens.is_empty() && linked.person != page.owner_user_id {
        return Err(ToolFailure::refused(only_the_owner(&opens)));
    }
    Ok((opens, loosened))
}

/// The words for someone who is not the owner and would open `buttons` (TA-R137).
pub(super) fn only_the_owner(buttons: &[String]) -> String {
    format!(
        "page_refused: only the owner can change who may press this: {}",
        one_line(&buttons.join(", "), MAX_TITLE)
    )
}

/// Reads the app's files of `save`, off the runtime and for at most [`READ_WAIT`]: the gate is
/// not async, and a microVM's save is read in one.
fn readable(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    linked: &Linked,
    save: &Save,
) -> Result<Option<Buttons>, String> {
    const NOT_READ: &str = "page_not_saved: the saved files could not be read";
    let source = source_of(
        store,
        layout,
        &linked.space_id,
        &save.session_id,
        save.round,
        &save.hash,
    )
    .map_err(|e| e.text().to_string())?;
    let (send, done) = mpsc::sync_channel(1);
    let (layout, path) = (layout.clone(), linked.args.path.clone());
    std::thread::Builder::new()
        .name("publish-card".into())
        .spawn(move || {
            let read = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| NOT_READ.to_string())
                .and_then(|runtime| {
                    let job = small_app_job(&path);
                    runtime
                        .block_on(read_with(&layout, source, &path, job))
                        .map(|read| {
                            let app = read.value.app.ok()?;
                            let buttons = app.actions.into_iter();
                            Some(
                                buttons
                                    .map(|a| (a.name, a.mark == Mark::Approvers))
                                    .collect(),
                            )
                        })
                        .map_err(|e| e.text().to_string())
                });
            let _ = send.send(read);
        })
        .map_err(|_| NOT_READ.to_string())?;
    let wait = || done.recv_timeout(READ_WAIT);
    let read = match tokio::runtime::Handle::try_current() {
        Ok(_) => crate::app_call::off_the_runtime(wait),
        Err(_) => wait(),
    };
    read.unwrap_or_else(|_| Err(NOT_READ.to_string()))
}

fn message(
    store: &SqliteWorkflowStore,
    linked: &Linked,
    page: &PageRow,
    plan: &PublishPlan,
    loosened: &[String],
) -> String {
    let whose = if page.owner_user_id == linked.person {
        shared::Shared::Own
    } else {
        shared::by(store, page, Level::Change)
    };
    let quoted = |title: &str| one_line(title, MAX_TITLE).replace('"', "'");
    let mut lines = vec![
        format!(
            "Publish a new version of \"{}\" ({})",
            quoted(&page.title),
            whose.said()
        ),
        match plan.people {
            Reach::Company => "For everyone in your company".to_string(),
            Reach::People(0) => "Only you have it".to_string(),
            Reach::People(1) => "For 1 person".to_string(),
            Reach::People(n) => format!("For {n} people"),
        },
        format!("Made from version {}", plan.base),
    ];
    if plan.title != page.title {
        lines.push(format!("New title: \"{}\"", quoted(&plan.title)));
    }
    if !loosened.is_empty() {
        lines.push(now_pressable(loosened));
    }
    lines.join("\n")
}

/// Every name, never cut: the owner's yes opens them all (TA-R137). An app's limits bound it.
fn now_pressable(loosened: &[String]) -> String {
    format!(
        "Anyone who may press can now press: {}",
        one_line(&loosened.join(", "), usize::MAX)
    )
}

/// Keeps what a card showed with its row. Without it the yes counts for nothing.
pub(crate) fn keep_plan(store: &SqliteWorkflowStore, request_id: &str, plan: &PublishPlan) {
    let kept = serde_json::to_string(plan).ok().and_then(|plan| {
        let conn = store.connection.lock().ok()?;
        conn.execute(
            "UPDATE hitl_pending SET publish_plan = ?2 WHERE request_id = ?1",
            params![request_id, plan],
        )
        .ok()
    });
    if kept != Some(1) {
        tracing::warn!("what card {request_id} showed was not kept");
    }
}

/// What the last card of this call that got a yes showed: `None` without such a card or when it
/// was no publish to a shared app, `Some(None)` when what it showed can't be read.
fn last_yes(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args_digest: &str,
) -> Result<Option<Option<PublishPlan>>, ToolFailure> {
    let conn = store.connection.lock().map_err(|_| unread())?;
    let plan: Option<Option<String>> = conn
        .query_row(
            "SELECT publish_plan FROM approvals
             WHERE run_id = ?1 AND tool_name = ?2 AND args_digest = ?3 AND decision = 'APPROVED'
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![run_id, TOOL, args_digest],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| unread())?;
    Ok(plan.flatten().map(|text| serde_json::from_str(&text).ok()))
}

/// The plans the gate let through and the tool has not run yet, by session and call id. In
/// memory: after a restart the agent is told to publish again.
#[derive(Default)]
pub(crate) struct Cleared(Mutex<HashMap<(String, String), PublishPlan>>);

impl Cleared {
    pub(crate) fn keep(&self, session_id: &str, call_id: &str, plan: PublishPlan) {
        if let Ok(mut kept) = self.0.lock() {
            if kept.len() >= MAX_CLEARED {
                kept.clear();
            }
            kept.insert((session_id.to_string(), call_id.to_string()), plan);
        }
    }

    /// The plan of this call, once. The publish to the app's place takes it (TA-R138).
    pub(crate) fn take(&self, session_id: &str, call_id: &str) -> Option<PublishPlan> {
        let key = (session_id.to_string(), call_id.to_string());
        self.0.lock().ok()?.remove(&key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_card_names_every_loosened_button() {
        let names: Vec<String> = (0..32).map(|i| format!("{i:_>40}")).collect();
        let line = now_pressable(&names);
        assert!(names.iter().all(|name| line.contains(name)), "{line}");
        assert!(!line.contains('…'), "{line}");
    }
}
