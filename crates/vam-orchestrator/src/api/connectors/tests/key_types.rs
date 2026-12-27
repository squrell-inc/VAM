//! Key types in connector files (KT4): what the routes take, store, show and refuse.

use serde_json::{json, Value};

use super::*;
use crate::secrets::company::company_key_binding_id;
use crate::secrets::token_tests::key_file;
use crate::secrets::{HostSecretMetadata, SecretKind, ORG_OWNER_USER_ID};
use vam_spec::secret_auth::SecretAuth;

const NOTES_API: &str = "api.notesdesk.example";
const PASSWORD: &str = "pa ss:wörd-0123456789";
const CLIENT_SECRET: &str = "cs_live_0123456789abcdef";
const AWS_SECRET: &str = "wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY12";
const NOTHING_TO_CONNECT: &str = "Your company's account is used here. There is nothing to connect";

/// `notesdesk` with another way to sign in.
fn install(store: &SqliteWorkflowStore, provider: Value, edit: impl FnOnce(&mut Value)) {
    install_notesdesk_with(store, |file| {
        let company = !["basic", "api_key"].contains(&provider["kind"].as_str().unwrap());
        file["provider"] = provider;
        file["connection"]["holder"] = json!(if company { "org" } else { "user" });
        file["bindings"] = json!([{ "name": "api", "placeholder": "vamsec_notesdesk_api",
                                    "hosts": [NOTES_API] }]);
        edit(file);
    });
}

fn basic() -> Value {
    json!({ "kind": "basic", "fields": [
        { "name": "username", "label": "Email" }, { "name": "password", "label": "API token" }] })
}

fn client_credentials() -> Value {
    json!({ "kind": "client_credentials", "scopes": ["read"],
            "tokenUrl": "https://auth.notesdesk.example/oauth/token" })
}

fn google() -> Value {
    json!({ "kind": "google_service_account",
            "scopes": ["https://www.googleapis.com/auth/devstorage.read_only"] })
}

fn aws() -> Value {
    json!({ "kind": "aws", "region": "eu-west-1", "service": "dynamodb" })
}

/// The connector under a company address, `{subdomain}.notesdesk.example`.
fn with_address(file: &mut Value) {
    file["tenant"] =
        json!({ "name": "subdomain", "suffix": "notesdesk.example", "label": "Notesdesk address" });
    file["bindings"][0]["hosts"] = json!(["{subdomain}.notesdesk.example"]);
}

async fn put_node(app: &axum::Router, body: Value) -> (StatusCode, Value) {
    let uri = "/v1/connectors/notesdesk/node";
    call(app, "PUT", uri, "orgadmin-secret", Some(body)).await
}

/// The value the vault holds for the company, `None` without one.
fn company_value(state: &AppState) -> Option<String> {
    let row = company_key_binding_id("notesdesk");
    let read = state
        .vault
        .decrypt_secret_at(SecretScope::Org, ORG_OWNER_USER_ID, &row);
    read.ok()
        .map(|v| secrecy::ExposeSecret::expose_secret(&v).clone())
}

fn company_meta(state: &AppState) -> HostSecretMetadata {
    let row = company_key_binding_id("notesdesk");
    state
        .store
        .get_host_secret_metadata(SecretScope::Org, ORG_OWNER_USER_ID, &row)
        .unwrap()
}

fn client(id: &str, secret: &str) -> Value {
    json!({ "enabled": true, "client": { "clientId": id, "clientSecret": secret } })
}

fn aws_key(id: &str, secret: &str) -> Value {
    json!({ "enabled": true, "companyKey": { "accessKeyId": id, "secretAccessKey": secret } })
}

/// KT-R403.
#[tokio::test]
async fn a_wrong_pair_is_refused_without_repeating_it() {
    let (app, state) = app_world_with_state();
    install(&state.store, basic(), |_| {});
    let pair = |name: &str, password: &str| json!({ "username": name, "password": password });
    // Off: nothing is taken.
    let (s, b) = put_key(&app, "member-secret", pair("ada", PASSWORD)).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{b}");
    enable_notesdesk(&app, json!({ "enabled": true })).await;

    let (body, name, password) = (
        crate::connectors::PAIR_BODY_TEXT,
        crate::connectors::USERNAME_TEXT,
        crate::connectors::PASSWORD_TEXT,
    );
    for (sent, text) in [
        (json!({ "apiKey": "SECRETSECRET" }), body),
        (json!({ "username": "SECRETSECRET" }), body),
        (json!({ "password": "SECRETSECRET" }), body),
        (
            json!({ "username": "a", "password": "SECRETSECRET", "x": 1 }),
            body,
        ),
        (json!({ "username": 7, "password": ["SECRETSECRET"] }), body),
        (json!(["ada", "SECRETSECRET"]), body),
        (pair("", "SECRETSECRET"), name),
        (pair("SECRETSECRET:x", "x"), name),
        (pair("SECRETSECRET\n", "x"), name),
        (pair(&"SECRETSECRET".repeat(30), "x"), name),
        (pair("ada", ""), password),
        (pair("ada", "SECRETSECRET\u{7}"), password),
        (pair("ada", &"SECRETSECRET".repeat(400)), password),
    ] {
        let (s, b) = put_key(&app, "member-secret", sent).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
        assert!(b.to_string().contains(text), "{text}: {b}");
        assert!(!b.to_string().contains("SECRETSECRET"), "{b}");
    }
    let stored = state.store.connector_connection("ada", "notesdesk");
    assert!(stored.unwrap().is_none());
    // One byte is enough for a password, and a space or a colon is part of it.
    for password in ["x", PASSWORD, &"p".repeat(4096)] {
        let (s, b) = put_key(&app, "member-secret", pair("ada@example.com", password)).await;
        assert_eq!(s, StatusCode::OK, "{b}");
    }
}

/// KT-R404.
#[tokio::test]
async fn a_pair_follows_the_api_key_states() {
    let (app, state) = app_world_with_state();
    install(&state.store, basic(), with_address);
    let at = |place: &str| json!({ "enabled": true, "tenant": { "subdomain": place } });
    enable_notesdesk(&app, at("acme")).await;
    assert_eq!(member_entry(&app).await["state"], "connect");
    let pair = json!({ "username": "ada@example.com", "password": PASSWORD });
    let (s, b) = put_key(&app, "member-secret", pair.clone()).await;
    assert_eq!(s, StatusCode::OK, "{b}");

    // One row with the user name beside the password, for the websites with the address filled in.
    let row = "connector/notesdesk/password";
    let meta = state
        .store
        .get_host_secret_metadata(SecretScope::User, "ada", row)
        .unwrap();
    assert_eq!(meta.kind, SecretKind::Connection);
    assert_eq!(meta.allowed_destinations, ["acme.notesdesk.example"]);
    let username = "ada@example.com".to_string();
    assert_eq!(meta.auth, Some(SecretAuth::Basic { username }));
    assert!(key_meta(&state, "ada").is_err());
    // The person sees the user name, nobody sees the password, and an admin sees neither.
    let mine = member_entry(&app).await;
    assert_eq!(mine["state"], "connected", "{mine}");
    assert!(mine.to_string().contains("ada@example.com"), "{mine}");
    assert!(!mine.to_string().contains(PASSWORD));
    let (_, others) = call(&app, "GET", "/v1/connectors", "orgadmin-secret", None).await;
    assert!(!others.to_string().contains("ada@example.com"));
    assert!(!others.to_string().contains(PASSWORD));

    // Another company address asks for the pair again.
    enable_notesdesk(&app, at("other")).await;
    assert_eq!(member_entry(&app).await["state"], "needsReconnect");
    let (s, _) = put_key(&app, "member-secret", pair).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(member_entry(&app).await["state"], "connected");
    // Disconnecting removes the row.
    let uri = "/v1/connectors/notesdesk/connection";
    let (s, b) = call(&app, "DELETE", uri, "member-secret", None).await;
    assert!(s.is_success(), "{b}");
    assert_eq!(member_entry(&app).await["state"], "connect");
    let gone = state.vault.has_binding_at(SecretScope::User, "ada", row);
    assert!(!gone.unwrap());
}

/// KT-R410.
#[tokio::test]
async fn each_kind_takes_only_its_own_key() {
    let file = key_file(|_| {});
    let broken = key_file(|f| f["private_key"] = json!("SECRETSECRET"));
    let google_key = |file: &str| json!({ "enabled": true, "companyKey": { "keyFile": file } });
    let secret = "SECRETSECRET";
    for (provider, right, value, wrong) in [
        (
            client_credentials(),
            client("bank:prod", CLIENT_SECRET),
            CLIENT_SECRET,
            vec![
                (google_key(&file), "client"),
                (aws_key("AKIAIOSFODNN7EXAMPLE", secret), "client"),
                (client("", secret), "client.clientId"),
                (client("a\nb", secret), "client.clientId"),
                (client("bank", ""), "client.clientSecret"),
                (client("bank", "SECRETSECRET\n"), "client.clientSecret"),
            ],
        ),
        (
            google(),
            google_key(&file),
            file.as_str(),
            vec![
                (client("bank", secret), "keyFile"),
                (aws_key("AKIAIOSFODNN7EXAMPLE", secret), "keyFile"),
                (google_key("SECRETSECRET"), "companyKey.keyFile"),
                (google_key(&broken), "companyKey.keyFile"),
                (json!({ "enabled": true, "companyKey": {} }), "keyFile"),
            ],
        ),
        (
            aws(),
            aws_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET),
            AWS_SECRET,
            vec![
                (client("bank", secret), "accessKeyId"),
                (google_key(&file), "accessKeyId"),
                (
                    aws_key("SECRETSECRET SECRET", AWS_SECRET),
                    "companyKey.accessKeyId",
                ),
                (
                    aws_key("AKIAIOSFODNN7EXAMPLE", ""),
                    "companyKey.secretAccessKey",
                ),
            ],
        ),
    ] {
        let (app, state) = app_world_with_state();
        let kind = provider["kind"].to_string();
        install(&state.store, provider, |_| {});
        for (body, part) in wrong {
            let (s, b) = put_node(&app, body).await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{kind} {part}: {b}");
            let text = b.to_string();
            assert!(text.contains(part), "{kind} {part}: {b}");
            assert!(!text.contains(secret), "{kind} {part}: {b}");
            assert_eq!(company_value(&state), None);
            assert_eq!(member_entry(&app).await["state"], "askAdmin");
        }
        // A member can't.
        let uri = "/v1/connectors/notesdesk/node";
        let (s, b) = call(&app, "PUT", uri, "member-secret", Some(right.clone())).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{b}");

        let (s, b) = put_node(&app, right).await;
        assert_eq!(s, StatusCode::OK, "{kind}: {b}");
        assert_eq!(b["node"]["configured"], true, "{b}");
        assert_eq!(company_value(&state).as_deref(), Some(value), "{kind}");
        assert_eq!(company_meta(&state).allowed_destinations, [NOTES_API]);
        assert_eq!(company_meta(&state).kind, SecretKind::Connection);
        // The table of the sign-in clients stays empty.
        assert!(state.store.node_client("notesdesk").unwrap().is_none());
        assert_eq!(rows_of(&state, "connector/notesdesk").len(), 1, "{kind}");
    }
    // A connector that isn't the company's takes no such key.
    let (app, state) = app_world_with_state();
    install_notesdesk(&state.store);
    let (s, b) = put_node(&app, google_key(&file)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.to_string().contains("takes no `companyKey`"), "{b}");
}

/// KT-R412.
#[tokio::test]
async fn when_a_company_key_is_asked_for_again() {
    let (app, state) = app_world_with_state();
    install(&state.store, client_credentials(), |file| {
        with_address(file);
        file["provider"]["tokenUrl"] = json!("https://{subdomain}.notesdesk.example/oauth/token");
    });
    let save = |on: bool, address: &str, client: Option<Value>| {
        let mut body = json!({ "enabled": on, "tenant": { "subdomain": address } });
        if let Some(client) = client {
            body["client"] = client;
        }
        body
    };
    let key = |id: &str| json!({ "clientId": id, "clientSecret": CLIENT_SECRET });
    let id_only = |id: &str| json!({ "clientId": id });

    let refused = |(s, b): (StatusCode, Value), wanted: StatusCode, text: &str| {
        assert_eq!(s, wanted, "{b}");
        assert!(b.to_string().contains(text), "{text}: {b}");
    };
    // Nothing stored: enabling names what is missing.
    let answer = put_node(&app, save(true, "acme", None)).await;
    refused(answer, StatusCode::CONFLICT, "client id and secret");
    let answer = put_node(&app, save(true, "acme", Some(id_only("one")))).await;
    refused(answer, StatusCode::BAD_REQUEST, "client.clientSecret");
    let (s, b) = put_node(&app, save(true, "acme", Some(key("one")))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let hosts = company_meta(&state).allowed_destinations;
    assert_eq!(hosts, ["acme.notesdesk.example"]);

    // Off and on again keeps it, also with the client id repeated.
    for (on, client) in [(false, None), (true, None), (true, Some(id_only("one")))] {
        let (s, b) = put_node(&app, save(on, "acme", client)).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        assert_eq!(b["node"]["configured"], true, "{b}");
        assert_eq!(company_value(&state).as_deref(), Some(CLIENT_SECRET));
    }
    // Another client id needs its secret, and another address needs all of it.
    let answer = put_node(&app, save(true, "acme", Some(id_only("two")))).await;
    refused(answer, StatusCode::BAD_REQUEST, "client.clientSecret");
    for client in [None, Some(id_only("one"))] {
        for on in [true, false] {
            let answer = put_node(&app, save(on, "other", client.clone())).await;
            refused(answer, StatusCode::CONFLICT, "previous company address");
        }
    }
    let hosts = company_meta(&state).allowed_destinations;
    assert_eq!(hosts, ["acme.notesdesk.example"]);
    let (s, b) = put_node(&app, save(true, "other", Some(key("one")))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let hosts = company_meta(&state).allowed_destinations;
    assert_eq!(hosts, ["other.notesdesk.example"]);

    // `null` deletes it, only with the switch off.
    let answer = put_node(&app, save(true, "other", Some(Value::Null))).await;
    refused(answer, StatusCode::BAD_REQUEST, "only when disabling");
    assert!(company_value(&state).is_some());
    let (s, b) = put_node(&app, save(false, "other", Some(Value::Null))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["node"]["configured"], false, "{b}");
    assert_eq!(company_value(&state), None);
}

/// KT-R411.
#[tokio::test]
async fn two_admins_saving_at_once_store_one_whole_state() {
    use crate::company_key::{plan, Basis, CHANGED_WHILE_SAVING};
    let (app, state) = app_world_with_state();
    install(&state.store, client_credentials(), |_| {});
    let (s, b) = put_node(&app, client("first", "first-secret-0000")).await;
    assert_eq!(s, StatusCode::OK, "{b}");

    // Both read the same state. The second one's save comes in between, and it may even be the
    // same key again.
    let store = &state.store;
    let entry = store.connector_entry("notesdesk").unwrap().unwrap();
    let (node, save) = store.node_connector_and_key("notesdesk").unwrap();
    let mine: crate::connectors::PutNodeRequest =
        serde_json::from_value(client("mine", "mine-secret-0000")).unwrap();
    let usable = store.company_key(&entry.def).unwrap();
    let write = plan(&entry.def, true, usable.as_ref(), false, &mine).unwrap();
    let basis = Basis {
        template: &entry.template,
        address: None,
        save,
    };
    let node = node.unwrap();
    let commit =
        || store.put_node_with_company_key(&state.vault, &node, &entry.def, &write, &basis);
    for theirs in [
        client("theirs", "their-secret-0000"),
        client("first", "first-secret-0000"),
    ] {
        let (s, b) = put_node(&app, theirs.clone()).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let refused = commit().unwrap_err();
        assert!(refused.to_string().contains(CHANGED_WHILE_SAVING));
        let secret = theirs["client"]["clientSecret"].as_str();
        assert_eq!(company_value(&state).as_deref(), secret);
        let Some(SecretAuth::ClientCredentials { client_id, .. }) = company_meta(&state).auth
        else {
            panic!("the type of the row");
        };
        assert_eq!(theirs["client"]["clientId"], client_id);
    }
    // The connector file changed: the same.
    let (_, save) = store.node_connector_and_key("notesdesk").unwrap();
    let other = Basis {
        template: &crate::connectors::resolve(&entry.template, None),
        address: Some("acme"),
        save,
    };
    let refused = store.put_node_with_company_key(&state.vault, &node, &entry.def, &write, &other);
    assert!(refused.is_err());
}

/// KT-R414.
#[tokio::test]
async fn no_secrets_route_touches_a_company_key() {
    let (app, state) = app_world_with_state();
    install(&state.store, client_credentials(), |_| {});
    let (s, b) = put_node(&app, client("bank", CLIENT_SECRET)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert!(!b.to_string().contains(CLIENT_SECRET));
    let row = company_key_binding_id("notesdesk");
    let encoded = row.replace('/', "%2F");
    for secret in ["member-secret", "orgadmin-secret", "operator-secret"] {
        for uri in [
            "/v1/secrets",
            "/v1/secrets?scope=org",
            "/v1/org/secrets",
            "/v1/connectors",
        ] {
            let (_, b) = call(&app, "GET", uri, secret, None).await;
            let text = b.to_string();
            assert!(!text.contains("company-key"), "{secret} {uri}: {b}");
            assert!(!text.contains(CLIENT_SECRET), "{secret} {uri}: {b}");
        }
        for name in [&row, &encoded] {
            let new = json!({ "bindingId": row, "value": "another-value", "kind": 2, "scope": 1,
                              "allowedDestinations": [NOTES_API] });
            for (method, uri, body) in [
                ("GET", format!("/v1/secrets/{name}?scope=org"), None),
                ("DELETE", format!("/v1/secrets/{name}?scope=org"), None),
                ("DELETE", format!("/v1/org/secrets/{name}"), None),
                ("PUT", "/v1/secrets".to_string(), Some(new.clone())),
                ("PUT", "/v1/org/secrets".to_string(), Some(new)),
            ] {
                let (s, b) = call(&app, method, &uri, secret, body).await;
                assert!(s.is_client_error(), "{secret} {method} {uri}: {s} {b}");
                assert!(!b.to_string().contains(CLIENT_SECRET));
            }
        }
        assert_eq!(company_value(&state).as_deref(), Some(CLIENT_SECRET));
    }
    // A session or a broker that asks the vault by name gets nothing.
    assert!(crate::connector_client::is_connector_org_row(
        SecretScope::Org,
        &row
    ));
    let ask = json!({ "requirements": [{ "name": row, "required": true }] });
    let (_, b) = call(
        &app,
        "POST",
        "/v1/secrets/resolve",
        "orgadmin-secret",
        Some(ask),
    )
    .await;
    assert_ne!(b["statuses"][0]["configured"], true, "{b}");
}

/// KT-R415.
#[tokio::test]
async fn a_company_connector_has_two_states() {
    let (app, state) = app_world_with_state();
    // Ada connected with their own key, and then an update gave the connection to the company.
    install_notesdesk(&state.store);
    enable_notesdesk(&app, json!({ "enabled": true })).await;
    let (s, _) = put_key(&app, "member-secret", json!({ "apiKey": KEY })).await;
    assert_eq!(s, StatusCode::OK);
    {
        let c = state.store.connection.lock().unwrap();
        c.execute("DELETE FROM connector_releases", []).unwrap();
        c.execute("DELETE FROM catalog_origins", []).unwrap();
    }
    install(&state.store, aws(), |_| {});
    assert_eq!(member_entry(&app).await["state"], "askAdmin");
    let (s, b) = put_node(&app, aws_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    for secret in ["member-secret", "orgadmin-secret"] {
        let (_, list) = call(&app, "GET", "/v1/connectors", secret, None).await;
        assert_eq!(state_of(&list, "notesdesk"), "connected", "{secret}");
    }

    // Nothing to connect, whatever is sent.
    let base = "/v1/connectors/notesdesk/connection";
    let code = json!({ "code": "c", "codeVerifier": "v".repeat(43),
                       "redirectUri": "http://127.0.0.1:1/callback" });
    for (method, uri, body) in [
        ("PUT", base.to_string(), Some(json!({ "apiKey": KEY }))),
        ("PUT", base.to_string(), Some(json!("nonsense"))),
        ("POST", format!("{base}/check"), None),
        ("POST", format!("{base}/oauth/code"), Some(code)),
    ] {
        let (s, b) = call(&app, method, &uri, "member-secret", body).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{method} {uri}: {b}");
        assert!(b.to_string().contains(NOTHING_TO_CONNECT), "{uri}: {b}");
    }
    // The key that is left from before can still be removed.
    assert!(key_meta(&state, "ada").is_ok());
    let (s, b) = call(&app, "DELETE", base, "member-secret", None).await;
    assert!(s.is_success(), "{b}");
    assert!(key_meta(&state, "ada").is_err());
    assert_eq!(member_entry(&app).await["state"], "connected");

    let (s, b) = put_node(&app, json!({ "enabled": false })).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["node"]["configured"], true, "{b}");
    assert_eq!(member_entry(&app).await["state"], "askAdmin");
}

/// A connector `<id>` whose key goes to the MCP server at `host`, switched on. Returns what the
/// server saw.
async fn mcp_connector(
    app: &axum::Router,
    state: &AppState,
    id: &str,
    host: &str,
    provider: Value,
    auth: Option<Value>,
) -> Arc<std::sync::Mutex<crate::mcp_client::mock::Seen>> {
    let seen = static_mcp_server(host, Arc::new(AtomicBool::new(true)));
    install(&state.store, provider, |file| {
        mcp_file(file, id, host, auth);
    });
    let uri = format!("/v1/connectors/{id}/node");
    let on = Some(json!({ "enabled": true }));
    let (s, b) = call(app, "PUT", &uri, "orgadmin-secret", on).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    seen
}

fn mcp_file(file: &mut Value, id: &str, host: &str, auth: Option<Value>) {
    file["urn"] = json!(format!(
        "urn:vam:connector:connectors.community.example/community/{id}"
    ));
    file.as_object_mut().unwrap().remove("bindings");
    file["mcp"] = json!({ "url": format!("https://{host}/mcp"),
                          "tools": [{ "remote": "list_issues", "sideEffect": "READ_ONLY" }] });
    if let Some(auth) = auth {
        file["mcp"]["auth"] = auth;
    }
}

fn api_key() -> Value {
    json!({ "kind": "api_key", "fields": [{ "name": "key", "label": "Key" }] })
}

async fn state_for(app: &axum::Router, id: &str) -> String {
    let (_, list) = call(app, "GET", "/v1/connectors", "member-secret", None).await;
    state_of(&list, id)
}

async fn connect(app: &axum::Router, id: &str, body: Value, once: &str) -> (StatusCode, Value) {
    let uri = format!("/v1/connectors/{id}/connection");
    call_with_key(app, "PUT", &uri, "member-secret", Some(body), once).await
}

/// KT-R406.
#[tokio::test]
async fn an_mcp_server_gets_a_user_name_and_password() {
    use base64::Engine as _;
    let (app, state) = app_world_with_state();
    let (id, host) = ("pair-desk", "mcp.pair-desk.example");
    let seen = mcp_connector(&app, &state, id, host, basic(), None).await;
    let (s, b) = connect(&app, id, json!({ "apiKey": MCP_KEY }), "p-0").await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    let pair = json!({ "username": "ada@example.com", "password": PASSWORD });
    let (s, b) = connect(&app, id, pair, "p-1").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(state_for(&app, id).await, "connected");
    let both = format!("ada@example.com:{PASSWORD}");
    let sent = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(both)
    );
    {
        let seen = seen.lock().unwrap();
        assert!(!seen.auth.is_empty());
        assert!(seen.auth.iter().all(|a| a.as_deref() == Some(&sent)));
    }
    // For that server only, and neither form is shown.
    let row = format!("{id}/auth-header");
    let meta = state
        .store
        .get_host_secret_metadata(SecretScope::User, "ada", &row)
        .unwrap();
    assert_eq!(meta.allowed_destinations, [host]);
    for uri in ["/v1/connectors", "/v1/mcp/connections"] {
        let (_, b) = call(&app, "GET", uri, "member-secret", None).await;
        assert!(!b.to_string().contains(PASSWORD), "{uri}");
        assert!(!b.to_string().contains(&sent[6..]), "{uri}");
    }
}

/// KT-R407: the header, its prefix, and what an update that moves it does.
#[tokio::test]
async fn a_moved_mcp_header_needs_the_key_again() {
    let (app, state) = app_world_with_state();
    let (id, host) = ("header-desk", "mcp.header-desk.example");
    let named = json!({ "headerName": "X-Api-Key", "prefix": "Token " });
    let seen = mcp_connector(&app, &state, id, host, api_key(), Some(named.clone())).await;
    let (s, b) = connect(&app, id, json!({ "apiKey": MCP_KEY }), "h-1").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(state_for(&app, id).await, "connected");
    {
        let mut seen = seen.lock().unwrap();
        assert!(seen.auth.iter().all(Option::is_none));
        let value = format!("Token {MCP_KEY}");
        assert!(!seen.headers.is_empty());
        for headers in seen.headers.drain(..) {
            assert_eq!(headers.get("x-api-key"), Some(&value));
            let with_key = headers.values().filter(|v| v.contains(MCP_KEY));
            assert_eq!(with_key.count(), 1);
        }
    }
    let sends = |state: &AppState| {
        let conn = state
            .store
            .get_mcp_connection(SecretScope::User, "ada", id)
            .unwrap();
        crate::mcp_registry::resolve_mcp_connection_headers(&state.vault, "ada", &conn)
    };
    assert!(sends(&state).is_ok());

    // Another header, another prefix, or none at all: the stored key is not sent.
    let update = |auth: Option<Value>| {
        let c = state.store.connection.lock().unwrap();
        let old: Vec<u8> = c
            .query_row("SELECT spec_bytes FROM connector_releases", [], |r| {
                r.get(0)
            })
            .unwrap();
        let mut file: Value = serde_json::from_slice(&old).unwrap();
        mcp_file(&mut file, id, host, auth);
        c.execute(
            "UPDATE connector_releases SET spec_bytes = ?1",
            [file.to_string().as_bytes()],
        )
        .unwrap();
    };
    for auth in [
        Some(json!({ "headerName": "X-Other-Key", "prefix": "Token " })),
        Some(json!({ "headerName": "X-Api-Key", "prefix": "Key " })),
        Some(json!({ "headerName": "X-Api-Key" })),
        None,
    ] {
        update(auth.clone());
        assert_eq!(state_for(&app, id).await, "needsReconnect", "{auth:?}");
        assert!(sends(&state).is_err(), "{auth:?}");
        update(Some(named.clone()));
        assert_eq!(state_for(&app, id).await, "connected");
    }
    // Entered again, it goes in the new header, and the old row is gone.
    update(None);
    let (s, b) = connect(&app, id, json!({ "apiKey": MCP_KEY }), "h-2").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(state_for(&app, id).await, "connected");
    let bearer = format!("Bearer {MCP_KEY}");
    let seen = seen.lock().unwrap();
    assert!(seen.auth.iter().flatten().all(|a| *a == bearer));
    assert!(seen.headers.iter().all(|h| !h.contains_key("x-api-key")));
    assert_eq!(rows_of(&state, id), [format!("{id}/auth-header")]);
}

/// The vault rows below the name `id`.
fn rows_of(state: &AppState, id: &str) -> Vec<String> {
    let c = state.store.connection.lock().unwrap();
    let mut found = c
        .prepare("SELECT binding_id FROM host_secrets WHERE binding_id LIKE ?1 || '/%'")
        .unwrap();
    let rows = found.query_map([id], |r| r.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// KT-R407.
#[tokio::test]
async fn disconnecting_removes_the_named_header() {
    let (app, state) = app_world_with_state();
    let (id, host) = ("leave-desk", "mcp.leave-desk.example");
    let named = json!({ "headerName": "X-Api-Key" });
    mcp_connector(&app, &state, id, host, api_key(), Some(named)).await;
    let (s, b) = connect(&app, id, json!({ "apiKey": MCP_KEY }), "d-1").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(rows_of(&state, id).len(), 1);
    let uri = format!("/v1/connectors/{id}/connection");
    let (s, b) = call(&app, "DELETE", &uri, "member-secret", None).await;
    assert!(s.is_success(), "{b}");
    assert!(rows_of(&state, id).is_empty());
    assert_eq!(state_for(&app, id).await, "connect");
}
