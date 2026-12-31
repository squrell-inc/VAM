//! What a page app's logic answered (AP-R31 to AP-R33, `design/pages-apps.md` 4.5).
//!
//! One reading of `RunAppHandlerResponse` for a real press (vamd) and for a test on a copy
//! (`try_app`, in the guest), so the two cannot drift apart. It says what the answer means; each
//! caller words its own reply around it.

use serde_json::{Map, Value};

use crate::app_core::{
    CorePart, Place, MAX_CORE_LIST, MAX_FAULTS, MAX_TRIED_ROWS, MAX_WRONG_CHARS,
};
use crate::app_place::MAX_AT_BYTES;
use crate::v1::RunAppHandlerResponse;

/// Longest `result.message` handed on, in characters.
pub const MAX_MESSAGE_CHARS: usize = 200;
/// Longest `error.message` of an app that refused, in characters.
pub const MAX_APP_MESSAGE_CHARS: usize = 1000;
/// Longest `error.code` of an app that refused, in characters.
pub const MAX_APP_CODE_CHARS: usize = 100;

/// Rounds of `core.tried` kept, and the bytes of their data together. `vam-app` gives at most
/// three rounds of 48 KB.
const MAX_TRIED_ROUNDS: usize = 3;
const MAX_TRIED_BYTES: usize = 160 * 1024;

fn cut_tried(rounds: &mut Vec<Map<String, Value>>) {
    rounds.truncate(MAX_TRIED_ROUNDS);
    let mut room = MAX_TRIED_BYTES;
    for round in rounds {
        round.retain(|name, found| {
            if let Value::Array(rows) = found {
                rows.truncate(MAX_TRIED_ROWS);
            }
            let size = name.len() + found.to_string().len();
            let fits = size <= room;
            if fits {
                room -= size;
            }
            fits
        });
    }
}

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

/// The part that only `vam-app` gives (full-apps FA-R6), from the same output that
/// [`read_answer`] reads: `None` without a `core`, or with one of another shape. The machine is not
/// trusted, so lists and texts are cut to their limits.
pub fn read_core(resp: &RunAppHandlerResponse) -> Option<CorePart> {
    let Ok(Value::Object(mut out)) = serde_json::from_slice::<Value>(&resp.stdout) else {
        return None;
    };
    let core = out.remove("core").filter(Value::is_object)?;
    let mut core: CorePart = serde_json::from_value(core).ok()?;
    let cut = |text: &mut String| *text = clip_chars(text, MAX_WRONG_CHARS);
    core.more.truncate(MAX_CORE_LIST);
    core.more.iter_mut().for_each(cut);
    core.changes.truncate(MAX_CORE_LIST);
    core.changes.iter_mut().for_each(cut);
    core.pages = std::mem::take(&mut core.pages)
        .into_iter()
        .take(MAX_CORE_LIST)
        .map(|(mut name, page)| {
            cut(&mut name);
            (name, page)
        })
        .collect();
    // A place over the size of one is none; it is checked against the routes by who uses it.
    core.at = core
        .at
        .take()
        .filter(|at| serde_json::to_vec(at).is_ok_and(|bytes| bytes.len() <= MAX_AT_BYTES));
    if let Some(at) = &mut core.at {
        cut(&mut at.screen);
        at.menu.iter_mut().for_each(cut);
    }
    cut_tried(&mut core.tried);
    // The guest takes the picture out before the answer leaves the machine.
    core.picture = None;
    core.faults.truncate(MAX_FAULTS);
    for fault in &mut core.faults {
        cut(&mut fault.file);
        cut(&mut fault.wrong);
        cut(&mut fault.fix);
        match &mut fault.place {
            Some(Place::Question(name) | Place::Action(name)) => cut(name),
            None => {}
        }
    }
    // Every question and shape is kept: the whole answer is 256 KB at most.
    core.columns = std::mem::take(&mut core.columns)
        .into_iter()
        .map(|(mut name, mut columns)| {
            cut(&mut name);
            columns.truncate(MAX_CORE_LIST);
            for column in &mut columns {
                cut(&mut column.name);
                cut(&mut column.kind);
                column.note.iter_mut().for_each(cut);
            }
            (name, columns)
        })
        .collect();
    Some(core)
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

    #[test]
    fn core_is_kept_for_each_kind_of_answer() {
        let core = json!({"needs": "tables", "more": ["todos"], "columns": {
            "todos": [{"name": "title", "type": "TEXT"}]
        }, "faults": [{"file": "queries.sql", "line": 2, "place": {"question": "todos"},
                       "wrong": "w", "fix": "f"}]});
        let good = answered(json!({"ok": true, "state": {"todos": []}, "core": core}));
        let refused = answered(json!({
            "ok": false, "error": {"code": "needs_prepare", "message": "m"}, "core": core
        }));
        for resp in [good, refused] {
            let got = read_core(&resp).unwrap();
            assert_eq!(got.needs, Some(crate::app_core::Needs::Tables));
            assert_eq!(got.more, ["todos"]);
            assert_eq!(got.faults[0].place, Some(Place::Question("todos".into())));
            assert_eq!(got.columns["todos"][0].kind, "TEXT");
        }
    }

    #[test]
    fn an_old_answer_reads_as_before_also_one_with_a_core_of_its_own() {
        assert_eq!(read_core(&answered(json!({"ok": true}))), None);
        for core in [json!("mine"), json!([1]), json!({"needs": "coffee"})] {
            let resp = answered(json!({"ok": true, "state": {"n": 1}, "core": core}));
            assert_eq!(read_core(&resp), None, "{core}");
            assert_eq!(
                read_answer(&resp),
                HandlerAnswer::Worked {
                    result: json!({}),
                    state: Some(json!({"n": 1}))
                }
            );
        }
    }

    #[test]
    fn core_is_cut_to_its_limits() {
        let fault = json!({"file": "f", "wrong": "w".repeat(900), "fix": "x".repeat(900)});
        let core = json!({"faults": vec![fault; 30], "more": vec!["a"; 500]});
        let got = read_core(&answered(json!({"ok": false, "core": core}))).unwrap();
        assert_eq!(got.faults.len(), MAX_FAULTS);
        assert_eq!(got.faults[0].wrong.len(), MAX_WRONG_CHARS);
        assert_eq!(got.faults[0].fix.len(), MAX_WRONG_CHARS);
        assert_eq!(got.more.len(), MAX_CORE_LIST);
    }

    #[test]
    fn core_cuts_the_tried_rows() {
        let round = json!({"a": vec![1; 50], "b": "x".repeat(100_000), "c": "x".repeat(100_000)});
        let core = json!({"tried": vec![round; 5]});
        let got = read_core(&answered(json!({"ok": true, "core": core}))).unwrap();
        assert_eq!(got.tried.len(), MAX_TRIED_ROUNDS);
        assert_eq!(got.tried[0]["a"].as_array().unwrap().len(), MAX_TRIED_ROWS);
        let kept: usize = got.tried.iter().map(|r| json!(r).to_string().len()).sum();
        assert!(kept <= MAX_TRIED_BYTES + 100, "{kept}");
    }

    /// An app may have more questions than any other list holds, and a publish checks the page
    /// against the columns of each.
    #[test]
    fn core_keeps_the_columns_of_every_question() {
        let columns: Map<String, Value> = (0..MAX_CORE_LIST + 100)
            .map(|i| (format!("q{i:04}"), json!([{"name": "a", "type": ""}])))
            .collect();
        let core = json!({"columns": columns});
        let got = read_core(&answered(json!({"ok": true, "core": core}))).unwrap();
        assert_eq!(got.columns.len(), MAX_CORE_LIST + 100);
    }
}
