//! LongMemEval-S adapter (MBM-R9): one scope per question.

use crate::normal::{Adapted, Instant, Question};
use serde_json::Value;

/// Parses `2023/05/20 (Sat) 09:00`.
pub fn parse_date(s: &str) -> Result<Instant, String> {
    let bad = || format!("unreadable LongMemEval date {s:?}");
    let (date, rest) = s.split_once(' ').ok_or_else(bad)?;
    let time = rest.rsplit(' ').next().ok_or_else(bad)?;
    let mut d = date.split('/');
    let num = |it: &mut std::str::Split<'_, char>| -> Result<i64, String> {
        it.next().ok_or_else(bad)?.parse().map_err(|_| bad())
    };
    let (y, mo, dd) = (num(&mut d)?, num(&mut d)?, num(&mut d)?);
    let (h, mi) = time.split_once(':').ok_or_else(bad)?;
    Instant::from_parts(
        y,
        mo,
        dd,
        h.parse().map_err(|_| bad())?,
        mi.parse().map_err(|_| bad())?,
    )
    .ok_or_else(bad)
}

/// Adapts the LongMemEval-S JSON (an array of questions with their haystacks).
pub fn adapt(json: &str) -> Result<Adapted, String> {
    let root: Value = serde_json::from_str(json).map_err(|e| format!("LongMemEval json: {e}"))?;
    let qs = root
        .as_array()
        .ok_or("LongMemEval json: expected an array")?;
    let mut out = Adapted::default();
    for q in qs {
        let id = q["question_id"]
            .as_str()
            .ok_or("LongMemEval: question without question_id")?;
        let user = format!("lme-{id}");
        let dates = q["haystack_dates"]
            .as_array()
            .ok_or_else(|| format!("LongMemEval {id}: no haystack_dates"))?;
        let sessions = q["haystack_sessions"]
            .as_array()
            .ok_or_else(|| format!("LongMemEval {id}: no haystack_sessions"))?;
        if dates.len() != sessions.len() {
            return Err(format!(
                "LongMemEval {id}: {} dates for {} sessions",
                dates.len(),
                sessions.len()
            ));
        }
        for (date, session) in dates.iter().zip(sessions) {
            let when = parse_date(date.as_str().unwrap_or(""))?;
            for (i, t) in session
                .as_array()
                .ok_or("LongMemEval: session is not an array")?
                .iter()
                .enumerate()
            {
                let role = t["role"].as_str().ok_or("LongMemEval: turn without role")?;
                let text = t["content"].as_str().unwrap_or("");
                out.push_turn(
                    &user,
                    &format!("{role}: "),
                    text,
                    &when.plus_secs(i).rfc3339(),
                );
            }
        }
        out.summary.scopes += 1;
        let qdate = parse_date(q["question_date"].as_str().unwrap_or(""))?.rfc3339();
        out.questions.push(Question {
            id: user.clone(),
            user,
            category: None,
            question_type: Some(
                q["question_type"]
                    .as_str()
                    .ok_or("LongMemEval: no question_type")?
                    .to_string(),
            ),
            question: q["question"]
                .as_str()
                .ok_or("LongMemEval: no question")?
                .to_string(),
            answer: match &q["answer"] {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            },
            question_date: qdate,
            abstention: id.ends_with("_abs").then_some(true),
        });
    }
    out.summary.questions = out.questions.len();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINI: &str = include_str!("../tests/fixtures/longmemeval-mini.json");

    #[test]
    fn each_question_has_its_own_scope() {
        let a = adapt(MINI).unwrap();
        assert_eq!(a.summary.scopes, 3);
        let mut users: Vec<_> = a.turns.iter().map(|t| t.user.as_str()).collect();
        users.dedup();
        assert_eq!(users, vec!["lme-q-001", "lme-q-002", "lme-q-003_abs"]);
        assert!(a.questions.iter().all(|q| q.id == q.user));
        assert_eq!(
            a.questions[1].question_type.as_deref(),
            Some("temporal-reasoning")
        );
    }

    #[test]
    fn turns_carry_role_and_date() {
        let a = adapt(MINI).unwrap();
        assert_eq!(a.turns[0].text, "user: My beagle needs a walk.");
        assert_eq!(a.turns[0].said_at, "2023-05-20T09:00:00Z");
        assert_eq!(a.turns[1].text, "assistant: Enjoy the walk!");
        assert_eq!(a.turns[1].said_at, "2023-05-20T09:00:01Z");
        assert_eq!(a.turns[2].said_at, "2023-05-25T18:30:00Z");
        assert_eq!(a.questions[0].question_date, "2023-06-01T10:00:00Z");
        assert!(a
            .turns
            .iter()
            .all(|t| t.agent == "urn:vam:bench:memory" && t.text.chars().count() <= 500));
    }

    #[test]
    fn abstention_is_marked() {
        let a = adapt(MINI).unwrap();
        let flags: Vec<_> = a.questions.iter().map(|q| q.abstention).collect();
        assert_eq!(flags, vec![None, None, Some(true)]);
        assert!(!serde_json::to_string(&a.questions[0])
            .unwrap()
            .contains("abstention"));
    }

    #[test]
    fn a_mismatched_haystack_is_refused() {
        let bad = r#"[{"question_id":"x","question_type":"t","question":"q","answer":"a","question_date":"2023/06/01 (Thu) 10:00","haystack_dates":["2023/05/20 (Sat) 09:00"],"haystack_sessions":[]}]"#;
        assert!(adapt(bad).is_err());
    }
}
