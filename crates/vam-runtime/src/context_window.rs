//! Pure helpers for the conversation a task starts from and keeps (AR-2.5,
//! AR-2.12).
//!
//! * [`restore_history`] turns a fetched thread context into the messages a
//!   follow-up begins with, and repairs a trailing assistant message whose
//!   calls have no result (a failed task, or a `task_complete` call).
//! * [`clear_old_results`] is batched clearing: every [`CLEAR_EVERY_ROUNDS`]
//!   rounds, if the old tool results are worth at least [`CLEAR_MIN_TOKENS`],
//!   they are replaced in one pass by a placeholder that names the file or the
//!   `tool_call_id`. It is never a per-round rewrite: one clear costs one
//!   prompt-cache break and one `rollback` in the host log.

use vam_spec::thread_context::{ThreadContext, WireMessage};
use vam_spec::v1::{ChatMessage, ToolCall};

/// Rounds between clearing passes.
pub const CLEAR_EVERY_ROUNDS: usize = 8;
/// Clear only when the clearable results hold at least this many tokens
/// (bytes divided by four).
pub const CLEAR_MIN_TOKENS: usize = 8_000;
/// The newest tool results are never cleared.
pub const KEEP_RECENT_RESULTS: usize = 6;
/// Results smaller than this are not worth clearing.
pub const MIN_CLEARABLE_BYTES: usize = 1024;
/// Marks a result that was already cleared.
pub const CLEARED_PREFIX: &str = "[Cleared ";

const DANGLING_RESULT: &str = "No result was recorded for this call (the task ended before it \
     finished). Check whether it took effect before retrying.";
const TASK_COMPLETE_RESULT: &str = "Task marked complete.";

/// A message of a host-assembled context as the loop holds it. Image parts come with their
/// bytes (the host keeps them, RA-R31); a part whose bytes are missing or unreadable is left
/// out and its pointer takes its place.
pub fn wire_to_chat(wire: &WireMessage) -> ChatMessage {
    use base64::Engine as _;
    let mut images = Vec::new();
    let mut lost = 0;
    for image in &wire.images {
        match base64::engine::general_purpose::STANDARD.decode(image.data.as_bytes()) {
            Ok(data) if !data.is_empty() => images.push(vam_spec::v1::ImagePart {
                media_type: image.media_type.clone(),
                data,
                sha256: image.sha256.clone(),
            }),
            _ => lost += 1,
        }
    }
    let mut content = wire.content.clone();
    for _ in 0..lost {
        content.push('\n');
        content.push_str(&vam_spec::image_part::cleared_pointer(&wire.content));
    }
    ChatMessage {
        role: wire.role.clone(),
        content,
        tool_calls: wire
            .tool_calls
            .iter()
            .map(|c| ToolCall {
                id: c.id.clone(),
                name: c.name.clone(),
                arguments: c.arguments.clone(),
            })
            .collect(),
        tool_call_id: wire.tool_call_id.clone(),
        images,
        tool_references: wire.tool_references.clone(),
    }
}

/// A message in the wire shape: image parts by media type and sha256, never their bytes.
pub fn chat_to_wire(message: &ChatMessage) -> WireMessage {
    WireMessage {
        role: message.role.clone(),
        content: message.content.clone(),
        tool_calls: message
            .tool_calls
            .iter()
            .map(|c| vam_spec::thread_context::WireToolCall {
                id: c.id.clone(),
                name: c.name.clone(),
                arguments: c.arguments.clone(),
            })
            .collect(),
        tool_call_id: message.tool_call_id.clone(),
        images: message
            .images
            .iter()
            .map(|p| vam_spec::thread_context::WireImage {
                media_type: p.media_type.clone(),
                sha256: p.sha256.clone(),
                data: String::new(),
            })
            .collect(),
        tool_references: message.tool_references.clone(),
    }
}

/// A message as a checkpoint keeps it: each image part replaced by its cleared pointer, so a
/// checkpoint never carries image bytes or references (RA-R32).
pub fn chat_to_checkpoint_wire(message: &ChatMessage) -> WireMessage {
    let mut message = message.clone();
    vam_spec::image_part::replace_parts(&mut message, vam_spec::image_part::cleared_pointer);
    chat_to_wire(&message)
}

/// `text` cut to at most `max` bytes at a character boundary.
pub fn cap_text(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// The messages after the system prompt for a task that continues a thread:
/// stable blocks, history, per-task blocks, with unanswered calls closed.
pub fn restore_history(ctx: &ThreadContext) -> Vec<ChatMessage> {
    let mut messages: Vec<ChatMessage> = ctx.placed_messages().iter().map(wire_to_chat).collect();
    repair_dangling_calls(&mut messages);
    messages
}

/// The round the model had decided when a task's guest died (E10 Phase 4): its assistant
/// message, whose calls are acted on before the model is asked again.
#[derive(Debug, Clone, PartialEq)]
pub struct DecidedRound {
    /// What the assistant message said besides its calls.
    pub text: String,
    /// All the calls of the message, in the order the model made them.
    pub calls: Vec<ToolCall>,
    /// Results the log already holds for some of the calls, by call id (an approval resume
    /// that crashed mid-round). They are put back instead of running those calls again.
    pub answered: std::collections::HashMap<String, ChatMessage>,
}

/// [`restore_history`] for a task that resumes after a crash. A conversation that ends in a
/// decided round does not get its open calls closed: the round is returned apart, and the
/// guest runs its unanswered calls in order. The history before it is repaired as usual.
pub fn restore_history_for_crash(ctx: &ThreadContext) -> (Vec<ChatMessage>, Option<DecidedRound>) {
    let mut messages: Vec<ChatMessage> = ctx.placed_messages().iter().map(wire_to_chat).collect();
    let open = ctx
        .crash
        .as_ref()
        .is_some_and(|crash| !crash.unanswered.is_empty());
    let index = messages
        .iter()
        .rposition(|m| m.role == "assistant" && !m.tool_calls.is_empty());
    let (Some(index), true) = (index, open) else {
        repair_dangling_calls(&mut messages);
        return (messages, None);
    };
    let after = messages.split_off(index);
    repair_dangling_calls(&mut messages);
    let mut after = after.into_iter();
    let Some(decided) = after.next() else {
        return (messages, None);
    };
    let answered = after
        .filter(|m| m.role == "tool")
        .map(|m| (m.tool_call_id.clone(), m))
        .collect();
    (
        messages,
        Some(DecidedRound {
            text: decided.content,
            calls: decided.tool_calls,
            answered,
        }),
    )
}

/// The skills a conversation loaded, in order: the `skill` argument of each `load_skill` call
/// whose result is not an error. The guest that died held them in memory only.
pub fn loaded_skills_in(messages: &[ChatMessage]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        if message.role != "assistant" {
            continue;
        }
        for call in message.tool_calls.iter().filter(|c| c.name == "load_skill") {
            let ok = messages[index + 1..]
                .iter()
                .find(|m| m.role == "tool" && m.tool_call_id == call.id)
                .is_some_and(|m| {
                    !["tool_error", "Error:"]
                        .iter()
                        .any(|error| m.content.starts_with(error))
                });
            let id = serde_json::from_str::<serde_json::Value>(&call.arguments)
                .ok()
                .and_then(|v| v.get("skill").and_then(|s| s.as_str().map(str::to_string)));
            if let (true, Some(id)) = (ok, id) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
    }
    ids
}

/// Adds a tool result after any assistant message whose calls are not all
/// answered, so the next request is valid for every provider.
pub fn repair_dangling_calls(messages: &mut Vec<ChatMessage>) {
    let mut i = 0;
    while i < messages.len() {
        if messages[i].role == "assistant" && !messages[i].tool_calls.is_empty() {
            let mut end = i + 1;
            while end < messages.len() && messages[end].role == "tool" {
                end += 1;
            }
            let missing: Vec<ChatMessage> = messages[i]
                .tool_calls
                .iter()
                .filter(|call| {
                    !messages[i + 1..end]
                        .iter()
                        .any(|m| m.tool_call_id == call.id)
                })
                .map(|call| ChatMessage {
                    role: "tool".to_string(),
                    content: if call.name == crate::skills::TASK_COMPLETE_TOOL_NAME {
                        TASK_COMPLETE_RESULT.to_string()
                    } else {
                        DANGLING_RESULT.to_string()
                    },
                    tool_calls: vec![],
                    tool_call_id: call.id.clone(),
                    images: Vec::new(),
                    tool_references: Vec::new(),
                })
                .collect();
            let added = missing.len();
            for (offset, message) in missing.into_iter().enumerate() {
                messages.insert(end + offset, message);
            }
            i = end + added;
        } else {
            i += 1;
        }
    }
}

fn tool_name_for(messages: &[ChatMessage], before: usize, call_id: &str) -> String {
    messages[..before]
        .iter()
        .rev()
        .filter(|m| m.role == "assistant")
        .flat_map(|m| m.tool_calls.iter())
        .find(|c| c.id == call_id)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "tool".to_string())
}

/// The placeholder for a cleared result. It names the file when the output was
/// written to one; otherwise, when the VM kept a copy (`in_memory`), it says how to
/// reopen it with the `memory` tool, and when it did not (memory not offered, or a
/// result from before this task), it says to re-run the tool.
pub fn clear_placeholder(
    tool: &str,
    call_id: &str,
    bytes: usize,
    file: Option<&str>,
    in_memory: bool,
) -> String {
    match file {
        Some(path) => format!(
            "{CLEARED_PREFIX}{tool} result ({bytes} bytes, call {call_id}). Full output: read_file {path} if needed]"
        ),
        None if in_memory => format!(
            "{CLEARED_PREFIX}{tool} result ({bytes} bytes, call {call_id}). Open it with memory {{kind: run, open: {call_id}}} if needed]"
        ),
        None => format!(
            "{CLEARED_PREFIX}{tool} result ({bytes} bytes, call {call_id}). Re-run the tool if needed]"
        ),
    }
}

/// Clears old tool results in one pass when they hold at least
/// [`CLEAR_MIN_TOKENS`]. The caller decides the cadence ([`CLEAR_EVERY_ROUNDS`]).
/// `file_of` finds the file a bulky output was written to. Returns how many
/// results were cleared.
pub fn clear_old_results(
    messages: &mut [ChatMessage],
    file_of: impl Fn(&str) -> Option<String>,
) -> usize {
    clear_old_results_from(messages, 0, file_of)
}

/// [`clear_old_results`] limited to messages at `floor` and after. After a
/// compaction the floor is the end of the kept tail, so a clearing pass never
/// rewrites a message the host recorded before the compaction.
pub fn clear_old_results_from(
    messages: &mut [ChatMessage],
    floor: usize,
    file_of: impl Fn(&str) -> Option<String>,
) -> usize {
    clear_old_results_keeping(messages, floor, file_of, |_, _, _| false)
}

/// [`clear_old_results_from`] that hands every cleared result that was not
/// written to a file to `keep(call_id, tool, original_text)` first, so the VM
/// can hold the copy for the `memory` tool (MC-R6). `keep` answers whether it
/// kept the copy; only then does the placeholder point to `memory`.
pub fn clear_old_results_keeping(
    messages: &mut [ChatMessage],
    floor: usize,
    file_of: impl Fn(&str) -> Option<String>,
    mut keep: impl FnMut(&str, &str, &str) -> bool,
) -> usize {
    let images = clear_seen_images(messages, floor);
    images + clear_text_results(messages, floor, file_of, &mut keep)
}

/// Image parts go first (RA-R29): every part the model has already seen (on a tool result
/// before the last assistant message, at `floor` or after) is replaced by its pointer, whatever
/// the token count. Returns how many messages changed.
pub fn clear_seen_images(messages: &mut [ChatMessage], floor: usize) -> usize {
    let Some(last_assistant) = messages.iter().rposition(|m| m.role == "assistant") else {
        return 0;
    };
    let mut changed = 0;
    for message in messages
        .iter_mut()
        .take(last_assistant)
        .skip(floor)
        .filter(|m| m.role == "tool" && !m.images.is_empty())
    {
        vam_spec::image_part::replace_parts(message, vam_spec::image_part::cleared_pointer);
        changed += 1;
    }
    changed
}

fn clear_text_results(
    messages: &mut [ChatMessage],
    floor: usize,
    file_of: impl Fn(&str) -> Option<String>,
    keep: &mut impl FnMut(&str, &str, &str) -> bool,
) -> usize {
    let tool_indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(i, m)| *i >= floor && m.role == "tool")
        .map(|(i, _)| i)
        .collect();
    if tool_indices.len() <= KEEP_RECENT_RESULTS {
        return 0;
    }
    let old = &tool_indices[..tool_indices.len() - KEEP_RECENT_RESULTS];
    let eligible: Vec<usize> = old
        .iter()
        .copied()
        .filter(|&i| {
            messages[i].content.len() >= MIN_CLEARABLE_BYTES
                && !messages[i].content.starts_with(CLEARED_PREFIX)
        })
        .collect();
    let tokens: usize = eligible
        .iter()
        .map(|&i| messages[i].content.len() / 4)
        .sum();
    if eligible.is_empty() || tokens < CLEAR_MIN_TOKENS {
        return 0;
    }
    for &i in &eligible {
        let tool = tool_name_for(messages, i, &messages[i].tool_call_id);
        let file = file_of(&messages[i].content);
        let in_memory =
            file.is_none() && keep(&messages[i].tool_call_id, &tool, &messages[i].content);
        let placeholder = clear_placeholder(
            &tool,
            &messages[i].tool_call_id,
            messages[i].content.len(),
            file.as_deref(),
            in_memory,
        );
        messages[i].content = placeholder;
    }
    eligible.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::thread_context::{
        BlockKind, BlockPlacement, BlockTrust, ContextBlock, WireToolCall, THREAD_CONTEXT_FORMAT,
        THREAD_CONTEXT_VERSION,
    };

    fn chat(role: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    fn image_result(id: &str, text: &str) -> ChatMessage {
        let mut m = chat("tool", text);
        m.tool_call_id = id.into();
        m.images.push(vam_spec::v1::ImagePart {
            media_type: "image/png".into(),
            data: vec![1, 2, 3],
            sha256: "abc".into(),
        });
        m
    }

    #[test]
    fn a_failed_load_skill_is_not_loaded() {
        let load = |id: &str, skill: &str| {
            let mut c = call(id, "load_skill");
            c.arguments = format!(r#"{{"skill":"{skill}"}}"#);
            c
        };
        let result = |id: &str, text: &str| {
            let mut m = chat("tool", text);
            m.tool_call_id = id.into();
            m
        };
        let messages = [
            assistant(vec![
                load("c1", "gone"),
                load("c2", "broken"),
                load("c3", "kept"),
            ]),
            result("c1", "Error: Tool 'load_skill' isn't available here."),
            result("c2", "tool_error: VAM could not run 'load_skill'."),
            result("c3", "# Kept skill"),
        ];
        assert_eq!(loaded_skills_in(&messages), ["kept"]);
    }

    #[test]
    fn clearing_drops_seen_images_first_and_leaves_the_pointer() {
        let mut messages = vec![
            chat("user", "look"),
            assistant(vec![call("c1", "view_page")]),
            image_result("c1", "Page 2 of chart.pdf, 1109x1568 px."),
            assistant(vec![call("c2", "view_page")]),
            image_result("c2", "Image photo.png, 1568x1045 px."),
        ];
        // Too little text to clear any text result; the seen image goes anyway.
        assert_eq!(clear_old_results(&mut messages, |_| None), 1);
        assert!(messages[2].images.is_empty());
        assert!(messages[2]
            .content
            .ends_with("[image of page 2 of chart.pdf cleared; call view_page again to see it]"));
        // The model has not seen the newest result yet: it keeps its image.
        assert_eq!(messages[4].images.len(), 1);
    }

    #[test]
    fn a_checkpoint_never_carries_image_bytes() {
        let m = image_result("c1", "Image photo.png, 1568x1045 px.");
        let wire = chat_to_checkpoint_wire(&m);
        let json = serde_json::to_string(&wire).unwrap();
        assert!(!json.contains("images"));
        assert!(json.contains("[image of photo.png cleared; call view_page again to see it]"));
        // The live wire shape names the part by sha256 only.
        let live = serde_json::to_string(&chat_to_wire(&m)).unwrap();
        assert!(live.contains("\"sha256\":\"abc\"") && !live.contains("\"data\""));
    }

    #[test]
    fn a_restored_part_brings_its_bytes_back() {
        let mut wire = chat_to_wire(&image_result("c1", "Image a.png, 1x1 px."));
        wire.images[0].data = "AQID".into();
        assert_eq!(wire_to_chat(&wire).images[0].data, vec![1, 2, 3]);
        wire.images[0].data = String::new();
        let lost = wire_to_chat(&wire);
        assert!(lost.images.is_empty());
        assert!(lost.content.contains("[image of a.png cleared"));
    }

    fn call(id: &str, name: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: "{}".into(),
        }
    }

    fn assistant(calls: Vec<ToolCall>) -> ChatMessage {
        ChatMessage {
            role: "assistant".into(),
            content: String::new(),
            tool_calls: calls,
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    fn tool(id: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: "tool".into(),
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: id.into(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    #[test]
    fn resume_keeps_tool_references() {
        // A `find_tools` result as the guest holds it, then as the host hands it back.
        let mut loaded = chat("tool", "box__get_invoice: Read one invoice");
        loaded.tool_call_id = "c1".into();
        loaded.tool_references = vec!["box__get_invoice".into()];
        let wire = chat_to_wire(&loaded);
        assert_eq!(wire.tool_references, ["box__get_invoice"]);
        assert_eq!(wire_to_chat(&wire), loaded);
        // A checkpoint keeps them too, and so does the stored form of a suspended run.
        assert_eq!(
            chat_to_checkpoint_wire(&loaded).tool_references,
            ["box__get_invoice"]
        );
        let stored = crate::hitl_checkpoint::SerdeChatMessage::from(&loaded);
        let stored: crate::hitl_checkpoint::SerdeChatMessage =
            serde_json::from_str(&serde_json::to_string(&stored).unwrap()).unwrap();
        assert_eq!(ChatMessage::from(stored), loaded);
        // A message with none writes no field: older readers and old logs see what they saw.
        let plain = serde_json::to_string(&chat_to_wire(&chat("tool", "x"))).unwrap();
        assert!(!plain.contains("tool_references"));
        let plain = crate::hitl_checkpoint::SerdeChatMessage::from(&chat("tool", "x"));
        assert!(!serde_json::to_string(&plain)
            .unwrap()
            .contains("tool_references"));
        // A history handed over by the host comes back with the references on the result.
        let ctx = ThreadContext {
            format: THREAD_CONTEXT_FORMAT.into(),
            version: THREAD_CONTEXT_VERSION,
            run_id: "r".into(),
            head_seq: 2,
            head_digest: "d".into(),
            system_sha256: None,
            tools_sha256: None,
            messages: vec![
                chat_to_wire(&assistant(vec![call("c1", "find_tools")])),
                wire,
            ],
            suspend: None,
            crash: None,
            blocks: vec![],
        };
        let restored = restore_history(&ctx);
        assert_eq!(restored[1].tool_references, ["box__get_invoice"]);
    }

    #[test]
    fn cap_text_cuts_at_a_character_boundary() {
        assert_eq!(cap_text("abc", 10), "abc");
        assert_eq!(cap_text("héllo", 2), "h");
        assert_eq!(cap_text("héllo", 3), "hé");
    }

    #[test]
    fn restore_places_blocks_and_closes_a_trailing_call() {
        let ctx = ThreadContext {
            format: THREAD_CONTEXT_FORMAT.into(),
            version: THREAD_CONTEXT_VERSION,
            run_id: "r".into(),
            head_seq: 3,
            head_digest: "d".into(),
            system_sha256: None,
            tools_sha256: None,
            messages: vec![
                WireMessage {
                    role: "user".into(),
                    content: "go".into(),
                    tool_calls: vec![],
                    tool_call_id: String::new(),
                    images: Vec::new(),
                    tool_references: Vec::new(),
                },
                WireMessage {
                    role: "assistant".into(),
                    content: String::new(),
                    tool_calls: vec![WireToolCall {
                        id: "c1".into(),
                        name: "run".into(),
                        arguments: "{}".into(),
                    }],
                    tool_call_id: String::new(),
                    images: Vec::new(),
                    tool_references: Vec::new(),
                },
            ],
            suspend: None,
            crash: None,
            blocks: vec![ContextBlock {
                source: "fake".into(),
                kind: BlockKind::AgentMemory,
                placement: BlockPlacement::Stable,
                trust: BlockTrust::Untrusted,
                text: "mem".into(),
            }],
        };
        let out = restore_history(&ctx);
        let roles: Vec<&str> = out.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "user", "assistant", "tool"]);
        assert_eq!(out[0].content, "mem");
        assert_eq!(out[3].tool_call_id, "c1");
        assert!(out[3].content.contains("Check whether it took effect"));
    }

    #[test]
    fn repair_names_task_complete_and_fills_only_the_missing_results() {
        let mut m = vec![
            chat("user", "u"),
            assistant(vec![call("a", "read_file"), call("b", "task_complete")]),
            tool("a", "ok"),
            chat("user", "next"),
        ];
        repair_dangling_calls(&mut m);
        assert_eq!(m.len(), 5);
        assert_eq!(m[2].content, "ok");
        assert_eq!(m[3].tool_call_id, "b");
        assert_eq!(m[3].content, "Task marked complete.");
        assert_eq!(m[4].content, "next");
        let before = m.clone();
        repair_dangling_calls(&mut m);
        assert_eq!(m, before, "a repaired list is stable");
    }

    fn conversation(results: usize, size: usize) -> Vec<ChatMessage> {
        let mut m = vec![chat("user", "go")];
        for i in 0..results {
            let id = format!("c{i}");
            m.push(assistant(vec![call(&id, "read_file")]));
            m.push(tool(&id, &"x".repeat(size)));
        }
        m
    }

    #[test]
    fn clearing_keeps_the_newest_results_and_clears_the_rest_in_one_pass() {
        let mut m = conversation(10, 10_000);
        let cleared = clear_old_results(&mut m, |_| None);
        assert_eq!(cleared, 4);
        let tools: Vec<&ChatMessage> = m.iter().filter(|x| x.role == "tool").collect();
        assert!(tools[..4]
            .iter()
            .all(|t| t.content.starts_with(CLEARED_PREFIX)));
        assert!(tools[0].content.contains("call c0"));
        assert!(tools[0].content.contains("read_file result (10000 bytes"));
        assert!(tools[4..].iter().all(|t| t.content.len() == 10_000));
        assert_eq!(clear_old_results(&mut m, |_| None), 0, "idempotent");
    }

    #[test]
    fn clearing_waits_for_enough_tokens_and_skips_small_results() {
        let mut m = conversation(10, 4_000);
        assert_eq!(
            clear_old_results(&mut m, |_| None),
            0,
            "4 x 1000 tokens < 8000"
        );
        let mut small = conversation(12, 500);
        assert_eq!(clear_old_results(&mut small, |_| None), 0);
    }

    #[test]
    fn the_placeholder_names_the_file_when_there_is_one() {
        let mut m = conversation(8, 20_000);
        clear_old_results(&mut m, |_| Some("notes/out.txt".into()));
        let first = m.iter().find(|x| x.role == "tool").unwrap();
        assert!(first.content.contains("read_file notes/out.txt"));
        assert!(!first.content.contains("thread log"));
        assert!(!first.content.contains("memory"));
    }

    #[test]
    fn the_placeholder_points_to_memory() {
        let text = clear_placeholder("grep", "call-7", 4096, None, true);
        assert_eq!(
            text,
            "[Cleared grep result (4096 bytes, call call-7). Open it with memory {kind: run, open: call-7} if needed]"
        );
        let mut m = conversation(8, 20_000);
        let mut kept = Vec::new();
        clear_old_results_keeping(
            &mut m,
            0,
            |_| None,
            |id, _, text| {
                kept.push((id.to_string(), text.len()));
                true
            },
        );
        let first = m.iter().find(|x| x.role == "tool").unwrap();
        assert!(first
            .content
            .contains("Open it with memory {kind: run, open: "));
        assert!(!kept.is_empty());
        assert!(kept.iter().all(|(_, n)| *n == 20_000));
        let mut files = conversation(8, 20_000);
        let mut kept_files = 0;
        clear_old_results_keeping(
            &mut files,
            0,
            |_| Some("a.txt".into()),
            |_, _, _| {
                kept_files += 1;
                true
            },
        );
        assert_eq!(kept_files, 0, "a result written to a file is not copied");
    }

    #[test]
    fn a_result_with_no_kept_copy_says_to_re_run_the_tool() {
        assert_eq!(
            clear_placeholder("grep", "call-7", 4096, None, false),
            "[Cleared grep result (4096 bytes, call call-7). Re-run the tool if needed]"
        );
        let mut m = conversation(8, 20_000);
        assert!(clear_old_results_keeping(&mut m, 0, |_| None, |_, _, _| false) > 0);
        let first = m.iter().find(|x| x.role == "tool").unwrap();
        assert!(first.content.contains("Re-run the tool"));
        assert!(!first.content.contains("memory"));
    }
    #[test]
    fn clearing_never_touches_messages_below_the_floor() {
        let mut m = conversation(14, 10_000);
        let floor = m.len() - 2 * 6;
        let before: Vec<String> = m[..floor].iter().map(|x| x.content.clone()).collect();
        let cleared = clear_old_results_from(&mut m, floor, |_| None);
        // Only the results at or after the floor, outside the newest six, are cleared.
        assert!(cleared <= 14 - 6);
        let after: Vec<String> = m[..floor].iter().map(|x| x.content.clone()).collect();
        assert_eq!(before, after, "the protected part is untouched");
        let mut all = conversation(14, 10_000);
        assert!(clear_old_results_from(&mut all, 0, |_| None) > cleared);
    }
}
