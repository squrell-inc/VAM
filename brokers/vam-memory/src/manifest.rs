//! The broker's manifest, as the operator registers it with `PUT /v1/hosted/brokers` (MB-R1).

/// The manifest body. `recall` and `ingest` are host-only: vamd hides them from the model (MB-R17, MEI-R1).
pub const MANIFEST_JSON: &str = r#"{
  "brokerId": "vam.memory",
  "trustTier": "TRUST_TIER_FIRST_PARTY",
  "secretBindings": [],
  "egressDomains": [],
  "identityRequirement": { "tenantId": true, "userId": true, "agent": true },
  "labels": { "vam.host_only": "recall,ingest" },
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

    #[test]
    fn equals_the_e2e_piece_manifest() {
        for name in ["memory-broker", "memory-broker-shared-app-memory"] {
            let yaml = std::fs::read_to_string(format!(
                "{}/../../e2e/world/{name}.yaml",
                env!("CARGO_MANIFEST_DIR")
            ))
            .expect("piece file");
            let piece: serde_json::Value = serde_yaml::from_str(&yaml).expect("piece yaml");
            assert_eq!(piece["body"]["manifest"], manifest(), "{name}");
        }
    }

    #[test]
    fn ingest_is_host_only() {
        let m = manifest();
        assert_eq!(m["labels"]["vam.host_only"], "recall,ingest");
        let names: Vec<&str> = m["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["toolName"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["remember", "recall", "ingest"]);
        let ingest = &m["tools"][2];
        assert_eq!(ingest["sideEffect"], "SIDE_EFFECT_CLASS_MUTABLE_LOCAL");
        assert_eq!(ingest["effect"]["class"], "EFFECT_CLASS_IDEMPOTENT");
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
