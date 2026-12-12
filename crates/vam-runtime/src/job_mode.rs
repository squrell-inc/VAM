//! Job mode for long plans (ledger views LV3, `loop.jobMode: long`).
//!
//! Once the agent's todo list holds `loop.jobMinSteps` open steps assigned to itself, the loop
//! keeps a copy of its main transcript and runs each such step as a fresh, small context: the
//! system messages, the task's first message, the plan and "do step <id> only", then that step's
//! turns. When the steps are done (or a step fails twice) it goes back to the kept transcript
//! with one message of results. This module holds the pure parts; the loop in `agent.rs` drives
//! it. Job requests never offer the `memory` tool (LV-R26).

use std::path::Path;

use vam_spec::v1::{ChatMessage, ContextHint};

/// Longest step result line kept for the results message (LV-R23).
pub const RESULT_LINE_BYTES: usize = 200;
/// A step that ends this many times without being completed ends job mode (LV-R24).
pub const MISSES_BEFORE_FALLBACK: u32 = 2;
/// The tool job requests never offer (LV-R26).
pub const MEMORY_TOOL: &str = "memory";
/// Finishing the whole task is never a step's call.
pub const TASK_COMPLETE_TOOL: &str = "task_complete";

const TODO_FILE: &str = ".vam/agent/todos.json";

/// One plan step the agent assigned to itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub content: String,
}

/// The loop's job mode state while it runs steps.
#[derive(Debug, Clone)]
pub struct Job {
    /// The main transcript as it stood when job mode began.
    pub kept: Vec<ChatMessage>,
    /// The step being run.
    pub step: Step,
    /// How many times this step ended without being completed.
    pub misses: u32,
    /// Each finished step's id and result line, in order.
    pub results: Vec<(String, String)>,
    /// The last text the model wrote in this step.
    pub last_text: String,
}

impl Job {
    pub fn new(kept: Vec<ChatMessage>, step: Step) -> Self {
        Self {
            kept,
            step,
            misses: 0,
            results: Vec::new(),
            last_text: String::new(),
        }
    }

    /// Records the current step's result and moves to `next`.
    pub fn advance(&mut self, next: Step) {
        self.finish_step();
        self.step = next;
        self.misses = 0;
        self.last_text.clear();
    }

    /// Records the current step's result line.
    pub fn finish_step(&mut self) {
        let line = result_line(&self.last_text);
        self.results.push((self.step.id.clone(), line));
    }
}

fn items(ws_root: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(ws_root.join(TODO_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
        .unwrap_or_default()
}

fn field<'a>(item: &'a serde_json::Value, key: &str) -> &'a str {
    item.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

/// The open steps assigned to the agent itself, in list order: pending or in progress, with no
/// assignee or `self` (LV-R21). Blocked, completed and canceled steps are not open.
pub fn open_own_steps(ws_root: &Path) -> Vec<Step> {
    items(ws_root)
        .iter()
        .filter(|i| matches!(field(i, "status"), "pending" | "in_progress"))
        .filter(|i| matches!(field(i, "assignee"), "" | "self"))
        .filter(|i| !field(i, "id").is_empty())
        .map(|i| Step {
            id: field(i, "id").to_string(),
            content: field(i, "content").to_string(),
        })
        .collect()
}

/// True when the step is completed (or canceled) on the todo list.
pub fn step_done(ws_root: &Path, id: &str) -> bool {
    items(ws_root)
        .iter()
        .any(|i| field(i, "id") == id && matches!(field(i, "status"), "completed" | "canceled"))
}

/// The first line of the model's text, at most `RESULT_LINE_BYTES` bytes.
pub fn result_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("done");
    vam_spec::compaction::cap_str(line, RESULT_LINE_BYTES)
}

fn user(content: String) -> ChatMessage {
    ChatMessage {
        role: "user".to_string(),
        content,
        tool_calls: vec![],
        tool_call_id: String::new(),
        images: Vec::new(),
        tool_references: Vec::new(),
    }
}

/// The opening of a step's fresh context (LV-R22): the main transcript's leading system
/// messages, the task's first user message (the one holding `instruction`, else the first), and
/// one message with the plan and the step to do.
pub fn opening(
    main: &[ChatMessage],
    instruction: &str,
    plan: &str,
    step: &Step,
) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = main
        .iter()
        .take_while(|m| m.role == "system")
        .cloned()
        .collect();
    // The task's own message; after a compaction moved it into a summary, the instruction.
    match main
        .iter()
        .find(|m| m.role == "user" && m.content == instruction)
    {
        Some(task) => out.push(task.clone()),
        None => out.push(user(instruction.to_string())),
    }
    out.push(user(format!(
        "Plan:\n{}\n\nDo step {} only: {}. When it is done, mark it completed with todo_write \
         and reply with one result line.",
        plan.trim(),
        step.id,
        step.content.trim()
    )));
    out
}

/// The message that brings the step results back to the main transcript (LV-R23).
pub fn results_message(results: &[(String, String)]) -> ChatMessage {
    let mut text = String::from("Step results (job mode):");
    for (id, line) in results {
        text.push_str(&format!("\n{id}. {line}"));
    }
    text.push_str("\nGo on with the task.");
    user(text)
}

/// The message that brings the loop back after a failed step (LV-R24).
pub fn fallback_message(results: &[(String, String)], stopped_at: &str) -> ChatMessage {
    let mut text = format!("Job mode stopped at step {stopped_at}.");
    for (id, line) in results {
        text.push_str(&format!("\n{id}. {line}"));
    }
    text.push_str("\nGo on with the task here.");
    user(text)
}

/// The hint every job request carries: the job lane, with the step id in `reason` (LV-R22).
pub fn hint(step_id: &str) -> ContextHint {
    ContextHint {
        lane: vam_spec::v1::context_hint::Lane::Job as i32,
        reason: step_id.to_string(),
        ..Default::default()
    }
}

/// The tools a job request offers: the main request's, without `memory` (LV-R26) and without
/// `task_complete` (a step never finishes the whole task).
pub fn tools(request_tools: &[vam_spec::v1::ToolSpec]) -> Vec<vam_spec::v1::ToolSpec> {
    request_tools
        .iter()
        .filter(|t| t.name != MEMORY_TOOL && t.name != TASK_COMPLETE_TOOL)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content: content.into(),
            ..Default::default()
        }
    }

    fn write_todos(dir: &Path, json: &str) {
        std::fs::create_dir_all(dir.join(".vam/agent")).unwrap();
        std::fs::write(dir.join(TODO_FILE), json).unwrap();
    }

    #[test]
    fn only_open_steps_of_the_agent_itself_count() {
        let dir = tempfile::tempdir().unwrap();
        write_todos(
            dir.path(),
            r#"[{"id":"1","content":"a","status":"pending"},
                {"id":"2","content":"b","status":"in_progress","assignee":"self"},
                {"id":"3","content":"c","status":"pending","assignee":"background"},
                {"id":"4","content":"d","status":"completed"},
                {"id":"5","content":"e","status":"blocked"}]"#,
        );
        let ids: Vec<_> = open_own_steps(dir.path())
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, vec!["1", "2"]);
        assert!(step_done(dir.path(), "4"));
        assert!(!step_done(dir.path(), "1"));
        assert!(open_own_steps(&dir.path().join("none")).is_empty());
    }

    #[test]
    fn job_request_holds_only_the_current_step() {
        let main = vec![
            msg("system", "SYS"),
            msg("user", "the task"),
            msg("assistant", "step one turn"),
            msg("tool", "step one result"),
        ];
        let step = Step {
            id: "2".into(),
            content: "write b".into(),
        };
        let open = opening(&main, "the task", "- [completed] a\n- [pending] b", &step);
        let roles: Vec<_> = open.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["system", "user", "user"]);
        assert_eq!(open[1].content, "the task");
        assert!(open[2].content.contains("Do step 2 only: write b."));
        assert!(open[2].content.contains("- [pending] b"));
        assert!(!open.iter().any(|m| m.content.contains("step one")));
        let h = hint("2");
        assert_eq!(h.lane, vam_spec::v1::context_hint::Lane::Job as i32);
        assert_eq!(h.reason, "2");
    }

    #[test]
    fn job_requests_offer_no_memory_tool() {
        let spec = |name: &str| vam_spec::v1::ToolSpec {
            name: name.into(),
            ..Default::default()
        };
        let kept = tools(&[
            spec("read_file"),
            spec(MEMORY_TOOL),
            spec(TASK_COMPLETE_TOOL),
            spec("todo_write"),
        ]);
        let names: Vec<_> = kept.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["read_file", "todo_write"]);
    }

    #[test]
    fn results_keep_one_short_line_per_step() {
        let mut job = Job::new(
            vec![],
            Step {
                id: "1".into(),
                content: "a".into(),
            },
        );
        job.last_text = format!("\n  {}\nmore", "x".repeat(300));
        job.advance(Step {
            id: "2".into(),
            content: "b".into(),
        });
        job.finish_step();
        assert_eq!(job.results[0].1.len(), RESULT_LINE_BYTES);
        assert_eq!(job.results[1], ("2".to_string(), "done".to_string()));
        let back = results_message(&job.results);
        assert!(back.content.starts_with("Step results (job mode):\n1. xxx"));
        assert!(fallback_message(&[], "3")
            .content
            .contains("stopped at step 3"));
    }
}
