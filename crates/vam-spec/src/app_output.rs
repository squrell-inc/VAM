//! What a page app's logic answered (AP-R31 to AP-R33, `design/pages-apps.md` 4.5).
//!
//! One reading of `RunAppHandlerResponse` for a real press (vamd) and for a test on a copy
//! (`try_app`, in the guest), so the two cannot drift apart. It says what the answer means; each
//! caller words its own reply around it.

use serde_json::{Map, Value};

use crate::v1::RunAppHandlerResponse;

/// Longest `result.message` handed on, in characters.
pub const MAX_MESSAGE_CHARS: usize = 200;
/// Longest `error.message` of an app that refused, in characters.
pub const MAX_APP_MESSAGE_CHARS: usize = 1000;
/// Longest `error.code` of an app that refused, in characters.
pub const MAX_APP_CODE_CHARS: usize = 100;

/// `text` cut to `max` characters.
pub fn clip_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// What the logic's answer means.
#[derive(Debug, Clone, PartialEq)]
pub enum HandlerAnswer {
    /// `handler_timeout`: it ran past its time and was stopped.
    TimedOut,
    /// `output_too_large`: it wrote more than a call may return.
    OutputTooLarge,
    /// `handler_exit`: it ended with a code other than 0.
    Exited { code: i32 },
    /// `handler_bad_output`: its output is not the agreed JSON; `why` says what is wrong.
    BadOutput { why: String },
    /// `app_error`: `ok` is false, with the app's own code and message, both cut to their limits.
    Refused { code: String, message: String },
    /// `ok` is true. `result` is an object whose `message` is cut to its limit.
    Worked { result: Value, state: Option<Value> },
}

impl HandlerAnswer {
    /// The error code of an answer that did not work.
    pub fn error_code(&self) -> Option<&'static str> {
        match self {
            Self::TimedOut => Some("handler_timeout"),
            Self::OutputTooLarge => Some("output_too_large"),
            Self::Exited { .. } => Some("handler_exit"),
            Self::BadOutput { .. } => Some("handler_bad_output"),
            Self::Refused { .. } => Some("app_error"),
            Self::Worked { .. } => None,
        }
    }

    /// What went wrong, in words. `timeout_secs` is the time the logic was given.
    pub fn error_text(&self, timeout_secs: u64) -> Option<String> {
        match self {
            Self::TimedOut => Some(format!(
                "the handler ran longer than {timeout_secs} seconds and was stopped"
            )),
            Self::OutputTooLarge => {
                Some("the handler wrote more output than a call may return".to_string())
            }
            Self::Exited { code } => Some(format!("the handler exited with code {code}")),
            Self::BadOutput { why } => Some(format!(
                "the handler's output is not the contract JSON: {why}"
            )),
            Self::Refused { .. } => Some("the app refused the call".to_string()),
            Self::Worked { .. } => None,
        }
    }
}

/// Reads the guest's answer of one handler run.
pub fn read_answer(resp: &RunAppHandlerResponse) -> HandlerAnswer {
    if resp.timed_out {
        return HandlerAnswer::TimedOut;
    }
    if resp.stdout_truncated {
        return HandlerAnswer::OutputTooLarge;
    }
    if resp.exit_code != 0 {
        return HandlerAnswer::Exited {
            code: resp.exit_code,
        };
    }
    let bad = |why: &str| HandlerAnswer::BadOutput {
        why: why.to_string(),
    };
    let Ok(Value::Object(out)) = serde_json::from_slice::<Value>(&resp.stdout) else {
        return bad("stdout is not one JSON object");
    };
    match out.get("ok").and_then(Value::as_bool) {
        Some(false) => {
            let err = out.get("error").and_then(Value::as_object);
            let text = |k: &str| err.and_then(|e| e.get(k)).and_then(Value::as_str);
            match (text("code"), text("message")) {
                (Some(code), Some(message)) => HandlerAnswer::Refused {
                    code: clip_chars(code, MAX_APP_CODE_CHARS),
                    message: clip_chars(message, MAX_APP_MESSAGE_CHARS),
                },
                _ => bad("`error` needs a `code` and a `message`"),
            }
        }
        Some(true) => {
            let mut result = match out.get("result") {
                None | Some(Value::Null) => Value::Object(Map::new()),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => return bad("`result` is not an object"),
            };
            if let Some(Value::String(m)) = result.get("message") {
                let clipped = clip_chars(m, MAX_MESSAGE_CHARS);
                result["message"] = Value::String(clipped);
            }
            let state = match out.get("state") {
                None | Some(Value::Null) => None,
                Some(v @ Value::Object(_)) => Some(v.clone()),
                Some(_) => return bad("`state` is not an object"),
            };
            if !resp.snapshot_error.is_empty() {
                return bad(&resp.snapshot_error);
            }
            HandlerAnswer::Worked { result, state }
        }
        None => bad("`ok` is not true or false"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answered(stdout: Value) -> RunAppHandlerResponse {
        RunAppHandlerResponse {
            stdout: stdout.to_string().into_bytes(),
            ..Default::default()
        }
    }

    #[test]
    fn a_good_answer_keeps_its_state_and_cuts_its_message() {
        let long = "x".repeat(300);
        let got = read_answer(&answered(
            json!({"ok": true, "result": {"message": long}, "state": {"n": 1}}),
        ));
        let HandlerAnswer::Worked { result, state } = got else {
            panic!("{got:?}");
        };
        assert_eq!(result["message"].as_str().unwrap().len(), MAX_MESSAGE_CHARS);
        assert_eq!(state, Some(json!({"n": 1})));
        assert_eq!(
            read_answer(&answered(json!({"ok": true}))),
            HandlerAnswer::Worked {
                result: json!({}),
                state: None
            }
        );
    }

    #[test]
    fn a_refusal_needs_a_code_and_a_message() {
        assert_eq!(
            read_answer(&answered(
                json!({"ok": false, "error": {"code": "no", "message": "said no"}})
            )),
            HandlerAnswer::Refused {
                code: "no".into(),
                message: "said no".into()
            }
        );
        let bad = read_answer(&answered(json!({"ok": false, "error": {"code": "no"}})));
        assert_eq!(bad.error_code(), Some("handler_bad_output"));
    }

    #[test]
    fn every_fault_has_its_code_and_words() {
        let base = RunAppHandlerResponse::default();
        let timed_out = RunAppHandlerResponse {
            timed_out: true,
            exit_code: 124,
            ..base.clone()
        };
        let cut = RunAppHandlerResponse {
            stdout_truncated: true,
            ..base.clone()
        };
        let exited = RunAppHandlerResponse {
            exit_code: 3,
            ..base.clone()
        };
        let snapshot = RunAppHandlerResponse {
            snapshot_error: "snapshot not written: full".into(),
            ..answered(json!({"ok": true}))
        };
        for (resp, code, words) in [
            (timed_out, "handler_timeout", "longer than 7 seconds"),
            (cut, "output_too_large", "more output"),
            (exited, "handler_exit", "exited with code 3"),
            (base, "handler_bad_output", "not one JSON object"),
            (answered(json!([1])), "handler_bad_output", "not one JSON"),
            (answered(json!({"ok": 1})), "handler_bad_output", "`ok`"),
            (
                answered(json!({"ok": true, "result": 1})),
                "handler_bad_output",
                "`result`",
            ),
            (
                answered(json!({"ok": true, "state": []})),
                "handler_bad_output",
                "`state`",
            ),
            (snapshot, "handler_bad_output", "snapshot not written"),
        ] {
            let got = read_answer(&resp);
            assert_eq!(got.error_code(), Some(code));
            let text = got.error_text(7).unwrap();
            assert!(text.contains(words), "{text}");
        }
    }
}
