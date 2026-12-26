//! `GET/PUT /v1/node/copies`: where locked copies of app data go, and how they are doing
//! (docs: storage/copies-elsewhere). The operator sets it (`brokers:admin`). Org admins see how it
//! goes, without the place, the key and the storage's own words.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde_json::json;

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::ApiError;
use crate::api::page_calls::reply_response;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::keys::{BROKERS_ADMIN_SCOPE, USERS_ADMIN_SCOPE};
use crate::node_copies::{change, Change, Refusal};
use crate::page_calls::Reply;

pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/node/copies", get(get_copies).put(put_copies))
}

/// An App's key stands for a program, never for the operator (DS-R601).
fn no_app_key(auth: &AuthContext) -> Result<(), ApiError> {
    if auth.app_key().is_none() {
        return Ok(());
    }
    Err(OrchestratorError::PermissionDenied("not for the key of an App".into()).into())
}

async fn answer(state: &AppState, operator: bool) -> Result<Response, ApiError> {
    let store = state.store.clone();
    // Reads the histories, so not on a thread that serves requests.
    let view = tokio::task::spawn_blocking(move || {
        let layout = vam_storage::Drive9Layout::new(crate::manager::drive9_root());
        crate::copies::view::view(&store, &layout, operator)
    });
    let view = view
        .await
        .map_err(|_| OrchestratorError::StorageUnavailable)??;
    Ok(json_http_response(StatusCode::OK, view.to_string()))
}

async fn get_copies(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    no_app_key(&auth)?;
    let operator = state
        .pdp
        .authorize(&auth, "GetNodeCopies", BROKERS_ADMIN_SCOPE)
        .is_ok();
    if !operator {
        state
            .pdp
            .authorize(&auth, "GetNodeCopies", USERS_ADMIN_SCOPE)?;
    }
    answer(&state, operator).await
}

async fn put_copies(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    no_app_key(&auth)?;
    state
        .pdp
        .authorize(&auth, "PutNodeCopies", BROKERS_ADMIN_SCOPE)?;
    crate::api::copies_secrets::refuse_recovery_key(&body)?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let asked = match Change::parse(&body) {
        Ok(asked) => asked,
        Err(refusal) => return refused(refusal),
    };
    let (store, vault) = (state.store.clone(), state.vault.clone());
    let who = auth.owner_user_id().to_string();
    // Goes on when the caller hangs up: what was tested gets written, or nothing does.
    let done = tokio::spawn(async move { change(&store, &vault, &asked, &who).await });
    match done.await {
        Ok(Ok(())) => answer(&state, true).await,
        Ok(Err(refusal)) => refused(refusal),
        Err(_) => Err(OrchestratorError::StorageUnavailable.into()),
    }
}

fn refused(refusal: Refusal) -> Result<Response, ApiError> {
    let reply = match refusal {
        Refusal::Store(e) => return Err(e.into()),
        Refusal::Invalid { field, text } => Reply::error(
            400,
            "InvalidArgument",
            "input_invalid",
            format!("{field}: {text}"),
        )
        .with("field", json!(field)),
        Refusal::KeyMissing => Reply::error(
            409,
            "FailedPrecondition",
            "copies_key_missing",
            "copies need a recovery key first. Make one with: vam node copies new-key".to_string(),
        ),
        Refusal::SettingsChanged => Reply::error(
            409,
            "FailedPrecondition",
            "copies_settings_changed",
            "the settings were changed since you read them. Read them again".to_string(),
        ),
        Refusal::TestFailed(e) => Reply::error(
            422,
            "FailedPrecondition",
            "copies_test_failed",
            "the test of the storage failed, so nothing was changed".to_string(),
        )
        .with("reason", json!(e.code.as_str()))
        .with("storageCode", json!(e.storage_code)),
    };
    Ok(reply_response(reply))
}

#[cfg(test)]
mod tests;
