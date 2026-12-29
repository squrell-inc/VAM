//! `suggest`, the free test (ME-R417): one invented person's facts and messages, put through the
//! service's own search by words. No key, no network, no cost.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;
use vam_memory::clock::SystemClock;
use vam_memory::gate::Caller;
use vam_memory::remember::{remember, RememberCall};
use vam_memory::rules::Rules;
use vam_memory::store::Store;
use vam_memory::suggest::{suggest, word_score, SuggestCall};

/// The line to pass: at most this many messages that nothing fits may get a fact,
const MAX_NOTHING_FITS_GOT: usize = 1;
/// at least this many of ten facts shown must be right,
const MIN_RIGHT_OF_TEN: usize = 9;
/// and at least this many of the other messages must get a right fact.
const MIN_FITTING_GOT_RIGHT: usize = 8;

#[derive(Deserialize)]
pub struct Set {
    pub person: String,
    pub facts: Vec<SetFact>,
    pub messages: Vec<Message>,
}

#[derive(Deserialize)]
pub struct SetFact {
    pub key: String,
    /// `personal` or `about_you`.
    pub list: String,
    pub category: String,
    pub text: String,
}

#[derive(Deserialize)]
pub struct Message {
    pub text: String,
    /// The keys of the facts that fit; empty when none does.
    pub fits: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Score {
    pub nothing_fits_got: usize,
    pub shown: usize,
    pub shown_right: usize,
    pub fitting_got_right: usize,
}

impl Score {
    pub fn passes(&self) -> bool {
        self.nothing_fits_got <= MAX_NOTHING_FITS_GOT
            && self.shown_right * 10 >= self.shown * MIN_RIGHT_OF_TEN
            && self.fitting_got_right >= MIN_FITTING_GOT_RIGHT
    }
}

/// What one message got.
#[derive(Debug)]
pub struct Row {
    pub message: String,
    pub shown: Vec<String>,
    pub expected: Vec<String>,
    /// The best word score of a fact that fits, and of one that does not.
    pub best_right: usize,
    pub best_wrong: usize,
}

pub fn load(path: &Path) -> Result<Set, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn score(set: &Set) -> Result<(Score, Vec<Row>), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let rules = Rules::default();
    let store = Store::open(
        dir.path(),
        Arc::new(SystemClock),
        rules.retention_days_unused,
    )
    .map_err(|e| e.to_string())?;
    let caller = Caller {
        tenant: "bench".into(),
        user: set.person.clone(),
        agent: "assistant".into(),
        ..Caller::default()
    };
    // The id the service gave each fact, to its key.
    let mut keys = BTreeMap::new();
    for fact in &set.facts {
        let args = json!({
            "text": fact.text,
            "category": fact.category,
            "scope": fact.list,
            "keep_both": true,
        });
        let call = RememberCall {
            caller: &caller,
            args: &args,
            run_id: "bench",
            idempotency_key: "",
        };
        let said = remember(&store, &rules, &call).map_err(|e| e.message)?;
        let id = said.split_whitespace().nth(1).unwrap_or_default();
        keys.insert(id.to_string(), fact.key.clone());
    }
    let mut score = Score::default();
    let mut rows = Vec::new();
    for message in &set.messages {
        let args = json!({ "text": message.text });
        let call = SuggestCall {
            caller: &caller,
            args: &args,
        };
        let out = suggest(&store, &rules, &call).map_err(|e| e.message)?;
        let shown = out["facts"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| {
                let id = f["id"].as_str().unwrap_or_default();
                keys.get(id)
                    .cloned()
                    .ok_or_else(|| format!("unknown id {id}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let right = shown.iter().filter(|k| message.fits.contains(k)).count();
        score.shown += shown.len();
        score.shown_right += right;
        score.fitting_got_right += usize::from(right > 0);
        score.nothing_fits_got += usize::from(message.fits.is_empty() && !shown.is_empty());
        let best = |fits: bool| {
            set.facts
                .iter()
                .filter(|f| message.fits.contains(&f.key) == fits)
                .map(|f| word_score(&message.text, &f.text))
                .max()
                .unwrap_or(0)
        };
        rows.push(Row {
            message: message.text.clone(),
            shown,
            expected: message.fits.clone(),
            best_right: best(true),
            best_wrong: best(false),
        });
    }
    Ok((score, rows))
}

/// Print every message and the totals. An error when the line is not passed.
pub fn run(path: &Path) -> Result<(), String> {
    let set = load(path)?;
    let (score, rows) = score(&set)?;
    let list = |keys: &[String]| {
        if keys.is_empty() {
            "-".to_string()
        } else {
            keys.join(", ")
        }
    };
    for (i, row) in rows.iter().enumerate() {
        println!("{:>2}. {}", i + 1, row.message);
        println!(
            "    shown: {} | expected: {} | best right: {} | best wrong: {}",
            list(&row.shown),
            list(&row.expected),
            row.best_right,
            row.best_wrong
        );
    }
    let fitting = set.messages.iter().filter(|m| !m.fits.is_empty()).count();
    println!(
        "\nnothing fits, got a fact: {} of {} (at most {MAX_NOTHING_FITS_GOT})",
        score.nothing_fits_got,
        set.messages.len() - fitting
    );
    println!(
        "facts shown that are right: {} of {} (at least {MIN_RIGHT_OF_TEN} of 10)",
        score.shown_right, score.shown
    );
    println!(
        "fitting messages that got a right fact: {} of {fitting} (at least {MIN_FITTING_GOT_RIGHT})",
        score.fitting_got_right
    );
    if score.passes() {
        println!("pass");
        Ok(())
    } else {
        println!("fail");
        Err("the line is not passed".to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use vam_memory::gate::refuse_secret_in_words;
    use vam_memory::rules::MAX_TEXT_CHARS;

    fn set() -> Set {
        load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("suggest/set.json")).unwrap()
    }

    #[test]
    fn the_word_search_passes_the_line() {
        let (score, _) = score(&set()).unwrap();
        assert!(score.passes(), "{score:?}");
    }

    #[test]
    fn the_set_is_complete() {
        let set = set();
        assert!((13..=17).contains(&set.facts.len()));
        for list in ["personal", "about_you"] {
            assert!(set.facts.iter().any(|f| f.list == list), "{list}");
        }
        assert_eq!(set.messages.len(), 40);
        let fitting = set.messages.iter().filter(|m| !m.fits.is_empty()).count();
        assert_eq!(fitting, 20);
        let keys: HashSet<&str> = set.facts.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys.len(), set.facts.len(), "a key twice");
        for key in set.messages.iter().flat_map(|m| &m.fits) {
            assert!(keys.contains(key.as_str()), "unknown key {key}");
        }
        let texts: Vec<&str> = set
            .facts
            .iter()
            .map(|f| f.text.as_str())
            .chain(set.messages.iter().map(|m| m.text.as_str()))
            .collect();
        assert_eq!(
            texts.iter().collect::<HashSet<_>>().len(),
            texts.len(),
            "a text twice"
        );
        for text in texts {
            assert!(refuse_secret_in_words(text).is_ok(), "{text}");
        }
        let may = Rules::default().may;
        for fact in &set.facts {
            assert!(fact.text.chars().count() <= MAX_TEXT_CHARS, "{}", fact.key);
            assert!(may.contains(&fact.category), "{}", fact.key);
        }
    }
}
