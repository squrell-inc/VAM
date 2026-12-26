//! Tool calls a model wrote as JSON in its reply text instead of as native
//! calls. One parser for host and guest: the host recorder normalizes a logged
//! response exactly as the guest does, so the log equals the next request.
//!
//! Both sides pass the names of the tools the guest sent with that request, held-back ones
//! included and before the host removes any (TU-R332): a JSON object whose only tool key is
//! `name` is a call only if it names one of them or carries tool inputs (TU-R330).

use crate::thread_context::WireToolCall;

/// The calls written as JSON in `text`. `sent_tools` are the names of the tools sent with the
/// request this text answers.
pub fn extract_tool_calls_from_text(
    text: &str,
    sent_tools: &[impl AsRef<str>],
) -> Vec<WireToolCall> {
    let mut calls = Vec::new();
    let mut search_from = 0usize;
    let mut call_idx = 0usize;
    while search_from < text.len() {
        let Some(rel_start) = text[search_from..].find('{') else {
            break;
        };
        let start = search_from + rel_start;
        let Some((json_str, consumed)) = extract_balanced_json_object(&text[start..]) else {
            search_from = start + 1;
            continue;
        };
        if let Some(tc) = parse_text_tool_json(json_str, call_idx, sent_tools) {
            calls.push(tc);
            call_idx += 1;
        }
        search_from = start + consumed;
    }
    calls
}

fn extract_balanced_json_object(input: &str) -> Option<(&str, usize)> {
    let bytes = input.as_bytes();
    if *bytes.first()? != b'{' {
        return None;
    }
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&input[..=i], i + 1));
                }
            }
            _ => {}
        }
    }
    None
}

/// Tool inputs: a `tool_input` of any shape, or an object (or a string that holds one) under
/// `arguments`, `args` or `parameters`.
fn has_tool_inputs(obj: &serde_json::Map<String, serde_json::Value>) -> bool {
    obj.contains_key("tool_input")
        || ["arguments", "args", "parameters"]
            .iter()
            .filter_map(|key| obj.get(*key))
            .any(|value| match value {
                serde_json::Value::Object(_) => true,
                serde_json::Value::String(text) => {
                    serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(text).is_ok()
                }
                _ => false,
            })
}

fn parse_text_tool_json(
    json_str: &str,
    idx: usize,
    sent_tools: &[impl AsRef<str>],
) -> Option<WireToolCall> {
    let val: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let obj = val.as_object()?;

    if let Some(cmd) = obj.get("cmd").and_then(|v| v.as_array()) {
        let name = cmd.first()?.as_str()?.to_string();
        let args = cmd_array_to_arguments(&name, &cmd[1..]);
        return Some(WireToolCall {
            id: format!("text_call_{idx}"),
            name,
            arguments: args,
        });
    }

    let tool = obj
        .get("tool")
        .or_else(|| obj.get("name"))
        .and_then(|v| v.as_str())?;
    if !obj.contains_key("tool")
        && !sent_tools.iter().any(|sent| sent.as_ref() == tool)
        && !has_tool_inputs(obj)
    {
        return None;
    }
    let name = tool.to_string();

    if let Some(tool_input) = obj.get("tool_input") {
        let args = match tool_input {
            serde_json::Value::String(s) => {
                cmd_array_to_arguments(&name, &[serde_json::Value::String(s.clone())])
            }
            serde_json::Value::Object(_) => {
                let mut args = tool_input.clone();
                normalize_tool_arguments(&name, &mut args);
                args.to_string()
            }
            _ => "{}".to_string(),
        };
        return Some(WireToolCall {
            id: format!("text_call_{idx}"),
            name,
            arguments: args,
        });
    }

    let mut args = obj
        .get("arguments")
        .or_else(|| obj.get("args"))
        .or_else(|| obj.get("parameters"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if !args.is_object() {
        args = serde_json::json!({});
    }
    normalize_tool_arguments(&name, &mut args);
    Some(WireToolCall {
        id: format!("text_call_{idx}"),
        name,
        arguments: args.to_string(),
    })
}

pub fn normalize_tool_arguments(tool: &str, args: &mut serde_json::Value) {
    let Some(obj) = args.as_object_mut() else {
        return;
    };
    if tool == "load_skill" {
        if let Some(catalog_id) = obj.remove("catalog_id") {
            obj.entry("skill".to_string()).or_insert(catalog_id);
        }
        if let Some(skill_id) = obj.remove("skill_id") {
            obj.entry("skill".to_string()).or_insert(skill_id);
        }
    }
}

pub fn cmd_array_to_arguments(tool: &str, tail: &[serde_json::Value]) -> String {
    match tool {
        "load_skill" => {
            let skill = tail.first().and_then(|v| v.as_str()).unwrap_or_default();
            serde_json::json!({ "skill": skill }).to_string()
        }
        "read_file" | "glob" | "grep" | "delete_file" => {
            let path = tail.first().and_then(|v| v.as_str()).unwrap_or_default();
            serde_json::json!({ "path": path }).to_string()
        }
        "write_file" | "edit_file" => {
            let path = tail.first().and_then(|v| v.as_str()).unwrap_or_default();
            let content = tail.get(1).and_then(|v| v.as_str()).unwrap_or_default();
            serde_json::json!({ "path": path, "content": content }).to_string()
        }
        _ => {
            if tail.is_empty() {
                "{}".to_string()
            } else if tail.len() == 1 {
                serde_json::json!({ "input": tail[0] }).to_string()
            } else {
                serde_json::json!({ "args": tail }).to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<String> {
        extract_tool_calls_from_text(text, &["read_threads", "echo.ping"])
            .into_iter()
            .map(|c| c.name)
            .collect()
    }

    /// TU-R330: with `name` as the only tool key, the name must be a tool that was sent, or the
    /// object must hold tool inputs.
    #[test]
    fn a_name_alone_is_not_a_call() {
        for answer in [
            r#"{"name": "Asha", "age": 30}"#,
            "Here it is:\n```json\n{\"name\": \"Asha\", \"age\": 30}\n```",
            r#"[{"name": "Asha"}, {"name": "Ravi", "tags": ["a"]}]"#,
            // Not tool inputs: neither an object nor a string that holds one.
            r#"{"name": "Asha", "args": ["a"], "parameters": "none", "arguments": null}"#,
            // A provider's spelling of a sent name is not that name.
            r#"{"name": "echo_ping"}"#,
        ] {
            assert!(names(answer).is_empty(), "{answer}");
        }
        assert_eq!(names(r#"{"name": "read_threads"}"#), ["read_threads"]);
        assert_eq!(names(r#"{"name": "echo.ping", "n": 1}"#), ["echo.ping"]);
        // A mistyped tool with inputs still reaches the model as an error it can mend.
        for call in [
            r#"{"name": "creat_ticket", "arguments": {"title": "x"}}"#,
            r#"{"name": "creat_ticket", "args": {}}"#,
            r#"{"name": "creat_ticket", "parameters": "{\"title\": \"x\"}"}"#,
            r#"{"name": "creat_ticket", "tool_input": "x"}"#,
        ] {
            assert_eq!(names(call), ["creat_ticket"], "{call}");
        }
        // An answer beside a call: only the call is one.
        assert_eq!(
            names(r#"{"name": "Asha"} then {"name": "read_threads"}"#),
            ["read_threads"]
        );
    }

    /// TU-R331: `tool` and a `cmd` list are calls whatever they name.
    #[test]
    fn tool_and_cmd_are_calls_as_before() {
        assert_eq!(names(r#"{"tool": "nothing_sent"}"#), ["nothing_sent"]);
        assert_eq!(names(r#"{"cmd": ["nothing_sent", "x"]}"#), ["nothing_sent"]);
    }
}
