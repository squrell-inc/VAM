//! The pin routes (DB-R2 to DB-R6, DB-R8 to DB-R14): the dashboard's list of page cards, skill
//! tool cards and the Inbox. Scope `runs:write`; an App key is refused by the allowlist (no row,
//! so 403 by default); a pin the caller does not own is 404, exactly as a missing one.
//! Timestamps are unix seconds, as the Squrell-App client reads them.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::Router;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::page_share::{page_access, Access, Caller, Level};
use crate::pages::PageRow;
use crate::pins::{CreatePin, NewPin, PinRow, Place, DEFAULT_SIZE, INBOX_SIZE};

const SCOPE: &str = "runs:write";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/pins", get(list_pins).post(create_pin))
        .route("/v1/pins/order", put(set_order))
        .route(
            "/v1/pins/{id}/refresh",
            axum::routing::post(super::pin_refresh::refresh_pin),
        )
        .route(
            "/v1/pins/{id}/stored-call",
            get(super::pin_stored_call::get_stored_call)
                .put(super::pin_stored_call::put_stored_call)
                .delete(super::pin_stored_call::delete_stored_call),
        )
        .route(
            "/v1/pins/{id}",
            axum::routing::patch(patch_pin).delete(delete_pin),
        )
}

pub(crate) fn missing() -> ApiError {
    OrchestratorError::NotFound("pin not found".into()).into()
}

pub(super) fn bad(msg: &str) -> ApiError {
    OrchestratorError::InvalidContract(msg.to_string()).into()
}

/// A refusal whose body `code` is the host's own word (`already_pinned`, `order_mismatch`).
pub(crate) fn typed(status: StatusCode, code: &str, message: &str) -> Response {
    json_http_response(
        status,
        json!({ "code": code, "message": format!("{code}: {message}"), "retryable": false })
            .to_string(),
    )
}

pub(super) fn parse_body(raw: &Bytes) -> Result<Value, ApiError> {
    serde_json::from_slice(raw).map_err(|_| bad("the body must be JSON"))
}

/// `toolCard` of a pin, read from the run's stored card event; `None` when the run or event is
/// gone (DB-R10, DB-R11).
pub(crate) fn tool_card_json(state: &AppState, row: &PinRow) -> Option<Value> {
    let (run, call) = (row.run_id.as_deref()?, row.call_id.as_deref()?);
    let mut ev = state.store.find_tool_card_event(run, call).ok().flatten()?;
    // A stored call's last result replaces the run's (SR-R32); a data card is re-shaped and its
    // page drawn again from it (SR-R48).
    if let Some(view) = state
        .store
        .get_stored_call(&row.pin_id)
        .ok()
        .flatten()
        .and_then(|sc| crate::stored_refresh::stored_view(&state.store, &ev.template, &sc))
    {
        ev.data = view.data;
        ev.created_at = view.at;
        if let Some(page) = view.page {
            ev.page = page;
        }
    }
    if ev.template == crate::outbox::data_card::TEMPLATE_ID {
        // The built-in data card: its template, data and drawn page, no `jig` or `ir` (SR-R47).
        return Some(json!({
            "tool": ev.tool,
            "skill": ev.skill,
            "template": ev.template,
            "data": ev.data,
            "page": ev.page,
            "runId": run,
            "callId": call,
            "createdAt": ev.created_at,
        }));
    }
    Some(json!({
        "tool": ev.tool,
        "skill": ev.skill,
        "jig": ev.jig,
        "ir": ev.ir,
        "data": ev.data,
        "runId": run,
        "callId": call,
        "createdAt": ev.created_at,
    }))
}

/// The shared apps that the caller has pinned, by page id, for [`pin_json`].
type SharedPages = HashMap<String, (PageRow, Level)>;

fn caller_of(auth: &AuthContext) -> Caller<'_> {
    Caller {
        user_id: auth.owner_user_id(),
        app_key: auth.app_key().is_some(),
    }
}

fn shared_pages(state: &AppState, auth: &AuthContext) -> Result<SharedPages, ApiError> {
    Ok(state.store.pinned_shared_apps(&caller_of(auth))?)
}

/// `page` of a pin: the caller's own, else a shared app they have a level on now (team-apps
/// TA-R71). `None` for a page that is gone or that they have no level on any more (TA-R72).
fn pinned_page(state: &AppState, row: &PinRow, shared: &SharedPages) -> Option<(Value, i64)> {
    let page_id = row.page_id.as_deref()?;
    let (mut json, page) = match state.store.get_page(&row.user_id, page_id) {
        Ok(Some(page)) => (super::pages::page_json(state, &page), page),
        _ => {
            let (page, level) = shared.get(page_id)?;
            let json = super::pages::shared_app_json(state, page, *level);
            (json, page.clone())
        }
    };
    json["createdAt"] = json!(page.created_at);
    json["updatedAt"] = json!(page.updated_at);
    Some((json, page.updated_at))
}

fn pin_json(state: &AppState, row: &PinRow, shared: &SharedPages) -> Value {
    let mut out = json!({
        "pinId": row.pin_id,
        "kind": row.kind,
        "cols": row.size.cols(),
        "rows": row.size.rows(),
        "size": row.size.old_name(),
        "position": row.position,
        "dashboardId": row.dashboard_id,
        "sidebar": row.sidebar_position.is_some(),
        "sidebarPosition": row.sidebar_position,
        "pinnedAt": row.pinned_at,
        "refresh": {
            "state": row.refresh_state,
            "runId": row.refresh_run_id,
            "error": row.refresh_error,
            "refreshedAt": row.refreshed_at,
        },
        "updatedAt": row.refreshed_at.unwrap_or(row.pinned_at),
    });
    if let Some((page, updated_at)) = pinned_page(state, row, shared) {
        out["page"] = page;
        out["updatedAt"] = json!(row.refreshed_at.unwrap_or(updated_at));
    }
    if row.kind == "tool_card" {
        if let Some(card) = tool_card_json(state, row) {
            out["toolCard"] = card;
        }
    }
    out
}

fn etag_of(body: &str) -> String {
    let digest = Sha256::digest(body.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{hex}\"")
}

/// Whether the request's `If-None-Match` names the current tag (DB-R9).
fn if_none_match_hits(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|t| t.trim().trim_start_matches("W/") == etag)
        })
}

async fn list_pins(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListPins", SCOPE)?;
    let rows = state.store.list_pins(auth.owner_user_id())?;
    // The levels after the pins, so that an answer never shows more than the caller has now.
    let shared = shared_pages(&state, &auth)?;
    let pins: Vec<_> = rows.iter().map(|r| pin_json(&state, r, &shared)).collect();
    let body = json!({ "pins": pins }).to_string();
    let etag = etag_of(&body);
    let value = HeaderValue::from_str(&etag)
        .map_err(|_| OrchestratorError::Core("etag is not a header value".into()))?;
    let matches = if_none_match_hits(&headers, &etag);
    let mut resp = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        json_http_response(StatusCode::OK, body)
    };
    resp.headers_mut().insert(header::ETAG, value);
    Ok(resp)
}

/// The tool call's arguments from the run's thread log, copied byte-exact (DB-R6). `None` when
/// the log does not hold the call (nothing is invented).
async fn logged_arguments(
    state: &AppState,
    run_id: &str,
    call_id: &str,
) -> (String, Option<String>) {
    let (store, run, call) = (state.store.clone(), run_id.to_string(), call_id.to_string());
    tokio::task::spawn_blocking(move || crate::pins::logged_arguments(&store, &run, &call))
        .await
        .unwrap_or_default()
}

async fn create_pin(
    State(state): State<AppState>,
    auth: AuthContext,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CreatePin", SCOPE)?;
    let body = parse_body(&raw)?;
    let req = crate::pins::parse_create(&body).map_err(|m| bad(&m))?;
    let place = crate::pins::parse_new_place(&body).map_err(|m| bad(&m))?;
    let user = auth.owner_user_id();
    let inserted = match &req {
        CreatePin::Page { page_id, size } => {
            // Asked before the pins are looked at: someone without access gets the 404 of a
            // missing page, also when they still have a pin of it.
            match page_access(&state.store, &caller_of(&auth), page_id)? {
                None => return Err(OrchestratorError::NotFound("page not found".into()).into()),
                Some(Access::Viewer(_, Some(_))) => {
                    state.store.pin_shared_app(user, page_id, &place, *size)
                }
                Some(_) => state.store.pin_page(user, page_id, &place, *size),
            }
        }
        CreatePin::ToolCard {
            run_id,
            call_id,
            size,
        } => {
            state.store.require_run_owner(run_id, user)?;
            let event = state
                .store
                .find_tool_card_event(run_id, call_id)?
                .ok_or_else(|| OrchestratorError::NotFound("card not found".into()))?;
            let (space, args) = logged_arguments(&state, run_id, call_id).await;
            state.store.insert_pin(&NewPin {
                user_id: user,
                kind: "tool_card",
                size: size.unwrap_or(DEFAULT_SIZE),
                run_id: Some(run_id),
                call_id: Some(call_id),
                tool: Some(&event.tool),
                skill: Some(&event.skill),
                args_json: args.as_deref(),
                space_id: Some(&space).filter(|s| !s.is_empty()).map(|s| s.as_str()),
                place,
                ..Default::default()
            })
        }
        CreatePin::Inbox { size } => state.store.insert_pin(&NewPin {
            user_id: user,
            kind: "inbox",
            size: size.unwrap_or(INBOX_SIZE),
            place,
            ..Default::default()
        }),
    };
    match inserted {
        Ok(row) => Ok(json_http_response(
            StatusCode::CREATED,
            pin_json(&state, &row, &shared_pages(&state, &auth)?).to_string(),
        )),
        Err(OrchestratorError::Conflict(m)) => Ok(typed(
            StatusCode::CONFLICT,
            "already_pinned",
            m.trim_start_matches("already_pinned: "),
        )),
        Err(e) => Err(e.into()),
    }
}

async fn patch_pin(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "UpdatePin", SCOPE)?;
    let body = parse_body(&raw)?;
    let size = crate::pins::parse_size(&body).map_err(|m| bad(&m))?;
    let place = crate::pins::parse_place(&body).map_err(|m| bad(&m))?;
    if size.is_none() && place == Place::default() {
        return Err(bad(
            "cols and rows, size, dashboardId or sidebar is required",
        ));
    }
    let row = state
        .store
        .change_pin(auth.owner_user_id(), &id, &place, size)?
        .ok_or_else(missing)?;
    Ok(json_http_response(
        StatusCode::OK,
        pin_json(&state, &row, &shared_pages(&state, &auth)?).to_string(),
    ))
}

async fn set_order(
    State(state): State<AppState>,
    auth: AuthContext,
    raw: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "OrderPins", SCOPE)?;
    let body = parse_body(&raw)?;
    let ids = ids_of(&body, "pinIds")?;
    let user = auth.owner_user_id();
    let (saved, which) = match body.get("list") {
        None => (
            state.store.set_pin_order(user, &ids)?,
            "every one of your pins",
        ),
        Some(list) if list == "sidebar" => (
            state.store.set_sidebar_order(user, &ids)?,
            "every pin in the sidebar",
        ),
        Some(_) => return Err(bad("list must be sidebar")),
    };
    Ok(order_answer(saved, "pinIds", which))
}

/// The list of ids that an order body holds under `key`.
pub(super) fn ids_of(body: &Value, key: &str) -> Result<Vec<String>, ApiError> {
    body.get(key)
        .and_then(Value::as_array)
        .and_then(|ids| ids.iter().map(|v| v.as_str().map(str::to_string)).collect())
        .ok_or_else(|| bad(&format!("{key} must be a list of strings")))
}

/// 204, or 400 `order_mismatch` when the ids were not exactly those to order.
pub(super) fn order_answer(saved: bool, key: &str, which: &str) -> Response {
    if saved {
        return StatusCode::NO_CONTENT.into_response();
    }
    typed(
        StatusCode::BAD_REQUEST,
        "order_mismatch",
        &format!("{key} must name {which} exactly once"),
    )
}

async fn delete_pin(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeletePin", SCOPE)?;
    if state.store.delete_pin(auth.owner_user_id(), &id)? {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(missing())
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt as _;
    use tower::ServiceExt;

    use super::*;
    use crate::api::tests::{Api, MEMBER};
    use crate::page_share::{now_secs, Audience};
    use crate::pages::NewVersion;

    /// An app of `olga` in its own place, shared with nobody.
    fn app_of_olga(api: &Api) -> String {
        let id = api
            .store
            .publish_page_version(&NewVersion {
                owner_user_id: "olga",
                space_id: "sp_work",
                path: "apps/snacks/app.blocks",
                kind: "app",
                title: "Snack money",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:x",
                agent_version: "1.0.0",
                thread_id: "th_1",
                manifest_hash: "h1",
                source_manifest: None,
                run_id: "run-1",
                call_id: "call-1",
                bytes_total: 1,
                asset_count: 0,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap()
            .page_id;
        let conn = api.store.pages_conn().unwrap();
        crate::app_place::make_place_in(&conn, "sp_place", "olga", &id).unwrap();
        conn.execute(
            "UPDATE pages SET space_id = 'sp_place' WHERE page_id = ?1",
            [&id],
        )
        .unwrap();
        id
    }

    /// Gives `ada` this level by name, or ends her access.
    fn give(api: &Api, page: &str, level: Option<Level>) {
        let to = Audience {
            audience: if level.is_some() { "users" } else { "owner" }.into(),
            org_level: None,
            people: level
                .map(|l| ("ada".to_string(), Some(l)).into())
                .into_iter()
                .collect(),
        };
        assert!(api.store.save_page_audience("olga", page, &to).unwrap());
    }

    /// Status, `ETag` and the body byte for byte of a request of `ada`.
    async fn ask(
        api: &Api,
        method: &str,
        uri: &str,
        body: &Value,
        if_none_match: &str,
    ) -> (u16, String, String) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {MEMBER}"))
            .header("content-type", "application/json")
            .header("idempotency-key", "pins")
            .header("if-none-match", if_none_match);
        let body = match body {
            Value::Null => Body::empty(),
            body => Body::from(body.to_string()),
        };
        let answer = api.app.clone().oneshot(request.body(body).unwrap()).await;
        let answer = answer.unwrap();
        let status = answer.status().as_u16();
        let etag = answer
            .headers()
            .get(header::ETAG)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let bytes = answer.into_body().collect().await.unwrap().to_bytes();
        (status, etag, String::from_utf8(bytes.to_vec()).unwrap())
    }

    async fn post(api: &Api, page: &str) -> (u16, String) {
        let body = json!({ "kind": "page", "pageId": page });
        let (status, _, body) = ask(api, "POST", "/v1/pins", &body, "").await;
        (status, body)
    }

    /// The tag and the only pin of `ada`'s list.
    async fn listed(api: &Api, if_none_match: &str) -> (String, Value) {
        let (status, etag, body) = ask(api, "GET", "/v1/pins", &Value::Null, if_none_match).await;
        assert_eq!(status, 200, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        (etag, body["pins"][0].clone())
    }

    /// Team-apps TA-R70: without a level an app answers as no page does, with a pin or without.
    #[tokio::test]
    async fn a_pin_of_an_app_without_a_level_answers_as_for_no_page() {
        let api = Api::new();
        let app = app_of_olga(&api);
        let unknown = post(&api, "pg_none").await;
        assert_eq!(unknown.0, 404, "{}", unknown.1);
        assert_eq!(post(&api, &app).await, unknown);

        give(&api, &app, Some(Level::Look));
        let (status, body) = post(&api, &app).await;
        assert_eq!(status, 201, "{body}");
        let (status, body) = post(&api, &app).await;
        assert_eq!(status, 409, "{body}");
        give(&api, &app, None);
        assert_eq!(post(&api, &app).await, unknown);
    }

    /// Team-apps TA-R71, TA-R72: the answer and its tag follow the level and the title, and no
    /// read is counted.
    #[tokio::test]
    async fn a_colleagues_pin_follows_the_level_and_counts_no_read() {
        let api = Api::new();
        let app = app_of_olga(&api);
        give(&api, &app, Some(Level::Look));
        let (status, body) = post(&api, &app).await;
        assert_eq!(status, 201, "{body}");
        api.store
            .pin_page("olga", &app, &Default::default(), None)
            .unwrap();
        let owners = api.store.list_pins("olga").unwrap();
        let (look, pin) = listed(&api, "").await;
        assert_eq!(pin["page"]["level"], "look", "{pin}");
        assert_eq!(pin["page"]["title"], "Snack money");
        assert!(pin["page"]["createdAt"].is_i64(), "{pin}");
        assert_eq!(pin["updatedAt"], pin["page"]["updatedAt"]);
        for left_out in ["spaceId", "path", "originThreadId"] {
            assert!(pin["page"].get(left_out).is_none(), "{left_out}: {pin}");
        }

        give(&api, &app, Some(Level::Use));
        let (used, pin) = listed(&api, &look).await;
        assert_ne!(used, look);
        assert_eq!(pin["page"]["level"], "use", "{pin}");

        api.store
            .pages_conn()
            .unwrap()
            .execute("UPDATE pages SET title = 'Tea money'", [])
            .unwrap();
        let (renamed, pin) = listed(&api, &used).await;
        assert_ne!(renamed, used);
        assert_eq!(pin["page"]["title"], "Tea money", "{pin}");

        give(&api, &app, None);
        let (ended, pin) = listed(&api, &renamed).await;
        assert_ne!(ended, renamed);
        assert!(pin.get("page").is_none(), "{pin}");
        assert!(!pin.to_string().contains("money"), "{pin}");
        assert_eq!(pin["updatedAt"], pin["pinnedAt"]);
        let uri = format!("/v1/pins/{}", pin["pinId"].as_str().unwrap());
        let (status, _, body) = ask(&api, "PATCH", &uri, &json!({ "size": "l" }), "").await;
        assert_eq!(status, 200, "{body}");
        assert!(!body.contains("money"), "{body}");

        // TA-R73: without a level the pin still moves, orders and goes, for this person alone.
        let moved = json!({ "dashboardId": null });
        let (status, _, body) = ask(&api, "PATCH", &uri, &moved, "").await;
        assert_eq!(status, 200, "{body}");
        for list in [Value::Null, json!("sidebar")] {
            let mut order = json!({ "pinIds": [pin["pinId"]] });
            if !list.is_null() {
                order["list"] = list;
            }
            let (status, _, body) = ask(&api, "PUT", "/v1/pins/order", &order, "").await;
            assert_eq!(status, 204, "{body}");
        }
        let (status, _, body) = ask(&api, "DELETE", &uri, &Value::Null, "").await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(api.store.list_pins("olga").unwrap(), owners);

        let readers = api.store.list_page_readers(&app, now_secs()).unwrap();
        assert!(readers.is_empty(), "{readers:?}");
    }

    #[test]
    fn the_etag_is_the_sha256_of_the_body_and_a_matching_tag_hits() {
        let body = r#"{"pins":[]}"#;
        let tag = etag_of(body);
        assert_eq!(tag.len(), 66, "quoted sha256 hex");
        assert_eq!(tag, etag_of(body));
        assert_ne!(tag, etag_of(r#"{"pins":[{}]}"#));
        let mut h = HeaderMap::new();
        assert!(!if_none_match_hits(&h, &tag));
        h.insert(header::IF_NONE_MATCH, HeaderValue::from_str(&tag).unwrap());
        assert!(if_none_match_hits(&h, &tag));
        h.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&format!("\"old\", {tag}")).unwrap(),
        );
        assert!(if_none_match_hits(&h, &tag));
        h.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"old\""));
        assert!(!if_none_match_hits(&h, &tag));
    }
}
