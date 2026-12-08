//! `run` (MBM-R15, MBM-R16): the planned call count, the `--yes` gate, and the resumable answer and
//! judge loop. A cached answer or verdict is keyed by (question, system, run index, model, prompt
//! SHA-256); only the missing ones reach the model. Per-question outputs live in the cache dir.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::answer;
use crate::fetch::hex_sha256;
use crate::judge::{self, Dataset, Verdict};
use crate::model::{Chat, ChatModel};
use crate::normal::Question;
use crate::retrieved::Retrieved;

/// The fixed output-token cap of every answer and judge call.
pub const MAX_TOKENS: u32 = 256;

pub struct Cfg {
    pub runs: u32,
    pub answer_model: String,
    pub judge_model: String,
    pub cache: PathBuf,
}

/// The outcome of one (system, question, run).
#[derive(Debug, Clone, PartialEq)]
pub struct Rec {
    pub question_id: String,
    pub system: String,
    pub run: u32,
    pub verdict: Verdict,
    pub f1: f64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    /// A model call failed (or the retrieval line was missing); counted wrong.
    pub error: bool,
}

/// Questions x systems x runs x 2 (one answer and one judge call each).
pub fn planned_calls(questions: usize, systems: usize, runs: u32) -> usize {
    questions * systems * runs as usize * 2
}

/// Refuses without an explicit endpoint, and without `--yes`. Prints the planned count first.
pub fn gate(base_url: Option<&str>, yes: bool, planned: usize) -> Result<(), String> {
    if base_url.is_none_or(|u| u.trim().is_empty()) {
        return Err(
            "--base-url is required: there is no default endpoint (an OpenAI-compatible URL, e.g. one ending in /v1)"
                .to_string(),
        );
    }
    println!("planned model calls: {planned} (questions x systems x runs x 2)");
    if !yes {
        return Err(format!(
            "stopping before any model call: pass --yes to make the {planned} planned calls"
        ));
    }
    Ok(())
}

/// Gate, then build the model (reads the key), then execute. Nothing is built or called when the
/// gate refuses.
pub fn start(
    cfg: &Cfg,
    base_url: Option<&str>,
    yes: bool,
    ds: Dataset,
    questions: &[Question],
    systems: &[(String, Vec<Retrieved>)],
    make_model: &dyn Fn() -> Result<Box<dyn ChatModel>, String>,
) -> Result<Vec<Rec>, String> {
    gate(
        base_url,
        yes,
        planned_calls(questions.len(), systems.len(), cfg.runs),
    )?;
    let model = make_model()?;
    execute(model.as_ref(), cfg, ds, questions, systems)
}

#[derive(Serialize, Deserialize)]
struct CachedAnswer {
    text: String,
    prompt_tokens: u64,
    completion_tokens: u64,
}

#[derive(Serialize, Deserialize)]
struct CachedVerdict {
    verdict: String,
}

fn key(question: &str, system: &str, run: u32, model: &str, prompt: &str) -> String {
    hex_sha256(
        format!(
            "{question}\0{system}\0{run}\0{model}\0{}",
            hex_sha256(prompt.as_bytes())
        )
        .as_bytes(),
    )
}

fn cache_read<T: for<'a> Deserialize<'a>>(dir: &Path, kind: &str, key: &str) -> Option<T> {
    let text = std::fs::read_to_string(dir.join(kind).join(format!("{key}.json"))).ok()?;
    serde_json::from_str(&text).ok()
}

fn cache_write<T: Serialize>(dir: &Path, kind: &str, key: &str, v: &T) -> Result<(), String> {
    let d = dir.join(kind);
    std::fs::create_dir_all(&d).map_err(|e| format!("create {}: {e}", d.display()))?;
    let path = d.join(format!("{key}.json"));
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, serde_json::to_string(v).map_err(|e| e.to_string())?)
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))
}

fn verdict_name(v: Verdict) -> &'static str {
    match v {
        Verdict::Correct => "correct",
        Verdict::Wrong => "wrong",
        Verdict::Unparsed => "unparsed",
    }
}

fn verdict_from(s: &str) -> Option<Verdict> {
    match s {
        "correct" => Some(Verdict::Correct),
        "wrong" => Some(Verdict::Wrong),
        "unparsed" => Some(Verdict::Unparsed),
        _ => None,
    }
}

fn one(
    model: &dyn ChatModel,
    cfg: &Cfg,
    ds: Dataset,
    q: &Question,
    r: &Retrieved,
    run: u32,
) -> Result<Rec, String> {
    let prompt = answer::build_prompt(q, &r.items);
    let ak = key(&q.id, &r.system, run, &cfg.answer_model, &prompt);
    let ans: CachedAnswer = match cache_read(&cfg.cache, "answers", &ak) {
        Some(a) => a,
        None => {
            let Chat {
                text,
                prompt_tokens,
                completion_tokens,
            } = model.complete(&cfg.answer_model, &prompt, MAX_TOKENS)?;
            let a = CachedAnswer {
                text,
                prompt_tokens,
                completion_tokens,
            };
            cache_write(&cfg.cache, "answers", &ak, &a)?;
            a
        }
    };
    let jprompt = judge::build_prompt(ds, q, &ans.text)?;
    let jk = key(&q.id, &r.system, run, &cfg.judge_model, &jprompt);
    let verdict = match cache_read::<CachedVerdict>(&cfg.cache, "verdicts", &jk)
        .and_then(|v| verdict_from(&v.verdict))
    {
        Some(v) => v,
        None => {
            let reply = model.complete(&cfg.judge_model, &jprompt, MAX_TOKENS)?;
            let v = judge::parse(ds, &reply.text);
            cache_write(
                &cfg.cache,
                "verdicts",
                &jk,
                &CachedVerdict {
                    verdict: verdict_name(v).to_string(),
                },
            )?;
            v
        }
    };
    Ok(Rec {
        question_id: q.id.clone(),
        system: r.system.clone(),
        run,
        verdict,
        f1: judge::f1(&ans.text, &q.answer),
        prompt_tokens: ans.prompt_tokens,
        completion_tokens: ans.completion_tokens,
        error: false,
    })
}

/// Answers and judges every (system, question, run), reusing the cache. A failed call makes an
/// error record (counted wrong) and the loop goes on; a re-run retries only those.
pub fn execute(
    model: &dyn ChatModel,
    cfg: &Cfg,
    ds: Dataset,
    questions: &[Question],
    systems: &[(String, Vec<Retrieved>)],
) -> Result<Vec<Rec>, String> {
    let mut out = Vec::new();
    for (system, rows) in systems {
        for q in questions {
            let found = rows.iter().find(|r| r.question_id == q.id);
            for run in 0..cfg.runs {
                let rec = match found {
                    Some(r) => {
                        one(model, cfg, ds, q, r, run).unwrap_or_else(|_| error_rec(q, system, run))
                    }
                    None => error_rec(q, system, run),
                };
                out.push(rec);
            }
        }
    }
    Ok(out)
}

fn error_rec(q: &Question, system: &str, run: u32) -> Rec {
    Rec {
        question_id: q.id.clone(),
        system: system.to_string(),
        run,
        verdict: Verdict::Wrong,
        f1: 0.0,
        prompt_tokens: 0,
        completion_tokens: 0,
        error: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ScriptedChat;
    use crate::retrieved::Item;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn qs(n: usize) -> Vec<Question> {
        (0..n)
            .map(|i| Question {
                id: format!("q{i}"),
                user: "u".into(),
                category: Some(1),
                question_type: None,
                question: format!("question {i}?"),
                answer: "beagle".into(),
                question_date: "2023-06-01".into(),
                abstention: None,
            })
            .collect()
    }

    fn sys(name: &str, n: usize) -> (String, Vec<Retrieved>) {
        let rows = (0..n)
            .map(|i| Retrieved {
                question_id: format!("q{i}"),
                system: name.into(),
                items: vec![Item {
                    date: "2023-05-08".into(),
                    text: "Ann has a beagle.".into(),
                }],
                context_bytes: 17,
                latency_ms: 1,
            })
            .collect();
        (name.to_string(), rows)
    }

    fn judge_aware() -> ScriptedChat {
        ScriptedChat::new(|_, p| {
            let text = if p.contains("Gold answer:") {
                r#"{"label":"CORRECT"}"#
            } else {
                "beagle"
            };
            Ok(Chat {
                text: text.into(),
                prompt_tokens: 10,
                completion_tokens: 2,
            })
        })
    }

    fn cfg(dir: &Path) -> Cfg {
        Cfg {
            runs: 3,
            answer_model: "ans".into(),
            judge_model: "jdg".into(),
            cache: dir.to_path_buf(),
        }
    }

    #[test]
    fn no_model_call_without_yes() {
        let dir = tempfile::tempdir().unwrap();
        let made = AtomicUsize::new(0);
        let make = || -> Result<Box<dyn ChatModel>, String> {
            made.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(judge_aware()))
        };
        let systems = vec![sys("vam-keyword", 2)];
        let err = start(
            &cfg(dir.path()),
            Some("http://example.invalid/v1"),
            false,
            Dataset::Locomo,
            &qs(2),
            &systems,
            &make,
        )
        .unwrap_err();
        assert!(err.contains("--yes") && err.contains("12"), "{err}");
        assert_eq!(made.load(Ordering::SeqCst), 0);
        assert!(!dir.path().join("answers").exists());
        assert_eq!(planned_calls(2, 1, 3), 12);
        // With --yes the model is built and used.
        let recs = start(
            &cfg(dir.path()),
            Some("http://example.invalid/v1"),
            true,
            Dataset::Locomo,
            &qs(2),
            &systems,
            &make,
        )
        .unwrap();
        assert_eq!(made.load(Ordering::SeqCst), 1);
        assert_eq!(recs.len(), 6);
        assert!(recs
            .iter()
            .all(|r| r.verdict.is_correct() && !r.error && r.f1 == 1.0));
    }

    #[test]
    fn no_default_endpoint() {
        assert!(gate(None, true, 4).unwrap_err().contains("--base-url"));
        assert!(gate(Some("  "), true, 4).is_err());
        assert!(gate(Some("http://h/v1"), true, 4).is_ok());
    }

    #[test]
    fn a_resumed_run_calls_only_for_missing_items() {
        let dir = tempfile::tempdir().unwrap();
        let systems = vec![sys("vam-keyword", 3)];
        // First pass: every judge call for q2 fails, so q2 ends as an error record.
        let flaky = ScriptedChat::new(|_, p| {
            if p.contains("question 2?") && p.contains("Gold answer:") {
                return Err("boom".into());
            }
            let text = if p.contains("Gold answer:") {
                r#"{"label":"CORRECT"}"#
            } else {
                "beagle"
            };
            Ok(Chat {
                text: text.into(),
                prompt_tokens: 1,
                completion_tokens: 1,
            })
        });
        let first = execute(&flaky, &cfg(dir.path()), Dataset::Locomo, &qs(3), &systems).unwrap();
        assert_eq!(first.iter().filter(|r| r.error).count(), 3);
        assert_eq!(flaky.calls(), 3 * 3 * 2);
        // Second pass: answers (9) and 6 verdicts are cached; only the 3 missing judge calls go out.
        let again = judge_aware();
        let second = execute(&again, &cfg(dir.path()), Dataset::Locomo, &qs(3), &systems).unwrap();
        assert_eq!(again.calls(), 3);
        assert!(second.iter().all(|r| !r.error && r.verdict.is_correct()));
        // Third pass: nothing missing.
        let none = judge_aware();
        execute(&none, &cfg(dir.path()), Dataset::Locomo, &qs(3), &systems).unwrap();
        assert_eq!(none.calls(), 0);
        // A different answer model is a different key.
        let other = judge_aware();
        let mut c = cfg(dir.path());
        c.answer_model = "ans-2".into();
        execute(&other, &c, Dataset::Locomo, &qs(1), &systems).unwrap();
        assert!(other.calls() >= 3);
    }
}
