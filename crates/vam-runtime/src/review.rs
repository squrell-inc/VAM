//! The advisor and the judge on the guest side (judge-advisor JA2, JA3).
//!
//! Both are one call with no tools and a fresh context, built from the fixed prompts in
//! `vam_spec::judge_advisor`. vamd decides whether a call is served and by which model; the guest
//! only decides when to ask, keeps its per-task counts, and folds the answer back into the loop.

use std::collections::VecDeque;
use std::path::Path;

use vam_spec::judge_advisor::{
    self as ja, ADVICE_PREFIX, ADVISOR_PER_TASK, JUDGE_PER_TASK, REVIEW_FAIL_PREFIX, TRIGGER_LINE,
};
use vam_spec::v1::{ChatMessage, ContextHint};
use vam_spec::workspace_path::{place, Place, SKILLS_MOUNT};

/// Bytes of one recent-round result the advisor sees.
const ROUND_RESULT_BYTES: usize = 2 * 1024;
/// Rounds of history the advisor sees.
const RECENT_ROUNDS: usize = 3;
/// Bytes of one published page the judge sees.
const PAGE_BYTES: usize = 4 * 1024;
/// Bytes of evidence the judge sees, in all.
const EVIDENCE_BYTES: usize = 12 * 1024;
/// Bytes of one tool result kept as evidence.
const EVIDENCE_ITEM_BYTES: usize = 2 * 1024;
/// Bytes of the plan either role sees.
const PLAN_BYTES: usize = 4 * 1024;

/// What the judge decided for this finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JudgeStep {
    /// Finish now: no judge, a pass, a second verdict, or a judge that failed.
    Finish,
    /// The first fail of the task: these reasons go back into the loop.
    SendBack(Vec<String>),
}

/// Per-task state of the advisor and the judge.
#[derive(Debug, Default)]
pub struct Review {
    /// `loop.escalate`: the advisor may be asked.
    pub escalate: bool,
    /// `loop.verifyBeforeFinish`: finishes may be judged.
    pub verify: bool,
    /// Advisor calls this task (made, failed or refused).
    pub advisor_calls: u32,
    /// Judge calls this task (made, failed or refused).
    pub judge_calls: u32,
    judge_failed: bool,
    /// A trigger waiting for the end of the round (`repair` or `judge_fail`).
    pending: Option<&'static str>,
    /// The invalid-call streak that already fired a repair trigger.
    repair_fired: bool,
    /// The person's steers this task, in order.
    pub steers: Vec<String>,
    /// Pages published this task: (title, path, raw arguments).
    pages: Vec<(String, String, String)>,
    /// Tool names and capped results, newest last, within [`EVIDENCE_BYTES`].
    evidence: VecDeque<(String, String)>,
    evidence_bytes: usize,
}

impl Review {
    pub fn new(harness: &vam_spec::harness::Harness) -> Self {
        Self {
            escalate: harness.loop_.escalate,
            verify: harness.loop_.verify_before_finish,
            ..Self::default()
        }
    }

    /// Called after each invalid call: arms one `repair` trigger when the streak is one below a
    /// repair budget of 2 or more, once per streak (JA-R15).
    pub fn on_invalid_call(&mut self, streak: u32, budget: u32) {
        if streak <= 1 {
            self.repair_fired = false;
        }
        if self.escalate && budget >= 2 && streak + 1 == budget && !self.repair_fired {
            self.repair_fired = true;
            if self.pending.is_none() {
                self.pending = Some("repair");
            }
        }
    }

    /// A valid call ends the streak.
    pub fn on_valid_call(&mut self) {
        self.repair_fired = false;
    }

    /// The trigger for this round's advisor call, if one is due and the task may still ask:
    /// a loop warning wins over a waiting trigger (one call, one trigger).
    pub fn take_trigger(&mut self, loop_warned: bool) -> Option<&'static str> {
        let pending = self.pending.take();
        if !self.escalate || self.advisor_calls >= ADVISOR_PER_TASK {
            return None;
        }
        // A first judge fail asks the advisor before the loop goes on (JA-R26), even when the
        // same round also warned about a loop: that warning is already in the messages.
        if pending == Some("judge_fail") {
            pending
        } else if loop_warned {
            Some("loop_warning")
        } else {
            pending
        }
    }

    /// Notes a tool result as evidence for the judge.
    pub fn note_result(&mut self, tool: &str, result: &str) {
        let item = cap(result, EVIDENCE_ITEM_BYTES);
        self.evidence_bytes += tool.len() + item.len();
        self.evidence.push_back((tool.to_string(), item));
        while self.evidence_bytes > EVIDENCE_BYTES {
            let Some((t, r)) = self.evidence.pop_front() else {
                break;
            };
            self.evidence_bytes -= t.len() + r.len();
        }
    }

    /// Notes a `page_publish` call made this task.
    pub fn note_page(&mut self, args_json: &str) {
        let v: serde_json::Value = serde_json::from_str(args_json).unwrap_or_default();
        let field = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        self.pages
            .push((field("title"), field("path"), cap(args_json, 1024)));
    }

    /// Whether this finish is judged: the lever is on, the task published a page or has a plan of
    /// 2 or more items, it is not the last iteration or a forced finalize, and the task has calls
    /// left (JA-R23).
    pub fn should_judge(&self, plan_items: usize, another_iteration: bool) -> bool {
        self.verify
            && another_iteration
            && self.judge_calls < JUDGE_PER_TASK
            && (!self.pages.is_empty() || plan_items >= 2)
    }

    /// Reads a judge reply (None: the call failed). Only a first `fail` sends work back; a second
    /// verdict, a pass or an error finishes (JA-R26, JA-R27).
    pub fn after_judge(&mut self, reply: Option<&str>) -> JudgeStep {
        let verdict = reply.map_or(ja::Verdict::Error, ja::parse_verdict);
        match verdict {
            ja::Verdict::Fail(reasons) if !self.judge_failed => {
                self.judge_failed = true;
                if self.escalate && self.pending.is_none() {
                    self.pending = Some("judge_fail");
                }
                JudgeStep::SendBack(reasons)
            }
            _ => JudgeStep::Finish,
        }
    }

    /// The pages this task published, for the judge.
    fn pages_section(&self, ws_root: &Path) -> String {
        let mut out = String::new();
        for (title, path, args) in &self.pages {
            out.push_str(&format!("### {title}\n"));
            match read_page(ws_root, path) {
                Some(text) => out.push_str(&text),
                None => out.push_str(args),
            }
            out.push('\n');
        }
        out
    }

    fn evidence_section(&self) -> String {
        let mut out = String::new();
        for (tool, result) in &self.evidence {
            out.push_str(&format!("- {tool}: {result}\n"));
        }
        out
    }
}

/// The frozen brief: the host-written `inputs.hook_context`, read-only (empty when absent).
pub fn brief_from_inputs(inputs: Option<&prost_types::Struct>) -> String {
    match inputs
        .and_then(|s| s.fields.get("hook_context"))
        .and_then(|v| v.kind.as_ref())
    {
        Some(prost_types::value::Kind::StringValue(text)) => text.clone(),
        _ => String::new(),
    }
}

/// The plan items from `.vam/agent/todos.json` (none when `todo_write` is not offered).
pub fn read_plan(ws_root: &Path, todo_offered: bool) -> (usize, String) {
    if !todo_offered {
        return (0, String::new());
    }
    let Ok(text) = std::fs::read_to_string(ws_root.join(".vam/agent/todos.json")) else {
        return (0, String::new());
    };
    let items = serde_json::from_str::<Vec<serde_json::Value>>(&text).unwrap_or_default();
    let lines: Vec<String> = items
        .iter()
        .map(|i| {
            let s = |k: &str| i.get(k).and_then(|x| x.as_str()).unwrap_or("");
            format!("- [{}] {}", s("status"), s("content"))
        })
        .collect();
    (items.len(), cap(&lines.join("\n"), PLAN_BYTES))
}

/// A published page's first bytes, read only from inside the workspace. `path` is read as
/// `page_publish` reads it.
fn read_page(ws_root: &Path, path: &str) -> Option<String> {
    let path = vam_spec::validation::entry_path(path);
    let Ok(Place::Workspace(rel)) = place(path, SKILLS_MOUNT) else {
        return None;
    };
    let bytes = std::fs::read(ws_root.join(rel)).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(cap(&text, PAGE_BYTES))
}

fn cap(text: &str, max: usize) -> String {
    vam_spec::compaction::cap_str(text, max)
}

fn section(out: &mut String, title: &str, body: &str) {
    if body.trim().is_empty() {
        return;
    }
    out.push_str(&format!("## {title}\n{}\n\n", body.trim_end()));
}

fn steers_text(steers: &[String]) -> String {
    steers
        .iter()
        .map(|s| format!("- {s}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The last rounds of the loop: each assistant turn and its results, results capped.
pub fn recent_rounds(messages: &[ChatMessage]) -> String {
    let starts: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == "assistant")
        .map(|(i, _)| i)
        .collect();
    let from = starts
        .len()
        .checked_sub(RECENT_ROUNDS)
        .map_or(starts.first().copied(), |k| starts.get(k).copied());
    let Some(from) = from else {
        return String::new();
    };
    let mut out = String::new();
    for m in &messages[from..] {
        match m.role.as_str() {
            "assistant" => {
                if !m.content.trim().is_empty() {
                    out.push_str(&format!(
                        "assistant: {}\n",
                        cap(&m.content, ROUND_RESULT_BYTES)
                    ));
                }
                for c in &m.tool_calls {
                    out.push_str(&format!(
                        "call {}: {}\n",
                        c.name,
                        cap(&c.arguments, ROUND_RESULT_BYTES)
                    ));
                }
            }
            "tool" => out.push_str(&format!(
                "result: {}\n",
                cap(&m.content, ROUND_RESULT_BYTES)
            )),
            "user" => out.push_str(&format!("note: {}\n", cap(&m.content, ROUND_RESULT_BYTES))),
            _ => {}
        }
    }
    out
}

fn side_request(prompt: &str, body: String) -> Vec<ChatMessage> {
    let msg = |role: &str, content: String| ChatMessage {
        role: role.to_string(),
        content,
        tool_calls: vec![],
        tool_call_id: String::new(),
        images: Vec::new(),
        tool_references: Vec::new(),
    };
    vec![msg("system", prompt.to_string()), msg("user", body)]
}

/// The inputs both roles share.
pub struct Context<'a> {
    pub brief: &'a str,
    pub request: &'a str,
    pub plan: &'a str,
}

/// The advisor request (JA-R15). The trigger line comes last; vamd reads it from there.
pub fn advisor_messages(
    ctx: &Context<'_>,
    review: &Review,
    messages: &[ChatMessage],
    trigger: &str,
) -> Vec<ChatMessage> {
    let mut body = String::new();
    section(&mut body, "Pinned context", ctx.brief);
    section(&mut body, "The person's request", ctx.request);
    section(
        &mut body,
        "The person's later messages",
        &steers_text(&review.steers),
    );
    section(&mut body, "Plan", ctx.plan);
    section(&mut body, "Last rounds", &recent_rounds(messages));
    body.push_str(&format!("{TRIGGER_LINE}{trigger}"));
    side_request(ja::ADVISOR_PROMPT, body)
}

/// The judge request (JA-R23).
pub fn judge_messages(
    ctx: &Context<'_>,
    review: &Review,
    answer: &str,
    ws_root: &Path,
) -> Vec<ChatMessage> {
    let mut body = String::new();
    section(&mut body, "Pinned context", ctx.brief);
    section(&mut body, "The person's request", ctx.request);
    section(
        &mut body,
        "The person's later messages",
        &steers_text(&review.steers),
    );
    section(&mut body, "Final answer", answer);
    section(&mut body, "Plan", ctx.plan);
    section(&mut body, "Published pages", &review.pages_section(ws_root));
    section(&mut body, "Evidence", &review.evidence_section());
    body.push_str("Reply with the JSON verdict only.");
    side_request(ja::JUDGE_PROMPT, body)
}

/// The lane label of an advisor or judge request.
pub fn hint(lane: vam_spec::v1::context_hint::Lane) -> ContextHint {
    ContextHint {
        lane: lane as i32,
        ..Default::default()
    }
}

/// The harness message that carries the advice (JA-R16).
pub fn advice_message(text: &str) -> String {
    format!("{ADVICE_PREFIX}\n{}", text.trim())
}

/// The harness message that carries a failed judge's reasons (JA-R26).
pub fn review_fail_message(reasons: &[String]) -> String {
    let mut out = REVIEW_FAIL_PREFIX.to_string();
    for r in reasons {
        out.push_str(&format!("\n- {r}"));
    }
    out.push_str("\nFix these, then finish again.");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(escalate: bool, verify: bool) -> Review {
        Review {
            escalate,
            verify,
            ..Review::default()
        }
    }

    #[test]
    fn a_repair_trigger_fires_once_per_streak_one_below_the_budget() {
        let mut r = review(true, false);
        r.on_invalid_call(1, 2);
        assert_eq!(r.take_trigger(false), Some("repair"));
        r.advisor_calls += 1;
        // The same streak going on (budget 3, streak 2 then 2 again) fires once.
        let mut r3 = review(true, false);
        r3.on_invalid_call(2, 3);
        assert_eq!(r3.take_trigger(false), Some("repair"));
        r3.on_invalid_call(2, 3);
        assert_eq!(r3.take_trigger(false), None);
        // A new streak fires again.
        r.on_valid_call();
        r.on_invalid_call(1, 2);
        assert_eq!(r.take_trigger(false), Some("repair"));
        // A budget of 1 never triggers; neither does a budget of 0.
        let mut r = review(true, false);
        r.on_invalid_call(1, 1);
        r.on_invalid_call(1, 0);
        assert_eq!(r.take_trigger(false), None);
        // With budget 3 the trigger is at streak 2.
        let mut r = review(true, false);
        r.on_invalid_call(1, 3);
        assert_eq!(r.take_trigger(false), None);
        r.on_invalid_call(2, 3);
        assert_eq!(r.take_trigger(false), Some("repair"));
    }

    #[test]
    fn a_warning_and_a_repair_in_one_round_make_one_loop_warning_call() {
        let mut r = review(true, false);
        r.on_invalid_call(1, 2);
        assert_eq!(r.take_trigger(true), Some("loop_warning"));
        assert_eq!(
            r.take_trigger(false),
            None,
            "the repair trigger was folded in"
        );
    }

    #[test]
    fn the_advisor_stops_at_three_calls_a_task_and_never_without_escalate() {
        let mut r = review(true, false);
        r.advisor_calls = ADVISOR_PER_TASK;
        assert_eq!(r.take_trigger(true), None);
        let mut off = review(false, false);
        off.on_invalid_call(1, 2);
        assert_eq!(off.take_trigger(true), None);
    }

    #[test]
    fn only_a_deliverable_or_a_plan_of_two_is_judged() {
        let mut r = review(false, true);
        assert!(!r.should_judge(1, true), "a short answer is not judged");
        assert!(r.should_judge(2, true));
        assert!(!r.should_judge(2, false), "never on the last iteration");
        r.note_page(r#"{"path":"a.html","kind":"document","title":"A"}"#);
        assert!(r.should_judge(0, true));
        r.judge_calls = JUDGE_PER_TASK;
        assert!(!r.should_judge(2, true));
        assert!(!review(true, false).should_judge(5, true), "off by default");
    }

    #[test]
    fn a_first_fail_sends_back_once_then_the_task_finishes() {
        let mut r = review(true, true);
        let fail = r#"{"verdict":"fail","reasons":["no total"]}"#;
        assert_eq!(
            r.after_judge(Some(fail)),
            JudgeStep::SendBack(vec!["no total".into()])
        );
        assert_eq!(r.take_trigger(false), Some("judge_fail"));
        assert_eq!(r.after_judge(Some(fail)), JudgeStep::Finish);
        // A task_complete that the judge sent back in a round that also warned about a loop
        // still asks the advisor with `judge_fail` before the loop goes on.
        let mut r = review(true, true);
        assert_eq!(
            r.after_judge(Some(fail)),
            JudgeStep::SendBack(vec!["no total".into()])
        );
        assert_eq!(r.take_trigger(true), Some("judge_fail"));
        assert_eq!(r.take_trigger(true), Some("loop_warning"));
        let mut r = review(false, true);
        assert_eq!(
            r.after_judge(None),
            JudgeStep::Finish,
            "a failed call finishes"
        );
        assert_eq!(r.after_judge(Some("not json")), JudgeStep::Finish);
        assert_eq!(
            r.after_judge(Some(r#"{"verdict":"pass"}"#)),
            JudgeStep::Finish
        );
    }

    #[test]
    fn evidence_keeps_the_newest_results_within_its_cap() {
        let mut r = review(false, true);
        for i in 0..20 {
            r.note_result("read_file", &format!("{i}{}", "x".repeat(3000)));
        }
        assert!(r.evidence_bytes <= EVIDENCE_BYTES);
        assert!(r.evidence.back().unwrap().1.starts_with("19"));
    }

    #[test]
    fn the_advisor_request_holds_its_parts_and_ends_with_the_trigger() {
        let mut r = review(true, false);
        r.steers.push("use metric".into());
        let ctx = Context {
            brief: "pinned fact",
            request: "do the thing",
            plan: "- [pending] a",
        };
        let msgs = advisor_messages(&ctx, &r, &[], "repair");
        assert_eq!(msgs[0].role, "system");
        assert_eq!(msgs[0].content, ja::ADVISOR_PROMPT);
        let body = &msgs[1].content;
        for part in ["pinned fact", "do the thing", "use metric", "- [pending] a"] {
            assert!(body.contains(part), "{part} in {body}");
        }
        assert_eq!(ja::trigger_of(body), Some("repair"));
        // An empty brief leaves its section out.
        let ctx = Context { brief: "", ..ctx };
        assert!(!advisor_messages(&ctx, &r, &[], "repair")[1]
            .content
            .contains("Pinned context"));
    }

    #[test]
    fn a_page_outside_the_workspace_is_never_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.html"), "<h1>A</h1>").unwrap();
        assert_eq!(
            read_page(dir.path(), "a.html").as_deref(),
            Some("<h1>A</h1>")
        );
        assert_eq!(read_page(dir.path(), "../etc/passwd"), None);
        assert_eq!(read_page(dir.path(), "/etc/passwd"), None);
    }
}
