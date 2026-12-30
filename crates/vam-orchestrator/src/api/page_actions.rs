//! `POST /v1/pages/{pageId}/actions/{name}/start` (OA-R7 to OA-R15): the first half of an
//! outside-effect action. It writes the `awaiting_confirm` record and answers with vamd's confirm
//! text; it sends nothing to the tool. `outside_action.rs` does the work.
//!
//! `POST /v1/pages/{pageId}/actions/confirm/{confirmId}` (OA-R18 to OA-R28): the owner's
//! decision. `outside_action_confirm.rs` does the work, in its own task so a caller who hangs up
//! does not leave the action half done.
//!
//! Scope `sessions:write`, as for lane 4's call route. An App key is refused by the allowlist
//! before it gets here. Errors carry the VamError shape plus `errorCode`.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use serde_json::Value;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::page_calls::reply_response;
use crate::api::{ensure_ready, AppState};
use crate::outside_action::{self, StartJob};
use crate::outside_action_confirm::{self, ConfirmJob, Decision};
use crate::page_calls::Reply;
use crate::page_share::{self, Access, Caller};

const SCOPE: &str = "sessions:write";
const MAX_KEY_CHARS: usize = 255;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/pages/{id}/actions/{name}/start", post(post_start))
        .route(
            "/v1/pages/{id}/actions/confirm/{confirm_id}",
            post(post_confirm),
        )
}

fn bad_request(code: &str, field: &str, message: &str) -> Response {
    reply_response(
        Reply::error(400, "InvalidArgument", code, message)
            .with("field", Value::String(field.to_string())),
    )
}

async fn post_start(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((page_id, name)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "StartPageAction", SCOPE)?;

    let Some(mut fields) = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
    else {
        return Ok(bad_request(
            "input_invalid",
            "",
            "the body must be a JSON object",
        ));
    };
    let values = match fields.remove("values") {
        None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
        Some(v @ Value::Object(_)) => v,
        Some(_) => {
            return Ok(bad_request(
                "input_invalid",
                "values",
                "values must be a map",
            ))
        }
    };
    let key = match fields.remove("idempotency_key") {
        Some(Value::String(k))
            if !k.is_empty()
                && k.chars().count() <= MAX_KEY_CHARS
                && k.chars().all(|c| !c.is_control()) =>
        {
            k
        }
        None | Some(Value::Null) => {
            return Ok(bad_request(
                "idempotency_key_missing",
                "idempotency_key",
                "idempotency_key is required",
            ))
        }
        Some(_) => {
            return Ok(bad_request(
                "idempotency_key_invalid",
                "idempotency_key",
                "idempotency_key is 1 to 255 printable characters",
            ))
        }
    };

    // Without access, a missing page (team-apps TA-R46). Who may read it and is not the owner
    // is told `owner_only` by the start.
    let caller = Caller {
        user_id: auth.owner_user_id(),
        app_key: auth.app_key().is_some(),
    };
    let page = match page_share::page_access(&state.store, &caller, &page_id)? {
        Some(Access::Owner(page) | Access::Viewer(page, _)) => page,
        None => return Ok(reply_response(crate::page_data::page_not_found())),
    };
    let reply = outside_action::start(StartJob {
        store: state.store.clone(),
        page,
        caller: auth.owner_user_id().to_string(),
        name,
        values,
        key,
    })
    .await;
    Ok(reply_response(reply))
}

async fn post_confirm(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((page_id, confirm_id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "ConfirmPageAction", SCOPE)?;
    let decision = serde_json::from_slice::<Value>(&body).ok().and_then(|v| {
        v.get("decision")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    let decision = match decision.as_deref() {
        Some("confirm") => Decision::Confirm,
        Some("cancel") => Decision::Cancel,
        _ => {
            return Ok(bad_request(
                "input_invalid",
                "decision",
                "decision must be `confirm` or `cancel`",
            ))
        }
    };
    let job = ConfirmJob {
        store: state.store.clone(),
        manager: state.manager.clone(),
        vault: state.vault.clone(),
        page_id,
        caller: auth.owner_user_id().to_string(),
        confirm_id,
        decision,
    };
    let reply = match tokio::spawn(outside_action_confirm::confirm(job)).await {
        Ok(reply) => reply,
        Err(_) => Reply::error(
            500,
            "Internal",
            "internal_error",
            "the confirm stopped unexpectedly",
        ),
    };
    Ok(reply_response(reply))
}
