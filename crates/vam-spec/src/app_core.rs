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
use crate::app_place::At;

/// vamd's words when a data checkpoint names no run and its session is a run's. A guest reads
/// them as: this machine belongs to a run whose task has not arrived yet.
pub const CHECKPOINT_NEEDS_RUN_LEASE: &str = "lease run_id is required";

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
/// Longest run of a prepare that runs changes, and of a whole trial (FA-R69).
pub const CHANGE_LIMIT: Duration = Duration::from_secs(10);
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
    pub const CHANGE_FAILED: &str = "change_failed";
    /// Logic ended a press with `app.stop`; the message is the app's own (FA-R288).
    pub const STOPPED: &str = "stopped";
    /// The record of the place is gone (FA-R257).
    pub const NOT_THERE: &str = "not_there";
    /// A press would change a column by a step that is not listed (FA-R263).
    pub const STEP_NOT_ALLOWED: &str = "step_not_allowed";
}

/// What the core says when a trial has no room for its copy of `bytes` (FA-R72).
pub fn no_room(bytes: u64) -> String {
    let megabytes = bytes.div_ceil(1024 * 1024);
    format!(
        "this machine has no room to try the change on a copy of the app's data ({megabytes} MB)"
    )
}

/// What `vam-app` reads from its input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoreRequest {
    pub files: Files,
    pub ask: CoreAsk,
    pub limit_ms: u64,
    /// The answer may hold no value of the app's data: SQLite's words that could hold one are
    /// left out (team-apps TA-R139).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_values: bool,
}

/// What is asked of the core. `data_folder` is absolute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoreAsk {
    /// `old` is what is published, when the app is published again (FA-R63).
    Check {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old: Option<OldTables>,
    },
    /// Does on a copy of the data all that a prepare does (FA-R70).
    Trial {
        data_folder: String,
        /// A private folder for the copy; the machine fills it in (FA-R72).
        #[serde(default)]
        copy_folder: String,
        /// The place to work out; none is the first screen (FA-R255).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<At>,
    },
    Look {
        data_folder: String,
        /// The place to work out; none is the first screen (FA-R255).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<At>,
    },
    Prepare {
        data_folder: String,
        /// The place to work out; none is the first screen (FA-R255).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<At>,
    },
    /// Makes a new `app.db` with the rows of `sample.sql`, for a test (FA-R94).
    Sample { data_folder: String },
    Press {
        data_folder: String,
        action: String,
        values: Map<String, Value>,
        /// Who presses, for `app.by` of logic (FA-R283). A request without it is an older one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<By>,
        /// The place to work out; none is the first screen (FA-R255).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<At>,
        /// Who pressed, as `:person` in the action is filled in (TA-R179). The host sets it from
        /// its own records; never one of the `values`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        person: Option<String>,
    },
}

/// Who presses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    Person,
    Agent,
}

/// What a check compares the new tables with (FA-R63).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OldTables {
    /// The published `tables.sql`.
    pub tables: String,
    /// How many change files the published version has.
    pub changes: u32,
}

impl CoreAsk {
    /// The longest that this kind may run (FA-R16, FA-R69). A prepare that runs no change stops
    /// at [`LOOK_LIMIT`]; the core sees to that.
    pub fn limit(&self) -> Duration {
        match self {
            Self::Look { .. } | Self::Sample { .. } => LOOK_LIMIT,
            Self::Prepare { .. } | Self::Trial { .. } => CHANGE_LIMIT,
            Self::Check { .. } => CHECK_LIMIT,
            Self::Press { .. } => PRESS_LIMIT,
        }
    }

    /// Whether it writes nothing into the data folder, so nothing is saved after it.
    pub fn only_looks(&self) -> bool {
        matches!(
            self,
            Self::Check { .. } | Self::Look { .. } | Self::Trial { .. }
        )
    }

    /// The data folder that it names; a check names none.
    pub fn data_folder(&self) -> Option<&str> {
        match self {
            Self::Check { .. } => None,
            Self::Look { data_folder, .. }
            | Self::Prepare { data_folder, .. }
            | Self::Sample { data_folder }
            | Self::Trial { data_folder, .. }
            | Self::Press { data_folder, .. } => Some(data_folder),
        }
    }

    pub fn data_folder_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Check { .. } => None,
            Self::Look { data_folder, .. }
            | Self::Prepare { data_folder, .. }
            | Self::Sample { data_folder }
            | Self::Trial { data_folder, .. }
            | Self::Press { data_folder, .. } => Some(data_folder),
        }
    }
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

/// Rows of each question in [`CorePart::tried`].
pub const MAX_TRIED_ROWS: usize = 20;
/// The key that marks a round of `core.tried` in which only a hole that names what is not there is
/// a fault: its rows stand in for those of questions that found none (full-apps FA-R322). No
/// question has this name.
pub const TRIED_NAMES_ONLY: &str = "";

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
    /// The shape of each reading logic on the sample rows, as a schema (FA-R294).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub shapes: BTreeMap<String, Value>,
    /// The data of the questions with the empty tables, and with the first rows of
    /// `sample.sql`: what a publish fills the HTML parts with (full-apps FA-R322).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tried: Vec<serde_json::Map<String, Value>>,
    /// The change files that ran (FA-R67).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
    /// The place that was worked out (FA-R256).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<At>,
    /// The record of the place is gone (FA-R259).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    /// Action logic called `app.go`, so `at` is the place that it named (FA-R289).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub went: bool,
    /// The page of each question with `:page` (FA-R251).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub pages: BTreeMap<String, PageOf>,
    /// The data of the first screen, to be saved as the app's picture (FA-R261).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<Map<String, Value>>,
    /// The saved picture stays as it is, since none could be made (FA-R261).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub old_picture: bool,
}

/// Which page of a question was given, the last one, and the rows of all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageOf {
    pub page: u32,
    pub last: u32,
    pub total: u64,
}

/// Why a look did not look: it would have had to write (FA-R12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Needs {
    Tables,
    Repair,
    /// Change files have not run (FA-R66).
    Changes,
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
        // A press of a VAM that knows no `by` reads as before.
        assert!(matches!(request.ask, CoreAsk::Press { by: None, .. }));
        assert_eq!(
            serde_json::to_value(CoreAsk::Check { old: None }).unwrap(),
            json!({"kind": "check"})
        );
        // A check of a VAM that knows no `old` reads as before.
        assert_eq!(
            serde_json::from_value::<CoreAsk>(json!({"kind": "check"})).unwrap(),
            CoreAsk::Check { old: None }
        );
    }

    #[test]
    fn a_trial_old_tables_and_changes_are_written_as_agreed() {
        for (ask, json) in [
            (
                CoreAsk::Trial {
                    data_folder: "/d".into(),
                    copy_folder: "/c".into(),
                    at: None,
                },
                json!({"kind": "trial", "data_folder": "/d", "copy_folder": "/c"}),
            ),
            (
                CoreAsk::Check {
                    old: Some(OldTables {
                        tables: "create table t (x)".into(),
                        changes: 2,
                    }),
                },
                json!({"kind": "check", "old": {"tables": "create table t (x)", "changes": 2}}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&ask).unwrap(), json);
            assert_eq!(serde_json::from_value::<CoreAsk>(json).unwrap(), ask);
        }
        let without = json!({"kind": "trial", "data_folder": "/d"});
        assert_eq!(
            serde_json::from_value::<CoreAsk>(without).unwrap(),
            CoreAsk::Trial {
                data_folder: "/d".into(),
                copy_folder: String::new(),
                at: None,
            }
        );
        let part = CorePart {
            needs: Some(Needs::Changes),
            changes: vec!["changes/001-a.sql".into()],
            ..CorePart::default()
        };
        let written = json!({"needs": "changes", "changes": ["changes/001-a.sql"]});
        assert_eq!(serde_json::to_value(&part).unwrap(), written);
        assert_eq!(serde_json::from_value::<CorePart>(written).unwrap(), part);
    }

    #[test]
    fn each_kind_has_its_time_and_says_whether_it_only_looks() {
        let data_folder = || "/d".to_string();
        let press = CoreAsk::Press {
            person: None,
            data_folder: data_folder(),
            action: "a".into(),
            values: Map::new(),
            by: Some(By::Person),
            at: None,
        };
        assert_eq!(serde_json::to_value(&press).unwrap()["by"], json!("person"));
        let look = CoreAsk::Look {
            data_folder: data_folder(),
            at: None,
        };
        let prepare = CoreAsk::Prepare {
            data_folder: data_folder(),
            at: None,
        };
        let trial = CoreAsk::Trial {
            data_folder: data_folder(),
            copy_folder: "/c".into(),
            at: None,
        };
        let sample = CoreAsk::Sample {
            data_folder: data_folder(),
        };
        assert_eq!(
            serde_json::to_value(&sample).unwrap(),
            json!({"kind": "sample", "data_folder": "/d"})
        );
        for (mut ask, secs, only_looks, folder) in [
            (sample, 5, false, Some("/d")),
            (CoreAsk::Check { old: None }, 10, true, None),
            (look, 5, true, Some("/d")),
            (trial, 10, true, Some("/d")),
            (prepare, 10, false, Some("/d")),
            (press, 10, false, Some("/d")),
        ] {
            assert_eq!(ask.limit(), Duration::from_secs(secs), "{ask:?}");
            assert_eq!(ask.only_looks(), only_looks, "{ask:?}");
            assert_eq!(ask.data_folder(), folder);
            assert_eq!(ask.data_folder_mut().map(|f| f.as_str()), folder);
        }
    }

    #[test]
    fn the_words_for_no_room_name_the_size() {
        assert_eq!(
            no_room(180 * 1024 * 1024),
            "this machine has no room to try the change on a copy of the app's data (180 MB)"
        );
        assert!(no_room(1).ends_with("(1 MB)"));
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
