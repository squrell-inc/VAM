//! The `suggest` tool (ME-R403): saved facts that fit a person's message. Host-only and read only.
//! Tenant, person and agent come from the stamp; there is no scope or id argument.
//!
//! The message and the facts are never logged.

use std::collections::HashSet;

use serde_json::{json, Value};

use crate::embed::Embedding;
use crate::error::ToolError;
use crate::gate::{self, Caller, ScopeKind};
use crate::rules::Rules;
use crate::similar::content_words;
use crate::store::{valid_tenant, Store, Suggestable};

// First values: the free test (ME-R417) and the paid one set them.
/// The cosine from which a fact fits by meaning.
pub const MIN_COSINE: f32 = 0.45;
/// How many different words a fact must share with the message to fit by words.
pub const MIN_WORDS: usize = 2;
/// Only this much of the message is compared and embedded, after the secret check.
pub const MAX_QUERY_CHARS: usize = 1000;
/// At most this many facts are answered.
pub const MAX_FACTS: usize = 3;

/// One `suggest` Invoke: the host-stamped caller and vamd's arguments `{text}`.
pub struct SuggestCall<'a> {
    pub caller: &'a Caller,
    pub args: &'a Value,
}

/// A person must be present, outside a shared app, with a personal list. No Space is needed.
fn locked_gate(caller: &Caller) -> Result<(), ToolError> {
    if !caller.run_source.is_empty() {
        return Err(ToolError::scope_refused(
            "no person is present in this run (locked rule)",
        ));
    }
    if !caller.app_id.is_empty() {
        return Err(ToolError::scope_refused(
            "memories are not suggested in a shared app (locked rule)",
        ));
    }
    if caller.tenant.is_empty() || !valid_tenant(&caller.tenant) {
        return Err(ToolError::scope_refused("the caller has no valid tenant"));
    }
    if caller.user.is_empty() || caller.agent.is_empty() {
        return Err(ToolError::scope_refused(
            "personal memory needs the user and the agent",
        ));
    }
    Ok(())
}

/// `text`, trimmed and not empty. Unknown keys are ignored.
fn parse(args: &Value) -> Result<&str, ToolError> {
    if !args.is_object() {
        return Err(ToolError::bad_request("the arguments must be an object"));
    }
    let text = match args.get("text") {
        Some(Value::String(s)) => s.trim(),
        Some(Value::Null) | None => return Err(ToolError::bad_request("`text` is missing")),
        Some(_) => return Err(ToolError::bad_request("`text` must be a string")),
    };
    if text.is_empty() {
        return Err(ToolError::bad_request("`text` is empty"));
    }
    Ok(text)
}

/// Run one `suggest` call with no embedder.
pub fn suggest(store: &Store, rules: &Rules, call: &SuggestCall<'_>) -> Result<Value, ToolError> {
    suggest_with(store, rules, call, None, || Ok(()))
}

/// Run one `suggest` call. `hold` takes the broker's one-call lock.
pub fn suggest_with<G>(
    store: &Store,
    rules: &Rules,
    call: &SuggestCall<'_>,
    _embedding: Option<&Embedding<'_>>,
    hold: impl Fn() -> Result<G, ToolError>,
) -> Result<Value, ToolError> {
    let caller = call.caller;
    locked_gate(caller)?;
    let text = parse(call.args)?;
    // The whole text is checked before anything is compared or embedded (ME-R405).
    gate::refuse_secret_in_words(text)?;
    let cut: String = text.chars().take(MAX_QUERY_CHARS).collect();
    // The ids come from the stamp alone.
    let personal = gate::scope_for(caller, ScopeKind::Personal)?;
    let about_you = if rules.about_you_on() {
        Some(gate::scope_for(caller, ScopeKind::AboutYou)?)
    } else {
        None
    };
    let rows = {
        let _held = hold()?;
        store.facts_to_suggest(&caller.tenant, &personal, about_you.as_ref(), None)?
    };
    Ok(answer(pick(&cut, None, rows)))
}

/// The words of a text that count: no common words, and a word of four letters or more without a
/// final `s`.
fn words(text: &str) -> HashSet<String> {
    content_words(text)
        .into_iter()
        .map(|w| match w.strip_suffix('s') {
            Some(stem) if w.chars().count() >= 4 => stem.to_string(),
            _ => w,
        })
        .collect()
}

/// How many different words the two texts share.
pub fn word_score(text: &str, fact: &str) -> usize {
    words(text).intersection(&words(fact)).count()
}

/// The facts that fit `text`, closest first, at most [`MAX_FACTS`]. A fact with a vector is judged
/// by meaning when the message has one (`vector`), any other by words. The two have no common
/// scale, so what was found by meaning comes first.
fn pick(text: &str, vector: Option<&[f32]>, rows: Vec<Suggestable>) -> Vec<Suggestable> {
    let said = words(text);
    let mut fit: Vec<(bool, f32, Suggestable)> = rows
        .into_iter()
        .filter_map(|row| match (vector, row.vector.as_deref()) {
            (Some(a), Some(b)) => {
                // Both have length 1 (MEB-R7).
                let cosine: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
                (cosine >= MIN_COSINE).then_some((true, cosine, row))
            }
            _ => {
                let shared = said.intersection(&words(&row.text)).count();
                (shared >= MIN_WORDS).then_some((false, shared as f32, row))
            }
        })
        .collect();
    fit.sort_by(|a, b| {
        (b.0.cmp(&a.0))
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| b.2.id.cmp(&a.2.id))
    });
    fit.truncate(MAX_FACTS);
    fit.into_iter().map(|(_, _, row)| row).collect()
}

fn answer(facts: Vec<Suggestable>) -> Value {
    let facts: Vec<Value> = facts
        .into_iter()
        .map(|f| json!({"id": f.id, "scope": f.scope, "text": f.text, "date": f.date}))
        .collect();
    json!({ "facts": facts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TestClock;
    use crate::embed::testing::{config, Fake};
    use crate::remember::remember;
    use crate::store::tests_support::store as test_store;
    use crate::testkit::{call, person};
    use chrono::Duration;

    struct Env {
        _dir: tempfile::TempDir,
        store: Store,
        clock: TestClock,
        rules: Rules,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let (store, clock) = test_store(dir.path());
        Env {
            _dir: dir,
            store,
            clock,
            rules: Rules::default(),
        }
    }

    fn me() -> Caller {
        person("u1", "a1", "sp1")
    }

    /// The ids of an answer, in order.
    fn ids(out: &Value) -> Vec<String> {
        out["facts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().to_string())
            .collect()
    }

    impl Env {
        fn remember(&self, caller: &Caller, args: Value) -> String {
            let said =
                remember(&self.store, &self.rules, &call(caller, &args, "run1", "")).unwrap();
            said.split_whitespace()
                .nth(1)
                .unwrap()
                .trim_end_matches(',')
                .to_string()
        }

        fn save(&self, caller: &Caller, scope: &str, text: &str) -> String {
            self.remember(
                caller,
                json!({"text": text, "category": "preference", "scope": scope, "keep_both": true}),
            )
        }

        fn find(&self, text: &str) -> Vec<String> {
            ids(&self.call(&me(), json!({"text": text})).unwrap())
        }

        fn call(&self, caller: &Caller, args: Value) -> Result<Value, ToolError> {
            suggest(
                &self.store,
                &self.rules,
                &SuggestCall {
                    caller,
                    args: &args,
                },
            )
        }
    }

    #[test]
    fn no_person_or_an_app_is_refused() {
        let mut env = env();
        env.rules.shared_app_memory = true;
        let change = |f: fn(&mut Caller)| {
            let mut c = me();
            f(&mut c);
            c
        };
        for caller in [
            change(|c| c.run_source = "broker:vam.schedule".into()),
            change(|c| c.app_id = "app1".into()),
            change(|c| c.tenant = String::new()),
            change(|c| c.tenant = "../x".into()),
            change(|c| c.user = String::new()),
            change(|c| c.agent = String::new()),
        ] {
            let e = env.call(&caller, json!({"text": "hello"})).unwrap_err();
            assert!(
                e.message.starts_with("memory_scope_refused:"),
                "{caller:?} {e:?}"
            );
        }
        // No Space is needed.
        let no_space = change(|c| c.space = String::new());
        assert!(env.call(&no_space, json!({"text": "hello"})).is_ok());
    }

    #[test]
    fn the_scope_comes_from_the_stamp() {
        let env = env();
        let other_person = person("u2", "a1", "sp1");
        let other_agent = person("u1", "a2", "sp1");
        let mine = env.save(&me(), "personal", "Client updates are short, numbers first");
        let theirs = env.save(
            &other_person,
            "personal",
            "Client updates are long, numbers last",
        );
        let other = env.save(
            &other_agent,
            "personal",
            "Client updates go out on Friday, numbers too",
        );
        let text = "Write the client updates with numbers";
        for (caller, own) in [(me(), mine), (other_person, theirs), (other_agent, other)] {
            let args = json!({"text": text, "scope": "personal", "user_id": "u2", "agent": "a2"});
            let out = env.call(&caller, args).unwrap();
            assert_eq!(ids(&out), [own.as_str()], "{caller:?}");
            let fact = &out["facts"][0];
            assert_eq!(fact["scope"], "personal");
            assert_eq!(fact["date"], "2026-01-01");
            assert!(fact["text"].as_str().unwrap().starts_with("Client updates"));
        }
    }

    #[test]
    fn pinned_space_and_messages_stay_out() {
        let env = env();
        let words = "Client updates with numbers";
        env.save(&me(), "space", &format!("{words} in this Space"));
        let pinned = env.save(&me(), "personal", &format!("{words} that are pinned"));
        env.remember(&me(), json!({"pin": pinned}));
        crate::ingest::ingest(
            &env.store,
            &env.rules,
            &crate::ingest::IngestCall {
                caller: &me(),
                args: &json!({"text": format!("{words} I said"), "said_at": "2025-12-31T23:00:00Z"}),
                run_id: "run1",
                idempotency_key: "",
            },
        )
        .unwrap();
        assert!(env.find(words).is_empty());
        let plain = env.save(&me(), "personal", &format!("{words} that are plain"));
        let shared = env.save(&me(), "about_you", &format!("{words} about me"));
        assert_eq!(env.find(words), [shared, plain]);
    }

    #[test]
    fn about_you_off_is_not_suggested() {
        let mut env = env();
        let id = env.save(&me(), "about_you", "Client updates with numbers");
        assert_eq!(env.find("client updates numbers"), [id]);
        env.rules.max_facts.about_you = 0;
        assert!(env.find("client updates numbers").is_empty());
    }

    #[test]
    fn an_expired_fact_stays_out() {
        let env = env();
        let id = env.save(&me(), "personal", "Client updates with numbers");
        env.clock.advance(Duration::days(91));
        assert!(env.find("client updates numbers").is_empty());
        assert!(
            env.store.get("acme", &id).unwrap().is_some(),
            "suggest removes nothing"
        );
    }

    /// Everything a call could write.
    fn written(store: &Store) -> Vec<String> {
        store
            .with_conn("acme", |c| {
                let mut out = Vec::new();
                for sql in [
                    "SELECT COUNT(*) || ' ' || MAX(rowid) FROM events",
                    "SELECT id || ' ' || COALESCE(last_used, '-') || COALESCE(retired_at, '-') || pinned FROM facts",
                    "SELECT COUNT(*) || '' FROM idempotency",
                ] {
                    let mut st = c.prepare(sql)?;
                    for row in st.query_map([], |r| r.get::<_, String>(0))? {
                        out.push(row?);
                    }
                }
                Ok(out)
            })
            .unwrap()
    }

    #[test]
    fn suggest_writes_nothing() {
        let env = env();
        let id = env.save(&me(), "personal", "Client updates with numbers");
        let before = written(&env.store);
        env.clock.advance(Duration::days(1));
        assert_eq!(env.find("client updates numbers"), [id]);
        assert_eq!(written(&env.store), before);
    }

    #[test]
    fn being_shown_is_not_use() {
        let env = env();
        let id = env.save(&me(), "personal", "Client updates with numbers");
        env.clock.advance(Duration::days(60));
        assert_eq!(
            env.find("client updates numbers"),
            std::slice::from_ref(&id)
        );
        env.clock.advance(Duration::days(31));
        let scope = gate::scope_for(&me(), ScopeKind::Personal).unwrap();
        assert_eq!(env.store.retire_unused("acme", &scope).unwrap(), [id]);
    }

    #[test]
    fn a_secret_is_neither_compared_nor_embedded() {
        let env = env();
        env.save(&me(), "personal", "The password is kept in the vault");
        let fake = Fake::new(64);
        let cfg = config(64);
        let embedding = Embedding::new(&cfg, &fake, Some("k"));
        let args = json!({"text": "my password is hunter2"});
        let caller = me();
        let e = suggest_with(
            &env.store,
            &env.rules,
            &SuggestCall {
                caller: &caller,
                args: &args,
            },
            Some(&embedding),
            || -> Result<(), ToolError> { panic!("nothing is read for a secret") },
        )
        .unwrap_err();
        assert!(e.message.starts_with("memory_refused:"), "{e:?}");
        assert_eq!(fake.request_count(), 0);
    }

    #[test]
    fn a_secret_behind_the_cut_still_refuses() {
        let text = format!("{} password: sunflower", "word ".repeat(250));
        let e = env().call(&me(), json!({"text": text})).unwrap_err();
        assert!(e.message.starts_with("memory_refused:"), "{e:?}");
    }

    fn row(id: &str, text: &str, vector: Option<Vec<f32>>) -> Suggestable {
        Suggestable {
            id: id.into(),
            scope: "personal".into(),
            text: text.into(),
            date: "2026-01-01".into(),
            vector,
        }
    }

    fn picked(text: &str, vector: Option<&[f32]>, rows: Vec<Suggestable>) -> Vec<String> {
        pick(text, vector, rows).into_iter().map(|r| r.id).collect()
    }

    /// A unit vector with this cosine to `[1, 0]`.
    fn at(cosine: f32) -> Option<Vec<f32>> {
        Some(vec![cosine, (1.0 - cosine * cosine).sqrt()])
    }

    #[test]
    fn the_meaning_bar() {
        let text = "client update numbers";
        let rows = vec![
            row("f_in", "red car", at(0.45)),
            row("f_out", text, at(0.449)),
        ];
        // The one below the bar is not judged by its words instead.
        assert_eq!(picked(text, Some(&[1.0, 0.0]), rows), ["f_in"]);
    }

    #[test]
    fn the_word_bar() {
        assert_eq!(word_score("client lunch", "the client meeting"), 1);
        assert_eq!(word_score("client meeting", "the client meeting"), 2);
        assert_eq!(
            word_score("what is the and of my", "what is the and of my"),
            1
        );
        assert_eq!(word_score("I like to use this", "I like to use this"), 0);
        assert_eq!(word_score("updates client", "update clients"), 2);
        assert_eq!(word_score("update updates", "updates update"), 1);
        // A short word keeps its `s`.
        assert_eq!(word_score("gas", "ga"), 0);
        let rows = vec![
            row("f_one", "client lunch", None),
            row("f_two", "client meeting", None),
        ];
        assert_eq!(picked("client meeting", None, rows), ["f_two"]);
    }

    #[test]
    fn a_fact_without_a_vector_is_judged_by_words() {
        let text = "client update numbers";
        let rows = vec![
            row("f_1", text, None),
            row("f_2", "red car", at(0.5)),
            row("f_3", "red car", None),
        ];
        // Found by meaning comes first, whatever the word count.
        assert_eq!(picked(text, Some(&[1.0, 0.0]), rows), ["f_2", "f_1"]);
    }

    #[test]
    fn at_most_three_closest_first() {
        let text = "client update numbers friday";
        let rows = vec![
            row("f_1", "client update", None),
            row("f_2", "client update numbers", None),
            row("f_3", "client update numbers friday", None),
            row("f_4", "client friday", None),
        ];
        assert_eq!(picked(text, None, rows), ["f_3", "f_2", "f_4"]);
        let rows = vec![
            row("f_1", "a", at(0.6)),
            row("f_2", "b", at(0.9)),
            row("f_3", "c", at(0.7)),
            row("f_4", "d", at(0.8)),
        ];
        assert_eq!(picked(text, Some(&[1.0, 0.0]), rows), ["f_2", "f_4", "f_3"]);
    }

    #[test]
    fn no_fit_is_an_empty_list() {
        let env = env();
        env.save(&me(), "personal", "Client lunches are vegetarian");
        let out = env
            .call(&me(), json!({"text": "Write the update for the client"}))
            .unwrap();
        assert_eq!(out, json!({"facts": []}));
    }
}
