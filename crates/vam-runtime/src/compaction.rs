//! Context compaction by summary (AR-2.10), guest side: when to compact and
//! where to cut. The model call and the glue live in `agent.rs`.
//!
//! * **One trigger, one place.** [`decide`] runs before every model call: at the
//!   start of a follow-up and after every tool round. The estimate is the
//!   provider's reported prompt tokens for the last call plus the bytes added
//!   since, divided by four. The trigger is [`TRIGGER_PERCENT`] of the task
//!   model's `context_window`; a configurable trigger would replace this one
//!   function. Byte limits are guards only.
//! * **The cut** is at a round boundary: the kept tail never starts with a tool
//!   result, so a tool call is never split from its result. It holds the
//!   current user message and up to [`KEEP_ROUNDS`] rounds, within
//!   [`TAIL_PERCENT`] of the window; what does not fit is summarised. The
//!   summary template asks for pending effects and open todos, so work in
//!   flight survives a cut in the middle of a tool loop.
//! * The host verifies the declared kept tail against its own record; nothing
//!   here is trusted by it.

use vam_spec::compaction as spec;
use vam_spec::v1::ChatMessage;

/// Error prefixes the host and broker use (stable tokens).
pub const CONTEXT_TOO_LARGE: &str = "context_too_large";
pub const CONTEXT_TOO_LONG: &str = "context_too_long";
pub const COMPACTION_REFUSED: &str = "compaction_refused";

/// Compact when the estimated context reaches this share of the window.
pub const TRIGGER_PERCENT: u64 = 70;
/// Guard: compact on bytes alone at this size, well under the 16 MiB limit.
pub const BYTES_TRIGGER: usize = 12 * 1024 * 1024;
/// Guard: the host refuses a request over this size.
pub const GUARD_BYTES: usize = 16 * 1024 * 1024;
/// Rounds kept verbatim after a compaction, at most.
pub const KEEP_ROUNDS: usize = 3;
/// The kept tail stays within this share of the window.
pub const TAIL_PERCENT: u64 = 25;
/// Rounds to wait after a failed compaction before trying again (the trigger
/// is still met; asking every round would double the cost of a bad model).
pub const RETRY_AFTER_ROUNDS: usize = 4;

/// What the guest knows about the size of the next request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextEstimate {
    /// Prompt tokens the provider reported for the last call, if any call was
    /// made since the context last changed shape.
    pub reported_prompt_tokens: Option<u64>,
    /// Bytes of messages added after that call.
    pub bytes_since_report: usize,
    /// System prompt, tool definitions and every message, in bytes.
    pub total_bytes: usize,
    /// Bytes of the messages alone (the byte guard counts these).
    pub message_bytes: usize,
}

impl ContextEstimate {
    pub fn tokens(&self) -> u64 {
        match self.reported_prompt_tokens {
            Some(reported) => reported + (self.bytes_since_report / 4) as u64,
            None => (self.total_bytes / 4) as u64,
        }
    }
}

/// Why to compact now, if at all.
pub fn decide(
    estimate: &ContextEstimate,
    window: Option<u64>,
    trigger_percent: u64,
) -> Option<&'static str> {
    if let Some(window) = window.filter(|w| *w > 0) {
        if estimate.tokens().saturating_mul(100) >= window.saturating_mul(trigger_percent) {
            return Some(spec::REASON_TOKENS);
        }
    }
    if estimate.message_bytes >= BYTES_TRIGGER {
        return Some(spec::REASON_BYTES);
    }
    None
}

/// Tracks the provider-reported size of the last call.
#[derive(Debug, Clone, Copy, Default)]
pub struct UsageTracker {
    reported: Option<(u64, usize)>,
}

impl UsageTracker {
    /// The last call carried `message_count` messages and cost `prompt_tokens`.
    pub fn note(&mut self, prompt_tokens: i64, message_count: usize) {
        self.reported = (prompt_tokens > 0).then_some((prompt_tokens as u64, message_count));
    }

    /// The messages were rewritten (a compaction or a clearing pass): the
    /// reported number no longer describes them.
    pub fn reset(&mut self) {
        self.reported = None;
    }

    pub fn estimate(&self, messages: &[ChatMessage], fixed_bytes: usize) -> ContextEstimate {
        let message_bytes = spec::approx_bytes_all(messages);
        match self.reported {
            Some((tokens, count)) if count <= messages.len() => ContextEstimate {
                reported_prompt_tokens: Some(tokens),
                bytes_since_report: spec::approx_bytes_all(&messages[count..]),
                total_bytes: fixed_bytes + message_bytes,
                message_bytes,
            },
            _ => ContextEstimate {
                reported_prompt_tokens: None,
                bytes_since_report: 0,
                total_bytes: fixed_bytes + message_bytes,
                message_bytes,
            },
        }
    }
}

/// A planned cut: the first kept message, as an index into the full message
/// list (system message at 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    pub keep_from: usize,
    /// Leading system messages (one or two): the host indexes the messages after them.
    pub lead: usize,
}

impl Cut {
    /// The index the host's hint uses: among the messages after the system ones.
    pub fn hint_index(&self) -> u32 {
        (self.keep_from - self.lead) as u32
    }
}

/// Where to cut `messages` (system messages first). `task_user` is the index of
/// the current user message, if known. `window` is in tokens. `None` when
/// there is nothing to summarise.
pub fn plan_cut(
    messages: &[ChatMessage],
    task_user: Option<usize>,
    window: Option<u64>,
    keep_rounds: usize,
) -> Option<Cut> {
    // The leading system messages (one or two, HB-R23) are the prompt: never summarised.
    let lead = crate::instruction::leading_system_count(messages);
    if lead == 0 || messages.len() < lead + 2 {
        return None;
    }
    // Valid boundaries: not a tool result, and something before it to summarise.
    let boundaries: Vec<usize> = (lead + 1..messages.len())
        .filter(|i| messages[*i].role != "tool")
        .collect();
    if boundaries.is_empty() {
        return None;
    }
    let tail_bytes = |from: usize| spec::approx_bytes_all(&messages[from..]);
    let budget = window
        .filter(|w| *w > 0)
        .map(|w| (w.saturating_mul(TAIL_PERCENT) / 100).saturating_mul(4) as usize)
        .unwrap_or(BYTES_TRIGGER / 4);

    // Start of the last KEEP_ROUNDS rounds (a round starts at an assistant message).
    let assistants: Vec<usize> = boundaries
        .iter()
        .copied()
        .filter(|i| messages[*i].role == "assistant")
        .collect();
    let rounds_start = if assistants.len() > keep_rounds {
        assistants[assistants.len() - keep_rounds]
    } else {
        boundaries[0]
    };
    // Prefer keeping the current user message too, when the tail still fits.
    let mut start = match task_user.filter(|u| boundaries.contains(u)) {
        Some(user) if user < rounds_start && tail_bytes(user) <= budget => user,
        _ => rounds_start,
    };
    // Shrink to later boundaries until the tail fits the budget.
    while tail_bytes(start) > budget {
        match boundaries.iter().copied().find(|b| *b > start) {
            Some(next) => start = next,
            None => break,
        }
    }
    Some(Cut {
        keep_from: start,
        lead,
    })
}

/// The tool results of one round together may take at most this share of the
/// window. With the 70% trigger this keeps the estimate under about 90% after
/// any round (plus a reply of at most 4,096 tokens), so the summary request,
/// which carries the whole context plus the instruction, always fits.
pub const ROUND_RESULTS_PERCENT: u64 = 15;
/// A result is never cut below this many bytes.
const MIN_RESULT_BYTES: usize = 2 * 1024;

/// Trims the tool results a round just added (from `results_from`, right after its assistant
/// message) so together they stay within [`ROUND_RESULTS_PERCENT`] of the window. Each oversized
/// result keeps its first bytes and says it was cut; the thread log then records exactly what the
/// model saw. Returns how many results were cut. Does nothing without a window.
pub fn cap_round_results(
    messages: &mut [ChatMessage],
    results_from: usize,
    window: Option<u64>,
) -> usize {
    let Some(window) = window.filter(|w| *w > 0) else {
        return 0;
    };
    let (before, round) = messages.split_at_mut(results_from.min(messages.len()));
    let calls = before.last().map_or(&[][..], |m| &m.tool_calls);
    let budget = (window
        .saturating_mul(4)
        .saturating_mul(ROUND_RESULTS_PERCENT)
        / 100) as usize;
    let results: Vec<usize> = round
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == "tool")
        .map(|(i, _)| i)
        .collect();
    let total: usize = results.iter().map(|i| round[*i].content.len()).sum();
    if results.is_empty() || total <= budget {
        return 0;
    }
    let share = (budget / results.len()).max(MIN_RESULT_BYTES);
    let mut cut = 0;
    for i in results {
        if round[i].content.len() > share {
            let tool = calls
                .iter()
                .find(|c| c.id == round[i].tool_call_id)
                .map_or("", |c| c.name.as_str());
            round[i].content = cut_result(tool, &round[i].content, share);
            cut += 1;
        }
    }
    cut
}

/// Keeps the first `share` bytes of a result and says so. A note the tool ended with moves behind
/// the cut, a file's one corrected to the lines still shown; never half a note, nor an offset
/// that would skip lines (TU-R326).
fn cut_result(tool: &str, content: &str, share: usize) -> String {
    let (kept, note) = match tool {
        "read_file" => match crate::primitives::recut_read(content, share) {
            Some(recut) => recut,
            None => match content.rsplit_once('\n') {
                // A single line too long to show: its note stays right, whatever is kept of it.
                Some((body, note)) if note.starts_with("[Truncated: line ") => {
                    (spec::cap_str(body, share), note.to_string())
                }
                _ => (first_bytes(content, share), String::new()),
            },
        },
        "run" => {
            let mut body = content.to_string();
            let mut notes = Vec::new();
            for stream in ["Stdout", "Stderr"] {
                let note = crate::exec::cut_note(stream, tool);
                if let Some(at) = body.rfind(&note) {
                    body.replace_range(at..at + note.len(), "");
                    notes.push(note.trim_start().to_string());
                }
            }
            (first_bytes(&body, share), notes.join("\n"))
        }
        _ => (first_bytes(content, share), String::new()),
    };
    let mut out = format!(
        "{kept}\n[truncated: kept {} of {} bytes to fit the context window; \
         narrow the request and run it again; for a file, use offset and limit]",
        kept.len(),
        content.len()
    );
    if !note.is_empty() {
        out.push('\n');
        out.push_str(&note);
    }
    out
}

/// The first `share` bytes of `text`, without a last bracketed line (a note) cut in half.
fn first_bytes(text: &str, share: usize) -> String {
    let mut kept = spec::cap_str(text, share);
    let line_from = kept.rfind('\n').map_or(0, |at| at + 1);
    let line = text[line_from..].split('\n').next().unwrap_or("");
    let cut_in_line = line_from + line.len() > kept.len();
    if cut_in_line && line.len() <= MAX_NOTE_BYTES && line.starts_with('[') && line.ends_with(']') {
        kept.truncate(line_from);
        if kept.ends_with('\n') {
            kept.pop();
        }
    }
    kept
}

/// No note VAM writes under a result is longer.
const MAX_NOTE_BYTES: usize = 512;

/// The messages after a compaction: the system messages, the summary, the tail.
pub fn compacted_messages(
    messages: &[ChatMessage],
    cut: Cut,
    summary_text: &str,
) -> Vec<ChatMessage> {
    let lead = crate::instruction::leading_system_count(messages);
    let summary = spec::summary_message(summary_text, &messages[lead..cut.keep_from]);
    let mut out = Vec::with_capacity(messages.len() - cut.keep_from + lead + 1);
    out.extend_from_slice(&messages[..lead]);
    out.push(summary);
    out.extend_from_slice(&messages[cut.keep_from..]);
    out
}

/// The summary request: the messages unchanged plus the instruction.
pub fn summary_request_messages(messages: &[ChatMessage], plan: Option<&str>) -> Vec<ChatMessage> {
    let mut out = messages.to_vec();
    out.push(spec::instruction_message(plan));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::v1::ToolCall;

    fn m(role: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    fn call(id: &str) -> ChatMessage {
        ChatMessage {
            role: "assistant".into(),
            content: String::new(),
            tool_calls: vec![ToolCall {
                id: id.into(),
                name: "read_file".into(),
                arguments: "{}".into(),
            }],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    fn result(id: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: "tool".into(),
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: id.into(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    fn est(reported: Option<u64>, since: usize, total: usize) -> ContextEstimate {
        ContextEstimate {
            reported_prompt_tokens: reported,
            bytes_since_report: since,
            total_bytes: total,
            message_bytes: total,
        }
    }

    #[test]
    fn the_trigger_is_seventy_percent_of_the_window_everywhere() {
        let window = Some(1000);
        assert_eq!(decide(&est(Some(699), 0, 0), window, TRIGGER_PERCENT), None);
        assert_eq!(
            decide(&est(Some(700), 0, 0), window, TRIGGER_PERCENT),
            Some("tokens")
        );
        // New bytes count at four per token on top of the reported number.
        assert_eq!(
            decide(&est(Some(600), 400, 0), window, TRIGGER_PERCENT),
            Some("tokens")
        );
        assert_eq!(
            decide(&est(Some(600), 396, 0), window, TRIGGER_PERCENT),
            None
        );
        // Without a report (the start of a follow-up) the whole context is estimated.
        assert_eq!(
            decide(&est(None, 0, 2800), window, TRIGGER_PERCENT),
            Some("tokens")
        );
        assert_eq!(decide(&est(None, 0, 2796), window, TRIGGER_PERCENT), None);
    }

    #[test]
    fn without_a_window_only_the_byte_guard_triggers() {
        assert_eq!(
            decide(&est(None, 0, 10_000_000), None, TRIGGER_PERCENT),
            None
        );
        assert_eq!(
            decide(&est(None, 0, BYTES_TRIGGER), None, TRIGGER_PERCENT),
            Some("bytes")
        );
    }

    #[test]
    fn tracker_estimates_from_the_last_report_and_forgets_on_rewrite() {
        let msgs = vec![m("system", "s"), m("user", "u"), m("assistant", "a")];
        let mut t = UsageTracker::default();
        let before = t.estimate(&msgs, 100);
        assert_eq!(before.reported_prompt_tokens, None);
        t.note(500, 2);
        let after = t.estimate(&msgs, 100);
        assert_eq!(after.reported_prompt_tokens, Some(500));
        assert_eq!(after.bytes_since_report, spec::approx_bytes(&msgs[2]));
        t.reset();
        assert_eq!(t.estimate(&msgs, 100).reported_prompt_tokens, None);
    }

    #[test]
    fn the_cut_keeps_the_last_three_rounds_and_never_starts_on_a_result() {
        let mut msgs = vec![m("system", "s"), m("user", "task")];
        for i in 0..5 {
            msgs.push(call(&format!("c{i}")));
            msgs.push(result(&format!("c{i}"), "ok"));
        }
        let cut = plan_cut(&msgs, Some(1), Some(100_000), KEEP_ROUNDS).unwrap();
        // Five rounds: the cut is at the third from last assistant message.
        assert_eq!(cut.keep_from, 2 + 2 * 2);
        assert_ne!(msgs[cut.keep_from].role, "tool");
        assert_eq!(cut.hint_index() as usize, cut.keep_from - 1);
    }

    #[test]
    fn the_hint_index_skips_both_leading_system_messages() {
        let mut msgs = vec![
            m("system", "static"),
            m("system", "per run"),
            m("user", "task"),
        ];
        for i in 0..6 {
            msgs.push(call(&format!("c{i}")));
            msgs.push(result(&format!("c{i}"), "ok"));
        }
        let cut = plan_cut(&msgs, Some(2), Some(100_000), KEEP_ROUNDS).unwrap();
        assert_eq!(cut.lead, 2);
        assert_eq!(cut.hint_index() as usize, cut.keep_from - 2);
    }

    #[test]
    fn the_current_user_message_is_kept_when_it_fits() {
        let msgs = vec![
            m("system", "s"),
            m("user", "old"),
            call("c0"),
            result("c0", "ok"),
            m("assistant", "done"),
            m("user", "now"),
        ];
        let cut = plan_cut(&msgs, Some(5), Some(100_000), KEEP_ROUNDS).unwrap();
        assert!(cut.keep_from <= 5);
        assert!(msgs[cut.keep_from..].iter().any(|x| x.content == "now"));
    }

    #[test]
    fn a_tail_over_the_budget_shrinks_to_the_user_message() {
        // Window 1,000 tokens: the tail budget is 250 tokens = 1,000 bytes.
        let msgs = vec![
            m("system", "s"),
            m("user", "task"),
            call("c0"),
            result("c0", &"x".repeat(4000)),
            m("assistant", &"y".repeat(4000)),
            m("user", "next"),
        ];
        let cut = plan_cut(&msgs, Some(5), Some(1000), KEEP_ROUNDS).unwrap();
        assert_eq!(cut.keep_from, 5);
    }

    #[test]
    fn a_cut_in_the_middle_of_a_tool_loop_keeps_the_open_round() {
        let mut msgs = vec![m("system", "s"), m("user", "task")];
        for i in 0..6 {
            msgs.push(call(&format!("c{i}")));
            msgs.push(result(&format!("c{i}"), &"z".repeat(2000)));
        }
        // The last round is a call with its result: both stay in the tail.
        let cut = plan_cut(&msgs, Some(1), Some(100_000), KEEP_ROUNDS).unwrap();
        let last_call = msgs.len() - 2;
        assert!(cut.keep_from <= last_call);
        assert_eq!(msgs[last_call].role, "assistant");
        assert_eq!(msgs[last_call + 1].role, "tool");
        // The summarised part holds whole rounds only.
        for i in 2..cut.keep_from {
            if msgs[i].role == "assistant" {
                assert_eq!(msgs[i + 1].tool_call_id, msgs[i].tool_calls[0].id);
            }
        }
    }

    #[test]
    fn one_huge_result_is_cut_to_the_round_budget() {
        // Window 10,000 tokens: 15% is 1,500 tokens = 6,000 bytes for the round.
        let mut round = vec![call("c0"), result("c0", &"x".repeat(2_000_000))];
        assert_eq!(cap_round_results(&mut round, 1, Some(10_000)), 1);
        assert!(round[1].content.len() < 6_200, "{}", round[1].content.len());
        assert!(round[1].content.contains("[truncated: kept"));
        assert!(round[1].content.contains("of 2000000 bytes"));
        // After a round of at most this size the estimate stays under 95%.
        let added_tokens = round[1].content.len() as u64 / 4;
        assert!((TRIGGER_PERCENT * 100 + added_tokens) < 9_500);
    }

    /// TU-R326: after the cut the next offset names the first line that is not shown, and no
    /// other note is left in half or lost where it still helps.
    #[test]
    fn a_round_cut_keeps_the_next_offset_right() {
        let named = |tool: &str| {
            let mut c = call("c0");
            c.tool_calls[0].name = tool.into();
            c
        };
        let cut = |tool: &str, content: &str| {
            let mut round = vec![named(tool), result("c0", content)];
            assert_eq!(cap_round_results(&mut round, 1, Some(10_000)), 1);
            assert!(round[1].content.contains(
                "narrow the request and run it again; for a file, use offset and limit]"
            ));
            round.remove(1).content
        };
        let lines: Vec<String> = (41..=900).map(|n| format!("line {n} é")).collect();
        let body = lines.join("\n");
        let read = |stamp: &str| {
            format!("{stamp}{body}\n\n[Truncated: showing lines 41-900 of 2000 total. Read on with offset 901.]")
        };
        for stamp in ["", "Source: skill x\n"] {
            let out = cut("read_file", &read(stamp));
            let shown = out.lines().filter(|l| l.starts_with("line ")).count();
            let (from, to) = (41, 40 + shown);
            assert!(shown > 300 && shown < 860, "{shown}");
            assert_eq!(
                out.lines().last().unwrap(),
                format!(
                    "[Truncated: showing lines {from}-{to} of 2000 total. Read on with offset {}.]",
                    to + 1
                )
            );
            assert!(out.contains(&format!("line {to} é\n[truncated: kept")));
            assert_eq!(out.matches("Read on with offset").count(), 1);
        }

        let note =
            "[Stdout truncated at limit. Send the output to a file, then read the part you need.]";
        let out = cut("run", &format!("{}\n{note}", "x".repeat(9_000)));
        assert!(out.ends_with(note));
        assert_eq!(out.matches("[Stdout").count(), 1);

        // A note the cut lands in goes whole, whoever wrote it.
        let tail = "[Truncated: showing first 200 matches. Narrow the pattern, or set path.]";
        let out = cut("grep", &format!("{}\n{tail}", "x".repeat(5_980)));
        assert!(!out.contains("[Truncated"), "{out}");
        assert!(out.starts_with(&format!("{}\n[truncated: kept 5980 of", "x".repeat(5_980))));

        // A service's own words are never read as a note of `read_file`.
        let out = cut("mcp_x_get", &read(""));
        assert!(!out.contains("Read on with offset"));
    }

    #[test]
    fn several_results_share_the_budget_and_small_ones_are_untouched() {
        let mut round = vec![
            call("a"),
            result("a", &"x".repeat(100_000)),
            result("b", "tiny"),
            result("c", &"y".repeat(100_000)),
        ];
        assert_eq!(cap_round_results(&mut round, 1, Some(10_000)), 2);
        assert_eq!(round[2].content, "tiny");
        let total: usize = round.iter().map(|m| m.content.len()).sum();
        assert!(total < 6_000 + 1024, "{total}");
    }

    #[test]
    fn a_round_within_budget_or_without_a_window_is_left_alone() {
        let mut round = vec![call("a"), result("a", &"x".repeat(1_000))];
        assert_eq!(cap_round_results(&mut round, 1, Some(10_000)), 0);
        let mut big = vec![call("a"), result("a", &"x".repeat(1_000_000))];
        assert_eq!(cap_round_results(&mut big, 1, None), 0);
        assert_eq!(big[1].content.len(), 1_000_000);
    }

    #[test]
    fn a_changed_threshold_changes_the_trigger() {
        let window = Some(1000);
        let e = est(Some(500), 0, 0);
        assert_eq!(decide(&e, window, 70), None);
        assert_eq!(decide(&e, window, 50), Some("tokens"));
        assert_eq!(decide(&est(Some(899), 0, 0), window, 90), None);
        assert_eq!(decide(&est(Some(900), 0, 0), window, 90), Some("tokens"));
    }

    #[test]
    fn keep_rounds_changes_the_cut() {
        let mut msgs = vec![m("system", "s"), m("user", "task")];
        for i in 0..5 {
            msgs.push(call(&format!("c{i}")));
            msgs.push(result(&format!("c{i}"), "r"));
        }
        let one = plan_cut(&msgs, None, Some(100_000), 1).unwrap();
        let three = plan_cut(&msgs, None, Some(100_000), 3).unwrap();
        assert!(one.keep_from > three.keep_from);
    }

    #[test]
    fn nothing_to_summarise_means_no_cut() {
        assert!(plan_cut(
            &[m("system", "s"), m("user", "u")],
            Some(1),
            Some(1000),
            KEEP_ROUNDS
        )
        .is_none());
        assert!(plan_cut(
            &[m("user", "u"), m("assistant", "a"), m("user", "b")],
            None,
            None,
            KEEP_ROUNDS
        )
        .is_none());
    }

    #[test]
    fn compacted_messages_are_system_summary_and_tail() {
        let msgs = vec![
            m("system", "s"),
            m("user", "use bravo.txt"),
            m("assistant", "ok"),
            m("user", "now"),
        ];
        let cut = Cut {
            keep_from: 3,
            lead: 1,
        };
        let out = compacted_messages(&msgs, cut, "Summary: ok.");
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].role, "system");
        assert!(spec::is_summary_message(&out[1]));
        assert!(out[1].content.contains("use bravo.txt"));
        assert_eq!(out[2].content, "now");
    }

    #[test]
    fn compaction_keeps_tool_references_on_retained_messages() {
        let mut kept = m("tool", "loaded");
        kept.tool_call_id = "c9".into();
        kept.tool_references = vec!["box__get_invoice".into()];
        let mut dropped = m("tool", "old");
        dropped.tool_references = vec!["box__list_refunds".into()];
        let msgs = vec![m("system", "s"), m("user", "go"), dropped, kept.clone()];
        let cut = Cut {
            keep_from: 3,
            lead: 1,
        };
        let out = compacted_messages(&msgs, cut, "Summary.");
        assert_eq!(out.last(), Some(&kept));
        let left: Vec<&String> = out.iter().flat_map(|m| &m.tool_references).collect();
        assert_eq!(left, ["box__get_invoice"]);
    }

    #[test]
    fn the_summary_request_is_the_prefix_plus_one_instruction() {
        let msgs = vec![m("system", "s"), m("user", "u"), m("assistant", "a")];
        let req = summary_request_messages(&msgs, Some("- [ ] a"));
        assert_eq!(&req[..3], &msgs[..]);
        assert_eq!(req.len(), 4);
        assert!(spec::is_instruction(&req[3]));
        assert!(req[3].content.contains("- [ ] a"));
    }

    #[test]
    fn compaction_keeps_both_system_messages() {
        let mut messages = vec![
            m("system", "STATIC"),
            m("system", "PER RUN\n\n## Risky steps in this run\nfacts"),
            m("user", "task"),
        ];
        for n in 0..6 {
            messages.push(m("assistant", &format!("step {n} {}", "x".repeat(4000))));
            messages.push(m("user", &format!("more {n}")));
        }
        let cut = plan_cut(&messages, Some(2), Some(2_000), 1).expect("a cut");
        assert!(cut.keep_from > 2, "the cut never falls inside the prompt");
        let out = compacted_messages(&messages, cut, "SUMMARY");
        assert_eq!(out[0].content, "STATIC");
        assert_eq!(out[1].content, messages[1].content);
        let headings: usize = out
            .iter()
            .map(|m| m.content.matches("## Risky steps in this run").count())
            .sum();
        assert_eq!(headings, 1);
        assert_eq!(out[2].role, "user");
        assert!(out[2].content.contains("SUMMARY"));
        assert_eq!(out.iter().filter(|m| m.role == "system").count(), 2);
        assert!(!out[2].content.contains("PER RUN"));
    }
}
