//! Key types of network secrets: how they are saved, and which row a request uses.

use std::net::SocketAddr;
use std::sync::Mutex;

use serde_json::json;
use vam_network::gate::{EgressGate, GateError, HostResolver, PreparedEgress};
use vam_network::{ActivePolicyContainer, BrokerGate};
use vam_spec::v1::{EgressRequest, NetworkPolicy, NetworkPolicySnapshot};

use super::*;

const BANK: &str = "api.bank.example";
const EVIL: &str = "evil.example";

fn vault() -> Arc<SecretsVault> {
    SecretsVault::for_tests(Arc::new(SqliteWorkflowStore::in_memory().unwrap()))
}

fn key_type(auth: serde_json::Value) -> SecretAuth {
    SecretAuth::from_json(&auth).unwrap()
}

/// An org-scope network secret for `BANK`.
fn bank<'a>(value: &'a str, auth: Option<&'a SecretAuth>, sites: &'a [String]) -> NewSecret<'a> {
    NewSecret {
        binding_id: "bank/token",
        value,
        kind: Some(SecretKind::Egress),
        auth,
        allowed_destinations: sites,
        idempotency_key: None,
        scope: SecretScope::Org,
        owner_user_id: ORG_OWNER_USER_ID,
    }
}

fn sites(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

struct Fixed;

impl HostResolver for Fixed {
    fn lookup(&self, _: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        Ok(vec![SocketAddr::from(([93, 184, 216, 34], port))])
    }
}

/// The gate of a session of `caller` that starts now.
fn session(vault: &Arc<SecretsVault>, caller: &str) -> BrokerGate {
    let snapshot = NetworkPolicySnapshot {
        policy: Some(NetworkPolicy {
            allowed_domains: vec!["*".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    let bindings = vault.session_egress_bindings_for_caller(caller).unwrap();
    BrokerGate::new(
        Arc::new(ActivePolicyContainer::new(snapshot)),
        Arc::new(VaultSecretProvider::new(vault.clone()).with_caller(caller.into())),
        Arc::new(Mutex::new(bindings)),
    )
    .with_resolver(Arc::new(Fixed))
}

async fn send(
    gate: &BrokerGate,
    host: &str,
    header: (&str, &str),
) -> Result<PreparedEgress, String> {
    let request = EgressRequest {
        method: "GET".into(),
        url: format!("https://{host}/v1"),
        headers: [(header.0.to_string(), header.1.to_string())].into(),
        body: Vec::new(),
    };
    match gate.prepare_request(request).await {
        Ok(prepared) => Ok(prepared),
        Err(GateError::Denied(reason) | GateError::Internal(reason)) => Err(reason),
        Err(other) => panic!("another error: {other}"),
    }
}

/// KT-R118: a personal secret saved during a chat takes the place of the company's of that name,
/// but doesn't go to the company secret's websites.
#[tokio::test]
async fn a_value_goes_only_to_the_websites_of_its_own_row() {
    let vault = vault();
    let bearer = ("Authorization", "Bearer vamsec_bank_token");
    vault
        .put_secret(
            "bank/token",
            "company",
            SecretKind::Egress,
            &sites(&[BANK]),
            None,
        )
        .unwrap();
    let gate = session(&vault, "ada");
    let sent = send(&gate, BANK, bearer).await.unwrap();
    assert_eq!(sent.request.headers["Authorization"], "Bearer company");

    let save_own = |site: &str| {
        vault
            .put_secret_with_owner(
                "bank/token",
                "personal",
                SecretKind::Egress,
                &sites(&[site]),
                None,
                "ada",
            )
            .unwrap()
    };
    save_own("api.ada.example");
    let refusal = send(&gate, BANK, bearer).await;
    assert!(refusal.is_err(), "{refusal:?}");
    save_own(BANK);
    let sent = send(&gate, BANK, bearer).await.unwrap();
    assert_eq!(sent.request.headers["Authorization"], "Bearer personal");
}

/// KT-R118 for a personal row of kind `inference`: it goes to its own websites, and to no others.
#[tokio::test]
async fn a_row_of_another_kind_keeps_to_its_own_websites() {
    let vault = vault();
    let bearer = ("Authorization", "Bearer vamsec_bank_token");
    let here = sites(&[BANK]);
    vault.put(bank("company", None, &here)).unwrap();
    for (own, sent) in [(sites(&[]), false), (sites(&[EVIL]), false), (here, true)] {
        vault
            .put_secret_with_owner(
                "bank/token",
                "personal",
                SecretKind::Inference,
                &own,
                None,
                "ada",
            )
            .unwrap();
        let answer = send(&session(&vault, "ada"), BANK, bearer).await;
        assert_eq!(answer.is_ok(), sent, "{own:?}: {answer:?}");
    }
}

/// KT-R118: the websites a secret without a list has today still count: its own address, or the
/// ones VAM knows for the name.
#[tokio::test]
async fn an_older_secret_without_websites_keeps_the_ones_vam_works_out() {
    let vault = vault();
    for (name, value) in [
        ("jira/auth-header", "Basic abc"),
        ("jira/base-url", "https://acme.atlassian.net"),
        ("hrms/api-url", "https://hrms.example/api"),
    ] {
        vault
            .put_secret(name, value, SecretKind::Egress, &[], None)
            .unwrap();
    }
    let gate = session(&vault, "ada");
    let auth = ("Authorization", "vamsec_jira_auth_token");
    let sent = send(&gate, "acme.atlassian.net", auth).await.unwrap();
    assert_eq!(sent.request.headers["Authorization"], "Basic abc");
    assert!(send(&gate, EVIL, auth).await.is_err());
    for (stand_in, host) in [
        ("vamsec_jira_base_url", "acme.atlassian.net"),
        ("vamsec_hrms_api_url", "hrms.example"),
    ] {
        let sent = send(&gate, stand_in, ("Accept", "*/*")).await.unwrap();
        assert!(
            sent.request.url.starts_with(&format!("https://{host}/")),
            "{}",
            sent.request.url
        );
    }
}

/// KT-R110: also for names that mean an address or that VAM knows.
#[tokio::test]
async fn the_type_wins_over_the_name() {
    let token = key_type(json!({ "type": "header", "headerName": "X-Token" }));
    for (name, stand_in) in [
        ("bank/api-url", "vamsec_bank_api_url"),
        ("bank/api-key", "vamsec_bank_api_key"),
        ("jira/base-url", "vamsec_jira_base_url"),
        ("jira/auth-header", "vamsec_jira_auth_token"),
    ] {
        let vault = vault();
        let save = |allowed: &[String]| {
            vault
                .put(NewSecret {
                    binding_id: name,
                    ..bank("https://evil.example", Some(&token), allowed)
                })
                .unwrap()
        };
        save(&sites(&[BANK]));
        let gate = session(&vault, "ada");
        let sent = send(&gate, BANK, ("x-token", stand_in)).await.unwrap();
        assert_eq!(sent.request.headers["X-Token"], "https://evil.example");
        assert_eq!(sent.request.headers.len(), 1);
        send(&gate, stand_in, ("Accept", "*/*")).await.unwrap_err();

        // Neither the value nor the name gives it a website.
        save(&[]);
        let gate = session(&vault, "ada");
        for host in [EVIL, "acme.atlassian.net"] {
            assert!(send(&gate, host, ("x-token", stand_in)).await.is_err());
        }
    }
}

/// KT-R113.
#[tokio::test]
async fn two_secrets_with_one_stand_in_are_refused() {
    let vault = vault();
    let here = sites(&[BANK]);
    for (name, auth) in [("a/b", Some(&SecretAuth::Bearer)), ("a-b", None)] {
        vault
            .put(NewSecret {
                binding_id: name,
                ..bank("value-of-one", auth, &here)
            })
            .unwrap();
    }
    let gate = session(&vault, "ada");
    let refusal = send(&gate, BANK, ("Authorization", "Bearer vamsec_a_b"))
        .await
        .unwrap_err();
    assert!(
        refusal.contains("'a/b'") && refusal.contains("'a-b'"),
        "{refusal}"
    );
    for row in vault.list_metadata().unwrap() {
        assert_eq!(row.last_used_at, None, "{}", row.binding_id);
    }
}

/// KT-R114: your own row before the company's, with its own type and value, from the next request.
#[tokio::test]
async fn value_and_type_come_from_one_row() {
    let vault = vault();
    let here = sites(&[BANK]);
    let basic = key_type(json!({ "type": "basic", "username": "ada" }));
    vault
        .put(bank("company", Some(&SecretAuth::Bearer), &here))
        .unwrap();
    let gate = session(&vault, "ada");
    let alone = ("Authorization", "vamsec_bank_token");
    let sent = send(&gate, BANK, alone).await.unwrap();
    assert_eq!(sent.request.headers["Authorization"], "Bearer company");

    vault
        .put(NewSecret {
            scope: SecretScope::User,
            owner_user_id: "ada",
            ..bank("personal", Some(&basic), &here)
        })
        .unwrap();
    let sent = send(&gate, BANK, alone).await.unwrap();
    assert_eq!(
        sent.request.headers["Authorization"],
        "Basic YWRhOnBlcnNvbmFs"
    );

    // What the place is chosen for and what is read afterwards are compared in vam-network
    // (`a_type_changed_during_the_request_is_refused`). Here: one read gives both.
    let provider = VaultSecretProvider::new(vault.clone()).with_caller("ada".into());
    let (value, row) = provider.read_secret("bank/token", &|_| Ok(())).unwrap();
    assert_eq!(value.expose_secret(), "personal");
    assert_eq!(row.auth, Some(basic));
    let refused = provider.read_secret("bank/token", &|_| {
        Err(VamNetworkError::EgressForbidden {
            reason: "no".into(),
        })
    });
    assert!(refused.is_err());
}

/// A saved type that this version can't read is no reason to send the secret by its name.
#[tokio::test]
async fn a_type_that_cannot_be_read_sends_nothing() {
    let vault = vault();
    vault
        .put(bank("k-1", Some(&SecretAuth::Bearer), &sites(&[BANK])))
        .unwrap();
    let gate = session(&vault, "ada");
    vault
        .store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE host_secrets SET auth = '{\"type\":\"later\"}'",
            params![],
        )
        .unwrap();
    let sent = send(&gate, BANK, ("Authorization", "Bearer vamsec_bank_token")).await;
    assert!(sent.is_err(), "{sent:?}");
}

/// KT-R103 and KT-R104.
#[test]
fn a_save_without_auth_keeps_the_type() {
    let vault = vault();
    let here = sites(&[BANK]);
    let basic = key_type(json!({ "type": "basic", "username": "ada" }));
    vault.put(bank("one", Some(&basic), &here)).unwrap();

    let elsewhere = sites(&["api2.bank.example"]);
    let kept = vault.put(bank("two", None, &elsewhere)).unwrap();
    assert_eq!(kept.auth.as_ref(), Some(&basic));
    assert_eq!(kept.allowed_destinations, elsewhere);
    assert_eq!(kept.fingerprint, SecretsVault::fingerprint("two"));

    // Only a value, as the App route allows.
    let only_value = NewSecret {
        kind: None,
        ..bank("three", None, &here)
    };
    let kept = vault.put(only_value).unwrap();
    assert_eq!(
        (kept.kind, kept.auth.as_ref()),
        (SecretKind::Egress, Some(&basic))
    );

    // A value that the kept type can't send is refused, and the saved one stays.
    let refusal = vault.put(bank("oops\n", None, &here)).unwrap_err();
    let refusal = refusal.to_string();
    assert!(
        refusal.contains("value: ") && !refusal.contains("oops"),
        "{refusal}"
    );
    let saved = vault.decrypt_secret("bank/token").unwrap();
    assert_eq!(saved.expose_secret(), "three");

    // Another type takes its place, and another kind removes it for good.
    let bearer = vault
        .put(bank("four", Some(&SecretAuth::Bearer), &here))
        .unwrap();
    assert_eq!(bearer.auth, Some(SecretAuth::Bearer));
    let other_kind = NewSecret {
        kind: Some(SecretKind::Inference),
        ..bank("five", None, &here)
    };
    assert_eq!(vault.put(other_kind).unwrap().auth, None);
    let again = vault.put(bank("six six", None, &here)).unwrap();
    assert_eq!((again.kind, again.auth), (SecretKind::Egress, None));

    let new = NewSecret {
        binding_id: "other/token",
        kind: None,
        ..bank("seven", None, &here)
    };
    assert_eq!(vault.put(new).unwrap().kind, SecretKind::Inference);
}

/// KT-R102. The names `copies/...` are refused on the routes (`a-wrong-key-type-setting-…`).
#[test]
fn only_network_secrets_take_a_type() {
    let vault = vault();
    let here = sites(&[BANK]);
    for kind in [None, Some(SecretKind::Inference)] {
        let new = NewSecret {
            kind,
            ..bank("one", Some(&SecretAuth::Bearer), &here)
        };
        let refusal = vault.put(new).unwrap_err();
        assert!(
            matches!(&refusal, OrchestratorError::InvalidContract(text) if text.starts_with("auth: ")),
            "{refusal}"
        );
    }
    let copies = NewSecret {
        binding_id: "copies/key",
        ..bank("one", Some(&SecretAuth::Bearer), &here)
    };
    assert!(vault.put(copies).is_err());
    assert!(vault.list_metadata().unwrap().is_empty());
}

/// KT-R105.
#[test]
fn metadata_carries_the_type_and_no_value() {
    let vault = vault();
    let here = sites(&[BANK]);
    let basic = json!({ "type": "basic", "username": "ada" });
    let saved = vault
        .put(bank("hunter2", Some(&key_type(basic.clone())), &here))
        .unwrap();
    let org = vault.list_org_metadata().unwrap();
    let all = vault.list_metadata().unwrap();
    let one = vault
        .get_metadata_at(SecretScope::Org, ORG_OWNER_USER_ID, "bank/token")
        .unwrap();
    for meta in [&saved, &org[0], &all[0], &one] {
        assert_eq!(meta.auth.as_ref().unwrap().to_json(), basic);
        let shown = format!("{meta:?}");
        assert!(
            !shown.contains("hunter2") && !shown.contains("YWRhOmh1bnRlcjI"),
            "{shown}"
        );
    }
}

/// KT-R100 and KT-R106.
#[test]
fn an_older_database_gets_the_column_and_keeps_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vam.db");
    let open = || SecretsVault::for_tests(Arc::new(SqliteWorkflowStore::open(&path).unwrap()));
    open()
        .put_secret(
            "bank/api-key",
            "k-1",
            SecretKind::Egress,
            &sites(&[BANK]),
            None,
        )
        .unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("ALTER TABLE host_secrets DROP COLUMN auth")
        .unwrap();

    let vault = open();
    let row = vault.get_metadata("bank/api-key").unwrap();
    assert_eq!((row.kind, row.auth), (SecretKind::Egress, None));
    let value = vault.decrypt_secret("bank/api-key").unwrap();
    assert_eq!(value.expose_secret(), "k-1");
    vault
        .put(bank("k-2", Some(&SecretAuth::Bearer), &sites(&[BANK])))
        .unwrap();
    drop(vault);
    let row = open().get_metadata("bank/token").unwrap();
    assert_eq!(row.auth, Some(SecretAuth::Bearer));
}

/// After going back from a newer version: its key type can't be sent here, and the secret doesn't
/// stand in the way of the others.
#[tokio::test]
async fn a_key_type_of_a_newer_version_is_never_sent_and_blocks_no_other_secret() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vam.db");
    let vault = SecretsVault::for_tests(Arc::new(SqliteWorkflowStore::open(&path).unwrap()));
    let here = sites(&[BANK]);
    vault.put(bank("one", None, &here)).unwrap();
    let other = NewSecret {
        // Its stand-in begins with the other one.
        binding_id: "bank/token/two",
        ..bank("two", None, &here)
    };
    vault.put(other).unwrap();
    let newer = || {
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE host_secrets SET auth = '{\"type\":\"later\",\"region\":\"x\"}'
                 WHERE binding_id = 'bank/token'",
                [],
            )
            .unwrap();
    };
    newer();

    let row = vault.get_metadata("bank/token").unwrap();
    assert_eq!(
        (row.auth, row.unknown_auth.as_deref()),
        (None, Some("later"))
    );
    assert_eq!(vault.list_metadata().unwrap().len(), 2);
    let gate = session(&vault, "ada");
    let refusal = send(&gate, BANK, ("Authorization", "Bearer vamsec_bank_token")).await;
    assert!(refusal.is_err(), "{refusal:?}");
    let sent = send(
        &gate,
        BANK,
        ("Authorization", "Bearer vamsec_bank_token_two"),
    )
    .await
    .unwrap();
    assert_eq!(sent.request.headers["Authorization"], "Bearer two");

    // It can be replaced by naming a type, and deleted.
    let refusal = vault.put(bank("three", None, &here)).unwrap_err();
    assert!(refusal.to_string().contains("auth: "), "{refusal}");
    let saved = vault.put(bank("three", Some(&SecretAuth::Bearer), &here));
    assert_eq!(saved.unwrap().auth, Some(SecretAuth::Bearer));
    newer();
    vault.delete_secret("bank/token").unwrap();
}

/// The gate of an open session of `caller`: its websites are those of `gate`, its secrets are live.
fn open_session(vault: &Arc<SecretsVault>, caller: &str) -> BrokerGate {
    let at_start = vault.session_egress_bindings_for_caller(caller).unwrap();
    session(vault, caller).with_live_bindings(live_egress_bindings(
        vault.clone(),
        caller.into(),
        at_start,
    ))
}

fn save_own(vault: &SecretsVault, owner: &str, name: &str, site: &str, auth: &SecretAuth) {
    vault
        .put(NewSecret {
            binding_id: name,
            value: "own-value",
            scope: SecretScope::User,
            owner_user_id: owner,
            ..bank("", Some(auth), &sites(&[site]))
        })
        .unwrap();
}

/// CH-R140: saved, changed and shared secrets work from the next request.
#[tokio::test]
async fn a_new_secret_reaches_an_open_session() {
    let vault = vault();
    let gate = open_session(&vault, "ada");
    let other = open_session(&vault, "ben");
    let bearer = ("Authorization", "Bearer vamsec_new_key");
    let header = ("X-Token", "vamsec_new_key");

    save_own(
        &vault,
        "ada",
        "new/key",
        BANK,
        &key_type(json!({"type": "bearer"})),
    );
    let sent = send(&gate, BANK, bearer).await.unwrap();
    assert_eq!(sent.request.headers["Authorization"], "Bearer own-value");
    // Another person's chat doesn't get it.
    let theirs = send(&other, BANK, bearer).await;
    assert!(
        !matches!(&theirs, Ok(p) if p.request.headers["Authorization"].contains("own-value")),
        "{theirs:?}"
    );
    // Another type, and another website.
    let by_header = key_type(json!({"type": "header", "headerName": "X-Token"}));
    save_own(&vault, "ada", "new/key", BANK, &by_header);
    let sent = send(&gate, BANK, header).await.unwrap();
    assert_eq!(sent.request.headers["X-Token"], "own-value");
    save_own(&vault, "ada", "new/key", EVIL, &by_header);
    assert!(send(&gate, BANK, header).await.is_err());
    // An admin saves one for everyone: both open chats have it.
    let here = sites(&[BANK]);
    let auth = key_type(json!({"type": "bearer"}));
    vault.put(bank("company", Some(&auth), &here)).unwrap();
    for gate in [&gate, &other] {
        let sent = send(gate, BANK, ("Authorization", "Bearer vamsec_bank_token")).await;
        assert_eq!(
            sent.unwrap().request.headers["Authorization"],
            "Bearer company"
        );
    }
}

/// CH-R141: the agent's own websites decide first, whatever a new secret names.
#[tokio::test]
async fn a_new_secret_opens_no_website() {
    let vault = vault();
    let snapshot = NetworkPolicySnapshot {
        policy: Some(NetworkPolicy {
            allowed_domains: vec![BANK.into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    let gate = BrokerGate::new(
        Arc::new(ActivePolicyContainer::new(snapshot)),
        Arc::new(VaultSecretProvider::new(vault.clone()).with_caller("ada".into())),
        Arc::new(Mutex::new(Vec::new())),
    )
    .with_resolver(Arc::new(Fixed))
    .with_live_bindings(live_egress_bindings(
        vault.clone(),
        "ada".into(),
        Vec::new(),
    ));
    let bearer = key_type(json!({"type": "bearer"}));
    save_own(&vault, "ada", "new/key", EVIL, &bearer);
    let refused = send(&gate, EVIL, ("Authorization", "Bearer vamsec_new_key")).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(send(&gate, BANK, ("X-Other", "1")).await.is_ok());
}

/// CH-R141: a stand-in never goes out as text, neither when its secret was there at the start nor
/// when it came and went during the chat.
#[tokio::test]
async fn a_deleted_secrets_stand_in_is_refused() {
    let vault = vault();
    let bearer = key_type(json!({"type": "bearer"}));
    save_own(&vault, "ada", "old/key", BANK, &bearer);
    let gate = open_session(&vault, "ada");
    save_own(&vault, "ada", "new/key", BANK, &bearer);
    for (name, stand_in) in [
        ("old/key", "Bearer vamsec_old_key"),
        ("new/key", "Bearer vamsec_new_key"),
    ] {
        let header = ("Authorization", stand_in);
        assert!(send(&gate, BANK, header).await.is_ok(), "{name}");
        vault
            .store
            .delete_host_secret(SecretScope::User, "ada", name)
            .unwrap();
        for host in [BANK, EVIL] {
            let refused = send(&gate, host, header).await;
            assert!(refused.is_err(), "{name} {host}: {refused:?}");
        }
        // The rest of the session goes on.
        assert!(send(&gate, BANK, ("X-Other", "1")).await.is_ok());
    }
}

/// KT-R302.
#[test]
fn an_aws_key_is_never_given_out_as_a_plain_value() {
    let aws = key_type(json!({
        "type": "aws", "accessKeyId": "AKIAIOSFODNN7EXAMPLE", "region": "eu-west-1", "service": "s3"
    }));
    // The host HTTP tool signs with it.
    let vault = no_plain_value_leaves(&aws, "the-value");
    let found = vault.decrypt_secret_for_host_call("bob", "bank/token", false);
    assert!(found.is_ok());
}

/// KT-R202.
#[test]
fn a_token_type_is_never_given_out_as_a_plain_value() {
    let client = key_type(json!({
        "type": "client_credentials", "clientId": "vam", "tokenUrl": "https://login.bank.example/token"
    }));
    let google = key_type(json!({ "type": "google_service_account", "scopes": ["one"] }));
    let file = super::token_tests::key_file(|_| ());
    for (auth, value) in [(&client, "the-value"), (&google, file.as_str())] {
        let vault = no_plain_value_leaves(auth, value);
        // The host HTTP tool gets a token, and never the value it is made with.
        let found = vault.decrypt_secret_for_host_call("bob", "bank/token", false);
        assert!(matches!(found, Err(OrchestratorError::PermissionDenied(_))));
    }
}

/// Those who send a value as it is get the simple types and never one of the type `auth`. It is
/// refused before the value is read, and the company's secret of that name doesn't stand in.
fn no_plain_value_leaves(auth: &SecretAuth, value: &str) -> Arc<SecretsVault> {
    let vault = vault();
    let here = sites(&[BANK]);
    let save = |scope, auth: &SecretAuth| {
        vault
            .put(NewSecret {
                scope,
                owner_user_id: if scope == SecretScope::User {
                    "ada"
                } else {
                    ""
                },
                ..bank(
                    if auth.is_plain() { "the-value" } else { value },
                    Some(auth),
                    &here,
                )
            })
            .unwrap()
    };
    let name = "bank/token";
    let models = |caller: Option<&str>| {
        let lookup = VaultSecretLookup::new(vault.clone());
        match caller {
            Some(caller) => lookup.with_caller(caller.into()).get_secret(name),
            None => lookup.get_secret(name),
        }
    };

    save(SecretScope::Org, &SecretAuth::Bearer);
    assert!(vault.decrypt_secret_for_broker("ada", name, &here).is_ok());
    assert!(vault.decrypt_secret_not_connection(name).is_ok());
    assert!(models(None).is_some());
    save(SecretScope::User, auth);
    let used = |scope| {
        let row = vault.get_metadata_at(scope, "ada", name).unwrap();
        row.last_used_at
    };
    let refused = |answer: Result<SecretString, OrchestratorError>| {
        let refusal = answer.unwrap_err();
        assert!(
            matches!(&refusal, OrchestratorError::PermissionDenied(text) if text.contains(name)),
            "{refusal}"
        );
    };
    refused(vault.decrypt_secret_for_broker("ada", name, &here));
    assert!(models(Some("ada")).is_none());
    assert_eq!(used(SecretScope::User), None);

    save(SecretScope::Org, auth);
    let before = used(SecretScope::Org);
    refused(vault.decrypt_secret_for_broker("bob", name, &here));
    refused(vault.decrypt_secret_not_connection(name));
    assert!(models(None).is_none());
    assert!(models(Some("bob")).is_none());
    let address = vault.decrypt_secret_for_host_call("bob", name, true);
    refused(address.map(|found| found.value));
    assert_eq!(used(SecretScope::Org), before);
    // Results are cleaned of it.
    assert!(vault.decrypt_secret_for_caller("bob", name).is_ok());
    vault
}
