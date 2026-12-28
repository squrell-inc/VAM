use super::*;
use crate::mcp_registry::McpOauthMetadata;
use crate::pins::NewPin;
use serde_json::json;
use vam_spec::widget_size::WidgetSize;

fn store() -> SqliteWorkflowStore {
    SqliteWorkflowStore::in_memory().unwrap()
}

fn card_pin(s: &SqliteWorkflowStore, tool: &str, args: Option<&str>) -> PinRow {
    s.insert_pin(&NewPin {
        user_id: "local",
        kind: "tool_card",
        size: WidgetSize::MEDIUM,
        run_id: Some("run-1"),
        call_id: Some("call-1"),
        tool: Some(tool),
        skill: Some(""),
        args_json: args,
        space_id: Some("sp_a"),
        ..Default::default()
    })
    .unwrap()
}

fn page_pin(s: &SqliteWorkflowStore) -> PinRow {
    s.insert_pin(&NewPin {
        user_id: "local",
        kind: "inbox",
        size: WidgetSize::SMALL,
        ..Default::default()
    })
    .unwrap()
}

fn mcp_call() -> HostCall {
    HostCall {
        source: SOURCE_MCP,
        connection_id: Some("linear".into()),
        broker_id: None,
        vendor_tool: "list_issues".into(),
    }
}

fn put(s: &SqliteWorkflowStore, pin: &PinRow, timer: Option<i64>) -> StoredCallRow {
    s.put_stored_call(&NewStoredCall {
        pin_id: &pin.pin_id,
        user_id: "local",
        agent_urn: "urn:vam:agent:x",
        call: &mcp_call(),
        args_json: pin.args_json.as_deref().unwrap_or("{}"),
        timer_minutes: timer,
    })
    .unwrap()
}

#[test]
fn startup_creates_pin_stored_calls_keyed_by_pin() {
    let s = store();
    let conn = s.connection.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT name, pk FROM pragma_table_info('pin_stored_calls')")
        .unwrap();
    let cols: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|c| c.unwrap())
        .collect();
    for want in [
        "pin_id",
        "user_id",
        "agent_urn",
        "source",
        "connection_id",
        "broker_id",
        "tool",
        "args_json",
        "args_digest",
        "timer_minutes",
        "state",
        "stopped_reason",
        "consented_at",
        "last_call_at",
        "last_ok_at",
        "last_result_json",
        "calls_this_hour",
        "hour_started_at",
    ] {
        assert!(cols.iter().any(|c| c.0 == want), "missing {want}");
    }
    assert_eq!(cols.iter().find(|c| c.0 == "pin_id").unwrap().1, 1);
    // Runs twice.
    initialize_schema(&conn).unwrap();
}

#[test]
fn a_put_stores_the_call_with_its_digest_and_a_second_put_keeps_the_last_result() {
    let s = store();
    let pin = card_pin(&s, "linear__list_issues", Some(r#"{"limit":5}"#));
    let row = put(&s, &pin, Some(10));
    assert_eq!(row.state, STATE_ACTIVE);
    assert_eq!(row.source, "mcp");
    assert_eq!(row.tool, "list_issues");
    assert_eq!(row.args_digest, args_digest(r#"{"limit":5}"#));
    assert_eq!(row.args_digest.len(), 64);
    assert!(row.consented_at > 0);
    {
        let conn = s.connection.lock().unwrap();
        conn.execute(
            "UPDATE pin_stored_calls SET state='stopped', stopped_reason='tool_not_read',
                last_result_json='{}', last_ok_at=5000 WHERE pin_id=?1",
            [&pin.pin_id],
        )
        .unwrap();
    }
    let again = put(&s, &pin, None);
    assert_eq!(
        (again.state.as_str(), again.stopped_reason),
        ("active", None)
    );
    assert_eq!(again.last_result_json.as_deref(), Some("{}"));
    assert_eq!(again.timer_minutes, None);
    assert!(s.delete_stored_call(&pin.pin_id).unwrap());
    assert!(!s.delete_stored_call(&pin.pin_id).unwrap());
}

#[test]
fn the_stored_call_follows_the_pin_delete() {
    let s = store();
    let pin = card_pin(&s, "linear__list_issues", Some("{}"));
    put(&s, &pin, None);
    // Another user's delete leaves it.
    assert!(!s.delete_pin("other", &pin.pin_id).unwrap());
    assert!(s.get_stored_call(&pin.pin_id).unwrap().is_some());
    assert!(s.delete_pin("local", &pin.pin_id).unwrap());
    assert!(s.get_stored_call(&pin.pin_id).unwrap().is_none());
}

#[test]
fn the_stored_call_follows_a_space_delete() {
    let s = store();
    let pin = card_pin(&s, "linear__list_issues", Some("{}"));
    put(&s, &pin, None);
    {
        let conn = s.connection.lock().unwrap();
        crate::pins::delete_tool_cards_of_space(&conn, "sp_a").unwrap();
    }
    assert!(s.get_stored_call(&pin.pin_id).unwrap().is_none());
    assert!(s.get_pin("local", &pin.pin_id).unwrap().is_none());
}

fn save(
    s: &SqliteWorkflowStore,
    scope: SecretScope,
    owner: &str,
    class: Option<i32>,
    reauth: bool,
) {
    use crate::mcp_client::McpTool;
    use crate::mcp_registry::{McpAuthMode, McpOauthRegistrationMethod};
    let tool = McpTool {
        name: "list_issues".into(),
        input_schema: json!({ "type": "object" }),
        ..Default::default()
    };
    let oauth = reauth.then(|| McpOauthMetadata {
        resource: "https://mcp.example/mcp".into(),
        authorization_server: "https://mcp.example".into(),
        token_endpoint: "https://mcp.example/token".into(),
        revocation_endpoint: None,
        client_id: "c".into(),
        registration_method: McpOauthRegistrationMethod::Dcr,
        scopes: vec![],
        expires_at: None,
        status: McpOauthStatus::NeedsReauth,
        last_refresh_at: None,
        last_refresh_error: None,
    });
    let mode = if reauth {
        McpAuthMode::Oauth
    } else {
        McpAuthMode::Static
    };
    s.upsert_mcp_connection(
        scope,
        owner,
        "linear",
        "https://mcp.example/mcp",
        "",
        &[],
        &[tool],
        mode,
        oauth.as_ref(),
    )
    .unwrap();
    if let Some(class) = class {
        let mut m = std::collections::BTreeMap::new();
        m.insert("list_issues".to_string(), class);
        s.set_mcp_side_effects(scope, owner, "linear", &m).unwrap();
    }
}

#[test]
fn a_pin_with_no_tool_call_is_refused_first() {
    let s = store();
    let inbox = page_pin(&s);
    assert_eq!(
        resolve_host_call(&s, &inbox, "local").unwrap_err().0,
        Refusal::NoToolCall
    );
    let no_args = card_pin(&s, "linear__list_issues", None);
    assert_eq!(
        resolve_host_call(&s, &no_args, "local").unwrap_err().0,
        Refusal::NoToolCall
    );
    let answer = answer_json(&s, &inbox, "local").unwrap();
    assert_eq!(answer["state"], "not_eligible");
    assert_eq!(answer["reason"], "no_tool_call");
}

#[test]
fn a_tool_that_is_no_host_tool_is_refused_second() {
    let s = store();
    let pin = card_pin(&s, "mail_list", Some("{}"));
    assert_eq!(
        resolve_host_call(&s, &pin, "local").unwrap_err().0,
        Refusal::NotHostTool
    );
}

#[test]
fn the_refusals_come_in_the_order_the_put_checks_them() {
    let s = store();
    let pin = card_pin(&s, "linear__list_issues", Some("{}"));
    // Org connection: not the caller's.
    save(&s, SecretScope::Org, "", Some(1), false);
    let (why, call) = resolve_host_call(&s, &pin, "local").unwrap_err();
    assert_eq!(why, Refusal::ConnectionNotYours);
    assert_eq!(call.unwrap().vendor_tool, "list_issues");
    let answer = answer_json(&s, &pin, "local").unwrap();
    assert_eq!(answer["reason"], "connection_not_yours");
    assert_eq!(answer["tool_label"], "list_issues");
    assert_eq!(answer["connection_label"], "linear");
}

#[test]
fn a_connection_that_needs_sign_in_is_refused_before_the_class_is_judged() {
    let s = store();
    let pin = card_pin(&s, "linear__list_issues", Some("{}"));
    save(&s, SecretScope::User, "local", None, true);
    assert_eq!(
        resolve_host_call(&s, &pin, "local").unwrap_err().0,
        Refusal::NeedsReauth
    );
}

#[test]
fn a_tool_not_owner_confirmed_read_is_refused_last_and_a_read_one_is_eligible() {
    let s = store();
    let pin = card_pin(&s, "linear__list_issues", Some("{}"));
    save(&s, SecretScope::User, "local", None, false);
    assert_eq!(
        resolve_host_call(&s, &pin, "local").unwrap_err().0,
        Refusal::NotReadOnly
    );
    save(&s, SecretScope::User, "local", Some(1), false);
    let call = resolve_host_call(&s, &pin, "local").unwrap();
    assert_eq!(call.source, "mcp");
    let answer = answer_json(&s, &pin, "local").unwrap();
    assert_eq!(answer["state"], "eligible");
    assert_eq!(answer["floor_minutes"], floor_minutes());
    // After the PUT the state is active and shows the stored tool.
    put(&s, &pin, Some(15));
    let answer = answer_json(&s, &pin, "local").unwrap();
    assert_eq!(answer["state"], "active");
    assert_eq!(answer["timer_minutes"], 15);
}

#[test]
fn a_stopped_row_answers_stopped_with_its_reason() {
    let s = store();
    let pin = card_pin(&s, "linear__list_issues", Some("{}"));
    put(&s, &pin, None);
    {
        let conn = s.connection.lock().unwrap();
        conn.execute(
            "UPDATE pin_stored_calls SET state='stopped', stopped_reason='tool_not_read'",
            [],
        )
        .unwrap();
    }
    let answer = answer_json(&s, &pin, "local").unwrap();
    assert_eq!(answer["state"], "stopped");
    assert_eq!(answer["reason"], "tool_not_read");
}

#[test]
fn the_floor_is_the_node_setting_in_whole_minutes() {
    assert_eq!(DEFAULT_FLOOR_SECS.div_ceil(60), 5);
}

#[test]
fn the_stored_call_follows_a_page_delete() {
    let s = store();
    let pin = s
        .insert_pin(&NewPin {
            user_id: "local",
            kind: "page",
            size: WidgetSize::MEDIUM,
            page_id: Some("pg_x"),
            ..Default::default()
        })
        .unwrap();
    put(&s, &pin, None);
    {
        let conn = s.connection.lock().unwrap();
        crate::pins::delete_rows_of_page(&conn, "pg_x").unwrap();
    }
    assert!(s.get_stored_call(&pin.pin_id).unwrap().is_none());
}
