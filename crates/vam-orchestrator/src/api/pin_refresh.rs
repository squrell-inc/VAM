//! `POST /v1/pins/{id}/refresh` (DB-R17 to DB-R27, DB-R49): starts a card refresh run.
//!
//! One route, two paths (SR-R13, SR-R14): after the owner and page checks below, a pin with a
//! stored-call row refreshes from that call with no run and answers 200 (`stored_refresh.rs`); any other pin
//! takes the agent-run refresh below, unchanged, and answers 202.
//!
//! Order of checks: the pin is the caller's (404); for a page pin, the caller may still read the
//! page and it is their own or an app in its own place (404), and it is not such an app (422
//! `not_refreshable`); then the stored call, if the pin has one; it is not the Inbox (422),
//! the `Idempotency-Key` was not seen for this pin (the first `{runId}` again), the pin is not
//! already `running` (409 `refresh_running`), the hourly cap (429 `refresh_cap`), then the start
//! with `skip_if_busy` (409 `space_busy`). Every refusal starts nothing and leaves the pin as it
//! was, except an agent access refusal, which also marks the pin `failed` (DB-R27).
//!
//! The pin takes the run id before the run starts (`claim_refresh`), so two refreshes that arrive
//! together start one run, and a run that ends or publishes at once finds the pin already its own.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use serde_json::json;
use vam_spec::v1::{CreateRunRequest, ResourceId, ResourceRef, RunSpec};

use super::pins::{missing, typed};
use super::run_start::{start_run, RunCaller, RunSource, StartError, StartOpts, StartOutcome};
use super::{ensure_ready, json_http_response, AppState};
use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::card_refresh as cr;
use crate::error::OrchestratorError;
use crate::page_share::{page_access, Access, Caller};
use crate::pins::PinRow;
use crate::stored_refresh as sr;

const SCOPE: &str = "runs:write";

/// Where a refresh runs and what it is told.
struct Target {
    agent_urn: String,
    space_id: String,
    prompt: String,
    /// The page whose `refresh_thread_id` the run uses; `None` for a tool card (a new thread).
    page_id: Option<String>,
    thread_label: String,
}

fn accepted(run_id: &str) -> Response {
    json_http_response(StatusCode::ACCEPTED, json!({ "runId": run_id }).to_string())
}

fn target_of(state: &AppState, user: &str, pin: &PinRow) -> Result<Target, ApiError> {
    if let Some(page_id) = pin.page_id.as_deref() {
        let page = state.store.get_page(user, page_id)?.ok_or_else(missing)?;
        return Ok(Target {
            prompt: cr::page_prompt(&page.title, &page.path, page.refresh_note.as_deref()),
            agent_urn: page.agent_urn,
            space_id: page.space_id,
            page_id: Some(page.page_id),
            thread_label: format!("Refresh: {}", page.title),
        });
    }
    let tool = pin.tool.clone().unwrap_or_default();
    let space_id = pin.space_id.clone().unwrap_or_default();
    if space_id.is_empty() || tool.is_empty() {
        return Err(not_refreshable("this card has no Space to refresh in"));
    }
    // The agent of the pinned run; a run that is gone leaves the Space's own agent.
    let agent_urn = pin
        .run_id
        .as_deref()
        .and_then(|r| state.store.get_run_spec_context(r).ok())
        .and_then(|(_, _, urn)| urn)
        .unwrap_or_default();
    Ok(Target {
        prompt: cr::tool_card_prompt(&tool, pin.args_json.as_deref()),
        agent_urn,
        space_id,
        page_id: None,
        thread_label: format!("Refresh: {tool}"),
    })
}

/// Refuses the refresh of a page pin that can't have one, before the refresh looks at anything
/// else. No run can start in an app's own place, whoever asks (TA-R23, TA-R74); someone without a
/// level there gets the 404 of a missing pin, as does anyone but the owner of any other page.
fn check_pinned_page(state: &AppState, auth: &AuthContext, page_id: &str) -> Result<(), ApiError> {
    let caller = Caller {
        user_id: auth.owner_user_id(),
        app_key: auth.app_key().is_some(),
    };
    match page_access(&state.store, &caller, page_id)? {
        Some(Access::Owner(page) | Access::Viewer(page, Some(_)))
            if state.store.is_app_place(&page.space_id)? =>
        {
            Err(not_refreshable(
                "this app is shared and lives in its own place; an agent can't refresh it yet",
            ))
        }
        Some(Access::Owner(_)) => Ok(()),
        _ => Err(missing()),
    }
}

fn not_refreshable(why: &str) -> ApiError {
    ApiError {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code: vam_spec::v1::VamErrorCode::InvalidArgument,
        message: format!("not_refreshable: {why}"),
        retryable: false,
        denials: Vec::new(),
    }
}

/// The thread the run uses: the page's refresh thread (made and stored on the first refresh, or
/// again when it is gone), or a new one for a tool card.
fn thread_for(state: &AppState, user: &str, t: &Target) -> Result<String, OrchestratorError> {
    if let Some(page_id) = t.page_id.as_deref() {
        if let Some(existing) = state.store.page_refresh_thread(page_id)? {
            if state.store.get_thread(user, &t.space_id, &existing).is_ok() {
                return Ok(existing);
            }
        }
        let thread = state
            .store
            .create_thread(user, &t.space_id, &t.thread_label, "run")?;
        state
            .store
            .set_page_refresh_thread(page_id, &thread.thread_id)?;
        return Ok(thread.thread_id);
    }
    Ok(state
        .store
        .create_thread(user, &t.space_id, &t.thread_label, "run")?
        .thread_id)
}

fn refresh_spec(t: &Target, run_id: &str, thread_id: &str, key: &str) -> RunSpec {
    let mut inputs = prost_types::Struct::default();
    inputs.fields.insert(
        "prompt".to_string(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(t.prompt.clone())),
        },
    );
    RunSpec {
        run_id: Some(ResourceId {
            urn: run_id.to_string(),
        }),
        agent_ref: (!t.agent_urn.is_empty()).then(|| ResourceRef {
            resource_id: Some(ResourceId {
                urn: t.agent_urn.clone(),
            }),
            ..Default::default()
        }),
        workspace_ref_uri: format!("volume://{}", t.space_id),
        space_id: t.space_id.clone(),
        thread_id: thread_id.to_string(),
        thread_ref: thread_id.to_string(),
        inputs: Some(inputs),
        idempotency_key: key.to_string(),
        max_duration: Some(prost_types::Duration {
            seconds: cr::MAX_RUN_SECS,
            nanos: 0,
        }),
        ..Default::default()
    }
}

pub(crate) async fn refresh_pin(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    headers: HeaderMap,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "RefreshPin", SCOPE)?;
    let user = auth.owner_user_id().to_string();
    let pin = state.store.get_pin(&user, &id)?.ok_or_else(missing)?;
    if let Some(page_id) = pin.page_id.as_deref() {
        check_pinned_page(&state, &auth, page_id)?;
    }
    // A pin with a stored call refreshes from it, with no run (SR-R13, SR-R14); any other pin
    // takes the agent-run refresh below, unchanged.
    if let Some(row) = state.store.get_stored_call(&pin.pin_id)? {
        return stored_refresh(&state, &auth, &pin, &row, &raw).await;
    }
    if !cr::refreshable(&pin) {
        return Err(not_refreshable("the Inbox tile has nothing to refresh"));
    }

    // No key means no dedupe: each call is a new attempt (design question 9).
    let key = match super::auth::require_replay_key(&headers) {
        Ok(k) => format!("{}{}:{k}", cr::SOURCE_PREFIX, pin.pin_id),
        Err(OrchestratorError::MissingIdempotencyKey) => {
            format!("{}{}:{}", cr::SOURCE_PREFIX, pin.pin_id, super::uuid_like())
        }
        Err(e) => return Err(e.into()),
    };
    if let Some(first) = state.store.find_run_by_idempotency_key(&user, &key)? {
        return Ok(accepted(&first));
    }

    if pin.refresh_state == "running" {
        return Ok(running());
    }
    let now = crate::catalog::unix_timestamp();
    let times = state
        .store
        .refresh_run_times_since(&pin.pin_id, now - cr::WINDOW_SECS)?;
    if let Some(wait) = cr::retry_after(&times, cr::per_hour_cap(), now) {
        let mut resp = typed(
            StatusCode::TOO_MANY_REQUESTS,
            "refresh_cap",
            "this card was refreshed too often in the last hour; try again later",
        );
        if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return Ok(resp);
    }

    let target = target_of(&state, &user, &pin)?;
    let run_id = format!("urn:vam:run:local.vam.dev/acme/run-{}", super::uuid_like());
    let Some(before) = state.store.claim_refresh(&user, &pin.pin_id, &run_id)? else {
        return Ok(running());
    };
    let release = |state: &AppState| {
        if let Err(e) = state.store.release_refresh(&pin.pin_id, &run_id, &before) {
            tracing::warn!("pins: {}: refresh not released: {e}", pin.pin_id);
        }
    };

    let thread_id = match thread_for(&state, &user, &target) {
        Ok(t) => t,
        Err(e) => {
            release(&state);
            return Err(e.into());
        }
    };
    // The caller is the pin's owner, never the key's App; the source makes it a non-person run.
    let mut caller = RunCaller::from_auth(&auth, crate::run_facts::SURFACE_SYSTEM);
    caller.owner_user_id = user.clone();
    caller.app_id = None;
    caller.source = RunSource::CardRefresh {
        pin_id: pin.pin_id.clone(),
    };
    let req = CreateRunRequest {
        spec: Some(refresh_spec(&target, &run_id, &thread_id, &key)),
        ..Default::default()
    };
    let opts = StartOpts {
        skip_if_busy: true,
        idempotency_key: key,
        traceparent: None,
    };
    match start_run(&state, &caller, req, opts).await {
        Ok(StartOutcome::Started {
            run_id: started, ..
        }) => {
            // The run took the id the pin holds; anything else would be a start path change.
            debug_assert_eq!(started, run_id);
            // A run that ended before this line settled nothing (it was not the pin's yet in
            // the hook's eyes only if the claim lost a race, which it cannot): settle once more.
            if let Ok(state_now) = state.store.get_run_state(&started) {
                crate::pins::on_run_state(&state.store, &started, &state_now);
            }
            Ok(accepted(&started))
        }
        Ok(StartOutcome::Existing { run_id: first }) => {
            release(&state);
            Ok(accepted(&first))
        }
        Ok(StartOutcome::Steered { .. } | StartOutcome::Queued { .. }) => {
            release(&state);
            Ok(busy())
        }
        Err(StartError::Busy { .. }) => {
            release(&state);
            Ok(busy())
        }
        Err(StartError::Api(err)) => {
            if err.status == StatusCode::FORBIDDEN || err.status == StatusCode::NOT_FOUND {
                // The owner may no longer use the agent (DB-R27): the tile shows why.
                if let Err(e) = state.store.fail_refresh(
                    &pin.pin_id,
                    &run_id,
                    crate::pins::REASON_NO_AGENT,
                    true,
                ) {
                    tracing::warn!("pins: {}: refresh not failed: {e}", pin.pin_id);
                }
            } else {
                release(&state);
            }
            Err(err)
        }
    }
}

/// The stored-call path: 200 `{status, reason?, data, data_at, next_allowed_at}` (with the data
/// card's `template` and `page`), or 429 `ResourceExhausted` with `Retry-After` (SR-R14, SR-R17).
async fn stored_refresh(
    state: &AppState,
    auth: &AuthContext,
    pin: &PinRow,
    row: &crate::pin_stored_calls::StoredCallRow,
    raw: &Bytes,
) -> Result<Response, ApiError> {
    let trigger = sr::parse_trigger(raw)
        .map_err(|m| ApiError::from(OrchestratorError::InvalidContract(m.to_string())))?;
    let user = auth.owner_user_id();
    let outcome = sr::refresh(
        &state.store,
        Some(state.vault.as_ref()),
        pin,
        row,
        user,
        auth.has_users_admin(),
        trigger,
    )
    .await?;
    if let sr::Outcome::Capped { retry_after_secs } = outcome {
        let mut resp = json_http_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({
                "code": "ResourceExhausted",
                "message": "ResourceExhausted: you refreshed cards too often in the last hour; try again later",
                "retryable": true,
                "reason": "refresh_cap",
            })
            .to_string(),
        );
        if let Ok(v) = HeaderValue::from_str(&retry_after_secs.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return Ok(resp);
    }
    let now_row = state
        .store
        .get_stored_call(&pin.pin_id)?
        .unwrap_or_else(|| row.clone());
    let event = match (pin.run_id.as_deref(), pin.call_id.as_deref()) {
        (Some(run), Some(call)) => state.store.find_tool_card_event(run, call).ok().flatten(),
        _ => None,
    };
    let view = sr::answer_view(&state.store, event.as_ref(), &now_row);
    let floor = crate::pin_stored_calls::floor_secs() as i64;
    let next_allowed_at = now_row
        .last_call_at
        .map(|ms| ms / 1000 + floor)
        .unwrap_or_else(crate::catalog::unix_timestamp);
    let mut body = json!({
        "status": outcome.status(),
        "reason": outcome.reason(),
        "data": view.data,
        "data_at": (view.at > 0).then_some(view.at),
        "next_allowed_at": next_allowed_at,
    });
    if let Some(ev) = event.as_ref().filter(|e| !e.template.is_empty()) {
        body["template"] = json!(ev.template);
    }
    if let Some(page) = view.page {
        body["page"] = page;
    }
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

fn running() -> Response {
    typed(
        StatusCode::CONFLICT,
        "refresh_running",
        "this card is already refreshing",
    )
}

fn busy() -> Response {
    typed(
        StatusCode::CONFLICT,
        "space_busy",
        "another run is using this card's Space; try again when it ends",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            agent_urn: "urn:vam:agent:local.vam.dev/acme/a".into(),
            space_id: "sp_1".into(),
            prompt: "Refresh it".into(),
            page_id: None,
            thread_label: "Refresh: x".into(),
        }
    }

    #[test]
    fn the_refresh_spec_stops_at_five_minutes_and_keeps_that_after_the_budgets_resolve() {
        // DB-R28: `max_duration` is on the spec the run is stored with, and the budget step
        // (which fills a default only when none is positive) leaves it.
        let mut spec = refresh_spec(&target(), "urn:run:1", "th_1", "card_refresh:pn_1:k");
        assert_eq!(spec.max_duration.as_ref().map(|d| d.seconds), Some(300));
        crate::run_context::resolve_run_budgets(
            &mut spec,
            &vam_spec::v1::AgentSpec::default(),
            &vam_inference::ModelCatalog::new(),
        );
        assert_eq!(spec.max_duration.as_ref().map(|d| d.seconds), Some(300));
        assert_eq!(spec.idempotency_key, "card_refresh:pn_1:k");
        assert_eq!(
            (spec.space_id.as_str(), spec.thread_id.as_str()),
            ("sp_1", "th_1")
        );
        assert_eq!(
            spec.run_id.as_ref().map(|r| r.urn.as_str()),
            Some("urn:run:1")
        );
    }

    #[test]
    fn a_target_with_no_agent_leaves_the_agent_to_the_space() {
        let mut t = target();
        t.agent_urn.clear();
        assert!(refresh_spec(&t, "r", "th", "k").agent_ref.is_none());
        assert!(refresh_spec(&target(), "r", "th", "k").agent_ref.is_some());
    }

    #[test]
    fn a_refresh_run_is_a_system_run_with_a_card_refresh_source() {
        let source = RunSource::CardRefresh {
            pin_id: "pn_1".into(),
        };
        assert_eq!(source.record().as_deref(), Some("card_refresh:pn_1"));
        assert_eq!(source.surface(), crate::run_facts::SURFACE_SYSTEM);
        assert!(!source.is_trigger());
    }
}
