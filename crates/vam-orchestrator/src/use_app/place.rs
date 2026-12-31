//! `use_app` at a place of an app with screens (full-apps FA-R396, FA-R397): the `at` argument,
//! and the reading of one screen.
//!
//! A reading with a place works like the person's open of the app (FA-R150 to FA-R156): one look
//! with the files of the published version, with the one prepare that it may ask for. It differs
//! in where it may run: for an app of the run's workspace only the machine of the agent's own
//! run, so it starts none; for a shared app the machine of the app's place, which it starts if it
//! sleeps (team-apps TA-R104, TA-R105, TA-R107). It is counted with the agent's presses.

use std::sync::Arc;
use std::time::Instant;

use prost_types::value::Kind;
use serde_json::{json, Value};
use vam_spec::app_place::{self, At};
use vam_spec::small_app::is_small_app;

use super::answer::{self, Answer};
use super::ask;
use super::card::one_line;
use super::press::{own_machine, rate_limiter, Call};
use super::shared::{self, Asker, NoMachine};
use super::{json_map, refused, unavailable, Place, Published};
use crate::app_call::{busy_reply, check_rate, may_press, OPEN_CAP};
use crate::app_open::{believed, look_in};
use crate::app_queue::{queues, HEAD_WAIT};
use crate::manager::SessionManager;
use crate::page_calls::Reply;
use crate::page_share::Level;
use crate::workflow::SqliteWorkflowStore;

/// The longest words of a wrong `at` that are said back.
const MAX_WRONG_CHARS: usize = 300;
/// Failures whose words are VAM's own. The words of any other one may come from the app or its
/// machine, and go into the app's part of the answer.
const VAMS_OWN: [&str; 12] = [
    "agent_not_runnable",
    "app_busy",
    "app_changed",
    "app_data_unavailable",
    "app_not_found",
    "level_too_low",
    "not_an_app",
    "owner_only",
    "page_not_found",
    "rate_limited",
    "run_ended",
    "storage_unavailable",
];

/// The `at` argument as it was sent: a screen and, if it takes any, its values.
pub(super) fn parse(given: Option<&Kind>) -> Result<Option<Value>, &'static str> {
    const SHAPE: &str = "`at` must be a map with a `screen` and, if it takes any, `values`";
    match given {
        None => Ok(None),
        Some(Kind::StructValue(map)) => {
            if map.fields.keys().any(|k| k != "screen" && k != "values") {
                return Err(SHAPE);
            }
            Ok(Some(Value::Object(json_map(map))))
        }
        Some(_) => Err(SHAPE),
    }
}

/// The place that `sent` names among the screens of the published version. For a shared app the
/// name of a wrong field is a word of its owner, so it goes into the app's part (TA-R109).
pub(super) fn check(app: &Published, sent: &Value) -> Result<At, Answer> {
    // An old app has no screens, whatever its `page.json` says.
    if !is_small_app(&app.page.path) || app_place::first(&app.manifest.value).is_none() {
        return Err(refused("input_invalid", "at: this app has no screens").into());
    }
    app_place::check(&app.manifest.value, sent).map_err(|wrong| {
        let words = one_line(&format!("{} {}", wrong.field, wrong.words), MAX_WRONG_CHARS);
        match app.shared {
            Some(_) => Answer {
                app: words,
                ..Answer::refusal(refused("input_invalid", "at is wrong"))
            },
            None => refused(
                "input_invalid",
                format_args!("{words}; read the app to see its screens"),
            )
            .into(),
        }
    })
}

/// Why a place was not read.
enum Unread {
    /// VAM's own words: the shared app's gate, or its machine.
    Ours(Reply),
    /// The look, whose words may be the app's.
    Look(Reply),
}

/// Reads the data of the place `at`: in the machine of the agent's own run, or for a shared app
/// in the machine of the app's place.
pub(super) async fn read(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: Published,
    at: At,
) -> Answer {
    let seen = match app.shared {
        Some(_) => look_there(store, call, place, &app, at).await,
        None => look(store, call, place, &app, at)
            .await
            .map_err(Unread::Look),
    };
    let (data, there) = match seen {
        Ok(seen) => seen,
        Err(Unread::Ours(reply)) => return Answer::refusal(own_words(&reply)),
        Err(Unread::Look(reply)) => return fault(&reply),
    };
    // Asked after the look, which may have made the database.
    let tables = match app.shared {
        Some(_) => shared::tables(store, call, place, &app).await,
        None => ask::tables(store, call, &app).await,
    };
    // Before anything is answered, the person and the app are asked once more (TA-R107).
    if app.shared.is_some() {
        let asker = Asker::new(call, place);
        if let Err(reply) = shared::check_again(store, &asker, &app, Level::Look) {
            return Answer::refusal(own_words(&reply));
        }
    }
    answer::read(&app, data, tables, Some(there))
}

/// The reading is counted in the agent's own limit, whosever app it is (FA-R396).
fn count(place: &Place, app: &Published) -> Result<(), Reply> {
    check_rate(
        rate_limiter(),
        &place.owner,
        &app.page.page_id,
        Instant::now(),
    )
}

/// One look in the line of the Space, and the place it saw as the answer says it.
async fn look(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: &Published,
    at: At,
) -> Result<(Value, Value), Reply> {
    let page = &app.page;
    count(place, app)?;
    let until = tokio::time::Instant::now() + HEAD_WAIT;
    let _turn = queues()
        .open_turn(&page.space_id, until)
        .await
        .map_err(busy_reply)?;
    // All is looked at only now: the reading may have waited for a card and in the line.
    let target = own_machine(store, call.session_id, call.run_id, &page.space_id)?;
    let now = store
        .get_page_any_owner(&page.page_id)
        .map_err(|_| crate::app_call::storage_unavailable())?
        .filter(|now| now.current_version == page.current_version && now.space_id == page.space_id)
        .ok_or_else(|| {
            Reply::error(
                409,
                "FailedPrecondition",
                "app_changed",
                "the app was published again or deleted since VAM checked this call, call again",
            )
        })?;
    may_press(store, &now, &place.owner, Level::Look, |p| {
        p.kind == "app" && is_small_app(&p.path)
    })?;
    let (data, told) = look_in(
        store,
        &super::layout(),
        &now,
        &app.manifest,
        &app.version.manifest_hash,
        &target,
        Some(at.clone()),
    )
    .await?;
    seen(app, &at, data, told)
}

/// [`look`] of a shared app: it waits in the line of the app's place as the person, starts the
/// machine of that place if it sleeps, and looks there. All of it runs in a task of its own,
/// since a start that is dropped half way leaves a session that never boots.
async fn look_there(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: &Published,
    at: At,
) -> Result<(Value, Value), Unread> {
    count(place, app).map_err(Unread::Ours)?;
    let Some((store, manager)) = store.machines() else {
        return Err(Unread::Ours(shared::no_manager()));
    };
    let (asker, app) = (Asker::new(call, place), app.clone());
    let task =
        tokio::spawn(async move { look_in_the_place(&store, &manager, &asker, &app, at).await });
    task.await.unwrap_or_else(|e| {
        tracing::error!("a reading of a shared app stopped unexpectedly: {e}");
        Err(Unread::Ours(crate::app_call::storage_unavailable()))
    })
}

async fn look_in_the_place(
    store: &Arc<SqliteWorkflowStore>,
    manager: &SessionManager,
    asker: &Asker,
    app: &Published,
    at: At,
) -> Result<(Value, Value), Unread> {
    let label = crate::spaces::mint_id("app-open-");
    let got = shared::there(store, manager, asker, app, Level::Look, OPEN_CAP, label)
        .await
        .map_err(|why| {
            Unread::Ours(match why {
                NoMachine::Busy(busy) => busy_reply(busy),
                NoMachine::No(reply) => reply,
            })
        })?;
    // The data and the machine are those of the owner of now (team-apps TA-R201).
    let mut page = app.page.clone();
    page.owner_user_id.clone_from(&got.may.owner);
    let (data, told) = look_in(
        store,
        &super::layout(),
        &page,
        &app.manifest,
        &app.version.manifest_hash,
        &got.target,
        Some(at.clone()),
    )
    .await
    .map_err(Unread::Look)?;
    // The look was a wait too.
    shared::check_again(store, asker, app, Level::Look).map_err(Unread::Ours)?;
    drop(got.turn);
    seen(app, &at, data, told).map_err(Unread::Look)
}

/// The data of a look with the place it is of, if the machine's answer is to be believed.
fn seen(app: &Published, at: &At, data: Value, told: Option<At>) -> Result<(Value, Value), Reply> {
    let there = believed(&app.manifest.value, Some(at), told.as_ref())
        .ok()
        .flatten()
        .ok_or_else(|| {
            tracing::warn!(
                page = %app.page.page_id,
                "the core answered another place than asked for"
            );
            Reply::error(
                422,
                "InvalidArgument",
                "handler_bad_output",
                "the core's answer is for another place than the one asked for",
            )
        })?;
    let there = json!({
        "screen": there.told["screen"],
        "values": there.told["values"],
        "title": there.told["title"],
    });
    Ok((data, there))
}

/// A failure whose words are VAM's own, with its wait.
fn own_words(reply: &Reply) -> String {
    let code = reply
        .error_code()
        .map_or_else(unavailable, ToString::to_string);
    let said = reply.body.get("message").and_then(Value::as_str);
    let mut ours = refused(&code, said.unwrap_or_default());
    if let Some(secs) = reply.retry_after {
        ours.push_str(&format!("; wait {secs} seconds"));
    }
    ours
}

/// Why the place was not read, for the agent.
fn fault(reply: &Reply) -> Answer {
    let code = reply
        .error_code()
        .map_or_else(unavailable, ToString::to_string);
    let text = |key: &str| {
        reply
            .body
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    if VAMS_OWN.contains(&code.as_str()) {
        return Answer::refusal(own_words(reply));
    }
    let said = match reply.body.get("appCode") {
        Some(app_code) => json!({ "code": app_code, "message": text("appMessage") }).to_string(),
        None => text("message").to_string(),
    };
    Answer {
        ours: refused(&code, "that screen could not be read. What was said of it:"),
        app: said,
        failed: true,
        words: None,
    }
}
