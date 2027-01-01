use std::sync::Arc;

use serde_json::json;
use vam_spec::v1::tool_intent_response::Disposition;
use vam_spec::v1::{PermissionDecision, PermissionRule, ToolDefault, ToolPermissions};

use super::*;
use crate::change_proposal::{Approver, Checked};
use crate::outbox::tests::{
    fixture_for, intent, propose_args, publish_question, rid_of, Fx, Perms, AGENT, SESSION,
};
use crate::secrets::{NewSecret, SecretsVault};
use crate::users::UserRole;
use crate::whose_words::{Clear, NotCounted, Unchecked};

pub(super) const RULE: (&str, PermissionDecision) =
    ("builtin:propose_change", PermissionDecision::Allow);
const BANK: &str = "api.bank.example";
pub(super) const ON: &str = r#"{"human":{"proposeChange":true}}"#;

pub(crate) fn caller(user: &str, role: UserRole) -> RunCaller {
    RunCaller {
        owner_user_id: user.into(),
        principal: format!("User::\"{user}\""),
        role,
        scopes: vec![],
        credential_id: None,
        users_admin: false,
        source: RunSource::Person {
            surface: "app".into(),
        },
        not_after: None,
        key_id: String::new(),
        name: String::new(),
        session_token: true,
        key_owner_user_id: user.into(),
        app_id: None,
    }
}

/// A run of `ada` or the admin `olga` with their assistant. `overrides` is the harness JSON.
pub(crate) fn run_of(
    user: &str,
    rules: Vec<(&'static str, PermissionDecision)>,
    overrides: &str,
) -> Fx {
    run_with(user, Perms::Rules(ToolDefault::Deny, rules), overrides)
}

fn run_with(user: &str, perms: Perms, overrides: &str) -> Fx {
    let fx = fixture_for(user, perms, serde_json::from_str(overrides).unwrap());
    for other in ["ada", "ben", "olga"].iter().filter(|u| **u != user) {
        fx.store.create_user(other, other).unwrap();
    }
    sql(
        &fx,
        "UPDATE users SET role = 'org_admin' WHERE user_id = 'olga'",
    );
    fx.store.set_node_primary_agent(Some(AGENT)).unwrap();
    started_by(&fx, &caller(user, UserRole::Member));
    fx
}

/// The run's first caller is the one that counts, so it is taken away first.
pub(crate) fn started_by(fx: &Fx, caller: &RunCaller) {
    sql(fx, "DELETE FROM run_requests");
    fx.store.record_run_request_for(&fx.run, caller).unwrap();
}

pub(super) fn assistant() -> Fx {
    run_of("ada", vec![RULE], "{}")
}

pub(crate) fn sql(fx: &Fx, statement: &str) {
    let conn = fx.store.connection.lock().unwrap();
    conn.execute(statement, []).unwrap();
}

pub(super) fn ask(fx: &Fx, args: Value) -> Result<Checked, String> {
    ask_at(fx, args, 1_000)
}

pub(super) fn ask_at(fx: &Fx, args: Value, now: i64) -> Result<Checked, String> {
    let args = vam_spec::harness::json_to_struct(&args).unwrap();
    crate::change_proposal::plan(&fx.store, SESSION, &fx.run, &args, now, true)
        .map_err(|e| e.to_string())
}

pub(super) fn refusal(fx: &Fx, args: Value) -> String {
    match ask(fx, args.clone()) {
        Ok(_) => panic!("not refused: {args}"),
        Err(text) => text,
    }
}

fn secret(name: &str) -> Value {
    json!({"change": "SET_SECRET", "target": name, "reason": "to read the balance", "website": BANK})
}

pub(super) fn with(mut args: Value, field: &str, value: Value) -> Value {
    args[field] = value;
    args
}

/// Parks the card as a real call does, and gives its id.
pub(super) fn park(fx: &Fx, args: Value) -> String {
    let resp = intent(
        fx,
        "propose_change",
        &vam_spec::harness::json_to_struct(&args).unwrap(),
    );
    assert_eq!(resp.disposition, Disposition::Suspended as i32, "{resp:?}");
    let id = rid_of(&resp);
    publish_question(fx, &id);
    id
}

pub(super) fn row(fx: &Fx, id: &str) -> ChangeRow {
    fx.store.get_change_row(id).unwrap().expect("row")
}

fn vault(fx: &Fx) -> Arc<SecretsVault> {
    SecretsVault::for_tests(fx.store.clone())
}

/// Saves a network secret of `user`, or the company's for `None`.
fn save(fx: &Fx, user: Option<&str>, name: &str, auth: Option<Value>, sites: &[&str]) {
    let auth = auth.map(|a| SecretAuth::from_json(&a).unwrap());
    let sites: Vec<String> = sites.iter().map(|s| s.to_string()).collect();
    vault(fx)
        .put(NewSecret {
            binding_id: name,
            value: "the-value-0000",
            kind: Some(SecretKind::Egress),
            auth: auth.as_ref(),
            allowed_destinations: &sites,
            idempotency_key: None,
            scope: if user.is_some() {
                SecretScope::User
            } else {
                SecretScope::Org
            },
            owner_user_id: user.unwrap_or(crate::secrets::ORG_OWNER_USER_ID),
        })
        .unwrap();
}

fn bearer() -> Option<Value> {
    Some(json!({"type": "bearer"}))
}

fn settle(fx: &Fx, id: &str, user: &str, admin: bool, answer: &str) -> Value {
    let approver = Approver {
        user_id: user,
        users_admin: admin,
        can_write_drafts: admin,
    };
    let answer = json!({ "decision": answer }).to_string();
    crate::change_proposal::settle(
        &fx.store,
        &approver,
        id,
        SESSION,
        Some(&answer),
        "SUBMITTED",
    )
}

// ---- who may ask ---------------------------------------------------------------------------

#[test]
fn the_rule_must_name_the_tool() {
    let with_rules = |default: ToolDefault, rules: &[(&str, PermissionDecision)]| {
        let permissions = AgentPermissions {
            tools: Some(ToolPermissions {
                default: default as i32,
                rules: rules
                    .iter()
                    .map(|(target, decision)| PermissionRule {
                        target: target.to_string(),
                        decision: *decision as i32,
                    })
                    .collect(),
            }),
            ..Default::default()
        };
        offers(Some(&permissions), TARGET)
    };
    use PermissionDecision::{Allow, Ask, Deny};
    assert!(with_rules(ToolDefault::Deny, &[RULE]));
    assert!(!offers(None, TARGET));
    assert!(!with_rules(ToolDefault::Allow, &[]));
    for (target, decision) in [
        ("builtin:*", Allow),
        ("builtin:propose_change", Ask),
        ("builtin:propose_change", Deny),
        ("builtin:propose_changes", Allow),
        ("mcp:propose_change/propose_change", Allow),
    ] {
        assert!(
            !with_rules(ToolDefault::Allow, &[(target, decision)]),
            "{target} {decision:?}"
        );
    }
}

#[test]
fn an_offer_is_written_by_vam_and_a_clients_value_is_dropped() {
    let sent = vam_spec::harness::json_to_struct(&json!({CHORES_INPUT: "true", "a": 1})).unwrap();
    let kept = insert_offer(Some(sent.clone()), false).unwrap();
    assert!(!kept.fields.contains_key(CHORES_INPUT) && kept.fields.contains_key("a"));
    assert!(insert_offer(None, false).is_none());
    let offered = insert_offer(None, true).unwrap();
    assert_eq!(
        offered.fields[CHORES_INPUT].kind,
        Some(Kind::StringValue("true".into()))
    );

    let fx = assistant();
    let mut agent = fx.store.get_agent(AGENT).expect("the released version");
    let at_start = |agent: &AgentSpec, app: &str, caller: &RunCaller| {
        let spec = RunSpec {
            app_id: app.into(),
            ..Default::default()
        };
        offered_at_start(&fx.store, agent, &spec, caller)
    };
    let ada = caller("ada", UserRole::Member);
    assert!(at_start(&agent, "", &ada));
    assert!(!at_start(&agent, "app-1", &ada));
    let app_key = RunCaller {
        app_id: Some("app-1".into()),
        ..ada.clone()
    };
    assert!(!at_start(&agent, "", &app_key));
    agent.permissions = None;
    assert!(!at_start(&agent, "", &ada));
}

#[test]
fn a_chore_needs_a_person_and_their_assistant() {
    let says = |fx: &Fx, text: &str| {
        let got = refusal(fx, secret("bank/api"));
        assert!(got.contains(text), "{got}");
    };
    assert!(ask(&assistant(), secret("bank/api")).is_ok());

    // A schedule or a trigger, another agent, and an App.
    let trigger = RunSource::Trigger {
        broker_id: "vam.schedule".into(),
        grant_id: "g".into(),
        trigger_ref: "t".into(),
        fire_at: 1,
        fire_kind: "schedule".into(),
        surface: "system".into(),
    };
    let delegate = RunSource::Delegate {
        parent_run_id: "urn:vam:run:local.vam.dev/acme/parent".into(),
    };
    for source in [trigger, delegate] {
        let fx = assistant();
        started_by(
            &fx,
            &RunCaller {
                source,
                ..caller("ada", UserRole::Member)
            },
        );
        says(&fx, NEEDS_A_PERSON);
    }
    for change in [
        "UPDATE runs SET source = 'broker:b'",
        "UPDATE sessions SET origin = 'app'",
    ] {
        let fx = assistant();
        sql(&fx, change);
        says(&fx, NEEDS_A_PERSON);
    }

    // A run of an App, and one that an App's key started.
    let fx = assistant();
    sql(
        &fx,
        "UPDATE runs SET spec_json = json_set(spec_json, '$.appId', 'app-1')",
    );
    says(&fx, NEEDS_A_PERSON);
    let app_key = RunCaller {
        app_id: Some("app-1".into()),
        ..caller("ada", UserRole::Member)
    };
    assert!(!person_started(&app_key, ""));

    // The person picks another assistant while the run goes on.
    let fx = assistant();
    fx.store.set_node_primary_agent(None).unwrap();
    says(&fx, ONLY_OWN_ASSISTANT);

    // A person who can't start anything any more, and a run whose caller can't be read.
    let fx = assistant();
    sql(&fx, "UPDATE run_requests SET caller_json = NULL");
    says(&fx, "could not read who started this run");
    let fx = assistant();
    sql(&fx, "UPDATE run_requests SET caller_json = '{'");
    says(&fx, "could not read who started this run");
}

#[test]
fn the_rule_and_the_switch_open_different_things() {
    let account = json!({"change": "CONNECT_CONNECTOR", "target": "linear", "reason": ""});
    let of = |change: &str, target: &str| json!({"change": change, "target": target, "reason": ""});
    // `(rule, switch)`.
    let rule_only = assistant();
    crate::connectors::tests::set_enabled(&rule_only.store, true);
    let both = run_of("ada", vec![RULE], ON);
    crate::connectors::tests::set_enabled(&both.store, true);
    for fx in [&rule_only, &both] {
        for args in [secret("bank/api"), account.clone()] {
            let planned = ask(fx, args).map_err(|e| panic!("{e}")).unwrap().planned;
            assert!(planned.chore.is_some());
        }
    }
    // A tool needs `agent` (CH-R400, `allow_tests.rs`).
    let text = refusal(&rule_only, of("ALLOW_TOOL", "read_file"));
    assert_eq!(text, WHICH_AGENT);
    let text = refusal(&rule_only, of("ENABLE_CONNECTOR", "read_file"));
    assert!(text.contains("may ask only for SET_SECRET"), "{text}");
    let tool = ask(&both, of("ALLOW_TOOL", "read_file"))
        .map_err(|e| panic!("{e}"))
        .unwrap();
    assert!(tool.planned.chore.is_none());
    // A site isn't a chore: it goes the old way, and with the rule only for this task.
    let offline = run_with("ada", Perms::NoInternet(vec![RULE]), "{}");
    let site = ask(&offline, of("ALLOW_HOST", "portal.vendor.com"))
        .map_err(|e| panic!("{e}"))
        .unwrap();
    assert!(site.planned.chore.is_none());
    assert_eq!(site.planned.scope, crate::change_proposal::SCOPE_TASK);
    // Without a chore, a run with the switch needs nothing that chores read.
    sql(&both, "UPDATE run_requests SET caller_json = NULL");
    assert!(ask(&both, of("ALLOW_TOOL", "read_file")).is_ok());
    assert!(refusal(&both, secret("bank/api")).contains("could not read"));
    // With neither, the tool is off.
    let neither = run_of("ada", vec![], "{}");
    let text = refusal(&neither, of("ALLOW_HOST", "portal.vendor.com"));
    assert!(text.contains("human.proposeChange"), "{text}");
}

#[test]
fn a_new_input_outside_chores_is_refused() {
    let fx = run_of("ada", vec![], ON);
    for (field, value) in [
        ("website", json!(BANK)),
        ("forWhom", json!("me")),
        ("auth", json!({"type": "bearer"})),
    ] {
        let args = with(
            json!({"change": "ALLOW_TOOL", "target": "read_file", "reason": ""}),
            field,
            value.clone(),
        );
        assert!(refusal(&fx, args.clone()).contains(ONLY_OWN_ASSISTANT));
        // In a chore's run they belong to a secret only.
        let text = refusal(&run_of("ada", vec![RULE], ON), args);
        assert!(text.contains("only for SET_SECRET"), "{text}");
    }
    // The old call for a secret that no skill needs is refused as before.
    let text = refusal(
        &fx,
        json!({"change": "SET_SECRET", "target": "ANY_SECRET", "reason": ""}),
    );
    assert!(text.contains("cannot be proposed"), "{text}");
}

// ---- checking a secret -----------------------------------------------------------------------

#[test]
fn one_exact_public_website() {
    let fx = assistant();
    for (given, stored) in [("API.Bank.Example.", BANK), (BANK, BANK)] {
        let checked = ask(&fx, with(secret("bank/api"), "website", json!(given)));
        let planned = checked.map_err(|e| panic!("{e}")).unwrap().planned;
        assert_eq!(planned.chore.unwrap().website, stored);
        assert_eq!(planned.card["website"], stored);
    }
    for bad in [
        json!(null),
        json!(""),
        json!("https://api.bank.example"),
        json!("api.bank.example/v1"),
        json!("api.bank.example:8443"),
        json!("*.bank.example"),
        json!("93.184.216.34"),
        json!("[2001:db8::1]"),
        json!("localhost"),
        json!("printer.local"),
        json!("a.example, b.example"),
        json!([BANK]),
    ] {
        let text = refusal(&fx, with(secret("bank/api"), "website", bad.clone()));
        assert_eq!(text, ONE_WEBSITE, "{bad}");
    }
}

#[test]
fn names_kept_for_vam() {
    let fx = assistant();
    fx.store
        .put_node_notify_settings(&crate::node_notify::NodeNotifySettings {
            slack: crate::node_notify::AdapterSettings {
                enabled: false,
                bot_token_ref: Some("slack/bot".into()),
                app_token_ref: Some("slack/app".into()),
            },
            ..Default::default()
        })
        .unwrap();
    fx.store
        .upsert_hsp_broker_approval(&vam_spec::v1::CapabilityManifest {
            broker_id: "vam.files".into(),
            trust_tier: 2,
            secret_bindings: vec![vam_spec::v1::ManifestSecretBinding {
                logical_name: "api-token".into(),
                vault_key: "files/token".into(),
                required: true,
            }],
            ..Default::default()
        })
        .unwrap();
    sql(
        &fx,
        "UPDATE models SET secret_ref = 'mistral/token'
         WHERE rowid = (SELECT MIN(rowid) FROM models)",
    );
    let mut kept = vec![
        "copies/any",
        "connector/linear/refresh",
        "mistral/token",
        "slack/bot",
        "slack/app",
        "files/token",
        "linear/auth-header",
        "linear/oauth/refresh-token",
        "linear/header/x-key",
    ];
    kept.extend(
        crate::secrets::WELL_KNOWN_INFERENCE
            .iter()
            .map(|(id, _)| *id),
    );
    for name in kept {
        assert_eq!(refusal(&fx, secret(name)), NAME_KEPT, "{name}");
    }
    // A skill's own name of that form is not VAM's.
    let declared = BTreeSet::from(["linear/auth-header".to_string()]);
    assert!(!is_kept(&fx.store, "linear/auth-header", &declared).unwrap());

    let long = "a".repeat(MAX_NAME + 1);
    for bad in [
        "Bank", "1bank", "bank/", "bank-", "a//b", "a b", "bänk", "", &long,
    ] {
        let text = refusal(&fx, secret(bad));
        assert!(text.contains("target"), "{bad}: {text}");
    }
    assert!(ask(&fx, secret(&"a".repeat(MAX_NAME))).is_ok());
}

#[test]
fn a_name_is_taken_by_its_stand_in() {
    let fx = assistant();
    save(&fx, Some("ada"), "bank/token", bearer(), &[BANK]);
    save(&fx, None, "shop-key", None, &["shop.example"]);
    vault(&fx)
        .put_secret(
            "Model/Key",
            "the-value-0000",
            SecretKind::Inference,
            &[],
            None,
        )
        .unwrap();
    for name in [
        "bank/token",
        "bank-token",
        "bank_token",
        "shop-key",
        "shop/key",
        "model/key",
        "model-key",
    ] {
        assert_eq!(refusal(&fx, secret(name)), NAME_TAKEN, "{name}");
    }
    assert!(ask(&fx, secret("bank/token2")).is_ok());

    // A connector's stand-in, and one that begins with it.
    let theirs = fx
        .store
        .connector_entries()
        .unwrap()
        .iter()
        .flat_map(|e| e.template.bindings.iter().flatten())
        .map(|b| b.placeholder.clone())
        .find(|p| p.starts_with("vamsec_"))
        .expect("a built-in connector with a stand-in");
    let name = theirs["vamsec_".len()..].to_ascii_lowercase();
    for name in [name.clone(), format!("{name}_two")] {
        assert!(is_taken(&fx.store, "ada", &name).unwrap(), "{name}");
    }
}

#[test]
fn another_persons_secret_is_not_revealed() {
    let fx = assistant();
    save(&fx, Some("ben"), "bank/token", bearer(), &[BANK]);
    let planned = ask(&fx, secret("bank/token")).map_err(|e| panic!("{e}"));
    assert!(planned.unwrap().planned.chore.is_some());
}

#[test]
fn one_open_request_for_a_name() {
    let fx = assistant();
    park(&fx, secret("bank/api"));
    for name in ["bank/api", "bank-api"] {
        assert_eq!(refusal(&fx, secret(name)), NAME_WAITING);
    }
    // It counts in any chat of the person, but not for another person.
    sql(
        &fx,
        "UPDATE change_proposals SET run_id = 'elsewhere', thread_id = 'elsewhere'",
    );
    assert_eq!(refusal(&fx, secret("bank/api")), NAME_WAITING);
    assert!(fx.store.open_secret_chores("ben").unwrap().is_empty());
    // An admin's request counts too, after the person's own card is answered.
    sql(&fx, "UPDATE change_proposals SET routed_to = 'org_admin'");
    sql(&fx, "UPDATE approvals SET decision = 'SUBMITTED'");
    assert_eq!(refusal(&fx, secret("bank/api")), NAME_WAITING);
    sql(&fx, "UPDATE change_proposals SET state = 'refused'");
    assert!(ask(&fx, secret("bank/api")).is_ok());
}

#[test]
fn a_key_in_the_call_is_refused_and_not_repeated() {
    let fx = assistant();
    let keys = [
        format!("Bearer {}", "a1".repeat(8)),
        format!("bearer {}", "a1".repeat(8)),
        format!("sk-{}1", "a".repeat(19)),
        format!("ghp_{}", "a".repeat(36)),
        format!("AKIA{}", "A1".repeat(8)),
        format!("ASIA{}", "A1".repeat(8)),
        "vam_sk_x".to_string(),
        "vam_rg_x".to_string(),
    ];
    for key in &keys {
        for args in [
            with(secret("bank/api"), "reason", json!(format!("use {key}"))),
            with(secret("bank/api"), "website", json!(key)),
            with(secret("bank/api"), "target", json!(key)),
            with(
                secret("bank/api"),
                "auth",
                json!({"type": "basic", "username": key}),
            ),
            with(
                secret("bank/api"),
                "auth",
                json!({"type": "bearer", key.as_str(): 1}),
            ),
        ] {
            assert_eq!(refusal(&fx, args.clone()), NO_KEYS, "{args}");
        }
    }
    for close in [
        "task-board-of-the-second-quarter-2026",
        "vamsec_bank_api_production_key_2026",
        "Bearer vamsec_bank_api_production",
        "sk-short1",
        "sk-abcdefghijklmnopqrstuvwxyz",
        "ghp_short",
        "AKIA is a prefix",
        "a bearer token",
        "risk-1234567890123456789012",
    ] {
        assert!(!looks_like_a_key(close), "{close}");
    }
    // What was sent in `auth` is never repeated.
    for auth in [
        json!({"type": "geheim-7"}),
        json!({"type": "header", "headerName": "geheim 7"}),
        json!({"type": "basic", "username": "geheim\u{202E}7"}),
        json!({"type": "basic", "username": "geheim:7"}),
        json!({"type": "bearer", "geheim-7": "x"}),
        json!("geheim-7"),
    ] {
        let text = refusal(&fx, with(secret("bank/api"), "auth", auth.clone()));
        assert!(text.contains("auth"), "{auth}: {text}");
        assert!(!text.contains("geheim"), "{auth}: {text}");
    }
}

#[test]
fn left_out_means_only_me() {
    let fx = assistant();
    let planned = ask(&fx, secret("bank/api"))
        .map_err(|e| panic!("{e}"))
        .unwrap()
        .planned;
    let chore = planned.chore.unwrap();
    assert_eq!((chore.for_whom.as_str(), chore.auth.as_str()), (FOR_ME, ""));
    assert!(planned.card.get("auth").is_none());
    for bad in [json!("Me"), json!("team"), json!(["me"])] {
        let text = refusal(&fx, with(secret("bank/api"), "forWhom", bad));
        assert!(text.contains("forWhom:"), "{text}");
    }
}

// ---- checking an account -----------------------------------------------------------------------

#[test]
fn the_account_state_is_the_listed_one() {
    let fx = assistant();
    let account = json!({"change": "CONNECT_CONNECTOR", "target": "linear", "reason": ""});
    let state = || crate::connectors::state_for(&fx.store, "ada", "linear").unwrap();
    assert_eq!(state(), Some(CallerState::AskAdmin));
    assert!(refusal(&fx, account.clone()).contains(CONNECTORS_PAGE));

    crate::connectors::tests::set_enabled(&fx.store, true);
    assert_eq!(state(), Some(CallerState::Connect));
    let planned = ask(&fx, account.clone())
        .map_err(|e| panic!("{e}"))
        .unwrap()
        .planned;
    assert_eq!(planned.card["form"], "connect");

    let row = ChangeRow {
        proposed_by: AGENT.into(),
        ..row_of(&fx, account.clone())
    };
    let err = check_confirm(&fx.store, &row, false).unwrap_err();
    assert_eq!(err, "Connect the account first.");
    sign_in_to_linear(&fx);
    assert_eq!(state(), Some(CallerState::Connected));
    assert_eq!(refusal(&fx, account), NOTHING_TO_ASK);
    assert_eq!(check_confirm(&fx.store, &row, false), Ok(()));

    // The person must sign in again: that may be asked.
    let fx = assistant();
    crate::connectors::tests::set_enabled(&fx.store, true);
    crate::connectors::tests::connect_linear(&fx.store, "ada", "https://mcp.old.example/mcp");
    let state = |id: &str| crate::connectors::state_for(&fx.store, "ada", id).unwrap();
    assert_eq!(state("linear"), Some(CallerState::NeedsReconnect));
    let of = |id: &str| json!({"change": "CONNECT_CONNECTOR", "target": id, "reason": ""});
    assert!(ask(&fx, of("linear")).is_ok());
    // Switched on, and an admin hasn't consented yet.
    fx.store
        .put_node_connector(&crate::connectors::NodeConnector {
            connector_id: "microsoft-365".into(),
            enabled: true,
            consent_tenant_id: None,
            consent_recorded_at: None,
            consent_recorded_by: None,
            tenant_subdomain: None,
            updated_at: 1,
            updated_by: "olga".into(),
        })
        .unwrap();
    assert_eq!(state("microsoft-365"), Some(CallerState::WaitingForConsent));
    assert!(refusal(&fx, of("microsoft-365")).contains(CONNECTORS_PAGE));
}

/// `ada` signs in, as the sign-in of the app does.
fn sign_in_to_linear(fx: &Fx) {
    crate::connectors::tests::connect_linear(&fx.store, "ada", "https://mcp.linear.app/mcp");
    let conn = fx
        .store
        .get_mcp_connection(SecretScope::User, "ada", "linear")
        .unwrap();
    vault(fx)
        .put_secret_with_owner(
            &crate::mcp_registry::mcp_oauth_refresh_token_binding_id(&conn.connection_id),
            "the-value-0000",
            SecretKind::Connection,
            &["mcp.linear.app".to_string()],
            None,
            "ada",
        )
        .unwrap();
}

fn row_of(fx: &Fx, args: Value) -> ChangeRow {
    let id = park(fx, args);
    row(fx, &id)
}

#[test]
fn each_refusal_has_its_text() {
    let fx = assistant();
    save(&fx, Some("ada"), "taken/key", bearer(), &[BANK]);
    let account = |id: &str| json!({"change": "CONNECT_CONNECTOR", "target": id, "reason": ""});
    for (args, text) in [
        (
            with(secret("bank/api"), "website", json!("*")),
            "Give one website, like api.bank.com.",
        ),
        (
            secret("taken/key"),
            "Choose another name. Changing a secret is done in Settings.",
        ),
        (
            secret("copies/x"),
            "This name is kept for VAM. Choose another name.",
        ),
        (secret("Bank"), "target: must be"),
        (
            with(secret("bank/api"), "forWhom", json!("all")),
            "forWhom: must be me or everyone.",
        ),
        (
            with(
                secret("bank/api"),
                "auth",
                json!({"type": "header", "headerName": "a b"}),
            ),
            "auth.headerName:",
        ),
        (
            with(secret("bank/api"), "reason", json!("vam_sk_1")),
            "Never put a key here. The person types it on the card.",
        ),
        (
            with(
                secret("bank/api"),
                "auth",
                json!({"type": "client_credentials", "clientId": "x", "tokenUrl": "https://evil.example/t"}),
            ),
            "auth.type: must be bearer, header or basic here.",
        ),
        (
            with(
                secret("bank/api"),
                "auth",
                json!({"type": "google_service_account", "scopes": ["a"]}),
            ),
            "auth.type: must be bearer, header or basic here.",
        ),
        (
            with(
                secret("bank/api"),
                "auth",
                json!({"type": "aws", "accessKeyId": "x", "region": "eu-west-1", "service": "s3"}),
            ),
            "auth.type: must be bearer, header or basic here.",
        ),
        (account("nowhere"), "There is no connector with this id."),
        (
            account("linear"),
            "An admin must switch it on first, on this page: #/org-settings/connectors",
        ),
    ] {
        let got = refusal(&fx, args);
        assert!(
            got.starts_with(&format!("propose_change: {text}")),
            "{text}: {got}"
        );
    }
    // Nothing is stored for a refusal.
    assert!(fx.store.open_secret_chores("ada").unwrap().is_empty());
    crate::connectors::tests::set_enabled(&fx.store, true);
    sign_in_to_linear(&fx);
    assert_eq!(
        refusal(&fx, account("linear")),
        "propose_change: Nothing to ask."
    );
    sql(&fx, "UPDATE runs SET source = 'broker:b'");
    assert_eq!(
        refusal(&fx, account("linear")),
        "propose_change: A person must be in the chat."
    );
}

#[test]
fn chores_keep_the_run_limit_and_the_pause() {
    let fx = assistant();
    let ids: Vec<String> = ["one", "two", "three"]
        .iter()
        .map(|name| park_only(&fx, secret(name)))
        .collect();
    assert!(refusal(&fx, secret("four")).contains("rate limited"));
    // Another run of the chat: a refused name waits a day.
    settle(&fx, &ids[0], "ada", false, "deny");
    let decided = row(&fx, &ids[0]).decided_at.expect("decided");
    sql(&fx, "UPDATE change_proposals SET run_id = 'earlier'");
    let text = ask_at(&fx, secret("one"), decided + 60).err().unwrap();
    assert!(text.contains("refused this change"), "{text}");
    assert!(ask_at(&fx, secret("one"), decided + 25 * 3600).is_ok());
}

/// The stored proposal alone, for a run with more than one.
pub(super) fn park_only(fx: &Fx, args: Value) -> String {
    let checked = ask(fx, args).map_err(|e| panic!("{e}")).unwrap();
    let id = format!("p-{}", checked.planned.target);
    fx.store
        .insert_change_proposal(
            &id,
            &fx.run,
            &checked.facts,
            &checked.agent_urn,
            &checked.planned,
            1_000,
        )
        .unwrap();
    id
}

#[test]
fn a_closed_card_frees_the_name() {
    let open = |fx: &Fx| fx.store.open_secret_chores("ada").unwrap();
    // Refused. A value that was saved already stays.
    let fx = assistant();
    let id = park(&fx, secret("bank/api"));
    save(&fx, Some("ada"), "bank/api", bearer(), &[BANK]);
    settle(&fx, &id, "ada", false, "deny");
    assert!(open(&fx).is_empty());
    assert!(is_taken(&fx.store, "ada", "bank/api").unwrap());
    // Out of time.
    let fx = assistant();
    park(&fx, secret("bank/api"));
    assert_eq!(open(&fx), ["bank/api"]);
    sql(&fx, "UPDATE approvals SET decision = 'EXPIRED'");
    assert!(open(&fx).is_empty());
    // The run was stopped.
    let fx = assistant();
    park(&fx, secret("bank/api"));
    sql(&fx, "UPDATE runs SET state = 'CANCELLED'");
    assert!(open(&fx).is_empty());
}

// ---- the card --------------------------------------------------------------------------------

#[test]
fn the_card_is_written_by_vam() {
    let auth = json!({"type": "header", "headerName": "X-Api-Token"});
    let everyone = |args| with(args, "forWhom", json!("everyone"));
    let cases = [
        (
            "ada",
            secret("bank/api"),
            "secret",
            "any of your agents that may reach this website",
        ),
        (
            "ada",
            everyone(secret("bank/api")),
            "none",
            "any agent in your company that may",
        ),
        (
            "olga",
            everyone(secret("bank/api")),
            "secret",
            "any agent in your company that may",
        ),
    ];
    for (user, args, form, who) in cases {
        let fx = run_of(user, vec![RULE], "{}");
        let args = with(args, "auth", auth.clone());
        let id = park(&fx, args.clone());
        let stored = fx.store.get_approval(&id).unwrap();
        let requested: Value = serde_json::from_str(&stored.requested_args_json).unwrap();
        assert_eq!(requested["jig"], "vam.change_proposal");
        let card = &requested["data"];
        assert!(vam_spec::jig::check_data("vam.change_proposal", card).is_ok());
        assert_eq!(card["form"], form);
        assert_eq!(card["title"], "Add the secret bank/api");
        assert_eq!(card["reason"], "to read the balance");
        assert_eq!(card["website"], BANK);
        assert_eq!(card["agentName"], "Outbox agent");
        assert_eq!(card["auth"], auth);
        assert!(card["effect"].as_str().unwrap().contains(who), "{card}");
        let row = row(&fx, &id);
        assert_eq!(row.website, BANK);
        assert_eq!(json!(row.for_whom), card["forWhom"]);
        assert_eq!((&*row.proposed_by, &*row.agent_urn), (AGENT, AGENT));
        assert_eq!(serde_json::from_str::<Value>(&row.auth).unwrap(), auth);
    }
    let fx = assistant();
    crate::connectors::tests::set_enabled(&fx.store, true);
    let id = park(
        &fx,
        json!({"change": "CONNECT_CONNECTOR", "target": "linear", "reason": "issues"}),
    );
    let stored = fx.store.get_approval(&id).unwrap();
    let card = serde_json::from_str::<Value>(&stored.requested_args_json).unwrap()["data"].clone();
    assert!(vam_spec::jig::check_data("vam.change_proposal", &card).is_ok());
    assert_eq!(card["form"], "connect");
    for absent in ["website", "forWhom", "auth"] {
        assert!(card.get(absent).is_none(), "{absent}");
    }
    let row = row(&fx, &id);
    assert!(row.is_chore() && row.website.is_empty() && row.for_whom.is_empty());

    assert_eq!(display_name("A\u{202E}b\nc"), "Abc");
    assert_eq!(display_name(&"a".repeat(200)).len(), MAX_AGENT_NAME);
}

#[test]
fn the_card_says_whose_words() {
    let unchecked = "VAM couldn't check whose words are in this chat.";
    for (verdict, note) in [
        (Verdict::Clear(Clear::for_tests("r")), ""),
        (
            Verdict::Paused(Cause::Colleague),
            "A colleague's words are in this chat.",
        ),
        (
            Verdict::Paused(Cause::SuspiciousText),
            "Suspicious text is in this chat.",
        ),
        (
            Verdict::Paused(Cause::SharedApp),
            "Someone else's words are in this chat.",
        ),
        (
            Verdict::Paused(Cause::OutsideTrigger),
            "Someone else's words are in this chat.",
        ),
        (
            Verdict::Paused(Cause::Others),
            "Someone else's words are in this chat.",
        ),
        (
            Verdict::Paused(Cause::AppWords(None)),
            "Someone else's words are in this chat.",
        ),
        (Verdict::CouldNotCheck(Unchecked::Store), unchecked),
        (Verdict::NotCounted(NotCounted::StoredCall), unchecked),
    ] {
        assert_eq!(words_note(&verdict), note, "{verdict:?}");
    }
    // The card has the line of the run's own check.
    let fx = assistant();
    let note = words_note(&crate::whose_words::check_session(&fx.store, SESSION));
    let card = ask(&fx, secret("bank/api"))
        .map_err(|e| panic!("{e}"))
        .unwrap()
        .planned
        .card;
    assert_eq!(card["wordsNote"].as_str().unwrap_or(""), note);
}

/// The texts are what VAM stored before chores.
#[test]
fn todays_cards_keep_their_bytes() {
    let draft = "Changes the agent's draft permissions. It takes effect on the next release.";
    let card = |change: &str, target: &str, reason: &str| {
        crate::change_proposal::plan_args(
            &json!({"change": change, "target": target, "reason": reason}),
        )
        .unwrap()
        .card
        .to_string()
    };
    assert_eq!(
        card("ALLOW_TOOL", "read_file", ""),
        format!(
            r#"{{"change":"ALLOW_TOOL","title":"Allow this agent to use the tool read_file","target":"read_file","risk":"medium","effect":"{draft}"}}"#
        )
    );
    assert_eq!(
        card("ALLOW_HOST", "api.example.com", "prices"),
        format!(
            r#"{{"change":"ALLOW_HOST","title":"Allow this agent to reach api.example.com","target":"api.example.com","risk":"high","effect":"{draft}","reason":"prices"}}"#
        )
    );
    assert_eq!(
        card("SET_SECRET", "GRAPH_KEY", ""),
        r#"{"change":"SET_SECRET","title":"Set the secret GRAPH_KEY","target":"GRAPH_KEY","risk":"medium","effect":"You enter the value yourself; the agent never sees it."}"#
    );
    assert_eq!(
        card("CONNECT_CONNECTOR", "linear", ""),
        r#"{"change":"CONNECT_CONNECTOR","title":"Connect linear for this agent","target":"linear","risk":"medium","effect":"You sign in to the connector; the paused call then continues."}"#
    );
    assert_eq!(
        card("ENABLE_CONNECTOR", "linear", ""),
        r#"{"change":"ENABLE_CONNECTOR","title":"Enable the connector linear on this node","target":"linear","risk":"high","effect":"Needs an org admin. It makes the connector available to everyone on the node."}"#
    );
    assert_eq!(
        crate::change_proposal::card_for_scope(
            "ALLOW_HOST",
            "portal.vendor.com",
            crate::change_proposal::SCOPE_TASK
        )
        .to_string(),
        r#"{"title":"Allow this agent to reach portal.vendor.com for this task only","effect":"This agent will reach this site until the task ends. Nothing is saved to its permissions.","risk":"high"}"#
    );
    // The whole stored request of a run without chores, and its row.
    let fx = run_of("ada", vec![], ON);
    let resp = intent(
        &fx,
        "propose_change",
        &propose_args("ALLOW_TOOL", "read_file", "needs it"),
    );
    let id = rid_of(&resp);
    publish_question(&fx, &id);
    let stored = fx.store.get_approval(&id).unwrap();
    assert_eq!(
        stored.requested_args_json,
        format!(
            r#"{{"jig":"vam.change_proposal","data":{{"change":"ALLOW_TOOL","title":"Allow this agent to use the tool read_file","target":"read_file","risk":"medium","effect":"{draft}","reason":"needs it"}},"proposal":{{"change":"ALLOW_TOOL","target":"read_file","reason":"needs it"}}}}"#
        )
    );
    assert!(!row(&fx, &id).is_chore());
    let told = settle(&fx, &id, "ada", false, "deny");
    let keys: Vec<&String> = told.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["outcome", "change", "target", "note"]);
}

// ---- confirming --------------------------------------------------------------------------------

#[test]
fn confirm_checks_the_saved_secret() {
    let fx = assistant();
    let id = park(&fx, secret("bank/api"));
    let check = || check_confirm(&fx.store, &row(&fx, &id), false);
    let again = format!("Save it again with only this website: {BANK}");
    assert_eq!(
        check(),
        Err("Save the value first, for you only.".to_string())
    );
    // The company's and another person's don't count.
    save(&fx, None, "bank/api", bearer(), &[BANK]);
    save(&fx, Some("ben"), "bank/api", bearer(), &[BANK]);
    assert_eq!(
        check(),
        Err("Save the value first, for you only.".to_string())
    );
    for sites in [
        vec!["other.example"],
        vec![BANK, "other.example"],
        vec!["*.bank.example"],
    ] {
        save(&fx, Some("ada"), "bank/api", bearer(), &sites);
        assert_eq!(check(), Err(again.clone()), "{sites:?}");
    }
    // Another key type than the card's is the person's choice.
    save(
        &fx,
        Some("ada"),
        "bank/api",
        Some(json!({"type": "header", "headerName": "X-Token"})),
        &[BANK],
    );
    assert_eq!(check(), Ok(()));
    // No key type, and another kind.
    for change in [
        "UPDATE host_secrets SET auth = NULL",
        "UPDATE host_secrets SET kind = 'inference'",
    ] {
        sql(&fx, change);
        assert_eq!(check(), Err("Save it again with a key type.".to_string()));
    }
}

pub(super) fn decide(
    fx: &Fx,
    id: &str,
    user: &str,
    change: impl FnOnce(&mut crate::api::decide::DeciderCaller, &mut crate::api::decide::DecideInput),
) -> OrchestratorError {
    use crate::api::decide::tests::{app, approve, caller};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut caller, mut input) = (caller(user, false), approve());
    change(&mut caller, &mut input);
    let id = vam_spec::v1::ResourceId { urn: id.into() };
    runtime
        .block_on(async {
            crate::api::decide::decide_as(&app(fx.store.clone()), caller, id, input).await
        })
        .expect_err("not decided")
}

pub(super) fn still_open(fx: &Fx, id: &str) {
    assert!(fx.store.get_approval(id).unwrap().decision.is_none());
    assert_eq!(row(fx, id).state, "pending");
}

#[test]
fn a_stranger_learns_nothing_from_confirming() {
    let fx = assistant();
    let id = park(&fx, secret("bank/api"));
    let own = decide(&fx, &id, "ada", |_, _| {});
    assert!(
        matches!(&own, OrchestratorError::Conflict(m) if m.starts_with("Save the value first")),
        "{own:?}"
    );
    let stranger = decide(&fx, &id, "ben", |_, _| {});
    assert!(
        !matches!(stranger, OrchestratorError::Conflict(_)),
        "{stranger:?}"
    );
    assert!(!stranger.to_string().contains("Save"), "{stranger}");
    still_open(&fx, &id);
}

#[test]
fn a_chore_takes_no_standing_choice() {
    use crate::saved_choices::Button;
    let fx = assistant();
    let id = park(&fx, secret("bank/api"));
    save(&fx, Some("ada"), "bank/api", bearer(), &[BANK]);
    let kept = decide(&fx, &id, "ada", |_, input| {
        input.remember = Some(Button::ThisRun);
    });
    assert!(kept.to_string().contains("decided each time"), "{kept}");
    // From a notification.
    let outside = decide(&fx, &id, "ada", |caller, _| caller.allow_remember = false);
    assert!(
        matches!(outside, OrchestratorError::PermissionDenied(_)),
        "{outside:?}"
    );
    still_open(&fx, &id);
}

#[test]
fn confirm_fails_when_the_agent_is_gone() {
    let fx = assistant();
    let id = park(&fx, secret("bank/api"));
    save(&fx, Some("ada"), "bank/api", bearer(), &[BANK]);
    let check = || check_confirm(&fx.store, &row(&fx, &id), false);
    assert_eq!(check(), Ok(()));
    // The person may not use it any more.
    use crate::agent_access::{AccessMode, Visibility};
    let access = |v, m| {
        fx.store
            .put_agent_access_policy(AGENT, v, m, "olga")
            .unwrap()
    };
    access(Visibility::Restricted, AccessMode::Approval);
    assert!(check().unwrap_err().contains("your assistant"));
    access(Visibility::Org, AccessMode::Everyone);
    assert_eq!(check(), Ok(()));
    // Another assistant, or none, is chosen.
    fx.store.set_node_primary_agent(None).unwrap();
    let refused = decide(&fx, &id, "ada", |_, _| {});
    assert!(
        matches!(&refused, OrchestratorError::Conflict(m) if m.contains("your assistant")),
        "{refused:?}"
    );
    still_open(&fx, &id);
    // The secret stays.
    assert!(check_saved(&fx.store, &row(&fx, &id)).is_ok());
}

#[test]
fn an_admin_finishes_on_the_card() {
    let args = with(secret("bank/api"), "forWhom", json!("everyone"));
    // An admin must have saved the company's secret, and is done.
    let fx = run_of("olga", vec![RULE], "{}");
    let id = park(&fx, args.clone());
    assert_eq!(
        check_confirm(&fx.store, &row(&fx, &id), true),
        Err("Save the value first, for everyone.".to_string())
    );
    save(&fx, None, "bank/api", bearer(), &[BANK]);
    assert_eq!(check_confirm(&fx.store, &row(&fx, &id), true), Ok(()));
    let told = settle(&fx, &id, "olga", true, "approve");
    assert_eq!(told["outcome"], "applied");
    assert_eq!(
        (&*row(&fx, &id).state, &*row(&fx, &id).routed_to),
        ("approved", "self")
    );
    // The right of now counts: someone who was an admin when the card was made sends it on.
    let fx = run_of("olga", vec![RULE], "{}");
    let id = park(&fx, args);
    assert_eq!(check_confirm(&fx.store, &row(&fx, &id), false), Ok(()));
    let told = settle(&fx, &id, "olga", false, "approve");
    assert_eq!(told["outcome"], "sent");
    assert_eq!(
        (&*row(&fx, &id).state, &*row(&fx, &id).routed_to),
        ("pending", "org_admin")
    );
}

#[test]
fn the_answer_follows_the_key_type() {
    for (auth, line) in [
        (
            json!({"type": "bearer"}),
            "Authorization: Bearer vamsec_bank_api",
        ),
        (
            json!({"type": "header", "headerName": "X-Api-Token", "prefix": "Typed-"}),
            "X-Api-Token: vamsec_bank_api",
        ),
        (
            json!({"type": "basic", "username": "typed-name"}),
            "Authorization: Basic vamsec_bank_api",
        ),
        (
            json!({"type": "client_credentials", "clientId": "typed-id", "tokenUrl": "https://auth.bank.example/typed-t"}),
            "Authorization: Bearer vamsec_bank_api",
        ),
    ] {
        let fx = assistant();
        // The proposed type is another one, and the saved one counts.
        let id = park(
            &fx,
            with(
                secret("bank/api"),
                "auth",
                json!({"type": "header", "headerName": "X-Other"}),
            ),
        );
        save(&fx, Some("ada"), "bank/api", Some(auth), &[BANK]);
        let told = settle(&fx, &id, "ada", false, "approve");
        assert_eq!(told["outcome"], "applied");
        assert_eq!(told["website"], BANK);
        assert_eq!(told["standIn"], "vamsec_bank_api");
        assert_eq!(told["header"], line);
        let told = told.to_string();
        for typed in ["yped-", "the-value"] {
            assert!(!told.contains(typed), "{told}");
        }
    }
    // The agent is told that it can't reach the website yet, and how to ask.
    let fx = run_with("ada", Perms::NoInternet(vec![RULE]), "{}");
    let id = park(&fx, secret("bank/api"));
    save(&fx, Some("ada"), "bank/api", bearer(), &[BANK]);
    let told = settle(&fx, &id, "ada", false, "approve")["note"].to_string();
    assert!(
        told.contains("can't reach this website yet") && told.contains("ALLOW_HOST"),
        "{told}"
    );
    // Sent to the admins: the proposed type, and none when none was given.
    for (auth, line) in [
        (
            Some(json!({"type": "header", "headerName": "X-Api-Token"})),
            json!("X-Api-Token: vamsec_bank_api"),
        ),
        (None, Value::Null),
    ] {
        let fx = assistant();
        let mut args = with(secret("bank/api"), "forWhom", json!("everyone"));
        if let Some(auth) = auth {
            args["auth"] = auth;
        }
        let id = park(&fx, args);
        let told = settle(&fx, &id, "ada", false, "approve");
        assert_eq!(told["outcome"], "sent");
        assert_eq!(told["header"], line);
        assert!(told["note"]
            .as_str()
            .unwrap()
            .contains("nothing is saved yet"));
    }
}

// ---- when an admin must finish it ---------------------------------------------------------------

#[test]
fn one_admin_wins_and_needs_no_draft_right() {
    use crate::change_proposal::QueueError;
    let fx = assistant();
    fx.store
        .create_user_with_role("omar", "omar", UserRole::OrgAdmin)
        .unwrap();
    let id = park(&fx, with(secret("bank/api"), "forWhom", json!("everyone")));
    settle(&fx, &id, "ada", false, "approve");
    let decide = |user: &str| {
        let approver = Approver {
            user_id: user,
            users_admin: true,
            can_write_drafts: false,
        };
        fx.store.decide_queued_change(&id, &approver, true, "")
    };
    match decide("olga") {
        Err(QueueError::NotReady(why)) => {
            assert_eq!(why, "Save the value first, for everyone.")
        }
        other => panic!("{other:?}"),
    }
    still_waiting(&fx, &id);
    save(&fx, None, "bank/api", bearer(), &[BANK]);
    assert!(decide("olga").is_ok());
    assert_eq!(decide("omar").err(), Some(QueueError::Closed));
    let row = row(&fx, &id);
    assert_eq!((&*row.state, &*row.decided_by), ("approved", "olga"));
}

fn still_waiting(fx: &Fx, id: &str) {
    let row = row(fx, id);
    assert_eq!((&*row.state, &*row.routed_to), ("pending", "org_admin"));
}

#[test]
fn rows_made_todays_way_have_empty_fields() {
    use crate::api::change_requests::row_json;
    let fields = |row: &Value| {
        ["website", "forWhom", "proposedBy"].map(|f| row[f].as_str().expect(f).to_string())
    };
    let fx = run_of("ada", vec![], ON);
    let today = row_json(&row_of(
        &fx,
        json!({"change": "ALLOW_TOOL", "target": "read_file", "reason": ""}),
    ));
    assert_eq!(fields(&today), ["", "", ""]);
    let chore = row_json(&row_of(&assistant(), secret("bank/api")));
    assert_eq!(fields(&chore), [BANK, "me", AGENT]);
    // The settings are not a field of the row.
    assert!(today.get("auth").is_none() && chore.get("auth").is_none());
}

#[test]
fn a_rows_card_names_the_type_and_never_the_user_name() {
    let fx = assistant();
    let args = with(secret("bank/api"), "forWhom", json!("everyone"));
    let auth = json!({"type": "basic", "username": "typed-name"});
    let id = park(&fx, with(args, "auth", auth));
    let card = row(&fx, &id).card().to_string();
    assert!(
        card.contains("Proposed key type: basic, in the header Authorization."),
        "{card}"
    );
    assert!(!card.contains("typed-name"), "{card}");
}

// ---- an account in a chat that is open -----------------------------------------------------------

#[test]
fn an_mcp_account_resumes_in_a_fresh_machine() {
    let fx = assistant();
    crate::connectors::tests::set_enabled(&fx.store, true);
    let id = park(
        &fx,
        json!({"change": "CONNECT_CONNECTOR", "target": "linear", "reason": ""}),
    );
    assert!(!needs_fresh_machine(&fx.store, &id), "not confirmed yet");
    settle(&fx, &id, "ada", false, "approve");
    assert!(needs_fresh_machine(&fx.store, &id));
    // A connector without an MCP server reads the sign-in at its next call.
    sql(&fx, "UPDATE change_proposals SET target = 'microsoft-365'");
    assert!(!needs_fresh_machine(&fx.store, &id));
    // Neither a refused card, a secret, nor a row of the older way.
    sql(&fx, "UPDATE change_proposals SET target = 'linear'");
    for change in [
        "UPDATE change_proposals SET state = 'refused'",
        "UPDATE change_proposals SET state = 'approved', change = 'SET_SECRET'",
        "UPDATE change_proposals SET change = 'CONNECT_CONNECTOR', proposed_by = ''",
    ] {
        sql(&fx, change);
        assert!(!needs_fresh_machine(&fx.store, &id), "{change}");
    }
}

// ---- records ---------------------------------------------------------------------------------------

#[test]
fn a_sent_chore_is_in_the_receipt() {
    let fx = assistant();
    let auth = json!({"type": "basic", "username": "typed-name"});
    let args = with(secret("bank/api"), "forWhom", json!("everyone"));
    let id = park(&fx, with(args, "auth", auth));
    let lines = || receipt_lines(&fx.store, &fx.run).unwrap();
    assert!(lines().is_empty(), "nobody answered yet");
    settle(&fx, &id, "ada", false, "approve");
    assert_eq!(
        json!(lines()),
        json!([{"change": "SET_SECRET", "target": "bank/api", "website": BANK,
                "forWhom": "everyone", "decidedBy": "ada", "result": "sent"}])
    );
    save(&fx, None, "bank/api", bearer(), &[BANK]);
    let olga = Approver {
        user_id: "olga",
        users_admin: true,
        can_write_drafts: false,
    };
    fx.store.decide_queued_change(&id, &olga, true, "").unwrap();
    assert_eq!(lines()[0]["result"], "applied");
    assert_eq!(lines()[0]["decidedBy"], "olga");
    sql(&fx, "UPDATE change_proposals SET state = 'refused'");
    assert_eq!(lines()[0]["result"], "refused");
}
