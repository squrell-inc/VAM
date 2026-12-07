//! The `recall` tool (MB-R15, MB-R22 to MB-R25, MEI-R15, MEI-R16): keyword search over live facts
//! and personal episodes in one ranked list, called by vamd
//! only (the manifest's `vam.host_only` label hides it from the model).

use serde_json::{json, Value};

use crate::error::ToolError;
use crate::gate::{self, Caller, ScopeKind};
use crate::rules::Rules;
use crate::store::{Store, EPISODE, SNIPPET_CHARS};

/// The answer is at most this many bytes of JSON (MB-R23).
pub const MAX_ANSWER_BYTES: usize = 4096;
const MAX_QUERY_CHARS: usize = 500;
const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 10;

/// One `recall` Invoke: the host-stamped caller and the arguments `{scope, query, limit}`.
pub struct RecallCall<'a> {
    pub caller: &'a Caller,
    pub args: &'a Value,
}

struct Parsed {
    scope: ScopeKind,
    query: String,
    limit: usize,
}

fn parse(args: &Value) -> Result<Parsed, ToolError> {
    if !args.is_object() {
        return Err(ToolError::bad_request("the arguments must be an object"));
    }
    let scope = match args.get("scope") {
        Some(Value::String(s)) => ScopeKind::parse(s.trim())
            .ok_or_else(|| ToolError::bad_request("`scope` must be `personal` or `space`"))?,
        Some(Value::Null) | None => return Err(ToolError::bad_request("`scope` is missing")),
        Some(_) => return Err(ToolError::bad_request("`scope` must be a string")),
    };
    let query = match args.get("query") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Null) | None => return Err(ToolError::bad_request("`query` is missing")),
        Some(_) => return Err(ToolError::bad_request("`query` must be a string")),
    };
    if query.is_empty() {
        return Err(ToolError::bad_request("`query` is empty"));
    }
    if query.chars().count() > MAX_QUERY_CHARS {
        return Err(ToolError::bad_request(&format!(
            "`query` is over {MAX_QUERY_CHARS} characters"
        )));
    }
    let limit = match args.get("limit") {
        Some(Value::Null) | None => DEFAULT_LIMIT,
        Some(Value::Number(n)) => {
            let f = n.as_f64().unwrap_or(f64::NAN);
            if f.fract() != 0.0 || !(1.0..=MAX_LIMIT as f64).contains(&f) {
                return Err(ToolError::bad_request(&format!(
                    "`limit` must be a whole number from 1 to {MAX_LIMIT}"
                )));
            }
            f as usize
        }
        Some(_) => return Err(ToolError::bad_request("`limit` must be a number")),
    };
    Ok(Parsed {
        scope,
        query,
        limit,
    })
}

/// Run one `recall` call. `Ok` is the answer JSON `{"facts":[...],"more":bool}`.
pub fn recall(store: &Store, rules: &Rules, call: &RecallCall<'_>) -> Result<Value, ToolError> {
    let caller = call.caller;
    // The locked gate of `remember` except the run_source rule: reading needs no person.
    gate::locked_gate(caller, rules, false)?;
    let p = parse(call.args)?;
    let tenant = caller.tenant.as_str();
    let scope = gate::scope_for(caller, p.scope)?;
    store.retire_unused(tenant, &scope)?;
    // One more than the limit tells whether there is more to read.
    let mut found = store.search(tenant, &scope, &p.query, p.limit + 1)?;
    // MEI-R15: Space memory is explicit facts only; an episode is personal (one ranked list, so the
    // order of `search` is kept).
    if p.scope == ScopeKind::Space {
        found.retain(|f| f.lobe != EPISODE);
    }
    let mut more = found.len() > p.limit;
    found.truncate(p.limit);
    let mut facts: Vec<Value> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for f in &found {
        // MEI-R15, MEI-R16: an episode is marked by its category, is never pinned, and a long one
        // comes back as the snippet of its matched words.
        let is_episode = f.lobe == EPISODE;
        let text = if is_episode && f.text.chars().count() > SNIPPET_CHARS {
            store.episode_snippet(tenant, &f.id, &p.query)?
        } else {
            f.text.clone()
        };
        facts.push(json!({
            "id": f.id,
            "text": text,
            "category": if is_episode { EPISODE } else { f.category.as_str() },
            "date": f.valid_from.get(..10).unwrap_or(&f.valid_from),
            "pinned": f.pinned && !is_episode,
        }));
        if answer_bytes(&facts, true) > MAX_ANSWER_BYTES {
            // Whole facts only: drop this one and every later one.
            facts.pop();
            more = true;
            break;
        }
        ids.push(f.id.clone());
    }
    // MB-R24: only a person's run refreshes `last_used`.
    if caller.run_source.is_empty() && !ids.is_empty() {
        store.mark_used(tenant, &ids)?;
    }
    Ok(json!({ "facts": facts, "more": more }))
}

/// Size of the answer with these facts, counting `more` as set (the larger form).
fn answer_bytes(facts: &[Value], more: bool) -> usize {
    json!({ "facts": facts, "more": more }).to_string().len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TestClock;
    use crate::remember::remember;
    use crate::store::tests_support::store as test_store;
    use crate::testkit::*;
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

    impl Env {
        fn save(&self, caller: &Caller, text: &str, scope: &str) -> String {
            let args = json!({"text": text, "category": "preference", "scope": scope});
            let a = remember(&self.store, &self.rules, &call(caller, &args, "r", "")).unwrap();
            a.split_whitespace().nth(1).unwrap().to_string()
        }
        fn recall(&self, caller: &Caller, args: Value) -> Result<Value, ToolError> {
            recall(
                &self.store,
                &self.rules,
                &RecallCall {
                    caller,
                    args: &args,
                },
            )
        }
        fn forget(&self, caller: &Caller, id: &str) {
            let args = json!({"forget": id});
            remember(&self.store, &self.rules, &call(caller, &args, "r", "")).unwrap();
        }
    }

    fn me() -> Caller {
        person("u1", "a1", "sp1")
    }

    fn ids(v: &Value) -> Vec<String> {
        v["facts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn scope_comes_from_the_caller_only() {
        let e = env();
        let mine = e.save(&me(), "Reply in German", "personal");
        let shared = e.save(&me(), "Team uses German", "space");
        let q = |scope: &str| json!({"scope": scope, "query": "German"});
        assert_eq!(
            ids(&e.recall(&me(), q("personal")).unwrap()),
            vec![mine.clone()]
        );
        assert_eq!(
            ids(&e.recall(&me(), q("space")).unwrap()),
            vec![shared.clone()]
        );
        // Ids in the arguments do nothing: another person asking for u1's facts gets their own.
        let other = person("u2", "a1", "sp2");
        let mut args = q("personal");
        args["user_id"] = json!("u1");
        args["agent_urn"] = json!("a1");
        args["tenant_id"] = json!("acme");
        args["space_id"] = json!("sp1");
        assert!(ids(&e.recall(&other, args.clone()).unwrap()).is_empty());
        args["scope"] = json!("space");
        assert!(ids(&e.recall(&other, args).unwrap()).is_empty());
        // Another agent of the same person, another tenant: nothing.
        assert!(ids(&e.recall(&person("u1", "a2", "sp1"), q("personal")).unwrap()).is_empty());
        let foreign = Caller {
            tenant: "other".into(),
            ..me()
        };
        assert!(ids(&e.recall(&foreign, q("personal")).unwrap()).is_empty());
        // The Space is shared by everyone in it.
        assert_eq!(
            ids(&e.recall(&person("u9", "a9", "sp1"), q("space")).unwrap()),
            vec![shared]
        );
        // The locked gate applies, except run_source: a triggered run may read.
        let mut trig = me();
        trig.run_source = "broker:vam.schedule".into();
        assert_eq!(ids(&e.recall(&trig, q("personal")).unwrap()), vec![mine]);
        let mut app = me();
        app.app_id = "app_1".into();
        for scope in ["personal", "space"] {
            let err = e.recall(&app, q(scope)).unwrap_err();
            assert!(err.message.starts_with("memory_scope_refused:"), "{err:?}");
        }
        let err = e.recall(&person("u1", "a1", ""), q("space")).unwrap_err();
        assert!(err.message.starts_with("memory_scope_refused:"), "{err:?}");
        let err = e.recall(&person("", "", "sp1"), q("personal")).unwrap_err();
        assert!(err.message.starts_with("memory_scope_refused:"), "{err:?}");
        let none = Caller::default();
        let err = e.recall(&none, q("space")).unwrap_err();
        assert!(err.message.starts_with("memory_scope_refused:"), "{err:?}");
        // A shared app with shared_app_memory true reads the Space, never personal facts.
        let e2 = Env {
            rules: Rules {
                shared_app_memory: true,
                ..Rules::default()
            },
            ..env()
        };
        e2.save(&me(), "Team uses German", "space");
        assert_eq!(ids(&e2.recall(&app, q("space")).unwrap()).len(), 1);
        let err = e2.recall(&app, q("personal")).unwrap_err();
        assert!(err.message.starts_with("memory_scope_refused:"), "{err:?}");
    }

    fn mine_scope() -> crate::store::Scope {
        crate::store::Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
    }

    impl Env {
        fn episode(&self, text: &str, said_at: &str) -> String {
            self.store
                .insert_episode(
                    "acme",
                    &mine_scope(),
                    text,
                    said_at.parse().unwrap(),
                    Some("run0"),
                    Some("th0"),
                    None,
                )
                .unwrap()
        }
    }

    #[test]
    fn episodes_and_facts_share_one_ranked_list() {
        let e = env();
        // Same text, same score: newest valid-from first, whatever the lobe (MB-R22).
        let old_ep = e.episode("Reply in German", "2025-06-01T00:00:00Z");
        let fact = e.save(&me(), "Reply in German", "personal");
        let new_ep = e.episode("Reply in German", "2025-12-30T00:00:00Z");
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "German"}))
            .unwrap();
        // The fact was saved at the clock's now (2026-01-01), the newest.
        assert_eq!(ids(&r), vec![fact.clone(), new_ep.clone(), old_ep.clone()]);
        // A better match outranks a newer one, episode or fact.
        let best = e.episode("German German German", "2020-01-01T00:00:00Z");
        let r = e
            .recall(
                &me(),
                json!({"scope": "personal", "query": "German", "limit": 1}),
            )
            .unwrap();
        assert_eq!(ids(&r), vec![best]);
        assert_eq!(r["more"], true);
        // Another person's episodes are theirs.
        let other = person("u2", "a1", "sp1");
        assert!(ids(&e
            .recall(&other, json!({"scope": "personal", "query": "German"}))
            .unwrap())
        .is_empty());
    }

    #[test]
    fn an_episode_is_marked_by_its_category() {
        let e = env();
        let ep = e.episode("My sister Mia paints watercolours", "2025-12-30T10:00:00Z");
        e.save(&me(), "Mia likes tea", "personal");
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "Mia"}))
            .unwrap();
        let by = |id: &str| {
            r["facts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["id"] == id)
                .unwrap()
                .clone()
        };
        let got = by(&ep);
        assert_eq!(got["category"], "episode");
        assert_eq!(got["pinned"], false);
        assert_eq!(got["date"], "2025-12-30");
        assert_eq!(got["text"], "My sister Mia paints watercolours");
        let fact = r["facts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["category"] == "preference")
            .unwrap();
        assert_eq!(fact["text"], "Mia likes tea");
        // The answer text holds `"category":"episode"` as the scenario matches it.
        assert!(r.to_string().contains("\"category\":\"episode\""));
    }

    #[test]
    fn a_short_episode_returns_whole() {
        let e = env();
        let text = format!("zanzibar {}", "x".repeat(291)); // exactly 300 chars
        assert_eq!(text.chars().count(), 300);
        let ep = e.episode(&text, "2025-12-30T10:00:00Z");
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "zanzibar"}))
            .unwrap();
        assert_eq!(ids(&r), vec![ep]);
        assert_eq!(r["facts"][0]["text"], text);
    }

    #[test]
    fn a_long_episode_returns_a_snippet_of_at_most_300_chars() {
        let e = env();
        let long = format!("{} zanzibar {}", "alpha ".repeat(300), "omega ".repeat(300));
        assert!(long.chars().count() > 300);
        e.episode(&long, "2025-12-30T10:00:00Z");
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "Zanzibar"}))
            .unwrap();
        let text = r["facts"][0]["text"].as_str().unwrap();
        assert!(text.contains("zanzibar"), "{text}");
        assert!(text.chars().count() <= 300, "{}", text.chars().count());
        assert!(text.contains('…'));
        assert!(text.len() < long.len());
        // Many long episodes still fit the 4 KB answer (MB-R23).
        for i in 0..9 {
            e.episode(&format!("{long} {i}"), "2025-12-30T10:00:00Z");
        }
        let r = e
            .recall(
                &me(),
                json!({"scope": "personal", "query": "zanzibar", "limit": 10}),
            )
            .unwrap();
        assert!(r.to_string().len() <= MAX_ANSWER_BYTES);
    }

    #[test]
    fn space_recall_never_returns_episodes() {
        let e = env();
        e.episode("Team uses German", "2025-12-30T10:00:00Z");
        let shared = e.save(&me(), "Team uses German", "space");
        let r = e
            .recall(&me(), json!({"scope": "space", "query": "German"}))
            .unwrap();
        assert_eq!(ids(&r), vec![shared]);
        // A Space with no facts finds nothing, even with a matching episode in the person's scope.
        let none = person("u1", "a1", "sp9");
        assert!(ids(&e
            .recall(&none, json!({"scope": "space", "query": "German"}))
            .unwrap())
        .is_empty());
    }

    #[test]
    fn retired_facts_are_never_returned() {
        let e = env();
        let a = e.save(&me(), "Reply in German", "personal");
        let b = e.save(&me(), "German coffee", "personal");
        e.forget(&me(), &a);
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "German"}))
            .unwrap();
        assert_eq!(ids(&r), vec![b.clone()]);
        // A fact unused for the retention days retires on the way in (MB-R16).
        e.clock.advance(Duration::days(91));
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "German"}))
            .unwrap();
        assert!(ids(&r).is_empty());
        assert_eq!(
            e.store
                .get("acme", &b)
                .unwrap()
                .unwrap()
                .retired_why
                .as_deref(),
            Some("unused")
        );
    }

    #[test]
    fn query_words_cannot_inject_fts_syntax() {
        let e = env();
        let a = e.save(&me(), "Reply in German please", "personal");
        let _b = e.save(&me(), "Coffee with oat milk", "personal");
        let ask = |q: &str| e.recall(&me(), json!({"scope": "personal", "query": q}));
        // Operators, column filters, prefix stars, quotes, NEAR and parentheses are plain words.
        for q in [
            "\"",
            "\"\"",
            "*",
            "German*",
            "text:German",
            "NOT German",
            "German AND",
            "OR",
            "NEAR(German coffee)",
            "German\" OR \"x",
            "(((",
            "fact_id:*",
            "-German",
            "^German",
            "German OR coffee) --",
            "'; DROP TABLE facts; --",
        ] {
            let r = ask(q).unwrap_or_else(|err| panic!("{q}: {err:?}"));
            assert!(r["facts"].is_array(), "{q}");
        }
        // Any word matches (OR): the operator words are searched, not obeyed.
        assert_eq!(ids(&ask("German").unwrap()), vec![a.clone()]);
        assert_eq!(ids(&ask("NOT German").unwrap()), vec![a.clone()]);
        assert_eq!(ids(&ask("German OR nothing").unwrap()).len(), 1);
        assert!(ids(&ask("German*").unwrap()).contains(&a));
        assert!(ids(&ask("Germ*").unwrap()).is_empty(), "no prefix queries");
        assert!(ids(&ask("fact_id:*").unwrap()).is_empty());
        // Both facts come back for a two-word query; the facts table is intact.
        assert_eq!(ids(&ask("German coffee").unwrap()).len(), 2);
        assert_eq!(
            e.store
                .count_live(
                    "acme",
                    &crate::store::Scope::Personal {
                        user_id: "u1".into(),
                        agent_urn: "a1".into()
                    }
                )
                .unwrap()
                .0,
            2
        );
    }

    #[test]
    fn answers_are_best_match_first_then_newest() {
        let e = env();
        let tea = e.save(&me(), "German tea", "personal");
        e.clock.advance(Duration::minutes(5));
        let cat = e.save(&me(), "German cat", "personal");
        e.clock.advance(Duration::minutes(5));
        let long = e.save(&me(), "Coffee German with oat milk", "personal");
        // Equal matches: newest first. A worse match (longer text) comes after both.
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "German"}))
            .unwrap();
        assert_eq!(ids(&r), vec![cat, tea, long]);
        // Using a fact does not change the order (last_used is not a ranking input).
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "German"}))
            .unwrap();
        assert_eq!(ids(&r).len(), 3);
    }

    #[test]
    fn answers_fit_4_kb() {
        let e = env();
        let rules = Rules {
            max_facts: crate::rules::MaxFacts {
                personal: 50,
                space: 50,
                pinned: 10,
            },
            ..Rules::default()
        };
        let e = Env { rules, ..e };
        for i in 0..10 {
            // 300 multi-byte characters each, all sharing the word `alpha`.
            let text = format!("alpha{i} {}", "é".repeat(290));
            e.save(&me(), &text, "personal");
        }
        let r = e.recall(&me(), json!({"scope": "personal", "query": "alpha0 alpha1 alpha2 alpha3 alpha4 alpha5 alpha6 alpha7 alpha8 alpha9", "limit": 10})).unwrap();
        let n = r["facts"].as_array().unwrap().len();
        assert!((1..10).contains(&n), "{n}");
        assert_eq!(r["more"], json!(true));
        assert!(
            r.to_string().len() <= MAX_ANSWER_BYTES,
            "{}",
            r.to_string().len()
        );
        // Whole facts only: every returned text is complete.
        for f in r["facts"].as_array().unwrap() {
            assert!(f["text"].as_str().unwrap().ends_with(&"é".repeat(290)));
        }
        // The limit is honoured, and `more` is set when matches are left behind.
        let r = e
            .recall(
                &me(),
                json!({"scope": "personal", "query": "alpha0 alpha1 alpha2", "limit": 2}),
            )
            .unwrap();
        assert_eq!(r["facts"].as_array().unwrap().len(), 2);
        assert_eq!(r["more"], json!(true));
        // The default limit is 5; a small answer has more:false.
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "alpha0"}))
            .unwrap();
        assert_eq!(r["facts"].as_array().unwrap().len(), 1);
        assert_eq!(r["more"], json!(false));
        // The fact shape: id, text, category, date (ISO date), pinned.
        let f = &r["facts"][0];
        assert!(f["id"].as_str().unwrap().starts_with("f_"));
        assert_eq!(f["category"], "preference");
        assert_eq!(f["date"], "2026-01-01");
        assert_eq!(f["pinned"], json!(false));
        assert_eq!(f.as_object().unwrap().len(), 5);
    }

    #[test]
    fn only_a_person_run_refreshes_last_used() {
        let e = env();
        let a = e.save(&me(), "Reply in German", "personal");
        let last = |e: &Env| e.store.get("acme", &a).unwrap().unwrap().last_used;
        assert_eq!(last(&e), None);
        let q = json!({"scope": "personal", "query": "German"});
        // A run with a run_source reads but changes nothing.
        e.clock.advance(Duration::days(1));
        let mut trig = me();
        trig.run_source = "broker:vam.schedule".into();
        assert_eq!(ids(&e.recall(&trig, q.clone()).unwrap()), vec![a.clone()]);
        assert_eq!(last(&e), None);
        // A person's run sets last_used to now, for the facts it returned.
        let other = e.save(&me(), "Coffee", "personal");
        e.clock.advance(Duration::days(1));
        assert_eq!(ids(&e.recall(&me(), q.clone()).unwrap()), vec![a.clone()]);
        let used = last(&e).unwrap();
        assert!(used.starts_with("2026-01-03"), "{used}");
        assert_eq!(
            e.store.get("acme", &other).unwrap().unwrap().last_used,
            None
        );
        // No match: nothing to refresh, no error.
        let r = e
            .recall(&me(), json!({"scope": "personal", "query": "absent"}))
            .unwrap();
        assert!(ids(&r).is_empty());
        // The refresh keeps a used fact alive past the retention days.
        e.clock.advance(Duration::days(80));
        e.recall(&me(), q.clone()).unwrap();
        e.clock.advance(Duration::days(80));
        assert_eq!(ids(&e.recall(&me(), q).unwrap()), vec![a]);
    }

    #[test]
    fn bad_arguments_are_refused() {
        let e = env();
        e.save(&me(), "Reply in German", "personal");
        let bad = |v: Value| {
            let err = e.recall(&me(), v.clone()).unwrap_err();
            assert!(
                err.message.starts_with("memory_bad_request:"),
                "{v}: {err:?}"
            );
        };
        bad(json!({"query": "German"}));
        bad(json!({"scope": "galaxy", "query": "German"}));
        bad(json!({"scope": 3, "query": "German"}));
        bad(json!({"scope": "personal"}));
        bad(json!({"scope": "personal", "query": ""}));
        bad(json!({"scope": "personal", "query": "   "}));
        bad(json!({"scope": "personal", "query": 5}));
        bad(json!({"scope": "personal", "query": "a".repeat(501)}));
        bad(json!({"scope": "personal", "query": "German", "limit": 0}));
        bad(json!({"scope": "personal", "query": "German", "limit": 11}));
        bad(json!({"scope": "personal", "query": "German", "limit": 2.5}));
        bad(json!({"scope": "personal", "query": "German", "limit": "3"}));
        bad(json!({"scope": "personal", "query": "German", "limit": -1}));
        bad(json!([1]));
        // Edges that are fine: 500 chars, limit 1 and 10, a null limit.
        for v in [
            json!({"scope": "personal", "query": "a".repeat(500)}),
            json!({"scope": "personal", "query": "German", "limit": 1}),
            json!({"scope": "personal", "query": "German", "limit": 10}),
            json!({"scope": "personal", "query": "German", "limit": null}),
        ] {
            assert!(e.recall(&me(), v.clone()).is_ok(), "{v}");
        }
    }
}
