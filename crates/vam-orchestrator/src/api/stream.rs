//! `GET /v1/stream`: the signed-in app's one server-sent event stream (task board TB4).
//!
//! People only: a user token (login session or personal key) with the run-read scope. An App
//! key is refused. The stream carries the caller's own runs' outbox events and a live-only
//! `notifications.changed` hint; the feed itself is `crate::stream`.

use std::convert::Infallible;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use bytes::Bytes;
use futures_util::stream::{once, unfold, StreamExt};

use crate::api::auth::{extract_bearer, AuthContext, ControlPlanePdp};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, AppState};
use crate::error::OrchestratorError;
use crate::stream::{Feed, StillValid};
use crate::workflow::SqliteWorkflowStore;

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

/// The check a stream makes before each frame it sends: the credential that opened it still
/// authenticates, is still a person's (never an App key), still belongs to the same person and
/// still holds the scope.
pub(crate) fn still_valid(
    store: Arc<SqliteWorkflowStore>,
    pdp: Arc<ControlPlanePdp>,
    token: String,
    user: String,
) -> StillValid {
    Box::new(move || {
        let Ok(key) = store.authenticate_bearer(&token) else {
            return false;
        };
        let ctx = AuthContext { key };
        ctx.app_key().is_none()
            && crate::owner::resolved_owner(ctx.owner_user_id()) == user
            && pdp.authorize(&ctx, "ReadStream", RUN_READ_SCOPE).is_ok()
    })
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

    let valid = still_valid(state.store.clone(), state.pdp.clone(), token, user.clone());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{mint_api_key_secret, MEMBER_SCOPES};

    fn world() -> (Arc<SqliteWorkflowStore>, Arc<ControlPlanePdp>) {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.create_user("alice", "alice").expect("alice");
        store.create_user("bob", "bob").expect("bob");
        (
            Arc::new(store),
            Arc::new(ControlPlanePdp::new().expect("pdp")),
        )
    }

    fn user_key(store: &SqliteWorkflowStore, id: &str, owner: &str) -> String {
        let secret = mint_api_key_secret();
        let scopes: Vec<String> = MEMBER_SCOPES.iter().map(|s| s.to_string()).collect();
        store
            .create_api_key_owned(id, id, &secret, &format!("User::\"{id}\""), &scopes, owner)
            .expect("key");
        secret
    }

    fn sql(store: &SqliteWorkflowStore, statement: &str) {
        store
            .connection
            .lock()
            .expect("lock")
            .execute(statement, [])
            .expect(statement);
    }

    fn check(
        store: &Arc<SqliteWorkflowStore>,
        pdp: &Arc<ControlPlanePdp>,
        token: &str,
        user: &str,
    ) -> StillValid {
        still_valid(
            store.clone(),
            pdp.clone(),
            token.to_string(),
            user.to_string(),
        )
    }

    #[test]
    fn the_credential_check_holds_until_the_key_changes_under_the_stream() {
        let (store, pdp) = world();
        let secret = user_key(&store, "k1", "alice");
        let mut valid = check(&store, &pdp, &secret, "alice");
        assert!(valid(), "a member key holding the scope is valid");
        // Another person's id never validates this person's stream.
        assert!(!check(&store, &pdp, &secret, "bob")());
        // The scope is taken away.
        sql(
            &store,
            "UPDATE api_keys SET scopes = '[\"notifications:read\"]' WHERE key_id = 'k1'",
        );
        assert!(!valid(), "a key without the run scope ends the stream");
    }

    #[test]
    fn the_credential_check_ends_a_stream_whose_key_changed_owner() {
        let (store, pdp) = world();
        let secret = user_key(&store, "k2", "alice");
        let mut valid = check(&store, &pdp, &secret, "alice");
        assert!(valid());
        sql(
            &store,
            "UPDATE api_keys SET owner_user_id = 'bob' WHERE key_id = 'k2'",
        );
        assert!(!valid(), "the key now belongs to someone else");
    }

    #[test]
    fn the_credential_check_refuses_an_app_key_and_a_revoked_key() {
        let (store, pdp) = world();
        let app = store
            .create_shared_app_once(
                "alice",
                "a1",
                "billing",
                "urn:vam:agent:local.vam.dev/acme/a",
                "1.0.0",
            )
            .expect("app");
        let (_, app_secret) = store
            .create_app_key("alice", &app.app_id, "backend", None, None)
            .expect("app key");
        assert!(
            !check(&store, &pdp, &app_secret, "alice")(),
            "an App key is never a stream credential"
        );
        let secret = user_key(&store, "k3", "alice");
        let mut valid = check(&store, &pdp, &secret, "alice");
        assert!(valid());
        store.revoke_api_key("k3").expect("revoke");
        assert!(!valid());
        assert!(!check(&store, &pdp, "vam_not_a_key", "alice")());
    }
}
