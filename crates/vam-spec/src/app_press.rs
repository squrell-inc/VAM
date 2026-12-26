//! What an app's logic reads on stdin for one press (design `pages-apps.md` 4.5), and who
//! pressed (UA-R12, UA-R13). Shared by vamd and the agent's machine.

use serde_json::{json, Map, Value};

/// Who pressed, as the app's logic reads it in `by`. It is built from what VAM knows, never from
/// the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PressedBy {
    Person { name: String },
    Agent { name: String },
}

impl PressedBy {
    pub fn to_json(&self) -> Value {
        let (kind, name) = match self {
            PressedBy::Person { name } => ("person", name),
            PressedBy::Agent { name } => ("agent", name),
        };
        json!({ "kind": kind, "name": name })
    }
}

/// The handler's stdin. `now` is an RFC 3339 time and `input` has passed
/// [`check_input`](crate::app_input::check_input).
pub fn handler_stdin(
    call_id: &str,
    action: &str,
    input: &Map<String, Value>,
    by: &PressedBy,
    now: &str,
) -> Vec<u8> {
    json!({
        "v": 1,
        "action": action,
        "input": input,
        "callId": call_id,
        "now": now,
        "by": by.to_json(),
    })
    .to_string()
    .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UA-R12, UA-R13: `v` stays 1, both kinds are written, and an input value named `by` stays
    /// in `input`.
    #[test]
    fn the_stdin_says_who_pressed_beside_the_input() {
        let mut input = Map::new();
        input.insert("by".into(), json!("typed"));
        for (by, want) in [
            (
                PressedBy::Person { name: "Ana".into() },
                json!({ "kind": "person", "name": "Ana" }),
            ),
            (
                PressedBy::Agent {
                    name: "Squrell PA".into(),
                },
                json!({ "kind": "agent", "name": "Squrell PA" }),
            ),
        ] {
            let bytes = handler_stdin("pc_1", "add", &input, &by, "2026-01-01T00:00:00Z");
            let got: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                got,
                json!({ "v": 1, "action": "add", "input": { "by": "typed" }, "callId": "pc_1",
                    "now": "2026-01-01T00:00:00Z", "by": want })
            );
        }
    }
}
