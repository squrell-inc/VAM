use std::process::Command;

use clap::Parser;
use httpmock::Method::PUT;
use httpmock::MockServer;
use vam_cli::client::Client;
use vam_cli::config::ResolvedConfig;

/// `vam_cli::output` keeps `--json` mode in a process-wide flag, and the
/// `--json` tests switch it on. Every test holds this lock and starts from
/// human mode, so one test's flag never changes another test's output path.
static PROCESS_STATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn node_status_sends_bearer_token() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/node")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"status":{"nodeId":"local","ready":true}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let body = client.get("/v1/node").await.unwrap();
        assert!(body.contains("nodeId"));
    });

    mock.assert();
}

#[test]
fn secrets_set_sends_auth_and_idempotency_without_logging_secret() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(PUT)
            .path("/v1/secrets")
            .header("authorization", "Bearer vam_sk_test")
            .header_exists("Idempotency-Key");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"secret":{"bindingId":"openai/api-key","fingerprint":"abc12345","kind":1}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let req = vam_spec::v1::PutHostSecretRequest {
            binding_id: "openai/api-key".into(),
            value: "sk-live-secret".into(),
            kind: 1,
            ..Default::default()
        };
        let body = client
            .put_json("/v1/secrets", "vam.v1.PutHostSecretRequest", &req, None)
            .await
            .unwrap();
        assert!(!body.contains("sk-live-secret"));
        assert!(body.contains("fingerprint"));
    });

    mock.assert();
}

#[test]
fn run_start_409_body_surfaces_message() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .header("authorization", "Bearer vam_sk_test")
            .header("Idempotency-Key", "test-idem");
        then.status(409)
            .header("content-type", "application/json")
            .body(r#"{"code":"FailedPrecondition","message":"agent is running on workspace 'assistant' (session sess-1, run run-1)","retryable":true}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let result = rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let req = vam_spec::v1::CreateRunRequest {
            spec: Some(vam_spec::v1::RunSpec {
                workspace_ref_uri: "volume://assistant".into(),
                idempotency_key: "test-idem".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        client
            .post_json(
                "/v1/runs",
                "vam.v1.CreateRunRequest",
                &req,
                Some("test-idem"),
            )
            .await
    });

    let err = result.expect_err("409 is an error");
    assert_eq!(
        vam_cli::output::classify(&err),
        (vam_cli::output::ExitCode::Conflict, Some(409))
    );
    let text = err.to_string();
    assert!(!text.contains("HTTP"), "{text}");
    assert!(!text.contains("409"), "{text}");
    assert!(
        text.contains("Wrong: agent is running on workspace 'assistant'"),
        "{text}"
    );
    assert!(
        text.contains("Expected: no active run on that workspace."),
        "{text}"
    );
    assert!(text.contains("Fix: vam run cancel run-1."), "{text}");
    mock.assert();
}

#[test]
fn dry_run_prints_decisions_and_does_not_post_a_run() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let agent = "urn:vam:agent:examples.local/vam/demo";
    let policy = "urn:vam:policy:examples.local/vam/demo";
    let skill = "urn:vam:skill:examples.local/vam/demo-tools";
    install_catalog(&server, agent, policy, skill, None);

    let post = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path("/v1/runs");
        then.status(500).body("should not start");
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let result = rt.block_on(async {
        let args = vam_cli::cmd::run::RunArgs::try_parse_from(["vam", agent, "--dry-run"]).unwrap();
        vam_cli::cmd::run::run(Some(server.base_url()), Some("vam_sk_test".into()), args).await
    });
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(post.calls(), 0);
}

#[test]
fn playbook_inputs_are_posted_and_invalid_inputs_start_nothing() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let agent = "urn:vam:agent:examples.local/vam/demo";
    let policy = "urn:vam:policy:examples.local/vam/demo";
    let skill = "urn:vam:skill:examples.local/vam/demo-tools";
    let playbook = "urn:vam:playbook:examples.local/vam/demo";
    install_catalog(&server, agent, policy, skill, Some(playbook));

    let post = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .body_includes(playbook)
            .body_includes("cutoff_days")
            .body_includes("PROJ");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"runId":{"urn":"urn:vam:run:local/demo"},"status":{"runId":{"urn":"urn:vam:run:local/demo"}}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let ok = rt.block_on(async {
        let args = vam_cli::cmd::run::RunArgs::try_parse_from([
            "vam",
            agent,
            "--playbook",
            playbook,
            "--input",
            "project_key=PROJ",
            "--input",
            "cutoff_days=14",
        ])
        .unwrap();
        vam_cli::cmd::run::run(Some(server.base_url()), Some("vam_sk_test".into()), args).await
    });
    assert!(ok.is_ok(), "{ok:?}");
    post.assert();

    let rejected = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path("/v1/runs");
        then.status(500).body("should not start");
    });
    let bad = rt.block_on(async {
        let args = vam_cli::cmd::run::RunArgs::try_parse_from([
            "vam",
            agent,
            "--playbook",
            playbook,
            "--input",
            "project_key=PROJ",
            "--input",
            "cutoff_days=nope",
        ])
        .unwrap();
        vam_cli::cmd::run::run(Some(server.base_url()), Some("vam_sk_test".into()), args).await
    });
    let err = bad.expect_err("bad integer").to_string();
    assert!(err.contains("cutoff_days"), "{err}");
    assert_eq!(rejected.calls(), 0);
}

fn install_catalog(
    server: &httpmock::MockServer,
    agent: &str,
    policy: &str,
    skill: &str,
    playbook: Option<&str>,
) {
    let agent_body = catalog_agent_json(agent, policy, skill);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path(format!(
            "/v1/agents/{}",
            vam_cli::client::encode_path_segment(agent)
        ));
        then.status(200).body(agent_body);
    });
    let policy_body = catalog_policy_json(policy);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path(format!(
            "/v1/policies/{}",
            vam_cli::client::encode_path_segment(policy)
        ));
        then.status(200).body(policy_body);
    });
    let skill_body = catalog_skill_json(skill);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path(format!(
            "/v1/skills/{}",
            vam_cli::client::encode_path_segment(skill)
        ));
        then.status(200).body(skill_body);
    });
    if let Some(playbook) = playbook {
        let body = catalog_playbook_json(playbook);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path(format!(
                "/v1/playbooks/{}",
                vam_cli::client::encode_path_segment(playbook)
            ));
            then.status(200).body(body);
        });
    }
}

fn catalog_agent_json(agent: &str, policy: &str, skill: &str) -> String {
    let spec = vam_spec::v1::AgentSpec {
        resource_id: Some(vam_spec::v1::ResourceId {
            urn: agent.to_string(),
        }),
        display_name: "Demo".into(),
        role: "assistant".into(),
        allow_any_playbook: true,
        capability_policy: Some(vam_spec::v1::CapabilityPolicyRef {
            policy_ref: Some(vam_spec::v1::ResourceRef {
                resource_id: Some(vam_spec::v1::ResourceId {
                    urn: policy.to_string(),
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        skill_refs: vec![vam_spec::v1::ResourceRef {
            resource_id: Some(vam_spec::v1::ResourceId {
                urn: skill.to_string(),
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    let resp = vam_spec::v1::GetAgentResponse {
        spec: Some(spec),
        channel: 2,
        ..Default::default()
    };
    vam_spec::encoding::proto_to_json("vam.v1.GetAgentResponse", &resp).unwrap()
}

fn catalog_policy_json(policy: &str) -> String {
    let cedar = r#"
permit (
    principal == Agent::"urn:vam:agent:examples.local/vam/demo",
    action == Action::"ExecuteTool",
    resource == Tool::"read_file"
);
permit (
    principal == Agent::"urn:vam:agent:examples.local/vam/demo",
    action == Action::"ExecuteTool",
    resource == Tool::"echo_ping"
)
when { context has hitl_approved && context.hitl_approved == true };
"#
    .to_string();
    let resp = vam_spec::v1::GetPolicyResponse {
        record: Some(vam_spec::v1::PolicyRecord {
            resource_id: Some(vam_spec::v1::ResourceId {
                urn: policy.to_string(),
            }),
            cedar,
            ..Default::default()
        }),
    };
    vam_spec::encoding::proto_to_json("vam.v1.GetPolicyResponse", &resp).unwrap()
}

fn catalog_skill_json(skill: &str) -> String {
    let resp = vam_spec::v1::GetSkillResponse {
        spec: Some(vam_spec::v1::SkillManifest {
            resource_id: Some(vam_spec::v1::ResourceId {
                urn: skill.to_string(),
            }),
            tools: vec![vam_spec::v1::ToolSpec {
                name: "echo_ping".into(),
                description: "ping".into(),
                input_schema_json: "{}".into(),
                side_effect: 1,
                ..Default::default()
            }],
            ..Default::default()
        }),
    };
    vam_spec::encoding::proto_to_json("vam.v1.GetSkillResponse", &resp).unwrap()
}

fn catalog_playbook_json(playbook: &str) -> String {
    let spec: vam_spec::v1::PlaybookSpec = vam_spec::encoding::json_to_proto(
        "vam.v1.PlaybookSpec",
        &format!(
            r#"{{
                "resourceId": {{"urn": "{playbook}"}},
                "displayName": "Demo",
                "steps": [{{
                    "id": "search",
                    "instruction": "Search.",
                    "mode": "STEP_MODE_AGENTIC"
                }}],
                "inputSchema": {{
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["project_key", "cutoff_days"],
                    "properties": {{
                        "project_key": {{"type": "string"}},
                        "cutoff_days": {{"type": "integer"}}
                    }}
                }}
            }}"#
        ),
    )
    .unwrap();
    let resp = vam_spec::v1::GetPlaybookResponse { spec: Some(spec) };
    vam_spec::encoding::proto_to_json("vam.v1.GetPlaybookResponse", &resp).unwrap()
}

#[test]
fn encode_path_segment_escapes_slashes_in_urns() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let encoded = vam_cli::client::encode_path_segment("urn:vam:run:local.vam.dev/acme/run-test");
    assert_eq!(encoded, "urn%3Avam%3Arun%3Alocal.vam.dev%2Facme%2Frun-test");
    assert!(!encoded.contains('/'));
}

#[test]
fn decode_path_segment_reverses_encode() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let urn = "urn:vam:hitl:local.vam.dev/acme/req-1787343348-1";
    let encoded = vam_cli::client::encode_path_segment(urn);
    let decoded = vam_cli::client::decode_path_segment(&encoded).unwrap();
    assert_eq!(decoded, urn);
}

#[test]
fn normalize_resource_id_accepts_raw_or_encoded_urns() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let urn = "urn:vam:hitl:local.vam.dev/acme/req-1787343348-1";
    let encoded = vam_cli::client::encode_path_segment(urn);
    assert_eq!(vam_cli::client::normalize_resource_id(urn).unwrap(), urn);
    assert_eq!(
        vam_cli::client::normalize_resource_id(&encoded).unwrap(),
        urn
    );
}

#[test]
fn approve_get_encodes_urn_path_segment() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let approval_urn = "urn:vam:hitl:local.vam.dev/acme/req-1787343348-1";
    let encoded = vam_cli::client::encode_path_segment(approval_urn);

    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/approvals/{encoded}"))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"approval":{"claims":{"requestId":{"urn":"urn:vam:hitl:local.vam.dev/acme/req-1787343348-1"}}},"status":{"state":"APPROVAL_STATE_PENDING"}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::approve::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::approve::ApproveCmd::Get {
                id: approval_urn.to_string(),
            },
        )
        .await
        .unwrap();
    });

    mock.assert();
}

#[test]
fn approve_ls_lists_parked_runs() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let body = r#"{"approvals":[{"claims":{"requestId":{"urn":"urn:vam:hitl:local.vam.dev/acme/approval-parked"},"runId":{"urn":"urn:vam:run:local.vam.dev/acme/run-parked"},"targetToolName":"jira_create_issue"}}]}"#;
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/approvals")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(body);
    });

    let listed = vam_cli::cmd::approve::format_parked_runs(body);
    assert!(listed.contains("run=urn:vam:run:local.vam.dev/acme/run-parked"));
    assert!(listed.contains("tool=jira_create_issue"));
    assert!(listed.contains("approval=urn:vam:hitl:local.vam.dev/acme/approval-parked"));

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::approve::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::approve::ApproveCmd::Ls { all: false },
        )
        .await
        .unwrap();
    });
    mock.assert();
}

#[test]
fn list_paged_follows_the_token_only_with_all() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(true);
    let server = MockServer::start();
    let first = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/approvals")
            .is_true(|req| !req.query_params().iter().any(|(k, _)| k == "pageToken"));
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"approvals":[{"n":1},{"n":2}],"pagination":{"nextPageToken":"tok-2"}}"#);
    });
    let second = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/approvals")
            .query_param("pageToken", "tok-2");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"approvals":[{"n":3}],"pagination":{"nextPageToken":""}}"#);
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = vam_cli::config::resolve(Some(server.base_url()), Some("vam_sk_test".into()))
            .await
            .unwrap();
        let c = vam_cli::client::Client::new(&cfg).unwrap();
        // One page by default: the second page is not asked for.
        let one = vam_cli::client::list_paged(&c, "/v1/approvals", "approvals", false)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&one).unwrap();
        assert_eq!(v["approvals"].as_array().unwrap().len(), 2);
        assert_eq!(second.calls(), 0);
        // `--all` follows it and merges.
        let every = vam_cli::client::list_paged(&c, "/v1/approvals", "approvals", true)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&every).unwrap();
        assert_eq!(v["approvals"].as_array().unwrap().len(), 3);
        assert!(v.get("pagination").is_none());
    });
    assert_eq!(first.calls(), 2);
    assert_eq!(second.calls(), 1);
    vam_cli::output::set_json(false);
}

#[test]
fn list_paged_joins_the_token_to_a_path_with_a_query() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(true);
    let server = MockServer::start();
    let first = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/access-requests")
            .query_param("state", "all")
            .is_true(|req| !req.query_params().iter().any(|(k, _)| k == "pageToken"));
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"requests":[{"n":1}],"pagination":{"nextPageToken":"tok-2"}}"#);
    });
    let second = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/access-requests")
            .query_param("state", "all")
            .query_param("pageToken", "tok-2");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"requests":[{"n":2}],"pagination":{"nextPageToken":""}}"#);
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = vam_cli::config::resolve(Some(server.base_url()), Some("vam_sk_test".into()))
            .await
            .unwrap();
        let c = vam_cli::client::Client::new(&cfg).unwrap();
        let every =
            vam_cli::client::list_paged(&c, "/v1/access-requests?state=all", "requests", true)
                .await
                .unwrap();
        let v: serde_json::Value = serde_json::from_str(&every).unwrap();
        assert_eq!(v["requests"].as_array().unwrap().len(), 2);
    });
    assert_eq!(first.calls(), 1);
    assert_eq!(second.calls(), 1);
    vam_cli::output::set_json(false);
}

#[test]
fn request_prints_what_vamd_decided_and_sends_the_key() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let urn = "urn:vam:agent:local.vam.dev/ns/plain";
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path(format!(
                "/v1/agents/{}/access",
                vam_cli::client::encode_path_segment(urn)
            ))
            .header("idempotency-key", "k1")
            .body(r#"{"message":"please"}"#);
        then.status(202)
            .header("content-type", "application/json")
            .body(format!(
                r#"{{"request":{{"requestId":"acr_9","urn":"{urn}","state":"pending"}}}}"#
            ));
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let c = Client::new(&cfg).unwrap();
        let out = c
            .post_raw_json(
                &format!(
                    "/v1/agents/{}/access",
                    vam_cli::client::encode_path_segment(urn)
                ),
                r#"{"message":"please"}"#,
                "k1",
            )
            .await
            .unwrap();
        assert_eq!(
            vam_cli::cmd::access::format_decision(&out),
            format!("request acr_9 pending: an admin of {urn} decides")
        );
    });
    mock.assert();
}

#[test]
fn approve_decide_parked_tool_hitl() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let approval_urn = "urn:vam:hitl:local.vam.dev/acme/approval-parked";
    let encoded = vam_cli::client::encode_path_segment(approval_urn);

    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path(format!("/v1/approvals/{encoded}/decide"))
            .header("authorization", "Bearer vam_sk_test")
            .header_exists("Idempotency-Key")
            .body_includes(approval_urn)
            .body_includes("HITL_DECISION_APPROVED");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"APPROVAL_STATE_APPROVED"}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::approve::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::approve::ApproveCmd::Decide {
                id: approval_urn.to_string(),
                decision: "approved".to_string(),
                reason: None,
                amended_args: None,
                response: None,
                expected_revision: None,
                always: None,
                idempotency_key: Some("parked-decide".into()),
            },
        )
        .await
        .unwrap();
    });

    mock.assert();
}

#[test]
fn approve_decide_uses_encoded_path_and_canonical_body_id() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let approval_urn = "urn:vam:hitl:local.vam.dev/acme/req-1787343348-1";
    let encoded = vam_cli::client::encode_path_segment(approval_urn);

    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path(format!("/v1/approvals/{encoded}/decide"))
            .header("authorization", "Bearer vam_sk_test")
            .header_exists("Idempotency-Key");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"APPROVAL_STATE_APPROVED"}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::approve::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::approve::ApproveCmd::Decide {
                id: approval_urn.to_string(),
                decision: "approved".to_string(),
                reason: None,
                amended_args: None,
                response: None,
                expected_revision: None,
                always: None,
                idempotency_key: None,
            },
        )
        .await
        .unwrap();
    });

    mock.assert();
}

#[test]
fn approve_decide_posts_a_submitted_gate_response() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let approval_urn = "urn:vam:hitl:local.vam.dev/acme/gate-approve";
    let encoded = vam_cli::client::encode_path_segment(approval_urn);

    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path(format!("/v1/approvals/{encoded}/decide"))
            .header("authorization", "Bearer vam_sk_test")
            .header_exists("Idempotency-Key")
            .body_includes("HITL_DECISION_SUBMITTED")
            .body_includes("looks good");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"APPROVAL_STATE_SUBMITTED"}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::approve::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::approve::ApproveCmd::Decide {
                id: approval_urn.to_string(),
                decision: "submitted".to_string(),
                reason: None,
                amended_args: None,
                response: Some(r#"{"comment":"looks good"}"#.to_string()),
                expected_revision: None,
                always: None,
                idempotency_key: Some("gate-decide".into()),
            },
        )
        .await
        .unwrap();
    });

    mock.assert();
}

#[test]
fn follow_run_events_terminates_on_completed_event() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let run_urn = "urn:vam:run:local.vam.dev/acme/run-follow-test";
    let encoded = vam_cli::client::encode_path_segment(run_urn);

    let events_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}/events", encoded))
            .query_param("after", "0")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"events":[{"sequence":"1","eventType":"vam.v1.run.completed","payload":"{\"answer\":\"42\"}"}]}"#);
    });

    let status_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}", encoded))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"RUN_STATE_SUCCEEDED","finalOutputs":{"answer":"42"}}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let res = vam_cli::cmd::run::follow_run_events(&client, run_urn, 0).await;
        assert!(res.is_ok());
    });

    events_mock.assert();
    status_mock.assert();
}

#[test]
fn follow_run_events_terminates_on_failed_event() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let run_urn = "urn:vam:run:local.vam.dev/acme/run-failed-test";
    let encoded = vam_cli::client::encode_path_segment(run_urn);

    let events_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}/events", encoded))
            .query_param("after", "0")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"events":[{"sequence":"1","eventType":"vam.v1.run.failed","payload":"{\"error\":\"task timed out\"}"}]}"#);
    });

    let status_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}", encoded))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"status":{"state":"RUN_STATE_FAILED","error":{"message":"task timed out"}}}"#,
            );
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let res = vam_cli::cmd::run::follow_run_events(&client, run_urn, 0).await;
        assert!(res.is_ok());
    });

    events_mock.assert();
    status_mock.assert();
}

#[test]
fn follow_run_events_terminates_when_same_completed_event_redelivered() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let run_urn = "urn:vam:run:local.vam.dev/acme/run-redeliver-test";
    let encoded = vam_cli::client::encode_path_segment(run_urn);

    // First poll: after=0 returns completed. Second poll: after=92 still returns the same
    // event (simulates server not honoring the cursor). Follow must still exit.
    let events_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}/events", encoded))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"events":[{"sequence":"92","eventType":"vam.v1.run.completed","payload":"{\"answer\":\"done\"}"}]}"#);
    });

    let status_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}", encoded))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"RUN_STATE_RUNNING"}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let res = vam_cli::cmd::run::follow_run_events(&client, run_urn, 0).await;
        assert!(res.is_ok());
    });

    events_mock.assert();
    status_mock.assert();
}

#[test]
fn follow_run_events_terminates_on_status_alone_if_no_events() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let run_urn = "urn:vam:run:local.vam.dev/acme/run-status-test";
    let encoded = vam_cli::client::encode_path_segment(run_urn);

    let events_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}/events", encoded))
            .query_param("after", "0")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"events":[]}"#);
    });

    let status_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}", encoded))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"status":{"state":"RUN_STATE_SUCCEEDED","finalOutputs":{"answer":"hello"}}}"#,
            );
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let res = vam_cli::cmd::run::follow_run_events(&client, run_urn, 0).await;
        assert!(res.is_ok());
    });

    events_mock.assert();
    status_mock.assert();
}

#[test]
fn follow_run_events_accepts_playbook_step_statuses() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let run_urn = "urn:vam:run:local.vam.dev/acme/run-step-progress";
    let encoded = vam_cli::client::encode_path_segment(run_urn);

    let events_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}/events", encoded))
            .query_param("after", "0")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"events":[]}"#);
    });

    let status_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{}", encoded))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"status":{"state":"RUN_STATE_SUCCEEDED","finalOutputs":{"answer":"ok"},"stepStatuses":[{"stepId":"query","state":"STEP_STATE_SUCCESS","outcome":"done","summary":"found issues","transitionRevision":"2","evidenceRefs":[]}]}}"#,
            );
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let res = vam_cli::cmd::run::follow_run_events(&client, run_urn, 0).await;
        assert!(res.is_ok());
    });

    events_mock.assert();
    status_mock.assert();
}

#[test]
fn skill_publish_sends_bearer_idempotency_and_multipart() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::{copy, Cursor};

    fn minimal_archive() -> Vec<u8> {
        let mut tar_buf = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_buf);
            let skills = b"---\nid: \"urn:vam:skill:vam.local/vam/test\"\nversion: \"1.0.0\"\n---\n\n# Body\n";
            let manifest = br#"{"resourceId":{"urn":"urn:vam:skill:vam.local/vam/test"},"version":{"major":1,"minor":0,"patch":0},"description":"t","tools":[]}"#;
            for (path, bytes) in [
                ("SKILLS.md", skills.as_slice()),
                ("manifest.json", manifest.as_slice()),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, path, &mut Cursor::new(bytes))
                    .expect("tar append");
            }
            builder.finish().expect("tar finish");
        }
        let mut gz = Vec::new();
        {
            let mut encoder = GzEncoder::new(&mut gz, Compression::default());
            copy(&mut Cursor::new(&tar_buf), &mut encoder).expect("gzip");
            encoder.finish().expect("gzip finish");
        }
        gz
    }

    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/skills/packages")
            .header("authorization", "Bearer vam_sk_test")
            .header_exists("Idempotency-Key")
            .header_exists("content-type");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"package":{"digest":"abc","channel":"DRAFT"}}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        let body = client
            .post_multipart(
                "/v1/skills/packages",
                "file",
                "skill-package.tar.gz",
                "application/gzip",
                minimal_archive(),
                None,
            )
            .await
            .unwrap();
        assert!(body.contains("DRAFT"));
    });

    mock.assert();
}

#[test]
fn receipt_show_and_the_evidence_alias_read_the_run_receipt_endpoint() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let run_urn = "urn:vam:run:local.vam.dev/acme/receipt-cli";
    let encoded = vam_cli::client::encode_path_segment(run_urn);
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{encoded}/receipt"))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"receipt":{"runId":"r"},"modelAppendix":{},"signature":{}}"#);
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::receipt::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::receipt::ReceiptCmd::Show {
                id: run_urn.to_string(),
            },
        )
        .await
        .unwrap();
        vam_cli::cmd::evidence::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::evidence::EvidenceCmd::Receipt {
                id: run_urn.to_string(),
            },
        )
        .await
        .unwrap();
    });
    mock.assert_calls(2);
}

#[test]
fn evidence_export_writes_directory() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let run_urn = "urn:vam:run:local.vam.dev/acme/evidence-cli";
    let encoded = vam_cli::client::encode_path_segment(run_urn);
    let pack = serde_json::json!({
        "runId": run_urn,
        "exportedAtUnixMs": 1778000000000u64,
        "files": {
            "manifest.json": "{\"runId\":\"urn:vam:run:local.vam.dev/acme/evidence-cli\"}",
            "attestation.json": "{\"run_id\":\"urn:vam:run:local.vam.dev/acme/evidence-cli\"}",
            "attestation.dsse.json": "{\"payloadType\":\"application/vnd.vam.run-outcome+json\"}",
            "audit.jsonl": "",
            "trajectory.json": "{\"digest\":\"d1\",\"events\":[]}",
            "artifacts.json": "{\"artifacts\":[],\"paths\":[]}",
            "denials.jsonl": ""
        }
    });
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{encoded}/evidence"))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(pack.to_string());
    });

    let out = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::evidence::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::evidence::EvidenceCmd::Export {
                id: run_urn.to_string(),
                out: out.path().to_path_buf(),
            },
        )
        .await
        .unwrap();
    });

    mock.assert();
    assert!(out.path().join("manifest.json").is_file());
    assert!(out.path().join("attestation.json").is_file());
    assert!(out.path().join("attestation.dsse.json").is_file());
    assert!(out.path().join("audit.jsonl").is_file());
    assert!(out.path().join("trajectory.json").is_file());
    assert!(out.path().join("artifacts.json").is_file());
    assert!(out.path().join("denials.jsonl").is_file());
}

#[test]
fn evidence_export_two_users_alice_cannot_pull_bob() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let bob_run = "urn:vam:run:local.vam.dev/acme/evidence-bob";
    let encoded = vam_cli::client::encode_path_segment(bob_run);
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{encoded}/evidence"))
            .header("authorization", "Bearer vam_sk_alice");
        then.status(404)
            .header("content-type", "application/json")
            .body(r#"{"code":"NotFound","message":"run not found"}"#);
    });

    let out = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let err = rt.block_on(async {
        vam_cli::cmd::evidence::run(
            Some(server.base_url()),
            Some("vam_sk_alice".into()),
            vam_cli::cmd::evidence::EvidenceCmd::Export {
                id: bob_run.to_string(),
                out: out.path().to_path_buf(),
            },
        )
        .await
        .expect_err("alice must not export bob")
    });

    mock.assert();
    assert_eq!(
        vam_cli::output::classify(&err),
        (vam_cli::output::ExitCode::NotFound, Some(404))
    );
    let msg = format!("{err:#}");
    assert!(!msg.contains("HTTP"), "{msg}");
    assert!(!msg.contains("404"), "{msg}");
    assert!(msg.contains("Wrong: run not found."), "{msg}");
    assert!(msg.contains("Fix: vam run ls."), "{msg}");
    assert!(
        !out.path().join("manifest.json").exists(),
        "failed export must not write a pack"
    );
}

#[test]
fn run_trajectory_fetches_cas_replay() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let run_urn = "urn:vam:run:local.vam.dev/acme/traj-cli";
    let encoded = vam_cli::client::encode_path_segment(run_urn);
    let replay = serde_json::json!({
        "digest": "abc",
        "events": [{"eventType":"vam.v1.tool.invoked","toolName":"bash"}]
    });
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{encoded}/trajectory"))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(replay.to_string());
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::run::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::run::RunArgs::try_parse_from(["vam", "trajectory", run_urn]).unwrap(),
        )
        .await
        .unwrap();
    });
    mock.assert();
}

#[test]
fn run_compare_two_gets_and_local_diff() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let a = "urn:vam:run:local.vam.dev/acme/traj-a";
    let b = "urn:vam:run:local.vam.dev/acme/traj-b";
    let enc_a = vam_cli::client::encode_path_segment(a);
    let enc_b = vam_cli::client::encode_path_segment(b);
    let replay_a = serde_json::json!({
        "digest": "da",
        "events": [
            {"eventType":"vam.v1.tool.invoked","toolName":"bash"},
            {"eventType":"vam.v1.policy.decided","toolName":"bash","disposition":"ALLOW"}
        ]
    });
    let replay_b = serde_json::json!({
        "digest": "db",
        "events": [
            {"eventType":"vam.v1.tool.invoked","toolName":"bash"},
            {"eventType":"vam.v1.policy.decided","toolName":"bash","disposition":"ALLOW"},
            {"eventType":"vam.v1.policy.decided","toolName":"bash","disposition":"DENY"}
        ]
    });
    let mock_a = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{enc_a}/trajectory"));
        then.status(200)
            .header("content-type", "application/json")
            .body(replay_a.to_string());
    });
    let mock_b = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/runs/{enc_b}/trajectory"));
        then.status(200)
            .header("content-type", "application/json")
            .body(replay_b.to_string());
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::run::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::run::RunArgs::try_parse_from(["vam", "compare", a, b]).unwrap(),
        )
        .await
        .unwrap();
    });
    mock_a.assert();
    mock_b.assert();
}

#[test]
fn resolve_uses_session_token_from_config() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let file = vam_cli::config::ConfigFile {
        host: Some("http://127.0.0.1:8080".into()),
        session_token: Some("vam_st_session".into()),
        api_key: Some("vam_sk_file".into()),
        ..Default::default()
    };
    let resolved = vam_cli::config::resolve_from(&file, None, None, None, None).unwrap();
    assert_eq!(resolved.api_key, "vam_st_session");
}

#[test]
fn keys_create_sends_user_id_and_vam_api_key() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/keys")
            .header("authorization", "Bearer vam_sk_env")
            .header_exists("Idempotency-Key")
            .json_body(serde_json::json!({
                "name": "ci",
                "userId": "local",
                "scopes": ["node:read"]
            }));
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"key":{"name":"ci","userId":"local","scopes":["node:read"]},"secret":"vam_sk_minted"}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::keys::run(
            Some(server.base_url()),
            Some("vam_sk_env".into()),
            vam_cli::cmd::keys::KeysCmd::Create {
                name: "ci".into(),
                scope: vec!["node:read".into()],
                user_id: Some("local".into()),
                idempotency_key: None,
            },
        )
        .await
        .unwrap();
    });
    mock.assert();
}

#[test]
fn resolve_prefers_vam_api_key_over_session() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let file = vam_cli::config::ConfigFile {
        session_token: Some("vam_st_session".into()),
        api_key: Some("vam_sk_file".into()),
        ..Default::default()
    };
    let resolved =
        vam_cli::config::resolve_from(&file, None, None, None, Some("vam_sk_env".into())).unwrap();
    assert_eq!(resolved.api_key, "vam_sk_env");
}

#[test]
fn resolve_prefers_token_flag_over_env_and_session() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let file = vam_cli::config::ConfigFile {
        session_token: Some("vam_st_session".into()),
        api_key: Some("vam_sk_file".into()),
        ..Default::default()
    };
    let resolved = vam_cli::config::resolve_from(
        &file,
        None,
        Some("vam_sk_flag".into()),
        None,
        Some("vam_sk_env".into()),
    )
    .unwrap();
    assert_eq!(resolved.api_key, "vam_sk_flag");
}

#[test]
fn login_stores_token_and_subsequent_resolve_uses_it() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/login")
            .json_body(serde_json::json!({
                "username": "local",
                "password": "secret"
            }));
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"userId":"local","username":"local","token":"vam_st_login","expiresAt":9999999999,"refreshToken":"vam_rt_login","refreshExpiresAt":9999999999}"#,
            );
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut file = vam_cli::config::ConfigFile::default();
    rt.block_on(async {
        vam_cli::cmd::login::login_into(&server.base_url(), "local", "secret", &mut file)
            .await
            .unwrap();
    });
    mock.assert();
    assert_eq!(file.session_token.as_deref(), Some("vam_st_login"));
    assert_eq!(file.refresh_token.as_deref(), Some("vam_rt_login"));
    assert_eq!(file.session_expires_at, Some(9999999999));

    let resolved = vam_cli::config::resolve_from(&file, None, None, None, None).unwrap();
    assert_eq!(resolved.api_key, "vam_st_login");
}

#[test]
fn logout_clears_session_and_calls_revoke() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/logout")
            .header("authorization", "Bearer vam_st_login");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"revoked":true}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut file = vam_cli::config::ConfigFile {
        host: Some(server.base_url()),
        session_token: Some("vam_st_login".into()),
        refresh_token: Some("vam_rt_login".into()),
        session_expires_at: Some(9999999999),
        api_key: Some("vam_sk_keep".into()),
        ..Default::default()
    };
    rt.block_on(async {
        vam_cli::cmd::login::logout_from(&server.base_url(), &mut file)
            .await
            .unwrap();
    });
    mock.assert();
    assert!(file.session_token.is_none());
    assert!(file.refresh_token.is_none());
    assert!(file.session_expires_at.is_none());
    assert_eq!(file.api_key.as_deref(), Some("vam_sk_keep"));
}

#[test]
fn maybe_refresh_session_updates_expired_credentials() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/login/refresh")
            .json_body(serde_json::json!({ "refreshToken": "vam_rt_old" }));
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"userId":"local","username":"local","token":"vam_st_refreshed","expiresAt":9999999999,"refreshToken":"vam_rt_new","refreshExpiresAt":9999999999}"#,
            );
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut file = vam_cli::config::ConfigFile {
        host: Some(server.base_url()),
        session_token: Some("vam_st_old".into()),
        refresh_token: Some("vam_rt_old".into()),
        session_expires_at: Some(1),
        ..Default::default()
    };
    rt.block_on(async {
        vam_cli::config::maybe_refresh_session(&server.base_url(), &mut file)
            .await
            .unwrap();
    });
    mock.assert();
    assert_eq!(file.session_token.as_deref(), Some("vam_st_refreshed"));
    assert_eq!(file.refresh_token.as_deref(), Some("vam_rt_new"));
    assert_eq!(file.session_expires_at, Some(9999999999));

    let resolved = vam_cli::config::resolve_from(&file, None, None, None, None).unwrap();
    assert_eq!(resolved.api_key, "vam_st_refreshed");
}

#[test]
fn maybe_refresh_session_401_exits_with_login_hint() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/login/refresh")
            .json_body(serde_json::json!({ "refreshToken": "vam_rt_old" }));
        then.status(401)
            .header("content-type", "application/json")
            .body(r#"{"code":"Unauthenticated","message":"refresh token expired"}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut file = vam_cli::config::ConfigFile {
        host: Some(server.base_url()),
        session_token: Some("vam_st_old".into()),
        refresh_token: Some("vam_rt_old".into()),
        session_expires_at: Some(1),
        ..Default::default()
    };
    let err = rt
        .block_on(async {
            vam_cli::config::maybe_refresh_session(&server.base_url(), &mut file).await
        })
        .unwrap_err();
    mock.assert();
    let (code, _) = vam_cli::output::classify(&err);
    assert_eq!(code, vam_cli::output::ExitCode::Auth);
    let text = format!("{err:#}");
    assert!(text.contains("session expired, run `vam login`"), "{text}");
}

#[test]
fn health_uses_token_after_silent_refresh() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let refresh = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/login/refresh")
            .json_body(serde_json::json!({ "refreshToken": "vam_rt_old" }));
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"userId":"local","username":"local","token":"vam_st_refreshed","expiresAt":9999999999,"refreshToken":"vam_rt_new","refreshExpiresAt":9999999999}"#,
            );
    });
    let health = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/health")
            .header("authorization", "Bearer vam_st_refreshed");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"status":"ok"}"#);
    });

    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("vam/config.toml");
    let file = vam_cli::config::ConfigFile {
        host: Some(server.base_url()),
        session_token: Some("vam_st_old".into()),
        refresh_token: Some("vam_rt_old".into()),
        session_expires_at: Some(1),
        ..Default::default()
    };
    file.save_to(&config_path).unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        std::env::set_var("XDG_CONFIG_HOME", dir.path());
        vam_cli::cmd::health::run(Some(server.base_url()), None)
            .await
            .unwrap();
        std::env::remove_var("XDG_CONFIG_HOME");
    });
    refresh.assert();
    health.assert();
}

const JIRA_URN: &str = "urn:vam:agent:examples.local/vam/jira-assistant";

fn installed_agents_body(urns: &[&str]) -> String {
    let specs = urns
        .iter()
        .map(|urn| vam_spec::v1::AgentSpec {
            resource_id: Some(vam_spec::v1::ResourceId {
                urn: (*urn).to_string(),
            }),
            display_name: "Agent".into(),
            ..Default::default()
        })
        .collect();
    let resp = vam_spec::v1::ListAgentsResponse {
        specs,
        ..Default::default()
    };
    vam_spec::encoding::proto_to_json("vam.v1.ListAgentsResponse", &resp).unwrap()
}

fn run_vam(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vam"))
        .current_dir(dir)
        .env_remove("VAM_API_KEY")
        .env_remove("VAM_HOST")
        .env_remove("VAM_TRACEPARENT")
        .args(args)
        .output()
        .expect("spawn vam")
}

fn assert_no_run_json(dir: &std::path::Path) {
    assert!(
        !dir.join("run.json").exists(),
        "a catalog run must not require run.json"
    );
}

#[test]
fn run_short_name_starts_without_run_json() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let list = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/v1/agents");
        then.status(200)
            .header("content-type", "application/json")
            .body(installed_agents_body(&[JIRA_URN]));
    });
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .body_includes(JIRA_URN)
            .body_includes("summarize the sprint")
            .body_includes("volume://jira-assistant");
        then.status(202)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"RUN_STATE_PENDING"}}"#);
    });
    let put = server.mock(|when, then| {
        when.method(PUT).path("/v1/agents");
        then.status(500);
    });

    let dir = tempfile::tempdir().unwrap();
    let output = run_vam(
        dir.path(),
        &[
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "run",
            "jira-assistant",
            "-p",
            "summarize the sprint",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    list.assert();
    created.assert();
    assert_eq!(put.calls(), 0);
    assert_no_run_json(dir.path());
}

#[test]
fn run_urn_starts_without_listing_or_run_json() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let list = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/v1/agents");
        then.status(500).body("should not list");
    });
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .body_includes(JIRA_URN)
            .body_includes("summarize the sprint");
        then.status(202)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"RUN_STATE_PENDING"}}"#);
    });

    let dir = tempfile::tempdir().unwrap();
    let output = run_vam(
        dir.path(),
        &[
            "--json",
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "run",
            JIRA_URN,
            "--prompt",
            "summarize the sprint",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert!(parsed.get("error").is_none(), "{parsed}");
    assert_eq!(list.calls(), 0);
    created.assert();
    assert_no_run_json(dir.path());
}

#[test]
fn run_file_flag_posts_and_positional_path_is_usage() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let list = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/v1/agents");
        then.status(500).body("should not list");
    });
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .body_includes("volume://from-file");
        then.status(202)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"RUN_STATE_PENDING"}}"#);
    });

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("run.json"),
        r#"{"spec":{"workspaceRefUri":"volume://from-file","inputs":{"prompt":"from file"}}}"#,
    )
    .unwrap();

    let by_flag = run_vam(
        dir.path(),
        &[
            "--json",
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "run",
            "--file",
            "run.json",
        ],
    );
    assert!(
        by_flag.status.success(),
        "flag stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&by_flag.stdout),
        String::from_utf8_lossy(&by_flag.stderr)
    );
    let stdout = String::from_utf8(by_flag.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert!(parsed.get("error").is_none(), "{parsed}");

    let by_start = run_vam(
        dir.path(),
        &[
            "--json",
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "run",
            "start",
            "run.json",
        ],
    );
    assert_eq!(by_start.status.code(), Some(2), "{by_start:?}");
    let start_out = String::from_utf8(by_start.stdout).unwrap();
    let start_err: serde_json::Value = serde_json::from_str(start_out.trim()).unwrap();
    assert_eq!(start_err["error"]["exitCode"], 2);
    assert!(
        start_err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("vam run --file"),
        "{start_err}"
    );
    assert!(by_start.stderr.is_empty());

    let positional = run_vam(dir.path(), &["--json", "run", "run.json"]);
    assert_eq!(positional.status.code(), Some(2));
    let pos_out = String::from_utf8(positional.stdout).unwrap();
    assert!(pos_out.contains("vam run --file"), "{pos_out}");
    assert!(positional.stderr.is_empty());

    assert_eq!(created.calls(), 1);
    assert_eq!(list.calls(), 0);
}

const FILE_AGENT_URN: &str = "urn:vam:agent:local.vam.dev/team/inline-check";
const FILE_PLAYBOOK_URN: &str = "urn:vam:playbook:local.vam.dev/team/inline-flow";
const FILE_AGENT_JSON: &str = r#"{"resourceId":{"urn":"urn:vam:agent:local.vam.dev/team/inline-check"},"displayName":"Inline check","role":"Tester","systemInstructions":"Answer briefly.","allowAnyPlaybook":true}"#;
const FILE_PLAYBOOK_JSON: &str = r#"{"resourceId":{"urn":"urn:vam:playbook:local.vam.dev/team/inline-flow"},"displayName":"Inline flow","description":"d","steps":[]}"#;

fn run_file_args<'a>(server: &'a MockServer, extra: &[&'a str]) -> Vec<String> {
    let mut args: Vec<String> = [
        "--json",
        "--host",
        &server.base_url(),
        "--token",
        "vam_sk_test",
        "run",
        "--file",
        ".",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.extend(extra.iter().map(|s| s.to_string()));
    args
}

fn run_file_in(dir: &std::path::Path, server: &MockServer, extra: &[&str]) -> std::process::Output {
    let args = run_file_args(server, extra);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_vam(dir, &refs)
}

/// The body of the run the CLI posted: no inline part, the saved draft pinned by reference.
fn posted_run_pins_draft(req: &httpmock::prelude::HttpMockRequest, playbook: bool) -> bool {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(req.body_ref()) else {
        return false;
    };
    let draft = |r: &serde_json::Value, urn: &str| {
        r["resourceId"]["urn"] == urn
            && r["version"]["prerelease"] == "draft"
            && r.get("digest").is_none()
    };
    v.get("inlineAgent").is_none()
        && v.get("inlinePlaybook").is_none()
        && draft(&v["spec"]["agentRef"], FILE_AGENT_URN)
        && (!playbook || draft(&v["spec"]["playbookRef"], FILE_PLAYBOOK_URN))
}

#[test]
fn run_file_saves_the_agent_draft_then_runs_it_by_ref() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let put_agent = server.mock(|when, then| {
        when.method(PUT)
            .path("/v1/agents")
            .header_exists("idempotency-key")
            .body_includes("inline-check");
        then.status(200)
            .header("content-type", "application/json")
            .body("{}");
    });
    let put_playbook = server.mock(|when, then| {
        when.method(PUT).path("/v1/playbooks");
        then.status(200).body("{}");
    });
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .is_true(|req| posted_run_pins_draft(req, false));
        then.status(202)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"RUN_STATE_PENDING"}}"#);
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("agent.json"), FILE_AGENT_JSON).unwrap();

    let out = run_file_in(dir.path(), &server, &["--prompt", "hello"]);
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(put_agent.calls(), 1);
    assert_eq!(put_playbook.calls(), 0);
    assert_eq!(created.calls(), 1);
}

#[test]
fn run_file_saves_the_playbook_too_and_pins_both_drafts() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let put_agent = server.mock(|when, then| {
        when.method(PUT).path("/v1/agents");
        then.status(200).body("{}");
    });
    let put_playbook = server.mock(|when, then| {
        when.method(PUT)
            .path("/v1/playbooks")
            .header_exists("idempotency-key")
            .body_includes("inline-flow");
        then.status(200).body("{}");
    });
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .is_true(|req| posted_run_pins_draft(req, true));
        then.status(202)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"RUN_STATE_PENDING"}}"#);
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("agent.json"), FILE_AGENT_JSON).unwrap();
    std::fs::write(dir.path().join("playbook.json"), FILE_PLAYBOOK_JSON).unwrap();

    let out = run_file_in(dir.path(), &server, &["--prompt", "hello"]);
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(put_playbook.calls(), 1);
    assert_eq!(put_agent.calls(), 1);
    assert_eq!(created.calls(), 1);
}

#[test]
fn run_file_shows_a_refused_save_and_posts_no_run() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let put_agent = server.mock(|when, then| {
        when.method(PUT).path("/v1/agents");
        then.status(403)
            .header("content-type", "application/json")
            .body(
                r#"{"code":"FORBIDDEN","message":"scope catalog:write is required for PutAgent"}"#,
            );
    });
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path("/v1/runs");
        then.status(202).body("{}");
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("agent.json"), FILE_AGENT_JSON).unwrap();

    let out = run_file_in(dir.path(), &server, &["--prompt", "hello"]);
    assert!(!out.status.success(), "{out:?}");
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(all.contains("catalog:write is required"), "{all}");
    assert!(all.contains("vam run <agent>"), "{all}");
    assert_eq!(put_agent.calls(), 1);
    assert_eq!(created.calls(), 0);
}

#[test]
fn run_file_exits_2_before_any_request_on_a_missing_or_mismatched_urn() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500).body("no request expected");
    });

    // agent.json without resourceId.urn
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("agent.json"),
        r#"{"displayName":"x","role":"t","systemInstructions":"s"}"#,
    )
    .unwrap();
    let out = run_file_in(dir.path(), &server, &["--prompt", "hello"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");

    // run.json agentRef names another agent than agent.json
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("agent.json"), FILE_AGENT_JSON).unwrap();
    std::fs::write(
        dir.path().join("run.json"),
        r#"{"spec":{"agentRef":{"resourceId":{"urn":"urn:vam:agent:local.vam.dev/team/other"}},"workspaceRefUri":"volume://x","inputs":{"prompt":"hi"}}}"#,
    )
    .unwrap();
    let out = run_file_in(dir.path(), &server, &[]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(any.calls(), 0);
}

#[test]
fn run_workspace_thread_prompt_posts_without_agent_or_continue_verb() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let list = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/v1/agents");
        then.status(500).body("should not list");
    });
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .body_includes("sp_k3q7xw2m5b4n6a7c3d2e3f4g5h")
            .body_includes("feature-login")
            .body_includes("add a badge")
            .is_true(|req| {
                let text = req.body_string();
                !text.contains("agentRef") && !text.contains("agent_ref")
            });
        then.status(202)
            .header("content-type", "application/json")
            .body(r#"{"status":{"state":"RUN_STATE_PENDING"},"spaceId":"sp_k3q7xw2m5b4n6a7c3d2e3f4g5h","threadId":"th_k3q7xw2m5b4n6a7c3d2e3f4g5h","threadRef":"feature-login"}"#);
    });

    let dir = tempfile::tempdir().unwrap();
    let output = run_vam(
        dir.path(),
        &[
            "--json",
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "run",
            "--workspace",
            "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h",
            "--thread",
            "feature-login",
            "-p",
            "add a badge",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert!(parsed.get("error").is_none(), "{parsed}");
    created.assert();
    assert_eq!(list.calls(), 0);
    assert_no_run_json(dir.path());

    let gone = run_vam(
        dir.path(),
        &[
            "--json",
            "run",
            "continue",
            "--workspace",
            "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h",
            "--thread",
            "feature-login",
            "-p",
            "add a badge",
        ],
    );
    assert_eq!(gone.status.code(), Some(2), "{gone:?}");
    let gone_out = String::from_utf8(gone.stdout).unwrap();
    let gone_err: serde_json::Value = serde_json::from_str(gone_out.trim()).unwrap();
    assert_eq!(gone_err["error"]["code"], "usage");
    assert_eq!(gone_err["error"]["exitCode"], 2);
    let message = gone_err["error"]["message"].as_str().unwrap();
    assert!(message.contains("not a command"), "{message}");
    assert!(message.contains("--workspace"), "{message}");
    assert!(message.contains("-p"), "{message}");
    assert!(gone.stderr.is_empty());

    let no_prompt = run_vam(
        dir.path(),
        &[
            "--json",
            "run",
            "--workspace",
            "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h",
            "--thread",
            "feature-login",
        ],
    );
    assert_eq!(no_prompt.status.code(), Some(2));
    let no_prompt_out = String::from_utf8(no_prompt.stdout).unwrap();
    assert!(no_prompt_out.contains("-p"), "{no_prompt_out}");
    assert!(no_prompt.stderr.is_empty());
    assert_eq!(created.calls(), 1);
}

#[test]
fn run_by_ids_prints_the_place_line_and_a_label_is_never_a_lookup() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let sp = "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h";
    let th = "th_k3q7xw2m5b4n6a7c3d2e3f4g5h";
    let server = MockServer::start();
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/runs")
            .body_includes(format!("\"spaceId\":\"{sp}\""))
            .body_includes(format!("\"threadId\":\"{th}\""))
            .is_true(|req| {
                !req.body_string()
                    .contains("threadRef")
            });
        then.status(202)
            .header("content-type", "application/json")
            .body(format!(
                r#"{{"status":{{"state":"RUN_STATE_PENDING"}},"spaceId":"{sp}","threadId":"{th}","threadRef":"my plan"}}"#
            ));
    });
    let space = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!("/v1/spaces/{sp}"));
        then.status(200)
            .header("content-type", "application/json")
            .body(format!(r#"{{"spaceId":"{sp}","name":"my notes"}}"#));
    });
    let dir = tempfile::tempdir().unwrap();
    let output = run_vam(
        dir.path(),
        &[
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "run",
            "--workspace",
            sp,
            "--thread",
            th,
            "-p",
            "next",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!(
            "space {sp} (my notes) \u{b7} thread {th} (my plan)"
        )),
        "{stderr}"
    );
    created.assert();
    space.assert();

    // A label for the Space is refused before any request.
    let refused = run_vam(
        dir.path(),
        &["--json", "run", "--workspace", "my notes", "-p", "next"],
    );
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert_eq!(created.calls(), 1);
}

#[test]
fn run_without_agent_exits_usage_without_prompting() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let dir = tempfile::tempdir().unwrap();
    let output = run_vam(dir.path(), &["--json", "run"]);
    assert_eq!(output.status.code(), Some(2));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(parsed["error"]["exitCode"], 2);
    assert_eq!(parsed["error"]["code"], "usage");
    let message = parsed["error"]["message"].as_str().unwrap();
    assert!(message.contains("vam run"), "{message}");
    assert!(message.contains("-p"), "{message}");
    assert!(output.stderr.is_empty());
}

#[test]
fn run_unknown_short_name_exits_not_found() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let list = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/v1/agents");
        then.status(200)
            .header("content-type", "application/json")
            .body(installed_agents_body(&[
                "urn:vam:agent:examples.local/vam/bun-assistant",
            ]));
    });
    let created = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path("/v1/runs");
        then.status(500);
    });

    let dir = tempfile::tempdir().unwrap();
    let output = run_vam(
        dir.path(),
        &[
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "run",
            "jira-assistant",
            "-p",
            "hello",
        ],
    );
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("vam agent ls"), "{stderr}");
    list.assert();
    assert_eq!(created.calls(), 0);
    assert_no_run_json(dir.path());
}

#[test]
fn workspace_ls_hits_list_route() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let listing = serde_json::json!({
        "workspaceId": "assistant",
        "head": "abc123",
        "files": [
            {"path": "workspace/PLAN.md", "sizeBytes": 120, "mode": 420},
            {"path": "workspace/notes/a.md", "sizeBytes": 42, "mode": 420}
        ],
        "truncated": false
    });
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(listing.to_string());
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::workspace::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::workspace::WorkspaceCmd::Ls {
                workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
            },
        )
        .await
        .unwrap();
    });
    mock.assert();
}

#[test]
fn workspace_ls_json_fetches_api_body() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let listing = serde_json::json!({
        "workspaceId": "assistant",
        "head": "abc123",
        "files": [
            {"path": "workspace/PLAN.md", "sizeBytes": 120, "mode": 420}
        ],
        "truncated": false
    });
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(listing.to_string());
    });

    vam_cli::output::set_json(true);
    let result = {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            vam_cli::cmd::workspace::run(
                Some(server.base_url()),
                Some("vam_sk_test".into()),
                vam_cli::cmd::workspace::WorkspaceCmd::Ls {
                    workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                },
            )
            .await
        })
    };
    vam_cli::output::set_json(false);
    result.unwrap();
    mock.assert();
}

#[test]
fn workspace_cat_writes_file_and_shorthand_hits_encoded_url() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let body_bytes = b"hello workspace file\n";
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/notes/a.md")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/octet-stream")
            .body(body_bytes.as_slice());
    });

    let out = tempfile::tempdir().unwrap();
    let out_file = out.path().join("a.md");
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::workspace::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::workspace::WorkspaceCmd::Cat {
                path: "notes/a.md".into(),
                workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                out: Some(out_file.clone()),
            },
        )
        .await
        .unwrap();
    });

    mock.assert();
    assert_eq!(std::fs::read(&out_file).unwrap(), body_bytes);
}

#[test]
fn workspace_cat_json_requires_out_and_prints_metadata() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let body_bytes = b"meta";
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/PLAN.md")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/octet-stream")
            .body(body_bytes.as_slice());
    });

    let out = tempfile::tempdir().unwrap();
    let out_file = out.path().join("PLAN.md");
    vam_cli::output::set_json(true);
    let err = {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            vam_cli::cmd::workspace::run(
                Some(server.base_url()),
                Some("vam_sk_test".into()),
                vam_cli::cmd::workspace::WorkspaceCmd::Cat {
                    path: "workspace/PLAN.md".into(),
                    workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                    out: None,
                },
            )
            .await
            .expect_err("--json without -o")
        })
    };
    assert_eq!(
        vam_cli::output::classify(&err).0,
        vam_cli::output::ExitCode::Usage
    );
    assert_eq!(mock.calls(), 0);

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::workspace::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::workspace::WorkspaceCmd::Cat {
                path: "workspace/PLAN.md".into(),
                workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                out: Some(out_file.clone()),
            },
        )
        .await
        .unwrap();
    });
    vam_cli::output::set_json(false);
    mock.assert();
    assert_eq!(std::fs::read(&out_file).unwrap(), body_bytes);
}

#[test]
fn workspace_cat_404_is_not_found() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/missing.md")
            .header("authorization", "Bearer vam_sk_test");
        then.status(404)
            .header("content-type", "application/json")
            .body(r#"{"code":"NotFound","message":"file not found"}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let err = rt.block_on(async {
        vam_cli::cmd::workspace::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::workspace::WorkspaceCmd::Cat {
                path: "missing.md".into(),
                workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                out: None,
            },
        )
        .await
        .expect_err("404")
    });
    mock.assert();
    assert_eq!(
        vam_cli::output::classify(&err),
        (vam_cli::output::ExitCode::NotFound, Some(404))
    );
}

#[test]
fn workspace_cat_413_is_invalid() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/big.bin")
            .header("authorization", "Bearer vam_sk_test");
        then.status(413)
            .header("content-type", "application/json")
            .body(r#"{"code":"InvalidArgument","message":"file size exceeds maximum","retryable":false}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let err = rt.block_on(async {
        vam_cli::cmd::workspace::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::workspace::WorkspaceCmd::Cat {
                path: "big.bin".into(),
                workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                out: None,
            },
        )
        .await
        .expect_err("413")
    });
    mock.assert();
    assert_eq!(
        vam_cli::output::classify(&err),
        (vam_cli::output::ExitCode::Invalid, Some(413))
    );
}

#[test]
fn workspace_put_uploads_bytes_and_prints_head() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let local = tempfile::tempdir().unwrap();
    let local_file = local.path().join("a.md");
    std::fs::write(&local_file, b"hello from upload\n").unwrap();
    let response = serde_json::json!({
        "workspaceId": "assistant",
        "path": "workspace/notes/a.md",
        "head": "abc123",
        "sizeBytes": 18
    });
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::PUT)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/notes/a.md")
            .header("authorization", "Bearer vam_sk_test")
            .header("content-type", "application/octet-stream")
            .body("hello from upload\n");
        then.status(200)
            .header("content-type", "application/json")
            .body(response.to_string());
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        vam_cli::cmd::workspace::run(
            Some(server.base_url()),
            Some("vam_sk_test".into()),
            vam_cli::cmd::workspace::WorkspaceCmd::Put {
                path: "notes/a.md".into(),
                file: local_file,
                workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
            },
        )
        .await
        .unwrap();
    });
    mock.assert();
}

#[test]
fn workspace_put_json_prints_api_body() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let local = tempfile::tempdir().unwrap();
    let local_file = local.path().join("a.md");
    std::fs::write(&local_file, b"hello").unwrap();
    let response = serde_json::json!({
        "workspaceId": "assistant",
        "path": "workspace/notes/a.md",
        "head": "abc123",
        "sizeBytes": 5
    });
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::PUT)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/notes/a.md")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(response.to_string());
    });

    vam_cli::output::set_json(true);
    let result = {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            vam_cli::cmd::workspace::run(
                Some(server.base_url()),
                Some("vam_sk_test".into()),
                vam_cli::cmd::workspace::WorkspaceCmd::Put {
                    path: "notes/a.md".into(),
                    file: local_file,
                    workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                },
            )
            .await
        })
    };
    vam_cli::output::set_json(false);
    result.unwrap();
    mock.assert();
}

#[test]
fn workspace_put_busy_workspace_is_conflict() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let local = tempfile::tempdir().unwrap();
    let local_file = local.path().join("a.md");
    std::fs::write(&local_file, b"hello").unwrap();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::PUT)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/notes/a.md")
            .header("authorization", "Bearer vam_sk_test");
        then.status(409)
            .header("content-type", "application/json")
            .body(r#"{"code":"FailedPrecondition","message":"agent is running on workspace 'operator--assistant' (session sess-1, run run-1)","retryable":true}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let err = rt
        .block_on(async {
            vam_cli::cmd::workspace::run(
                Some(server.base_url()),
                Some("vam_sk_test".into()),
                vam_cli::cmd::workspace::WorkspaceCmd::Put {
                    path: "notes/a.md".into(),
                    file: local_file,
                    workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                },
            )
            .await
        })
        .expect_err("409");
    mock.assert();
    let text = format!("{err:#}");
    assert!(text.contains("idle workspace"), "{text}");
    assert!(text.contains("vam session terminate sess-1"), "{text}");
    assert_eq!(
        vam_cli::output::classify(&err),
        (vam_cli::output::ExitCode::Conflict, Some(409))
    );
}

#[test]
fn workspace_put_413_mentions_upload_limit() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let local = tempfile::tempdir().unwrap();
    let local_file = local.path().join("a.md");
    std::fs::write(&local_file, b"hello").unwrap();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::PUT)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/big.bin")
            .header("authorization", "Bearer vam_sk_test");
        then.status(413)
            .header("content-type", "application/json")
            .body(r#"{"code":"InvalidArgument","message":"file size exceeds maximum","retryable":false}"#);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let err = rt
        .block_on(async {
            vam_cli::cmd::workspace::run(
                Some(server.base_url()),
                Some("vam_sk_test".into()),
                vam_cli::cmd::workspace::WorkspaceCmd::Put {
                    path: "big.bin".into(),
                    file: local_file,
                    workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                },
            )
            .await
        })
        .expect_err("413");
    mock.assert();
    let text = format!("{err:#}");
    assert!(text.contains("32 MiB upload limit"), "{text}");
    assert!(text.contains("vam workspace put"), "{text}");
}

#[test]
fn workspace_put_rejects_local_file_over_limit_without_http() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let local = tempfile::tempdir().unwrap();
    let local_file = local.path().join("big.bin");
    std::fs::write(&local_file, vec![0u8; 32 * 1024 * 1024 + 1]).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let err = rt
        .block_on(async {
            vam_cli::cmd::workspace::run(
                Some(server.base_url()),
                Some("vam_sk_test".into()),
                vam_cli::cmd::workspace::WorkspaceCmd::Put {
                    path: "big.bin".into(),
                    file: local_file,
                    workspace: "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h".into(),
                },
            )
            .await
        })
        .expect_err("local size");
    let text = err.to_string();
    assert!(text.contains("32 MiB"), "{text}");
    assert_eq!(
        vam_cli::output::classify(&err),
        (vam_cli::output::ExitCode::Usage, None)
    );
}

#[test]
fn client_get_bytes_returns_octet_stream() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/x.bin")
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/octet-stream")
            .body(&[0u8, 1, 2, 255][..]);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let bytes = rt.block_on(async {
        let cfg = ResolvedConfig {
            host: server.base_url(),
            api_key: "vam_sk_test".into(),
        };
        let client = Client::new(&cfg).unwrap();
        client
            .get_bytes("/v1/workspaces/sp_k3q7xw2m5b4n6a7c3d2e3f4g5h/files/workspace/x.bin")
            .await
            .unwrap()
    });
    mock.assert();
    assert_eq!(bytes, vec![0, 1, 2, 255]);
}

#[test]
fn agent_release_at_a_version_prints_the_released_spec_as_json() {
    let urn = "urn:vam:agent:local.vam.dev/acme/release-json";
    let server = MockServer::start();
    let release = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path(format!(
            "/v1/agents/{}/release",
            vam_cli::client::encode_path_segment(urn)
        ));
        then.status(200)
            .header("content-type", "application/json")
            .body(format!(
                r#"{{"resourceId":{{"urn":"{urn}"}},"displayName":"Release JSON"}}"#
            ));
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let out = Command::new(env!("CARGO_BIN_EXE_vam"))
        .current_dir(dir.path())
        .env_remove("VAM_API_KEY")
        .env_remove("VAM_HOST")
        .args([
            "--json",
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "agent",
            "release",
            urn,
            "--version",
            "1.0.0",
        ])
        .output()
        .expect("spawn vam");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    release.assert();
    let stdout: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("one JSON document on stdout");
    assert_eq!(stdout["resourceId"]["urn"].as_str(), Some(urn));
}

#[test]
fn agent_release_sends_the_note_in_the_request_body() {
    let urn = "urn:vam:agent:local.vam.dev/acme/release-note";
    let server = MockServer::start();
    let release = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path(format!(
                "/v1/agents/{}/release",
                vam_cli::client::encode_path_segment(urn)
            ))
            .body_includes("adds jira");
        then.status(200)
            .header("content-type", "application/json")
            .body(format!(r#"{{"resourceId":{{"urn":"{urn}"}}}}"#));
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let out = Command::new(env!("CARGO_BIN_EXE_vam"))
        .current_dir(dir.path())
        .env_remove("VAM_API_KEY")
        .env_remove("VAM_HOST")
        .args([
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "agent",
            "release",
            urn,
            "--version",
            "1.1.0",
            "--note",
            "adds jira",
        ])
        .output()
        .expect("spawn vam");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    release.assert();
}

#[test]
fn agent_versions_prints_a_table_and_json_flag_prints_the_response() {
    let urn = "urn:vam:agent:local.vam.dev/acme/versions-cli";
    let server = MockServer::start();
    let versions_body = r#"{"versions":[
        {"version":{"prerelease":"draft"},"channel":"DRAFT","digest":"d","updatedAt":"2026-10-10T16:00:00Z"},
        {"version":{"major":1,"minor":1},"channel":"RELEASED","digest":"e","releasedBy":"alice","releasedAt":"2026-10-10T16:10:00Z","note":"adds jira"}
    ]}"#;
    let versions = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path(format!(
            "/v1/agents/{}/versions",
            vam_cli::client::encode_path_segment(urn)
        ));
        then.status(200)
            .header("content-type", "application/json")
            .body(versions_body);
    });
    let base = server.base_url();
    let run = |extra: &[&str]| {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut args = vec![
            "--host",
            base.as_str(),
            "--token",
            "vam_sk_test",
            "agent",
            "versions",
            urn,
        ];
        args.extend_from_slice(extra);
        Command::new(env!("CARGO_BIN_EXE_vam"))
            .current_dir(dir.path())
            .env_remove("VAM_API_KEY")
            .env_remove("VAM_HOST")
            .args(args)
            .output()
            .expect("spawn vam")
    };

    let table = run(&[]);
    assert!(
        table.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&table.stderr)
    );
    let stdout = String::from_utf8_lossy(&table.stdout);
    assert!(stdout.contains("draft"), "{stdout}");
    assert!(stdout.contains("1.1.0"), "{stdout}");
    assert!(stdout.contains("alice"), "{stdout}");
    assert!(stdout.contains("adds jira"), "{stdout}");

    let json = run(&["--json"]);
    assert!(json.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("raw JSON on stdout");
    assert_eq!(parsed["versions"].as_array().map(Vec::len), Some(2));
    versions.assert_calls(2);
}

#[test]
fn agent_release_conflict_exits_non_zero_and_names_the_next_free_version() {
    let urn = "urn:vam:agent:local.vam.dev/acme/release-conflict";
    let server = MockServer::start();
    let release = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path(format!(
            "/v1/agents/{}/release",
            vam_cli::client::encode_path_segment(urn)
        ));
        then.status(409)
            .header("content-type", "application/json")
            .body(format!(
                r#"{{"code":"Conflict","message":"agent '{urn}' 1.0.0 is already released with different content; the next free version is 1.0.1","retryable":false}}"#
            ));
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let out = Command::new(env!("CARGO_BIN_EXE_vam"))
        .current_dir(dir.path())
        .env_remove("VAM_API_KEY")
        .env_remove("VAM_HOST")
        .args([
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "agent",
            "release",
            urn,
            "--version",
            "1.0.0",
        ])
        .output()
        .expect("spawn vam");
    assert!(!out.status.success(), "conflict must exit non-zero");
    release.assert();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("the next free version is 1.0.1"),
        "stderr: {stderr}"
    );
}

#[test]
fn agent_release_with_unreleased_dependencies_prints_each_offender_and_the_fix() {
    let urn = "urn:vam:agent:local.vam.dev/acme/release-deps";
    let server = MockServer::start();
    let release = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path(format!(
            "/v1/agents/{}/release",
            vam_cli::client::encode_path_segment(urn)
        ));
        then.status(409)
            .header("content-type", "application/json")
            .body(format!(
                r#"{{"code":"FailedPrecondition","message":"cannot release agent '{urn}': 2 dependencies are not released\n  skill 'urn:vam:skill:local.vam.dev/acme/jira' has no released version: release it first, then release this agent.\n  skill 'urn:vam:skill:local.vam.dev/acme/slack' has no released version: release it first, then release this agent.","retryable":false}}"#
            ));
    });
    let out = run_vam_against(&server, &["agent", "release", urn, "--version", "1.0.0"]);
    assert!(!out.status.success(), "refusal must exit non-zero");
    release.assert();
    let stderr = String::from_utf8_lossy(&out.stderr);
    for name in ["jira", "slack"] {
        assert!(
            stderr.contains(&format!(
                "\n  skill 'urn:vam:skill:local.vam.dev/acme/{name}' has no released version: release it first, then release this agent."
            )),
            "stderr: {stderr}"
        );
        assert!(
            stderr.contains(&format!(
                "vam skill release urn:vam:skill:local.vam.dev/acme/{name} --version <X.Y.Z>"
            )),
            "stderr: {stderr}"
        );
    }
}

fn suggestion_mock<'a>(server: &'a MockServer, urn: &str) -> httpmock::Mock<'a> {
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path(format!(
                "/v1/agents/{}/release-suggestion",
                vam_cli::client::encode_path_segment(urn)
            ))
            .header("authorization", "Bearer vam_sk_test");
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"latest":{"major":1},"suggested":{"major":1,"minor":1},"bump":"MINOR","reasons":["added skill jira"]}"#,
            );
    })
}

fn run_vam_against(server: &MockServer, args: &[&str]) -> std::process::Output {
    let dir = tempfile::tempdir().expect("tempdir");
    Command::new(env!("CARGO_BIN_EXE_vam"))
        .current_dir(dir.path())
        .env_remove("VAM_API_KEY")
        .env_remove("VAM_HOST")
        .stdin(std::process::Stdio::null())
        .args(["--host", &server.base_url(), "--token", "vam_sk_test"])
        .args(args)
        .output()
        .expect("spawn vam")
}

#[test]
fn agent_release_without_version_and_without_a_tty_fails_naming_the_suggestion() {
    let urn = "urn:vam:agent:local.vam.dev/acme/suggest-release";
    let server = MockServer::start();
    let suggestion = suggestion_mock(&server, urn);
    let release = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path_matches("/release$");
        then.status(200).body("{}");
    });
    let out = run_vam_against(&server, &["agent", "release", urn]);
    assert!(!out.status.success(), "must not release without --version");
    suggestion.assert();
    release.assert_calls(0);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--version is required; suggested: 1.1.0 (minor: added skill jira)"),
        "stderr: {stderr}"
    );
}

#[test]
fn agent_suggest_version_json_prints_the_suggestion() {
    let urn = "urn:vam:agent:local.vam.dev/acme/suggest-json";
    let server = MockServer::start();
    let suggestion = suggestion_mock(&server, urn);
    let out = run_vam_against(&server, &["agent", "suggest-version", urn, "--json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    suggestion.assert();
    let stdout: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("one JSON document on stdout");
    assert_eq!(stdout["bump"], "MINOR");
    assert_eq!(stdout["suggested"]["minor"], 1);
    assert_eq!(stdout["reasons"][0], "added skill jira");
}

#[test]
fn agent_suggest_version_prints_a_readable_line() {
    let urn = "urn:vam:agent:local.vam.dev/acme/suggest-human";
    let server = MockServer::start();
    let _suggestion = suggestion_mock(&server, urn);
    let out = run_vam_against(&server, &["agent", "suggest-version", urn]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("suggested: 1.1.0 (minor: added skill jira)"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("latest:    1.0.0"), "stdout: {stdout}");
}

#[test]
fn version_flag_prints_build_version_and_git_sha() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = run_vam(dir.path(), &["--version"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.starts_with("vam "), "stdout: {stdout}");
    assert!(
        stdout.contains(&vam_spec::build_info!().version),
        "stdout: {stdout}"
    );
    assert!(stdout.contains(" ("), "stdout: {stdout}");
}

#[test]
fn users_create_posts_role_and_env_password_with_idempotency_key() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/users")
            .header("authorization", "Bearer vam_sk_test")
            .header_exists("Idempotency-Key")
            .json_body_includes(
                r#"{"username":"ops-bot","role":"publisher","password":"pw-from-env-only"}"#,
            );
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"user":{"userId":"ops-bot","username":"ops-bot","role":"publisher","hasPassword":true}}"#,
            );
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let out = Command::new(env!("CARGO_BIN_EXE_vam"))
        .current_dir(dir.path())
        .env_remove("VAM_API_KEY")
        .env_remove("VAM_HOST")
        .env("VAM_TEST_NEW_USER_PASSWORD", "pw-from-env-only")
        .stdin(std::process::Stdio::null())
        .args([
            "--host",
            &server.base_url(),
            "--token",
            "vam_sk_test",
            "users",
            "create",
            "--username",
            "ops-bot",
            "--role",
            "publisher",
            "--password-from-env",
            "VAM_TEST_NEW_USER_PASSWORD",
        ])
        .output()
        .expect("spawn vam");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    mock.assert();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("ops-bot"), "stdout: {stdout}");
    assert!(!stdout.contains("pw-from-env-only"), "stdout: {stdout}");
}

#[test]
fn users_create_refuses_a_password_on_argv_before_any_request() {
    let server = MockServer::start();
    let none = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path("/v1/users");
        then.status(200);
    });
    let out = run_vam_against(
        &server,
        &[
            "users",
            "create",
            "--username",
            "ops-bot",
            "--role",
            "member",
            "--password",
            "argv-secret",
        ],
    );
    assert!(!out.status.success());
    none.assert_calls(0);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!text.contains("argv-secret"), "output: {text}");
}

#[test]
fn users_create_names_the_missing_password_env_var_without_a_request() {
    let server = MockServer::start();
    let none = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path("/v1/users");
        then.status(200);
    });
    let out = run_vam_against(
        &server,
        &[
            "users",
            "create",
            "--username",
            "ops-bot",
            "--role",
            "member",
            "--password-from-env",
            "VAM_TEST_UNSET_PASSWORD_VAR",
        ],
    );
    assert!(!out.status.success());
    none.assert_calls(0);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("VAM_TEST_UNSET_PASSWORD_VAR"),
        "stderr: {stderr}"
    );
}

#[test]
fn users_create_rejects_roles_outside_the_offered_set() {
    let server = MockServer::start();
    let none = server.mock(|when, then| {
        when.method(httpmock::Method::POST).path("/v1/users");
        then.status(200);
    });
    let out = run_vam_against(
        &server,
        &[
            "users",
            "create",
            "--username",
            "ops-bot",
            "--role",
            "operator",
            "--password-from-env",
            "VAM_TEST_UNSET_PASSWORD_VAR",
        ],
    );
    assert!(!out.status.success());
    none.assert_calls(0);
}

#[test]
fn space_create_rename_and_thread_rename_call_the_id_routes() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let sp = "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h";
    let th = "th_k3q7xw2m5b4n6a7c3d2e3f4g5h";
    let agent = "urn:vam:agent:local.vam.dev/acme/a";
    let server = MockServer::start();
    let create = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v1/spaces")
            .header_exists("idempotency-key")
            .body_includes(agent)
            .body_includes("my notes");
        then.status(200)
            .header("content-type", "application/json")
            .body(format!(r#"{{"spaceId":"{sp}","name":"my notes"}}"#));
    });
    let rename = server.mock(|when, then| {
        when.method(httpmock::Method::PATCH)
            .path(format!("/v1/spaces/{sp}"))
            .body_includes("new name");
        then.status(200)
            .header("content-type", "application/json")
            .body(format!(r#"{{"spaceId":"{sp}","name":"new name"}}"#));
    });
    let thread = server.mock(|when, then| {
        when.method(httpmock::Method::PATCH)
            .path(format!("/v1/spaces/{sp}/threads/{th}"))
            .body_includes("plan b");
        then.status(200)
            .header("content-type", "application/json")
            .body(format!(r#"{{"threadId":"{th}","name":"plan b"}}"#));
    });
    let dir = tempfile::tempdir().unwrap();
    let host = server.base_url();
    let base = ["--host", host.as_str(), "--token", "vam_sk_test"];
    let go = |extra: &[&str]| {
        let mut args: Vec<&str> = base.to_vec();
        args.extend_from_slice(extra);
        run_vam(dir.path(), &args)
    };
    let out = go(&["space", "create", "--agent", agent, "my notes"]);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains(&format!("{sp} (my notes)")));
    let out = go(&["space", "rename", sp, "new name"]);
    assert!(out.status.success(), "{out:?}");
    let out = go(&["thread", "rename", "--space", sp, th, "plan b"]);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains(&format!("{th} (plan b)")));
    // A label is refused before any request.
    let out = go(&["space", "rename", "my notes", "x"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    create.assert();
    rename.assert();
    thread.assert();
}

#[test]
fn the_ask_line_reference_is_answered_through_change_requests_approve() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let reference = "dnl_k3q7xw2m5b4n6a7c3d2e3f4g5h";
    let server = MockServer::start();
    let decided = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path(format!("/v1/change-requests/{reference}/decide"))
            .header_exists("idempotency-key")
            .json_body(serde_json::json!({ "decision": "approve" }));
        then.status(200)
            .header("content-type", "application/json")
            .body(format!(
                r#"{{"request":{{"id":"{reference}","state":"pending"}},"note":"Sent to an org admin. Nothing has changed yet."}}"#
            ));
    });
    let dir = tempfile::tempdir().unwrap();
    let host = server.base_url();
    let base = ["--host", host.as_str(), "--token", "vam_sk_test"];
    let go = |extra: &[&str]| {
        let mut args: Vec<&str> = base.to_vec();
        args.extend_from_slice(extra);
        run_vam(dir.path(), &args)
    };
    let out = go(&["change-requests", "approve", reference]);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("pending. Sent to an org admin. Nothing has changed yet."),
        "{text}"
    );
    decided.assert();

    // The node's 404 for a reference that is not yours says where to get one.
    let missing = "dnl_aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let not_found = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path(format!("/v1/change-requests/{missing}/decide"));
        then.status(404)
            .header("content-type", "application/json")
            .body(r#"{"code":"NotFound","message":"change request not found","retryable":false}"#);
    });
    let out = go(&["change-requests", "approve", missing]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("copy the reference from its Ask: line"),
        "{err}"
    );
    not_found.assert();
}

mod access_admin_tests {
    use super::run_vam_against;
    use httpmock::Method::{GET, POST, PUT};
    use httpmock::MockServer;

    const URN: &str = "urn:vam:agent:local.vam.dev/acme/probe";
    const UID1: &str = "usr_aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const UID2: &str = "usr_bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const UID3: &str = "usr_cccccccccccccccccccccccccc";

    fn admins_body(ids: &[(&str, &str)]) -> String {
        let rows: Vec<serde_json::Value> = ids
            .iter()
            .map(|(id, name)| serde_json::json!({"userId": id, "username": name, "addedBy": "x", "addedAt": "t"}))
            .collect();
        serde_json::json!({ "admins": rows }).to_string()
    }

    fn admins_get<'a>(server: &'a MockServer, ids: &[(&str, &str)]) -> httpmock::Mock<'a> {
        let body = admins_body(ids);
        server.mock(|when, then| {
            when.method(GET).path_matches("/admins$");
            then.status(200).body(body);
        })
    }

    fn text(out: &std::process::Output) -> (String, String) {
        (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    #[test]
    fn admins_add_by_id_sends_the_whole_set_in_order() {
        let server = MockServer::start();
        admins_get(&server, &[(UID2, "bob"), (UID1, "ada")]);
        let put = server.mock(|when, then| {
            when.method(PUT)
                .path_matches("/admins$")
                .header_exists("Idempotency-Key")
                .json_body(serde_json::json!({"userIds": [UID2, UID1, UID3]}));
            then.status(200)
                .body(admins_body(&[(UID2, "bob"), (UID1, "ada"), (UID3, "cy")]));
        });
        let out = run_vam_against(&server, &["agent", "admins", "add", URN, UID3]);
        assert!(out.status.success(), "{:?}", text(&out));
        put.assert();
        assert!(text(&out).0.contains("cy"));
    }

    #[test]
    fn admins_add_a_present_admin_by_username_in_any_case_sends_no_put() {
        let server = MockServer::start();
        admins_get(&server, &[(UID1, "Ada")]);
        let put = server.mock(|when, then| {
            when.method(PUT);
            then.status(200).body("{}");
        });
        let out = run_vam_against(&server, &["agent", "admins", "add", URN, "aDA"]);
        assert!(out.status.success(), "{:?}", text(&out));
        assert_eq!(put.calls(), 0);
        assert!(text(&out).1.contains("nothing changed"));
    }

    #[test]
    fn admins_rm_an_absent_admin_changes_nothing() {
        let server = MockServer::start();
        admins_get(&server, &[(UID1, "ada")]);
        let put = server.mock(|when, then| {
            when.method(PUT);
            then.status(200).body("{}");
        });
        let out = run_vam_against(&server, &["agent", "admins", "rm", URN, UID2]);
        assert!(out.status.success(), "{:?}", text(&out));
        assert_eq!(put.calls(), 0);
        assert!(text(&out).1.contains("nothing changed"));
    }

    #[test]
    fn admins_add_resolves_a_name_from_the_callers_requests_then_from_users() {
        let server = MockServer::start();
        admins_get(&server, &[(UID1, "ada")]);
        server.mock(|when, then| {
            when.method(GET).path("/v1/access-requests");
            then.status(200).body(
                serde_json::json!({"requests":[{"requestId":"acr_1","urn":URN,"userId":UID2,"username":"Bob","state":"pending","requestedAt":"t"}]}).to_string(),
            );
        });
        server.mock(|when, then| {
            when.method(GET).path("/v1/me");
            then.status(200)
                .body(r#"{"userId":"u","role":"org_admin","scopes":["users:admin"]}"#);
        });
        server.mock(|when, then| {
            when.method(GET).path("/v1/users");
            then.status(200).body(
                serde_json::json!({"users":[{"userId":UID3,"username":"cy","role":"member"}]})
                    .to_string(),
            );
        });
        let put = server.mock(|when, then| {
            when.method(PUT)
                .path_matches("/admins$")
                .json_body(serde_json::json!({"userIds": [UID1, UID2]}));
            then.status(200)
                .body(admins_body(&[(UID1, "ada"), (UID2, "Bob")]));
        });
        let out = run_vam_against(&server, &["agent", "admins", "add", URN, "bob"]);
        assert!(out.status.success(), "{:?}", text(&out));
        put.assert();

        let server = MockServer::start();
        admins_get(&server, &[(UID1, "ada")]);
        server.mock(|when, then| {
            when.method(GET).path("/v1/access-requests");
            then.status(200).body(r#"{"requests":[]}"#);
        });
        server.mock(|when, then| {
            when.method(GET).path("/v1/me");
            then.status(200)
                .body(r#"{"userId":"u","role":"org_admin","scopes":["users:admin"]}"#);
        });
        server.mock(|when, then| {
            when.method(GET).path("/v1/users");
            then.status(200).body(
                serde_json::json!({"users":[{"userId":UID3,"username":"cy","role":"member"}]})
                    .to_string(),
            );
        });
        let put = server.mock(|when, then| {
            when.method(PUT)
                .path_matches("/admins$")
                .json_body(serde_json::json!({"userIds": [UID1, UID3]}));
            then.status(200)
                .body(admins_body(&[(UID1, "ada"), (UID3, "cy")]));
        });
        let out = run_vam_against(&server, &["agent", "admins", "add", URN, "CY"]);
        assert!(out.status.success(), "{:?}", text(&out));
        put.assert();
    }

    #[test]
    fn admins_add_an_id_beats_a_username_equal_to_it() {
        let server = MockServer::start();
        admins_get(&server, &[(UID1, "ada")]);
        server.mock(|when, then| {
            when.method(GET).path("/v1/access-requests");
            then.status(200).body(
                serde_json::json!({"requests":[
                    {"requestId":"acr_1","urn":URN,"userId":UID3,"username":UID2,"state":"pending","requestedAt":"t"},
                    {"requestId":"acr_2","urn":URN,"userId":UID2,"username":"bob","state":"pending","requestedAt":"t"}]}).to_string(),
            );
        });
        let put = server.mock(|when, then| {
            when.method(PUT)
                .path_matches("/admins$")
                .json_body(serde_json::json!({"userIds": [UID1, UID2]}));
            then.status(200)
                .body(admins_body(&[(UID1, "ada"), (UID2, "bob")]));
        });
        let out = run_vam_against(&server, &["agent", "admins", "add", URN, UID2]);
        assert!(out.status.success(), "{:?}", text(&out));
        put.assert();
    }

    #[test]
    fn admins_add_an_unknown_name_exits_4_and_asks_for_the_user_id() {
        let server = MockServer::start();
        admins_get(&server, &[(UID1, "ada")]);
        server.mock(|when, then| {
            when.method(GET).path("/v1/access-requests");
            then.status(200).body(r#"{"requests":[]}"#);
        });
        server.mock(|when, then| {
            when.method(GET).path("/v1/users");
            then.status(403).body(r#"{"error":"forbidden"}"#);
        });
        let put = server.mock(|when, then| {
            when.method(PUT);
            then.status(200).body("{}");
        });
        let out = run_vam_against(&server, &["agent", "admins", "add", URN, "nobody"]);
        assert_eq!(out.status.code(), Some(4), "{:?}", text(&out));
        assert!(text(&out).1.contains("user id"));
        assert_eq!(put.calls(), 0);
    }

    #[test]
    fn admins_rm_the_last_admin_warns_that_org_admins_decide() {
        let server = MockServer::start();
        admins_get(&server, &[(UID1, "ada")]);
        let put = server.mock(|when, then| {
            when.method(PUT)
                .path_matches("/admins$")
                .json_body(serde_json::json!({"userIds": []}));
            then.status(200).body(r#"{"admins":[]}"#);
        });
        let out = run_vam_against(
            &server,
            &[
                "agent",
                "admins",
                "rm",
                URN,
                "ada",
                "--idempotency-key",
                "k1",
            ],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        put.assert();
        assert!(text(&out).1.contains("org admins decide"));
    }

    #[test]
    fn requests_always_send_admin_of_me_and_filter_by_agent() {
        let server = MockServer::start();
        let list = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/access-requests")
                .query_param("state", "pending")
                .query_param("adminOf", "me")
                .query_param("pageSize", "5");
            then.status(200).body(
                serde_json::json!({"requests":[
                    {"requestId":"acr_1","urn":URN,"userId":UID1,"username":"ada","state":"pending","requestedAt":"t"},
                    {"requestId":"acr_2","urn":"urn:other","userId":UID2,"state":"pending","requestedAt":"t"}]}).to_string(),
            );
        });
        let out = run_vam_against(
            &server,
            &["access", "requests", "--agent", URN, "--page-size", "5"],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        list.assert();
        let (stdout, _) = text(&out);
        assert!(
            stdout.contains("acr_1") && !stdout.contains("acr_2"),
            "{stdout}"
        );
    }

    #[test]
    fn approve_and_deny_post_the_decision_and_deny_needs_a_reason() {
        let server = MockServer::start();
        let approve = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/access-requests/acr_1/decide")
                .header("Idempotency-Key", "a1")
                .json_body(serde_json::json!({"decision":"approve"}));
            then.status(200)
                .body(r#"{"request":{"requestId":"acr_1","state":"approved"}}"#);
        });
        let deny = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/access-requests/acr_2/decide")
                .json_body(serde_json::json!({"decision":"deny","reason":"not now"}));
            then.status(200)
                .body(r#"{"request":{"requestId":"acr_2","state":"denied"}}"#);
        });
        let out = run_vam_against(
            &server,
            &["access", "approve", "acr_1", "--idempotency-key", "a1"],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        assert_eq!(text(&out).0.trim(), "request acr_1 approved");
        approve.assert();
        let out = run_vam_against(&server, &["access", "deny", "acr_2", "--reason", "not now"]);
        assert_eq!(text(&out).0.trim(), "request acr_2 denied");
        deny.assert();
        let before = approve.calls() + deny.calls();
        let out = run_vam_against(&server, &["access", "deny", "acr_2"]);
        assert_eq!(out.status.code(), Some(2));
        assert!(text(&out).1.contains("--reason"));
        let out = run_vam_against(&server, &["access", "revoke", URN, "ada"]);
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(approve.calls() + deny.calls(), before);
    }

    #[test]
    fn revoke_finds_the_user_on_the_second_page_of_approved_rows() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET)
                .path("/v1/access-requests")
                .query_param("state", "approved")
                .query_param("adminOf", "me")
                .query_param_missing("pageToken");
            then.status(200).body(
                serde_json::json!({"requests":[{"requestId":"acr_1","urn":URN,"userId":UID1,"username":"ada","state":"approved","requestedAt":"t"}],"pagination":{"nextPageToken":"t2"}}).to_string(),
            );
        });
        server.mock(|when, then| {
            when.method(GET)
                .path("/v1/access-requests")
                .query_param("pageToken", "t2");
            then.status(200).body(
                serde_json::json!({"requests":[{"requestId":"acr_2","urn":URN,"userId":UID2,"username":"Bob","state":"approved","requestedAt":"t"}]}).to_string(),
            );
        });
        let revoke = server.mock(|when, then| {
            when.method(POST)
                .path_matches(format!("/access/{UID2}/revoke$").as_str())
                .json_body(serde_json::json!({"reason":"done"}));
            then.status(200)
                .body(r#"{"request":{"requestId":"acr_2","state":"revoked"}}"#);
        });
        let out = run_vam_against(
            &server,
            &["access", "revoke", URN, "bob", "--reason", "done"],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        revoke.assert();
        assert_eq!(text(&out).0.trim(), "request acr_2 revoked");
    }

    #[test]
    fn users_ls_prints_ids() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/v1/users");
            then.status(200).body(
                serde_json::json!({"users":[{"userId":UID1,"username":"ada","role":"member"}]})
                    .to_string(),
            );
        });
        let out = run_vam_against(&server, &["users", "ls"]);
        assert!(out.status.success(), "{:?}", text(&out));
        assert!(text(&out).0.contains(UID1));
    }
}

mod apps_tests {
    use super::run_vam_against;
    use httpmock::Method::{GET, POST};
    use httpmock::MockServer;

    const APP: &str = "app_k3q7xw2m5b4n6a7c3d2e3f4g5h";
    const URN: &str = "urn:vam:agent:local.vam.dev/acme/probe";

    fn app_json(extra: serde_json::Value) -> String {
        let mut v = serde_json::json!({"appId": APP, "name": "billing", "kind": "shared",
            "agentUrn": URN, "agentVersion": "1.0.0", "ownerUserId": "dev"});
        if let (Some(m), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        v.to_string()
    }

    fn text(out: &std::process::Output) -> (String, String) {
        (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    #[test]
    fn create_posts_the_body_with_an_idempotency_key_and_prints_the_app() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/apps")
                .header_exists("Idempotency-Key")
                .json_body(serde_json::json!({"name": "billing", "agentUrn": URN, "agentVersion": "1.0.0"}));
            then.status(201).body(app_json(serde_json::json!({})));
        });
        let out = run_vam_against(
            &server,
            &[
                "apps",
                "create",
                "billing",
                "--agent",
                URN,
                "--version",
                "1.0.0",
            ],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        m.assert();
        let (stdout, _) = text(&out);
        assert!(
            stdout.contains(APP) && stdout.contains("version 1.0.0"),
            "{stdout}"
        );
    }

    #[test]
    fn create_without_a_version_sends_none() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/apps")
                .json_body(serde_json::json!({"name": "billing", "agentUrn": URN}));
            then.status(201).body(app_json(serde_json::json!({})));
        });
        let out = run_vam_against(&server, &["apps", "create", "billing", "--agent", URN]);
        assert!(out.status.success(), "{:?}", text(&out));
        m.assert();
    }

    #[test]
    fn list_prints_a_table_and_passes_kind() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/apps")
                .query_param("kind", "shared");
            then.status(200).body(format!(
                "{{\"apps\":[{}]}}",
                app_json(serde_json::json!({}))
            ));
        });
        let out = run_vam_against(&server, &["apps", "list", "--kind", "shared"]);
        assert!(out.status.success(), "{:?}", text(&out));
        m.assert();
        let (stdout, _) = text(&out);
        assert!(
            stdout.contains("APP") && stdout.contains("billing") && stdout.contains("active"),
            "{stdout}"
        );
    }

    #[test]
    fn list_of_nothing_says_so() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/v1/apps");
            then.status(200).body("{}");
        });
        let out = run_vam_against(&server, &["apps", "list"]);
        assert!(text(&out).0.contains("no apps"));
    }

    #[test]
    fn show_and_deactivate_call_their_routes() {
        let server = MockServer::start();
        let show = server.mock(|when, then| {
            when.method(GET).path(format!("/v1/apps/{APP}"));
            then.status(200).body(app_json(serde_json::json!({})));
        });
        let off = server.mock(|when, then| {
            when.method(POST)
                .path(format!("/v1/apps/{APP}/deactivate"))
                .header_exists("Idempotency-Key");
            then.status(200).body(app_json(
                serde_json::json!({"deactivatedAt": "2026-01-01T00:00:00Z"}),
            ));
        });
        let out = run_vam_against(&server, &["apps", "show", APP]);
        assert!(out.status.success(), "{:?}", text(&out));
        assert!(text(&out).0.contains("state active"));
        show.assert();
        let out = run_vam_against(&server, &["apps", "deactivate", APP]);
        assert!(out.status.success(), "{:?}", text(&out));
        assert!(text(&out).0.contains("deactivated 2026-01-01"));
        off.assert();
    }

    fn key_json(extra: serde_json::Value) -> serde_json::Value {
        let mut v = serde_json::json!({"keyId": {"urn": "key-abc"}, "name": "backend",
            "targetKind": "app", "targetId": APP, "holder": "http", "userId": "dev"});
        if let (Some(m), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        v
    }

    #[test]
    fn keys_issue_posts_name_and_expiry_and_prints_the_secret_once() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(POST)
                .path(format!("/v1/apps/{APP}/keys"))
                .json_body(serde_json::json!({"name": "billing-backend", "expiresAt": "2999-01-01T00:00:00Z"}));
            then.status(201).body(
                serde_json::json!({"key": key_json(serde_json::json!({"expiresAt": "2999-01-01T00:00:00Z"})),
                    "secret": "vam_sk_dev_abc123"})
                .to_string(),
            );
        });
        let out = run_vam_against(
            &server,
            &[
                "apps",
                "keys",
                "issue",
                APP,
                "--name",
                "billing-backend",
                "--expires-at",
                "2999-01-01T00:00:00Z",
            ],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        m.assert();
        let (stdout, _) = text(&out);
        assert!(stdout.contains("secret vam_sk_dev_abc123"), "{stdout}");
        assert!(
            stdout.contains("shown once") && stdout.contains("never in a browser"),
            "{stdout}"
        );
        assert!(stdout.contains("expires 2999-01-01"), "{stdout}");
    }

    #[test]
    fn keys_issue_defaults_the_name_and_has_no_expiry() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(POST)
                .path(format!("/v1/apps/{APP}/keys"))
                .json_body(serde_json::json!({"name": "backend"}));
            then.status(201).body(
                serde_json::json!({"key": key_json(serde_json::json!({})), "secret": "vam_sk_dev_x"})
                    .to_string(),
            );
        });
        let out = run_vam_against(&server, &["apps", "keys", "issue", APP]);
        assert!(out.status.success(), "{:?}", text(&out));
        m.assert();
        assert!(text(&out).0.contains("expires never"));
    }

    #[test]
    fn keys_issue_sends_the_named_capabilities() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(POST)
                .path(format!("/v1/apps/{APP}/keys"))
                .json_body(serde_json::json!({"name": "backend", "capabilities": ["spaces:read", "runs:start"]}));
            then.status(201).body(
                serde_json::json!({"key": key_json(serde_json::json!({})), "secret": "vam_sk_dev_x"})
                    .to_string(),
            );
        });
        let out = run_vam_against(
            &server,
            &[
                "apps",
                "keys",
                "issue",
                APP,
                "--capability",
                "spaces:read",
                "--capability",
                "runs:start",
            ],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        m.assert();
    }

    #[test]
    fn spaces_list_show_and_get_or_create_call_the_app_routes() {
        let server = MockServer::start();
        let list = server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path(format!("/v1/apps/{APP}/spaces"))
                .query_param("pageSize", "2");
            then.status(200).body(
                serde_json::json!({"spaces": [{"spaceId": "sp_abc", "name": "untitled", "appId": APP, "lastActiveAt": "2026-01-01T00:00:00Z"}]})
                    .to_string(),
            );
        });
        let out = run_vam_against(
            &server,
            &["apps", "spaces", "list", APP, "--page-size", "2"],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        list.assert();
        let (stdout, _) = text(&out);
        assert!(
            stdout.contains("sp_abc") && stdout.contains("LAST ACTIVE"),
            "{stdout}"
        );
        let show = server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path(format!("/v1/apps/{APP}/spaces/sp_abc"));
            then.status(200).body(
                serde_json::json!({"spaceId": "sp_abc", "appId": APP, "name": "x", "threads": [{"threadId": "th_1", "name": "t"}]})
                    .to_string(),
            );
        });
        let out = run_vam_against(&server, &["apps", "spaces", "show", APP, "sp_abc"]);
        assert!(out.status.success(), "{:?}", text(&out));
        show.assert();
        assert!(text(&out).0.contains("thread th_1 t"));
        let post = server.mock(|when, then| {
            when.method(POST)
                .path(format!("/v1/apps/{APP}/spaces"))
                .json_body(serde_json::json!({"ref": "customer-1", "label": "Acme"}));
            then.status(201)
                .body(serde_json::json!({"spaceId": "sp_new", "appId": APP}).to_string());
        });
        let out = run_vam_against(
            &server,
            &[
                "apps",
                "spaces",
                "get-or-create",
                APP,
                "customer-1",
                "--label",
                "Acme",
            ],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        post.assert();
        assert!(text(&out).0.contains("space sp_new"));
    }

    #[test]
    fn pin_and_runs_list_call_the_app_routes() {
        let server = MockServer::start();
        let pin = server.mock(|when, then| {
            when.method(httpmock::Method::PUT)
                .path(format!("/v1/apps/{APP}/version"))
                .json_body(serde_json::json!({"agentVersion": "1.1.0"}));
            then.status(200).body(
                serde_json::json!({"appId": APP, "name": "n", "kind": "shared", "agentUrn": "urn:a", "agentVersion": "1.1.0", "ownerUserId": "u"})
                    .to_string(),
            );
        });
        let out = run_vam_against(&server, &["apps", "pin", APP, "1.1.0"]);
        assert!(out.status.success(), "{:?}", text(&out));
        pin.assert();
        assert!(text(&out).0.contains("version 1.1.0"));
        let runs = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/runs")
                .query_param("appId", APP)
                .query_param("spaceId", "sp_abc");
            then.status(200).body(
                serde_json::json!({"statuses": [{"runId": {"urn": "urn:vam:run:x/y/run-1"}, "spaceId": "sp_abc", "state": "RUN_STATE_SUCCEEDED", "appId": APP}]})
                    .to_string(),
            );
        });
        let out = run_vam_against(&server, &["apps", "runs", "list", APP, "--space", "sp_abc"]);
        assert!(out.status.success(), "{:?}", text(&out));
        runs.assert();
        let (stdout, _) = text(&out);
        assert!(
            stdout.contains("run-1") && stdout.contains("succeeded") && stdout.contains("STATE"),
            "{stdout}"
        );
    }

    #[test]
    fn limit_and_stage_call_the_app_routes() {
        let server = MockServer::start();
        let set = server.mock(|when, then| {
            when.method(httpmock::Method::PUT)
                .path(format!("/v1/apps/{APP}/limit"))
                .json_body(serde_json::json!({"policy": "forbid (principal in App::\"x\", action, resource);"}));
            then.status(200).body(
                serde_json::json!({"appId": APP, "seq": 1, "policy": "forbid", "digest": "sha256:ab", "setBy": "u", "setAt": 1})
                    .to_string(),
            );
        });
        let out = run_vam_against(
            &server,
            &[
                "apps",
                "limit",
                "set",
                APP,
                "--policy",
                "forbid (principal in App::\"x\", action, resource);",
            ],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        set.assert();
        assert!(text(&out).0.contains("sha256:ab"));
        let hist = server.mock(|when, then| {
            when.method(GET).path(format!("/v1/apps/{APP}/limit/history"));
            then.status(200).body(
                serde_json::json!({"entries": [{"seq": 1, "digest": "sha256:ab", "setBy": "u", "setAt": 1}]}).to_string(),
            );
        });
        let out = run_vam_against(&server, &["apps", "limit", "show", APP, "--history"]);
        assert!(out.status.success(), "{:?}", text(&out));
        hist.assert();
        assert!(text(&out).0.contains("SEQ"));
        let clear = server.mock(|when, then| {
            when.method(httpmock::Method::DELETE)
                .path(format!("/v1/apps/{APP}/limit"));
            then.status(200).body(r#"{"cleared":true}"#);
        });
        let out = run_vam_against(&server, &["apps", "limit", "clear", APP]);
        assert!(out.status.success(), "{:?}", text(&out));
        clear.assert();
        let stage = server.mock(|when, then| {
            when.method(httpmock::Method::PUT)
                .path(format!("/v1/apps/{APP}/stage"))
                .json_body(serde_json::json!({"stage": "prod"}));
            then.status(200).body(r#"{"stage":"prod"}"#);
        });
        let out = run_vam_against(&server, &["apps", "stage", APP, "prod"]);
        assert!(out.status.success(), "{:?}", text(&out));
        stage.assert();
    }

    #[test]
    fn retention_and_space_keep_and_delete_call_the_app_routes() {
        let server = MockServer::start();
        let set = server.mock(|when, then| {
            when.method(httpmock::Method::PUT)
                .path(format!("/v1/apps/{APP}/retention"))
                .json_body(serde_json::json!({"mode": "idle_ttl", "idleTtlSeconds": 172800}));
            then.status(200)
                .body(r#"{"appId":"x","mode":"idle_ttl","idleTtlSeconds":172800}"#);
        });
        let out = run_vam_against(
            &server,
            &["apps", "retention", "set", APP, "idle_ttl", "--days", "2"],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        set.assert();
        let del = server.mock(|when, then| {
            when.method(httpmock::Method::DELETE)
                .path(format!("/v1/apps/{APP}/spaces/sp_abc"));
            then.status(200).body(r#"{"deleted":true}"#);
        });
        let out = run_vam_against(&server, &["apps", "spaces", "delete", APP, "sp_abc"]);
        assert!(out.status.success(), "{:?}", text(&out));
        del.assert();
    }

    #[test]
    fn quota_and_usage_call_the_app_routes() {
        let server = MockServer::start();
        let set = server.mock(|when, then| {
            when.method(httpmock::Method::PUT)
                .path(format!("/v1/apps/{APP}/quota"))
                .json_body(serde_json::json!({"maxConcurrentRuns": 4}));
            then.status(200)
                .body(r#"{"appId":"x","maxConcurrentRuns":4,"spaceCreatesPerMinute":30}"#);
        });
        let out = run_vam_against(
            &server,
            &["apps", "quota", "set", APP, "--max-concurrent-runs", "4"],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        set.assert();
        let usage = server.mock(|when, then| {
            when.method(GET)
                .path(format!("/v1/apps/{APP}/usage"))
                .query_param("since", "100");
            then.status(200).body(r#"{"appId":"x","spaces":[]}"#);
        });
        let out = run_vam_against(&server, &["apps", "usage", APP, "--since", "100"]);
        assert!(out.status.success(), "{:?}", text(&out));
        usage.assert();
    }

    #[test]
    fn app_secrets_set_list_and_rm_call_the_app_routes() {
        let server = MockServer::start();
        let set = server.mock(|when, then| {
            when.method(httpmock::Method::PUT)
                .path(format!("/v1/apps/{APP}/secrets/api-token"))
                .json_body(serde_json::json!({"value": "s3cret"}));
            then.status(200)
                .body(r#"{"name":"api-token","kind":"inference","fingerprint":"ab12"}"#);
        });
        let out = run_vam_against(
            &server,
            &[
                "apps",
                "secrets",
                "set",
                APP,
                "api-token",
                "--value",
                "s3cret",
            ],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        set.assert();
        assert!(!text(&out).0.contains("s3cret"));
        let list = server.mock(|when, then| {
            when.method(GET).path(format!("/v1/apps/{APP}/secrets"));
            then.status(200).body(
                r#"{"secrets":[{"name":"api-token","kind":"inference","fingerprint":"ab12"}]}"#,
            );
        });
        let out = run_vam_against(&server, &["apps", "secrets", "list", APP]);
        assert!(out.status.success(), "{:?}", text(&out));
        list.assert();
        assert!(text(&out).0.contains("api-token") && text(&out).0.contains("FINGERPRINT"));
        let rm = server.mock(|when, then| {
            when.method(httpmock::Method::DELETE)
                .path(format!("/v1/apps/{APP}/secrets/api-token"));
            then.status(200).body(r#"{"name":"api-token"}"#);
        });
        let out = run_vam_against(&server, &["apps", "secrets", "rm", APP, "api-token"]);
        assert!(out.status.success(), "{:?}", text(&out));
        rm.assert();
    }

    #[test]
    fn keys_list_prints_state_and_never_a_secret() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path(format!("/v1/apps/{APP}/keys"));
            then.status(200).body(
                serde_json::json!({"keys": [
                    key_json(serde_json::json!({})),
                    key_json(serde_json::json!({"keyId": {"urn": "key-dead"}, "revokedAt": "2026-01-01T00:00:00Z"})),
                    key_json(serde_json::json!({"keyId": {"urn": "key-old"}, "expiresAt": "2001-01-01T00:00:00Z"})),
                ]})
                .to_string(),
            );
        });
        let out = run_vam_against(&server, &["apps", "keys", "list", APP]);
        assert!(out.status.success(), "{:?}", text(&out));
        let (stdout, _) = text(&out);
        let row = |id: &str| {
            stdout
                .lines()
                .find(|l| l.contains(id))
                .unwrap_or("")
                .to_string()
        };
        assert!(row("key-abc").contains("live"), "{stdout}");
        assert!(row("key-dead").contains("revoked"), "{stdout}");
        assert!(row("key-old").contains("expired"), "{stdout}");
        assert!(!stdout.contains("secret"));
    }

    #[test]
    fn reassign_puts_the_user_and_says_to_reassign_before_deactivating() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(httpmock::Method::PUT)
                .path(format!("/v1/apps/{APP}/owner"))
                .json_body(serde_json::json!({"userId": "bob", "revokeKeys": true}));
            then.status(200).body(
                serde_json::json!({
                    "app": serde_json::from_str::<serde_json::Value>(&app_json(serde_json::json!({"ownerUserId": "bob"}))).unwrap(),
                    "keys": [key_json(serde_json::json!({"revokedAt": "2026-01-01T00:00:00Z"}))],
                    "spacesMoved": 2, "grantsRevoked": 1
                })
                .to_string(),
            );
        });
        let out = run_vam_against(
            &server,
            &["apps", "reassign", APP, "--to", "bob", "--revoke-keys"],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        m.assert();
        let (stdout, _) = text(&out);
        assert!(stdout.contains("owner bob"), "{stdout}");
        assert!(
            stdout.contains("spaces moved 2") && stdout.contains("grants revoked 1"),
            "{stdout}"
        );
        assert!(stdout.contains("key key-abc revoked"), "{stdout}");
        assert!(
            stdout.contains("Reassign before deactivating the previous owner"),
            "{stdout}"
        );
    }

    #[test]
    fn reassign_with_keep_keys_sends_false_and_without_a_choice_is_refused() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(httpmock::Method::PUT)
                .path(format!("/v1/apps/{APP}/owner"))
                .json_body(serde_json::json!({"userId": "bob", "revokeKeys": false}));
            then.status(200).body(
                serde_json::json!({"app": serde_json::from_str::<serde_json::Value>(&app_json(serde_json::json!({}))).unwrap(),
                    "keys": [key_json(serde_json::json!({}))]})
                .to_string(),
            );
        });
        let out = run_vam_against(
            &server,
            &["apps", "reassign", APP, "--to", "bob", "--keep-keys"],
        );
        assert!(out.status.success(), "{:?}", text(&out));
        m.assert();
        assert!(text(&out).0.contains("live, moved with the App"));
        let out = run_vam_against(&server, &["apps", "reassign", APP, "--to", "bob"]);
        assert!(!out.status.success());
        assert!(text(&out).1.contains("--keep-keys"), "{:?}", text(&out));
    }
}

/// Runs `vam apps spaces delete app_1 sp_1` against an answer; its exit code, stdout and stderr.
fn delete_space(choice: &[&str], status: u16, body: &str) -> (bool, String, String) {
    let server = MockServer::start();
    let asked = server.mock(|when, then| {
        let when = when
            .method(httpmock::Method::DELETE)
            .path("/v1/apps/app_1/spaces/sp_1");
        match choice {
            [_, value] => when.query_param("appData", *value),
            _ => when.query_param_missing("appData"),
        };
        then.status(status)
            .header("content-type", "application/json")
            .body(body);
    });
    let dir = tempfile::tempdir().unwrap();
    let url = server.base_url();
    let mut args = vec!["--host", &url, "--token", "vam_sk_test", "apps", "spaces"];
    args.extend(["delete", "app_1", "sp_1"]);
    args.extend(choice);
    let output = run_vam(dir.path(), &args);
    asked.assert();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (
        output.status.success(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

#[test]
fn deleting_a_space_with_app_data_asks_for_the_choice() {
    let needed = r#"{"code":"Aborted","errorCode":"app_data_choice_needed","apps":2,
        "message":"this workspace has 2 apps with data","choices":["keep","delete"]}"#;
    let (ok, _, stderr) = delete_space(&[], 409, needed);
    assert!(!ok);
    for part in [
        "2 apps with data",
        "vam apps spaces delete app_1 sp_1 --app-data keep",
        "vam apps spaces delete app_1 sp_1 --app-data delete",
    ] {
        assert!(stderr.contains(part), "{part}: {stderr}");
    }
    let kept = r#"{"spaceId":"sp_1","deleted":false,"emptied":true,"appsKept":2}"#;
    let (ok, stdout, _) = delete_space(&["--app-data", "keep"], 200, kept);
    assert!(
        ok && stdout.contains("2 apps and their data stay"),
        "{stdout}"
    );
    let gone = r#"{"spaceId":"sp_1","deleted":true}"#;
    for choice in [&["--app-data", "delete"][..], &[]] {
        let (ok, stdout, _) = delete_space(choice, 200, gone);
        assert!(ok && stdout.contains("sp_1 erased"), "{stdout}");
    }
}

#[test]
fn a_failed_space_delete_lists_the_apps() {
    let failed = r#"{"code":"Unavailable","errorCode":"app_data_not_saved","reason":"disk_full",
        "message":"the workspace was not deleted","deletedPageIds":["pg_a","pg_b"],
        "failedPageId":"pg_c"}"#;
    let (ok, _, stderr) = delete_space(&["--app-data", "delete"], 503, failed);
    assert!(!ok);
    for part in ["pg_a, pg_b", "Failed at app: pg_c", "disk_full"] {
        assert!(stderr.contains(part), "{part}: {stderr}");
    }
    let begun = r#"{"code":"Aborted","errorCode":"app_data_delete_begun","message":"begun",
        "deletedPageIds":[]}"#;
    let (ok, _, stderr) = delete_space(&["--app-data", "keep"], 409, begun);
    assert!(!ok);
    assert!(stderr.contains("Apps already deleted: none"), "{stderr}");
    assert!(stderr.contains("sp_1 --app-data delete"), "{stderr}");
}

// ---- vam node copies ---------------------------------------------------------------------------

#[path = "common/copies.rs"]
mod copies;

use copies::{no_settings, working_settings, PretendNode};
use serde_json::{json, Value};
use vam_cli::cmd::node_copies::{lines, new_key, set, SetArgs, Terminal};

/// Stands in for a person at a terminal. `answers` go first; after them it answers rightly.
#[derive(Default)]
struct Person {
    away: bool,
    answers: Vec<&'static str>,
    questions: Vec<String>,
    shown: String,
    key: Option<String>,
    cleared: usize,
}

impl Terminal for Person {
    fn is_there(&self) -> bool {
        !self.away
    }
    fn show(&mut self, text: &str) -> anyhow::Result<()> {
        self.shown.push_str(text);
        self.shown.push('\n');
        self.key = self.key.take().or_else(|| copies::key_in(&self.shown));
        Ok(())
    }
    fn ask(&mut self, question: &str) -> anyhow::Result<String> {
        self.questions.push(question.to_string());
        if !self.answers.is_empty() {
            return Ok(self.answers.remove(0).to_string());
        }
        match &self.key {
            Some(key) => Ok(copies::right_answer(key, question)),
            None => Ok("yes".into()),
        }
    }
    fn clear(&mut self) -> anyhow::Result<()> {
        self.cleared += 1;
        Ok(())
    }
}

fn copies_client(node: &PretendNode) -> Client {
    let config = ResolvedConfig {
        host: node.url.clone(),
        api_key: "vam_sk_test".into(),
    };
    Client::new(&config).unwrap()
}

fn make_key(node: &PretendNode, person: &mut Person) -> anyhow::Result<()> {
    vam_cli::output::set_json(false);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(new_key(&copies_client(node), person, &node.url, true))
}

fn change(node: &PretendNode, person: &mut Person, args: SetArgs) -> anyhow::Result<Value> {
    vam_cli::output::set_json(false);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let answer = runtime.block_on(set(&copies_client(node), person, &args))?;
    Ok(serde_json::from_str(&answer).unwrap())
}

/// DS-R607. The real program with its output sent elsewhere, and `--json`.
#[test]
fn new_key_needs_a_terminal() {
    let node = PretendNode::start(no_settings());
    for more in [&[][..], &["--json"][..]] {
        let out = Command::new(env!("CARGO_BIN_EXE_vam"))
            .args(["--host", &node.url, "--token", "vam_sk_test"])
            .args(more)
            .args(["node", "copies", "new-key", "--on-this-computer"])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        let said = [out.stdout, out.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        assert!(said.contains("only on a terminal"), "{said}");
        assert!(!said.contains("AGE-SECRET-KEY"));
    }
    assert!(node.state.lock().unwrap().requests.is_empty());
}

/// DS-R607.
#[test]
fn new_key_refuses_on_the_vam_machine() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    vam_cli::output::set_json(false);
    let node = PretendNode::start(no_settings());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut person = Person::default();
    let done = runtime.block_on(new_key(
        &copies_client(&node),
        &mut person,
        &node.url,
        false,
    ));
    let error = done.unwrap_err().to_string();
    assert!(error.contains("--on-this-computer"), "{error}");
    assert!(person.key.is_none());
    assert!(node.state.lock().unwrap().requests.is_empty());

    make_key(&node, &mut person).unwrap();
    assert!(person.shown.contains("could have read the key"));
}

/// DS-R608.
#[test]
fn new_key_asks_for_two_parts_of_the_key() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let node = PretendNode::start(no_settings());
    let mut person = Person {
        answers: vec!["AAAAAA", ""],
        ..Default::default()
    };
    make_key(&node, &mut person).unwrap();
    // Two wrong ones, the right end, the right middle.
    assert_eq!(person.questions.len(), 4);
    assert!(person.questions[2].contains("last 6"));
    assert!(person.questions[3].contains("6 characters that come after"));
    for words in [
        "open every app's data",
        "Without this key nobody can open the copies, Squrell included",
        "two trusted people",
        "address, region, bucket and folder, and a way to a new storage password",
        "Clear the terminal's scrollback",
    ] {
        assert!(person.shown.contains(words), "{words}");
    }
    assert_eq!((person.cleared, node.changes()), (1, 2));

    let node = PretendNode::start(no_settings());
    let mut person = Person {
        answers: vec!["AAAAAA", "", "the key"],
        ..Default::default()
    };
    let error = make_key(&node, &mut person).unwrap_err().to_string();
    assert!(error.contains("Nothing was sent"), "{error}");
    assert_eq!((person.cleared, node.changes()), (1, 0));
}

/// DS-R608.
#[test]
fn a_second_key_asks_first() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let node = PretendNode::start(working_settings());
    let mut person = Person {
        answers: vec!["no"],
        ..Default::default()
    };
    let error = make_key(&node, &mut person).unwrap_err().to_string();
    assert!(error.contains("nothing was changed"), "{error}");
    assert!(person.shown.contains("removes the old copy app by app"));
    assert!(person.shown.contains("Keep the old key until"));
    assert!(person.key.is_none(), "a key was made before the yes");
    assert_eq!(node.changes(), 0);

    let mut person = Person::default();
    make_key(&node, &mut person).unwrap();
    let sent = &node.bodies("PUT /v1/node/copies ")[0];
    let today = working_settings();
    assert_eq!(sent["storage"], today["storage"]);
    assert_eq!(sent["enabled"], true);
    assert_eq!(sent["basedOn"], today["updatedAt"]);
    assert_ne!(sent["key"], today["key"]);
}

/// DS-R608: what it says at the end is what VAM says, not what it sent.
#[test]
fn new_key_reads_the_settings_back() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let node = PretendNode::start(no_settings());
    let mut person = Person::default();
    make_key(&node, &mut person).unwrap();
    assert!(person.shown.contains("VAM uses this key now"));
    let requests = node.state.lock().unwrap().requests.clone();
    assert!(requests.last().unwrap().starts_with("GET /v1/node/copies "));

    // VAM refuses it.
    let node = PretendNode::start(no_settings());
    let refusal = json!({
        "errorCode": "copies_settings_changed", "message": "changed", "retryable": false,
    });
    node.state.lock().unwrap().refuse = Some((409, refusal));
    let mut person = Person::default();
    let error = make_key(&node, &mut person).unwrap_err().to_string();
    assert!(
        error.contains("changed the settings at the same moment"),
        "{error}"
    );
    assert!(person.shown.contains("VAM doesn't use this key"));

    // VAM can't be asked any more.
    let node = PretendNode::start(no_settings());
    node.state.lock().unwrap().reads = Some(1);
    let mut person = Person::default();
    make_key(&node, &mut person).unwrap_err();
    assert!(person
        .shown
        .contains("It isn't known whether VAM uses this key"));
    assert!(person.shown.contains("Keep the key"));
}

/// DS-R607: the real program on a real terminal. What it shows, what is on the screen after the
/// clearing, and every file it wrote.
#[cfg(target_os = "linux")]
#[test]
fn new_key_on_a_real_terminal() {
    use std::io::{Read, Write};
    let node = PretendNode::start(no_settings());
    let home = tempfile::tempdir().unwrap();
    let command = format!(
        "{} --host {} --token vam_sk_test node copies new-key --on-this-computer",
        env!("CARGO_BIN_EXE_vam"),
        node.url
    );
    let mut child = Command::new("script")
        .args(["-qec", &command, "/dev/null"])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("TMPDIR", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("RUST_LOG", "trace")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut keyboard = child.stdin.take().unwrap();
    let mut screen = child.stdout.take().unwrap();
    let (mut shown, mut read, mut asked) = (String::new(), [0; 4096], 0);
    loop {
        let more = screen.read(&mut read).unwrap_or(0);
        if more == 0 {
            break;
        }
        shown.push_str(&String::from_utf8_lossy(&read[..more]));
        let questions = ["where you saved it: ", " in it: "];
        if asked < 2 && shown.ends_with(questions[asked]) {
            let key = copies::key_in(&shown).unwrap();
            let question = shown.lines().last().unwrap();
            writeln!(keyboard, "{}", copies::right_answer(&key, question)).unwrap();
            asked += 1;
        }
    }
    assert!(child.wait().unwrap().success(), "asked {asked} questions");
    let (before, after) = shown.split_once("\x1b[3J").unwrap();
    let key = copies::key_in(before).unwrap();
    let secret = &key["AGE-SECRET-KEY-1".len()..];
    assert_eq!(shown.matches(secret).count(), 1, "shown more than once");
    assert!(!after.contains("AGE-SECRET-KEY") && after.contains("VAM uses this key now"));
    let requests = node.state.lock().unwrap().requests.join("\n");
    assert!(!requests.to_uppercase().contains(&secret[..8]));
    assert_eq!(node.changes(), 2);
    let mut folders = vec![home.path().to_path_buf()];
    while let Some(folder) = folders.pop() {
        for file in std::fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).to_uppercase();
            assert!(!text.contains(&secret[..8]), "{path:?}");
        }
    }
}

/// DS-R644.
#[test]
fn copies_set_lays_changes_over_the_settings() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let node = PretendNode::start(working_settings());
    let mut away = Person {
        away: true,
        ..Default::default()
    };
    let args = SetArgs {
        region: Some("eu-west-1".into()),
        password_ref: Some("copies/new-password".into()),
        forget_older: vec!["vam/9c1f".into()],
        ..Default::default()
    };
    change(&node, &mut away, args).unwrap();
    let mut storage = working_settings()["storage"].clone();
    storage["region"] = json!("eu-west-1");
    storage["secretKeyRef"] = json!("copies/new-password");
    let sent = json!({
        "enabled": true, "storage": storage, "key": { "recipient": "age1old" },
        "basedOn": "2026-12-24T17:00:00Z", "forgetOlder": ["vam/9c1f"],
    });
    assert_eq!(node.bodies("PUT /v1/node/copies "), [sent]);

    // Starting over asks first, and never without a person.
    let start_over = || SetArgs {
        start_over: true,
        ..Default::default()
    };
    let error = change(&node, &mut away, start_over()).unwrap_err();
    assert!(error.to_string().contains("needs a terminal"), "{error}");
    let mut person = Person {
        answers: vec!["n"],
        ..Default::default()
    };
    change(&node, &mut person, start_over()).unwrap_err();
    assert!(person.shown.contains("Later deletes don't reach it"));
    assert_eq!(node.changes(), 1);
    change(&node, &mut Person::default(), start_over()).unwrap();
    assert_eq!(node.bodies("PUT /v1/node/copies ")[1]["startOver"], true);

    // The first time everything has to be named, and nothing is sent before that.
    let node = PretendNode::start(no_settings());
    let args = SetArgs {
        on: true,
        endpoint: Some("https://storage.example".into()),
        region: Some("auto".into()),
        ..Default::default()
    };
    let error = change(&node, &mut away, args).unwrap_err().to_string();
    for flag in ["--bucket", "--folder", "--access-key-id", "--password-ref"] {
        assert!(error.contains(flag), "{error}");
    }
    assert!(!error.contains("--region"), "{error}");
    let error = change(&node, &mut away, SetArgs::default()).unwrap_err();
    assert!(error.to_string().contains("nothing to change"), "{error}");
    assert_eq!(node.changes(), 0);

    // An org admin doesn't see the place, so must not send half of it.
    let mut admins = working_settings();
    for field in ["storage", "key", "olderCopies"] {
        admins.as_object_mut().unwrap().remove(field);
    }
    let node = PretendNode::start(admins);
    let off = SetArgs {
        off: true,
        ..Default::default()
    };
    let error = change(&node, &mut away, off).unwrap_err().to_string();
    assert!(error.contains("only the operator"), "{error}");
    assert_eq!(node.changes(), 0);
}

/// The reason of a failed test is told in plain words (DS-R602).
#[test]
fn copies_set_says_why_the_storage_was_refused() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let node = PretendNode::start(working_settings());
    let refusal = json!({
        "errorCode": "copies_test_failed", "reason": "no_safe_replace",
        "storageCode": "Not\u{1b}[2JImplemented", "message": "failed", "retryable": false,
    });
    node.state.lock().unwrap().refuse = Some((422, refusal));
    let args = SetArgs {
        bucket: Some("other".into()),
        ..Default::default()
    };
    let error = change(&node, &mut Person::default(), args).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Wrong: VAM tried the storage and the storage can't replace a file only if nobody changed \
         it, so VAM can't use it safely (the storage said Not[2JImplemented).\n\
         Fix: put that right, then run the command again. Nothing was changed."
    );
}

fn shown(settings: &Value) -> String {
    lines(settings).join("\n")
}

/// DS-R644.
#[test]
fn copies_show_in_plain_words() {
    let first = shown(&no_settings());
    assert!(first.starts_with("Copies are off."), "{first}");
    assert!(first.contains("none yet, make one with `vam node copies new-key`"));

    let mut now = working_settings();
    let text = shown(&now);
    for words in [
        "Copies are on and working.",
        "https://storage.example",
        "the stored secret copies/storage-password",
        "age1old",
        "everything was copied at 2026-12-24T18:07:11Z",
    ] {
        assert!(text.contains(words), "{words}\n{text}");
    }
    now["state"] = json!("stopped");
    now["appsWaiting"] = json!(3);
    now["deletionsWaiting"] = json!(1);
    now["lastError"] = json!({
        "code": "refused", "at": "2026-12-24T19:07:11Z", "storageCode": "AccessDenied",
    });
    let text = shown(&now);
    for words in [
        "Nothing got through for an hour or longer",
        "Apps waiting        3",
        "Deletions waiting   1",
        "Last error: the storage refused the access key or the password (the storage said \
         AccessDenied), at 2026-12-24T19:07:11Z.",
    ] {
        assert!(text.contains(words), "{words}\n{text}");
    }
    now["state"] = json!("taken_over");
    assert!(shown(&now).contains("brought back on another machine"));
    now["lastError"]["code"] = json!("a_new_one");
    assert!(shown(&now).contains("Last error: no reason given"));

    // What an org admin gets has no place and no key, and nothing is made up for them.
    for field in ["storage", "key", "olderCopies"] {
        now.as_object_mut().unwrap().remove(field);
    }
    let text = shown(&now);
    assert!(
        !text.contains("Storage") && !text.contains("Public key"),
        "{text}"
    );
}

/// DS-R644.
#[test]
fn copies_off_says_what_stays() {
    let _process = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut settings = working_settings();
    settings["deletionsWaiting"] = json!(2);
    let node = PretendNode::start(settings);
    let off = SetArgs {
        off: true,
        ..Default::default()
    };
    let answer = change(&node, &mut Person::default(), off).unwrap();
    assert_eq!(node.bodies("PUT /v1/node/copies ")[0]["enabled"], false);
    let text = shown(&answer);
    assert!(
        text.contains(
            "What was sent stays on the storage, and so does the data of 2 deleted apps that waits \
             to be removed there: https://storage.example, bucket acme-vam, folder vam."
        ),
        "{text}"
    );
}

/// DS-R605.
#[test]
fn copies_show_warns_about_old_files() {
    let mut now = working_settings();
    assert!(!shown(&now).contains("keeps old files"));
    now["storageKeepsOldFiles"] = json!(true);
    let text = shown(&now);
    assert!(text.contains("deleted data would stay there"), "{text}");
    assert!(
        text.contains("Turn off versioning for the bucket"),
        "{text}"
    );
}

/// DS-R636.
#[test]
fn copies_show_names_older_copies() {
    let mut now = working_settings();
    let older = |why: &str, deleted: u64| {
        json!({
            "endpoint": "https://old.example", "bucket": "old", "path": "vam/9c1f", "why": why,
            "since": null, "deletedInside": deleted,
        })
    };
    for why in ["moved", "started_over", "restored"] {
        now["olderCopies"] = json!([older(why, 1)]);
        let text = shown(&now);
        for words in [
            "https://old.example, bucket old, folder vam/9c1f, with the data of 1 deleted app in it",
            "delete that folder on the storage yourself",
            "`vam node copies set --forget-older vam/9c1f`",
        ] {
            assert!(text.contains(words), "{why}: {words}\n{text}");
        }
    }
    now["olderCopies"] = json!([older("moved", 0)]);
    let text = shown(&now);
    assert!(text.contains("still holds app data. Later deletes don't reach it"));
    // VAM removes this one itself, and another machine that one. Nobody is told to delete them.
    for why in ["new_key", "taken_over", "unknown", "something new"] {
        now["olderCopies"] = json!([older(why, 0)]);
        assert!(!shown(&now).contains("yourself"), "{why}");
    }
}

/// DS-R622, R639, R646.
#[test]
fn copies_show_says_what_is_not_copied() {
    let mut now = working_settings();
    let left_out = "The copies are not a full backup of VAM. Not in them: chats, other workspace \
                    files, connections, stored passwords, API keys, statistics of share pages, \
                    pins, older published versions, calls of apps, and apps without data.";
    assert!(shown(&now).contains(left_out) && shown(&no_settings()).contains(left_out));
    now["problems"] = json!([
        { "pageId": "pg_1", "code": "too_large", "versionsNotCopied": 1 },
        { "pageId": "pg_2", "code": "data_unreadable", "versionsNotCopied": null },
        { "pageId": null, "code": "records_missing", "versionsNotCopied": null },
    ]);
    let text = shown(&now);
    for words in [
        "- app pg_1: a version is too large to copy. Not in the copy: 1 version.",
        "- app pg_2: the app's data here can't be read. How many versions are missing can't be read.",
        "- a copy that belongs to no app here: VAM has lost its record",
    ] {
        assert!(text.contains(words), "{words}\n{text}");
    }
}
