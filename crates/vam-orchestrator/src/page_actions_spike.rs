//! Pages lane 6, phase 6a: no-session policy spike.
//!
//! Spec: `spec/features/page-actions/1-policy-spike.md` (PS-R1 to PS-R11). Test-only and never
//! merged: it answers two questions and ships nothing.
//!
//! 1. Host session: can vamd give a policy decision for one read MCP tool and one read broker
//!    export with no VM, no workspace and no session start? The spike writes the rows a session
//!    start writes (`manager.rs` catalog seed, `brokers.rs` security context) for a session row
//!    that names no VM and no workspace, and compares every decision with a normal session.
//! 2. Host-started intent: can vamd send a call of its own through a live session's
//!    `handle_tool_intent_request`, get AUTHORIZED or SUSPENDED as a guest call does, and run
//!    the host tool in process with the token?
//!
//! Nothing here changes a decision an existing session gets: every production function is
//! called as is.

use std::sync::Arc;
use std::time::{Duration, Instant};

use prost_types::Struct;
use vam_inference::SessionBudget;
use vam_security::PolicyMode;
use vam_spec::v1::tool_intent_response::Disposition;
use vam_spec::v1::{
    agent_spec::InstructionSource, AgentPermissions, AgentSpec, CapabilityManifest,
    ExecuteHostToolRequest, ExecutionLease, PermissionDecision, PermissionRule, RegisterRequest,
    ResourceId, ResourceRef, RunSpec, ToolDefault, ToolExport, ToolIntentRequest,
    ToolIntentResponse, ToolPermissions, Version,
};

use crate::host_tools::HostToolRegistry;
use crate::hsp::{HspClient, HspEndpoint};
use crate::hsp_registry::HspRegistry;
use crate::mcp_client::{McpTool, McpToolAnnotations};
use crate::mcp_registry::McpAuthMode;
use crate::secrets::SecretScope;
use crate::security::SessionSecurityContext;
use crate::users::LOCAL_USER_ID;
use crate::workflow::SqliteWorkflowStore;

const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/page-actions-spike";
const MCP_CONNECTION: &str = "tracker";
const MCP_URL: &str = "https://mcp.tracker.example/mcp";
const MCP_READ: &str = "list_issues";
const MCP_WRITE: &str = "create_issue";
/// Guest name of the read MCP tool (`plan_mcp_tools`: `<connection>__<tool>`).
const MCP_READ_GUEST: &str = "tracker__list_issues";
const MCP_READ_TARGET: &str = "mcp:mcp.tracker.example/mcp/list_issues";
const BROKER: &str = "echo";
const BROKER_EXPORT: &str = "echo.ping";
const BROKER_TARGET: &str = "builtin:echo.ping";

// ---------------------------------------------------------------------------------------------
// World: one store with an approved read broker, an MCP connection with an owner-confirmed
// read tool, and one released agent with `permissions`.
// ---------------------------------------------------------------------------------------------

struct World {
    store: SqliteWorkflowStore,
    dir: tempfile::TempDir,
    _echo: Option<tokio::task::JoinHandle<()>>,
}

fn rid(urn: &str) -> ResourceId {
    ResourceId {
        urn: urn.to_string(),
    }
}

fn release() -> Version {
    Version {
        major: 1,
        ..Default::default()
    }
}

fn agent(rules: &[(&str, PermissionDecision)]) -> AgentSpec {
    AgentSpec {
        resource_id: Some(rid(AGENT)),
        display_name: "Page actions spike agent".to_string(),
        description: "spike".to_string(),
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

fn broker_manifest() -> CapabilityManifest {
    CapabilityManifest {
        broker_id: BROKER.to_string(),
        trust_tier: 2,
        secret_bindings: vec![],
        egress_domains: vec![],
        hooks: vec![],
        tools: vec![ToolExport {
            tool_name: BROKER_EXPORT.to_string(),
            side_effect: vam_spec::v1::SideEffectClass::ReadOnly as i32,
            required_secrets: vec![],
            destination_policy: Default::default(),
            effect: None,
        }],
        depends_on: vec![],
        // Not web-labelled: `invoke_admitted` refuses web brokers.
        labels: Default::default(),
        identity_requirement: None,
        run_request_permission: None,
        notification_channel: None,
    }
}

fn mcp_tools() -> Vec<McpTool> {
    vec![
        McpTool {
            name: MCP_READ.to_string(),
            description: Some("List issues".to_string()),
            input_schema: serde_json::json!({ "type": "object" }),
            annotations: Some(McpToolAnnotations {
                read_only_hint: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        },
        McpTool {
            name: MCP_WRITE.to_string(),
            description: Some("Create an issue".to_string()),
            input_schema: serde_json::json!({ "type": "object" }),
            ..Default::default()
        },
    ]
}

async fn world(rules: &[(&str, PermissionDecision)]) -> World {
    let store = SqliteWorkflowStore::in_memory().expect("store");
    let dir = tempfile::tempdir().expect("tempdir");

    // Read broker export: approved, enabled, registered (its tools join the hosted overlay).
    let manifest = broker_manifest();
    store
        .upsert_hsp_broker_approval(&manifest)
        .expect("approve broker");
    let sock = dir.path().join("echo.sock");
    let (_path, handle) = crate::hsp_echo::spawn_echo_unix(sock.clone()).expect("echo broker");
    let mut client =
        HspClient::connect_with_timeout(HspEndpoint::Unix(sock), Duration::from_secs(2))
            .await
            .expect("connect echo");
    HspRegistry::new(&store)
        .register_admitted(
            &mut client,
            RegisterRequest {
                broker_id: BROKER.to_string(),
                broker_version: "spike".to_string(),
                manifest: Some(manifest),
            },
        )
        .await
        .expect("register echo");

    // Read MCP tool: the vendor marks it `readOnlyHint`, the connection owner confirms it.
    store
        .upsert_mcp_connection(
            SecretScope::User,
            LOCAL_USER_ID,
            MCP_CONNECTION,
            MCP_URL,
            "",
            &[],
            &mcp_tools(),
            McpAuthMode::Static,
            None,
        )
        .expect("mcp connection");
    let conn = store
        .accept_read_only_hints(SecretScope::User, LOCAL_USER_ID, MCP_CONNECTION)
        .expect("owner confirms read-only");
    assert_eq!(
        crate::mcp_registry::mcp_tool_side_effect(&conn, MCP_READ),
        1,
        "owner-confirmed readOnlyHint lowers the tool to class 1"
    );

    store
        .publish_agent_draft_with_owner(&agent(rules), LOCAL_USER_ID)
        .expect("agent draft");
    store.release_agent(AGENT, &release()).expect("release");
    World {
        store,
        dir,
        _echo: Some(handle),
    }
}

/// The run a session is bound to. A host session needs one too (see the results note).
fn run_urn(session_id: &str) -> String {
    format!("urn:vam:run:local.vam.dev/acme/{session_id}")
}

fn lease(session_id: &str) -> ExecutionLease {
    ExecutionLease {
        run_id: Some(rid(&run_urn(session_id))),
        step_id: "step-1".to_string(),
        attempt_id: Some(rid(&format!(
            "urn:vam:attempt:local.vam.dev/acme/{session_id}"
        ))),
        lease_id: Some(rid(&format!(
            "urn:vam:lease:local.vam.dev/acme/{session_id}"
        ))),
        lifecycle_generation: 1,
        fencing_token: vec![1],
        expires_at: Some(prost_types::Timestamp {
            seconds: 4_102_444_800,
            nanos: 0,
        }),
        idempotency_key: format!("idem-{session_id}"),
    }
}

fn bind_run(store: &SqliteWorkflowStore, session_id: &str) {
    let spec = RunSpec {
        run_id: Some(rid(&run_urn(session_id))),
        agent_ref: Some(ResourceRef {
            resource_id: Some(rid(AGENT)),
            version: Some(release()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).expect("json");
    store
        .persist_run_spec_with_owner(
            &run_urn(session_id),
            &json,
            Some(session_id),
            AGENT,
            None,
            "User::\"local\"",
            LOCAL_USER_ID,
        )
        .expect("run");
    store.issue_lease(&lease(session_id)).expect("lease");
}

// ---------------------------------------------------------------------------------------------
// Session start, as production writes it. `seed_catalog` follows `manager.rs:1352-1484`;
// `security_context` follows `brokers.rs:618-688`. The only difference between a normal
// session and a host session is the session row: a host session names no VM and no workspace,
// and its skills folder is a scratch folder nobody mounts.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Normal,
    Host,
}

fn create_session_row(store: &SqliteWorkflowStore, session_id: &str, kind: Kind) {
    let (vm, ws) = match kind {
        Kind::Normal => (format!("vm-{session_id}"), format!("ws-{session_id}")),
        // No VM, no workspace: nothing will boot or mount for this row. `vm_id` is
        // `NOT NULL UNIQUE` (`session.rs:1031`), so a host session needs a placeholder.
        Kind::Host => (format!("host:{session_id}"), String::new()),
    };
    store
        .create_session(session_id, None, &vm, &ws, "storage-default")
        .expect("session row");
}

/// Builtins + hosted broker overlay + the MCP plan, recorded with targets, as session start does.
fn seed_catalog(store: &SqliteWorkflowStore, session_id: &str, skills_dir: &std::path::Path) {
    let owner = store
        .session_secret_principal(session_id)
        .unwrap_or_else(|_| LOCAL_USER_ID.to_string());
    let web_enabled = crate::web_admission::session_web_enabled(store, session_id, None);
    crate::hsp_store::seed_hsp_skills(skills_dir, store, web_enabled).expect("hsp skills");
    let mcp_plan = crate::mcp_registry::seed_mcp_skills(skills_dir, store, session_id, &owner)
        .expect("mcp plan");
    let mut builtins = crate::session::builtin_tool_catalog();
    builtins.extend(crate::outbox::catalog_entries());
    builtins.push(crate::memory_tool::catalog_entry());
    let skills: Vec<_> = crate::session::parse_skills_catalog(skills_dir)
        .into_iter()
        .filter(|entry| !entry.entrypoint.starts_with("hosted:"))
        .collect();
    let hosted = store
        .list_hsp_catalog_entries(web_enabled)
        .expect("hosted overlay");
    let catalog = crate::session::merge_tool_catalog(builtins, skills, hosted).expect("merge");
    store
        .record_tool_catalog(session_id, &catalog)
        .expect("record catalog");
    crate::session_targets::assemble_session_targets(store, session_id, &catalog, &mcp_plan)
        .expect("assemble targets");
}

fn security_context(store: &SqliteWorkflowStore, session_id: &str) -> SessionSecurityContext {
    // A session bound to a run resolves its identity from the run row; the workspace id is
    // read only for a session with no run (`manager.rs:308-323`). Empty here on purpose.
    let identity =
        crate::manager::resolve_session_identity(store, session_id, "").expect("identity");
    let agent_urn = identity.principal_urn().to_string();
    let resolved =
        crate::security::resolve_session_policy(store, session_id, identity.as_resolved())
            .expect("policy");
    let mut budget = SessionBudget::new(Some(vam_spec::v1::Cost {
        currency: "USD".to_string(),
        micro_amount: 500_000,
    }));
    let owner = store.session_owner_user_id(session_id).unwrap_or_default();
    if !owner.is_empty() {
        budget = budget.with_user_id(owner);
    }
    let budget = Arc::new(budget);
    store.register_session_budget(session_id, budget.clone());
    // Production derives this from the installed node keys (`signing::session_signing_key`);
    // tests derive it from ephemeral keys so no global state is touched.
    let key = crate::signing::NodeKeys::ephemeral().session_signing_key(session_id);
    let mut ctx = SessionSecurityContext::new(
        session_id.to_string(),
        agent_urn,
        &resolved.cedar,
        PolicyMode::Enforce,
        1,
        key,
        None,
        budget,
    )
    .expect("security context")
    .with_policy_mode(resolved.mode);
    if let Some(gate) = crate::brokers::app_limit_for_session(store, session_id).expect("limit") {
        ctx = ctx.with_app_limit(gate);
    }
    ctx
}

/// Every write a session start makes before the VM boots, for a session of `kind`.
fn start(world: &World, session_id: &str, kind: Kind) -> SessionSecurityContext {
    create_session_row(&world.store, session_id, kind);
    bind_run(&world.store, session_id);
    let skills_dir = world.dir.path().join(format!("skills-{session_id}"));
    seed_catalog(&world.store, session_id, &skills_dir);
    security_context(&world.store, session_id)
}

// ---------------------------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------------------------

/// The intent vamd would send for `tool`: the catalog's own digest stands in for the script
/// digest the guest presents, and the run's lease for the guest's lease.
fn intent(
    store: &SqliteWorkflowStore,
    session_id: &str,
    tool: &str,
    args: Option<Struct>,
) -> ToolIntentRequest {
    let entry = store
        .get_tool(session_id, tool)
        .expect("catalog read")
        .unwrap_or_else(|| panic!("{tool} is in the catalog of {session_id}"));
    ToolIntentRequest {
        lease: Some(lease(session_id)),
        tool_name: tool.to_string(),
        arguments: args,
        arguments_digest: None,
        script_digest: (!entry.digest.is_empty()).then(|| vam_spec::v1::Digest {
            algorithm: 1,
            hex_hash: entry.digest.clone(),
        }),
        call_id: String::new(),
    }
}

fn ping_args(message: &str) -> Struct {
    let mut args = Struct::default();
    args.fields.insert(
        "message".to_string(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(message.to_string())),
        },
    );
    args
}

/// What a decision is made of, without ids and times.
#[derive(Debug, PartialEq, Eq)]
struct Decision {
    disposition: i32,
    token: bool,
    approval: bool,
    row: Option<(String, String, String, String, String, i64)>,
}

fn last_row(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Option<(String, String, String, String, String, i64)> {
    use rusqlite::OptionalExtension;
    store
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT tool_name, target, disposition, decided_by, deciding_scope, side_effect
             FROM run_decisions WHERE session_id = ?1 ORDER BY seq DESC LIMIT 1",
            [session_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .unwrap()
}

fn decide(
    world: &World,
    ctx: &SessionSecurityContext,
    session_id: &str,
    tool: &str,
) -> (Decision, ToolIntentResponse) {
    let response =
        ctx.handle_tool_intent_request(&world.store, intent(&world.store, session_id, tool, None));
    let decision = Decision {
        disposition: response.disposition,
        token: response.capability_token.is_some(),
        approval: response.approval_request_id.is_some(),
        row: last_row(&world.store, session_id),
    };
    (decision, response)
}

fn median_and_max(mut samples: Vec<Duration>) -> (Duration, Duration) {
    samples.sort();
    (samples[samples.len() / 2], *samples.last().unwrap())
}

// ---------------------------------------------------------------------------------------------
// Question 1: host session
// ---------------------------------------------------------------------------------------------

/// PS-R1: the catalog and targets of a host session are written with no session start, no
/// materializing, no workspace and no VM.
#[tokio::test]
async fn ps_host_session_catalog_without_vm() {
    let world = world(&[]).await;
    let session = "host-catalog";
    let _ctx = start(&world, session, Kind::Host);

    let row = world.store.load_session(session).expect("row");
    assert!(row.vm_id.starts_with("host:"), "{row:?}");
    assert!(row.workspace_id.is_empty(), "{row:?}");
    assert!(row.vmm_pid.is_none() && row.guest_cid.is_none(), "{row:?}");

    for tool in [MCP_READ_GUEST, BROKER_EXPORT] {
        assert!(
            world.store.get_tool(session, tool).unwrap().is_some(),
            "{tool} is in the host session's catalog"
        );
    }
    let targets = world.store.list_session_tool_targets(session).unwrap();
    let target_of = |name: &str| {
        targets
            .iter()
            .find(|t| t.tool_name == name)
            .map(|t| (t.target.to_string(), t.side_effect))
    };
    assert_eq!(target_of(MCP_READ_GUEST), Some((MCP_READ_TARGET.into(), 1)));
    assert_eq!(target_of(BROKER_EXPORT), Some((BROKER_TARGET.into(), 1)));
}

/// PS-R3: a read MCP tool the policy allows gets the same decision in a host session.
#[tokio::test]
async fn ps_host_session_read_mcp_decision() {
    let world = world(&[]).await;
    let normal = start(&world, "normal-mcp", Kind::Normal);
    let host = start(&world, "host-mcp", Kind::Host);
    let (want, _) = decide(&world, &normal, "normal-mcp", MCP_READ_GUEST);
    let (got, _) = decide(&world, &host, "host-mcp", MCP_READ_GUEST);
    assert_eq!(want.disposition, Disposition::Authorized as i32, "{want:?}");
    assert!(want.token);
    assert_eq!(got, want);
}

/// PS-R4: a read broker export the policy allows gets the same decision in a host session.
#[tokio::test]
async fn ps_host_session_read_broker_decision() {
    let world = world(&[]).await;
    let normal = start(&world, "normal-broker", Kind::Normal);
    let host = start(&world, "host-broker", Kind::Host);
    let (want, _) = decide(&world, &normal, "normal-broker", BROKER_EXPORT);
    let (got, _) = decide(&world, &host, "host-broker", BROKER_EXPORT);
    assert_eq!(want.disposition, Disposition::Authorized as i32, "{want:?}");
    assert!(want.token);
    assert_eq!(got, want);
}

/// PS-R5: a deny or an ask in the agent's policy is kept in a host session, never allow.
#[tokio::test]
async fn ps_host_session_deny_and_ask_kept() {
    for (decision, want) in [
        (PermissionDecision::Deny, Disposition::Denied),
        (PermissionDecision::Ask, Disposition::Suspended),
    ] {
        for (target, tool) in [
            (MCP_READ_TARGET, MCP_READ_GUEST),
            (BROKER_TARGET, BROKER_EXPORT),
        ] {
            let world = world(&[(target, decision)]).await;
            let normal = start(&world, "normal-rule", Kind::Normal);
            let host = start(&world, "host-rule", Kind::Host);
            let (n, _) = decide(&world, &normal, "normal-rule", tool);
            let (h, _) = decide(&world, &host, "host-rule", tool);
            assert_eq!(n.disposition, want as i32, "{decision:?} {tool}: {n:?}");
            assert!(
                !h.token,
                "{decision:?} {tool}: no token from a host session"
            );
            assert_eq!(h, n, "{decision:?} {tool}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Question 2: host-started intent through a live session
// ---------------------------------------------------------------------------------------------

/// PS-R6: vamd sends its own call, for the session owner, through the live session's intent
/// path; it is AUTHORIZED with a token, and the host tool runs in process with that token.
#[tokio::test]
async fn ps_live_session_host_started_intent_authorized() {
    let world = world(&[]).await;
    let session = "live-authorized";
    let ctx = start(&world, session, Kind::Normal);
    assert_eq!(
        world.store.session_owner_user_id(session).unwrap(),
        LOCAL_USER_ID,
        "the call is made for the session owner"
    );
    let args = ping_args("from-the-page");
    let response = ctx.handle_tool_intent_request(
        &world.store,
        intent(&world.store, session, BROKER_EXPORT, Some(args.clone())),
    );
    assert_eq!(
        response.disposition,
        Disposition::Authorized as i32,
        "{response:?}"
    );
    let token = response.capability_token.expect("capability token");

    let registry = HostToolRegistry::with_test_adapters();
    let skills_dir = world.dir.path().join(format!("skills-{session}"));
    let result = ctx
        .handle_execute_host_tool(
            &world.store,
            None,
            &registry,
            &skills_dir,
            ExecuteHostToolRequest {
                lease: Some(lease(session)),
                tool_name: BROKER_EXPORT.to_string(),
                arguments: Some(args),
                capability_token: Some(token),
                call_id: String::new(),
            },
        )
        .await;
    assert!(result.error.is_none(), "{:?}", result.error);
    assert!(
        result.text_result.contains("from-the-page"),
        "{}",
        result.text_result
    );
}

/// PS-R7: when the policy asks, the host-started call is SUSPENDED and raises a normal
/// approval request.
#[tokio::test]
async fn ps_live_session_host_started_intent_suspended() {
    let world = world(&[(BROKER_TARGET, PermissionDecision::Ask)]).await;
    let session = "live-suspended";
    let ctx = start(&world, session, Kind::Normal);
    let response = ctx.handle_tool_intent_request(
        &world.store,
        intent(&world.store, session, BROKER_EXPORT, Some(ping_args("ask"))),
    );
    assert_eq!(
        response.disposition,
        Disposition::Suspended as i32,
        "{response:?}"
    );
    assert!(response.capability_token.is_none());
    let request_id = response.approval_request_id.expect("approval request");
    let pending: i64 = world
        .store
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM hitl_pending WHERE request_id = ?1",
            [&request_id.urn],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pending, 1, "a normal approval request is pending");
}

/// PS-R8: the host-started call leaves the same decision row a guest call leaves.
#[tokio::test]
async fn ps_live_session_host_started_decision_row() {
    let world = world(&[]).await;
    let session = "live-row";
    let ctx = start(&world, session, Kind::Normal);
    let (decision, _) = decide(&world, &ctx, session, BROKER_EXPORT);
    let row = decision.row.expect("decision row");
    assert_eq!(
        row,
        (
            BROKER_EXPORT.to_string(),
            BROKER_TARGET.to_string(),
            "allowed".to_string(),
            row.3.clone(),
            row.4.clone(),
            1
        ),
        "{row:?}"
    );
    // The same row a guest-shaped call in a second live session leaves.
    let other = start(&world, "live-row-guest", Kind::Normal);
    let (guest, _) = decide(&world, &other, "live-row-guest", BROKER_EXPORT);
    assert_eq!(guest.row.as_ref(), Some(&row));
}

// ---------------------------------------------------------------------------------------------
// PS-R9: timings. Ignored by default; run with
// `cargo test -p vam-orchestrator --lib page_actions_spike -- --ignored --nocapture`.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
#[ignore = "spike timing (PS-R9); prints a table"]
async fn ps_timing() {
    const RUNS: usize = 25;
    let world = world(&[]).await;
    let mut setup = Vec::new();
    let mut mcp = Vec::new();
    let mut broker = Vec::new();
    let mut live = Vec::new();
    for i in 0..RUNS {
        let session = format!("host-t{i}");
        let t = Instant::now();
        let ctx = start(&world, &session, Kind::Host);
        setup.push(t.elapsed());

        let t = Instant::now();
        let (d, _) = decide(&world, &ctx, &session, MCP_READ_GUEST);
        mcp.push(t.elapsed());
        assert_eq!(d.disposition, Disposition::Authorized as i32);

        let t = Instant::now();
        let (d, _) = decide(&world, &ctx, &session, BROKER_EXPORT);
        broker.push(t.elapsed());
        assert_eq!(d.disposition, Disposition::Authorized as i32);
    }
    let session = "live-t";
    let ctx = start(&world, session, Kind::Normal);
    let registry = HostToolRegistry::with_test_adapters();
    let skills_dir = world.dir.path().join(format!("skills-{session}"));
    for i in 0..RUNS {
        let args = ping_args(&format!("t{i}"));
        let t = Instant::now();
        let response = ctx.handle_tool_intent_request(
            &world.store,
            intent(&world.store, session, BROKER_EXPORT, Some(args.clone())),
        );
        let token = response.capability_token.expect("token");
        let result = ctx
            .handle_execute_host_tool(
                &world.store,
                None,
                &registry,
                &skills_dir,
                ExecuteHostToolRequest {
                    lease: Some(lease(session)),
                    tool_name: BROKER_EXPORT.to_string(),
                    arguments: Some(args),
                    capability_token: Some(token),
                    call_id: String::new(),
                },
            )
            .await;
        live.push(t.elapsed());
        assert!(result.error.is_none(), "{:?}", result.error);
    }
    println!("| measure ({RUNS} runs) | median | slowest |");
    println!("|---|---|---|");
    for (name, samples) in [
        (
            "host session setup (row, run, catalog, targets, policy)",
            setup,
        ),
        ("host session decision, read MCP tool", mcp),
        ("host session decision, read broker export", broker),
        (
            "host-started intent + in-process run (live session, echo broker)",
            live,
        ),
    ] {
        let (median, max) = median_and_max(samples);
        println!("| {name} | {median:.2?} | {max:.2?} |");
    }
}
