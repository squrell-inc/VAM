//! How often a playbook run may be sent back to work after the person skipped a question: it
//! gets one more try, and another only while fewer steps are missing than the last time. What
//! was tried is read from the conversation, so a pause changes nothing.

use vam_spec::v1::ChatMessage;

/// How the host's finish check starts, and the line that names the missing steps.
const INCOMPLETE: &str = "Playbook finish is incomplete";
const MISSING_LINE: &str = "Missing required steps: ";

/// Whether a finish with `missing` steps missing must be the last one. `skipped_before` says a
/// question was skipped before `messages` begin, so every earlier try in them counts.
pub(crate) fn no_try_left(messages: &[ChatMessage], skipped_before: bool, missing: usize) -> bool {
    if missing == 0 {
        return false;
    }
    let after_skip = match (0..messages.len()).find(|&i| is_skip(messages, i)) {
        Some(at) => at + 1,
        None if skipped_before => 0,
        None => return false,
    };
    (after_skip..messages.len())
        .rev()
        .find_map(|i| earlier_try(messages, i))
        .is_some_and(|before| missing >= before)
}

/// The name of the tool whose call the message at `index` answers.
fn answered_tool(messages: &[ChatMessage], index: usize) -> Option<&str> {
    let message = messages.get(index).filter(|m| m.role == "tool")?;
    messages[..index]
        .iter()
        .rev()
        .flat_map(|m| m.tool_calls.iter())
        .find(|call| call.id == message.tool_call_id)
        .map(|call| call.name.as_str())
}

/// Whether the message at `index` is `ask_user`'s result for a skipped question.
fn is_skip(messages: &[ChatMessage], index: usize) -> bool {
    answered_tool(messages, index) == Some(vam_spec::outbox::ASK_USER_TOOL)
        && serde_json::from_str::<serde_json::Value>(&messages[index].content)
            .is_ok_and(|result| result.get("skipped") == Some(&serde_json::Value::Bool(true)))
}

/// The number of missing steps named by the finish check at `index`, when that message is one:
/// a user message after a text reply, or the result of `task_complete`.
fn earlier_try(messages: &[ChatMessage], index: usize) -> Option<usize> {
    let message = &messages[index];
    let from_check = message.role == "user"
        || answered_tool(messages, index) == Some(crate::skills::TASK_COMPLETE_TOOL_NAME);
    if !from_check || !message.content.starts_with(INCOMPLETE) {
        return None;
    }
    let steps = message
        .content
        .lines()
        .find_map(|line| line.strip_prefix(MISSING_LINE))?;
    Some(steps.trim_end_matches('.').split(", ").count())
}
