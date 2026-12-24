//! Questions the person skipped in a run, read from the run's saved questions: a skipped
//! question is not asked again, and after three skips in a row the run asks no more. Counting
//! from the store means a pause or a restart changes nothing.

use serde_json::Value;
use vam_spec::jig::text_key;

use crate::workflow::SqliteWorkflowStore;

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
}
