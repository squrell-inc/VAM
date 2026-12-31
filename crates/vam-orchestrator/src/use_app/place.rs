//! `use_app` at a place of an app with screens (full-apps FA-R396, FA-R397): the `at` argument,
//! and the reading of one screen.
//!
//! A reading with a place works like the person's open of the app (FA-R150 to FA-R156): one look
//! with the files of the published version, with the one prepare that it may ask for. It differs
//! in where it may run, which is only the machine of the agent's own run, so it starts none; and
//! in being counted with the agent's presses.

use std::time::Instant;

use prost_types::value::Kind;
use serde_json::{json, Value};
use vam_spec::app_place::{self, At};
use vam_spec::small_app::is_small_app;

use super::answer::{self, Answer};
use super::ask;
use super::card::one_line;
use super::press::{own_machine, rate_limiter, Call};
use super::{json_map, refused, unavailable, Place, Published};
use crate::app_call::{busy_reply, check_rate, may_press};
use crate::app_open::{believed, look_in};
use crate::app_queue::{queues, HEAD_WAIT};
use crate::page_calls::Reply;
use crate::workflow::SqliteWorkflowStore;

/// The longest words of a wrong `at` that are said back.
const MAX_WRONG_CHARS: usize = 300;
/// Failures whose words are VAM's own. The words of any other one may come from the app or its
/// machine, and go into the app's part of the answer.
const VAMS_OWN: [&str; 10] = [
    "agent_not_runnable",
    "app_busy",
    "app_changed",
    "app_data_unavailable",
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

/// The place that `sent` names among the screens of the published version.
pub(super) fn check(app: &Published, sent: &Value) -> Result<At, String> {
    // An old app has no screens, whatever its `page.json` says.
    if !is_small_app(&app.page.path) || app_place::first(&app.manifest.value).is_none() {
        return Err(refused("input_invalid", "at: this app has no screens"));
    }
    app_place::check(&app.manifest.value, sent).map_err(|wrong| {
        let words = one_line(&format!("{} {}", wrong.field, wrong.words), MAX_WRONG_CHARS);
        refused(
            "input_invalid",
            format_args!("{words}; read the app to see its screens"),
        )
    })
}

/// Reads the data of the place `at` in the machine of the agent's own run.
pub(super) async fn read(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: Published,
    at: At,
) -> Answer {
    let (data, there) = match look(store, call, place, &app, at).await {
        Ok(seen) => seen,
        Err(reply) => return fault(&reply),
    };
    // Asked after the look, which may have made the database.
    let tables = ask::tables(store, call, &app).await;
    answer::read(&app, data, tables, Some(there))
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
    check_rate(rate_limiter(), &place.owner, &page.page_id, Instant::now())?;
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
    may_press(store, &now, &place.owner, |p| {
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
    let there = believed(&app.manifest.value, Some(&at), told.as_ref())
        .ok()
        .flatten()
        .ok_or_else(|| {
            tracing::warn!(page = %page.page_id, "the core answered another place than asked for");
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
        let mut ours = refused(&code, text("message"));
        if let Some(secs) = reply.retry_after {
            ours.push_str(&format!("; wait {secs} seconds"));
        }
        return Answer::refusal(ours);
    }
    let said = match reply.body.get("appCode") {
        Some(app_code) => json!({ "code": app_code, "message": text("appMessage") }).to_string(),
        None => text("message").to_string(),
    };
    Answer {
        ours: refused(&code, "that screen could not be read. What was said of it:"),
        app: said,
        failed: true,
    }
}
