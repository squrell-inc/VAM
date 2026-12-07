//! The two tools, with the side effects the manifest declares. Descriptions and schemas are
//! placeholders until the tools are built (MB-4.3 writes them from the rules).

use vam_spec::v1::tool_spec::ExecutionProvider;
use vam_spec::v1::{HostExecSpec, SideEffectClass, ToolSpec};

pub const REMEMBER: &str = "remember";
pub const RECALL: &str = "recall";

const ADAPTER_ID: &str = "broker-memory";

fn spec(name: &str, description: &str, side_effect: SideEffectClass) -> ToolSpec {
    ToolSpec {
        name: name.to_string(),
        description: description.to_string(),
        input_schema_json: r#"{"type":"object","additionalProperties":true}"#.to_string(),
        execution_provider: Some(ExecutionProvider::HostExec(HostExecSpec {
            adapter_id: ADAPTER_ID.to_string(),
            config: Default::default(),
        })),
        side_effect: side_effect as i32,
        ..Default::default()
    }
}

/// The two tool specs, in manifest order.
pub fn tool_specs() -> Vec<ToolSpec> {
    vec![
        spec(
            REMEMBER,
            "Save, forget, pin or unpin a fact the user told you.",
            SideEffectClass::MutableLocal,
        ),
        spec(
            RECALL,
            "Search saved facts. Only the host calls this.",
            SideEffectClass::ReadOnly,
        ),
    ]
}
