//! What vamd and `vam-app`, the program that runs an app made of files, tell each other
//! (full-apps FA-R6): one request in, one answer out. The machine is not trusted, so
//! [`crate::app_output::read_core`] cuts what it hands on to the limits here.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::app_ask;
use crate::app_files::Files;

/// Most bytes of all files of an app together (FA-R2).
pub const MAX_APP_BYTES: usize = 256 * 1024;
/// Largest request that `vam-app` reads (FA-R6).
pub const MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024;
/// Most faults of one answer, and the longest words of one (FA-R4).
pub const MAX_FAULTS: usize = 20;
pub const MAX_WRONG_CHARS: usize = 500;
/// Most names in `more`, and most columns of a question in `columns`, that are handed on.
pub const MAX_CORE_LIST: usize = 200;

/// Most rows of a question (FA-R16).
pub const MAX_QUESTION_ROWS: usize = 200;
/// Largest answer, in bytes of JSON (FA-R16).
pub const MAX_ANSWER_BYTES: usize = 256 * 1024;
/// Longest run of a press with its questions, and of a check (FA-R16).
pub const PRESS_LIMIT: Duration = Duration::from_secs(10);
pub const CHECK_LIMIT: Duration = Duration::from_secs(10);
/// Longest run of a look or a prepare (FA-R16).
pub const LOOK_LIMIT: Duration = Duration::from_secs(5);
/// Memory for SQLite, and the largest value (FA-R16).
pub const MAX_HEAP_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_VALUE_BYTES: usize = 1_000_000;
/// Largest `app.db` (FA-R16). VAM saves at most 256 MiB after a press, and the saved screen counts
/// too, so the database may not take it all.
pub const MAX_DATABASE_BYTES: u64 = 255 * 1024 * 1024;
/// How long to wait for another writer (FA-R16).
pub const BUSY_WAIT: Duration = Duration::from_secs(1);

/// What the core says is wrong with a question that was not done in time, and with the one that
/// gives the most of an answer that is too large. vamd tells by these words why a saved press has
/// no data (FA-R44).
pub const LATE: &str = "the time was over before this question was done";
pub const TOO_MUCH: &str = "the answer is more than 256 KB, and this question gives the most of it";

/// The codes of `error.code`.
pub mod code {
    pub const NEEDS_PREPARE: &str = "needs_prepare";
    pub const APP_FAULTS: &str = "app_faults";
    pub const DAMAGED: &str = "damaged";
    pub const REFUSED: &str = "refused";
    pub const TOO_MUCH_DATA: &str = "too_much_data";
    pub const TOO_SLOW: &str = "too_slow";
    pub const BUSY: &str = "busy";
}

/// What `vam-app` reads from its input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoreRequest {
    pub files: Files,
    pub ask: CoreAsk,
    pub limit_ms: u64,
}

/// What is asked of the core. `data_folder` is absolute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoreAsk {
    Check,
    Look {
        data_folder: String,
    },
    Prepare {
        data_folder: String,
    },
    Press {
        data_folder: String,
        action: String,
        values: Map<String, Value>,
    },
}

/// What `vam-app` prints: the shape that an app's program gives (AP-R31), and `core`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CoreAnswer {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<CoreResult>,
    /// The data, by question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CoreError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<CorePart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreResult {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreError {
    pub code: String,
    pub message: String,
}

/// The part of an answer that only the core gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CorePart {
    /// Questions with more rows than were given.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<Fault>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs: Option<Needs>,
    /// The columns of each question, by its name (FA-R7).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub columns: BTreeMap<String, Vec<app_ask::Column>>,
}

/// Why a look did not look: it would have had to write (FA-R12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Needs {
    Tables,
    Repair,
}

/// A mistake in the app's files (FA-R4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    pub wrong: String,
    pub fix: String,
}

/// The question or action that a fault is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Question(String),
    Action(String),
}

/// `actions.sql, line 4, action add: table todo has no column named titel. Did you mean title?`
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.file)?;
        if let Some(line) = self.line {
            write!(f, ", line {line}")?;
        }
        match &self.place {
            Some(Place::Question(name)) => write!(f, ", question {name}")?,
            Some(Place::Action(name)) => write!(f, ", action {name}")?,
            None => {}
        }
        write!(f, ": {}", self.wrong)?;
        if !self.fix.is_empty() {
            let end = if self.wrong.ends_with(['.', '?', '!']) {
                ""
            } else {
                "."
            };
            write!(f, "{end} {}", self.fix)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_names_its_kind_in_snake_case() {
        let request: CoreRequest = serde_json::from_value(json!({
            "files": {"app.blocks": ""},
            "ask": {"kind": "press", "data_folder": "/d", "action": "add", "values": {"a": 1}},
            "limit_ms": 5,
        }))
        .unwrap();
        assert!(matches!(request.ask, CoreAsk::Press { .. }));
        assert_eq!(
            serde_json::to_value(CoreAsk::Check).unwrap(),
            json!({"kind": "check"})
        );
    }

    #[test]
    fn what_is_empty_is_left_out_of_an_answer() {
        let answer = CoreAnswer {
            ok: true,
            core: Some(CorePart::default()),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&answer).unwrap(),
            r#"{"ok":true,"core":{}}"#
        );
    }

    #[test]
    fn a_fault_reads_as_one_sentence_with_its_place() {
        let mut fault = Fault {
            file: "actions.sql".into(),
            line: Some(4),
            place: Some(Place::Action("add".into())),
            wrong: "table todo has no column named titel".into(),
            fix: "Did you mean title?".into(),
        };
        assert_eq!(
            fault.to_string(),
            "actions.sql, line 4, action add: table todo has no column named titel. \
             Did you mean title?"
        );
        fault.line = None;
        fault.place = None;
        fault.fix = String::new();
        assert_eq!(
            fault.to_string(),
            "actions.sql: table todo has no column named titel"
        );
    }
}
