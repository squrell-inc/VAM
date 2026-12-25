//! `/v1/pages/{id}/data`: the owner lists the versions of an app's data and goes back to one, and
//! the owner or an admin deletes it (DS-R300 to R344). `page_data` does the work.
//!
//! Scope `runs:write`, as the page itself. An App key is refused by the allowlist before it gets
//! here. Errors carry the VamError shape plus `errorCode`.

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::page_calls::reply_response;
use crate::api::paging::{self, PageQuery};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::error::OrchestratorError;
use crate::page_calls::Reply;
use crate::page_data::turn::{Changes, Machines};
use crate::page_data::{looking, page_not_found, Refusal};

const SCOPE: &str = "runs:write";
const TOKEN: &str = "app-data-versions";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/pages/{id}/data", get(list).delete(delete))
        .route("/v1/pages/{id}/data/restore", post(restore))
}

/// What the routes change app data with.
pub(super) fn changes(state: &AppState) -> Changes<Machines> {
    let layout = crate::manager::drive9_layout();
    Changes {
        store: state.store.clone(),
        layout: layout.clone(),
        queues: crate::app_queue::queues(),
        machines: Machines {
            manager: state.manager.clone(),
            layout,
        },
    }
}

/// 400 for a version of the data that is no whole number from 1.
pub(super) fn bad_version(field: &str) -> Response {
    let text = format!("{field} must be a whole number from 1");
    reply_response(
        Reply::error(400, "InvalidArgument", "input_invalid", text).with("field", json!(field)),
    )
}

fn refused(state: &AppState, auth: &AuthContext, refusal: Refusal) -> Response {
    reply_response(refusal.reply(&state.store, auth.owner_user_id()))
}

/// The number that the versions of the next page are below.
fn before(query: &PageQuery) -> Result<Option<u64>, OrchestratorError> {
    let last = paging::int_cursor(query.cursor(TOKEN)?)?;
    last.map(u64::try_from).transpose().map_err(|_| {
        OrchestratorError::InvalidContract("pageToken is not a token this list returned".into())
    })
}

/// The answer of the list, with the token of the next page.
fn list_body(listing: looking::Listing) -> Value {
    let next = listing.more_before.map(|n| n.to_string());
    let next = next.map_or_else(String::new, |n| paging::token(TOKEN, &[n]));
    let mut body = listing.body;
    body["pagination"] = json!({ "nextPageToken": next });
    body
}

async fn list(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListPageData", SCOPE)?;
    let (size, before) = (query.size()?, before(&query)?);
    let Some(page) = state.store.get_page(auth.owner_user_id(), &id)? else {
        return Ok(reply_response(page_not_found()));
    };
    let store = state.store.clone();
    let listing = tokio::task::spawn_blocking(move || {
        looking::list(
            &store,
            &crate::manager::drive9_layout(),
            &page,
            size,
            before,
        )
    });
    Ok(match listing.await.unwrap_or(Err(Refusal::Storage)) {
        Ok(listing) => json_http_response(StatusCode::OK, list_body(listing).to_string()),
        Err(refusal) => refused(&state, &auth, refusal),
    })
}

/// The `version` of a restore's body.
fn asked_version(body: &[u8]) -> Option<u64> {
    let body: Value = serde_json::from_slice(body).ok()?;
    body.get("version")?.as_u64().filter(|n| *n >= 1)
}

async fn restore(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "RestorePageData", SCOPE)?;
    let Some(number) = asked_version(&body) else {
        return Ok(bad_version("version"));
    };
    let Some(page) = state.store.get_page(auth.owner_user_id(), &id)? else {
        return Ok(reply_response(page_not_found()));
    };
    let who = page.owner_user_id.clone();
    Ok(match changes(&state).go_back(page, number, who).await {
        Ok(done) => reply_response(Reply::ok(json!({
            "version": done.version,
            "restoredFrom": number,
            "changed": done.changed,
        }))),
        Err(refusal) => refused(&state, &auth, refusal),
    })
}

async fn delete(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeletePageData", SCOPE)?;
    let caller = crate::owner::resolved_owner(auth.owner_user_id()).to_string();
    let page = state.store.get_page_any_owner(&id)?;
    let is_owner = |owner: &str| crate::owner::resolved_owner(owner) == caller;
    let page = page.filter(|page| is_owner(&page.owner_user_id) || auth.has_users_admin());
    let Some(page) = page else {
        return Ok(reply_response(page_not_found()));
    };
    let asker = Asker {
        as_admin: !is_owner(&page.owner_user_id),
        user_id: caller,
    };
    let changes = changes(&state);
    let done = changes.delete(page.page_id, page.space_id, RemovalKind::Data, asker);
    Ok(match done.await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refused(&state, &auth, refusal),
    })
}

#[cfg(test)]
mod tests;
