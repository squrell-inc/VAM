//! Questions the person skipped in a run, read from the run's saved questions: a skipped
//! question is not asked again, and after three skips in a row the run asks no more. Counting
//! from the store means a pause or a restart changes nothing.
//!
//! A resumed task is also told what its last finish try lacked, read from the run's saved
//! messages: a new or compacted conversation may no longer hold it.

use serde_json::Value;
use vam_spec::jig::text_key;
use vam_storage::thread_log::{records_without_rollbacks, Record, WireMessage, MAIN_LANE};

use crate::workflow::SqliteWorkflowStore;

/// How the finish check's observation starts, and the line that names the missing steps.
const INCOMPLETE: &str = "Playbook finish is incomplete";
const MISSING_LINE: &str = "Missing required steps: ";
/// How a resume note tells of a skip that no `ask_user` result carries.
const SKIP_NOTE_LINE: &str = "The person skipped your question";

/// What the agent is told instead of a card.
pub(crate) const REFUSAL: &str =
    "The person skipped this. Do not ask again in this run; carry on without it.";

const SKIPS_IN_A_ROW: usize = 3;

/// The refusal of a question with `data` in this run, or `None` when it may be asked.
pub(crate) fn refusal(store: &SqliteWorkflowStore, run_id: &str, data: &Value) -> Option<String> {
    let decided = decided_questions(store, run_id);
    let question = |data: &Value| data.get("question").and_then(Value::as_str).map(text_key);
    let asked = question(data);
    let skipped_before = asked.is_some()
        && decided.iter().any(|(skipped, requested)| {
            *skipped
                && serde_json::from_str::<Value>(requested)
                    .ok()
                    .and_then(|r| r.get("data").and_then(question))
                    == asked
        });
    // An answer sets the count back to zero.
    let in_a_row = decided.iter().rev().take_while(|(skipped, _)| *skipped);
    (skipped_before || in_a_row.count() >= SKIPS_IN_A_ROW)
        .then(|| format!("{}{REFUSAL}", vam_spec::outbox::QUESTION_SKIPPED_MARKER))
}

/// After a skip, sets [`vam_spec::outbox::QUESTION_SKIPPED_INPUT`] on a resumed task's
/// `inputs`: how many steps the last finish try since the skip lacked, 0 before one.
pub(crate) fn add_resume_input(
    store: &SqliteWorkflowStore,
    run_id: &str,
    inputs: &mut prost_types::Struct,
) {
    if !any_skipped(store, run_id) {
        return;
    }
    let records = crate::memory_tool::run_thread_records(store, run_id).unwrap_or_else(|e| {
        tracing::warn!(run = %run_id, "could not read the run's messages: {e}");
        None
    });
    let missing = missing_at_last_try(&records.unwrap_or_default(), run_id);
    inputs.fields.insert(
        vam_spec::outbox::QUESTION_SKIPPED_INPUT.to_string(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::NumberValue(missing as f64)),
        },
    );
}

/// The number of missing steps named by the last finish check after the skip, or 0. Only this
/// run's messages count: the thread also holds earlier runs.
fn missing_at_last_try(records: &[Record], run_id: &str) -> usize {
    let messages: Vec<WireMessage> = records_without_rollbacks(records, MAIN_LANE)
        .into_iter()
        .filter(|record| record.run == run_id)
        .filter_map(|record| Some(record.message()?.to_wire()))
        .collect();
    let Some(skip) = (0..messages.len()).find(|&i| is_skip(&messages, i)) else {
        return 0;
    };
    (skip + 1..messages.len())
        .rev()
        .find_map(|i| finish_try(&messages, i))
        .unwrap_or(0)
}

/// The name of the tool whose call the message at `index` answers.
fn answered_tool(messages: &[WireMessage], index: usize) -> Option<&str> {
    let message = messages.get(index).filter(|m| m.role == "tool")?;
    messages[..index]
        .iter()
        .rev()
        .flat_map(|m| m.tool_calls.iter())
        .find(|(id, _, _)| *id == message.tool_call_id)
        .map(|(_, name, _)| name.as_str())
}

/// Whether the message at `index` tells the task of a skip.
fn is_skip(messages: &[WireMessage], index: usize) -> bool {
    let message = &messages[index];
    if message.role == "user" {
        return message.content.contains(SKIP_NOTE_LINE);
    }
    answered_tool(messages, index) == Some(vam_spec::outbox::ASK_USER_TOOL)
        && serde_json::from_str::<Value>(&message.content)
            .is_ok_and(|result| result.get("skipped") == Some(&Value::Bool(true)))
}

/// The number of missing steps named by the finish check at `index`, when that message is one:
/// a user message after a text reply, or the result of `task_complete`.
fn finish_try(messages: &[WireMessage], index: usize) -> Option<usize> {
    let message = &messages[index];
    let from_check =
        message.role == "user" || answered_tool(messages, index) == Some("task_complete");
    if !from_check || !message.content.starts_with(INCOMPLETE) {
        return None;
    }
    let steps = message
        .content
        .lines()
        .find_map(|line| line.strip_prefix(MISSING_LINE))?;
    Some(steps.trim_end_matches('.').split(", ").count())
}

/// Whether the person skipped any question of this run.
pub(crate) fn any_skipped(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    decided_questions(store, run_id)
        .iter()
        .any(|(skipped, _)| *skipped)
}

/// The run's answered and skipped questions, in the order they were decided, as
/// `(skipped, requested args)`. Expired and cancelled ones are neither. A read that fails is
/// logged and counts as none, so the question is asked.
fn decided_questions(store: &SqliteWorkflowStore, run_id: &str) -> Vec<(bool, String)> {
    let read = || -> Result<Vec<(bool, String)>, String> {
        let connection = store.connection.lock().map_err(|e| e.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT decision = 'REJECTED', COALESCE(requested_args_json, '') FROM approvals
                 WHERE run_id = ?1 AND kind = ?2 AND decision IN ('SUBMITTED', 'REJECTED')
                 ORDER BY decided_at, rowid",
            )
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([run_id, crate::hitl::APPROVAL_KIND_QUESTION], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    };
    read().unwrap_or_else(|e| {
        tracing::warn!(run = %run_id, "could not read the run's questions: {e}");
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vam_storage::thread_log::{
        kind, message_body, read_all_records, LogMessage, NewRecord, ThreadStore, TreeThreadStore,
    };

    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-skips";

    /// A store holding one run's questions, decided in this order. `None` is a `vam.approve`
    /// card, which has no question text.
    fn store_with(rows: &[(Option<&str>, &str)]) -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .create_run(&vam_spec::v1::ResourceId {
                urn: RUN.to_string(),
            })
            .expect("run");
        let connection = store.connection.lock().expect("connection");
        for (at, (question, decision)) in rows.iter().enumerate() {
            let data = match question {
                Some(question) => json!({"jig": "vam.question", "data": {"question": question}}),
                None => json!({"jig": "vam.approve", "data": {"tool": "run"}}),
            };
            connection
                .execute(
                    "INSERT INTO approvals (
                        request_id, run_id, step_id, attempt_id, checkpoint_digest,
                        continuation_generation, decision, published, kind, tool_name,
                        requested_args_json, decided_at, created_at
                     ) VALUES (?1, ?2, 'step', 'attempt', 'digest', 1, ?3, 1, 'question',
                        'ask_user', ?4, ?5, ?5)",
                    rusqlite::params![
                        format!("q-{at}"),
                        RUN,
                        decision,
                        data.to_string(),
                        100 + at as i64
                    ],
                )
                .expect("insert");
        }
        drop(connection);
        store
    }

    fn refused(rows: &[(Option<&str>, &str)], asked: Option<&str>) -> bool {
        let data = match asked {
            Some(question) => json!({"question": question}),
            None => json!({"tool": "run"}),
        };
        refusal(&store_with(rows), RUN, &data).is_some()
    }

    #[test]
    fn three_skips_in_a_row_end_the_questions() {
        let skip = |q| (Some(q), "REJECTED");
        let answer = |q| (Some(q), "SUBMITTED");
        // The same text, whatever its case and outer spaces; other texts are asked.
        assert!(refused(&[skip("Delete it?")], Some("  DELETE IT?\t")));
        assert!(!refused(&[skip("Delete it?")], Some("Keep it?")));
        assert!(refused(&[skip("a"), answer("b")], Some("a")));
        // Three in a row end all questions, two do not.
        let three = [skip("a"), skip("b"), skip("c")];
        assert!(refused(&three, Some("d")));
        assert!(refused(&three, None));
        assert!(!refused(&three[..2], Some("d")));
        // An answer sets the count back to zero.
        assert!(!refused(
            &[skip("a"), skip("b"), answer("c"), skip("d")],
            Some("e")
        ));
        // Expired and cancelled questions do not count, either way.
        assert!(!refused(
            &[
                skip("a"),
                skip("b"),
                (Some("c"), "EXPIRED"),
                (Some("d"), "CANCELLED")
            ],
            Some("c")
        ));
        assert!(refused(
            &[skip("a"), skip("b"), (Some("c"), "EXPIRED"), skip("d")],
            Some("e")
        ));
        // An approve card has no text: only the count applies to it.
        assert!(!refused(&[(None, "REJECTED")], None));
        assert!(refused(
            &[(None, "REJECTED"), (None, "REJECTED"), (None, "REJECTED")],
            None
        ));
        // Another run's skips are not this run's.
        let store = store_with(&three);
        assert!(refusal(&store, "urn:vam:run:other", &json!({"question": "a"})).is_none());
    }

    /// A logged message of `run`: a role, text, the calls it makes and the call it answers.
    fn logged(run: &str, role: &str, content: &str, call: &str, answers: &str) -> NewRecord {
        let message = LogMessage::from_wire(&WireMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: match call.split_once(':') {
                Some((id, name)) => vec![(id.into(), name.into(), "{}".into())],
                None => Vec::new(),
            },
            tool_call_id: answers.into(),
            images: Vec::new(),
            tool_references: Vec::new(),
        });
        let mut record = NewRecord::new(kind::MESSAGE, "broker", message_body(&message, None));
        record.run = run.into();
        record
    }

    fn lacked(records: Vec<NewRecord>) -> usize {
        let dir = tempfile::tempdir().expect("dir");
        let tree = TreeThreadStore::new(dir.path());
        tree.append("main", records).expect("append");
        let (records, _) = read_all_records(&tree, "main").expect("read");
        missing_at_last_try(&records, "run")
    }

    #[test]
    fn the_last_try_since_this_runs_skip_is_read() {
        const TRY: &str = "Playbook finish is incomplete. Do not end the task yet.\n\
                           Missing required steps: a, b.";
        let said = |run, content| logged(run, "user", content, "", "");
        let asked = |run| logged(run, "assistant", "", "c1:ask_user", "");
        let skipped = |run| logged(run, "tool", r#"{"skipped":true}"#, "", "c1");
        assert_eq!(lacked(vec![asked("run"), skipped("run")]), 0);
        assert_eq!(
            lacked(vec![asked("run"), skipped("run"), said("run", TRY)]),
            2
        );
        // The result of `task_complete` is a try too, and the last one counts.
        assert_eq!(
            lacked(vec![
                asked("run"),
                skipped("run"),
                said("run", TRY),
                logged("run", "assistant", "", "c2:task_complete", ""),
                logged("run", "tool", &TRY.replace("a, b", "b"), "", "c2"),
            ]),
            1
        );
        // A try before the skip does not count, nor does anything of an earlier run.
        assert_eq!(
            lacked(vec![said("run", TRY), asked("run"), skipped("run")]),
            0
        );
        assert_eq!(
            lacked(vec![
                asked("old"),
                skipped("old"),
                said("old", TRY),
                said("run", TRY)
            ]),
            0
        );
        // A skip told only by a resume note counts, and a try is read past that note.
        let note = "Gate 'approve' was decided.\nThe person skipped your question \"a\".";
        assert_eq!(lacked(vec![said("run", note), said("run", TRY)]), 2);
    }
}
