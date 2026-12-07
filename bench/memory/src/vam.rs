//! Retrieval for system `vam-keyword` (MBM-R11): the broker library, in process. Import the turns
//! into a fresh state dir with `import_turns`, then call `recall` once per question as a caller
//! stamped for the question's scope. No broker process, no network.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use vam_memory::clock::TestClock;
use vam_memory::gate::Caller;
use vam_memory::recall::{recall, RecallCall};
use vam_memory::rules::Rules;
use vam_memory::state::StateLock;
use vam_memory::store::Store;

use crate::normal::{Question, AGENT};
use crate::retrieved::{context_bytes, Item, Retrieved};

pub const SYSTEM: &str = "vam-keyword";
pub const TENANT: &str = "bench";
const QUERY_CHARS: usize = 500;
const LIMIT: u64 = 10;

/// The bench rules: today's defaults with the personal cap lifted so no scope is refused.
pub fn bench_rules() -> Rules {
    let mut r = Rules::default();
    r.max_facts.personal = 10_000;
    r
}

/// The question, cut to 500 characters at a word boundary.
pub fn cut_query(q: &str) -> String {
    let q = q.trim();
    if q.chars().count() <= QUERY_CHARS {
        return q.to_string();
    }
    let cut: String = q.chars().take(QUERY_CHARS).collect();
    // Keep the cut whole-word unless the 500th character ends a word exactly.
    let next_is_space = q.chars().nth(QUERY_CHARS).is_some_and(char::is_whitespace);
    let out = if next_is_space {
        cut
    } else {
        match cut.rfind(char::is_whitespace) {
            Some(i) => cut[..i].to_string(),
            None => cut,
        }
    };
    out.trim_end().to_string()
}

fn caller_for(user: &str) -> Caller {
    Caller {
        tenant: TENANT.to_string(),
        user: user.to_string(),
        agent: AGENT.to_string(),
        space: String::new(),
        thread: String::new(),
        run_source: String::new(),
        app_id: String::new(),
    }
}

/// Imports `turns_path` into `state_dir` and recalls for every question.
pub fn retrieve(
    turns_path: &Path,
    questions: &[Question],
    state_dir: &Path,
) -> Result<Vec<Retrieved>, String> {
    let rules = bench_rules();
    let now = chrono::Utc::now();
    vam_memory::import::import_turns(state_dir, TENANT, turns_path, &rules, now)
        .map_err(|e| format!("import: {e}"))?;
    let lock = StateLock::open(state_dir).map_err(|e| format!("state lock: {e}"))?;
    let store = Store::open(
        lock.dir(),
        Arc::new(TestClock::new(now)),
        rules.retention_days_unused,
    )
    .map_err(|e| format!("open store: {e}"))?;
    let mut out = Vec::with_capacity(questions.len());
    for q in questions {
        let caller = caller_for(&q.user);
        let args = json!({"scope": "personal", "query": cut_query(&q.question), "limit": LIMIT});
        let started = Instant::now();
        let answer = recall(
            &store,
            &rules,
            &RecallCall {
                caller: &caller,
                args: &args,
            },
        )
        .map_err(|_| format!("recall refused question {}", q.id))?;
        let latency_ms = started.elapsed().as_millis() as u64;
        let items: Vec<Item> = answer["facts"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|f| Item {
                        date: f["date"].as_str().unwrap_or("").to_string(),
                        text: f["text"].as_str().unwrap_or("").to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(Retrieved {
            question_id: q.id.clone(),
            system: SYSTEM.to_string(),
            context_bytes: context_bytes(&items),
            items,
            latency_ms,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normal::{write_all, Adapted};

    fn tiny() -> (tempfile::TempDir, Vec<Question>) {
        let mut a = Adapted::default();
        a.push_turn(
            "u1",
            "Ann: ",
            "I adopted a beagle named Rex.",
            "2023-05-08T13:56:01Z",
        );
        a.push_turn(
            "u1",
            "Ann: ",
            "We went camping in June.",
            "2023-05-08T13:56:02Z",
        );
        a.push_turn(
            "u2",
            "Bo: ",
            "My beagle is a secret of u2.",
            "2023-05-09T10:00:00Z",
        );
        let q = |id: &str, user: &str, text: &str| Question {
            id: id.into(),
            user: user.into(),
            category: Some(1),
            question_type: None,
            question: text.into(),
            answer: "x".into(),
            question_date: "2023-06-01".into(),
            abstention: None,
        };
        let qs = vec![
            q("q1", "u1", "What breed of beagle did Ann adopt?"),
            q("q2", "u1", "zzzz"),
        ];
        let dir = tempfile::tempdir().unwrap();
        write_all(dir.path(), &a).unwrap();
        (dir, qs)
    }

    #[test]
    fn retrieval_uses_todays_recall() {
        let (dir, qs) = tiny();
        let state = tempfile::tempdir().unwrap();
        let got = retrieve(&dir.path().join("turns.jsonl"), &qs, state.path()).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].system, SYSTEM);
        assert!(got[0].items.iter().any(|i| i.text.contains("Rex")));
        // The scope is the question's: u2's beagle never shows for u1.
        assert!(got[0].items.iter().all(|i| !i.text.contains("u2")));
        assert_eq!(got[0].items[0].date.len(), 10);
        assert!(got[0].items.len() <= 10);
        assert!(got[1].items.is_empty());
        // The tenant database exists under the state dir: the library path, not a copy.
        assert!(state.path().join("tenants").join("bench.db").exists());
    }

    #[test]
    fn the_query_is_the_question_text() {
        assert_eq!(cut_query("  What breed? "), "What breed?");
        let long = "word ".repeat(200);
        let cut = cut_query(&long);
        assert!(cut.chars().count() <= 500);
        assert!(cut.ends_with("word"));
        let one = "x".repeat(700);
        assert_eq!(cut_query(&one).chars().count(), 500);
    }

    #[test]
    fn retrieved_lines_have_the_shared_shape() {
        let (dir, qs) = tiny();
        let state = tempfile::tempdir().unwrap();
        let got = retrieve(&dir.path().join("turns.jsonl"), &qs[..1], state.path()).unwrap();
        let v = serde_json::to_value(&got[0]).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "context_bytes",
                "items",
                "latency_ms",
                "question_id",
                "system"
            ]
        );
        let b: u64 = got[0].items.iter().map(|i| i.text.len() as u64).sum();
        assert_eq!(got[0].context_bytes, b);
        assert!(v["items"][0].get("date").is_some() && v["items"][0].get("text").is_some());
    }
}
