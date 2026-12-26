//! MEB-R4, MEB-R5, MEB-R17 on the model's path: the memory broker's `remember` goes through
//! `invoke_hosted_tool`. The embedding key is resolved per call and withheld or skipped as the
//! spec says; the broker's `usage` key never reaches the model and is recorded against the run.
//! An in-process scripted broker stands in for `vam.memory`; it can only list the echo tool, so
//! the export under test is called `echo.ping` (the code under test keys on the broker id).
#![allow(clippy::result_large_err)]

use std::sync::Arc;
use std::time::Duration;

use prost_types::Struct;
use tempfile::tempdir;
use vam_inference::SessionBudget;
use vam_orchestrator::host_tools::HostToolRegistry;
use vam_orchestrator::hsp::{HspClient, HspEndpoint};
use vam_orchestrator::hsp_echo::{spawn_scripted_invoke_unix, ScriptedInvokeBroker};
use vam_orchestrator::hsp_registry::HspRegistry;
use vam_orchestrator::hsp_store::seed_hsp_skills;
use vam_orchestrator::secrets::{SecretKind, SecretsVault};
use vam_orchestrator::security::SessionSecurityContext;
use vam_orchestrator::session::{builtin_tool_catalog, merge_tool_catalog};
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_security::PolicyMode;
use vam_spec::v1::{
    CapabilityManifest, ExecuteHostToolRequest, ExecuteHostToolResponse, ExecutionLease,
    InvokeRequest, InvokeResponse, ManifestSecretBinding, RegisterRequest, ResourceId, ToolExport,
    ToolIntentRequest, ToolResult,
};
use vam_spec::validation::host_tool_digest;

const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-memory-embedding";
const KEY: &str = "sk-embedding-live-0123456789";

const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/hsp-results";

fn web_agent(enabled: bool) -> vam_spec::v1::AgentSpec {
    vam_spec::v1::AgentSpec {
        resource_id: Some(ResourceId {
            urn: AGENT.to_string(),
        }),
        display_name: "web".to_string(),
        description: "hsp results".to_string(),
        role: "assistant".to_string(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".to_string()),
        ),
        permissions: Some(vam_spec::v1::AgentPermissions {
            web: Some(vam_spec::v1::WebPermissions { enabled }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn manifest(label: Option<&str>) -> CapabilityManifest {
    let mut labels = std::collections::HashMap::new();
    if let Some(label) = label {
        labels.insert("vam.embedding_model".to_string(), label.to_string());
    }
    CapabilityManifest {
        broker_id: "vam.memory".to_string(),
        trust_tier: 2,
        secret_bindings: vec![ManifestSecretBinding {
            logical_name: "embedding-api-key".to_string(),
            vault_key: "openai/api-key".to_string(),
            required: false,
        }],
        egress_domains: vec!["api.openai.com".to_string()],
        tools: vec![ToolExport {
            tool_name: "echo.ping".to_string(),
            side_effect: 0,
            required_secrets: vec!["embedding-api-key".to_string()],
            ..Default::default()
        }],
        labels,
        ..Default::default()
    }
}

fn record(enabled: bool) -> vam_orchestrator::model_records::ModelRow {
    vam_orchestrator::model_records::ModelRow {
        id: "emb".into(),
        source: "operator".into(),
        provider: "openai".into(),
        model_name: "text-embedding-3-small".into(),
        display_name: String::new(),
        endpoint: String::new(),
        secret_ref: String::new(),
        price_input_micro: 20_000,
        price_output_micro: 0,
        price_cache_read_micro: 0,
        price_cache_write_micro: 0,
        price_cache_write_long_micro: 0,
        context_window: 0,
        embedding_dimensions: 1536,
        supports_tools: false,
        supports_structured_output: false,
        enabled,
        input_modalities: vec!["text".into()],
        output_modalities: vec!["embedding".into()],
        unit_prices: Vec::new(),
    }
}

fn json_to_value(value: &serde_json::Value) -> prost_types::Value {
    use prost_types::value::Kind;
    let kind = match value {
        serde_json::Value::Null => Kind::NullValue(0),
        serde_json::Value::Bool(b) => Kind::BoolValue(*b),
        serde_json::Value::Number(n) => Kind::NumberValue(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(s) => Kind::StringValue(s.clone()),
        serde_json::Value::Array(items) => Kind::ListValue(prost_types::ListValue {
            values: items.iter().map(json_to_value).collect(),
        }),
        serde_json::Value::Object(map) => Kind::StructValue(Struct {
            fields: map
                .iter()
                .map(|(k, v)| (k.clone(), json_to_value(v)))
                .collect(),
        }),
    };
    prost_types::Value { kind: Some(kind) }
}

fn json_struct(value: serde_json::Value) -> Struct {
    match json_to_value(&value).kind {
        Some(prost_types::value::Kind::StructValue(s)) => s,
        _ => Struct::default(),
    }
}

fn lease() -> ExecutionLease {
    ExecutionLease {
        run_id: Some(ResourceId {
            urn: RUN.to_string(),
        }),
        lifecycle_generation: 1,
        ..Default::default()
    }
}

struct Fx {
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<SecretsVault>,
    ctx: SessionSecurityContext,
    registry: HostToolRegistry,
    skills_dir: std::path::PathBuf,
    seen: Arc<std::sync::Mutex<Vec<InvokeRequest>>>,
    _dir: tempfile::TempDir,
}

/// `pinned`: the vault row's pinned destinations. `record`: the model record the label names.
async fn fixture(
    label: Option<&str>,
    record: Option<bool>,
    pinned: &[&str],
    reply: serde_json::Value,
) -> Fx {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let approved = manifest(label);
    store.upsert_hsp_broker_approval(&approved).unwrap();
    if let Some(enabled) = record {
        store
            .put_operator_model("op", self::record(enabled), false)
            .unwrap();
    }
    let vault = SecretsVault::for_tests(store.clone());
    let pinned: Vec<String> = pinned.iter().map(|s| s.to_string()).collect();
    vault
        .put_secret("openai/api-key", KEY, SecretKind::Egress, &pinned, None)
        .unwrap();
    let dir = tempdir().unwrap();
    let sock = dir.path().join("scripted.sock");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    let (_path, _handle) = spawn_scripted_invoke_unix(
        sock.clone(),
        ScriptedInvokeBroker::new(move |req: &InvokeRequest| {
            log.lock().unwrap().push(req.clone());
            Ok(InvokeResponse {
                result: Some(ToolResult {
                    output: Some(json_struct(reply.clone())),
                    error: None,
                }),
                ..Default::default()
            })
        }),
    )
    .unwrap();
    let mut client =
        HspClient::connect_with_timeout(HspEndpoint::Unix(sock), Duration::from_secs(2))
            .await
            .unwrap();
    HspRegistry::new(store.as_ref())
        .register_admitted(
            &mut client,
            RegisterRequest {
                broker_id: "vam.memory".to_string(),
                broker_version: "t".to_string(),
                manifest: Some(approved),
            },
        )
        .await
        .unwrap();
    let skills_dir = dir.path().join("skills");
    let session_id = "sess-memory-embedding";
    let _ = store.create_user("local", "local");
    store
        .create_session_with_owner(
            session_id,
            None,
            "vm-test",
            "local--ws-test",
            "storage-default",
            "local",
        )
        .unwrap();
    store
        .publish_agent_draft_with_owner(&web_agent(false), "local")
        .unwrap();
    store
        .release_agent(
            AGENT,
            &vam_spec::v1::Version {
                major: 1,
                ..Default::default()
            },
        )
        .unwrap();
    seed_hsp_skills(&skills_dir, store.as_ref(), true).unwrap();
    let skills: Vec<_> = vam_orchestrator::session::parse_skills_catalog(&skills_dir)
        .into_iter()
        .filter(|entry| !entry.entrypoint.starts_with("hosted:"))
        .collect();
    let hosted = store.list_hsp_catalog_entries(true).unwrap();
    let catalog = merge_tool_catalog(builtin_tool_catalog(), skills, hosted).unwrap();
    store.record_tool_catalog(session_id, &catalog).unwrap();
    let ctx = SessionSecurityContext::new(
        session_id.to_string(),
        AGENT.to_string(),
        r#"
permit (
    principal,
    action == Action::"ExecuteTool",
    resource == Tool::"echo.ping"
);
"#,
        PolicyMode::Enforce,
        1,
        ed25519_dalek::SigningKey::from_bytes(&[42u8; 32]),
        None,
        Arc::new(SessionBudget::new(None)),
    )
    .unwrap()
    .with_effect_key_secret(vam_orchestrator::signing::NodeKeys::ephemeral().effect_key_secret());
    Fx {
        store,
        vault,
        ctx,
        registry: HostToolRegistry::with_test_adapters(),
        skills_dir,
        seen,
        _dir: dir,
    }
}

async fn remember(fx: &Fx) -> ExecuteHostToolResponse {
    let args = json_struct(serde_json::json!({ "text": "I drive a red car" }));
    let intent = fx.ctx.handle_tool_intent_request(
        fx.store.as_ref(),
        ToolIntentRequest {
            lease: Some(lease()),
            tool_name: "echo.ping".to_string(),
            arguments: Some(args.clone()),
            arguments_digest: None,
            script_digest: Some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: host_tool_digest("hosted:vam.memory:echo.ping"),
            }),
            call_id: String::new(),
        },
    );
    assert_eq!(
        intent.disposition,
        vam_spec::v1::tool_intent_response::Disposition::Authorized as i32,
        "{intent:?}"
    );
    fx.ctx
        .handle_execute_host_tool(
            fx.store.as_ref(),
            Some(fx.vault.as_ref()),
            &fx.registry,
            &fx.skills_dir,
            ExecuteHostToolRequest {
                lease: Some(lease()),
                tool_name: "echo.ping".to_string(),
                arguments: Some(args),
                capability_token: intent.capability_token,
                call_id: String::new(),
            },
        )
        .await
}

fn reply() -> serde_json::Value {
    serde_json::json!({
        "result": "Saved f_01HZZZZZZZZZZZZZZZZZZZZZZZ",
        "usage": [{"input_tokens": 1500}, {"input_tokens": 0}]
    })
}

fn usage_rows(fx: &Fx) -> Vec<(String, i64, i64, i64, String)> {
    let report = fx
        .store
        .model_usage(
            vam_orchestrator::model_usage::utc_today(),
            vam_orchestrator::model_usage::utc_today(),
            vam_orchestrator::model_usage::UsageBy::Model,
        )
        .unwrap();
    report
        .rows
        .into_iter()
        .map(|r| (r.model_id, r.calls, r.prompt_tokens, r.cost_micro, r.model))
        .collect()
}

#[tokio::test]
async fn remember_gets_the_key_and_its_usage_is_recorded_and_never_shown() {
    let fx = fixture(Some("emb"), Some(true), &[], reply()).await;
    let resp = remember(&fx).await;
    assert!(resp.error.is_none(), "{resp:?}");
    assert!(
        resp.text_result.contains("Saved f_01"),
        "{}",
        resp.text_result
    );
    assert!(!resp.text_result.contains("usage"), "{}", resp.text_result);
    assert!(!resp.text_result.contains("input_tokens"));
    assert!(!resp.text_result.contains(KEY));
    let seen = fx.seen.lock().unwrap();
    assert_eq!(
        seen[0]
            .resolved_secrets
            .get("embedding-api-key")
            .map(String::as_str),
        Some(KEY)
    );
    drop(seen);
    // Two entries are two calls; 1500 * 20_000 / 1_000_000 = 30.
    assert_eq!(
        usage_rows(&fx),
        vec![(
            "emb".to_string(),
            2,
            1500,
            30,
            "text-embedding-3-small".to_string()
        )]
    );
}

#[tokio::test]
async fn a_refused_key_or_an_unusable_record_sends_no_key_and_still_answers() {
    // The vault row is pinned outside the broker's egress list: refused, call goes on.
    let fx = fixture(Some("emb"), Some(true), &["evil.example.com"], reply()).await;
    let resp = remember(&fx).await;
    assert!(
        resp.error.is_none() && !resp.text_result.starts_with("tool_error"),
        "{resp:?}"
    );
    assert!(fx.seen.lock().unwrap()[0].resolved_secrets.is_empty());
    assert!(!resp.text_result.contains("usage"));
    // A disabled record, a missing record, no label: no key.
    for (label, record) in [
        (Some("emb"), Some(false)),
        (Some("emb"), None),
        (None, Some(true)),
    ] {
        let fx = fixture(label, record, &[], reply()).await;
        let resp = remember(&fx).await;
        assert!(
            resp.error.is_none() && !resp.text_result.starts_with("tool_error"),
            "{resp:?}"
        );
        assert!(fx.seen.lock().unwrap()[0].resolved_secrets.is_empty());
        assert!(!resp.text_result.contains("usage"));
    }
}
