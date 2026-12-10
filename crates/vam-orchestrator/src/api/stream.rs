//! `GET /v1/stream`: the signed-in app's one server-sent event stream (task board TB4).
//!
//! People only: a user token (login session or personal key) with the run-read scope. An App
//! key is refused. The stream carries the caller's own runs' outbox events and a live-only
//! `notifications.changed` hint; the feed itself is `crate::stream`.

use std::convert::Infallible;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use bytes::Bytes;
use futures_util::stream::{once, unfold, StreamExt};

use crate::api::auth::{extract_bearer, AuthContext};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, AppState};
use crate::error::OrchestratorError;
use crate::stream::{Feed, StillValid};

/// The scope a run read needs today (`GET /v1/runs/{id}/events`).
pub const RUN_READ_SCOPE: &str = "runs:write";

#[derive(serde::Deserialize)]
pub struct StreamQuery {
    after: Option<String>,
}

/// A sequence the client names: digits only, so a header or query cannot smuggle anything.
fn parse_cursor(raw: &str, what: &str) -> Result<i64, OrchestratorError> {
    let raw = raw.trim();
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(OrchestratorError::InvalidContract(format!(
            "{what} must be an event id from this stream"
        )));
    }
    raw.parse::<i64>()
        .map_err(|_| OrchestratorError::InvalidContract(format!("{what} is out of range")))
}

/// `Last-Event-ID` wins over `?after=`.
pub(crate) fn resume_point(
    headers: &HeaderMap,
    after: Option<&str>,
) -> Result<Option<i64>, OrchestratorError> {
    if let Some(value) = headers.get("last-event-id") {
        let text = value.to_str().map_err(|_| {
            OrchestratorError::InvalidContract("Last-Event-ID must be an event id".into())
        })?;
        return parse_cursor(text, "Last-Event-ID").map(Some);
    }
    after.map(|a| parse_cursor(a, "after")).transpose()
}

pub async fn get_stream(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    Query(q): Query<StreamQuery>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    if auth.app_key().is_some() {
        return Err(OrchestratorError::PermissionDenied(format!(
            "app_keys_not_supported: {}",
            crate::api::auth::APP_KEY_REFUSAL
        ))
        .into());
    }
    state.pdp.authorize(&auth, "ReadStream", RUN_READ_SCOPE)?;
    let resume = resume_point(&headers, q.after.as_deref())?;
    let token = extract_bearer(&headers).ok_or(OrchestratorError::Unauthenticated)?;
    let user = crate::owner::resolved_owner(auth.owner_user_id()).to_string();

    // The same person, still allowed, with a credential that still authenticates.
    let valid: StillValid = {
        let store = state.store.clone();
        let pdp = state.pdp.clone();
        let user = user.clone();
        Box::new(move || {
            let Ok(key) = store.authenticate_bearer(&token) else {
                return false;
            };
            let ctx = AuthContext { key };
            ctx.app_key().is_none()
                && crate::owner::resolved_owner(ctx.owner_user_id()) == user
                && pdp.authorize(&ctx, "ReadStream", RUN_READ_SCOPE).is_ok()
        })
    };
    let feed = Feed::open(state.store.clone(), &user, resume, valid)?;

    let first = once(async { Ok::<Bytes, Infallible>(Bytes::from_static(b": open\n\n")) });
    let frames = unfold(feed, |mut feed| async move {
        let frame = feed.next().await?;
        Some((Ok::<Bytes, Infallible>(frame.encode()), feed))
    });
    let mut response = Response::new(Body::from_stream(first.chain(frames)));
    *response.status_mut() = StatusCode::OK;
    let h = response.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // A proxy in front must not hold the stream back.
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}
