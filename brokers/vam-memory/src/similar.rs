//! Which saved facts a new one may be about (ME-R101 to ME-R103). With the org's embedding model
//! two texts are compared by meaning, otherwise by the words they share. The facts compared are
//! those of the lists the caller picks: one scope, or both of a person's own.

use std::collections::HashSet;

/// How many facts an answer names.
pub const MAX_NAMED: usize = 3;
/// The cosine from which two texts are similar.
pub const MIN_COSINE: f32 = 0.60;
/// The part of the shorter text's words that both texts must have.
const MIN_SHARED: f32 = 0.5;

/// Words that say nothing about what a fact is about. Facts are often written as "likes ..." or
/// "always ...", so these count as common too.
const COMMON: &[&str] = &[
    "a", "about", "all", "also", "always", "am", "an", "and", "any", "are", "as", "at", "be",
    "been", "but", "cant", "didnt", "doesnt", "dont", "hasnt", "havent", "im", "isnt", "ive",
    "shouldnt", "wont", "by", "can", "do", "does", "for", "from", "get", "gets", "go", "goes",
    "had", "has", "have", "he", "her", "him", "his", "i", "if", "in", "into", "is", "it", "its",
    "like", "likes", "me", "must", "my", "need", "needs", "never", "no", "not", "of", "on", "or",
    "our", "please", "prefer", "prefers", "she", "should", "so", "than", "that", "the", "their",
    "them", "then", "there", "they", "this", "to", "us", "use", "user", "uses", "want", "wants",
    "was", "we", "were", "when", "which", "who", "will", "with", "would", "you", "your",
];

/// A live fact of a list, with that list's scope and its vector when the configured model made
/// one.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub scope: String,
    pub text: String,
    pub vector: Option<Vec<f32>>,
}

/// The candidates similar to `text`, closest first, at most [`MAX_NAMED`]. The two ways to compare
/// have no common scale, so what was found by meaning comes before what was found by words. `vector` is the text's
/// own when the model answered. A candidate without a vector is judged by its words.
pub fn closest(text: &str, vector: Option<&[f32]>, candidates: Vec<Candidate>) -> Vec<Candidate> {
    let words = content_words(text);
    let mut close: Vec<(bool, f32, Candidate)> = candidates
        .into_iter()
        .filter_map(|c| {
            let (by_meaning, score, least) = match (vector, c.vector.as_deref()) {
                (Some(a), Some(b)) => (true, dot(a, b), MIN_COSINE),
                _ => (false, shared(&words, &content_words(&c.text)), MIN_SHARED),
            };
            (score >= least).then_some((by_meaning, score, c))
        })
        .collect();
    close.sort_by(|a, b| {
        (b.0.cmp(&a.0))
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| b.2.id.cmp(&a.2.id))
    });
    close.truncate(MAX_NAMED);
    close.into_iter().map(|(_, _, c)| c).collect()
}

pub(crate) fn is_common(word: &str) -> bool {
    COMMON.contains(&word)
}

pub(crate) fn content_words(text: &str) -> HashSet<String> {
    // An apostrophe is part of its word, so `don't` is one word and `Arun's` is `arun`.
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|w| w.trim_matches('\''))
        .map(|w| w.strip_suffix("'s").unwrap_or(w).replace('\'', ""))
        .filter(|w| !w.is_empty() && !is_common(w))
        .collect()
}

/// The part of the shorter text's words that the other has too; 0 when one has none.
fn shared(a: &HashSet<String>, b: &HashSet<String>) -> f32 {
    let shorter = a.len().min(b.len());
    if shorter == 0 {
        return 0.0;
    }
    a.intersection(b).count() as f32 / shorter as f32
}

/// The cosine: the stored and the new vector both have length 1 (MEB-R7).
fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::embed::testing::{config, Fake, Mode};
    use crate::embed::Embedding;
    use crate::remember::remember_with;
    use crate::rules::Rules;
    use crate::store::tests_support::store;
    use crate::testkit::{call, person};

    fn fact(id: &str, text: &str, vector: Option<Vec<f32>>) -> Candidate {
        Candidate {
            id: id.into(),
            scope: "personal".into(),
            text: text.into(),
            vector,
        }
    }

    fn by_words(a: &str, b: &str) -> bool {
        let there = !closest(a, None, vec![fact("f_1", b, None)]).is_empty();
        let back = !closest(b, None, vec![fact("f_1", a, None)]).is_empty();
        assert_eq!(there, back, "{a} / {b}");
        there
    }

    #[test]
    fn the_word_rule() {
        for (a, b) in [
            ("Reports go to Arun", "Reports go to Meera"),
            ("Sales reports go to Arun", "Tax reports go to Arun"),
            ("The standup is at nine", "Standup: ten o'clock"),
            ("Lives in Pune", "The user lives in Berlin now"),
            ("Is a vegetarian", "NOT a vegetarian!"),
            ("Arun's reports", "Reports for Arun"),
            ("Trinkt Kaffee", "Kaffee mit Milch"),
        ] {
            assert!(by_words(a, b), "{a} / {b}");
        }
        for (a, b) in [
            ("Likes tea", "Likes coffee"),
            ("Always reply in German", "Always use tables"),
            ("Reports go to Arun", "Invoices go to finance"),
            ("I drive a car", "My vehicle, an automobile"),
            ("Don't call on Friday", "Don't email Bob"),
            ("Arun's desk is upstairs", "Meera\u{2019}s car is red"),
            // Only common words: nothing to compare.
            ("I am who I am", "I am who I am not"),
        ] {
            assert!(!by_words(a, b), "{a} / {b}");
        }
    }

    #[test]
    fn the_meaning_rule() {
        let new = [1.0, 0.0];
        let at = |cos: f32| Some(vec![cos, (1.0 - cos * cos).sqrt()]);
        let found = closest(
            "reports arun",
            Some(&new),
            vec![
                fact("f_far", "reports arun", at(0.59)),
                fact("f_near", "something else", at(0.61)),
                fact("f_nearest", "and another", at(0.95)),
                // No vector: its words decide.
                fact("f_words", "reports arun", None),
                fact("f_neither", "tea", None),
            ],
        );
        let ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["f_nearest", "f_near", "f_words"]);
    }

    #[test]
    fn at_most_three_are_named_closest_first() {
        let text = "alpha beta gamma delta";
        let all = [
            ("f_1", "alpha beta one two"),
            ("f_2", "alpha beta gamma two"),
            ("f_3", "alpha beta gamma delta"),
            ("f_4", "alpha gamma one two"),
        ];
        let found = closest(
            text,
            None,
            all.iter().map(|(id, t)| fact(id, t, None)).collect(),
        );
        let ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["f_3", "f_2", "f_4"]);
    }

    #[test]
    fn a_failed_embedding_falls_back_to_words() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let (cfg, fake) = (config(64), Fake::new(64));
        let model = Embedding::new(&cfg, &fake, Some("k"));
        let keyless = Embedding::new(&cfg, &fake, None);
        let me = person("u1", "a1", "sp1");
        let save = |text: &str, e: Option<&Embedding<'_>>| {
            let args = json!({"text": text, "category": "preference", "scope": "personal"});
            remember_with(&s, &Rules::default(), &call(&me, &args, "r", ""), e).unwrap()
        };
        save("I drive a car", Some(&model));
        // The model knows that an automobile is a car; the words don't say so.
        let a = save("automobile", Some(&model));
        assert!(a.starts_with("memory_similar:"), "{a}");
        fake.set(Mode::Fail);
        let a = save("drive a truck", Some(&model));
        assert!(a.starts_with("memory_similar:"), "{a}");
        let a = save("automobile", Some(&model));
        assert!(a.starts_with("Remembered f_"), "{a}");
        // No key, and no model at all: words.
        for e in [Some(&keyless), None] {
            let a = save("drive a truck", e);
            assert!(a.starts_with("memory_similar:"), "{a}");
        }
    }
}
