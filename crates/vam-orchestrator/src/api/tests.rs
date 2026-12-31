//! The routes that know the secrets named `copies/...`, asked by everyone who may ask (DS-R604).

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::api::auth::ControlPlanePdp;
use crate::api::{router, AppState};
use crate::keys::default_scopes_for_role;
use crate::manager::SessionManager;
use crate::secrets::{SecretKind, SecretScope, SecretsVault};
use crate::users::UserRole;
use crate::workflow::SqliteWorkflowStore;

pub(super) const OPERATOR: &str = "key-of-the-operator";
/// A narrower key of the operator: neither `brokers:admin` nor `keys:admin`, which stands for all.
pub(super) const NARROW: &str = "narrow-key-of-the-operator";
pub(super) const ADMIN: &str = "key-of-an-org-admin";
pub(super) const MEMBER: &str = "key-of-a-member";

pub(super) struct Api {
    pub app: axum::Router,
    pub store: Arc<SqliteWorkflowStore>,
    pub vault: Arc<SecretsVault>,
    asked: std::cell::Cell<u32>,
}

impl Api {
    pub fn new() -> Self {
        Self::on(Arc::new(SqliteWorkflowStore::in_memory().unwrap()))
    }

    /// The routes over a store that a test has set up.
    pub fn on(store: Arc<SqliteWorkflowStore>) -> Self {
        for (user, role) in [
            ("opal", UserRole::Operator),
            ("olga", UserRole::OrgAdmin),
            ("ada", UserRole::Member),
        ] {
            store.create_user_with_role(user, user, role).unwrap();
        }
        let all = default_scopes_for_role(UserRole::Operator);
        let mut narrow = all.clone();
        narrow.retain(|scope| scope != "brokers:admin" && scope != "keys:admin");
        for (user, secret, scopes) in [
            ("opal", OPERATOR, all),
            ("opal", NARROW, narrow),
            ("olga", ADMIN, default_scopes_for_role(UserRole::OrgAdmin)),
            ("ada", MEMBER, default_scopes_for_role(UserRole::Member)),
        ] {
            let principal = format!("User::\"{user}\"");
            store
                .create_api_key_owned(secret, user, secret, &principal, &scopes, user)
                .unwrap();
        }
        let (manager, _rx) = SessionManager::new(
            store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_vm_id, _cid| -> Box<dyn vam_core::Vmm> { unreachable!("no VM here") }),
        );
        let vault = SecretsVault::for_tests(store.clone());
        let app = router(AppState {
            store: store.clone(),
            vault: vault.clone(),
            manager,
            pdp: Arc::new(ControlPlanePdp::new().unwrap()),
            listen_addr: "127.0.0.1:0".into(),
            draining: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(true)),
            e2e_mock_scripts: false,
        });
        Self {
            app,
            store,
            vault,
            asked: std::cell::Cell::new(0),
        }
    }

    /// Status and body of a request with an idempotency key of its own.
    pub async fn call(&self, key: &str, method: &str, uri: &str, body: &Value) -> (u16, Value) {
        self.asked.set(self.asked.get() + 1);
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {key}"))
            .header("content-type", "application/json")
            .header("idempotency-key", format!("copies-{}", self.asked.get()));
        let body = match body {
            Value::Null => Body::empty(),
            body => Body::from(body.to_string()),
        };
        let answer = self.app.clone().oneshot(request.body(body).unwrap()).await;
        let answer = answer.unwrap();
        let status = answer.status().as_u16();
        let bytes = answer.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let json = serde_json::from_str(&text).unwrap_or(json!({ "raw": text }));
        (status, json)
    }
}

const NAME: &str = "copies/storage-password";
const VALUE: &str = "a-value-nobody-gets-back";

#[tokio::test]
async fn copies_names_are_the_operators_on_every_secrets_route() {
    let api = Api::new();
    let kind = SecretKind::Egress;
    let to = ["storage.example".to_string()];
    let put = |name: &str| api.vault.put_copies_secret(name, VALUE, kind, &to, None);
    put(NAME).unwrap();
    let app = |owner: &str| {
        let made =
            api.store
                .create_shared_app_once(owner, "one", "An app", "urn:vam:agent:a", "1.0.0");
        made.unwrap().app_id
    };
    let ask = json!({ "requirements": [{ "name": NAME, "required": true }] });
    // Letters, outer spaces and escapes don't hide a name.
    for name in [
        NAME,
        "Copies/storage-password",
        " copies/x",
        "COPIES/check-1",
    ] {
        let encoded: String = name
            .bytes()
            .map(|b| match b {
                b' ' => "%20".into(),
                b'/' if name == NAME => "/".into(),
                b'/' => "%2F".into(),
                b => char::from(b).to_string(),
            })
            .collect();
        for (key, owner) in [(ADMIN, "olga"), (NARROW, "opal"), (MEMBER, "ada")] {
            let app = app(owner);
            let new = json!({ "bindingId": name, "value": "other", "kind": 2, "scope": 1 });
            let own = json!({ "bindingId": name, "value": "other", "kind": 2, "scope": 2 });
            let asked = json!({ "requirements": [{ "name": name, "required": false }] });
            let of_app = json!({ "value": "other" });
            let none = Value::Null;
            let requests = [
                ("PUT", "/v1/secrets".to_string(), &new),
                ("PUT", "/v1/secrets".to_string(), &own),
                ("GET", format!("/v1/secrets/{encoded}"), &none),
                ("GET", format!("/v1/secrets/{encoded}?scope=user"), &none),
                ("DELETE", format!("/v1/secrets/{encoded}?scope=org"), &none),
                ("DELETE", format!("/v1/secrets/{encoded}?scope=user"), &none),
                ("POST", "/v1/secrets/resolve".to_string(), &asked),
                ("PUT", "/v1/org/secrets".to_string(), &new),
                ("DELETE", format!("/v1/org/secrets/{encoded}"), &none),
                ("PUT", format!("/v1/apps/{app}/secrets/{encoded}"), &of_app),
                ("GET", format!("/v1/apps/{app}/secrets/{encoded}"), &none),
                ("DELETE", format!("/v1/apps/{app}/secrets/{encoded}"), &none),
            ];
            for (method, uri, body) in requests {
                let (status, answer) = api.call(key, method, &uri, body).await;
                assert_eq!(status, 403, "{key} {method} {uri}: {answer}");
                assert!(!answer.to_string().contains(VALUE));
            }
            for uri in ["/v1/secrets", "/v1/secrets?scope=org", "/v1/org/secrets"] {
                let (status, answer) = api.call(key, "GET", uri, &none).await;
                let hidden = !answer.to_string().to_lowercase().contains("copies/");
                assert!(status == 403 || hidden, "{key} {uri}: {answer}");
            }
        }
    }
    // Nothing was changed by all that.
    let host = "storage.example";
    let there = api.vault.copies_password(NAME, host).unwrap();
    assert_eq!(secrecy::ExposeSecret::expose_secret(&there), VALUE);

    // The operator does all of it, and never gets the value.
    let body = json!({ "bindingId": "copies/other", "value": VALUE, "kind": 2, "scope": 1 });
    for (method, uri, body) in [
        ("PUT", "/v1/secrets", &body),
        ("PUT", "/v1/org/secrets", &body),
        ("GET", "/v1/secrets", &Value::Null),
        ("GET", "/v1/org/secrets", &Value::Null),
        ("GET", "/v1/secrets/copies/other?scope=org", &Value::Null),
        ("POST", "/v1/secrets/resolve", &ask),
        ("DELETE", "/v1/org/secrets/copies/other", &Value::Null),
    ] {
        let (status, answer) = api.call(OPERATOR, method, uri, body).await;
        assert_eq!(status, 200, "{method} {uri}: {answer}");
        let text = answer.to_string();
        assert!(text.contains("copies/"), "{method} {uri}: {text}");
        assert!(!text.contains(VALUE), "{method} {uri}");
        if uri.ends_with("resolve") {
            assert_eq!(
                answer["missing"].as_array().map_or(0, Vec::len),
                0,
                "{answer}"
            );
            assert_eq!(answer["statuses"][0]["configured"], true, "{answer}");
        }
    }
    // Only in org scope, and never for an App.
    let own = json!({ "bindingId": NAME, "value": "x", "kind": 2, "scope": 2 });
    assert_eq!(api.call(OPERATOR, "PUT", "/v1/secrets", &own).await.0, 400);
    let uri = format!("/v1/apps/{}/secrets/{NAME}", app("opal"));
    let value = json!({ "value": "x" });
    assert_eq!(api.call(OPERATOR, "PUT", &uri, &value).await.0, 400);
    let owned = api
        .store
        .get_host_secret_metadata(SecretScope::User, "opal", NAME);
    assert!(owned.is_err());
}

/// DS-R612 on the routes that store a secret, and DS-R610's 409.
#[tokio::test]
async fn no_route_takes_a_recovery_key() {
    let api = Api::new();
    let key = "age-secret-KEY-1QQQQQQQQ";
    let secret = json!({ "bindingId": "x", "value": key, "kind": 2 });
    let hidden = secret.to_string().replace("age-", "\\u0061ge-");
    let hidden: Value = serde_json::from_str(&hidden).unwrap();
    let made =
        api.store
            .create_shared_app_once("opal", "one", "An app", "urn:vam:agent:a", "1.0.0");
    let of_app = format!("/v1/apps/{}/secrets/x", made.unwrap().app_id);
    for uri in ["/v1/secrets", "/v1/org/secrets", &of_app] {
        for body in [
            &secret,
            &hidden,
            &json!({ key: 1 }),
            &json!(["a", { "b": key }]),
        ] {
            let (status, answer) = api.call(OPERATOR, "PUT", uri, body).await;
            assert_eq!(status, 400, "{uri}: {answer}");
            let text = answer.to_string();
            assert!(text.contains("looks like a recovery key"), "{text}");
            assert!(!text.contains("1QQQ"), "{text}");
        }
    }
    let raw = "{\"value\": \"\\u0041GE-SECRET-KEY-1\"}";
    assert!(super::copies_secrets::holds_recovery_key(raw));
    assert!(!super::copies_secrets::holds_recovery_key(
        "{\"value\": \"age1abc\"}"
    ));
}
