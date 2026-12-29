//! The broker's manifest, as the operator registers it with `PUT /v1/hosted/brokers` (MB-R1).

use serde_json::{json, Value};

use crate::embed::{EmbeddingConfig, KEY_NAME};

/// The manifest label naming the model record the broker embeds with (MEB-R2). vamd reads it to
/// withhold the key when the record is unusable and to price usage. Owner item: the one place
/// this name is written in the broker.
pub const EMBEDDING_MODEL_LABEL: &str = "vam.embedding_model";

/// The manifest to print and register (MEB-R2). Without an embedding config it is
/// [`MANIFEST_JSON`] byte for byte; with one it adds the provider's egress host, the optional
/// `embedding-api-key` binding, `requiredSecrets` on every tool and the model label.
pub fn manifest_json(embedding: Option<&EmbeddingConfig>) -> String {
    let Some(cfg) = embedding else {
        return MANIFEST_JSON.to_string();
    };
    let mut m: Value = serde_json::from_str(MANIFEST_JSON).unwrap_or(Value::Null);
    let info = cfg.provider;
    m["egressDomains"] = json!(info.host.into_iter().collect::<Vec<_>>());
    m["secretBindings"] = json!(info
        .vault_key
        .map(
            |vault_key| json!({ "logicalName": KEY_NAME, "vaultKey": vault_key, "required": false })
        )
        .into_iter()
        .collect::<Vec<_>>());
    m["labels"][EMBEDDING_MODEL_LABEL] = json!(cfg.record_id);
    if let Some(tools) = m["tools"].as_array_mut() {
        // `list` and `change` call no model, so they get no key (ME-R513, ME-R519).
        for tool in tools.iter_mut().filter(|t| {
            ![crate::tools::LIST, crate::tools::CHANGE]
                .iter()
                .any(|name| t["toolName"] == *name)
        }) {
            tool["requiredSecrets"] = json!([KEY_NAME]);
        }
    }
    serde_json::to_string_pretty(&m).unwrap_or_default()
}

/// The manifest body with no embedding config. `recall`, `ingest`, `erase`, `suggest`, `list` and
/// `change` are host-only: vamd hides them from the model (MB-R17, MEI-R1, ME-R115, ME-R519).
pub const MANIFEST_JSON: &str = r#"{
  "brokerId": "vam.memory",
  "trustTier": "TRUST_TIER_FIRST_PARTY",
  "secretBindings": [],
  "egressDomains": [],
  "identityRequirement": { "tenantId": true, "userId": true, "agent": true },
  "labels": { "vam.host_only": "recall,ingest,erase,suggest,list,change" },
  "hooks": [{ "phase": "HOOK_PHASE_ON_REQUEST", "required": false }],
  "tools": [
    {
      "toolName": "remember",
      "sideEffect": "SIDE_EFFECT_CLASS_MUTABLE_LOCAL",
      "effect": { "class": "EFFECT_CLASS_IDEMPOTENT" }
    },
    { "toolName": "recall", "sideEffect": "SIDE_EFFECT_CLASS_READ_ONLY" },
    {
      "toolName": "ingest",
      "sideEffect": "SIDE_EFFECT_CLASS_MUTABLE_LOCAL",
      "effect": { "class": "EFFECT_CLASS_IDEMPOTENT" }
    },
    {
      "toolName": "erase",
      "sideEffect": "SIDE_EFFECT_CLASS_MUTABLE_LOCAL",
      "effect": { "class": "EFFECT_CLASS_IDEMPOTENT" }
    },
    { "toolName": "suggest", "sideEffect": "SIDE_EFFECT_CLASS_READ_ONLY" },
    { "toolName": "list", "sideEffect": "SIDE_EFFECT_CLASS_READ_ONLY" },
    {
      "toolName": "change",
      "sideEffect": "SIDE_EFFECT_CLASS_MUTABLE_LOCAL",
      "effect": { "class": "EFFECT_CLASS_IDEMPOTENT" }
    }
  ]
}"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools;
    use vam_spec::v1::SideEffectClass;

    fn manifest() -> serde_json::Value {
        serde_json::from_str(MANIFEST_JSON).expect("manifest is JSON")
    }

    fn config(provider: &str, dims: u32) -> EmbeddingConfig {
        EmbeddingConfig::from_flags(
            Some("rec-1"),
            Some("text-embedding-3-small"),
            Some(provider),
            Some(dims),
        )
        .unwrap()
        .unwrap()
    }

    fn piece(name: &str) -> serde_json::Value {
        let yaml = std::fs::read_to_string(format!(
            "{}/../../e2e/world/{name}.yaml",
            env!("CARGO_MANIFEST_DIR")
        ))
        .expect("piece file");
        serde_yaml::from_str(&yaml).expect("piece yaml")
    }

    #[test]
    fn equals_the_e2e_piece_manifest() {
        for name in ["memory-broker", "memory-broker-shared-app-memory"] {
            assert_eq!(piece(name)["body"]["manifest"], manifest(), "{name}");
        }
        // The embedding pieces: the manifest of the mock config, started with the same four flags.
        for (name, record) in [
            ("memory-broker-embedding", "mock-embed"),
            ("memory-broker-embedding-similar", "mock-embed-similar"),
        ] {
            let mock = EmbeddingConfig::from_flags(
                Some(record),
                Some("mock-embed"),
                Some("mock"),
                Some(64),
            )
            .unwrap()
            .unwrap();
            let p = piece(name);
            let printed: serde_json::Value =
                serde_json::from_str(&manifest_json(Some(&mock))).unwrap();
            assert_eq!(p["body"]["manifest"], printed, "{name}");
            let args: Vec<&str> = p["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap())
                .collect();
            assert_eq!(
                &args[4..],
                [
                    "--embedding-model-id",
                    record,
                    "--embedding-model",
                    "mock-embed",
                    "--embedding-provider",
                    "mock",
                    "--embedding-dims",
                    "64"
                ]
            );
        }
    }

    #[test]
    fn no_flags_prints_the_m4_manifest() {
        // Byte for byte the const that M4 to M8 print: no flag, no change.
        assert_eq!(manifest_json(None), MANIFEST_JSON);
        let m: serde_json::Value = serde_json::from_str(&manifest_json(None)).unwrap();
        assert_eq!(m["secretBindings"], serde_json::json!([]));
        assert_eq!(m["egressDomains"], serde_json::json!([]));
        assert!(m["labels"].get(EMBEDDING_MODEL_LABEL).is_none());
        assert!(m["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.get("requiredSecrets").is_none()));
    }

    #[test]
    fn embedding_flags_add_egress_binding_and_label() {
        for (provider, host, vault_key) in [
            ("openai", Some("api.openai.com"), "openai/api-key"),
            ("openrouter", Some("openrouter.ai"), "openrouter/api-key"),
            ("vercel", Some("ai-gateway.vercel.sh"), "vercel/api-key"),
            ("mock", None, "mock/api-key"),
        ] {
            let got: serde_json::Value =
                serde_json::from_str(&manifest_json(Some(&config(provider, 1536)))).unwrap();
            assert_eq!(
                got["egressDomains"],
                serde_json::json!(host.into_iter().collect::<Vec<_>>()),
                "{provider}"
            );
            assert_eq!(
                got["secretBindings"],
                serde_json::json!([{
                    "logicalName": "embedding-api-key",
                    "vaultKey": vault_key,
                    "required": false
                }]),
                "{provider}"
            );
            assert_eq!(got["labels"]["vam.embedding_model"], "rec-1");
            assert_eq!(
                got["labels"]["vam.host_only"],
                "recall,ingest,erase,suggest,list,change"
            );
            for tool in got["tools"].as_array().unwrap() {
                let keyless = [tools::LIST, tools::CHANGE]
                    .iter()
                    .any(|name| tool["toolName"] == *name);
                let want = (!keyless).then(|| serde_json::json!(["embedding-api-key"]));
                assert_eq!(tool.get("requiredSecrets"), want.as_ref(), "{tool}");
            }
            // Everything else is the base manifest.
            let mut rest = got.clone();
            let mut base = manifest();
            for m in [&mut rest, &mut base] {
                for k in ["egressDomains", "secretBindings"] {
                    m.as_object_mut().unwrap().remove(k);
                }
                m["labels"]
                    .as_object_mut()
                    .unwrap()
                    .remove("vam.embedding_model");
                for t in m["tools"].as_array_mut().unwrap() {
                    t.as_object_mut().unwrap().remove("requiredSecrets");
                }
            }
            assert_eq!(rest, base, "{provider}");
        }
    }

    #[test]
    fn provider_table_matches_the_catalog_provider_defaults() {
        // Hosts and key names are the ones the inference catalog (and so the model records) use.
        let catalog = vam_inference::catalog::ModelCatalog::new();
        for p in crate::embed::providers::PROVIDERS {
            let entry = catalog
                .entries()
                .filter(|e| e.provider == p.name)
                .min_by(|a, b| a.model_name.cmp(&b.model_name))
                .unwrap_or_else(|| panic!("no catalog entry for {}", p.name));
            assert_eq!(Some(entry.secret_ref.as_str()), p.vault_key, "{}", p.name);
            let host_of = |url: &str| {
                url.split("://")
                    .nth(1)
                    .and_then(|r| r.split('/').next())
                    .map(str::to_string)
            };
            match p.url {
                Some(url) => {
                    assert_eq!(host_of(url), host_of(&entry.endpoint), "{}", p.name);
                    assert_eq!(host_of(url).as_deref(), p.host, "{}", p.name);
                    assert!(url.starts_with("https://") && url.ends_with("/embeddings"));
                }
                None => assert!(p.host.is_none() && p.name == "mock"),
            }
        }
    }

    #[test]
    fn ingest_is_host_only() {
        let m = manifest();
        assert_eq!(
            m["labels"]["vam.host_only"],
            "recall,ingest,erase,suggest,list,change"
        );
        let names: Vec<&str> = m["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["toolName"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["remember", "recall", "ingest", "erase", "suggest", "list", "change"]
        );
        let ingest = &m["tools"][2];
        assert_eq!(ingest["sideEffect"], "SIDE_EFFECT_CLASS_MUTABLE_LOCAL");
        assert_eq!(ingest["effect"]["class"], "EFFECT_CLASS_IDEMPOTENT");
    }

    #[test]
    fn erase_is_host_only() {
        let m = manifest();
        let hidden = m["labels"]["vam.host_only"].as_str().unwrap();
        assert!(hidden.split(',').any(|name| name == tools::ERASE));
        let erase = &m["tools"][3];
        assert_eq!(erase["toolName"], tools::ERASE);
        assert_eq!(erase["sideEffect"], "SIDE_EFFECT_CLASS_MUTABLE_LOCAL");
        assert_eq!(erase["effect"]["class"], "EFFECT_CLASS_IDEMPOTENT");
    }

    #[test]
    fn suggest_is_host_only() {
        let m = manifest();
        let hidden = m["labels"]["vam.host_only"].as_str().unwrap();
        assert!(hidden.split(',').any(|name| name == tools::SUGGEST));
        let suggest = &m["tools"][4];
        assert_eq!(suggest["toolName"], tools::SUGGEST);
        assert_eq!(suggest["sideEffect"], "SIDE_EFFECT_CLASS_READ_ONLY");
    }

    #[test]
    fn list_and_change_are_host_only() {
        let m = manifest();
        let hidden = m["labels"]["vam.host_only"].as_str().unwrap();
        for name in [tools::LIST, tools::CHANGE] {
            assert!(hidden.split(',').any(|hidden| hidden == name), "{name}");
        }
        let change = &m["tools"][6];
        assert_eq!(change["toolName"], tools::CHANGE);
        assert_eq!(change["sideEffect"], "SIDE_EFFECT_CLASS_MUTABLE_LOCAL");
        assert_eq!(change["effect"]["class"], "EFFECT_CLASS_IDEMPOTENT");
        assert_eq!(m["tools"][5]["toolName"], tools::LIST);
        assert_eq!(m["tools"][5]["sideEffect"], "SIDE_EFFECT_CLASS_READ_ONLY");
    }

    #[test]
    fn declares_one_optional_on_request_hook() {
        let m = manifest();
        assert_eq!(
            m["hooks"],
            serde_json::json!([{ "phase": "HOOK_PHASE_ON_REQUEST", "required": false }])
        );
    }

    #[test]
    fn list_tools_side_effects_equal_the_manifest() {
        let m = manifest();
        let want: Vec<(String, i32)> = m["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|t| {
                let name = t["toolName"].as_str().expect("name").to_string();
                let se = match t["sideEffect"].as_str().expect("side effect") {
                    "SIDE_EFFECT_CLASS_READ_ONLY" => SideEffectClass::ReadOnly as i32,
                    "SIDE_EFFECT_CLASS_MUTABLE_LOCAL" => SideEffectClass::MutableLocal as i32,
                    other => panic!("unexpected side effect {other}"),
                };
                (name, se)
            })
            .collect();
        let got: Vec<(String, i32)> = tools::tool_specs(&crate::rules::Rules::default())
            .into_iter()
            .map(|t| (t.name, t.side_effect))
            .collect();
        assert_eq!(got, want);
    }
}
