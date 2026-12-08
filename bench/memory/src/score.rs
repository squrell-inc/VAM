//! Scoring (MBM-R17): J (the judge's accuracy) per run, then mean and spread over the runs, per
//! group; plus F1, context size, answer tokens, recall latency and counts.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::judge::Dataset;
use crate::normal::Question;
use crate::retrieved::Retrieved;
use crate::run::Rec;

/// A per-run rate: its mean and spread (population standard deviation) over the runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stat {
    pub mean: f64,
    pub spread: f64,
    pub per_run: Vec<f64>,
    pub questions: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Latency {
    pub p50_ms: u64,
    pub p95_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemScore {
    pub system: String,
    pub runs: u32,
    pub questions: usize,
    /// Answer or judge calls that failed (counted wrong in J).
    pub errors: usize,
    pub judge_unparsed: usize,
    /// J per group. LoCoMo: `overall_1_4`, `category_5`, `category_<n>`. LongMemEval-S: `overall`,
    /// `abstention`, `type:<question_type>`.
    pub j: BTreeMap<String, Stat>,
    pub f1: f64,
    pub mean_context_bytes: f64,
    pub mean_answer_tokens: f64,
    /// Only for the in-process `vam-keyword` system.
    pub recall_latency: Option<Latency>,
}

fn groups(ds: Dataset, q: &Question) -> Vec<String> {
    match ds {
        Dataset::Locomo => {
            let c = q.category.unwrap_or(0);
            let mut g = vec![format!("category_{c}")];
            if (1..=4).contains(&c) {
                g.push("overall_1_4".to_string());
            }
            g
        }
        Dataset::LongmemevalS => {
            let mut g = vec!["overall".to_string()];
            if q.abstention == Some(true) {
                g.push("abstention".to_string());
            }
            if let Some(t) = &q.question_type {
                g.push(format!("type:{t}"));
            }
            g
        }
    }
}

fn stat(per_run: Vec<f64>, questions: usize) -> Stat {
    let n = per_run.len().max(1) as f64;
    let mean = per_run.iter().sum::<f64>() / n;
    let var = per_run.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n;
    Stat {
        mean,
        spread: var.sqrt(),
        per_run,
        questions,
    }
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (p * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted[rank.min(sorted.len()) - 1]
}

/// Scores one system. `recs` may hold other systems; they are ignored.
pub fn score_system(
    ds: Dataset,
    system: &str,
    runs: u32,
    questions: &[Question],
    retrieved: &[Retrieved],
    recs: &[Rec],
) -> SystemScore {
    let mine: Vec<&Rec> = recs.iter().filter(|r| r.system == system).collect();
    let by_id: BTreeMap<&str, &Question> = questions.iter().map(|q| (q.id.as_str(), q)).collect();
    // (group, run) -> (correct, total)
    let mut tally: BTreeMap<(String, u32), (usize, usize)> = BTreeMap::new();
    let mut members: BTreeMap<String, std::collections::BTreeSet<&str>> = BTreeMap::new();
    for r in &mine {
        let Some(q) = by_id.get(r.question_id.as_str()) else {
            continue;
        };
        for g in groups(ds, q) {
            let t = tally.entry((g.clone(), r.run)).or_default();
            t.1 += 1;
            t.0 += usize::from(r.verdict.is_correct());
            members.entry(g).or_default().insert(q.id.as_str());
        }
    }
    let mut j = BTreeMap::new();
    for (g, qs) in &members {
        let per_run: Vec<f64> = (0..runs)
            .filter_map(|run| tally.get(&(g.clone(), run)))
            .map(|(c, t)| *c as f64 / *t as f64)
            .collect();
        j.insert(g.clone(), stat(per_run, qs.len()));
    }
    let mean = |xs: Vec<f64>| {
        if xs.is_empty() {
            0.0
        } else {
            xs.iter().sum::<f64>() / xs.len() as f64
        }
    };
    let rows: Vec<&Retrieved> = retrieved.iter().filter(|r| r.system == system).collect();
    let recall_latency = if system.starts_with("vam-") && !rows.is_empty() {
        let mut l: Vec<u64> = rows.iter().map(|r| r.latency_ms).collect();
        l.sort_unstable();
        Some(Latency {
            p50_ms: percentile(&l, 0.50),
            p95_ms: percentile(&l, 0.95),
        })
    } else {
        None
    };
    SystemScore {
        system: system.to_string(),
        runs,
        questions: mine
            .iter()
            .map(|r| r.question_id.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        errors: mine.iter().filter(|r| r.error).count(),
        judge_unparsed: mine
            .iter()
            .filter(|r| r.verdict == crate::judge::Verdict::Unparsed)
            .count(),
        j,
        f1: mean(mine.iter().filter(|r| !r.error).map(|r| r.f1).collect()),
        mean_context_bytes: mean(rows.iter().map(|r| r.context_bytes as f64).collect()),
        mean_answer_tokens: mean(
            mine.iter()
                .filter(|r| !r.error)
                .map(|r| r.completion_tokens as f64)
                .collect(),
        ),
        recall_latency,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::Verdict;

    fn q(id: &str, cat: Option<u32>, ty: Option<&str>, abs: bool) -> Question {
        Question {
            id: id.into(),
            user: "u".into(),
            category: cat,
            question_type: ty.map(str::to_string),
            question: "q".into(),
            answer: "a".into(),
            question_date: "d".into(),
            abstention: abs.then_some(true),
        }
    }

    fn rec(id: &str, run: u32, v: Verdict) -> Rec {
        Rec {
            question_id: id.into(),
            system: "vam-keyword".into(),
            run,
            verdict: v,
            f1: 0.5,
            prompt_tokens: 10,
            completion_tokens: 4,
            error: false,
        }
    }

    #[test]
    fn locomo_category_5_is_separate() {
        let qs = vec![
            q("a", Some(1), None, false),
            q("b", Some(2), None, false),
            q("c", Some(5), None, false),
        ];
        let recs: Vec<Rec> = qs
            .iter()
            .flat_map(|x| {
                let v = if x.id == "c" {
                    Verdict::Wrong
                } else {
                    Verdict::Correct
                };
                (0..3).map(move |r| rec(&x.id, r, v))
            })
            .collect();
        let s = score_system(Dataset::Locomo, "vam-keyword", 3, &qs, &[], &recs);
        assert_eq!(s.j["overall_1_4"].mean, 1.0);
        assert_eq!(s.j["overall_1_4"].questions, 2);
        assert_eq!(s.j["category_5"].mean, 0.0);
        assert_eq!(s.j["category_1"].questions, 1);
        assert!(!s.j.contains_key("category_3"));
        assert_eq!(s.questions, 3);
    }

    #[test]
    fn longmemeval_reports_each_type() {
        let qs = vec![
            q("a", None, Some("single-session-user"), false),
            q("b", None, Some("temporal-reasoning"), false),
            q("c_abs", None, Some("single-session-user"), true),
        ];
        let recs: Vec<Rec> = qs
            .iter()
            .flat_map(|x| {
                let v = if x.id == "b" {
                    Verdict::Unparsed
                } else {
                    Verdict::Correct
                };
                (0..2).map(move |r| rec(&x.id, r, v))
            })
            .collect();
        let s = score_system(Dataset::LongmemevalS, "vam-keyword", 2, &qs, &[], &recs);
        assert_eq!(s.j["type:single-session-user"].questions, 2);
        assert_eq!(s.j["type:temporal-reasoning"].mean, 0.0);
        assert_eq!(s.j["abstention"].mean, 1.0);
        assert!((s.j["overall"].mean - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(s.judge_unparsed, 2);
        assert_eq!(s.errors, 0);
    }

    #[test]
    fn spread_is_over_runs() {
        let qs = vec![q("a", Some(1), None, false), q("b", Some(1), None, false)];
        // Run 0: both right (1.0); run 1: one right (0.5); run 2: none right (0.0).
        let recs = vec![
            rec("a", 0, Verdict::Correct),
            rec("b", 0, Verdict::Correct),
            rec("a", 1, Verdict::Correct),
            rec("b", 1, Verdict::Wrong),
            rec("a", 2, Verdict::Wrong),
            rec("b", 2, Verdict::Wrong),
        ];
        let s = score_system(Dataset::Locomo, "vam-keyword", 3, &qs, &[], &recs);
        let j = &s.j["overall_1_4"];
        assert_eq!(j.per_run, vec![1.0, 0.5, 0.0]);
        assert!((j.mean - 0.5).abs() < 1e-9);
        assert!((j.spread - (1.0f64 / 6.0).sqrt()).abs() < 1e-9);
        assert_eq!(s.mean_answer_tokens, 4.0);
        // Latency percentiles come from the retrieval lines, for the in-process system only.
        let r: Vec<Retrieved> = (1..=20)
            .map(|i| Retrieved {
                question_id: "a".into(),
                system: "vam-keyword".into(),
                items: vec![],
                context_bytes: 100,
                latency_ms: i,
            })
            .collect();
        let s = score_system(Dataset::Locomo, "vam-keyword", 3, &qs, &r, &recs);
        let l = s.recall_latency.unwrap();
        assert_eq!((l.p50_ms, l.p95_ms), (10, 19));
        assert_eq!(s.mean_context_bytes, 100.0);
    }
}
