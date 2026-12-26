use super::*;
use crate::host_session::tests::{world, AGENT, READ_TARGET};
use crate::pin_stored_calls::{HostCall, NewStoredCall};
use crate::pins::NewPin;
use crate::users::LOCAL_USER_ID;
use vam_spec::v1::PermissionDecision;
use vam_spec::widget_size::WidgetSize;

fn pin(store: &SqliteWorkflowStore) -> PinRow {
    store
        .insert_pin(&NewPin {
            user_id: LOCAL_USER_ID,
            kind: "tool_card",
            size: WidgetSize::MEDIUM,
            run_id: Some("run-1"),
            call_id: Some("call-1"),
            tool: Some("linear__list_issues"),
            skill: Some(""),
            args_json: Some(r#"{"limit":5}"#),
            space_id: Some("sp_a"),
            ..Default::default()
        })
        .unwrap()
}

fn mcp_call() -> HostCall {
    HostCall {
        source: sc::SOURCE_MCP,
        connection_id: Some("linear".into()),
        broker_id: None,
        vendor_tool: "list_issues".into(),
    }
}

fn consent(store: &SqliteWorkflowStore, pin: &PinRow, call: &HostCall) -> StoredCallRow {
    store
        .put_stored_call(&NewStoredCall {
            pin_id: &pin.pin_id,
            user_id: LOCAL_USER_ID,
            agent_urn: AGENT,
            call,
            args_json: pin.args_json.as_deref().unwrap(),
            timer_minutes: None,
        })
        .unwrap()
}

fn setup(rules: &[(&str, PermissionDecision)]) -> (SqliteWorkflowStore, PinRow, StoredCallRow) {
    let store = world(rules);
    let p = pin(&store);
    let row = consent(&store, &p, &mcp_call());
    (store, p, row)
}

async fn go(store: &SqliteWorkflowStore, p: &PinRow) -> Outcome {
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    refresh(store, None, p, &row, LOCAL_USER_ID, false, "click")
        .await
        .unwrap()
}

fn sql(store: &SqliteWorkflowStore, q: &str, pin: &str) {
    store.connection.lock().unwrap().execute(q, [pin]).unwrap();
}

fn records(store: &SqliteWorkflowStore) -> Vec<(String, Option<String>, String)> {
    let conn = store.connection.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT status, reason, refresh_trigger FROM page_app_calls
             WHERE kind = 'stored_refresh' ORDER BY rowid",
        )
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// No vendor call was made: nothing was claimed or counted.
fn assert_not_called(store: &SqliteWorkflowStore, p: &PinRow) {
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    assert_eq!((row.last_call_at, row.calls_this_hour), (None, 0));
}

fn ask_on_linear(store: &SqliteWorkflowStore) {
    store
        .set_mcp_ask_tools(
            SecretScope::User,
            LOCAL_USER_ID,
            "linear",
            LOCAL_USER_ID,
            &["list_issues".to_string()],
        )
        .unwrap();
}

fn mark_reauth(store: &SqliteWorkflowStore) {
    let conn = store.connection.lock().unwrap();
    let mut row = store_conn_oauth();
    row.status = crate::mcp_registry::McpOauthStatus::NeedsReauth;
    conn.execute(
        "UPDATE mcp_connections SET auth_mode = 'oauth', oauth_metadata_json = ?1 WHERE connection_id = 'linear'",
        [serde_json::to_string(&row).unwrap()],
    )
    .unwrap();
}

fn store_conn_oauth() -> crate::mcp_registry::McpOauthMetadata {
    crate::mcp_registry::McpOauthMetadata {
        resource: "https://mcp.example.test/mcp".into(),
        authorization_server: "https://mcp.example.test".into(),
        token_endpoint: "https://mcp.example.test/token".into(),
        revocation_endpoint: None,
        client_id: "c".into(),
        registration_method: crate::mcp_registry::McpOauthRegistrationMethod::Dcr,
        scopes: vec![],
        expires_at: None,
        status: crate::mcp_registry::McpOauthStatus::Connected,
        last_refresh_at: None,
        last_refresh_error: None,
    }
}

/// SR-R15: the checks run in design section 5's order, the first failure answers, and no
/// failure makes a vendor call.
#[tokio::test]
async fn stored_call_check_order() {
    let (store, p, _) = setup(&[(READ_TARGET, PermissionDecision::Ask)]);
    // Every later check would fail too: agent asks, connection asks, needs sign-in.
    ask_on_linear(&store);
    mark_reauth(&store);
    sql(
        &store,
        "UPDATE pin_stored_calls SET args_json = '{\"limit\":6}' WHERE pin_id = ?1",
        &p.pin_id,
    );
    // Consent first: a stopped call says why it stopped.
    sql(
        &store,
        "UPDATE pin_stored_calls SET state = 'stopped', stopped_reason = 'connection_gone' WHERE pin_id = ?1",
        &p.pin_id,
    );
    assert_eq!(go(&store, &p).await, Outcome::Kept("connection_gone"));
    sql(
        &store,
        "UPDATE pin_stored_calls SET state = 'active', stopped_reason = NULL WHERE pin_id = ?1",
        &p.pin_id,
    );
    // Then the digest.
    assert_eq!(go(&store, &p).await, Outcome::Kept("args_changed"));
    let fix = |s: &SqliteWorkflowStore| {
        s.connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE pin_stored_calls SET state = 'active', stopped_reason = NULL,
                    args_json = '{\"limit\":5}' WHERE pin_id = ?1",
                [&p.pin_id],
            )
            .unwrap();
    };
    fix(&store);
    // Then the read class (the tool turned to write).
    let mut write = std::collections::BTreeMap::new();
    write.insert("list_issues".to_string(), 3);
    store
        .set_mcp_side_effects(SecretScope::User, LOCAL_USER_ID, "linear", &write)
        .unwrap();
    assert_eq!(go(&store, &p).await, Outcome::Kept("tool_not_read"));
    fix(&store);
    let mut read = std::collections::BTreeMap::new();
    read.insert("list_issues".to_string(), 1);
    store
        .set_mcp_side_effects(SecretScope::User, LOCAL_USER_ID, "linear", &read)
        .unwrap();
    // Then sign-in, then the connection's ask, then the agent's policy.
    assert_eq!(go(&store, &p).await, Outcome::Kept("needs_reauth"));
    sql(
        &store,
        "UPDATE mcp_connections SET auth_mode = 'static', oauth_metadata_json = 'null' WHERE connection_id = ?1",
        "linear",
    );
    assert_eq!(go(&store, &p).await, Outcome::Kept("agent_lost_tool"));
    store
        .set_mcp_ask_tools(
            SecretScope::User,
            LOCAL_USER_ID,
            "linear",
            LOCAL_USER_ID,
            &[],
        )
        .unwrap();
    assert_eq!(go(&store, &p).await, Outcome::Kept("agent_lost_tool"));
    assert_not_called(&store, &p);
    let got: Vec<_> = records(&store).into_iter().map(|r| r.1.unwrap()).collect();
    assert_eq!(
        got,
        [
            "connection_gone",
            "args_changed",
            "tool_not_read",
            "needs_reauth",
            "agent_lost_tool",
            "agent_lost_tool"
        ]
    );
}

/// SR-R22: a connection that is gone stops the call, `kept connection_gone`.
#[tokio::test]
async fn stored_call_connection_gone() {
    let (store, p, _) = setup(&[]);
    store
        .delete_mcp_connection(SecretScope::User, LOCAL_USER_ID, "linear")
        .unwrap();
    assert_eq!(go(&store, &p).await, Outcome::Kept("connection_gone"));
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    assert_eq!(
        (row.state.as_str(), row.stopped_reason.as_deref()),
        ("stopped", Some("connection_gone"))
    );
    assert_not_called(&store, &p);
}

/// SR-R23: a connection that needs sign-in answers `kept needs_reauth` and stays active.
#[tokio::test]
async fn stored_call_needs_reauth() {
    let (store, p, _) = setup(&[]);
    mark_reauth(&store);
    assert_eq!(go(&store, &p).await, Outcome::Kept("needs_reauth"));
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    assert_eq!(row.state, "active");
    assert_not_called(&store, &p);
}

/// SR-R24: a broker not approved, disabled, web-labelled or `host_only` is `broker_disabled`.
#[tokio::test]
async fn stored_call_broker_disabled() {
    let (store, p, _) = setup(&[]);
    let broker = HostCall {
        source: sc::SOURCE_BROKER,
        connection_id: None,
        broker_id: Some("echo".into()),
        vendor_tool: "echo.ping".into(),
    };
    consent(&store, &p, &broker);
    // Not approved.
    assert_eq!(go(&store, &p).await, Outcome::Kept("broker_disabled"));
    let mut manifest = vam_spec::v1::CapabilityManifest {
        broker_id: "echo".into(),
        trust_tier: 2,
        tools: vec![vam_spec::v1::ToolExport {
            tool_name: "echo.ping".into(),
            side_effect: vam_spec::v1::SideEffectClass::ReadOnly as i32,
            ..Default::default()
        }],
        ..Default::default()
    };
    // `host_only`.
    manifest.labels.insert(
        crate::hsp_registry::HOST_ONLY_LABEL.to_string(),
        "echo.ping".into(),
    );
    store.upsert_hsp_broker_approval(&manifest).unwrap();
    assert_eq!(go(&store, &p).await, Outcome::Kept("broker_disabled"));
    // Disabled.
    manifest.labels.clear();
    store.upsert_hsp_broker_approval(&manifest).unwrap();
    store.disable_hsp_broker_approval("echo").unwrap();
    assert_eq!(go(&store, &p).await, Outcome::Kept("broker_disabled"));
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    assert_eq!(row.state, "active");
    assert_not_called(&store, &p);
}

/// SR-R39: the connection's `ask_tools` naming the tool is `agent_lost_tool`, no vendor call.
#[tokio::test]
async fn stored_call_ask_tools() {
    let (store, p, _) = setup(&[]);
    ask_on_linear(&store);
    assert_eq!(go(&store, &p).await, Outcome::Kept("agent_lost_tool"));
    assert_not_called(&store, &p);
}

/// SR-R27: arguments that no longer match their digest stop the call, `args_changed`.
#[tokio::test]
async fn stored_call_digest() {
    let (store, p, _) = setup(&[]);
    sql(
        &store,
        "UPDATE pin_stored_calls SET args_json = '{\"limit\":500}' WHERE pin_id = ?1",
        &p.pin_id,
    );
    assert_eq!(go(&store, &p).await, Outcome::Kept("args_changed"));
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    assert_eq!(row.stopped_reason.as_deref(), Some("args_changed"));
    assert_not_called(&store, &p);
}

/// SR-R28: a vendor call that fails is `kept tool_error`, keeps the old result and counts.
#[tokio::test]
async fn stored_call_tool_error() {
    let (store, p, _) = setup(&[]);
    store.store_stored_result(&p.pin_id, "[1]", 1_000).unwrap();
    // The vendor (mcp.example.test) cannot be reached.
    assert_eq!(go(&store, &p).await, Outcome::Kept("tool_error"));
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    assert_eq!(row.last_result_json.as_deref(), Some("[1]"));
    assert_eq!(row.last_ok_at, Some(1_000));
    assert_eq!(row.calls_this_hour, 1);
    assert!(row.last_call_at.is_some());
    // Too large or an error: `tool_error`; within 256 KiB: `refreshed`.
    assert_eq!(
        vendor_outcome(&Ok("x".repeat(MAX_RESULT_BYTES + 1))),
        Outcome::Kept("tool_error")
    );
    assert_eq!(
        vendor_outcome(&Err("boom".into())),
        Outcome::Kept("tool_error")
    );
    assert_eq!(
        vendor_outcome(&Ok("x".repeat(MAX_RESULT_BYTES))),
        Outcome::Refreshed
    );
}

/// SR-R29: a refresh cut short by a stop leaves nothing to resume; the next trigger tries again.
#[tokio::test]
async fn stored_call_restart() {
    let (store, p, _) = setup(&[]);
    // What a stop between the host session's setup and its cleanup leaves.
    {
        let conn = store.connection.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id, workspace_id,
                storage_profile_id, lifecycle_generation, created_at, updated_at, owner_user_id)
             VALUES ('hs_cut', 'TERMINATED', 'TERMINATED', 'host:hs_cut', '', 'default', 1, 1, 1,
                'local')",
            [],
        )
        .unwrap();
    }
    let cids = vam_core::CidAllocator::default();
    crate::reconcile::run_startup_reconciliation(&store, &cids, Some(vec![]), None).unwrap();
    let n: i64 = store
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
    // The row was left as it was: the next trigger is checked and claims a call afresh.
    assert_not_called(&store, &p);
    assert_eq!(
        store
            .claim_vendor_call(&p.pin_id, 10_000, 300_000, 120)
            .unwrap(),
        Claim::Go
    );
}

/// SR-R20: a stored result is redacted as `invoke_mcp_tool` redacts and goes to no model, run,
/// workspace or thread.
#[tokio::test]
async fn stored_call_redaction_and_no_model() {
    use crate::mcp_client::mock;
    use crate::mcp_registry::{store_mcp_oauth_tokens, McpAuthMode, McpOauthTokenWrite};
    let store = std::sync::Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    let (url, _) = mock::spawn(|method, id, params| {
        if method == "tools/call" {
            return mock::ok(
                id,
                serde_json::json!({ "content": [{
                    "type": "text", "text": "{\"token\":\"secret-access-123\",\"n\":1}"
                }] }),
            );
        }
        mock::standard(method, id, params)
    });
    let mut oauth = store_conn_oauth();
    oauth.resource = url.replacen("http://", "https://", 1);
    let conn = store
        .upsert_mcp_connection(
            SecretScope::User,
            "alice",
            "linear",
            &oauth.resource,
            "",
            &[],
            &[crate::mcp_client::McpTool {
                name: "list_issues".into(),
                input_schema: serde_json::json!({}),
                ..Default::default()
            }],
            McpAuthMode::Oauth,
            Some(&oauth),
        )
        .unwrap();
    store_mcp_oauth_tokens(
        &vault,
        &conn,
        &McpOauthTokenWrite {
            access_token: "secret-access-123".into(),
            refresh_token: "r".into(),
            client_secret: None,
        },
        None,
        crate::users::UserRole::Member,
    )
    .unwrap();
    fn connect(
        url: &str,
        _: &[String],
        headers: Vec<(String, secrecy::SecretString)>,
        _: u64,
    ) -> Result<crate::mcp_client::McpClient, crate::mcp_client::McpClientError> {
        Ok(
            crate::mcp_client::McpClient::unpinned_with_headers_for_tests(
                &url.replacen("https://", "http://", 1),
                headers,
            ),
        )
    }
    let text = crate::host_tools::stored_mcp_call_with(
        &store,
        Some(&vault),
        &conn,
        "list_issues",
        &prost_types::Struct::default(),
        "alice",
        connect,
        crate::mcp_oauth_refresh::refresh_access_token_unpinned_for_tests,
    )
    .await
    .unwrap();
    assert!(!text.contains("secret-access-123"), "{text}");
    assert!(text.contains("\"n\":1"), "{text}");
    // No fence (that is for a model), no run, no event, no thread.
    assert!(!text.contains("UNTRUSTED"), "{text}");
    let conn = store.connection.lock().unwrap();
    for q in [
        "SELECT COUNT(*) FROM runs",
        "SELECT COUNT(*) FROM workflow_outbox",
        "SELECT COUNT(*) FROM sessions",
    ] {
        let n: i64 = conn.query_row(q, [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "{q}");
    }
}

/// SR-R16, SR-R40: of triggers that arrive together one claims the vendor call inside a floor
/// window; the hour count resets when the window is over an hour old.
#[test]
fn concurrent_triggers_make_one_vendor_call_per_floor_window() {
    let (store, p, _) = setup(&[]);
    let store = std::sync::Arc::new(store);
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (s, id) = (store.clone(), p.pin_id.clone());
            std::thread::spawn(move || s.claim_vendor_call(&id, 1_000_000, 300_000, 120).unwrap())
        })
        .collect();
    let claims: Vec<Claim> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(claims.iter().filter(|c| **c == Claim::Go).count(), 1);
    assert_eq!(claims.iter().filter(|c| **c == Claim::Fresh).count(), 7);
    // Still inside the floor: fresh. Past it: a second call, same hour.
    assert_eq!(
        store
            .claim_vendor_call(&p.pin_id, 1_299_999, 300_000, 120)
            .unwrap(),
        Claim::Fresh
    );
    assert_eq!(
        store
            .claim_vendor_call(&p.pin_id, 1_300_000, 300_000, 120)
            .unwrap(),
        Claim::Go
    );
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    assert_eq!(
        (row.calls_this_hour, row.hour_started_at),
        (2, Some(1_000_000))
    );
    // Over an hour after the window opened: the count starts again at 1.
    assert_eq!(
        store
            .claim_vendor_call(&p.pin_id, 4_700_000, 300_000, 120)
            .unwrap(),
        Claim::Go
    );
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    assert_eq!(
        (row.calls_this_hour, row.hour_started_at),
        (1, Some(4_700_000))
    );
}

/// SR-R17: the cap counts every stored call of the person, and the wait is until the oldest
/// window ends.
#[test]
fn the_hourly_cap_counts_every_stored_call_of_the_person() {
    let (store, p, _) = setup(&[]);
    let other = store
        .insert_pin(&NewPin {
            user_id: LOCAL_USER_ID,
            kind: "tool_card",
            size: WidgetSize::MEDIUM,
            run_id: Some("run-2"),
            call_id: Some("call-2"),
            tool: Some("linear__list_issues"),
            skill: Some(""),
            args_json: Some("{}"),
            space_id: Some("sp_a"),
            ..Default::default()
        })
        .unwrap();
    consent(&store, &other, &mcp_call());
    assert_eq!(
        store.claim_vendor_call(&p.pin_id, 1_000_000, 0, 2).unwrap(),
        Claim::Go
    );
    assert_eq!(
        store
            .claim_vendor_call(&other.pin_id, 1_010_000, 0, 2)
            .unwrap(),
        Claim::Go
    );
    assert_eq!(
        store.claim_vendor_call(&p.pin_id, 1_020_000, 0, 2).unwrap(),
        Claim::Capped {
            retry_after_secs: 3_580
        }
    );
    // A stopped call makes none.
    store.stop_stored_call(&p.pin_id, "tool_not_read").unwrap();
    assert_eq!(
        store.claim_vendor_call(&p.pin_id, 9_000_000, 0, 2).unwrap(),
        Claim::Gone
    );
}

/// SR-R32, SR-R48: a pin shows its stored result and time; a data card is re-shaped and drawn.
#[test]
fn a_pin_shows_its_stored_result_and_a_data_card_is_drawn_again() {
    let (store, p, row) = setup(&[]);
    assert!(stored_view(&store, data_card::TEMPLATE_ID, &row).is_none());
    store
        .store_stored_result(
            &p.pin_id,
            r#"[{"id":"A-1","title":"Fix"}]"#,
            1_700_000_000_123,
        )
        .unwrap();
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    let card = stored_view(&store, data_card::TEMPLATE_ID, &row).unwrap();
    assert_eq!(card.at, 1_700_000_000);
    assert_eq!(card.data["title"], "list_issues");
    assert_eq!(card.data["total"], 1);
    assert_eq!(card.data["rows"][0]["c0"], "A-1");
    assert!(card.page.is_some());
    // A skill card shows the result itself, with no page.
    let skill = stored_view(&store, "", &row).unwrap();
    assert_eq!(skill.data[0]["id"], "A-1");
    assert!(skill.page.is_none());
    // The refresh answer falls back to the pinned card's own data before any stored result.
    let ev = ToolCardEvent {
        tool: "linear__list_issues".into(),
        skill: String::new(),
        jig: String::new(),
        ir: Value::Null,
        data: serde_json::json!({ "old": true }),
        template: data_card::TEMPLATE_ID.into(),
        page: serde_json::json!({ "p": 1 }),
        created_at: 42,
    };
    sql(
        &store,
        "UPDATE pin_stored_calls SET last_ok_at = NULL, last_result_json = NULL WHERE pin_id = ?1",
        &p.pin_id,
    );
    let row = store.get_stored_call(&p.pin_id).unwrap().unwrap();
    let old = answer_view(&store, Some(&ev), &row);
    assert_eq!((old.data["old"].as_bool(), old.at), (Some(true), 42));
    assert!(old.page.is_some());
}

#[test]
fn the_trigger_defaults_to_click_and_refuses_other_words() {
    assert_eq!(parse_trigger(b""), Ok("click"));
    assert_eq!(parse_trigger(b"{}"), Ok("click"));
    assert_eq!(parse_trigger(br#"{"trigger":"open"}"#), Ok("open"));
    assert_eq!(parse_trigger(br#"{"trigger":"timer"}"#), Ok("timer"));
    assert!(parse_trigger(br#"{"trigger":"push"}"#).is_err());
    assert!(parse_trigger(b"nope").is_err());
}
