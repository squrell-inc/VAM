//! The shared output format (MBM-R10): `turns.jsonl` is the import format of MBM-R2, `questions.jsonl`
//! one line per question. Turns over 500 characters are split on word boundaries.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

/// The longest turn line, in characters, prefix included.
pub const MAX_CHARS: usize = 500;
/// The agent every bench turn is said to.
pub const AGENT: &str = "urn:vam:bench:memory";

/// One line of `turns.jsonl` (MBM-R2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub user: String,
    pub agent: String,
    pub text: String,
    pub said_at: String,
}

/// One line of `questions.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    /// The scope the question is asked in (the `user` of its turns).
    pub user: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub category: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub question_type: Option<String>,
    pub question: String,
    pub answer: String,
    pub question_date: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub abstention: Option<bool>,
}

/// What an adapter did, printed by the CLI.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Summary {
    pub scopes: usize,
    pub turns_in: usize,
    pub lines_out: usize,
    /// Turns that needed more than one line.
    pub split_turns: usize,
    /// Single words over the limit that were cut mid-word.
    pub hard_splits: usize,
    pub empty_turns_skipped: usize,
    pub questions: usize,
}

/// An adapted dataset.
#[derive(Debug, Default, Clone)]
pub struct Adapted {
    pub turns: Vec<Turn>,
    pub questions: Vec<Question>,
    pub summary: Summary,
}

impl Adapted {
    /// Adds one source turn as one or more lines. `prefix` is e.g. `Caroline: `; `at` is the base
    /// `said_at` (every line of a split turn shares it).
    pub fn push_turn(&mut self, user: &str, prefix: &str, body: &str, at: &str) {
        self.summary.turns_in += 1;
        let (lines, hard) = split_words(prefix, body, MAX_CHARS);
        if lines.is_empty() {
            self.summary.empty_turns_skipped += 1;
            return;
        }
        if lines.len() > 1 {
            self.summary.split_turns += 1;
        }
        self.summary.hard_splits += hard;
        self.summary.lines_out += lines.len();
        for text in lines {
            self.turns.push(Turn {
                user: user.to_string(),
                agent: AGENT.to_string(),
                text,
                said_at: at.to_string(),
            });
        }
    }
}

/// Splits `prefix + body` into lines of at most `max` characters, breaking on whitespace and
/// repeating `prefix` on each line. A word longer than the room left is cut at the limit (second
/// value counts those cuts). Runs of whitespace collapse to one space. An empty body gives no lines.
pub fn split_words(prefix: &str, body: &str, max: usize) -> (Vec<String>, usize) {
    let room = max.saturating_sub(prefix.chars().count()).max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut hard = 0;
    let mut cur = String::new();
    let mut cur_len = 0;
    let flush = |cur: &mut String, cur_len: &mut usize, lines: &mut Vec<String>| {
        if !cur.is_empty() {
            lines.push(format!("{prefix}{cur}"));
            cur.clear();
            *cur_len = 0;
        }
    };
    for word in body.split_whitespace() {
        let mut word: &str = word;
        let mut wlen = word.chars().count();
        if wlen > room {
            hard += 1;
            flush(&mut cur, &mut cur_len, &mut lines);
            while wlen > room {
                let cut = word.char_indices().nth(room).map_or(word.len(), |(i, _)| i);
                lines.push(format!("{prefix}{}", &word[..cut]));
                word = &word[cut..];
                wlen -= room;
            }
        }
        let extra = if cur.is_empty() { 0 } else { 1 };
        if cur_len + extra + wlen > room {
            flush(&mut cur, &mut cur_len, &mut lines);
        }
        if !cur.is_empty() {
            cur.push(' ');
            cur_len += 1;
        }
        cur.push_str(word);
        cur_len += wlen;
    }
    flush(&mut cur, &mut cur_len, &mut lines);
    (lines, hard)
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// A UTC instant in seconds since the epoch; always rendered as RFC 3339 (`...Z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instant(pub i64);

impl Instant {
    pub fn from_parts(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> Option<Self> {
        if !(1..=12).contains(&mo)
            || !(1..=31).contains(&d)
            || !(0..24).contains(&h)
            || !(0..60).contains(&mi)
        {
            return None;
        }
        Some(Self(
            days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60,
        ))
    }

    pub fn plus_secs(self, n: usize) -> Self {
        Self(self.0 + n as i64)
    }

    pub fn rfc3339(self) -> String {
        let (y, m, d) = civil_from_days(self.0.div_euclid(86_400));
        let s = self.0.rem_euclid(86_400);
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
            s / 3600,
            s % 3600 / 60,
            s % 60
        )
    }
}

/// Writes one JSON object per line.
pub fn write_jsonl<T: Serialize>(path: &Path, rows: &[T]) -> Result<(), String> {
    let mut out = std::io::BufWriter::new(
        std::fs::File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?,
    );
    for r in rows {
        serde_json::to_writer(&mut out, r).map_err(|e| e.to_string())?;
        out.write_all(b"\n").map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())
}

/// Writes `turns.jsonl` and `questions.jsonl` into `dir`.
pub fn write_all(dir: &Path, a: &Adapted) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    write_jsonl(&dir.join("turns.jsonl"), &a.turns)?;
    write_jsonl(&dir.join("questions.jsonl"), &a.questions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_turn_splits_on_words() {
        let body = "word ".repeat(300);
        let (lines, hard) = split_words("Ann: ", &body, 500);
        assert!(lines.len() > 1);
        assert_eq!(hard, 0);
        for l in &lines {
            assert!(l.chars().count() <= 500, "{}", l.chars().count());
            assert!(l.starts_with("Ann: "));
            assert!(!l.ends_with(' '));
        }
        let rejoined: Vec<&str> = lines
            .iter()
            .flat_map(|l| l["Ann: ".len()..].split(' '))
            .collect();
        assert_eq!(rejoined.len(), 300);
        // A single word over 500 is cut hard, every piece within the limit.
        let (lines, hard) = split_words("Bo: ", &"x".repeat(1200), 500);
        assert_eq!(hard, 1);
        assert!(lines.len() >= 3 && lines.iter().all(|l| l.chars().count() <= 500));
        assert_eq!(lines.iter().map(|l| l.len() - 4).sum::<usize>(), 1200);
        // Short text and multibyte text stay whole / cut on characters.
        assert_eq!(split_words("", "hi there", 500).0, vec!["hi there"]);
        let (lines, _) = split_words("", &"é".repeat(600), 500);
        assert_eq!(lines[0].chars().count(), 500);
        assert!(split_words("A: ", "   ", 500).0.is_empty());
    }

    #[test]
    fn the_turn_file_is_the_import_format() {
        let mut a = Adapted::default();
        a.push_turn("u1", "Ann: ", "hello", "2023-05-08T13:56:01Z");
        let dir = tempfile::tempdir().unwrap();
        write_all(dir.path(), &a).unwrap();
        let text = std::fs::read_to_string(dir.path().join("turns.jsonl")).unwrap();
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 4);
        assert_eq!(v["user"], "u1");
        assert_eq!(v["agent"], AGENT);
        assert_eq!(v["text"], "Ann: hello");
        assert_eq!(v["said_at"], "2023-05-08T13:56:01Z");
        assert!(dir.path().join("questions.jsonl").exists());
    }

    #[test]
    fn instants_round_trip_rfc3339() {
        let t = Instant::from_parts(2023, 5, 8, 13, 56).unwrap();
        assert_eq!(t.rfc3339(), "2023-05-08T13:56:00Z");
        assert_eq!(t.plus_secs(61).rfc3339(), "2023-05-08T13:57:01Z");
        assert_eq!(
            Instant::from_parts(2024, 2, 29, 0, 0).unwrap().rfc3339(),
            "2024-02-29T00:00:00Z"
        );
        assert!(Instant::from_parts(2023, 13, 1, 0, 0).is_none());
    }
}
