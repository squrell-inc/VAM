//! `GET /v1/page-templates` and `POST /v1/page-templates/{pageId}/copy` (AP-R42 to AP-R44): the
//! org templates (set with `PUT /v1/pages/{id}/template`) and the copy a member makes of one.
//! Listing is scope `runs:write` and copying `sessions:write`; an App key is refused by the
//! allowlist before it gets here. A copy is a new Space of the caller's with the template's
//! agent and the template's pinned app files as its first commit, published as the caller's app
//! page. The data folder and the snapshot are never copied.

use std::sync::Mutex;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::ApiError;
use crate::api::page_calls::reply_response;
use crate::api::paging::{self, PageQuery};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::page_calls::Reply;
use crate::pages::PageRow;

const LIST_SCOPE: &str = "runs:write";
const COPY_SCOPE: &str = "sessions:write";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/page-templates", get(list_templates))
        .route("/v1/page-templates/{id}/copy", post(copy_template))
}

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// The agent a copy would run: the template's Space's agent, else the one the page recorded.
pub(crate) fn template_agent(state: &AppState, page: &PageRow) -> String {
    state
        .store
        .get_space(&page.owner_user_id, &page.space_id)
        .ok()
        .and_then(|s| s.agent_urn)
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| page.agent_urn.clone())
}

fn owner_name(state: &AppState, owner: &str) -> String {
    state
        .store
        .get_user(owner)
        .ok()
        .map(|u| {
            u.display_name
                .filter(|d| !d.trim().is_empty())
                .unwrap_or(u.username)
        })
        .unwrap_or_default()
}

async fn list_templates(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(page): Query<PageQuery>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state
        .pdp
        .authorize(&auth, "ListPageTemplates", LIST_SCOPE)?;
    let size = page.size()?;
    let after = paging::int_cursor(page.cursor("page-templates")?)?;
    let mut rows = state.store.list_templates(after, size + 1)?;
    let more = rows.len() > size;
    rows.truncate(size);
    let next = match (more, rows.last()) {
        (true, Some(last)) => paging::token("page-templates", &[last.seq.to_string()]),
        _ => String::new(),
    };
    let templates: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "pageId": r.page_id,
                "title": r.title,
                "ownerName": owner_name(&state, &r.owner_user_id),
                "agentUrn": template_agent(&state, r),
                "updatedAt": rfc3339(r.updated_at),
            })
        })
        .collect();
    Ok(json_http_response(
        StatusCode::OK,
        json!({
            "templates": templates,
            "pagination": { "nextPageToken": next },
        })
        .to_string(),
    ))
}

/// One copy at a time: a retry racing its first call finds the page the first one made.
static COPY_LOCK: Mutex<()> = Mutex::new(());

async fn copy_template(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "CopyPageTemplate", COPY_SCOPE)?;
    let key = require_idempotency_key(&headers)?;
    let value: Value = if body.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&body)
            .map_err(|e| OrchestratorError::InvalidContract(format!("invalid JSON body: {e}")))?
    };
    let raw_label = value.get("label").and_then(Value::as_str).unwrap_or("");

    let not_found = || {
        reply_response(Reply::error(
            404,
            "NotFound",
            "page_not_found",
            "template not found",
        ))
    };
    let Some(template) = state
        .store
        .get_page_any_owner(&id)?
        .filter(|p| p.kind == "app" && p.template_scope.as_deref() == Some("org"))
    else {
        return Ok(not_found());
    };
    let label = crate::spaces::clean_label(raw_label, &template.title)?;

    // Only a user who may run the template's agent (AP-R44); nothing is made before this.
    let agent_urn = template_agent(&state, &template);
    let caller = auth.owner_user_id().to_string();
    let runnable = !agent_urn.is_empty()
        && match state.store.get_agent_visible(&agent_urn, &caller, false) {
            Ok(_) => true,
            Err(
                OrchestratorError::NotFound(_)
                | OrchestratorError::PermissionDenied(_)
                | OrchestratorError::AgentAccessRequired { .. },
            ) => false,
            Err(e) => return Err(e.into()),
        };
    if !runnable {
        return Ok(reply_response(Reply::error(
            404,
            "NotFound",
            "agent_not_runnable",
            "you may not run this template's agent",
        )));
    }
    let Some(version) = state
        .store
        .get_page_version(&template.page_id, template.current_version)?
    else {
        return Ok(not_found());
    };

    let store = state.store.clone();
    let space_key = format!("tplcopy:{}:{key}", template.page_id);
    let (caller_in, agent_in) = (caller.clone(), agent_urn.clone());
    let done = tokio::task::spawn_blocking(move || -> Result<(String, String), ApiError> {
        let _guard = COPY_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let layout = crate::manager::drive9_layout();
        let space = store.create_space_once(&caller_in, &space_key, &agent_in, &label)?;
        // A retry of a finished copy: the Space already holds the page.
        if store.page_exists(&space.space_id, &template.path)? {
            let existing = store
                .list_pages(
                    &caller_in,
                    &crate::pages::PageFilter {
                        space_id: Some(&space.space_id),
                        kind: Some("app"),
                        after: None,
                    },
                    1,
                )?
                .into_iter()
                .next();
            if let Some(page) = existing {
                return Ok((space.space_id, page.page_id));
            }
        }
        let published = crate::page_publish::publish_copy(
            &store,
            &layout,
            &crate::page_publish::CopyRequest {
                template: &template,
                manifest_hash: &version.manifest_hash,
                owner: &caller_in,
                space_id: &space.space_id,
            },
        )
        .map_err(|e| {
            tracing::warn!("template copy of {} failed: {}", template.page_id, e.text());
            OrchestratorError::StorageUnavailable
        })?;
        Ok((space.space_id, published.page_id))
    })
    .await
    .map_err(|_| OrchestratorError::StorageUnavailable)??;
    Ok(json_http_response(
        StatusCode::OK,
        json!({ "spaceId": done.0, "pageId": done.1 }).to_string(),
    ))
}
