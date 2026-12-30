//! The org theme and brand fonts: six routes under `/v1/node/theme` (docs: orchestrator/api).
//! Anyone with `node:read` reads; `users:admin` writes. The theme is JSON; a font is raw WOFF2.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};
use vam_spec::v1::VamErrorCode;

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::app_rules;
use crate::error::OrchestratorError;
use crate::keys::USERS_ADMIN_SCOPE;
use crate::node_theme::{bundled_families, Theme, MAX_FONT_BYTES, MAX_THEME_BYTES};

/// Room above the 2 MiB font cap so the handler, not the extractor, answers 413.
const FONT_ROUTE_LIMIT: usize = MAX_FONT_BYTES + 64 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/node/theme", get(get_theme).put(put_theme))
        .route("/v1/node/theme/fonts", get(list_fonts))
        .route(
            "/v1/node/theme/fonts/{name}",
            get(get_font).put(put_font).delete(delete_font),
        )
        .layer(DefaultBodyLimit::max(FONT_ROUTE_LIMIT))
}

fn theme_view(state: &AppState) -> Result<Response, ApiError> {
    let (theme, at) = state.store.node_theme()?;
    let fonts = state.store.list_theme_fonts()?;
    let mut body = serde_json::to_value(&theme).unwrap_or_else(|_| json!({}));
    body["fonts"] = serde_json::to_value(&fonts).unwrap_or_else(|_| json!([]));
    body["bundledFonts"] = json!(bundled_families());
    body["appRules"] = json!(state.store.app_rules()?);
    if let Some(at) = at {
        body["updatedAt"] = json!(at);
    }
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

async fn get_theme(State(state): State<AppState>, auth: AuthContext) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetNodeTheme", "node:read")?;
    theme_view(&state)
}

async fn put_theme(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "PutNodeTheme", USERS_ADMIN_SCOPE)?;
    require_idempotency_key(&headers).map_err(ApiError::from)?;
    if body.len() > MAX_THEME_BYTES {
        return Err(OrchestratorError::InvalidContract("theme is over 96 KiB".into()).into());
    }
    let mut raw: Value = serde_json::from_slice(&body)
        .map_err(|e| OrchestratorError::InvalidContract(format!("body is not JSON: {e}")))?;
    // The rules are no part of the theme (FA-R203), and a refusal must not repeat their text.
    let rules = raw
        .as_object_mut()
        .and_then(|fields| fields.remove("appRules"))
        .map(|raw| app_rules::tidy(&raw))
        .transpose()?;
    let theme: Theme = serde_json::from_value(raw)
        .map_err(|e| OrchestratorError::InvalidContract(format!("theme: {e}")))?;
    state
        .store
        .put_node_theme(auth.owner_user_id(), &theme, rules.as_deref())?;
    theme_view(&state)
}

async fn list_fonts(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListThemeFonts", "node:read")?;
    let fonts = state.store.list_theme_fonts()?;
    Ok(json_http_response(
        StatusCode::OK,
        json!({ "fonts": fonts }).to_string(),
    ))
}

async fn get_font(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetThemeFont", "node:read")?;
    let (font, bytes) = state
        .store
        .theme_font(&name)?
        .ok_or_else(|| OrchestratorError::NotFound(format!("font `{name}` not found")))?;
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("font/woff2"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(etag) = HeaderValue::from_str(&format!("\"{}\"", font.digest)) {
        h.insert(header::ETAG, etag);
    }
    Ok(resp)
}

#[derive(Deserialize)]
struct FontQuery {
    family: Option<String>,
    weight: Option<String>,
    style: Option<String>,
}

async fn put_font(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(name): Path<String>,
    Query(q): Query<FontQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "PutThemeFont", USERS_ADMIN_SCOPE)?;
    require_idempotency_key(&headers).map_err(ApiError::from)?;
    if body.len() > MAX_FONT_BYTES {
        return Err(ApiError {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: VamErrorCode::ResourceExhausted,
            message: "font is over 2 MiB".into(),
            retryable: false,
            denials: Vec::new(),
        });
    }
    let missing =
        |what: &str| OrchestratorError::InvalidContract(format!("query `{what}` is required"));
    let family = q.family.ok_or_else(|| missing("family"))?;
    let weight = q.weight.ok_or_else(|| missing("weight"))?;
    let style = q.style.ok_or_else(|| missing("style"))?;
    let font =
        state
            .store
            .put_theme_font(auth.owner_user_id(), &name, &family, &weight, &style, &body)?;
    Ok(json_http_response(
        StatusCode::OK,
        serde_json::to_string(&font).unwrap_or_else(|_| "{}".into()),
    ))
}

async fn delete_font(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "DeleteThemeFont", USERS_ADMIN_SCOPE)?;
    state.store.delete_theme_font(auth.owner_user_id(), &name)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
