//! The fix on a typed denial's card, answered through `POST /v1/change-requests/{decisionRef}/decide`
//! (`denial_fix.rs`). Only the refused caller answers it, once; the host applies it with their
//! rights, opens the form that finishes it, or sends it to whoever holds the right. Change,
//! target and who come from the stored row, never from the body.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::denial_fix::{self, CLAIM_STALE_SECS};
use vam_orchestrator::denials::NewDenial;
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES, ORG_ADMIN_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;
use vam_spec::v1::{DenialReason, FixChange, FixWho};

const URN: &str = "urn:vam:agent:hub.example.dev/acme/helper";
const MISSING: &str = "dnl_00000000000000000000000000";

fn state(store: Arc<SqliteWorkflowStore>) -> AppState {
    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
    let vault = SecretsVault::for_tests(store.clone());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _cmd_rx) = SessionManager::new(
        store.clone(),
        Arc::new(CidAllocator::default()),
        vmm_factory,
    );
    AppState {
        store,
        vault,
        manager,
        pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
        listen_addr: "127.0.0.1:8080".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    }
}

struct World {
    store: Arc<SqliteWorkflowStore>,
    app: axum::Router,
    keys: std::collections::BTreeMap<&'static str, String>,
}

fn key(store: &SqliteWorkflowStore, user: &str, scopes: &[&str]) -> String {
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_string()).collect();
    store
        .create_api_key_owned(
            &format!("key-{user}"),
            user,
            &secret,
            &format!("User::\"{user}\""),
            &scopes,
            user,
        )
        .expect("key");
    secret
}

fn world() -> World {
    let store = Arc::new(SqliteWorkflowStore::in_memory().expect("store"));
    for (id, role) in [
        ("alice", UserRole::Member),
        ("bob", UserRole::Member),
        ("owner1", UserRole::Member),
        ("admin1", UserRole::OrgAdmin),
    ] {
        store.create_user_with_role(id, id, role).expect("user");
    }
    let spec = vam_spec::v1::AgentSpec {
        resource_id: Some(vam_spec::v1::ResourceId { urn: URN.into() }),
        display_name: "Helper".into(),
        role: "assistant".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
        ),
        ..Default::default()
    };
    store
        .publish_agent_draft_with_owner(&spec, "owner1")
        .expect("agent");
    let mut keys = std::collections::BTreeMap::new();
    for user in ["alice", "bob", "owner1"] {
        keys.insert(user, key(&store, user, MEMBER_SCOPES));
    }
    keys.insert("admin1", key(&store, "admin1", ORG_ADMIN_SCOPES));
    // A key that may read notifications and nothing else.
    store
        .create_user_with_role("reader", "reader", UserRole::Member)
        .expect("reader");
    keys.insert("reader", key(&store, "reader", &["notifications:read"]));
    let app = api::router(state(store.clone()));
    World { store, app, keys }
}

struct Reply {
    status: StatusCode,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

impl World {
    async fn send(&self, req: Request<Body>) -> Reply {
        let r = self.app.clone().oneshot(req).await.expect("response");
        let status = r.status();
        let mut headers: Vec<(String, String)> = r
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
            .collect();
        headers.sort();
        let body = String::from_utf8(
            axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .expect("body")
                .to_vec(),
        )
        .expect("utf8");
        Reply {
            status,
            headers,
            body,
        }
    }

    async fn decide_raw(&self, who: &str, id: &str, idem: Option<&str>, body: String) -> Reply {
        let mut b = Request::builder()
            .method("POST")
            .uri(format!("/v1/change-requests/{id}/decide"))
            .header("authorization", format!("Bearer {}", self.keys[who]))
            .header("content-type", "application/json");
        if let Some(i) = idem {
            b = b.header("Idempotency-Key", i);
        }
        self.send(b.body(Body::from(body)).unwrap()).await
    }

    /// Fix it (or Ask for it) on the card of `id`.
    async fn fix(&self, who: &str, id: &str) -> Reply {
        self.decide_raw(
            who,
            id,
            Some("k-1"),
            json!({ "decision": "approve" }).to_string(),
        )
        .await
    }

    async fn dismiss(&self, who: &str, id: &str) -> Reply {
        self.decide_raw(
            who,
            id,
            Some("k-2"),
            json!({ "decision": "refuse" }).to_string(),
        )
        .await
    }

    async fn get(&self, who: &str, uri: &str) -> Reply {
        self.send(
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", format!("Bearer {}", self.keys[who]))
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn requested(&self, who: &str) -> Vec<Value> {
        let r = self
            .get(who, "/v1/notifications?kind=change.requested")
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        r.json()["records"].as_array().cloned().unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    fn denial(
        &self,
        caller: &str,
        reason: DenialReason,
        change: FixChange,
        who: FixWho,
        agent: &str,
        subject: &str,
        target: &str,
    ) -> String {
        self.store
            .insert_denial(&NewDenial {
                run_id: Some("run-1"),
                session_id: "s1",
                caller_user_id: caller,
                agent_urn: agent,
                agent_version: "",
                reason,
                subject,
                deciding_scope: "org",
                target,
                change,
                who,
                decided_by: "connector_gate",
                rules: None,
            })
            .expect("denial")
    }

    fn connector(&self, caller: &str) -> String {
        self.denial(
            caller,
            DenialReason::ConnectorDisabled,
            FixChange::EnableConnector,
            FixWho::OrgAdmin,
            URN,
            "microsoft-365",
            "microsoft-365",
        )
    }

    fn host(&self, caller: &str, agent: &str, host: &str) -> String {
        self.denial(
            caller,
            DenialReason::EgressRule,
            FixChange::AllowHost,
            FixWho::AgentOwner,
            agent,
            host,
            host,
        )
    }
}

#[tokio::test]
async fn only_the_refused_caller_answers_a_card_and_every_other_reference_is_one_404() {
    let w = world();
    let alices = w.connector("alice");
    let text_only = w.denial(
        "bob",
        DenialReason::Quota,
        FixChange::RaiseLimit,
        FixWho::Self_,
        URN,
        "run-1",
        "run-1",
    );
    let refused = [
        w.fix("bob", &alices).await,
        w.fix("bob", MISSING).await,
        w.fix("bob", &text_only).await,
        w.fix("bob", &format!("dnl_{}", "d".repeat(300))).await,
    ];
    for r in &refused {
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
        assert_eq!(r.json()["code"], "NotFound");
    }
    // Another member's real reference answers with the same headers as one that never existed.
    let names = |r: &Reply| r.headers.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
    assert_eq!(names(&refused[0]), names(&refused[1]));
    // ... and the same body: the text does not echo the id.
    assert_eq!(refused[0].json()["message"], "denial not found");
    for r in &refused[1..] {
        assert_eq!(r.body, refused[0].body);
    }
    // The text names the id the caller sent, nothing about the denial behind it.
    assert!(!refused[0].body.contains("ENABLE_CONNECTOR"));
    assert!(!refused[0].body.contains("microsoft-365"));
    // A key without `runs:write` is refused whatever the reference.
    let reader = w.fix("reader", &alices).await;
    assert_eq!(reader.status, StatusCode::FORBIDDEN, "{}", reader.body);
    for user in ["admin1", "alice", "bob", "owner1"] {
        assert!(w.requested(user).await.is_empty(), "{user}");
    }
}

#[tokio::test]
async fn a_member_asks_an_admin_once_and_the_admin_decides_it_in_the_queue() {
    let w = world();
    let alices = w.connector("alice");
    let first = w.fix("alice", &alices).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let b = first.json();
    assert_eq!(b["request"]["id"], alices.as_str());
    assert_eq!(b["request"]["state"], "pending");
    assert_eq!(b["request"]["routedTo"], "org_admin");
    assert_eq!(b["request"]["source"], "denial");
    assert_eq!(b["request"]["change"], "ENABLE_CONNECTOR");
    assert_eq!(b["note"], "Sent to an org admin. Nothing has changed yet.");
    assert!(b.get("next").is_none());
    let rows = w.requested("admin1").await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["action"]["target"]["id"], alices.as_str());
    assert!(w.requested("alice").await.is_empty());
    assert!(w.requested("bob").await.is_empty());

    // The same card again: already answered.
    let again = w.fix("alice", &alices).await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    // A second refusal of the same fix answers with the waiting row and tells nobody.
    let second = w.fix("alice", &w.connector("alice")).await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.body);
    assert_eq!(second.json()["existing"], true);
    assert_eq!(second.json()["request"]["id"], alices.as_str());
    assert_eq!(w.requested("admin1").await.len(), 1);

    // The admin finds it in the queue; approving it opens the node's connector settings.
    let q = w.get("admin1", "/v1/change-requests").await;
    assert_eq!(q.status, StatusCode::OK, "{}", q.body);
    assert_eq!(q.json()["requests"][0]["id"], alices.as_str());
    let d = w.fix("admin1", &alices).await;
    assert_eq!(d.status, StatusCode::OK, "{}", d.body);
    assert_eq!(d.json()["request"]["state"], "approved");
    assert_eq!(d.json()["next"]["form"], "enable");
    assert_eq!(d.json()["next"]["target"], "microsoft-365");
    let decided = w
        .get("alice", "/v1/notifications?kind=change.decided")
        .await;
    assert_eq!(decided.json()["records"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn the_callers_own_fix_opens_its_form_and_dismiss_closes_the_card() {
    let w = world();
    let connect = w.denial(
        "alice",
        DenialReason::ConnectorNotConnected,
        FixChange::ConnectConnector,
        FixWho::Self_,
        "",
        "jira",
        "jira",
    );
    let r = w.fix("alice", &connect).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["request"]["state"], "approved");
    assert_eq!(r.json()["request"]["routedTo"], "self");
    assert_eq!(
        r.json()["next"],
        json!({ "form": "connect", "target": "jira" })
    );

    let secret = w.denial(
        "alice",
        DenialReason::SecretMissing,
        FixChange::SetSecret,
        FixWho::Self_,
        URN,
        "jira-token",
        "jira-token",
    );
    let r = w.fix("alice", &secret).await;
    assert_eq!(
        r.json()["next"],
        json!({ "form": "secret", "target": "jira-token", "scope": "user" })
    );

    let other = w.denial(
        "alice",
        DenialReason::ConnectorNotConnected,
        FixChange::ConnectConnector,
        FixWho::Self_,
        "",
        "github",
        "github",
    );
    let r = w.dismiss("alice", &other).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["request"]["state"], "refused");
    assert!(r.json().get("next").is_none());
    let r = w.fix("alice", &other).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    for user in ["admin1", "owner1", "alice"] {
        assert!(w.requested(user).await.is_empty(), "{user}");
    }
}

#[tokio::test]
async fn a_host_goes_to_the_owner_unless_the_caller_owns_the_agent() {
    let w = world();
    let r = w.fix("alice", &w.host("alice", URN, "example.com")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["request"]["state"], "pending");
    assert_eq!(r.json()["request"]["routedTo"], "agent_owner");
    assert_eq!(
        r.json()["note"],
        "Sent to the agent's owner. Nothing has changed yet."
    );
    assert_eq!(w.requested("owner1").await.len(), 1);
    assert!(w.requested("admin1").await.is_empty());

    // The owner refused on their own agent applies it straight into their draft.
    let r = w
        .fix("owner1", &w.host("owner1", URN, "mine.example.com"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["request"]["state"], "approved", "{}", r.body);
    let perms = w
        .get("owner1", &format!("/v1/agents/{URN}/permissions"))
        .await;
    assert!(perms.body.contains("mine.example.com"), "{}", perms.body);
    assert_eq!(w.requested("owner1").await.len(), 1);

    // An agent the catalog no longer has: nobody to ask.
    let gone = "urn:vam:agent:hub.example.dev/acme/gone";
    let r = w
        .fix("alice", &w.host("alice", gone, "x.example.com"))
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(r.json()["code"], "FailedPrecondition");

    // A deactivated owner is not asked.
    w.store.deactivate_user("owner1").expect("deactivate");
    let r = w
        .fix("alice", &w.host("alice", URN, "later.example.com"))
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
}

#[tokio::test]
async fn the_same_host_for_another_agent_is_asked_again() {
    let w = world();
    let other = "urn:vam:agent:hub.example.dev/acme/other";
    let spec = vam_spec::v1::AgentSpec {
        resource_id: Some(vam_spec::v1::ResourceId { urn: other.into() }),
        display_name: "Other".into(),
        role: "assistant".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
        ),
        ..Default::default()
    };
    w.store
        .publish_agent_draft_with_owner(&spec, "bob")
        .expect("agent");
    let first = w.fix("alice", &w.host("alice", URN, "example.com")).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    // Another card for the same host on the same agent is the waiting ask.
    let again = w.fix("alice", &w.host("alice", URN, "example.com")).await;
    assert_eq!(again.json()["existing"], true, "{}", again.body);
    // The same host on another agent goes to that agent's owner.
    let other_ask = w.fix("alice", &w.host("alice", other, "example.com")).await;
    assert_eq!(other_ask.status, StatusCode::OK, "{}", other_ask.body);
    assert!(other_ask.json()["existing"].is_null(), "{}", other_ask.body);
    assert_eq!(w.requested("bob").await.len(), 1);
    assert_eq!(w.requested("owner1").await.len(), 1);
}

#[tokio::test]
async fn host_fixes_sent_to_the_owner_stop_at_ten_a_day_per_agent() {
    let w = world();
    for i in 0..10 {
        let r = w
            .fix("alice", &w.host("alice", URN, &format!("h{i}.example.com")))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{i}: {}", r.body);
    }
    let r = w
        .fix("alice", &w.host("alice", URN, "h-over.example.com"))
        .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.body);
    assert_eq!(r.json()["code"], "ResourceExhausted");
    assert_eq!(w.requested("owner1").await.len(), 10);
}

#[tokio::test]
async fn two_clicks_at_once_answer_once() {
    let w = world();
    let alices = w.connector("alice");
    let (a, b) = tokio::join!(w.fix("alice", &alices), w.fix("alice", &alices));
    let mut statuses = [a.status, b.status];
    statuses.sort();
    assert_eq!(statuses[0], StatusCode::OK, "{} / {}", a.body, b.body);
    // The other click is refused while the first is mid-answer. Arriving after it, it is told
    // that the request is already there. Either way one request is made.
    let both_new = statuses[1] == StatusCode::OK
        && !a.body.contains("\"existing\":true")
        && !b.body.contains("\"existing\":true");
    assert!(!both_new, "{} / {}", a.body, b.body);
    assert_eq!(w.requested("admin1").await.len(), 1);
}

#[tokio::test]
async fn a_malformed_answer_is_refused() {
    let w = world();
    let alices = w.connector("alice");
    let r = w.decide_raw("alice", &alices, Some("k"), "{}".into()).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    let r = w
        .decide_raw(
            "alice",
            &alices,
            Some("k"),
            json!({"decision": "always"}).to_string(),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    let r = w
        .decide_raw(
            "alice",
            &alices,
            Some("k"),
            json!({"decision": "approve", "change": "ALLOW_TOOL"}).to_string(),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    let r = w
        .decide_raw(
            "alice",
            &alices,
            None,
            json!({"decision": "approve"}).to_string(),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(w.requested("admin1").await.is_empty());
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
}

/// Claims `id` for `caller` as an answer that started `ago` seconds back and never finished.
fn stuck_claim(w: &World, caller: &str, id: &str, ago: i64, approve: bool) -> i64 {
    let den = w.store.get_denial(id).expect("read").expect("denial");
    let o = denial_fix::offered(den, caller, now()).expect("offered");
    w.store
        .claim_denial_fix(&o, now() - ago, approve)
        .expect("claim")
        .expect("claimed")
}

#[tokio::test]
async fn a_click_takes_over_a_stuck_claim_for_the_same_answer_and_fences_the_old_one() {
    let w = world();
    let alices = w.connector("alice");
    let old = stuck_claim(&w, "alice", &alices, CLAIM_STALE_SECS + 5, true);
    let r = w.fix("alice", &alices).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["request"]["state"], "pending");
    assert_eq!(w.requested("admin1").await.len(), 1);
    // The old answer, should it still be running, can neither settle nor release the new row.
    let late = w
        .store
        .settle_denial_fix(&alices, old, "refused", "self", "alice", now());
    assert!(late.is_err(), "{late:?}");
    w.store.release_denial_fix(&alices, old);
    // The row stays the new answer's: the card is answered, and the admin still has it once.
    let again = w.fix("alice", &alices).await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    let q = w.get("admin1", "/v1/change-requests").await;
    assert_eq!(q.json()["requests"][0]["id"], alices.as_str());
    assert_eq!(q.json()["requests"][0]["state"], "pending");
    assert_eq!(w.requested("admin1").await.len(), 1);
}

#[tokio::test]
async fn a_click_waits_for_a_claim_in_flight_and_never_overturns_the_other_answer() {
    let w = world();
    // An answer still running holds the card.
    let running = w.connector("alice");
    stuck_claim(&w, "alice", &running, 1, true);
    let r = w.fix("alice", &running).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    // A stuck Dismiss is never taken over by Fix it, nor a stuck Fix it by Dismiss.
    let dismissed = w.connector("alice");
    stuck_claim(&w, "alice", &dismissed, CLAIM_STALE_SECS + 5, false);
    let r = w.fix("alice", &dismissed).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let fixed = w.connector("alice");
    stuck_claim(&w, "alice", &fixed, CLAIM_STALE_SECS + 5, true);
    let r = w.dismiss("alice", &fixed).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert!(w.requested("admin1").await.is_empty());
    // Another member still gets the one 404, claimed or not.
    let r = w.fix("bob", &fixed).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
}
