//! What the model reads when a call was stopped or failed (tool use TU3, TU-R309 to TU-R316).
//!
//! The words are chosen from the host's typed code and the step the call was in, never from a
//! text a service wrote. "Nothing was sent" is said only where that is certain.

use vam_spec::v1::ErrorStatus;

use crate::RuntimeError;

const INVALID_ARGUMENT: i32 = 3;
const NOT_FOUND: i32 = 5;
const PERMISSION_DENIED: i32 = 7;
/// In the security check: the recorded answer of a call that did run is too big to replay.
const REPLAY_TOO_BIG: i32 = 8;
/// In the run step: the host proved that the call never left.
const UNSENT: i32 = 9;

/// How a call ended, as far as its answer's own text does not say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// The text is the tool's own result or error.
    Said,
    /// The call was refused or never left.
    NotDone,
    /// VAM failed or lost contact: the call may have gone through.
    Unknown,
}

/// A tool result for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    pub text: String,
    pub end: End,
}

impl From<String> for Answer {
    fn from(text: String) -> Self {
        Self {
            text,
            end: End::Said,
        }
    }
}

impl Answer {
    fn not_done(text: String) -> Self {
        Self {
            text,
            end: End::NotDone,
        }
    }
}

fn not_sent(tool: &str) -> Answer {
    Answer::not_done(format!(
        "tool_error: VAM could not run '{tool}'. Nothing was sent. This is not a permission \
         problem. Try once more, then say VAM failed."
    ))
}

/// VAM failed, and the call may have left.
pub(crate) fn maybe_sent(tool: &str) -> Answer {
    Answer {
        text: format!(
            "tool_error: VAM failed while running '{tool}'. It may have gone through. Check \
             before you try again."
        ),
        end: End::Unknown,
    }
}

/// The host went away while the call was running.
pub(crate) fn lost(tool: &str) -> Answer {
    Answer {
        text: format!(
            "tool_error: VAM lost contact while running '{tool}'. It may have gone through. \
             Check before you try again."
        ),
        end: End::Unknown,
    }
}

/// The tool that is not here is `tool`, or the one a playbook step wanted: the host's sentence
/// names it.
fn not_here(tool: &str, error: &ErrorStatus) -> Answer {
    let host_said =
        error.message.starts_with("Tool '") && error.message.ends_with("' isn't available here.");
    Answer::not_done(if host_said {
        format!("Error: {}", error.message)
    } else {
        format!("Error: Tool '{tool}' isn't available here.")
    })
}

fn invalid_arguments(tool: &str, why: &str) -> Answer {
    Answer::not_done(format!(
        "tool_error: {}{tool}: {why}",
        vam_spec::call_check::INVALID_ARGS_PREFIX
    ))
}

/// A refusal of the policy, a person or a limit, with the host's fix line.
fn denied(tool: &str, error: Option<&ErrorStatus>) -> Answer {
    let why = error.map_or("Tool execution denied by host policy", |e| &e.message);
    // A question the person skipped is not asked again: the refusal text is the whole result.
    if tool == vam_spec::outbox::ASK_USER_TOOL {
        if let Some(text) = why.strip_prefix(vam_spec::outbox::QUESTION_SKIPPED_MARKER) {
            return Answer::not_done(text.to_string());
        }
    }
    let text = format!("Error: Tool '{tool}' was denied by security policy: {why}");
    // One host-typed line, from the denial's enums and host identifier only (never from the
    // diagnostic, a tool's output or the model's words). None when the host gave no fix.
    Answer::not_done(
        match error.and_then(|e| crate::denial_line::fix_line(&e.details)) {
            Some(line) => format!("{text}\n{line}"),
            None => text,
        },
    )
}

/// The refusals and bad inputs that read the same in both steps.
fn refused(tool: &str, error: &ErrorStatus) -> Option<Answer> {
    match error.code {
        PERMISSION_DENIED => Some(denied(tool, Some(error))),
        NOT_FOUND => Some(not_here(tool, error)),
        INVALID_ARGUMENT => Some(invalid_arguments(tool, &error.message)),
        _ => None,
    }
}

/// The security check stopped the call. `carried_over`: the call comes from a restored round or
/// an approval, so an earlier try of it may have left.
pub(crate) fn check_stopped(tool: &str, carried_over: bool, error: Option<&ErrorStatus>) -> Answer {
    let Some(error) = error else {
        return denied(tool, None);
    };
    refused(tool, error).unwrap_or_else(|| {
        tracing::warn!(
            tool,
            code = error.code,
            "the security check failed: {}",
            error.message
        );
        no_yes(tool, carried_over || error.code == REPLAY_TOO_BIG)
    })
}

/// The security check gave no answer. A tool can't run without a yes, so a new call never left.
pub(crate) fn check_lost(tool: &str, carried_over: bool, error: &RuntimeError) -> Answer {
    if let RuntimeError::InvalidArguments(why) = error {
        return invalid_arguments(tool, why);
    }
    tracing::warn!(tool, "the security check gave no answer: {error}");
    no_yes(tool, carried_over)
}

/// There is no usable yes for the call.
pub(crate) fn no_yes(tool: &str, may_have_left: bool) -> Answer {
    if may_have_left {
        maybe_sent(tool)
    } else {
        not_sent(tool)
    }
}

/// The call did run before, and its recorded answer is missing.
pub(crate) fn replay_without_answer() -> Answer {
    Answer {
        text: "tool_error: the host replayed this call without its recorded answer".to_string(),
        end: End::Unknown,
    }
}

/// The run step answered with a typed error.
pub(crate) fn run_failed(tool: &str, error: &ErrorStatus) -> Answer {
    refused(tool, error).unwrap_or_else(|| {
        tracing::warn!(
            tool,
            code = error.code,
            "the run step failed: {}",
            error.message
        );
        if error.code == UNSENT {
            not_sent(tool)
        } else {
            maybe_sent(tool)
        }
    })
}
