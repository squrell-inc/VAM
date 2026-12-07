//! LoCoMo adapter (MBM-R8): one scope per conversation, one turn line per dialogue turn.

use crate::normal::{Adapted, Instant, Question};
use serde_json::Value;

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Parses `1:56 pm on 8 May, 2023`.
pub fn parse_date(s: &str) -> Result<Instant, String> {
    let bad = || format!("unreadable LoCoMo date {s:?}");
    let (time, date) = s.split_once(" on ").ok_or_else(bad)?;
    let (hm, ampm) = time.trim().split_once(' ').ok_or_else(bad)?;
    let (h, mi) = hm.split_once(':').ok_or_else(bad)?;
    let (mut h, mi): (i64, i64) = (
        h.parse().map_err(|_| bad())?,
        mi.parse().map_err(|_| bad())?,
    );
    match ampm.to_ascii_lowercase().as_str() {
        "am" => h %= 12,
        "pm" => h = h % 12 + 12,
        _ => return Err(bad()),
    }
    let mut it = date.replace(',', " ");
    it.make_ascii_lowercase();
    let mut it = it.split_whitespace();
    let d: i64 = it.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
    let mon = it.next().ok_or_else(bad)?;
    let mo = MONTHS.iter().position(|m| *m == mon).ok_or_else(bad)? as i64 + 1;
    let y: i64 = it.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
    Instant::from_parts(y, mo, d, h, mi).ok_or_else(bad)
}

/// Adapts the LoCoMo JSON (an array of conversations).
pub fn adapt(json: &str) -> Result<Adapted, String> {
    let root: Value = serde_json::from_str(json).map_err(|e| format!("LoCoMo json: {e}"))?;
    let convs = root.as_array().ok_or("LoCoMo json: expected an array")?;
    let mut out = Adapted::default();
    for c in convs {
        let id = c["sample_id"]
            .as_str()
            .ok_or("LoCoMo: conversation without sample_id")?;
        let user = format!("locomo-{id}");
        let conv = c["conversation"]
            .as_object()
            .ok_or("LoCoMo: no conversation object")?;
        let mut sessions: Vec<u32> = conv
            .keys()
            .filter_map(|k| k.strip_prefix("session_")?.parse().ok())
            .collect();
        sessions.sort_unstable();
        let mut last = None;
        for n in sessions {
            let when = parse_date(
                conv.get(&format!("session_{n}_date_time"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("LoCoMo {id}: session_{n} has no date"))?,
            )?;
            last = Some(last.map_or(when, |l: Instant| l.max(when)));
            let turns = conv[&format!("session_{n}")]
                .as_array()
                .ok_or("LoCoMo: session is not an array")?;
            for (i, t) in turns.iter().enumerate() {
                let speaker = t["speaker"]
                    .as_str()
                    .ok_or("LoCoMo: turn without speaker")?;
                let mut text = t["text"].as_str().unwrap_or("").to_string();
                if let Some(cap) = t["blip_caption"].as_str().filter(|c| !c.is_empty()) {
                    text.push_str(&format!(" [shared image: {cap}]"));
                }
                out.push_turn(
                    &user,
                    &format!("{speaker}: "),
                    &text,
                    &when.plus_secs(i).rfc3339(),
                );
            }
        }
        let last = last
            .ok_or_else(|| format!("LoCoMo {id}: no sessions"))?
            .rfc3339();
        out.summary.scopes += 1;
        for (i, qa) in c["qa"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            out.questions.push(Question {
                id: format!("{user}:{i}"),
                user: user.clone(),
                category: Some(
                    qa["category"]
                        .as_u64()
                        .ok_or("LoCoMo: qa without category")? as u32,
                ),
                question_type: None,
                question: qa["question"]
                    .as_str()
                    .ok_or("LoCoMo: qa without question")?
                    .to_string(),
                // Category 5 items carry no `answer` (only a wrong `adversarial_answer`, never used).
                answer: match &qa["answer"] {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    v => v.to_string(),
                },
                question_date: last.clone(),
                abstention: None,
            });
        }
    }
    out.summary.questions = out.questions.len();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINI: &str = include_str!("../tests/fixtures/locomo-mini.json");

    #[test]
    fn fixture_parses() {
        let a = adapt(MINI).unwrap();
        assert_eq!(a.summary.scopes, 2);
        assert_eq!(a.summary.lines_out, a.turns.len());
        assert!(a.summary.split_turns >= 1, "the long turn splits");
        assert!(a.turns.iter().all(|t| t.text.chars().count() <= 500));
        assert!(a.turns.iter().all(|t| t.agent == "urn:vam:bench:memory"));
        assert!(a.turns.iter().any(|t| t.user == "locomo-conv-1"));
    }

    #[test]
    fn turns_carry_speaker_and_session_date() {
        let a = adapt(MINI).unwrap();
        let t = &a.turns[0];
        assert_eq!(
            t.text,
            "Caroline: Hey Mel! I went to a support group yesterday."
        );
        assert_eq!(t.said_at, "2023-05-08T13:56:00Z");
        assert_eq!(a.turns[1].said_at, "2023-05-08T13:56:01Z");
        assert_eq!(
            a.turns[1].text,
            "Melanie: That sounds great. I painted a sunrise last week. [shared image: a painting of a sunrise over a lake]"
        );
        // Second session, first turn: its own date.
        assert!(a.turns.iter().any(|t| t.said_at == "2023-05-15T15:10:00Z"));
        // The split pieces of the long turn share one said_at and prefix.
        let long: Vec<_> = a
            .turns
            .iter()
            .filter(|t| t.said_at == "2023-05-08T13:56:02Z")
            .collect();
        assert!(long.len() > 1 && long.iter().all(|t| t.text.starts_with("Caroline: ")));
    }

    #[test]
    fn questions_keep_their_category() {
        let a = adapt(MINI).unwrap();
        let q: Vec<_> = a
            .questions
            .iter()
            .filter(|q| q.user == "locomo-conv-1")
            .collect();
        assert_eq!(
            q.iter().map(|q| q.category.unwrap()).collect::<Vec<_>>(),
            vec![2, 1, 5]
        );
        assert_eq!(q[0].id, "locomo-conv-1:0");
        assert_eq!(q[0].answer, "7 May 2023");
        assert_eq!(q[2].answer, "");
        assert!(q.iter().all(|q| q.question_date == "2023-05-15T15:10:00Z"));
        assert_eq!(a.summary.questions, 5);
    }

    #[test]
    fn dates_parse() {
        assert_eq!(
            parse_date("12:05 am on 1 January, 2024").unwrap().rfc3339(),
            "2024-01-01T00:05:00Z"
        );
        assert_eq!(
            parse_date("12:05 pm on 1 January, 2024").unwrap().rfc3339(),
            "2024-01-01T12:05:00Z"
        );
        assert!(parse_date("yesterday").is_err());
    }
}
