//! The whole run after adapting: read the questions and every system's `retrieved.jsonl`, gate,
//! answer and judge, score, write the result file and table. `ChatModel` is injected, so CI runs
//! all of it with a scripted model (MBM-R19).

use std::path::{Path, PathBuf};

use crate::judge::Dataset;
use crate::model::ChatModel;
use crate::normal::Question;
use crate::report::{self, Meta};
use crate::retrieved::{self, Retrieved};
use crate::run::{self, Cfg};
use crate::score;

pub struct Args {
    pub dataset: Dataset,
    pub dataset_sha256: String,
    pub questions: PathBuf,
    pub retrieved: Vec<PathBuf>,
    pub cfg: Cfg,
    pub base_url: Option<String>,
    pub yes: bool,
    pub out: PathBuf,
    pub commit: String,
    pub date: String,
}

pub fn read_questions(path: &Path) -> Result<Vec<Question>, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| {
            serde_json::from_str(l).map_err(|_| format!("questions line {}: wrong shape", i + 1))
        })
        .collect()
}

/// Groups retrieved lines by system, in first-seen order.
fn by_system(rows: Vec<Retrieved>) -> Vec<(String, Vec<Retrieved>)> {
    let mut out: Vec<(String, Vec<Retrieved>)> = Vec::new();
    for r in rows {
        match out.iter_mut().find(|(s, _)| *s == r.system) {
            Some((_, v)) => v.push(r),
            None => out.push((r.system.clone(), vec![r])),
        }
    }
    out
}

/// Runs the answer and judge steps and writes the report. Returns the result file's path.
pub fn run_all(
    a: &Args,
    make_model: &dyn Fn() -> Result<Box<dyn ChatModel>, String>,
) -> Result<PathBuf, String> {
    let questions = read_questions(&a.questions)?;
    let mut rows = Vec::new();
    for p in &a.retrieved {
        rows.extend(retrieved::read(p)?);
    }
    let systems = by_system(rows);
    if systems.is_empty() {
        return Err("no retrieved lines: run `retrieve` (or the mem0 runner) first".to_string());
    }
    let recs = run::start(
        &a.cfg,
        a.base_url.as_deref(),
        a.yes,
        a.dataset,
        &questions,
        &systems,
        make_model,
    )?;
    let scores = systems
        .iter()
        .map(|(s, rows)| score::score_system(a.dataset, s, a.cfg.runs, &questions, rows, &recs))
        .collect();
    let meta = Meta {
        date: &a.date,
        dataset: a.dataset,
        dataset_sha256: &a.dataset_sha256,
        commit: &a.commit,
        answer_model: &a.cfg.answer_model,
        judge_model: &a.cfg.judge_model,
    };
    report::write_result(&a.out, &meta, scores)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::f1;
    use crate::model::{Chat, ScriptedChat};
    use crate::normal::{write_all, Adapted};
    use std::sync::Arc;

    /// A mock model: answers with the best retrieved item; judges by word overlap with the gold.
    fn mock() -> ScriptedChat {
        ScriptedChat::new(|_, p| {
            let line = |tag: &str| {
                p.lines()
                    .find_map(|l| l.strip_prefix(tag))
                    .unwrap_or("")
                    .to_string()
            };
            let text = if let Some((_, items)) = p.split_once("Memory items:\n") {
                items
                    .lines()
                    .next()
                    .and_then(|l| l.split_once(") "))
                    .map_or("I do not know".to_string(), |(_, t)| t.to_string())
            } else if p.contains("Gold answer:") {
                let ok = f1(&line("Generated answer: "), &line("Gold answer: ")) > 0.0
                    || line("Gold answer: ").is_empty();
                format!(
                    "{{\"label\": \"{}\"}}",
                    if ok { "CORRECT" } else { "WRONG" }
                )
            } else {
                let gold = if p.contains("Correct Answer:") {
                    line("Correct Answer: ")
                } else {
                    line("Explanation: ")
                };
                let ok = f1(&line("Model Response: "), &gold) > 0.0 || p.contains("unanswerable");
                (if ok { "yes" } else { "no" }).to_string()
            };
            Ok(Chat {
                text,
                prompt_tokens: 20,
                completion_tokens: 5,
            })
        })
    }

    fn adapt(ds: Dataset, fixture: &str, dir: &Path) -> Adapted {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture);
        let json = std::fs::read_to_string(path).unwrap();
        let a = match ds {
            Dataset::Locomo => crate::locomo::adapt(&json),
            Dataset::LongmemevalS => crate::longmemeval::adapt(&json),
        }
        .unwrap();
        write_all(dir, &a).unwrap();
        a
    }

    #[test]
    fn the_mini_datasets_score_end_to_end_with_a_mock_model() {
        for (ds, fixture, top) in [
            (Dataset::Locomo, "locomo-mini.json", "overall_1_4"),
            (Dataset::LongmemevalS, "longmemeval-mini.json", "overall"),
        ] {
            let work = tempfile::tempdir().unwrap();
            let adapted = adapt(ds, fixture, work.path());
            // Import and recall through the broker library.
            let state = work.path().join("state");
            let got =
                crate::vam::retrieve(&work.path().join("turns.jsonl"), &adapted.questions, &state)
                    .unwrap();
            assert_eq!(got.len(), adapted.questions.len());
            crate::normal::write_jsonl(&work.path().join("retrieved.jsonl"), &got).unwrap();
            // Answer, judge, score and report with the scripted model.
            let model = Arc::new(mock());
            let out = work.path().join("results");
            let args = Args {
                dataset: ds,
                dataset_sha256: "cd".repeat(32),
                questions: work.path().join("questions.jsonl"),
                retrieved: vec![work.path().join("retrieved.jsonl")],
                cfg: Cfg {
                    runs: 3,
                    answer_model: "mock-answer".into(),
                    judge_model: "mock-judge".into(),
                    cache: work.path().join("cache"),
                },
                base_url: Some("http://mock.invalid/v1".into()),
                yes: true,
                out: out.clone(),
                commit: "feedface".into(),
                date: "2026-03-04".into(),
            };
            let m = model.clone();
            let make = move || -> Result<Box<dyn ChatModel>, String> {
                struct Shared(Arc<ScriptedChat>);
                impl ChatModel for Shared {
                    fn complete(&self, m: &str, p: &str, t: u32) -> Result<Chat, String> {
                        self.0.complete(m, p, t)
                    }
                }
                Ok(Box::new(Shared(m.clone())))
            };
            let path = run_all(&args, &make).unwrap();
            assert_eq!(
                model.calls(),
                run::planned_calls(adapted.questions.len(), 1, 3)
            );
            // The result file: one row, no errors, the headline group present, no dataset text.
            let text = std::fs::read_to_string(&path).unwrap();
            let f: report::ResultFile = serde_json::from_str(&text).unwrap();
            assert_eq!(f.rows.len(), 1);
            let row = &f.rows[0];
            assert_eq!(
                (row.score.system.as_str(), row.score.errors, row.score.runs),
                ("vam-keyword", 0, 3)
            );
            assert!(row.score.j.contains_key(top), "{top}");
            assert!(row.score.recall_latency.is_some());
            for q in &adapted.questions {
                assert!(
                    !text.contains(&q.question),
                    "question text in the result file"
                );
                // Short golds (a year, `no`) may match by chance; longer ones may not.
                if q.answer.len() > 6 {
                    assert!(!text.contains(&q.answer), "gold text in the result file");
                }
            }
            assert!(std::fs::read_to_string(out.join("README.md"))
                .unwrap()
                .contains("vam-keyword"));
            // Resume: the same run again reaches the model zero times.
            let before = model.calls();
            run_all(&args, &make).unwrap();
            assert_eq!(model.calls(), before);
        }
    }

    #[test]
    fn without_yes_the_pipeline_stops_before_the_model() {
        let work = tempfile::tempdir().unwrap();
        let adapted = adapt(Dataset::Locomo, "locomo-mini.json", work.path());
        let got = crate::vam::retrieve(
            &work.path().join("turns.jsonl"),
            &adapted.questions,
            &work.path().join("s"),
        )
        .unwrap();
        crate::normal::write_jsonl(&work.path().join("retrieved.jsonl"), &got).unwrap();
        let args = Args {
            dataset: Dataset::Locomo,
            dataset_sha256: "00".into(),
            questions: work.path().join("questions.jsonl"),
            retrieved: vec![work.path().join("retrieved.jsonl")],
            cfg: Cfg {
                runs: 3,
                answer_model: "a".into(),
                judge_model: "j".into(),
                cache: work.path().join("c"),
            },
            base_url: Some("http://mock.invalid".into()),
            yes: false,
            out: work.path().join("out"),
            commit: "x".into(),
            date: "2026-01-01".into(),
        };
        let make =
            || -> Result<Box<dyn ChatModel>, String> { panic!("the model must not be built") };
        assert!(run_all(&args, &make).unwrap_err().contains("--yes"));
        assert!(!work.path().join("out").exists());
    }
}
