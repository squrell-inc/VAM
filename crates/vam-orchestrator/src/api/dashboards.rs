//! The routes of a person's named dashboards (AH-R405 to AH-R409). Scope `runs:write`, as for the
//! pins; an App key is refused by the allowlist (no row); a dashboard of someone else is 404.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, put};
use axum::Router;
use serde_json::{json, Value};

use super::pins::{bad, ids_of, order_answer, parse_body, typed};
use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::dashboards::{missing, Dashboard};
use crate::error::OrchestratorError;

const SCOPE: &str = "runs:write";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/dashboards", get(list).post(create))
        .route("/v1/dashboards/order", put(set_order))
        .route("/v1/dashboards/{id}", patch(rename).delete(delete))
}

fn dashboard_json(d: &Dashboard) -> Value {
    json!({ "dashboardId": d.dashboard_id, "name": d.name, "position": d.position })
}

fn name_of(raw: &Bytes) -> Result<String, ApiError> {
    parse_body(raw)?
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| bad("name must be a string"))
}

/// The saved dashboard, or 409 with the store's own word as `code`.
fn answer(
    status: StatusCode,
    saved: Result<Dashboard, OrchestratorError>,
) -> Result<Response, ApiError> {
    match saved {
        Ok(d) => Ok(json_http_response(status, dashboard_json(&d).to_string())),
        Err(OrchestratorError::Conflict(m)) => {
            let (code, message) = m.split_once(": ").unwrap_or(("conflict", &m));
            Ok(typed(StatusCode::CONFLICT, code, message))
        }
        Err(e) => Err(e.into()),
    }
}

async fn list(State(state): State<AppState>, auth: AuthContext) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListDashboards", SCOPE)?;
    let all = state.store.list_dashboards(auth.owner_user_id())?;
    let all: Vec<Value> = all.iter().map(dashboard_json).collect();
    Ok(json_http_response(
        StatusCode::OK,
        json!({ "dashboards": all }).to_string(),
    ))
}

async fn create(
    State(state): State<AppState>,
    auth: AuthContext,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CreateDashboard", SCOPE)?;
    let name = name_of(&raw)?;
    let made = state.store.create_dashboard(auth.owner_user_id(), &name);
    answer(StatusCode::CREATED, made)
}

async fn rename(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "UpdateDashboard", SCOPE)?;
    let name = name_of(&raw)?;
    let saved = state
        .store
        .rename_dashboard(auth.owner_user_id(), &id, &name)
        .and_then(|d| d.ok_or_else(missing));
    answer(StatusCode::OK, saved)
}

async fn set_order(
    State(state): State<AppState>,
    auth: AuthContext,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "OrderDashboards", SCOPE)?;
    let ids = ids_of(&parse_body(&raw)?, "dashboardIds")?;
    let saved = state
        .store
        .set_dashboard_order(auth.owner_user_id(), &ids)?;
    Ok(order_answer(
        saved,
        "dashboardIds",
        "every one of your named dashboards",
    ))
}

async fn delete(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeleteDashboard", SCOPE)?;
    if !state.store.delete_dashboard(auth.owner_user_id(), &id)? {
        return Err(missing().into());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
