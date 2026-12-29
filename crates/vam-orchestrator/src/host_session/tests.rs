use super::*;
use crate::mcp_client::McpTool;
use crate::mcp_registry::McpAuthMode;
use crate::secrets::SecretScope;
use crate::users::LOCAL_USER_ID;
use vam_spec::v1::{
    agent_spec::InstructionSource, AgentPermissions, AgentSpec, PermissionDecision, PermissionRule,
    ToolDefault, ToolPermissions,
};

pub(crate) const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/stored-refresh";
pub(crate) const MCP_URL: &str = "https://mcp.example.test/mcp";
pub(crate) const READ_TARGET: &str = "mcp:mcp.example.test/mcp/list_issues";

fn agent(rules: &[(&str, PermissionDecision)]) -> AgentSpec {
    AgentSpec {
        resource_id: Some(ResourceId {
            urn: AGENT.to_string(),
        }),
        display_name: "Stored refresh agent".to_string(),
        description: "test".to_string(),
        role: "assistant".to_string(),
        instruction_source: Some(InstructionSource::SystemInstructions("x".to_string())),
        permissions: Some(AgentPermissions {
            tools: Some(ToolPermissions {
                default: ToolDefault::BySideEffect as i32,
                rules: rules
                    .iter()
                    .map(|(target, decision)| PermissionRule {
                        target: target.to_string(),
                        decision: *decision as i32,
                    })
                    .collect(),
            }),
            ..Default::default()
        }),
        allow_any_playbook: true,
        ..Default::default()
    }
}

/// A store with the local user's own MCP connection `linear` whose `list_issues` the owner set
/// read, and one released agent with `rules`.
pub(crate) fn world(rules: &[(&str, PermissionDecision)]) -> SqliteWorkflowStore {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    store
        .upsert_mcp_connection(
            SecretScope::User,
            LOCAL_USER_ID,
            "linear",
            MCP_URL,
            "",
            &[],
            &[McpTool {
                name: "list_issues".into(),
                input_schema: serde_json::json!({ "type": "object" }),
                ..Default::default()
            }],
            McpAuthMode::Static,
            None,
        )
        .unwrap();
    let mut classes = std::collections::BTreeMap::new();
    classes.insert("list_issues".to_string(), 1);
    store
        .set_mcp_side_effects(SecretScope::User, LOCAL_USER_ID, "linear", &classes)
        .unwrap();
    store
        .publish_agent_draft_with_owner(&agent(rules), LOCAL_USER_ID)
        .unwrap();
    store.release_agent(AGENT, &release()).unwrap();
    store
}

fn release() -> Version {
    Version {
        major: 1,
        ..Default::default()
    }
}

fn check(pin: &str) -> HostCallCheck<'_> {
    HostCallCheck {
        pin_id: pin,
        owner: LOCAL_USER_ID,
        agent_urn: AGENT,
        agent_version: Some(release()),
        connection_id: Some("linear"),
        broker_id: None,
        tool: "list_issues",
        args: None,
    }
}

fn count(store: &SqliteWorkflowStore, sql: &str) -> i64 {
    store
        .connection
        .lock()
        .unwrap()
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}

fn assert_no_rows_left(store: &SqliteWorkflowStore) {
    for sql in [
        "SELECT COUNT(*) FROM sessions",
        "SELECT COUNT(*) FROM runs",
        "SELECT COUNT(*) FROM session_tool_catalog",
        "SELECT COUNT(*) FROM session_tool_targets",
        "SELECT COUNT(*) FROM run_decisions",
        "SELECT COUNT(*) FROM workflow_outbox WHERE run_id LIKE 'urn:vam:run:local.vam.dev/acme/hs-%'",
    ] {
        assert_eq!(count(store, sql), 0, "{sql}");
    }
}

#[test]
fn a_host_session_allows_a_read_tool_the_policy_allows_and_leaves_no_rows() {
    let store = world(&[]);
    assert!(decide(&store, &check("pn_1")).unwrap());
    assert_no_rows_left(&store);
}

#[test]
fn dropped_host_session_takes_its_routes() {
    // TR-R14: `drop_rows_on` deletes from every table with a `run_id` column, so a run's
    // `run_routes` go with it. This guards the schema: the table must keep that column.
    let store = world(&[]);
    let (gone, kept) = (
        "urn:vam:run:local.vam.dev/acme/hs-routes-gone",
        "urn:vam:run:local.vam.dev/acme/hs-routes-kept",
    );
    for run in [gone, kept] {
        store.record_run_route(run, "do").unwrap();
        store.record_run_route(run, "ask").unwrap();
    }
    {
        let conn = store.connection.lock().unwrap();
        super::drop_rows_on(&conn, &[], &[gone.to_string()]).unwrap();
    }
    assert!(store.run_routes(gone).unwrap().is_empty());
    assert_eq!(store.run_routes(kept).unwrap().len(), 2);
}

#[test]
fn a_deny_or_an_ask_is_not_allowed_and_raises_no_approval() {
    for rule in [PermissionDecision::Deny, PermissionDecision::Ask] {
        let store = world(&[(READ_TARGET, rule)]);
        assert!(!decide(&store, &check("pn_1")).unwrap(), "{rule:?}");
        assert_eq!(count(&store, "SELECT COUNT(*) FROM approvals"), 0);
        assert_eq!(count(&store, "SELECT COUNT(*) FROM hitl_pending"), 0);
        assert_no_rows_left(&store);
    }
}

#[test]
fn a_tool_outside_the_agents_catalog_is_not_allowed() {
    let store = world(&[]);
    let mut c = check("pn_1");
    c.tool = "create_issue";
    assert!(!decide(&store, &c).unwrap());
    c.connection_id = None;
    assert!(!decide(&store, &c).unwrap());
    assert_no_rows_left(&store);
}

#[test]
fn host_sessions_are_hidden_from_every_session_list_and_purged_at_start() {
    let store = world(&[]);
    create_session_row(&store, "hs_left", LOCAL_USER_ID).unwrap();
    store
        .create_session("normal", None, "vm-normal", "ws", "default")
        .unwrap();
    let ids = |rows: Vec<crate::session::SessionRecord>| {
        rows.into_iter().map(|r| r.session_id).collect::<Vec<_>>()
    };
    assert_eq!(ids(store.load_all_sessions().unwrap()), vec!["normal"]);
    assert_eq!(
        ids(store.load_sessions_for_owner(LOCAL_USER_ID).unwrap()),
        vec!["normal"]
    );
    assert!(store
        .load_session_for_owner("hs_left", LOCAL_USER_ID)
        .is_err());
    assert!(is_host_session(&store, "hs_left"));
    assert!(!is_host_session(&store, "normal"));

    // A refresh cut short by a stop left a run too: vamd start drops both (SR-R29).
    let c = check("pn_9");
    bind_run(
        &store,
        &c,
        "hs_left",
        "urn:vam:run:local.vam.dev/acme/hs-left",
    )
    .unwrap();
    let cids = vam_core::CidAllocator::default();
    crate::reconcile::run_startup_reconciliation(&store, &cids, Some(vec![]), None, None).unwrap();
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM sessions WHERE vm_id LIKE 'host:%'"
        ),
        0
    );
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM runs WHERE source LIKE 'pin_stored_call:%'"
        ),
        0
    );
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM sessions WHERE session_id = 'normal'"
        ),
        1
    );
}

#[test]
fn guest_paths_refuse_a_host_session_for_every_tool() {
    let store = world(&[]);
    create_session_row(&store, "hs_guest", LOCAL_USER_ID).unwrap();
    store
        .create_session("normal", None, "vm-normal", "ws", "default")
        .unwrap();
    for tool in ["read_file", "linear__list_issues", "anything"] {
        assert!(crate::brokers::app_session_refuses(
            &store, "hs_guest", tool
        ));
        assert!(!crate::brokers::app_session_refuses(&store, "normal", tool));
    }
}
