//! `POST /v1/brokers/{id}/tools/{tool}:invoke`: a signed-in user's direct call of a broker tool
//! the manifest lists in `user_tools`. The trust boundary of schedule-lifecycle wave 4: each
//! refusal has its own test, and the grant checks are the agent path's (`grants::check_call`).
//! An in-process scripted broker stands in for the schedule broker and keeps every
//! `InvokeRequest` it is handed.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use prost_types::Struct;
use serde_json::{json, Value};
use tempfile::tempdir;
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::credentials::GrantInsert;
use vam_orchestrator::hsp::HspEndpoint;
use vam_orchestrator::hsp_echo::{spawn_scripted_invoke_unix, ScriptedInvokeBroker};
use vam_orchestrator::keys::{mint_api_key_secret, KeyKind, MEMBER_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;
use vam_spec::v1::{
    CapabilityManifest, ErrorStatus, InvokeRequest, InvokeResponse, ResourceId,
    RunRequestPermission, ToolExport, ToolResult, VamErrorCode,
};

const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/user-invoke-main";
const OTHER_AGENT: &str = "urn:vam:agent:local.vam.dev/acme/user-invoke-other";
const BROKER: &str = "vam.schedule";
const PASSWORD: &str = "correct-horse-battery-staple";

fn agent(urn: &str) -> vam_spec::v1::AgentSpec {
    vam_spec::v1::AgentSpec {
        resource_id: Some(ResourceId {
            urn: urn.to_string(),
        }),
        display_name: "user invoke".to_string(),
        description: "user invoke".to_string(),
        role: "assistant".to_string(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".to_string()),
        ),
        ..Default::default()
    }
}

fn manifest(max_active: i32) -> CapabilityManifest {
    let tool = |name: &str, side_effect: i32| ToolExport {
        tool_name: name.to_string(),
        side_effect,
        ..Default::default()
    };
    CapabilityManifest {
        broker_id: BROKER.to_string(),
        trust_tier: 2,
        tools: vec![
            tool("schedule_create", 3),
            tool("schedule_list", 1),
            // A grant tool and an ordinary tool that no user may call directly.
            tool("schedule_update", 3),
            tool("schedule_run_now", 3),
        ],
        run_request_permission: Some(RunRequestPermission {
            grant_tools: vec!["schedule_create".into(), "schedule_update".into()],
            loop_guarded_tools: vec![
                "schedule_create".into(),
                "schedule_update".into(),
                "schedule_run_now".into(),
            ],
            surface: "schedule".to_string(),
            max_active_grants_per_user: max_active,
            user_tools: vec!["schedule_create".into(), "schedule_list".into()],
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn json_to_value(value: &Value) -> prost_types::Value {
    use prost_types::value::Kind;
    let kind = match value {
        Value::Null => Kind::NullValue(0),
        Value::Bool(b) => Kind::BoolValue(*b),
        Value::Number(n) => Kind::NumberValue(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => Kind::StringValue(s.clone()),
        Value::Array(items) => Kind::ListValue(prost_types::ListValue {
            values: items.iter().map(json_to_value).collect(),
        }),
        Value::Object(map) => Kind::StructValue(Struct {
            fields: map
                .iter()
                .map(|(k, v)| (k.clone(), json_to_value(v)))
                .collect(),
        }),
    };
    prost_types::Value { kind: Some(kind) }
}

fn json_struct(value: Value) -> Struct {
    match json_to_value(&value).kind {
        Some(prost_types::value::Kind::StructValue(s)) => s,
        _ => Struct::default(),
    }
}

#[derive(Clone)]
enum Mode {
    Ok,
    /// Answer with the token in the output.
    EchoToken,
    /// The broker refuses the call.
    ToolError,
}

struct Fx {
    store: Arc<SqliteWorkflowStore>,
    app: axum::Router,
    seen: Arc<Mutex<Vec<InvokeRequest>>>,
    mode: Arc<Mutex<Mode>>,
    alice_session: String,
    alice_key: String,
    bob_session: String,
    /// Alice's Space bound to `AGENT`.
    alice_space: String,
    _dir: tempfile::TempDir,
}

fn add_user(store: &SqliteWorkflowStore, user: &str) -> String {
    store.create_user(user, user).unwrap();
    store.reset_user_password(user, PASSWORD).unwrap();
    let key = mint_api_key_secret();
    let scopes: Vec<String> = MEMBER_SCOPES.iter().map(|s| s.to_string()).collect();
    store
        .create_api_key_owned(
            &format!("key-{user}"),
            &format!("{user} key"),
            &key,
            &format!("User::\"{user}\""),
            &scopes,
            user,
        )
        .unwrap();
    key
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    key: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value, String) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(b) = bearer {
        req = req.header("authorization", format!("Bearer {b}"));
    }
    if let Some(k) = key {
        req = req.header("Idempotency-Key", k);
    }
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let response = app
        .clone()
        .oneshot(req.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, json, text)
}

async fn login(app: &axum::Router, user: &str) -> String {
    let (status, json, text) = send(
        app,
        "POST",
        "/v1/login",
        None,
        None,
        Some(&json!({ "username": user, "password": PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    json["token"].as_str().expect("token").to_string()
}

async fn fixture(max_active: i32) -> Fx {
    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
    let dir = tempdir().unwrap();
    let db = dir.path().join("vam.db");
    let store = Arc::new(SqliteWorkflowStore::open(&db).unwrap());
    store.initialize_catalog_schema().unwrap();
    let approved = manifest(max_active);
    store.upsert_hsp_broker_approval(&approved).unwrap();
    let seen: Arc<Mutex<Vec<InvokeRequest>>> = Arc::default();
    let mode = Arc::new(Mutex::new(Mode::Ok));
    let (seen_in, mode_in) = (seen.clone(), mode.clone());
    let sock = dir.path().join("scripted.sock");
    let (_path, _handle) = spawn_scripted_invoke_unix(
        sock.clone(),
        ScriptedInvokeBroker::new(move |req| {
            seen_in.lock().unwrap().push(req.clone());
            let token = req
                .run_grant
                .as_ref()
                .map(|g| g.token.clone())
                .unwrap_or_default();
            let ok = |v: Value| {
                Ok(InvokeResponse {
                    result: Some(ToolResult {
                        output: Some(json_struct(v)),
                        error: None,
                    }),
                    ..Default::default()
                })
            };
            match mode_in.lock().unwrap().clone() {
                Mode::Ok => ok(json!({ "scheduleId": "sch_made", "tool": req.tool_name })),
                Mode::EchoToken => ok(json!({ "scheduleId": "sch_made", "echo": token })),
                Mode::ToolError => Ok(InvokeResponse {
                    result: Some(ToolResult {
                        output: None,
                        error: Some(ErrorStatus {
                            code: VamErrorCode::InvalidArgument as i32,
                            message: format!("`when` is wrong {token}"),
                            ..Default::default()
                        }),
                    }),
                    ..Default::default()
                }),
            }
        }),
    )
    .unwrap();
    store
        .set_hsp_broker_endpoint(BROKER, &HspEndpoint::Unix(sock))
        .unwrap();

    let alice_key = add_user(&store, "alice");
    add_user(&store, "bob");
    for urn in [AGENT, OTHER_AGENT] {
        store
            .publish_agent_draft_with_owner(&agent(urn), "alice")
            .unwrap();
        store
            .release_agent(
                urn,
                &vam_spec::v1::Version {
                    major: 1,
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let alice_space = store
        .create_space("alice", Some(AGENT), "chosen", "api", None)
        .unwrap()
        .space_id;

    let vault = SecretsVault::for_tests(store.clone());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _cmd_rx) = SessionManager::new(
        store.clone(),
        Arc::new(CidAllocator::default()),
        vmm_factory,
    );
    let state = AppState {
        store: store.clone(),
        vault,
        manager,
        pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
        listen_addr: "127.0.0.1:8080".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    };
    let app = api::router(state);
    let alice_session = login(&app, "alice").await;
    let bob_session = login(&app, "bob").await;
    Fx {
        store,
        app,
        seen,
        mode,
        alice_session,
        alice_key,
        bob_session,
        alice_space,
        _dir: dir,
    }
}

impl Fx {
    async fn invoke(
        &self,
        bearer: &str,
        tool: &str,
        key: Option<&str>,
        body: &Value,
    ) -> (StatusCode, Value, String) {
        send(
            &self.app,
            "POST",
            &format!("/v1/brokers/{BROKER}/tools/{tool}:invoke"),
            Some(bearer),
            key,
            Some(body),
        )
        .await
    }

    fn create_body(&self, run: Value) -> Value {
        json!({ "arguments": { "title": "Chosen", "when": { "once": { "in": "PT8S" } }, "run": run } })
    }

    fn run(&self, space: &str) -> Value {
        json!({
            "message": "write the note",
            "workspace": { "mode": "ID", "id": space },
            "thread": { "mode": "NEW", "name": "chosen-note" },
            "agentUrn": AGENT
        })
    }

    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn grants(&self, owner: &str) -> Vec<vam_orchestrator::keys::ApiKeyRecord> {
        self.store
            .list_keys_of_kind(owner, false, KeyKind::Grants)
            .unwrap()
    }

    fn live_grants(&self, owner: &str) -> usize {
        self.grants(owner)
            .iter()
            .filter(|g| g.revoked_at.is_none())
            .count()
    }

    /// A refusal minted nothing and reached no broker.
    fn assert_nothing_made(&self) {
        assert_eq!(self.calls(), 0, "the broker must not be called");
        assert!(self.grants("alice").is_empty(), "no grant for alice");
        assert!(self.grants("bob").is_empty(), "no grant for bob");
    }
}

#[tokio::test]
async fn a_session_creates_in_the_chosen_space_and_the_grant_and_answer_carry_the_ids() {
    let fx = fixture(0).await;
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-1"),
            &fx.create_body(fx.run(&fx.alice_space)),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(json["tool"], "schedule_create");
    assert_eq!(json["brokerId"], BROKER);
    assert_eq!(json["item"]["scheduleId"], "sch_made");
    let resolved = &json["resolved"];
    assert_eq!(resolved["spaceId"], fx.alice_space.as_str());
    assert_eq!(resolved["agentUrn"], AGENT);
    assert_eq!(resolved["spaceName"], "chosen");
    let thread_id = resolved["threadId"].as_str().unwrap().to_string();
    assert!(thread_id.starts_with("th_"), "{resolved}");
    assert!(
        !text.contains("vam_rg_"),
        "the token never reaches the user"
    );

    // The broker was called once, as the user plus the target agent, with the header's key.
    let seen = fx.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let caller = seen[0].caller_context.clone().unwrap();
    assert_eq!(caller.user_id, "alice");
    assert_eq!(caller.agent_urn, AGENT);
    assert_eq!(caller.run_source, "");
    assert_eq!(seen[0].idempotency_key, "k-1");
    assert_eq!(seen[0].run_id, "");
    let grant = seen[0].run_grant.clone().expect("a grant");
    let target = grant.target.unwrap();
    assert_eq!(target.space_id, fx.alice_space);
    assert_eq!(target.thread_id, thread_id);
    assert_eq!(target.agent_urn, AGENT);

    // The row has no run behind it.
    let rows = fx.grants("alice");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].holder(), format!("broker:{BROKER}"));
    assert_eq!(rows[0].source_run_id, None);
    assert_eq!(rows[0].issued_via.as_deref(), Some("user"));
    assert_eq!(rows[0].owner_user_id, "alice");

    // The grant list names the exact ids, so the app need not parse a label.
    let (status, list, text) = send(
        &fx.app,
        "GET",
        "/v1/keys?holder=broker",
        Some(&fx.alice_session),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let key = &list["keys"][0];
    assert_eq!(key["targetId"], fx.alice_space.as_str());
    assert_eq!(key["targetThreadId"], thread_id.as_str());
    assert_eq!(key["targetAgentUrn"], AGENT);
}

#[tokio::test]
async fn a_thread_id_of_the_chosen_space_is_used_as_it_is() {
    let fx = fixture(0).await;
    let thread = fx
        .store
        .create_thread("alice", &fx.alice_space, "existing", "api")
        .unwrap()
        .thread_id;
    let mut run = fx.run(&fx.alice_space);
    run["thread"] = json!({ "mode": "ID", "id": thread });
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-th"),
            &fx.create_body(run),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(json["resolved"]["threadId"], thread.as_str());
}

#[tokio::test]
async fn another_users_space_id_answers_not_found_and_mints_nothing() {
    let fx = fixture(0).await;
    // Bob owns a Space for the same agent; Alice names it.
    let bobs = fx
        .store
        .create_space("bob", Some(AGENT), "bobs", "api", None)
        .unwrap()
        .space_id;
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-x"),
            &fx.create_body(fx.run(&bobs)),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    assert!(
        json["message"]
            .as_str()
            .unwrap()
            .contains("space_not_found"),
        "{text}"
    );
    // The same answer as for an id that does not exist at all.
    let (status, json2, _) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-y"),
            &fx.create_body(fx.run(&vam_orchestrator::spaces::mint_id(
                vam_orchestrator::spaces::SPACE_PREFIX,
            ))),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["message"], json2["message"]);
    fx.assert_nothing_made();
}

#[tokio::test]
async fn another_users_thread_id_answers_not_found() {
    let fx = fixture(0).await;
    let bobs = fx
        .store
        .create_space("bob", Some(AGENT), "bobs", "api", None)
        .unwrap()
        .space_id;
    let bobs_thread = fx
        .store
        .create_thread("bob", &bobs, "t", "api")
        .unwrap()
        .thread_id;
    let mut run = fx.run(&fx.alice_space);
    run["thread"] = json!({ "mode": "ID", "id": bobs_thread });
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-t"),
            &fx.create_body(run),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    assert!(json["message"]
        .as_str()
        .unwrap()
        .contains("thread_not_found"));
    fx.assert_nothing_made();
}

#[tokio::test]
async fn workspace_same_new_or_unset_is_refused_because_a_user_has_no_calling_place() {
    let fx = fixture(0).await;
    for (i, workspace) in [
        json!({ "mode": "SAME" }),
        json!({ "mode": "NEW", "name": "fresh" }),
        json!({}),
        json!({ "id": fx.alice_space }),
    ]
    .into_iter()
    .enumerate()
    {
        let mut run = fx.run(&fx.alice_space);
        run["workspace"] = workspace.clone();
        let (status, json, text) = fx
            .invoke(
                &fx.alice_session,
                "schedule_create",
                Some(&format!("k-ws-{i}")),
                &fx.create_body(run),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{workspace}: {text}");
        assert!(
            json["message"].as_str().unwrap().contains("mode ID"),
            "{text}"
        );
    }
    // A missing workspace is the same refusal.
    let mut run = fx.run(&fx.alice_space);
    run.as_object_mut().unwrap().remove("workspace");
    let (status, _, _) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-ws-none"),
            &fx.create_body(run),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // A malformed id is refused with the id advice, never looked up as another thing.
    let mut run = fx.run(&fx.alice_space);
    run["workspace"] = json!({ "mode": "ID", "id": "th_notaspace" });
    let (status, json, _) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-ws-bad"),
            &fx.create_body(run),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(json["message"].as_str().unwrap().contains("sp_"));
    fx.assert_nothing_made();
}

#[tokio::test]
async fn thread_same_or_unset_is_refused() {
    let fx = fixture(0).await;
    for (i, thread) in [json!({ "mode": "SAME" }), json!({})]
        .into_iter()
        .enumerate()
    {
        let mut run = fx.run(&fx.alice_space);
        run["thread"] = thread.clone();
        let (status, _, text) = fx
            .invoke(
                &fx.alice_session,
                "schedule_create",
                Some(&format!("k-thr-{i}")),
                &fx.create_body(run),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{thread}: {text}");
    }
    fx.assert_nothing_made();
}

#[tokio::test]
async fn the_agent_is_required_and_must_be_the_spaces_own() {
    let fx = fixture(0).await;
    // Missing.
    let mut run = fx.run(&fx.alice_space);
    run.as_object_mut().unwrap().remove("agentUrn");
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-a0"),
            &fx.create_body(run),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(json["message"].as_str().unwrap().contains("agentUrn"));
    // Another agent than the Space's.
    let mut run = fx.run(&fx.alice_space);
    run["agentUrn"] = json!(OTHER_AGENT);
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-a1"),
            &fx.create_body(run),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(json["message"]
        .as_str()
        .unwrap()
        .contains("space_agent_mismatch"));
    // An agent the user cannot see.
    let mut run = fx.run(&fx.alice_space);
    run["agentUrn"] = json!("urn:vam:agent:local.vam.dev/acme/nobody");
    let (status, _, _) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-a2"),
            &fx.create_body(run),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Two different agents named.
    let mut body = fx.create_body(fx.run(&fx.alice_space));
    body["agentUrn"] = json!(OTHER_AGENT);
    let (status, _, _) = fx
        .invoke(&fx.alice_session, "schedule_create", Some("k-a3"), &body)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    fx.assert_nothing_made();
}

#[tokio::test]
async fn an_apps_space_is_refused_as_in_the_run_path() {
    let fx = fixture(0).await;
    let app = fx
        .store
        .create_shared_app_once("alice", "app-key", "n", AGENT, "1.0.0")
        .unwrap()
        .app_id;
    let (space, _) = fx
        .store
        .get_or_create_app_space("alice", &app, "customer-1", "x", true)
        .unwrap();
    assert_eq!(space.agent_urn.as_deref(), Some(AGENT));
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("k-app"),
            &fx.create_body(fx.run(&space.space_id)),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    assert!(json["message"]
        .as_str()
        .unwrap()
        .contains("space_not_found"));
    fx.assert_nothing_made();
}

#[tokio::test]
async fn a_tool_not_in_user_tools_is_forbidden_even_when_it_is_a_grant_tool() {
    let fx = fixture(0).await;
    // `schedule_update` is exported and a grant tool, `schedule_run_now` exported; neither is a
    // user tool. An unknown tool is refused the same way.
    for tool in ["schedule_update", "schedule_run_now", "schedule_nope"] {
        let (status, _, text) = fx
            .invoke(
                &fx.alice_session,
                tool,
                Some(&format!("k-{tool}")),
                &fx.create_body(fx.run(&fx.alice_space)),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{tool}: {text}");
    }
    fx.assert_nothing_made();
}

#[tokio::test]
async fn an_unknown_or_disabled_broker_is_not_found() {
    let fx = fixture(0).await;
    let (status, _, _) = send(
        &fx.app,
        "POST",
        "/v1/brokers/no.such/tools/schedule_create:invoke",
        Some(&fx.alice_session),
        Some("k-nb"),
        Some(&fx.create_body(fx.run(&fx.alice_space))),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The segment must end in `:invoke`.
    let (status, _, _) = send(
        &fx.app,
        "POST",
        &format!("/v1/brokers/{BROKER}/tools/schedule_create"),
        Some(&fx.alice_session),
        Some("k-nv"),
        Some(&fx.create_body(fx.run(&fx.alice_space))),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    fx.assert_nothing_made();
}

#[tokio::test]
async fn only_a_user_session_may_call_never_a_key_or_a_broker_holder() {
    let fx = fixture(0).await;
    let body = fx.create_body(fx.run(&fx.alice_space));

    // The user's own API key.
    let (status, _, text) = fx
        .invoke(&fx.alice_key, "schedule_create", Some("k-key"), &body)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");

    // A `broker:` holder: a grant the broker holds, presented as a bearer.
    let (grant, token) = fx
        .store
        .insert_grant_credential(&GrantInsert {
            name: "grant".to_string(),
            owner_user_id: "alice".to_string(),
            holder: format!("broker:{BROKER}"),
            target_kind: "space".to_string(),
            target_id: fx.alice_space.clone(),
            constraints_json: "{}".to_string(),
            issued_via: "invoke".to_string(),
            source_run_id: None,
            tool_name: Some("schedule_create".to_string()),
            scopes: vec!["runs:start".to_string(), "runs:write".to_string()],
            expires_at: 4_102_444_800,
        })
        .unwrap();
    let (status, _, text) = fx
        .invoke(&token, "schedule_create", Some("k-grant"), &body)
        .await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED,
        "a broker holder is refused: {status} {text}"
    );

    // No bearer at all.
    let (status, _, _) = send(
        &fx.app,
        "POST",
        &format!("/v1/brokers/{BROKER}/tools/schedule_create:invoke"),
        None,
        Some("k-none"),
        Some(&body),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    assert_eq!(fx.calls(), 0);
    // Only the grant this test inserted exists.
    assert_eq!(fx.grants("alice").len(), 1);
    assert_eq!(fx.grants("alice")[0].key_id, grant.key_id);
}

#[tokio::test]
async fn a_missing_or_blank_idempotency_key_is_rejected() {
    let fx = fixture(0).await;
    let body = fx.create_body(fx.run(&fx.alice_space));
    for key in [None, Some(""), Some("   ")] {
        let (status, _, text) = fx
            .invoke(&fx.alice_session, "schedule_create", key, &body)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key:?}: {text}");
        assert!(text.contains("Idempotency-Key"), "{text}");
    }
    fx.assert_nothing_made();
}

#[tokio::test]
async fn the_same_key_replays_the_first_answer_and_issues_nothing_more() {
    let fx = fixture(0).await;
    let body = fx.create_body(fx.run(&fx.alice_space));
    let (s1, j1, t1) = fx
        .invoke(&fx.alice_session, "schedule_create", Some("same"), &body)
        .await;
    assert_eq!(s1, StatusCode::OK, "{t1}");
    let (s2, j2, _) = fx
        .invoke(&fx.alice_session, "schedule_create", Some("same"), &body)
        .await;
    assert_eq!(s2, StatusCode::OK);
    assert_eq!(j1, j2, "the same answer, the same thread and grant ids");
    assert_eq!(fx.calls(), 1, "the broker is called once");
    assert_eq!(fx.grants("alice").len(), 1, "one grant");

    // Another key is another call, and mints its own grant.
    let (s3, j3, _) = fx
        .invoke(&fx.alice_session, "schedule_create", Some("other"), &body)
        .await;
    assert_eq!(s3, StatusCode::OK);
    assert_ne!(j1["resolved"]["grantId"], j3["resolved"]["grantId"]);
    assert_eq!(fx.calls(), 2);

    // The same key for a different request is a conflict, not a replay.
    let mut other_body = body.clone();
    other_body["arguments"]["title"] = json!("Another title");
    let (s4, _, t4) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("same"),
            &other_body,
        )
        .await;
    assert_eq!(s4, StatusCode::CONFLICT, "{t4}");
    assert_eq!(fx.calls(), 2);

    // Another user's identical key is theirs alone.
    let bobs = fx
        .store
        .create_space("bob", Some(AGENT), "bobs", "api", None)
        .unwrap()
        .space_id;
    let (s5, j5, _) = fx
        .invoke(
            &fx.bob_session,
            "schedule_create",
            Some("same"),
            &fx.create_body(fx.run(&bobs)),
        )
        .await;
    assert_eq!(s5, StatusCode::OK);
    assert_eq!(j5["resolved"]["spaceId"], bobs.as_str());
    assert_eq!(fx.calls(), 3);
}

#[tokio::test]
async fn concurrent_calls_with_one_key_make_one_grant() {
    let fx = fixture(0).await;
    let body = fx.create_body(fx.run(&fx.alice_space));
    let (a, b) = tokio::join!(
        fx.invoke(&fx.alice_session, "schedule_create", Some("race"), &body),
        fx.invoke(&fx.alice_session, "schedule_create", Some("race"), &body),
    );
    assert_eq!(a.0, StatusCode::OK, "{}", a.2);
    assert_eq!(b.0, StatusCode::OK, "{}", b.2);
    assert_eq!(a.1, b.1);
    assert_eq!(fx.calls(), 1);
    assert_eq!(fx.grants("alice").len(), 1);
}

#[tokio::test]
async fn a_broker_refusal_revokes_the_grant_and_is_not_kept_for_replay() {
    let fx = fixture(0).await;
    *fx.mode.lock().unwrap() = Mode::ToolError;
    let body = fx.create_body(fx.run(&fx.alice_space));
    let (status, json, text) = fx
        .invoke(&fx.alice_session, "schedule_create", Some("bad"), &body)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(json["message"]
        .as_str()
        .unwrap()
        .contains("`when` is wrong"));
    assert!(!text.contains("vam_rg_"), "the token is redacted: {text}");
    assert_eq!(fx.calls(), 1);
    assert_eq!(fx.live_grants("alice"), 0, "the grant is withdrawn");
    // The thread this call made is gone with the grant (it was NEW).
    let threads = fx.store.list_thread_rows("alice", &fx.alice_space).unwrap();
    assert!(threads.is_empty(), "{threads:?}");

    // The same key can be tried again once the broker answers.
    *fx.mode.lock().unwrap() = Mode::Ok;
    let (status, _, text) = fx
        .invoke(&fx.alice_session, "schedule_create", Some("bad"), &body)
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.live_grants("alice"), 1);
}

#[tokio::test]
async fn the_grant_token_is_redacted_from_a_broker_echo() {
    let fx = fixture(0).await;
    *fx.mode.lock().unwrap() = Mode::EchoToken;
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_create",
            Some("echo"),
            &fx.create_body(fx.run(&fx.alice_space)),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let sent = fx.seen.lock().unwrap()[0].run_grant.clone().unwrap().token;
    assert!(!text.contains(&sent), "{text}");
    assert!(!json["item"]["echo"].as_str().unwrap().contains("vam_rg_"));
}

#[tokio::test]
async fn the_live_grant_cap_is_the_agent_paths() {
    let fx = fixture(1).await;
    let body = fx.create_body(fx.run(&fx.alice_space));
    let (status, _, text) = fx
        .invoke(&fx.alice_session, "schedule_create", Some("c1"), &body)
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, json, text) = fx
        .invoke(&fx.alice_session, "schedule_create", Some("c2"), &body)
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{text}");
    assert!(json["message"].as_str().unwrap().contains("grant_limit"));
    assert_eq!(fx.calls(), 1);
}

#[tokio::test]
async fn a_user_tool_that_is_not_a_grant_tool_needs_an_agent_and_mints_nothing() {
    let fx = fixture(0).await;
    // No agent named: refused.
    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_list",
            Some("l0"),
            &json!({ "arguments": {} }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(json["message"].as_str().unwrap().contains("agentUrn"));
    assert_eq!(fx.calls(), 0);

    let (status, json, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_list",
            Some("l1"),
            &json!({ "agentUrn": AGENT, "arguments": { "limit": 5 } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(json["item"]["tool"], "schedule_list");
    assert!(json.get("resolved").is_none());
    let seen = fx.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].run_grant.is_none());
    let caller = seen[0].caller_context.clone().unwrap();
    assert_eq!(
        (caller.user_id.as_str(), caller.agent_urn.as_str()),
        ("alice", AGENT)
    );
    assert!(fx.grants("alice").is_empty());
}

#[tokio::test]
async fn a_run_on_a_tool_that_mints_no_grant_mints_none() {
    let fx = fixture(0).await;
    // `schedule_list` is not a grant tool: a `run` argument is passed on to the broker (which
    // refuses an unknown argument) and never makes a grant.
    let (status, _, text) = fx
        .invoke(
            &fx.alice_session,
            "schedule_list",
            Some("l2"),
            &json!({ "agentUrn": AGENT, "arguments": { "run": fx.run(&fx.alice_space) } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(fx.seen.lock().unwrap()[0].run_grant.is_none());
    assert!(fx.grants("alice").is_empty());
}

#[tokio::test]
async fn a_grant_tool_without_run_and_a_bad_body_are_refused() {
    let fx = fixture(0).await;
    for (i, body) in [
        json!({ "arguments": { "title": "x" } }),
        json!({ "arguments": [] }),
        json!({ "arguments": { "run": fx.run(&fx.alice_space) }, "extra": 1 }),
        json!([1]),
    ]
    .into_iter()
    .enumerate()
    {
        let (status, _, text) = fx
            .invoke(
                &fx.alice_session,
                "schedule_create",
                Some(&format!("b{i}")),
                &body,
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {text}");
    }
    fx.assert_nothing_made();
}
