//! `PUT /v1/pages/{id}/owner`: the owner of a shared app gives it to somebody else, and for an
//! owner whose account is closed an admin does (team-apps TA-R200 to TA-R209). The route reads the
//! request; `app_owner` makes every rule.
//!
//! Scope `runs:write`, as the page itself. An App key is refused by the allowlist before it gets
//! here. Errors carry the VamError shape plus `errorCode`. A request that is sent again is safe
//! without an `Idempotency-Key` (TA-R207).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::put;
use axum::Router;
use serde_json::{json, Value};

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::page_calls::reply_response;
use crate::api::{ensure_ready, AppState};
use crate::app_owner::{NotPassed, PassOn};
use crate::page_calls::Reply;
use crate::page_data::page_not_found;

const SCOPE: &str = "runs:write";
const BUSY_RETRY_SECS: u64 = 10;

#[cfg(test)]
mod tests;

pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/pages/{id}/owner", put(pass_on))
}

/// The person that a body `{"userId": "..."}` names. Any other body names nobody.
fn named(body: &[u8]) -> Option<String> {
    let Value::Object(mut body) = serde_json::from_slice(body).ok()? else {
        return None;
    };
    let Value::String(to) = body.remove("userId")? else {
        return None;
    };
    body.is_empty().then_some(to)
}

/// The table of the route (TA-R200).
fn refused(no: NotPassed) -> Reply {
    let invalid = |code: &str, text: &str| Reply::error(400, "InvalidArgument", code, text);
    match no {
        NotPassed::PersonNotActive => invalid("person_not_active", "no active person has this id")
            .with("field", "userId".into()),
        NotPassed::OwnerAlready => invalid("input_invalid", "this person is the owner already")
            .with("field", "userId".into()),
        NotPassed::NotFound => page_not_found(),
        NotPassed::OwnerOnly => Reply::error(
            403,
            "PermissionDenied",
            "owner_only",
            "only the owner of the app can pass it on",
        ),
        NotPassed::NotAnApp => Reply::error(
            404,
            "NotFound",
            "not_an_app",
            "this page is not a small app",
        ),
        NotPassed::NotShared => Reply::error(
            409,
            "Aborted",
            "not_shared",
            "only a shared app can be passed on",
        ),
        NotPassed::Busy => Reply::error(
            429,
            "ResourceExhausted",
            "app_busy",
            "the app is busy; nothing was changed, try again in a moment",
        )
        .retry_after(BUSY_RETRY_SECS),
        NotPassed::Unavailable(reason) => Reply::error(
            503,
            "Unavailable",
            "app_data_unavailable",
            "the app's data can't be used right now",
        )
        .with("reason", reason.into()),
        NotPassed::Storage => crate::app_call::storage_unavailable(),
    }
}

async fn pass_on(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "PassOnPage", SCOPE)?;
    let Some(to) = named(&body) else {
        let text = "the body must be {\"userId\": \"...\"} and nothing else";
        let reply = Reply::error(400, "InvalidArgument", "input_invalid", text);
        return Ok(reply_response(reply));
    };
    let ask = PassOn {
        page_id: id,
        by: auth.owner_user_id().to_string(),
        to,
        admin: auth.has_users_admin(),
    };
    let reply = match crate::api::page_data::changes(&state).pass_on(ask).await {
        // Nothing else about the app: an admin may be asking.
        Ok(page) => Reply::ok(json!({
            "pageId": page.page_id,
            "title": page.title,
            "owner": {
                "userId": page.owner_user_id,
                "displayName": state.store.shown_name(&page.owner_user_id),
            },
        })),
        Err(no) => refused(no),
    };
    Ok(reply_response(reply))
}
