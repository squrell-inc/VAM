//! The judge step (MBM-R14): the dataset's standard judge prompt, a strict verdict parse, and a
//! local token F1.

use serde_json::Value;
use std::collections::HashMap;

use crate::answer::{body, render};
use crate::normal::Question;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dataset {
    Locomo,
    LongmemevalS,
}

impl Dataset {
    /// The name in `datasets.toml` and the result file name.
    pub fn name(self) -> &'static str {
        match self {
            Dataset::Locomo => "locomo",
            Dataset::LongmemevalS => "longmemeval_s",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Correct,
    Wrong,
    /// The judge's reply did not parse: counted wrong and counted as `judge_unparsed`.
    Unparsed,
}

impl Verdict {
    pub fn is_correct(self) -> bool {
        self == Verdict::Correct
    }
}

pub const LOCOMO: (&str, &str) = ("judge-locomo", include_str!("../prompts/judge-locomo.txt"));

/// Every judge prompt file, by name, for hashing in the result file.
pub const ALL: [(&str, &str); 8] = [
    LOCOMO,
    (
        "judge-longmemeval-abstention",
        include_str!("../prompts/judge-longmemeval-abstention.txt"),
    ),
    (
        "judge-longmemeval-knowledge-update",
        include_str!("../prompts/judge-longmemeval-knowledge-update.txt"),
    ),
    (
        "judge-longmemeval-multi-session",
        include_str!("../prompts/judge-longmemeval-multi-session.txt"),
    ),
    (
        "judge-longmemeval-single-session-assistant",
        include_str!("../prompts/judge-longmemeval-single-session-assistant.txt"),
    ),
    (
        "judge-longmemeval-single-session-preference",
        include_str!("../prompts/judge-longmemeval-single-session-preference.txt"),
    ),
    (
        "judge-longmemeval-single-session-user",
        include_str!("../prompts/judge-longmemeval-single-session-user.txt"),
    ),
    (
        "judge-longmemeval-temporal-reasoning",
        include_str!("../prompts/judge-longmemeval-temporal-reasoning.txt"),
    ),
];

/// The prompt file for a question: LoCoMo's J prompt, or LongMemEval's per type (`_abs` questions
/// use the abstention prompt).
pub fn template_for(ds: Dataset, q: &Question) -> Result<(&'static str, &'static str), String> {
    if ds == Dataset::Locomo {
        return Ok(LOCOMO);
    }
    let key = if q.abstention == Some(true) {
        "abstention".to_string()
    } else {
        q.question_type.clone().unwrap_or_default()
    };
    let name = format!("judge-longmemeval-{key}");
    ALL.iter()
        .find(|(n, _)| *n == name)
        .copied()
        .ok_or_else(|| format!("no judge prompt for question type `{key}`"))
}

/// The judge prompt for one answer.
pub fn build_prompt(ds: Dataset, q: &Question, generated: &str) -> Result<String, String> {
    let (_, raw) = template_for(ds, q)?;
    Ok(render(
        body(raw),
        &[
            ("question", &q.question),
            ("gold_answer", &q.answer),
            ("explanation", &q.answer),
            ("rubric", &q.answer),
            ("generated_answer", generated),
        ],
    ))
}

/// LoCoMo: a JSON object whose `label` is exactly `CORRECT` or `WRONG`.
pub fn parse_locomo(text: &str) -> Verdict {
    let (Some(a), Some(b)) = (text.find('{'), text.rfind('}')) else {
        return Verdict::Unparsed;
    };
    if a > b {
        return Verdict::Unparsed;
    }
    match serde_json::from_str::<Value>(&text[a..=b]) {
        Ok(v) => match v.get("label").and_then(Value::as_str) {
            Some("CORRECT") => Verdict::Correct,
            Some("WRONG") => Verdict::Wrong,
            _ => Verdict::Unparsed,
        },
        Err(_) => Verdict::Unparsed,
    }
}

/// LongMemEval: the whole reply is `yes` or `no` (case and a closing period aside).
pub fn parse_yes_no(text: &str) -> Verdict {
    match text
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "yes" => Verdict::Correct,
        "no" => Verdict::Wrong,
        _ => Verdict::Unparsed,
    }
}

pub fn parse(ds: Dataset, text: &str) -> Verdict {
    match ds {
        Dataset::Locomo => parse_locomo(text),
        Dataset::LongmemevalS => parse_yes_no(text),
    }
}

fn tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .filter(|w| !matches!(*w, "a" | "an" | "the"))
        .map(str::to_string)
        .collect()
}

/// Token F1 as in SQuAD: lower case, punctuation and articles dropped, bag-of-words overlap.
pub fn f1(pred: &str, gold: &str) -> f64 {
    let (p, g) = (tokens(pred), tokens(gold));
    if p.is_empty() || g.is_empty() {
        return if p.is_empty() && g.is_empty() {
            1.0
        } else {
            0.0
        };
    }
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for t in &g {
        *counts.entry(t.as_str()).or_default() += 1;
    }
    let mut common = 0i64;
    for t in &p {
        if let Some(c) = counts.get_mut(t.as_str()) {
            if *c > 0 {
                *c -= 1;
                common += 1;
            }
        }
    }
    if common == 0 {
        return 0.0;
    }
    let (prec, rec) = (
        common as f64 / p.len() as f64,
        common as f64 / g.len() as f64,
    );
    2.0 * prec * rec / (prec + rec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_parse_strictly() {
        assert_eq!(parse_locomo(r#"{"label": "CORRECT"}"#), Verdict::Correct);
        assert_eq!(
            parse_locomo("Same topic.\n```json\n{\"label\":\"WRONG\"}\n```"),
            Verdict::Wrong
        );
        assert_eq!(parse_yes_no("Yes"), Verdict::Correct);
        assert_eq!(parse_yes_no(" no. "), Verdict::Wrong);
        assert_eq!(parse_yes_no("yes, because"), Verdict::Unparsed);
        assert_eq!(parse_locomo(r#"{"label": "correct"}"#), Verdict::Unparsed);
    }

    #[test]
    fn unparsable_counts_wrong() {
        for t in ["", "CORRECT", "{}", "{\"label\": 1}", "maybe"] {
            let v = parse_locomo(t);
            assert_eq!(v, Verdict::Unparsed, "{t}");
            assert!(!v.is_correct());
        }
        assert!(!parse_yes_no("perhaps").is_correct());
    }

    #[test]
    fn f1_matches_reference_cases() {
        assert!((f1("The beagle", "a beagle") - 1.0).abs() < 1e-9);
        assert!((f1("a big beagle dog", "beagle") - 0.5).abs() < 1e-9);
        assert_eq!(f1("cat", "dog"), 0.0);
        assert_eq!(f1("", ""), 1.0);
        assert_eq!(f1("x", ""), 0.0);
        // Repeats count once per gold occurrence: p=4 tokens, g=2, common 1 -> P .25, R .5.
        assert!((f1("go go go go", "go home") - 2.0 * 0.25 * 0.5 / 0.75).abs() < 1e-9);
        assert!((f1("May 7th, 2023!", "7th may 2023") - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_prompt_follows_the_dataset_and_type() {
        let mut q = Question {
            id: "a".into(),
            user: "u".into(),
            category: None,
            question_type: Some("temporal-reasoning".into()),
            question: "When?".into(),
            answer: "May".into(),
            question_date: "d".into(),
            abstention: None,
        };
        let p = build_prompt(Dataset::LongmemevalS, &q, "In May").unwrap();
        assert!(p.contains("Correct Answer: May") && p.contains("Model Response: In May"));
        q.abstention = Some(true);
        assert!(build_prompt(Dataset::LongmemevalS, &q, "x")
            .unwrap()
            .contains("unanswerable"));
        q.question_type = Some("nope".into());
        q.abstention = None;
        assert!(build_prompt(Dataset::LongmemevalS, &q, "x").is_err());
        assert!(build_prompt(Dataset::Locomo, &q, "x")
            .unwrap()
            .contains("Gold answer: May"));
    }
}
