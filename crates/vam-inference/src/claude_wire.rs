//! Claude keeps its thinking (HB3). On the Anthropic path the provider keeps every content
//! block of a reply (thinking and redacted thinking with their signatures, text, tool use), the
//! broker stores the reply on the host, and the next request sends it back unchanged, as the
//! Messages API requires for tool use with thinking. Nothing here reaches the guest, the thread
//! log, a receipt, an event or a log line: events carry only byte counts and notes.
//!
//! * Every Anthropic request with replay on sends `thinking: {type: adaptive, block_binding:
//!   {prefix_mismatch_behavior: drop_block}}` with the `thinking-binding-controls-2026-08-01` beta
//!   header (always together), so VAM's own history edits drop stale thinking instead of failing.
//! * `adapter.effort` `low`, `medium` or `high` goes as `output_config.effort`.
//! * An endpoint that rejects the binding fields gets one retry without them; that is remembered
//!   per (provider, model) for the life of the process, and replies of that model are no longer
//!   stored.

use crate::wire::assistant_digest;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use vam_spec::harness::Adapter;
use vam_spec::v1::ChatMessage;

/// The beta header value that adds `thinking.block_binding` and `input_transformations`.
pub const BINDING_BETA: &str = "thinking-binding-controls-2026-08-01";
/// Replies the per-session store holds; the oldest goes first.
pub const REPLY_CAPACITY: usize = 32;
/// Largest stored form (the JSON of the block list) of one reply.
pub const MAX_REPLY_BYTES: usize = 64 * 1024;

/// A stored reply: its content blocks in reply order.
pub type StoredReply = Arc<Vec<serde_json::Value>>;
/// Stored replies of a request, by index into `request.messages`.
pub type Replies = Vec<(usize, StoredReply)>;

/// The `thinking` field every replaying request carries.
pub fn binding_thinking_field() -> serde_json::Value {
    serde_json::json!({
        "type": "adaptive",
        "block_binding": { "prefix_mismatch_behavior": "drop_block" },
    })
}

/// A thinking or redacted thinking block (never carries a cache mark, always replayed as is).
pub fn is_thinking_block(block: &serde_json::Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("thinking" | "redacted_thinking")
    )
}

/// Bytes of the thinking and redacted thinking blocks of a reply, signatures included: the
/// `reasoning_bytes` of an Anthropic reply.
pub fn thinking_bytes(blocks: &[serde_json::Value]) -> usize {
    blocks
        .iter()
        .filter(|b| is_thinking_block(b))
        .map(|b| {
            ["thinking", "signature", "data"]
                .iter()
                .filter_map(|k| b[*k].as_str())
                .map(str::len)
                .sum::<usize>()
        })
        .sum()
}

/// Counts the `thinking_dropped` entries of an `input_transformations` array; other types are
/// ignored. `None` when the value carries no such array.
pub fn count_thinking_dropped(holder: &serde_json::Value) -> Option<usize> {
    let list = holder.get("input_transformations")?.as_array()?;
    Some(
        list.iter()
            .filter(|e| e["type"].as_str() == Some("thinking_dropped"))
            .count(),
    )
}

/// True when a 400 body names the binding beta header, `block_binding` or `thinking`.
pub fn is_binding_error(details: &str) -> bool {
    let d = details.to_ascii_lowercase();
    d.contains(BINDING_BETA) || d.contains("block_binding") || d.contains("thinking")
}

static BINDING_DOWNGRADED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Records that an endpoint rejected the binding fields for a model. Logged once, without the
/// body (it can quote the request).
pub fn note_binding_downgrade(provider: &str, model: &str) {
    let mut seen = BINDING_DOWNGRADED.lock().unwrap_or_else(|e| e.into_inner());
    let entry = (provider.to_string(), model.to_string());
    if !seen.contains(&entry) {
        eprintln!(
            "[inference-broker] thinking binding rejected by {provider}/{model}; retried without it and sending none from now on"
        );
        seen.push(entry);
    }
}

/// True once [`note_binding_downgrade`] was called for this provider and model.
pub fn is_binding_downgraded(provider: &str, model: &str) -> bool {
    let seen = BINDING_DOWNGRADED.lock().unwrap_or_else(|e| e.into_inner());
    seen.iter().any(|(p, m)| p == provider && m == model)
}

/// What the provider learned from one reply, for the broker. Host only: filled by the provider
/// before its stream ends, read by the broker after it.
#[derive(Default)]
pub struct ReplySlot {
    /// Every content block of the reply in reply order (unknown types skipped).
    pub blocks: Vec<serde_json::Value>,
    /// `thinking_dropped` entries the response reported.
    pub thinking_dropped: usize,
    /// The endpoint rejected the binding fields and the request was retried without them.
    pub downgraded: bool,
}

impl std::fmt::Debug for ReplySlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplySlot")
            .field("blocks", &self.blocks.len())
            .field("thinking_dropped", &self.thinking_dropped)
            .field("downgraded", &self.downgraded)
            .finish()
    }
}

pub type SharedReplySlot = Arc<Mutex<ReplySlot>>;

/// The Anthropic-path part of one request's wire options.
#[derive(Clone, Default)]
pub struct ClaudeWire {
    /// Send the binding field and header and replay stored replies.
    pub replay: bool,
    /// Stored replies to send instead of a rebuild: `(index into request.messages, blocks)`.
    pub replies: Replies,
    /// `output_config.effort`, when the run set one the API takes.
    pub effort: Option<String>,
    /// Where the provider leaves what it learned.
    pub slot: SharedReplySlot,
}

impl std::fmt::Debug for ClaudeWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeWire")
            .field("replay", &self.replay)
            .field("replies", &self.replies.len())
            .field("effort", &self.effort)
            .finish()
    }
}

impl ClaudeWire {
    /// The stored blocks to send for `request.messages[index]`, when they hold thinking. A
    /// stored reply without thinking is rebuilt instead, which is byte-identical to before HB3.
    pub fn replay_for(&self, index: usize) -> Option<&[serde_json::Value]> {
        if !self.replay {
            return None;
        }
        self.replies
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, b)| b.as_slice())
            .filter(|b| b.iter().any(is_thinking_block))
    }
}

/// The Claude-path settings and notes for a run's adapter switches (HB-R35, HB-R36).
pub fn plan_claude(adapter: &Adapter) -> (Option<String>, Vec<String>) {
    let mut notes = Vec::new();
    if adapter.thinking == "off" {
        notes.push("thinking_off_unsupported".to_string());
    }
    let effort = match adapter.effort.as_str() {
        "default" | "" => None,
        e @ ("low" | "medium" | "high") => Some(e.to_string()),
        _ => {
            notes.push("effort_unsupported".to_string());
            None
        }
    };
    if adapter.tool_choice != "auto" && !adapter.tool_choice.is_empty() {
        // The Anthropic body never sets tool_choice (unchanged by HB3).
        notes.push("tool_choice_unsupported".to_string());
    }
    (effort, notes)
}

fn message_digest(m: &ChatMessage) -> String {
    let calls: Vec<_> = m
        .tool_calls
        .iter()
        .map(|c| (c.id.clone(), c.name.clone(), c.arguments.clone()))
        .collect();
    assistant_digest(&m.content, &calls)
}

/// Whole Claude replies, per session (one broker per session), keyed like the reasoning store:
/// the digest of the reply text and calls as given to the guest, and each call id. In memory
/// only, at most [`REPLY_CAPACITY`] replies of at most [`MAX_REPLY_BYTES`] each.
#[derive(Default)]
pub struct ReplyStore {
    index: HashMap<String, Arc<Vec<serde_json::Value>>>,
    order: VecDeque<(Vec<String>, Arc<Vec<serde_json::Value>>)>,
}

impl std::fmt::Debug for ReplyStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplyStore")
            .field("replies", &self.order.len())
            .finish()
    }
}

/// A reply too large to store.
#[derive(Debug, PartialEq, Eq)]
pub struct TooLarge;

impl ReplyStore {
    /// Stores a reply. `Err(TooLarge)` when its stored form is over [`MAX_REPLY_BYTES`].
    pub fn remember(
        &mut self,
        content: &str,
        calls: &[(String, String, String)],
        blocks: Vec<serde_json::Value>,
    ) -> Result<(), TooLarge> {
        if blocks.is_empty() {
            return Ok(());
        }
        let size = serde_json::to_vec(&blocks).map(|v| v.len()).unwrap_or(0);
        if size > MAX_REPLY_BYTES {
            return Err(TooLarge);
        }
        let mut keys = vec![format!("d:{}", assistant_digest(content, calls))];
        keys.extend(
            calls
                .iter()
                .filter(|(id, _, _)| !id.is_empty())
                .map(|(id, _, _)| format!("i:{id}")),
        );
        let blocks = Arc::new(blocks);
        for key in &keys {
            self.index.insert(key.clone(), blocks.clone());
        }
        self.order.push_back((keys, blocks));
        while self.order.len() > REPLY_CAPACITY {
            if let Some((keys, old)) = self.order.pop_front() {
                for key in keys {
                    if self.index.get(&key).is_some_and(|b| Arc::ptr_eq(b, &old)) {
                        self.index.remove(&key);
                    }
                }
            }
        }
        Ok(())
    }

    fn lookup(&self, m: &ChatMessage) -> Option<&Arc<Vec<serde_json::Value>>> {
        self.index
            .get(&format!("d:{}", message_digest(m)))
            .or_else(|| {
                m.tool_calls
                    .iter()
                    .find_map(|c| self.index.get(&format!("i:{}", c.id)))
            })
    }

    /// The stored reply of every assistant message that has one, and how many assistant
    /// messages with tool calls have none (HB-R31).
    pub fn replies_for(
        &self,
        messages: &[ChatMessage],
    ) -> (Replies, usize) {
        let mut found = Vec::new();
        let mut missing = 0;
        for (i, m) in messages.iter().enumerate() {
            if m.role != "assistant" {
                continue;
            }
            match self.lookup(m) {
                Some(b) => found.push((i, b.clone())),
                None if !m.tool_calls.is_empty() => missing += 1,
                None => {}
            }
        }
        (found, missing)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.order.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vam_spec::v1::ToolCall;

    fn assistant(content: &str, call: Option<&str>) -> ChatMessage {
        ChatMessage {
            role: "assistant".into(),
            content: content.into(),
            tool_calls: call
                .map(|id| {
                    vec![ToolCall {
                        id: id.into(),
                        name: "read_file".into(),
                        arguments: "{}".into(),
                    }]
                })
                .unwrap_or_default(),
            ..Default::default()
        }
    }

    fn calls(id: &str) -> Vec<(String, String, String)> {
        vec![(id.into(), "read_file".into(), "{}".into())]
    }

    fn reply(sig: &str) -> Vec<serde_json::Value> {
        vec![
            json!({"type": "thinking", "thinking": "", "signature": sig}),
            json!({"type": "tool_use", "id": "c", "name": "read_file", "input": {}}),
        ]
    }

    #[test]
    fn reply_store_matches_by_digest_or_call_id_and_keeps_32() {
        let mut store = ReplyStore::default();
        store.remember("hi", &calls("c0"), reply("s0")).unwrap();
        // Same text and calls: by digest.
        let (found, missing) = store.replies_for(&[assistant("hi", Some("c0"))]);
        assert_eq!((found.len(), missing), (1, 0));
        // The guest rewrote the text but kept the call: by call id.
        let (found, missing) = store.replies_for(&[assistant("other", Some("c0"))]);
        assert_eq!((found.len(), missing), (1, 0));
        assert_eq!(found[0].1[0]["signature"], "s0");
        // Unknown call: missing.
        let (found, missing) = store.replies_for(&[assistant("x", Some("zz"))]);
        assert_eq!((found.len(), missing), (0, 1));
        // A text reply without calls that has no stored reply is not counted.
        let (_, missing) = store.replies_for(&[assistant("plain", None)]);
        assert_eq!(missing, 0);
        for n in 1..=REPLY_CAPACITY {
            store
                .remember("t", &calls(&format!("c{n}")), reply(&format!("s{n}")))
                .unwrap();
        }
        assert_eq!(store.len(), REPLY_CAPACITY);
        let (_, missing) = store.replies_for(&[assistant("other", Some("c0"))]);
        assert_eq!(missing, 1, "the oldest reply went first");
        let (found, _) = store.replies_for(&[assistant("other", Some("c1"))]);
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn oversized_reply_is_not_stored() {
        let mut store = ReplyStore::default();
        let big = vec![json!({
            "type": "thinking",
            "thinking": "x".repeat(MAX_REPLY_BYTES),
            "signature": "s",
        })];
        assert_eq!(store.remember("t", &calls("c"), big), Err(TooLarge));
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn input_transformations_count_only_thinking_dropped() {
        let v = json!({"input_transformations": [
            {"type": "thinking_dropped", "path": "messages.1.content.0", "reason": "prefix_binding_mismatch"},
            {"type": "thinking_dropped", "path": "messages.3.content.0", "reason": "model_binding_mismatch"},
            {"type": "thinking_mismatch_allowed", "path": "messages.5.content.0"},
            {"type": "something_new"}
        ]});
        assert_eq!(count_thinking_dropped(&v), Some(2));
        assert_eq!(count_thinking_dropped(&json!({})), None);
        assert_eq!(
            count_thinking_dropped(&json!({"input_transformations": []})),
            Some(0)
        );
    }

    #[test]
    fn unknown_effort_is_noted_not_sent() {
        let mut a = Adapter::default();
        assert_eq!(plan_claude(&a), (None, vec![]));
        for e in ["low", "medium", "high"] {
            a.effort = e.into();
            assert_eq!(plan_claude(&a), (Some(e.to_string()), vec![]));
        }
        for e in ["xhigh", "max", "turbo"] {
            a.effort = e.into();
            assert_eq!(
                plan_claude(&a),
                (None, vec!["effort_unsupported".to_string()])
            );
        }
        a.effort = "default".into();
        a.thinking = "off".into();
        assert_eq!(
            plan_claude(&a).1,
            vec!["thinking_off_unsupported".to_string()]
        );
    }

    #[test]
    fn binding_rejection_is_remembered_per_model() {
        assert!(!is_binding_downgraded("anthropic", "hb3-model-a"));
        note_binding_downgrade("anthropic", "hb3-model-a");
        assert!(is_binding_downgraded("anthropic", "hb3-model-a"));
        assert!(!is_binding_downgraded("anthropic", "hb3-model-b"));
        assert!(!is_binding_downgraded("mock", "hb3-model-a"));
    }

    #[test]
    fn binding_errors_are_recognised() {
        assert!(is_binding_error(
            "Unexpected value(s) `thinking-binding-controls-2026-08-01` for the `anthropic-beta` header"
        ));
        assert!(is_binding_error(
            "block_binding: Extra inputs are not permitted"
        ));
        assert!(is_binding_error("thinking.type: invalid"));
        assert!(!is_binding_error("max_tokens: too large"));
    }

    #[test]
    fn thinking_bytes_count_signatures_and_redacted_data() {
        let blocks = vec![
            json!({"type": "thinking", "thinking": "abc", "signature": "sig"}),
            json!({"type": "redacted_thinking", "data": "zzzz"}),
            json!({"type": "text", "text": "not counted"}),
        ];
        assert_eq!(thinking_bytes(&blocks), 10);
    }

    #[test]
    fn debug_never_prints_blocks() {
        let slot = ReplySlot {
            blocks: reply("secret-sig"),
            ..Default::default()
        };
        assert!(!format!("{slot:?}").contains("secret-sig"));
        let wire = ClaudeWire {
            replay: true,
            replies: vec![(1, Arc::new(reply("secret-sig")))],
            ..Default::default()
        };
        assert!(!format!("{wire:?}").contains("secret-sig"));
    }
}
