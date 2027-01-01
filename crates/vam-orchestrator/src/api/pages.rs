//! The page routes (PG-R22 to PG-R27, PG-R48 to PG-R50): list, read, versions, assets and delete
//! for the pages `page_publish` stored. Scope `runs:write`; an App key is refused by the
//! allowlist before it gets here; a page the caller may not reach is 404, exactly as a missing
//! one. The template routes (AP-R39, AP-R41) are in the same scope. Reads come from the page
//! manifest in the content store: no VM runs.
//!
//! Share links (SL-R2 to SL-R21): a page and its assets are read by the owner or, through
//! `page_share::page_access`, by the audience the owner set. A viewer gets a trimmed body and only
//! the current version. The versions list, delete, the template routes and the audience routes are
//! owner only. A colleague with a level reads the newest version of a shared app and finds it under
//! `?shared=true` (team-apps TA-R50, TA-R52); its files, thread and older data stay the owner's.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::Router;
use serde_json::{json, Value};
use tower_http::compression::predicate::SizeAbove;
use tower_http::compression::CompressionLayer;
use vam_spec::small_app::is_small_app;
use vam_spec::v1::VamErrorCode;
use vam_spec::widget_size::WidgetSize;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::page_calls::reply_response;
use crate::api::page_data::bad_version;
use crate::api::paging::{self, PageQuery};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::error::OrchestratorError;
use crate::page_calls::Reply;
use crate::page_data::{looking, page_not_found, Refusal};
use crate::page_publish::{self, DrawError};
use crate::page_share::{self, Access, Audience, Caller, Level, Named};
use crate::pages::{PageFilter, PageRow, VersionRow};

pub(super) const SCOPE: &str = "runs:write";

/// Packs an answer of 1 KB or more with gzip for a caller that accepts it (AL-R105). Only for the
/// two routes that answer with a whole page; neither streams.
pub(super) fn packed() -> CompressionLayer<SizeAbove> {
    CompressionLayer::new().compress_when(SizeAbove::new(1024))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/pages", get(list_pages))
        .route(
            "/v1/pages/{id}",
            get(get_page).layer(packed()).delete(delete_page),
        )
        .route(
            "/v1/pages/{id}/template",
            put(put_template).delete(delete_template),
        )
        .route("/v1/pages/{id}/versions", get(list_versions))
        .route(
            "/v1/pages/{id}/activity",
            get(crate::api::page_activity::get_activity),
        )
        .route(
            "/v1/pages/{id}/audience",
            get(get_audience).put(put_audience),
        )
        .route("/v1/pages/{id}/assets/{*path}", get(get_asset))
}

pub(super) fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

fn missing() -> ApiError {
    OrchestratorError::NotFound("page not found".into()).into()
}

fn bad(msg: &str) -> ApiError {
    OrchestratorError::InvalidContract(msg.to_string()).into()
}

/// The page as its owner sees it. A moved app has no `spaceId`: its own place is never named
/// (team-apps TA-R14).
pub(crate) fn page_json(state: &AppState, row: &PageRow) -> Value {
    let mut page = every_page_json(state, row);
    // Left out too when the store can't say.
    if !matches!(state.store.is_app_place(&row.space_id), Ok(false)) {
        if let Some(o) = page.as_object_mut() {
            o.remove("spaceId");
            // The app may have been passed on: a chat of an earlier owner is not the new
            // owner's to see (team-apps TA-R203).
            let theirs = state
                .store
                .owns_thread(&row.owner_user_id, &row.origin_thread_id);
            // An empty id names no chat, so it stays.
            if !row.origin_thread_id.is_empty() && !matches!(theirs, Ok(true)) {
                o.remove("originThreadId");
            }
        }
    }
    page
}

fn every_page_json(state: &AppState, row: &PageRow) -> Value {
    let name = crate::delegation::agent_label(&state.store, &row.owner_user_id, &row.agent_urn);
    let display = state.store.shown_name(&row.owner_user_id);
    json!({
        "pageId": row.page_id,
        "kind": row.kind,
        "title": row.title,
        "size": row.size.map(WidgetSize::old_name),
        "spaceId": row.space_id,
        "path": row.path,
        "agent": { "urn": row.agent_urn, "name": name },
        "owner": { "userId": row.owner_user_id, "displayName": display },
        "currentVersion": row.current_version,
        // DB class A: the thread the page was published from, so "open in chat" can open it.
        "originThreadId": row.origin_thread_id,
        "createdAt": rfc3339(row.created_at),
        "updatedAt": rfc3339(row.updated_at),
        "templateScope": row.template_scope,
    })
}

/// The page, only when the caller owns it.
fn owned(state: &AppState, auth: &AuthContext, id: &str) -> Result<PageRow, ApiError> {
    state
        .store
        .get_page(auth.owner_user_id(), id)?
        .ok_or_else(missing)
}

/// The page and how the caller may read it: as the owner or, through the audience, as a viewer.
/// Every refusal is the missing-page 404. Read fresh on each call (SL-R5).
fn reach(state: &AppState, auth: &AuthContext, id: &str) -> Result<Access, ApiError> {
    let caller = Caller {
        user_id: auth.owner_user_id(),
        app_key: auth.app_key().is_some(),
    };
    page_share::page_access(&state.store, &caller, id)?.ok_or_else(missing)
}

/// `<appUrl>/p/<pageId>` from the node's `appUrl` (`node_notify.rs`), or null when none is set.
fn share_url(state: &AppState, page_id: &str) -> Result<Option<String>, ApiError> {
    let (settings, _) = state.store.node_notify_settings()?;
    Ok(settings
        .app_url
        .map(|u| format!("{}/p/{page_id}", u.trim_end_matches('/'))))
}

/// A viewer's page: no Space and no path (SL-R10).
fn viewer_page_json(state: &AppState, row: &PageRow) -> Value {
    let mut page = page_json(state, row);
    if let Some(o) = page.as_object_mut() {
        o.remove("spaceId");
        o.remove("path");
    }
    page
}

/// A colleague's view of a shared app (team-apps TA-R50): their level, and also no thread, which
/// names a chat of the owner.
pub(super) fn shared_app_json(state: &AppState, row: &PageRow, level: Level) -> Value {
    let mut page = viewer_page_json(state, row);
    if let Some(o) = page.as_object_mut() {
        o.remove("originThreadId");
        o.insert("level".into(), json!(level.as_str()));
    }
    page
}

/// `?version=n`: absent is the current version; a non-number is 400.
fn version_query(extra: &HashMap<String, String>, current: i64) -> Result<i64, ApiError> {
    match extra
        .get("version")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
    {
        None => Ok(current),
        Some(raw) => raw
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 1)
            .ok_or_else(|| bad("version must be a whole number from 1")),
    }
}

fn version_row(state: &AppState, page: &PageRow, version: i64) -> Result<VersionRow, ApiError> {
    state
        .store
        .get_page_version(&page.page_id, version)?
        .ok_or_else(missing)
}

async fn list_pages(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(page): Query<PageQuery>,
    Query(extra): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListPages", SCOPE)?;
    let size = page.size()?;
    let after = paging::int_cursor(page.cursor("pages")?)?;
    let kind = extra
        .get("kind")
        .map(String::as_str)
        .filter(|k| !k.is_empty());
    if let Some(kind) = kind {
        if !crate::pages::KINDS.contains(&kind) {
            return Err(bad("kind must be card, document, deck or app"));
        }
    }
    let space = extra
        .get("spaceId")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    if extra.get("shared").is_some_and(|s| s == "true") {
        // A shared app names no workspace.
        let caller = Caller {
            user_id: auth.owner_user_id(),
            app_key: auth.app_key().is_some(),
        };
        let mut rows = match space.is_none() && kind.is_none_or(|k| k == "app") {
            true => state.store.list_shared_apps(&caller, after, size + 1)?,
            false => Vec::new(),
        };
        let more = rows.len() > size;
        rows.truncate(size);
        let last = rows.last().filter(|_| more).map(|(page, _)| page.seq);
        let pages = rows
            .iter()
            .map(|(page, level)| shared_app_json(&state, page, *level))
            .collect();
        return Ok(listed(pages, last));
    }
    let filter = PageFilter {
        space_id: space,
        kind,
        after,
    };
    // A place is listed as a workspace that doesn't exist (team-apps TA-R22).
    let in_a_place = match space {
        Some(space) => state.store.is_app_place(space)?,
        None => false,
    };
    let mut rows = match in_a_place {
        true => Vec::new(),
        false => state
            .store
            .list_pages(auth.owner_user_id(), &filter, size + 1)?,
    };
    let more = rows.len() > size;
    rows.truncate(size);
    let last = rows.last().filter(|_| more).map(|page| page.seq);
    let pages = rows.iter().map(|r| page_json(&state, r)).collect();
    Ok(listed(pages, last))
}

/// A page of the list; `last` is the `seq` to go on after, when there is more.
fn listed(pages: Vec<Value>, last: Option<i64>) -> Response {
    let next = match last {
        Some(seq) => paging::token("pages", &[seq.to_string()]),
        None => String::new(),
    };
    json_http_response(
        StatusCode::OK,
        json!({ "pages": pages, "pagination": { "nextPageToken": next } }).to_string(),
    )
}

/// `?since=<version>.<change>`: whether the app has news, answered from the database alone: no
/// machine, no history file, no stay and no entry among the readers (team-apps TA-R55). The access
/// check is first, so that someone without access learns nothing from a bad `since` (TA-R46).
fn news(
    state: &AppState,
    auth: &AuthContext,
    id: &str,
    since: &str,
    extra: &HashMap<String, String>,
) -> Result<Response, ApiError> {
    let (Access::Owner(page) | Access::Viewer(page, _)) = reach(state, auth, id)?;
    let number = |raw: &str| {
        let digits = raw.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| raw.parse::<u64>().ok()).flatten()
    };
    let sent = since
        .split_once('.')
        .and_then(|(version, change)| Some((number(version)?, number(change)?)));
    let alone = !extra.contains_key("version") && !extra.contains_key("dataVersion");
    let Some(sent) = sent.filter(|_| alone && page.kind == "app") else {
        let text = "since must be <version>.<change> of an app, with no version or dataVersion";
        let reply = Reply::error(400, "InvalidArgument", "input_invalid", text.to_string());
        return Ok(reply_response(reply.with("field", json!("since"))));
    };
    let (version, change) = (page.current_version, state.store.change_no(id)?);
    if (Ok(sent.0), Ok(sent.1)) == (u64::try_from(version), u64::try_from(change)) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let body = json!({ "version": version, "change": change }).to_string();
    Ok(json_http_response(StatusCode::OK, body))
}

async fn get_page(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    Query(extra): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetPage", SCOPE)?;
    if let Some(since) = extra.get("since") {
        return news(&state, &auth, &id, since, &extra);
    }
    let data_version = match extra.get("dataVersion") {
        None => None,
        Some(raw) => match raw.trim().parse::<u64>().ok().filter(|n| *n >= 1) {
            None => return Ok(bad_version("dataVersion")),
            number => number,
        },
    };
    // Only an owner looks at older data, and only an app has any (DS-R306, DS-R312).
    if data_version.is_some() {
        let own = state.store.get_page(auth.owner_user_id(), &id)?;
        if own.is_none_or(|page| page.kind != "app") {
            return Ok(reply_response(page_not_found()));
        }
    }
    let (page, viewer, level) = match reach(&state, &auth, &id)? {
        Access::Owner(page) => (page, false, None),
        Access::Viewer(page, level) => (page, true, level),
    };
    let version = version_query(&extra, page.current_version)?;
    // A viewer reads the current version only (SL-R11).
    if viewer && version != page.current_version {
        return Err(missing());
    }
    let row = version_row(&state, &page, version)?;
    let layout = crate::app_call::node_layout();
    let (space, hash) = (page.space_id.clone(), row.manifest_hash.clone());
    // A page is drawn here from its stored sources, with the org theme and the clock.
    let theme = crate::app_call_page::node_theme(&state.store);
    let is_app = page.kind == "app";
    let mut looked = None;
    let (stored, files, effects) = if is_app {
        // An app is drawn from its pinned page.blocks with the newest data (AP-R35, PG-R47); a
        // page open starts no machine.
        let data = match data_version {
            None => app_data(&state, &page)?,
            Some(number) => {
                let (store, layout) = (state.store.clone(), layout.clone());
                let (row, hash) = (page.clone(), hash.clone());
                let look = tokio::task::spawn_blocking(move || {
                    looking::look(&store, &layout, &row, &hash, number)
                });
                match look.await.unwrap_or(Err(Refusal::Storage)) {
                    Ok(look) => {
                        looked = Some(look.data);
                        look.picture
                    }
                    Err(refusal) => {
                        return Ok(reply_response(
                            refusal.reply(&state.store, auth.owner_user_id()),
                        ))
                    }
                }
            }
        };
        let (layout_for_effects, space_for_effects, hash_for_effects) =
            (layout.clone(), space.clone(), hash.clone());
        // The names and sizes of the source files are the owner's to see.
        let files = if viewer {
            None
        } else {
            let (layout, space, hash) = (layout.clone(), space.clone(), hash.clone());
            let read = tokio::task::spawn_blocking(move || {
                page_publish::read_app_files(&layout, &space, &hash)
            })
            .await
            .map_err(|_| OrchestratorError::StorageUnavailable)?
            .map_err(|e| {
                tracing::warn!("page {id} version {version} not readable: {e}");
                OrchestratorError::StorageUnavailable
            })?;
            Some(read)
        };
        // A page read, and so a widget, shows the first screen (FA-R261).
        let drawn = page_publish::read_app_widget_guarded(
            layout,
            space,
            hash,
            page.path.clone(),
            data,
            theme,
        )
        .await;
        let stored = match opened(&id, version, "drawn", true, drawn) {
            Ok(stored) => stored,
            Err(reason) => return Ok(unopened(reason.filter(|_| !viewer))),
        };
        // OA-R6: the names of the outside actions this version declares (names only).
        let effects = if viewer {
            // A small app, the only kind that is shared, has no outside action.
            Vec::new()
        } else {
            let (layout, space, hash) = (layout_for_effects, space_for_effects, hash_for_effects);
            tokio::task::spawn_blocking(move || app_effect_names(&layout, &space, &hash))
                .await
                .map_err(|_| OrchestratorError::StorageUnavailable)?
        };
        (stored, files, Some(effects))
    } else {
        let read = page_publish::read_version_guarded(layout, space, hash, theme).await;
        // A card is drawn on open; a document or a deck is only read.
        let stored = match opened(&id, version, "readable", page.kind == "card", read) {
            Ok(stored) => stored,
            Err(reason) => return Ok(unopened(reason.filter(|_| !viewer))),
        };
        (stored, None, None)
    };
    let assets = asset_list(&stored);
    let mut clean = stored.clean;
    let mut body = if viewer {
        // The cleaner's warnings are the owner's to see (SL-R10).
        if let Some(o) = clean.as_object_mut() {
            o.insert("warnings".into(), json!([]));
        }
        state.store.log_page_read(
            &page.page_id,
            crate::owner::resolved_owner(auth.owner_user_id()),
            version,
        );
        let shown = match level.filter(|_| is_app) {
            Some(level) => shared_app_json(&state, &page, level),
            None => viewer_page_json(&state, &page),
        };
        json!({ "viewerMode": "viewer", "page": shown })
    } else {
        json!({
            "viewerMode": "owner",
            "page": page_json(&state, &page),
            "audience": page.audience,
            "shareUrl": share_url(&state, &page.page_id)?,
        })
    };
    body["version"] = json!({
        "version": row.version,
        "createdAt": rfc3339(row.created_at),
        "html": stored.html,
        "clean": clean,
        "assets": assets,
    });
    if let Some(data) = looked {
        body["data"] = data;
    }
    // Who can press a shared app is told once that what they type is kept (team-apps TA-R185).
    if is_app {
        let reader = crate::owner::resolved_owner(auth.owner_user_id());
        // The owner can always press an approvers-only button (team-apps TA-R177).
        let approver = !viewer || state.store.page_approver(&page.page_id, reader)?;
        body["page"]["approver"] = json!(approver);
        let note = state
            .store
            .typed_values_note(&page.page_id, reader, level)?;
        if let Some(note) = note {
            body["page"]["typedValuesNote"] = json!(note);
        }
    }
    if let Some(effects) = effects {
        body["version"]["effects"] = json!(effects);
    }
    if let Some(files) = files {
        body["version"]["files"] = files
            .iter()
            .map(|(path, bytes)| json!({ "path": path, "bytes": bytes }))
            .collect::<Vec<_>>()
            .into();
    }
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

/// The `reason` for a drawing that went over its time limit or crashed (AR-R5).
const DRAWING_FAILED: &str = "Drawing this page took more than 5 seconds or failed.";

/// What the guarded read or drawing of a page gave: the version, or why the page cannot open. The
/// error holds the text its owner may read, only when the page itself is the cause (AR-R4 to
/// AR-R6). `drawn` says the page is drawn on open, so that a timeout or crash is the drawing's.
fn opened(
    id: &str,
    version: i64,
    what: &str,
    drawn: bool,
    outcome: Result<Result<page_publish::StoredVersion, DrawError>, ()>,
) -> Result<page_publish::StoredVersion, Option<String>> {
    match outcome {
        Ok(Ok(stored)) => Ok(stored),
        Ok(Err(e)) => {
            tracing::warn!("page {id} version {version} not {what}: {e}");
            match e {
                DrawError::Page(reason) => Err(Some(reason)),
                DrawError::Storage(_) => Err(None),
            }
        }
        // The guard has already logged it.
        Err(()) => Err(drawn.then(|| DRAWING_FAILED.to_string())),
    }
}

/// Today's 503 for a page that cannot open, with the owner's `reason` when there is one.
fn unopened(reason: Option<String>) -> Response {
    ApiError::from(OrchestratorError::StorageUnavailable).into_response_with_reason(reason)
}

/// The `effects` names of the `page.json` a version pins; empty when it has none or cannot be read.
fn app_effect_names(layout: &vam_storage::Drive9Layout, space: &str, hash: &str) -> Vec<String> {
    page_publish::read_app_file(layout, space, hash, crate::app_manifest::MANIFEST_FILE)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|v| crate::app_manifest::validate(&v).ok())
        .map(|m| m.effects)
        .unwrap_or_default()
}

fn asset_list(stored: &page_publish::StoredVersion) -> Vec<Value> {
    stored
        .assets
        .iter()
        .map(|a| {
            json!({
                "path": a.path,
                "contentType": a.content_type,
                "bytes": a.bytes,
                "sha256": a.sha256,
            })
        })
        .collect()
}

/// The data an app page opens with (AP-R35). While a session is live in the Space (an app session
/// or an agent run's) the `state` of the newest successful call on the page wins, as the guest's
/// files are not read; otherwise, and when no call state is kept, the snapshot file at the
/// workspace HEAD. With neither, the page draws its empty state.
/// With no live session and a kept `snapshot_manifest`, that stored snapshot is the data (DF-R25).
pub(crate) fn app_data(
    state: &AppState,
    page: &crate::pages::PageRow,
) -> Result<page_publish::AppData, OrchestratorError> {
    crate::app_call_page::open_data(&state.store, page)
}

/// The versions of a page: for its owner, and for who may change the shared app (TA-R150).
async fn list_versions(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListPageVersions", SCOPE)?;
    let (page, owner) = match reach(&state, &auth, &id)? {
        Access::Owner(page) => (page, true),
        Access::Viewer(page, Some(Level::Change)) => (page, false),
        Access::Viewer(..) => return Err(missing()),
    };
    // Of an app in its own place, a run of an earlier owner is not named (team-apps TA-R203).
    let placed = state.store.is_app_place(&page.space_id)?;
    let theirs = |run_id: &str| {
        state
            .store
            .run_owner_user_id(run_id)
            .is_ok_and(|owner| crate::owner::resolved_owner(&owner) == page.owner_user_id.as_str())
    };
    let versions: Vec<Value> = state
        .store
        .list_page_versions(&page.page_id)?
        .iter()
        .map(|v| {
            let mut version = json!({
                "version": v.version,
                "createdAt": rfc3339(v.created_at),
                "bytesTotal": v.bytes_total,
            });
            if let Some(o) = version.as_object_mut() {
                if owner && (!placed || theirs(&v.run_id)) {
                    o.insert("runId".into(), json!(v.run_id));
                }
                if let Some(person) = &v.published_by {
                    let name = state.store.shown_name(person);
                    o.insert(
                        "publishedBy".into(),
                        json!({ "userId": person, "displayName": name }),
                    );
                }
                if let Some(from) = v.made_from {
                    o.insert("madeFrom".into(), json!(from));
                }
            }
            version
        })
        .collect();
    Ok(json_http_response(
        StatusCode::OK,
        json!({ "versions": versions }).to_string(),
    ))
}

async fn get_asset(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((id, path)): Path<(String, String)>,
    Query(extra): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetPageAsset", SCOPE)?;
    let (page, viewer) = match reach(&state, &auth, &id)? {
        Access::Owner(page) => (page, false),
        Access::Viewer(page, _) => (page, true),
    };
    // An app page has no assets route (the files of an app version are in the page body).
    if page.kind == "app" {
        return Err(missing());
    }
    let version = version_query(&extra, page.current_version)?;
    if viewer && version != page.current_version {
        return Err(missing());
    }
    let row = version_row(&state, &page, version)?;
    let layout = crate::manager::drive9_layout();
    let (space, hash) = (page.space_id.clone(), row.manifest_hash.clone());
    let found = page_publish::read_asset_guarded(layout, space, hash, path.clone())
        .await
        .map_err(|_| OrchestratorError::StorageUnavailable)?
        .map_err(|e| {
            tracing::warn!("page {id} asset {path} not readable: {e}");
            OrchestratorError::StorageUnavailable
        })?;
    let Some((bytes, content_type)) = found else {
        return Err(missing());
    };
    if !page_publish::ASSET_TYPES.contains(&content_type.as_str()) {
        return Err(ApiError {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            code: VamErrorCode::InvalidArgument,
            message: "the asset is not of a type pages may serve".into(),
            retryable: false,
            denials: Vec::new(),
        });
    }
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    // A viewer's access is checked on every read (SL-R5), so their browser must not keep a copy.
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if viewer {
            "private, no-store"
        } else {
            "private, immutable"
        }),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
}

async fn delete_page(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeletePage", SCOPE)?;
    let owner = auth.owner_user_id();
    let space = match state.store.get_page(owner, &id)? {
        Some(page) => page.space_id,
        // The page is gone, and the rest of its delete was cut off (DS-R340).
        None => state
            .store
            .started_removal(&id)?
            .filter(|mark| mark.owner_user_id == crate::owner::resolved_owner(owner))
            .map(|mark| mark.space_id)
            .ok_or_else(missing)?,
    };
    let asker = Asker {
        user_id: crate::owner::resolved_owner(owner).to_string(),
        as_admin: false,
    };
    // An app goes after its data (DS-R331).
    let changes = crate::api::page_data::changes(&state);
    Ok(
        match changes.delete(id, space, RemovalKind::App, asker).await {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err(refusal) => reply_response(refusal.reply(&state.store, owner)),
        },
    )
}

fn refuse(status: u16, vam_code: &str, error_code: &str, message: &str) -> Response {
    reply_response(Reply::error(status, vam_code, error_code, message))
}

/// `PUT /v1/pages/{id}/template {scope: "org"}` (AP-R39): the owner shares an app page as an org
/// template. Someone without access gets the 404 of a missing page (team-apps TA-R46), someone
/// else who may read it 403 `owner_only`, a page that is not an app 422 `not_an_app`. The same
/// call twice leaves the same page.
async fn put_template(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "PutPageTemplate", SCOPE)?;
    let value: Value = serde_json::from_str(&body).map_err(|_| bad("the body must be JSON"))?;
    if value.get("scope").and_then(Value::as_str) != Some("org") {
        return Err(bad("scope must be \"org\""));
    }
    let Access::Owner(page) = reach(&state, &auth, &id)? else {
        return Ok(refuse(
            403,
            "PermissionDenied",
            "owner_only",
            "only the owner of the page can make it a template",
        ));
    };
    if page.kind != "app" {
        return Ok(refuse(
            422,
            "InvalidArgument",
            "not_an_app",
            "only an app page can be a template",
        ));
    }
    state.store.set_template_scope(&page.page_id, Some("org"))?;
    let page = state.store.get_page_any_owner(&id)?.ok_or_else(missing)?;
    Ok(json_http_response(
        StatusCode::OK,
        page_json(&state, &page).to_string(),
    ))
}

/// `DELETE /v1/pages/{id}/template` (AP-R41): the owner or a `users:admin` caller stops sharing
/// the page. Anyone else, and a missing page, is 404. A page that is no template is 204 too.
async fn delete_template(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DeletePageTemplate", SCOPE)?;
    let page = state.store.get_page_any_owner(&id)?.ok_or_else(missing)?;
    let is_owner = crate::owner::resolved_owner(&page.owner_user_id)
        == crate::owner::resolved_owner(auth.owner_user_id());
    if !is_owner && !auth.has_users_admin() {
        return Err(missing());
    }
    state.store.set_template_scope(&page.page_id, None)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The audience of a page as the audience routes answer it (SL-R17).
fn audience_body(state: &AppState, page: &PageRow) -> Result<Value, ApiError> {
    let users: Vec<Value> = {
        let mut people = state.store.page_audience_people(&page.page_id)?;
        let label = |p: &page_share::AudiencePerson| {
            p.display_name
                .clone()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| p.username.clone())
        };
        people.sort_by_key(|p| (label(p).to_lowercase(), p.username.to_lowercase()));
        people
            .iter()
            .map(|p| {
                let mut person =
                    json!({ "userId": p.user_id, "label": label(p), "username": p.username });
                // Only an app has approvers, and every person named on one says if they are one.
                if page.kind == "app" {
                    person["approver"] = json!(p.approver);
                }
                // Only an app has levels, and a person named before them has none.
                if let Some(level) = p.level.filter(|_| page.kind == "app") {
                    person["level"] = json!(level.as_str());
                }
                person
            })
            .collect()
    };
    let now = page_share::now_secs();
    let readers: Vec<Value> = state
        .store
        .list_page_readers(&page.page_id, now)?
        .iter()
        .map(|r| {
            json!({
                "userId": r.user_id,
                "displayName": r.display_name,
                "firstAt": rfc3339(r.first_at),
                "lastAt": rfc3339(r.last_at),
                "count": r.count,
                "version": r.version,
            })
        })
        .collect();
    let mut body = json!({
        "audience": page.audience,
        "users": users,
        "orgSharing": state.store.node_org_sharing()?,
        "shareUrl": share_url(state, &page.page_id)?,
        "readers": readers,
    });
    if page.kind == "app" && page.audience == "org" {
        if let Some(level) = state.store.page_org_level(&page.page_id)? {
            body["orgLevel"] = json!(level.as_str());
        }
    }
    Ok(body)
}

fn audience_invalid(msg: &str) -> ApiError {
    bad(&format!("audience_invalid: {msg}"))
}

/// An [`audience_invalid`] answer with its code also as `errorCode` (team-apps TA-R176). Any
/// other error is passed on as it is.
fn with_error_code(e: ApiError) -> Result<Response, ApiError> {
    if !e.message.starts_with("audience_invalid:") {
        return Err(e);
    }
    let status = e.status.as_u16();
    let code = format!("{:?}", e.code);
    Ok(refuse(status, &code, "audience_invalid", &e.message))
}

async fn get_audience(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetPageAudience", SCOPE)?;
    let page = owned(&state, &auth, &id)?;
    Ok(json_http_response(
        StatusCode::OK,
        audience_body(&state, &page)?.to_string(),
    ))
}

/// The audience a PUT body asks for, or why it is refused (SL-R21). The body of an app names
/// levels (team-apps TA-R40); that of any other page has `userIds` as before (TA-R42).
fn parse_audience(app: bool, body: &[u8]) -> Result<Audience, ApiError> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| audience_invalid("the body must be a JSON object"))?;
    let audience = v
        .get("audience")
        .and_then(Value::as_str)
        .filter(|a| page_share::AUDIENCES.contains(a))
        .ok_or_else(|| audience_invalid("audience must be owner, users or org"))?;
    if app {
        return parse_app_audience(audience, &v);
    }
    let mut ids: Vec<String> = Vec::new();
    if audience == "users" {
        let listed = v
            .get("userIds")
            .and_then(Value::as_array)
            .ok_or_else(|| audience_invalid("userIds is required for users"))?;
        // Bounded before the walk, so a huge list costs nothing.
        if listed.is_empty() || listed.len() > page_share::MAX_AUDIENCE_USERS {
            return Err(audience_invalid("userIds must hold 1 to 50 people"));
        }
        for id in listed {
            let id = id
                .as_str()
                .ok_or_else(|| audience_invalid("userIds must be strings"))?;
            if !ids.iter().any(|seen| seen == id) {
                ids.push(id.to_string());
            }
        }
    }
    Ok(Audience::without_levels(audience, &ids))
}

/// The body for an app: `orgLevel` with `org` only, `people` with `users` or `org`, and no other
/// field anywhere. A field that is `null` is there, not left out.
fn parse_app_audience(audience: &str, v: &Value) -> Result<Audience, ApiError> {
    let org_level = v.get("orgLevel");
    if org_level.and_then(Value::as_str) == Some(Level::Change.as_str()) {
        return Err(bad(
            "level_not_allowed: the whole company can be given look or use, not change",
        ));
    }
    let only = |v: &Value, fields: &[&str]| {
        v.as_object()
            .is_some_and(|o| o.keys().all(|k| fields.contains(&k.as_str())))
    };
    if !only(v, &["audience", "orgLevel", "people"]) {
        return Err(audience_invalid(
            "the body of an app takes audience, orgLevel and people only",
        ));
    }
    let org_level = match org_level {
        None if audience != "org" => None,
        Some(word) if audience == "org" => {
            let level = word.as_str().and_then(Level::parse);
            Some(level.ok_or_else(|| audience_invalid("orgLevel must be look or use"))?)
        }
        _ => {
            return Err(audience_invalid(
                "orgLevel is required for org, and only there",
            ))
        }
    };
    let listed: &[Value] = match v.get("people") {
        None if audience != "users" => &[],
        Some(people) if audience != "owner" => people
            .as_array()
            .ok_or_else(|| audience_invalid("people must be a list"))?,
        None => return Err(audience_invalid("people is required for users")),
        Some(_) => return Err(audience_invalid("people is not for owner")),
    };
    // Bounded before the walk, so a huge list costs nothing.
    let fewest = usize::from(audience == "users");
    if listed.len() < fewest || listed.len() > page_share::MAX_AUDIENCE_USERS {
        return Err(audience_invalid(
            "people must hold 1 to 50 people, or 0 to 50 with org",
        ));
    }
    let mut people: Vec<Named> = Vec::new();
    for person in listed {
        let id = person.get("userId").and_then(Value::as_str);
        let level = person
            .get("level")
            .and_then(Value::as_str)
            .and_then(Level::parse);
        let approver = match person.get("approver") {
            None => Some(false),
            Some(word) => word.as_bool(),
        };
        let fields = only(person, &["userId", "level", "approver"]);
        let (Some(id), Some(level), true) = (id, level, fields) else {
            return Err(audience_invalid(
                "each person takes a userId and a level of look, use or change",
            ));
        };
        let Some(approver) = approver else {
            return Err(audience_invalid("approver must be true or false"));
        };
        if approver && level == Level::Look {
            return Err(audience_invalid("an approver needs use or change"));
        }
        if people.iter().any(|seen| seen.user_id == id) {
            return Err(audience_invalid("a person is named twice"));
        }
        people.push(Named {
            user_id: id.to_string(),
            level: Some(level),
            approver,
        });
    }
    Ok(Audience {
        audience: audience.to_string(),
        org_level,
        people,
    })
}

async fn put_audience(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "PutPageAudience", SCOPE)?;
    // The owner gate comes before the body is read: a stranger learns nothing from a 400.
    let page = owned(&state, &auth, &id)?;
    let to = match parse_audience(page.kind == "app", &body) {
        Ok(to) => to,
        Err(e) => return with_error_code(e),
    };
    // SL-R22: the switch is off, so the whole org cannot be chosen. A stored `org` stays as is.
    if to.audience == "org" && !state.store.node_org_sharing()? {
        return Err(OrchestratorError::PermissionDenied(
            "org_sharing_off: whole-org sharing is switched off for this node".to_string(),
        )
        .into());
    }
    if let Some(problem) = state
        .store
        .audience_user_problem(&page.owner_user_id, &to.user_ids())?
    {
        return with_error_code(audience_invalid(&problem));
    }
    // Team-apps TA-R3: an old app stays where it is, and private.
    if page.kind == "app" && to.audience != "owner" && !is_small_app(&page.path) {
        let message =
            "this app must be rebuilt first: it was made in the old format, which can't be shared";
        let reply = Reply::error(400, "InvalidArgument", "old_format", message);
        return Ok(reply_response(reply));
    }
    // Sharing moves a small app into its own place (TA-R1); else only the audience changes. The
    // changes of one page go one after the other (TA-R8).
    let changed = crate::api::page_data::changes(&state).share(page, to).await;
    match changed {
        Ok(()) => {}
        Err(crate::page_data::Refusal::NotFound) => return Err(missing()),
        Err(refusal) => {
            let reply = crate::app_move::refused(&state.store, auth.owner_user_id(), &refusal);
            return Ok(reply_response(reply));
        }
    }
    let page = owned(&state, &auth, &id)?;
    Ok(json_http_response(
        StatusCode::OK,
        audience_body(&state, &page)?.to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::api::tests::{Api, ADMIN, MEMBER};
    use crate::data_sets::test_node::Node;
    use crate::data_sets::tests::files;
    use crate::page_clean::guarded;
    use crate::pages::NewVersion;
    use crate::users::UserRole;
    use crate::workflow::SqliteWorkflowStore;

    async fn late() -> Result<Result<page_publish::StoredVersion, DrawError>, ()> {
        guarded(Duration::from_millis(20), || {
            std::thread::sleep(Duration::from_millis(300));
            Err(DrawError::Storage("late".into()))
        })
        .await
    }

    #[tokio::test]
    async fn a_drawing_over_the_limit_gives_the_fixed_reason() {
        let fixed = Some("Drawing this page took more than 5 seconds or failed.".to_string());
        let over = opened("pg_1", 1, "drawn", true, late().await);
        assert_eq!(over.unwrap_err(), fixed);
        let crashed = guarded(Duration::from_secs(5), || panic!("/srv/secret crash text")).await;
        assert_eq!(
            opened("pg_1", 1, "drawn", true, crashed).unwrap_err(),
            fixed
        );
        // A document or a deck is only read: no drawing, so no reason.
        let read = opened("pg_1", 1, "readable", false, late().await);
        assert_eq!(read.unwrap_err(), None);
    }

    /// The people named in a body, `u0` to `u<n - 1>`, each with `use`.
    fn listed(n: usize) -> Vec<Value> {
        (0..n)
            .map(|i| json!({ "userId": format!("u{i}"), "level": "use" }))
            .collect()
    }

    fn parsed(app: bool, body: &Value) -> Result<Audience, String> {
        parse_audience(app, body.to_string().as_bytes()).map_err(|e| {
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
            e.message.split(':').next().unwrap().to_string()
        })
    }

    /// Team-apps TA-R40, TA-R41: each row of the body table of an app.
    #[test]
    fn the_body_of_an_app_names_levels() {
        let bob = |level: &str| json!({ "userId": "bob", "level": level });
        let ok = |body: Value| parsed(true, &body).unwrap();
        assert_eq!(ok(json!({ "audience": "owner" })).people, vec![]);
        let users = ok(json!({ "audience": "users",
            "people": [bob("look"), { "userId": "cat", "level": "change" }] }));
        assert_eq!(users.org_level, None);
        assert_eq!(
            users.people,
            vec![
                Named::from(("bob".to_string(), Some(Level::Look))),
                Named::from(("cat".to_string(), Some(Level::Change)))
            ]
        );
        // Team-apps TA-R176: left out is false, and `use` or `change` may be picked.
        let pick = |level: &str, approver: Value| {
            json!({ "audience": "users",
                "people": [{ "userId": "bob", "level": level, "approver": approver }] })
        };
        assert!(!users.people[1].approver);
        for level in ["use", "change"] {
            assert!(ok(pick(level, json!(true))).people[0].approver, "{level}");
        }
        assert!(!ok(pick("look", json!(false))).people[0].approver);
        for wrong in [
            pick("look", json!(true)),
            pick("use", Value::Null),
            pick("use", json!("true")),
            pick("use", json!(1)),
        ] {
            let refused = Err("audience_invalid".into());
            assert_eq!(parsed(true, &wrong), refused, "{wrong}");
        }
        let both = json!({ "audience": "org", "orgLevel": "change",
            "people": pick("look", json!(true))["people"] });
        assert_eq!(parsed(true, &both), Err("level_not_allowed".into()));
        for level in ["look", "use"] {
            let org = ok(json!({ "audience": "org", "orgLevel": level }));
            assert_eq!((org.org_level, org.people), (Level::parse(level), vec![]));
            let org = ok(json!({ "audience": "org", "orgLevel": level, "people": [] }));
            assert_eq!(org.people, vec![]);
        }
        let org = ok(json!({ "audience": "org", "orgLevel": "use", "people": [bob("use")] }));
        assert_eq!(org.people.len(), 1);
        for audience in ["users", "org"] {
            let body = |n: usize| match audience {
                "org" => json!({ "audience": audience, "orgLevel": "look", "people": listed(n) }),
                _ => json!({ "audience": audience, "people": listed(n) }),
            };
            assert_eq!(ok(body(50)).people.len(), 50);
            assert_eq!(parsed(true, &body(51)), Err("audience_invalid".into()));
        }

        let not_change = json!({ "audience": "org", "orgLevel": "change" });
        assert_eq!(parsed(true, &not_change), Err("level_not_allowed".into()));
        for wrong in [
            json!([]),
            json!({}),
            json!({ "audience": "everyone" }),
            json!({ "audience": "owner", "orgLevel": null }),
            json!({ "audience": "owner", "orgLevel": "look" }),
            json!({ "audience": "owner", "people": [] }),
            json!({ "audience": "owner", "people": null }),
            json!({ "audience": "owner", "userIds": [] }),
            json!({ "audience": "users" }),
            json!({ "audience": "users", "people": [] }),
            json!({ "audience": "users", "people": null }),
            json!({ "audience": "users", "people": {} }),
            json!({ "audience": "users", "userIds": ["bob"] }),
            json!({ "audience": "users", "people": [bob("use")], "userIds": ["bob"] }),
            json!({ "audience": "users", "people": [bob("use")], "orgLevel": "use" }),
            json!({ "audience": "users", "people": [bob("use")], "orgLevel": null }),
            json!({ "audience": "users", "people": ["bob"] }),
            json!({ "audience": "users", "people": [["bob", "use"]] }),
            json!({ "audience": "users", "people": [{ "userId": "bob" }] }),
            json!({ "audience": "users", "people": [{ "level": "use" }] }),
            json!({ "audience": "users", "people": [{ "userId": 1, "level": "use" }] }),
            json!({ "audience": "users", "people": [bob("approver")] }),
            json!({ "audience": "users", "people": [bob("Use")] }),
            json!({ "audience": "users",
                "people": [{ "userId": "bob", "level": "use", "approves": true }] }),
            json!({ "audience": "users", "people": [bob("use"), bob("look")] }),
            json!({ "audience": "org" }),
            json!({ "audience": "org", "orgLevel": null }),
            json!({ "audience": "org", "orgLevel": "approver" }),
            json!({ "audience": "org", "orgLevel": "look", "people": null }),
        ] {
            assert_eq!(
                parsed(true, &wrong),
                Err("audience_invalid".into()),
                "{wrong}"
            );
        }
    }

    /// Team-apps TA-R42: any other page takes `userIds` as before, and no level.
    #[test]
    fn the_body_of_another_page_is_as_before() {
        let body = json!({ "audience": "users", "userIds": ["bob", "bob"],
            "orgLevel": "change", "people": 1 });
        let to = parsed(false, &body).unwrap();
        assert_eq!(to, Audience::without_levels("users", &["bob".to_string()]));
        let org = parsed(false, &json!({ "audience": "org" })).unwrap();
        assert_eq!(org, Audience::without_levels("org", &[]));
        let people = json!({ "audience": "users", "people": listed(1) });
        assert_eq!(parsed(false, &people), Err("audience_invalid".into()));
    }

    /// A page of `ada`, and for a small app its own place.
    fn page_of_ada(store: &SqliteWorkflowStore, path: &str, kind: &str) -> String {
        let id = store
            .publish_page_version(&NewVersion {
                owner_user_id: "ada",
                space_id: "sp_work",
                path,
                kind,
                title: "Snacks",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:x",
                agent_version: "1.0.0",
                thread_id: "th_1",
                manifest_hash: "h1",
                source_manifest: None,
                run_id: "run-1",
                call_id: path,
                bytes_total: 1,
                asset_count: 0,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap()
            .page_id;
        if is_small_app(path) {
            let conn = store.pages_conn().unwrap();
            let place = format!("sp_of_{id}");
            crate::app_place::make_place_in(&conn, &place, "ada", &id).unwrap();
            conn.execute(
                "UPDATE pages SET space_id = ?2 WHERE page_id = ?1",
                [&id, &place],
            )
            .unwrap();
        }
        id
    }

    /// Team-apps TA-R46, TA-R49 on each route that says more than 404: without access, an app,
    /// an old app, a document and no page are answered alike, and no row is kept.
    #[tokio::test]
    async fn without_access_every_route_answers_as_for_no_page() {
        let api = Api::new();
        let app = page_of_ada(&api.store, "apps/snacks/app.blocks", "app");
        let old = page_of_ada(&api.store, "apps/old/page.json", "app");
        let doc = page_of_ada(&api.store, "report.html", "document");
        let routes = |page: &str| {
            let at = |rest: &str| format!("/v1/pages/{page}/{rest}");
            [
                ("POST", at("calls"), json!({ "action": "add" })),
                ("POST", at("open"), json!({})),
                ("POST", at("open"), json!({ "stay": true })),
                ("PUT", at("template"), json!({ "scope": "org" })),
                (
                    "POST",
                    at("actions/x/start"),
                    json!({ "values": {}, "idempotency_key": "k" }),
                ),
            ]
        };
        let of = |page: String| {
            let (api, asked) = (&api, routes(&page));
            async move {
                let mut answers = Vec::new();
                for (method, uri, body) in asked {
                    answers.push(api.call(ADMIN, method, &uri, &body).await);
                }
                answers
            }
        };
        let none = of("pg_none".into()).await;
        assert!(none.iter().all(|(status, _)| *status == 404), "{none:?}");
        for page in [&app, &old, &doc] {
            assert_eq!(of(page.clone()).await, none, "{page}");
            assert!(api.store.app_calls_for_page(page).unwrap().is_empty());
        }
        // Named without a level, as before the levels: still no access.
        let named = Audience::without_levels("users", &["olga".to_string()]);
        for page in [&app, &old] {
            assert!(api.store.save_page_audience("ada", page, &named).unwrap());
            assert_eq!(of(page.clone()).await, none, "{page}");
        }
        // Who may read a shared document is told what they were told before.
        assert!(api.store.save_page_audience("ada", &doc, &named).unwrap());
        for (status, body) in of(doc.clone()).await {
            assert_eq!(status, 403, "{body}");
            assert_eq!(body["errorCode"], "owner_only", "{body}");
        }
        // With look: no press and nothing of the owner's.
        let look = Audience {
            audience: "users".into(),
            org_level: None,
            people: vec![("olga".to_string(), Some(Level::Look)).into()],
        };
        assert!(api.store.save_page_audience("ada", &app, &look).unwrap());
        let seen = of(app.clone()).await;
        assert_eq!(seen[0].1["errorCode"], "level_too_low", "{seen:?}");
        for answer in [&seen[0], &seen[3], &seen[4]] {
            assert_eq!(answer.0, 403, "{seen:?}");
        }
        assert_eq!(seen[3].1["errorCode"], "owner_only");
        assert_eq!(seen[4].1["errorCode"], "owner_only");
    }

    /// Team-apps TA-R176, TA-R177: every named person of an app says whether they approve, and
    /// so does the app to whoever reads it. A save replaces the whole list.
    #[tokio::test]
    async fn an_approver_is_stored_and_told() {
        let api = Api::new();
        let app = page_of_ada(&api.store, "apps/snacks/app.blocks", "app");
        let uri = format!("/v1/pages/{app}/audience");
        let save = |level: &str, approver: bool| {
            let body = json!({ "audience": "users",
                "people": [{ "userId": "olga", "level": level, "approver": approver }] });
            let (api, uri) = (&api, uri.clone());
            async move { api.call(MEMBER, "PUT", &uri, &body).await }
        };
        for (level, approver) in [("use", true), ("change", false), ("change", true)] {
            let (status, body) = save(level, approver).await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(body["users"][0]["approver"], approver, "{body}");
            let stored = api.store.page_approver(&app, "olga").unwrap();
            assert_eq!(stored, approver);
        }
        let (status, body) = save("look", true).await;
        assert_eq!(status, 400, "{body}");
        assert!(api.store.page_approver(&app, "olga").unwrap());
        // Going down to `look` takes the pick away.
        assert_eq!(save("look", false).await.0, 200);
        assert!(!api.store.page_approver(&app, "olga").unwrap());
    }

    /// Team-apps TA-R50, TA-R51 and table A: what a colleague with the highest level is refused,
    /// and their list of shared apps.
    #[tokio::test]
    async fn a_colleague_reads_and_manages_nothing() {
        let api = Api::new();
        let app = page_of_ada(&api.store, "apps/snacks/app.blocks", "app");
        let change = Audience {
            audience: "users".into(),
            org_level: None,
            people: vec![("olga".to_string(), Some(Level::Change)).into()],
        };
        assert!(api.store.save_page_audience("ada", &app, &change).unwrap());
        let at = |rest: &str| format!("/v1/pages/{app}{rest}");
        let none = Value::Null;
        // "change" reads the versions, and no more of the owner's (TA-R150).
        let (status, answer) = api.call(ADMIN, "GET", &at("/versions"), &none).await;
        assert_eq!(status, 200, "{answer}");
        for (method, rest) in [
            ("GET", "?version=2"),
            ("GET", "?dataVersion=1"),
            ("GET", "/audience"),
            ("PUT", "/audience"),
            ("GET", "/data"),
            ("POST", "/data/restore"),
            ("GET", "/assets/a.png"),
            ("DELETE", ""),
        ] {
            let body = json!({ "audience": "owner", "version": 1 });
            let body = if method == "GET" { &none } else { &body };
            // The colleague is an admin: what an admin may delete beside this is not in the list.
            let (status, answer) = api.call(ADMIN, method, &at(rest), body).await;
            assert_eq!(status, 404, "{method} {rest}: {answer}");
        }
        assert!(api.store.get_page("ada", &app).unwrap().is_some());

        let list = |query: &str| {
            let (api, uri) = (&api, format!("/v1/pages{query}"));
            async move { api.call(ADMIN, "GET", &uri, &Value::Null).await }
        };
        let (status, body) = list("?shared=true").await;
        assert_eq!(status, 200, "{body}");
        let page = &body["pages"][0];
        assert_eq!(
            (&page["pageId"], &page["level"]),
            (&json!(app), &json!("change"))
        );
        for left_out in ["spaceId", "path", "originThreadId"] {
            assert!(page.get(left_out).is_none(), "{left_out}: {body}");
        }
        assert_eq!(body["pages"].as_array().unwrap().len(), 1);
        assert_eq!(list("?shared=true&kind=app").await.1, body);
        for empty in [
            "",
            "?shared=true&spaceId=sp_work",
            "?shared=true&kind=document",
        ] {
            assert_eq!(list(empty).await.1["pages"], json!([]), "{empty}");
        }
        // The page has no stored files here: it can't be drawn, and no reason is told.
        let (status, body) = api.call(ADMIN, "GET", &at(""), &none).await;
        assert_eq!(status, 503, "{body}");
        assert!(body.get("reason").is_none(), "{body}");
    }

    /// Team-apps TA-R40 to TA-R42 on the route: the answer holds the levels as stored, and of
    /// two faults the first of the order is answered and nothing changes.
    #[tokio::test]
    async fn the_audience_route_stores_levels_and_refuses_in_order() {
        let api = Api::new();
        for i in 0..50 {
            let id = format!("u{i}");
            api.store
                .create_user_with_role(&id, &id, UserRole::Member)
                .unwrap();
        }
        let app = page_of_ada(&api.store, "apps/snacks/app.blocks", "app");
        let old = page_of_ada(&api.store, "apps/old/page.json", "app");
        let doc = page_of_ada(&api.store, "report.html", "document");
        let uri = |page: &str| format!("/v1/pages/{page}/audience");
        let (app, old, doc) = (uri(&app), uri(&old), uri(&doc));
        let put = |uri: &str, body: Value| {
            let (api, uri) = (&api, uri.to_string());
            async move { api.call(MEMBER, "PUT", &uri, &body).await }
        };
        let get = |uri: &str| {
            let (api, uri) = (&api, uri.to_string());
            async move { api.call(MEMBER, "GET", &uri, &Value::Null).await.1 }
        };

        let (status, body) = put(&app, json!({ "audience": "users", "people": listed(50) })).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["users"].as_array().unwrap().len(), 50);
        assert_eq!(body["users"][0]["level"], "use");
        assert!(body.get("orgLevel").is_none());
        let company = json!({ "audience": "org", "orgLevel": "look",
            "people": [{ "userId": "u1", "level": "change" }] });
        let (status, body) = put(&app, company.clone()).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["orgLevel"], "look");
        assert_eq!(body["users"].as_array().unwrap().len(), 1);
        assert_eq!(body["users"][0]["level"], "change");
        let kept = get(&app).await;
        assert_eq!(kept, body);

        let ghost = json!({ "audience": "org", "orgLevel": "look",
            "people": [{ "userId": "usr_none", "level": "use" }] });
        let change = json!({ "audience": "org", "orgLevel": "change" });
        let no_level = json!({ "audience": "org", "userIds": [] });
        let refused = |answer: (u16, Value), status: u16, code: &str| {
            assert_eq!(answer.0, status, "{}", answer.1);
            assert!(answer.1.to_string().contains(code), "{code}: {}", answer.1);
        };
        // Not the owner comes before the body.
        let other = api.call(ADMIN, "PUT", &app, &change).await;
        refused(other, 404, "not found");
        // A person who can't be named comes before the old format.
        refused(put(&old, ghost.clone()).await, 400, "audience_invalid");
        let company_of_old = json!({ "audience": "org", "orgLevel": "use" });
        refused(put(&old, company_of_old.clone()).await, 400, "old_format");
        // The app's rules for the body come before the old format too.
        let before = json!({ "audience": "users", "userIds": ["u1"] });
        refused(put(&old, before).await, 400, "audience_invalid");

        api.store.put_node_org_sharing(false).unwrap();
        // The body comes before the switch.
        refused(put(&app, change).await, 400, "level_not_allowed");
        refused(put(&app, no_level).await, 400, "audience_invalid");
        // The switch comes before the people and the old format.
        refused(put(&app, ghost).await, 403, "org_sharing_off");
        refused(put(&old, company_of_old).await, 403, "org_sharing_off");
        // Nothing changed, and what is stored is told with the switch off too.
        let now = get(&app).await;
        assert_eq!(
            (&now["audience"], &now["orgLevel"], &now["users"]),
            (&kept["audience"], &kept["orgLevel"], &kept["users"])
        );

        // Named before there were levels: none is told.
        api.store
            .set_page_audience("ada", &app_id(&app), "users", &["u2".to_string()])
            .unwrap();
        let now = get(&app).await;
        assert_eq!(now["users"][0]["userId"], "u2");
        assert!(now["users"][0].get("level").is_none());

        let (status, body) = put(&doc, json!({ "audience": "users", "userIds": ["u1"] })).await;
        assert_eq!(status, 200, "{body}");
        assert!(body["users"][0].get("level").is_none());
    }

    fn app_id(uri: &str) -> String {
        uri.split('/').nth(3).unwrap().to_string()
    }

    /// Team-apps TA-R55: the two numbers, from the database alone.
    #[tokio::test]
    async fn since_tells_news_and_writes_nothing() {
        let api = Api::new();
        let app = page_of_ada(&api.store, "apps/snacks/app.blocks", "app");
        let doc = page_of_ada(&api.store, "report.html", "document");
        let at = |page: &str, query: &str| {
            let (api, uri) = (&api, format!("/v1/pages/{page}?{query}"));
            async move { api.call(MEMBER, "GET", &uri, &Value::Null).await }
        };
        let written = || {
            let conn = api.store.pages_conn().unwrap();
            let sql =
                "SELECT (SELECT COUNT(*) FROM page_reads) + (SELECT COUNT(*) FROM page_app_calls)";
            conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap()
        };

        // An app without data has change 0. It has no stored files: `since` needs none.
        let (status, body) = at(&app, "since=0.0").await;
        assert_eq!((status, body), (200, json!({ "version": 1, "change": 0 })));
        assert_eq!(at(&app, "since=1.0").await.0, 204);
        api.store
            .add_data_set(
                &crate::data_sets::AppPage {
                    page_id: app.clone(),
                    owner_user_id: "ada".into(),
                    space_id: format!("sp_of_{app}"),
                    path: "apps/snacks/app.blocks".into(),
                    version: 1,
                    manifest_hash: "h1".into(),
                },
                "apps/snacks/data",
                crate::data_sets::State::Safe,
                None,
            )
            .unwrap();
        api.store.raise_change_no(&app);
        assert_eq!(at(&app, "since=1.2").await.0, 204);
        // Also when the current numbers are lower than those sent.
        for since in ["since=1.0", "since=9.9", "since=2.2"] {
            let (status, body) = at(&app, since).await;
            assert_eq!(body, json!({ "version": 1, "change": 2 }), "{since}");
            assert_eq!(status, 200);
        }

        for bad in [
            "since=",
            "since=1",
            "since=1.",
            "since=.2",
            "since=1.2.3",
            "since=+1.2",
            "since=-1.2",
            "since=1.a",
            "since=1,2",
            "since=1.2&version=1",
            "since=1.2&dataVersion=1",
            "since=1.2&dataVersion=x",
        ] {
            let (status, body) = at(&app, bad).await;
            assert_eq!(status, 400, "{bad}: {body}");
            assert_eq!(body["errorCode"], "input_invalid", "{bad}");
            assert_eq!(body["field"], "since", "{bad}");
        }
        assert_eq!(at(&doc, "since=1.0").await.0, 400);
        // Without access: the answer of a missing page, also for a bad `since`.
        let none = at("pg_none", "since=x").await;
        assert_eq!(none.0, 404);
        for query in ["since=x", "since=1.2", "since=1.2&dataVersion=x"] {
            let uri = format!("/v1/pages/{app}?{query}");
            let stranger = api.call(ADMIN, "GET", &uri, &Value::Null);
            assert_eq!(stranger.await, none, "{query}");
        }
        assert_eq!(written(), 0);
    }

    /// DS-R312. The answers as `GET /v1/pages/{id}?dataVersion=` gives them.
    #[test]
    fn a_look_at_a_gone_or_damaged_version_is_refused() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.add_version(&page, &files(&[("a", b"two")]));
        let plain = node.publish("plain", None);
        let look = |page: &str, number: u64| {
            let row = node.store.get_page_any_owner(page).unwrap().unwrap();
            let hash = node.store.get_page_version(page, 1).unwrap().unwrap();
            let look = looking::look(&node.store, &node.layout, &row, &hash.manifest_hash, number);
            look.map(|look| look.data["version"].clone()).map_err(|e| {
                let reply = e.reply(&node.store, "alice");
                let reason = reply.body.get("reason").cloned().unwrap_or_default();
                (
                    reply.http_status,
                    reply.error_code().unwrap().to_string(),
                    reason,
                )
            })
        };
        let no = |status: u16, code: &str| Err((status, code.to_string(), Value::Null));
        assert_eq!(look(&page, 1), Ok(json!(1)));
        assert_eq!(look(&page, 3), no(404, "data_version_gone"));
        assert_eq!(look(&plain, 1), no(404, "page_not_found"));
        // One row of version 1 is not what was written; version 2 still opens.
        let conn = rusqlite::Connection::open(node.history_path(&page)).unwrap();
        conn.execute("UPDATE file SET size = size + 1 WHERE from_n = 1", [])
            .unwrap();
        drop(conn);
        let unreadable = Err((503, "app_data_unavailable".to_string(), json!("unreadable")));
        assert_eq!(look(&page, 1), unreadable);
        node.damage(&page);
        assert_eq!(look(&page, 2), unreadable);
    }
}
