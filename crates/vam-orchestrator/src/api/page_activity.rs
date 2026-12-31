//! `GET /v1/pages/{id}/activity`: who did what in a small app, for its owner only, 50 at a time,
//! newest first (team-apps TA-R187). It reads the store and wakes no machine. No answer names a
//! run, a chat, a workspace or an agent's id.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{json, Map, Value};
use vam_spec::small_app::is_small_app;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::page_calls::reply_response;
use crate::api::pages::rfc3339;
use crate::api::paging::{self, PageQuery};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::app_call::{node_layout, off_the_runtime, read_pinned_manifest};
use crate::app_events::{At, Happened, OWNER};
use crate::page_calls::{status, Reply};
use crate::page_data::page_not_found;
use crate::page_share::{page_access, Access, Caller};
use crate::pages::PageRow;

const PAGE: usize = 50;
const CURSOR: &str = "activity";
/// Longest agent name shown.
const MAX_AGENT_NAME: usize = 100;

pub(super) async fn get_activity(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    Query(extra): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state
        .pdp
        .authorize(&auth, "GetPageActivity", super::pages::SCOPE)?;
    // Read here and not by `reach`: without access the answer has its `errorCode` too.
    let caller = Caller {
        user_id: auth.owner_user_id(),
        app_key: auth.app_key().is_some(),
    };
    let Some(access) = page_access(&state.store, &caller, &id)? else {
        return Ok(reply_response(page_not_found()));
    };
    let Access::Owner(page) = access else {
        return Ok(refuse(
            403,
            "PermissionDenied",
            "owner_only",
            "only the owner of the app sees its activity",
        ));
    };
    if page.kind != "app" || !is_small_app(&page.path) {
        return Ok(refuse(
            404,
            "NotFound",
            "not_an_app",
            "only a small app has an activity list",
        ));
    }
    let after = match extra.get("before") {
        None => None,
        Some(token) => match cursor(&page.page_id, token) {
            Some(after) => Some(after),
            None => {
                let reply = Reply::error(
                    400,
                    "InvalidArgument",
                    "input_invalid",
                    "before is not a next this list returned",
                )
                .with("field", json!("before"));
                return Ok(reply_response(reply));
            }
        },
    };
    let mut found = state.store.app_activity(&page.page_id, after, PAGE + 1)?;
    let more = found.len() > PAGE;
    found.truncate(PAGE);
    let next = found.last().filter(|_| more).map(|((at, source, row), _)| {
        let parts = [
            page.page_id.clone(),
            at.to_string(),
            source.to_string(),
            row.to_string(),
        ];
        paging::token(CURSOR, &parts)
    });
    let mut people = HashMap::new();
    let mut buttons = Buttons::new();
    // Reads the manifests of the versions that were pressed.
    let items: Vec<Value> = off_the_runtime(|| {
        found
            .into_iter()
            .map(|(at, happened)| item(&state, &page, at, happened, &mut people, &mut buttons))
            .collect()
    });
    let mut body = json!({ "items": items });
    if let Some(next) = next {
        body["next"] = json!(next);
    }
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}

fn refuse(status: u16, vam_code: &str, error_code: &str, message: &str) -> Response {
    reply_response(Reply::error(status, vam_code, error_code, message))
}

/// Where `token` says to go on, if VAM gave it for this app.
fn cursor(page_id: &str, token: &str) -> Option<At> {
    let query = PageQuery {
        page_size: None,
        page_token: Some(token.to_string()),
    };
    let parts = query.cursor(CURSOR).ok()??;
    let [page, at, source, row] = parts.as_slice() else {
        return None;
    };
    if page != page_id {
        return None;
    }
    Some((at.parse().ok()?, source.parse().ok()?, row.parse().ok()?))
}

/// A person by id and by the name shown today. A closed account keeps its name.
fn person(state: &AppState, user_id: &str, people: &mut HashMap<String, Value>) -> Value {
    people
        .entry(user_id.to_string())
        .or_insert_with(
            || json!({ "userId": user_id, "displayName": state.store.shown_name(user_id) }),
        )
        .clone()
}

/// The agent of a press, by name only: one line, cut.
fn agent(state: &AppState, user_id: &str, run_id: Option<&str>) -> Value {
    let urn = run_id.and_then(|run| state.store.run_agent_urn(run).ok().flatten());
    let name = urn.and_then(|urn| {
        let label = crate::delegation::agent_label(&state.store, user_id, &urn);
        // Without a name the label is the id, which is not said.
        (label != urn).then_some(label)
    });
    let name = name.unwrap_or_else(|| "an agent".into());
    let line: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_AGENT_NAME)
        .collect();
    json!({ "name": line })
}

/// The buttons of each version seen so far; none for a version that can't be read.
type Buttons = HashMap<i64, Vec<String>>;

/// Whether the published `version` of the app has the button `action`.
fn has_button(
    state: &AppState,
    page: &PageRow,
    version: i64,
    action: &str,
    buttons: &mut Buttons,
) -> bool {
    let of_version = buttons.entry(version).or_insert_with(|| {
        let found = state.store.get_page_version(&page.page_id, version);
        let Ok(Some(found)) = found else {
            return Vec::new();
        };
        read_pinned_manifest(&node_layout(), page, &found.manifest_hash)
            .map(|manifest| manifest.actions)
            .unwrap_or_default()
    });
    of_version.iter().any(|a| a == action)
}

fn item(
    state: &AppState,
    page: &PageRow,
    (at, _, _): At,
    happened: Happened,
    people: &mut HashMap<String, Value>,
    buttons: &mut Buttons,
) -> Value {
    let mut item = Map::new();
    item.insert("at".into(), json!(rfc3339(at)));
    match happened {
        Happened::Press {
            user_id,
            action,
            version,
            status: stored,
            error_code,
            unsure,
            agent_run,
            by_agent,
            values,
        } => {
            item.insert("kind".into(), json!("press"));
            item.insert("user".into(), person(state, &user_id, people));
            if by_agent {
                item.insert("agent".into(), agent(state, &user_id, agent_run.as_deref()));
            }
            // A refused press stores what was sent: only the name of a button of the app is shown.
            let button = action
                .zip(version)
                .filter(|(action, version)| has_button(state, page, *version, action, buttons));
            if let Some((action, _)) = button {
                item.insert("action".into(), json!(action));
            }
            let result = match stored.as_str() {
                status::OK => "done",
                status::REFUSED => "refused",
                status::RUNNING => "running",
                status::FAILED | status::TIMEOUT if unsure => "unknown",
                _ => "failed",
            };
            item.insert("result".into(), json!(result));
            if let Some(code) = error_code {
                item.insert("errorCode".into(), json!(code));
            }
            match values {
                Some((state, Some(text))) if state == "kept" => {
                    if let Ok(values) = serde_json::from_str::<Value>(&text) {
                        item.insert("values".into(), values);
                    }
                }
                Some((state, _)) if state == "not_kept" => {
                    item.insert("values".into(), json!("not kept"));
                }
                Some(_) => {
                    item.insert("valuesGone".into(), json!(true));
                }
                None => {}
            }
        }
        Happened::Published {
            user_id,
            version,
            made_from,
            went_back,
        } => {
            let kind = if went_back { "went_back" } else { "published" };
            item.insert("kind".into(), json!(kind));
            item.insert("user".into(), person(state, &user_id, people));
            item.insert("version".into(), json!(version));
            if let Some(from) = made_from {
                item.insert("madeFrom".into(), json!(from));
            }
        }
        Happened::Event {
            user_id,
            kind,
            detail,
        } => {
            item.insert("user".into(), person(state, &user_id, people));
            if let Some(about) = detail.get("about").and_then(Value::as_str) {
                item.insert("about".into(), person(state, about, people));
            }
            // Only the fields the list has: what else a row holds stays here.
            for field in ["from", "to", "approverFrom", "approverTo", "asAdmin"] {
                if let Some(value) = detail.get(field) {
                    // Of a change of owner, both ends are people.
                    let end = matches!(field, "from" | "to") && kind == OWNER;
                    let value = match value.as_str().filter(|_| end) {
                        Some(owner) => person(state, owner, people),
                        None => value.clone(),
                    };
                    item.insert(field.into(), value);
                }
            }
            item.insert("kind".into(), json!(kind));
        }
    }
    Value::Object(item)
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use serde_json::{json, Value};
    use vam_storage::Drive9Layout;

    use crate::api::tests::{Api, ADMIN, MEMBER};
    use crate::app_call::test_layout;
    use crate::page_calls::{status, Finish, NewCall, Reply};
    use crate::pages::NewVersion;

    /// Puts the node's files of this test in place and stores a `page.json` with the button
    /// `add` there.
    fn files() -> String {
        thread_local! {
            static ROOT: tempfile::TempDir = tempfile::tempdir().expect("a folder for the test");
        }
        let layout = ROOT.with(|root| Drive9Layout::new(root.path().to_path_buf()));
        test_layout::set(Some(layout.clone()));
        let manifest = json!({
            "v": 1, "format": "blocks/1", "page": "page.blocks",
            "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 3 },
            "actions": { "add": { "input": {} } },
            "schema": { "type": "object" }
        });
        let files = vec![("page.json".to_string(), manifest.to_string().into_bytes())];
        crate::page_publish::store_files(&layout, "sp_work", &files, 0)
            .unwrap()
            .manifest_hash
    }

    /// An app of `ada`, published by her run `run-1`.
    fn app(api: &Api, path: &str) -> String {
        let manifest_hash = files();
        let id = api
            .store
            .publish_page_version(&NewVersion {
                owner_user_id: "ada",
                space_id: "sp_work",
                path,
                kind: "app",
                title: "Snacks",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:x",
                agent_version: "1.0.0",
                thread_id: "th_1",
                manifest_hash: &manifest_hash,
                source_manifest: None,
                run_id: "run-1",
                call_id: path,
                bytes_total: 1,
                asset_count: 0,
                clean_report: "[]",
                published_by: Some("ada"),
                made_from: None,
            })
            .unwrap()
            .page_id;
        sql(
            api,
            "INSERT OR IGNORE INTO runs (run_id, state, revision, owner_user_id, agent_urn)
             VALUES ('run-1', 'SUCCEEDED', 0, 'ada', 'urn:vam:agent:secret-id')",
        );
        id
    }

    fn sql(api: &Api, text: &str) {
        api.store.pages_conn().unwrap().execute(text, []).unwrap();
    }

    fn press(api: &Api, page: &str, action: &str, agent: bool, state: &str, unsure: bool) {
        let call = NewCall {
            page_id: page,
            version: 1,
            space_id: "sp_work",
            user_id: "olga",
            action,
            key: None,
            input_sha256: "h",
            input_bytes: 1,
            agent_run: agent.then_some("run-1"),
        };
        let crate::page_calls::Begun::New { call_id } = api.store.begin_app_call(&call).unwrap()
        else {
            panic!("a new row")
        };
        let mut reply = Reply::error(503, "Unavailable", "machine_unavailable", "no");
        reply.unsure = unsure;
        let finish = Finish {
            status: state,
            error_code: (state != status::OK).then_some("machine_unavailable"),
            exit_code: None,
            stderr_tail: None,
            session_id: None,
            cold_start: false,
            release_key: false,
        };
        api.store
            .finish_app_call(&call_id, &finish, &reply)
            .unwrap();
    }

    async fn list(api: &Api, key: &str, page: &str, query: &str) -> (u16, Value) {
        let uri = format!("/v1/pages/{page}/activity{query}");
        api.call(key, "GET", &uri, &json!({})).await
    }

    #[tokio::test]
    async fn every_item_comes_once_over_three_pages() {
        let api = Api::new();
        let page = app(&api, "apps/snacks/app.blocks");
        for n in 0..119 {
            api.store
                .pages_conn()
                .unwrap()
                .execute(
                    "INSERT INTO app_events (page_id, user_id, kind, detail, at)
                     VALUES (?1, 'ada', 'data_went_back', ?2, 100)",
                    params![page, json!({ "asAdmin": n }).to_string()],
                )
                .unwrap();
        }
        sql(&api, "UPDATE page_versions SET created_at = 100");
        let mut seen = Vec::new();
        let mut query = String::new();
        let mut pages = 0;
        loop {
            let (code, body) = list(&api, MEMBER, &page, &query).await;
            assert_eq!(code, 200, "{body}");
            seen.extend(body["items"].as_array().unwrap().clone());
            pages += 1;
            // A new one between two pages moves none of the old ones.
            press(&api, &page, "add", false, status::OK, false);
            let Some(next) = body["next"].as_str() else {
                break;
            };
            query = format!("?before={next}");
        }
        assert_eq!((pages, seen.len()), (3, 120));
        let mut numbers: Vec<i64> = seen.iter().filter_map(|i| i["asAdmin"].as_i64()).collect();
        numbers.sort_unstable();
        assert_eq!(numbers, (0..119).collect::<Vec<_>>());
        assert_eq!(seen.iter().filter(|i| i["kind"] == "published").count(), 1);
    }

    #[tokio::test]
    async fn a_press_says_its_end_and_no_id_of_an_agent_or_run() {
        let api = Api::new();
        let page = app(&api, "apps/snacks/app.blocks");
        press(&api, &page, "add", false, status::OK, false);
        press(&api, &page, "add", false, status::FAILED, true);
        press(&api, &page, "add", false, status::TIMEOUT, false);
        press(&api, &page, "add", false, status::APP_ERROR, false);
        press(
            &api,
            &page,
            "sk-not a button",
            false,
            status::REFUSED,
            false,
        );
        // The name of a button this version doesn't have: it may be anything that was sent.
        press(&api, &page, "sk_typed_here", false, status::REFUSED, false);
        press(&api, &page, "add", true, status::RUNNING, false);
        sql(
            &api,
            "INSERT INTO app_values (call_id, page_id, state, values_json, created_at)
             SELECT call_id, page_id, 'not_kept', NULL, 1 FROM page_app_calls WHERE status = 'ok'",
        );
        api.store.deactivate_user("olga").unwrap();
        let (_, body) = list(&api, MEMBER, &page, "").await;
        let items = body["items"].as_array().unwrap();
        let presses: Vec<&Value> = items.iter().filter(|i| i["kind"] == "press").collect();
        let results: Vec<&str> = presses
            .iter()
            .map(|i| i["result"].as_str().unwrap())
            .collect();
        assert_eq!(
            results,
            ["running", "refused", "refused", "failed", "failed", "unknown", "done"]
        );
        assert_eq!(presses[0]["agent"], json!({ "name": "an agent" }), "{body}");
        assert!(presses[1].get("action").is_none(), "{body}");
        assert!(presses[2].get("action").is_none(), "{body}");
        assert_eq!(presses[6]["action"], "add");
        assert_eq!(presses[6]["values"], "not kept");
        assert_eq!(presses[6]["user"]["displayName"], "olga");
        for word in ["run-1", "secret-id", "sp_work", "th_1"] {
            assert!(!body.to_string().contains(word), "{word}: {body}");
        }
    }

    #[tokio::test]
    async fn a_change_of_owner_names_both_as_people() {
        let api = Api::new();
        let page = app(&api, "apps/snacks/app.blocks");
        let detail = json!({ "from": "olga", "to": "ada", "asAdmin": false });
        {
            let conn = api.store.pages_conn().unwrap();
            crate::app_events::add_event_in(&conn, &page, "olga", "owner", &detail).unwrap();
        }
        let (_, body) = list(&api, MEMBER, &page, "").await;
        let items = body["items"].as_array().unwrap();
        let item = items.iter().find(|i| i["kind"] == "owner").unwrap();
        let person = |id: &str| json!({ "userId": id, "displayName": api.store.shown_name(id) });
        assert_eq!(item["from"], person("olga"), "{body}");
        assert_eq!(item["to"], person("ada"), "{body}");
        assert_eq!(item["asAdmin"], false, "{body}");
    }

    /// A version names its publisher, not the owner of its run, and a going back is told from a
    /// publish by its missing run.
    #[tokio::test]
    async fn a_version_names_who_published_it_and_a_going_back() {
        let api = Api::new();
        let page = app(&api, "apps/snacks/app.blocks");
        let version = "INSERT INTO page_versions (page_id, version, manifest_hash, run_id, \
             call_id, bytes_total, asset_count, clean_report, created_at, published_by, made_from)
             VALUES (?1, ?2, 'h', ?3, ?4, 1, 0, '[]', ?2 * 10000000000, ?5, ?6)";
        {
            let conn = api.store.pages_conn().unwrap();
            conn.execute(version, params![page, 2, "run-1", "c2", "olga", Some(1)])
                .unwrap();
            conn.execute(version, params![page, 3, "", "r1", "olga", Some(1)])
                .unwrap();
            // Nobody is known to have published this one.
            conn.execute(
                version,
                params![page, 4, "run-1", "c4", None::<&str>, None::<i64>],
            )
            .unwrap();
        }
        let (_, body) = list(&api, MEMBER, &page, "").await;
        let found: Vec<(&str, &str, Option<i64>)> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["kind"].as_str().unwrap(),
                    i["user"]["userId"].as_str().unwrap(),
                    i["madeFrom"].as_i64(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("went_back", "olga", Some(1)),
                ("published", "olga", Some(1)),
                ("published", "ada", None),
            ],
            "{body}"
        );
    }

    #[tokio::test]
    async fn only_the_owner_reads_it_with_a_next_of_this_app() {
        let api = Api::new();
        let page = app(&api, "apps/snacks/app.blocks");
        let other = app(&api, "apps/other/app.blocks");
        let old = app(&api, "apps/old/page.json");
        // An admin without access.
        let (code, body) = list(&api, ADMIN, &page, "").await;
        assert_eq!((code, &body["errorCode"]), (404, &json!("page_not_found")));
        let (code, body) = list(&api, MEMBER, &old, "").await;
        assert_eq!((code, &body["errorCode"]), (404, &json!("not_an_app")));
        for n in 0..51 {
            press(&api, &other, "add", false, status::OK, n == 0);
        }
        let (_, body) = list(&api, MEMBER, &other, "").await;
        let next = body["next"].as_str().unwrap();
        for before in [next, "nonsense"] {
            let (code, body) = list(&api, MEMBER, &page, &format!("?before={before}")).await;
            assert_eq!((code, &body["field"]), (400, &json!("before")), "{body}");
            assert_eq!(body["errorCode"], "input_invalid");
        }
    }
}
