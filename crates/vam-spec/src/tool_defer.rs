//! Deferred tools on a request (tool search TS2).
//!
//! The guest sends every held-back tool with `deferred: true` and names the tools a tool result
//! loaded in that message's `tool_references`. Only the Anthropic provider uses both as they are
//! (`defer_loading`, `tool_reference`). Every other provider renders the request the way tool
//! search worked before (TS1): the tools it offers are the plain ones, then each deferred tool a
//! message references, in order of first reference. This is the one place that does it, for the
//! OpenAI-compatible and OpenRouter providers and for the mock and its script matcher.

use crate::v1::{ChatMessage, InferenceRequest, ToolSpec};

/// Starts the error text of a request whose `tool_references` do not check out.
pub const TOOL_REFERENCES_INVALID: &str = "tool_references_invalid";

/// The host's check of the references a guest sends (TS-R16), after the advertised-tools filter:
/// each one names a tool still in `tools`, and sits on a tool message. The guest is untrusted.
pub fn check_references(messages: &[ChatMessage], tools: &[ToolSpec]) -> Result<(), String> {
    for (index, message) in messages.iter().enumerate() {
        if message.tool_references.is_empty() {
            continue;
        }
        if message.role != "tool" {
            return Err(format!(
                "message {index}: tool_references on a {} message; only a tool result may carry them",
                message.role
            ));
        }
        if let Some(name) = message
            .tool_references
            .iter()
            .find(|name| !tools.iter().any(|t| &t.name == *name))
        {
            return Err(format!(
                "message {index}: tool_references names '{name}', which is not in this request's tools"
            ));
        }
    }
    Ok(())
}

/// The tools a provider without deferred loading offers for this request, all with `deferred`
/// cleared. A request with no deferred tool comes back as it was.
pub fn rendered_tools(tools: &[ToolSpec], messages: &[ChatMessage]) -> Vec<ToolSpec> {
    let mut out: Vec<ToolSpec> = tools.iter().filter(|t| !t.deferred).cloned().collect();
    if out.len() == tools.len() {
        return out;
    }
    for name in messages.iter().flat_map(|m| &m.tool_references) {
        if out.iter().any(|t| &t.name == name) {
            continue;
        }
        if let Some(spec) = tools.iter().find(|t| &t.name == name) {
            let mut spec = spec.clone();
            spec.deferred = false;
            out.push(spec);
        }
    }
    out
}

/// Whether the request holds any deferred tool.
pub fn has_deferred(tools: &[ToolSpec]) -> bool {
    tools.iter().any(|t| t.deferred)
}

/// The request as a provider without deferred loading sends it (TS-R18, and the Anthropic
/// fallback of TS-R19): [`rendered_tools`] for `tools`, no `tool_references` on the messages. A
/// request with no deferred tool is returned as it came.
pub fn render_request(request: InferenceRequest) -> InferenceRequest {
    if !has_deferred(&request.tools) {
        return request;
    }
    InferenceRequest {
        tools: rendered_tools(&request.tools, &request.messages),
        messages: without_references(&request.messages),
        ..request
    }
}

/// The messages with every `tool_references` emptied: what a provider that sends no reference
/// puts on the wire.
pub fn without_references(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    messages
        .iter()
        .map(|m| {
            let mut m = m.clone();
            m.tool_references.clear();
            m
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, deferred: bool) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            deferred,
            ..Default::default()
        }
    }

    fn result(refs: &[&str]) -> ChatMessage {
        ChatMessage {
            role: "tool".into(),
            tool_references: refs.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    fn names(tools: &[ToolSpec]) -> Vec<&str> {
        tools.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn deferred_tools_appear_after_the_plain_ones_in_order_of_first_reference() {
        let tools = [
            tool("find_tools", false),
            tool("a", true),
            tool("b", true),
            tool("c", true),
            tool("run", false),
        ];
        let messages = [result(&["c"]), result(&["a", "c"])];
        let out = rendered_tools(&tools, &messages);
        assert_eq!(names(&out), ["find_tools", "run", "c", "a"]);
        assert!(out.iter().all(|t| !t.deferred));
    }

    #[test]
    fn a_request_without_deferred_tools_is_unchanged() {
        let tools = [tool("x", false), tool("y", false)];
        let out = rendered_tools(&tools, &[result(&["y", "zzz"])]);
        assert_eq!(out, tools);
    }

    #[test]
    fn references_check_names_and_roles() {
        let tools = [tool("a", true)];
        assert!(check_references(&[result(&["a"])], &tools).is_ok());
        assert!(check_references(&[result(&["b"])], &tools)
            .unwrap_err()
            .contains("tool_references names 'b'"));
        let mut user = result(&["a"]);
        user.role = "user".into();
        assert!(check_references(&[user], &tools)
            .unwrap_err()
            .contains("only a tool result"));
    }

    #[test]
    fn an_unknown_reference_is_ignored() {
        let tools = [tool("x", false), tool("a", true)];
        let out = rendered_tools(&tools, &[result(&["nope"])]);
        assert_eq!(names(&out), ["x"]);
    }
}
