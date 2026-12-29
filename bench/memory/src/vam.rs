//! Retrieval for systems `vam-keyword` (MBM-R11) and `vam-hybrid` (MEB-R22): the broker library, in
//! process. Import the turns into a fresh state dir with `import_turns`, then call `recall` once per
//! question as a caller stamped for the question's scope. No broker process. `vam-hybrid` first
//! embeds the imported turns with `bench_embed` and then recalls with the embedder and key, so the
//! two systems differ only in retrieval; the only network is the embeddings request.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use vam_memory::clock::TestClock;
use vam_memory::embed::{Embedder, Embedding, EmbeddingConfig};
use vam_memory::gate::Caller;
use vam_memory::recall::{recall_with, RecallCall};
use vam_memory::rules::Rules;
use vam_memory::state::StateLock;
use vam_memory::store::Store;

use crate::normal::{Question, AGENT};
use crate::retrieved::{context_bytes, Item, Retrieved};

pub const SYSTEM: &str = "vam-keyword";
pub const HYBRID_SYSTEM: &str = "vam-hybrid";
/// Texts per embeddings request in a hybrid run.
const EMBED_BATCH: usize = 64;

/// What `vam-hybrid` embeds with: the model, the embedder and the key (read from the environment
/// by the caller, never stored).
pub struct Hybrid<'a> {
    pub config: &'a EmbeddingConfig,
    pub embedder: &'a dyn Embedder,
    pub key: &'a str,
}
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

/// Imports `turns_path` into `state_dir` and recalls for every question (system `vam-keyword`).
pub fn retrieve(
    turns_path: &Path,
    questions: &[Question],
    state_dir: &Path,
) -> Result<Vec<Retrieved>, String> {
    retrieve_with(turns_path, questions, state_dir, None)
}

/// As [`retrieve`], for system `vam-hybrid`: the imported turns are embedded first.
pub fn retrieve_hybrid(
    turns_path: &Path,
    questions: &[Question],
    state_dir: &Path,
    hybrid: &Hybrid<'_>,
) -> Result<Vec<Retrieved>, String> {
    retrieve_with(turns_path, questions, state_dir, Some(hybrid))
}

fn retrieve_with(
    turns_path: &Path,
    questions: &[Question],
    state_dir: &Path,
    hybrid: Option<&Hybrid<'_>>,
) -> Result<Vec<Retrieved>, String> {
    let rules = bench_rules();
    let now = chrono::Utc::now();
    vam_memory::import::import_turns(state_dir, TENANT, turns_path, &rules, now)
        .map_err(|e| format!("import: {e}"))?;
    if let Some(h) = hybrid {
        let counts = vam_memory::bench::bench_embed_with(
            state_dir,
            TENANT,
            h.config,
            h.embedder,
            h.key,
            EMBED_BATCH,
        )
        .map_err(|e| format!("embed: {e}"))?;
        println!("{counts}");
    }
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
        let embedding = hybrid.map(|h| Embedding::new(h.config, h.embedder, Some(h.key)));
        let answer = recall_with(
            &store,
            &rules,
            &RecallCall {
                caller: &caller,
                args: &args,
            },
            embedding.as_ref(),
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
            system: if hybrid.is_some() {
                HYBRID_SYSTEM
            } else {
                SYSTEM
            }
            .to_string(),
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

    /// The mock embedder behind a counting wrapper: the fake of MEB-R22 (no network).
    struct Counting {
        inner: vam_memory::embed::MockEmbedder,
        requests: std::sync::atomic::AtomicUsize,
    }

    impl Embedder for Counting {
        fn embed(
            &self,
            key: Option<&str>,
            texts: &[String],
            limit: std::time::Duration,
        ) -> Result<vam_memory::embed::Embedded, vam_memory::embed::EmbedFail> {
            self.requests
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.embed(key, texts, limit)
        }
    }

    fn mock_config() -> EmbeddingConfig {
        EmbeddingConfig::from_flags(
            Some("mock-embed"),
            Some("mock-embed"),
            Some("mock"),
            Some(64),
        )
        .unwrap()
        .unwrap()
    }

    fn counting() -> Counting {
        Counting {
            inner: vam_memory::embed::MockEmbedder::new(64),
            requests: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[test]
    fn hybrid_uses_the_embedder_fake() {
        let (dir, mut qs) = tiny();
        // No word of the fact is in the question: only the vector list can find it.
        qs[1].question = "Which puppy lives with Ann?".into();
        let state = tempfile::tempdir().unwrap();
        let cfg = mock_config();
        let fake = counting();
        let hybrid = Hybrid {
            config: &cfg,
            embedder: &fake,
            key: "any-key",
        };
        let got =
            retrieve_hybrid(&dir.path().join("turns.jsonl"), &qs, state.path(), &hybrid).unwrap();
        assert_eq!(got[0].system, HYBRID_SYSTEM);
        // The import was embedded (requests were sent) and every question embedded its query.
        assert!(fake.requests.load(std::sync::atomic::Ordering::SeqCst) > qs.len());
        assert!(got[0].items.iter().any(|i| i.text.contains("Rex")));
        // Scope still holds: u2's text never shows for u1.
        assert!(got
            .iter()
            .all(|r| r.items.iter().all(|i| !i.text.contains("u2"))));
        // An empty key is refused before any recall.
        let state2 = tempfile::tempdir().unwrap();
        let bad = Hybrid { key: "", ..hybrid };
        assert!(
            retrieve_hybrid(&dir.path().join("turns.jsonl"), &qs, state2.path(), &bad).is_err()
        );
    }

    #[test]
    fn hybrid_and_keyword_share_one_retrieved_shape() {
        let (dir, qs) = tiny();
        let turns = dir.path().join("turns.jsonl");
        let keys = |rows: &[Retrieved]| {
            let v = serde_json::to_value(&rows[0]).unwrap();
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            let item: Vec<String> = {
                let mut i: Vec<String> =
                    v["items"][0].as_object().unwrap().keys().cloned().collect();
                i.sort();
                i
            };
            (k, item)
        };
        let s1 = tempfile::tempdir().unwrap();
        let keyword = retrieve(&turns, &qs[..1], s1.path()).unwrap();
        let s2 = tempfile::tempdir().unwrap();
        let cfg = mock_config();
        let fake = counting();
        let hybrid = Hybrid {
            config: &cfg,
            embedder: &fake,
            key: "any-key",
        };
        let hyb = retrieve_hybrid(&turns, &qs[..1], s2.path(), &hybrid).unwrap();
        assert_eq!(keys(&keyword), keys(&hyb));
        assert_eq!(keyword[0].question_id, hyb[0].question_id);
        assert_eq!(keyword[0].system, SYSTEM);
        assert_eq!(hyb[0].system, HYBRID_SYSTEM);
        assert_eq!(hyb[0].items[0].date.len(), 10);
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
