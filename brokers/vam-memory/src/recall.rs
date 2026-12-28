//! The `recall` tool (MB-R15, MB-R22 to MB-R25, MEI-R15, MEI-R16, MEB-R12 to MEB-R14): keyword
//! search over live facts and personal episodes in one ranked list, fused with vector search when
//! the node has an embedding model and the call a key. Called by vamd
//! only (the manifest's `vam.host_only` label hides it from the model).

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::embed::{self, Embedding, PENDING_BATCH};
use crate::error::ToolError;
use crate::gate::{self, Caller, ScopeKind};
use crate::rules::Rules;
use crate::store::{Fact, Scope, Store, EPISODE, SNIPPET_CHARS};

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
        // ME-R310: `about_you` is read with `personal`, never asked for by name.
        Some(Value::String(s)) => ScopeKind::parse(s.trim())
            .filter(|k| *k != ScopeKind::AboutYou)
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

/// Fusion constants (MEB-R12), in one place: the reciprocal rank fusion `k`, how many each list
/// keeps, and the cosine a vector match must reach.
pub const RRF_K: f64 = 60.0;
pub const TOP_N: usize = 50;
pub const MIN_COSINE: f32 = 0.30;
/// A vector-only episode over [`SNIPPET_CHARS`] comes back as its first this many characters, then `…`.
const VECTOR_ONLY_CHARS: usize = SNIPPET_CHARS;

/// One fused candidate: the fact and whether the keyword list found it (a keyword match gets
/// MEI-R16's snippet; a vector-only one gets its start).
struct Ranked {
    fact: Fact,
    by_keyword: bool,
}

/// Run one `recall` call with no embedder: today's keyword answer. `Ok` is the answer JSON
/// `{"facts":[...],"more":bool}`.
pub fn recall(store: &Store, rules: &Rules, call: &RecallCall<'_>) -> Result<Value, ToolError> {
    recall_with(store, rules, call, None)
}

/// Run one `recall` call. With an embedding that has a key and a scope key that has vectors, the
/// answer fuses the keyword and vector lists (MEB-R12); in every other case it is the keyword
/// answer, and the fallback reason is logged as a word (MEB-R14).
pub fn recall_with(
    store: &Store,
    rules: &Rules,
    call: &RecallCall<'_>,
    embedding: Option<&Embedding<'_>>,
) -> Result<Value, ToolError> {
    let caller = call.caller;
    // The locked gate of `remember` except the run_source rule: reading needs no person.
    gate::locked_gate(caller, rules, false)?;
    let p = parse(call.args)?;
    let tenant = caller.tenant.as_str();
    let scope = gate::scope_for(caller, p.scope)?;
    store.finish_removals(tenant)?;
    store.retire_unused(tenant, &scope)?;
    // ME-R310: `personal` reads the person's About you list too, in the same ranking.
    let shared = match p.scope {
        ScopeKind::Personal if rules.about_you_on() => {
            Some(gate::scope_for(caller, ScopeKind::AboutYou)?)
        }
        _ => None,
    };
    if let Some(shared) = &shared {
        store.retire_unused(tenant, shared)?;
    }
    let lists = (&scope, shared.as_ref());
    let mut ranked = match hybrid(store, tenant, lists, &p, embedding)? {
        Some(fused) => fused,
        None => {
            // One more than the limit tells whether there is more to read.
            let found =
                store.search_lists(tenant, &scope, shared.as_ref(), &p.query, p.limit + 1)?;
            found
                .into_iter()
                .map(|fact| Ranked {
                    fact,
                    by_keyword: true,
                })
                .collect()
        }
    };
    // MEI-R15: Space memory is explicit facts only; an episode is personal (one ranked list, so the
    // order is kept).
    if p.scope == ScopeKind::Space {
        ranked.retain(|r| r.fact.lobe != EPISODE);
    }
    let mut more = ranked.len() > p.limit;
    ranked.truncate(p.limit);
    let mut facts: Vec<Value> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for r in &ranked {
        let f = &r.fact;
        // MEI-R15, MEI-R16: an episode is marked by its category, is never pinned, and a long one
        // comes back as the snippet of its matched words (MEB-R12: its start when only the vectors
        // found it).
        let is_episode = f.lobe == EPISODE;
        let text = if is_episode && f.text.chars().count() > SNIPPET_CHARS {
            if r.by_keyword {
                store.episode_snippet(tenant, &f.id, &p.query)?
            } else {
                let mut cut: String = f.text.chars().take(VECTOR_ONLY_CHARS).collect();
                cut.push('…');
                cut
            }
        } else {
            f.text.clone()
        };
        facts.push(json!({
            "id": f.id,
            "scope": f.scope,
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
    if counts_as_use(caller) && !ids.is_empty() {
        store.mark_used(tenant, &ids)?;
    }
    Ok(json!({ "facts": facts, "more": more }))
}

/// Whether what this run reads was used (MB-R24, ME-R116): a person's run, and outside an App also
/// what runs on their behalf, a schedule of theirs and the turn that reports a hand-off back.
fn counts_as_use(caller: &Caller) -> bool {
    let source = caller.run_source.as_str();
    let on_behalf = source == "broker:vam.schedule" || source.starts_with("report:");
    source.is_empty() || (caller.app_id.is_empty() && on_behalf)
}

/// The word logged when a recall answers by keyword alone (MEB-R14). Never the query.
fn fallback(reason: &str) {
    tracing::info!(fallback = reason, "memory recall answered by keyword");
}

/// MEB-R12: embed the query once (with up to 32 pending texts of the scope keys riding along,
/// MEB-R9), then fuse the keyword and vector lists. `None` is a fallback to the keyword answer.
fn hybrid(
    store: &Store,
    tenant: &str,
    (scope, also): (&Scope, Option<&Scope>),
    p: &Parsed,
    embedding: Option<&Embedding<'_>>,
) -> Result<Option<Vec<Ranked>>, ToolError> {
    let Some(e) = embedding else {
        fallback("unconfigured");
        return Ok(None);
    };
    if !e.has_key() {
        fallback("no_key");
        return Ok(None);
    }
    let cfg = e.config();
    let keys: Vec<String> = [Some(scope), also]
        .into_iter()
        .flatten()
        .map(Scope::key)
        .collect();
    let mut any = false;
    for key in &keys {
        match store.has_vectors(tenant, key, &cfg.record_id, cfg.dims) {
            Ok(has) => any |= has,
            Err(_) => {
                fallback("failed");
                return Ok(None);
            }
        }
    }
    if !any {
        fallback("no_vectors");
        return Ok(None);
    }
    // The pending texts of each key, so that each vector is stored under its own fact's key.
    let mut texts = vec![p.query.clone()];
    let mut riding: Vec<(&str, Vec<String>)> = Vec::new();
    for key in &keys {
        let room = PENDING_BATCH + 1 - texts.len();
        if let Ok(pending) = store.pending(tenant, key, &cfg.record_id, cfg.dims, room) {
            let mut ids = Vec::new();
            for t in pending {
                ids.push(t.fact_id);
                texts.push(t.text);
            }
            riding.push((key, ids));
        }
    }
    let mut vectors = match e.embed(&texts) {
        Ok(v) => v,
        Err(reason) => {
            fallback(reason.word());
            return Ok(None);
        }
    };
    let query_vector = vectors.remove(0);
    let mut from = 1;
    for (key, ids) in &riding {
        let rest = vectors.split_off(ids.len().min(vectors.len()));
        let these = std::mem::replace(&mut vectors, rest);
        let to = from + ids.len();
        embed::store_vectors(store, tenant, key, cfg, ids, &texts[from..to], these);
        from = to;
    }
    // The scope keys are in both queries' WHERE clauses: another scope's rows are never read.
    let keyword = store.search_lists(tenant, scope, also, &p.query, TOP_N)?;
    let both = [keys[0].as_str(), keys[keys.len() - 1].as_str()];
    let near = match store.nearest_in(
        tenant,
        both,
        &cfg.record_id,
        cfg.dims,
        &query_vector,
        TOP_N,
        MIN_COSINE,
    ) {
        Ok(near) => near,
        Err(_) => {
            fallback("failed");
            return Ok(None);
        }
    };
    let near_ids: Vec<String> = near.into_iter().map(|(id, _)| id).collect();
    let mut by_id = HashMap::new();
    for key in &keys {
        by_id.extend(store.live_facts_by_ids(tenant, key, &near_ids)?);
    }
    let vector: Vec<Fact> = near_ids.iter().filter_map(|id| by_id.remove(id)).collect();
    Ok(Some(fuse(keyword, vector)))
}

/// Reciprocal rank fusion: each fact scores the sum, over the lists it is in, of
/// `1 / (RRF_K + rank)` (rank from 1); best first, ties newest first.
fn fuse(keyword: Vec<Fact>, vector: Vec<Fact>) -> Vec<Ranked> {
    let mut by_id: HashMap<String, (f64, Ranked)> = HashMap::new();
    for (list, is_keyword) in [(keyword, true), (vector, false)] {
        for (i, fact) in list.into_iter().enumerate() {
            let gain = 1.0 / (RRF_K + (i + 1) as f64);
            by_id
                .entry(fact.id.clone())
                .and_modify(|(score, r)| {
                    *score += gain;
                    r.by_keyword |= is_keyword;
                })
                .or_insert((
                    gain,
                    Ranked {
                        fact,
                        by_keyword: is_keyword,
                    },
                ));
        }
    }
    let mut all: Vec<(f64, Ranked)> = by_id.into_values().collect();
    all.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.fact.valid_from.cmp(&a.1.fact.valid_from))
            .then_with(|| b.1.fact.id.cmp(&a.1.fact.id))
    });
    all.into_iter().map(|(_, r)| r).collect()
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
    use crate::store::tests_support::{gone_why, store as test_store};
    use crate::store::VectorIndex;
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
            let args =
                json!({"text": text, "category": "preference", "scope": scope, "keep_both": true});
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
        assert_eq!(gone_why(&e.store, "acme", &b).as_deref(), Some("unused"));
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
                about_you: 100,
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
        // The fact shape: id, scope, text, category, date (ISO date), pinned.
        let f = &r["facts"][0];
        assert!(f["id"].as_str().unwrap().starts_with("f_"));
        assert_eq!(f["category"], "preference");
        assert_eq!(f["date"], "2026-01-01");
        assert_eq!(f["pinned"], json!(false));
        assert_eq!(f["scope"], "personal");
        assert_eq!(f.as_object().unwrap().len(), 6);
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
        trig.run_source = "trigger:webhook".into();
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

    // ---- hybrid recall (M9) ----

    use crate::embed::testing::{config, Fake, Mode};
    use crate::embed::{embed_saved, Embedding, EmbeddingConfig};
    use crate::testkit::capture_logs;

    fn fact_at(id: &str, valid_from: &str) -> Fact {
        Fact {
            id: id.into(),
            tenant: "acme".into(),
            scope_key: "k".into(),
            scope: "personal".into(),
            user_id: None,
            agent_urn: None,
            space_id: None,
            text: id.into(),
            category: "preference".into(),
            lobe: "profile".into(),
            pinned: false,
            source: "said".into(),
            run_id: None,
            thread_id: None,
            valid_from: valid_from.into(),
            recorded: valid_from.into(),
            last_used: None,
            strength: None,
            retired_at: None,
            retired_why: None,
        }
    }

    fn order(r: &[Ranked]) -> Vec<String> {
        r.iter().map(|r| r.fact.id.clone()).collect()
    }

    impl Env {
        /// Save a fact and embed it (the broker's save path).
        fn save_vec(
            &self,
            caller: &Caller,
            emb: &Embedding<'_>,
            text: &str,
            scope: &str,
        ) -> String {
            let args =
                json!({"text": text, "category": "preference", "scope": scope, "keep_both": true});
            let a = crate::remember::remember_with(
                &self.store,
                &self.rules,
                &call(caller, &args, "r", ""),
                Some(emb),
            )
            .unwrap();
            a.split_whitespace().nth(1).unwrap().to_string()
        }
        fn hybrid(&self, caller: &Caller, emb: Option<&Embedding<'_>>, args: Value) -> Value {
            recall_with(
                &self.store,
                &self.rules,
                &RecallCall {
                    caller,
                    args: &args,
                },
                emb,
            )
            .unwrap()
        }
    }

    /// `last_used` of a fact after one run with this source and App read it.
    fn used_by(source: &str, app: &str) -> Option<String> {
        let rules = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        let e = Env { rules, ..env() };
        let id = e.save(&me(), "Reply in German", "space");
        let caller = Caller {
            run_source: source.into(),
            app_id: app.into(),
            ..me()
        };
        let query = json!({"scope": "space", "query": "German"});
        assert_eq!(ids(&e.recall(&caller, query).unwrap()), vec![id.clone()]);
        e.store.get("acme", &id).unwrap().unwrap().last_used
    }

    #[test]
    fn a_schedule_and_a_report_turn_count_as_use() {
        for source in ["", "broker:vam.schedule", "report:th_1"] {
            assert!(used_by(source, "").is_some(), "{source}");
        }
    }

    #[test]
    fn no_other_source_counts_as_use() {
        for source in [
            "broker:vam.webhook",
            "broker:vam.schedule2",
            "x-broker:vam.schedule",
            "report",
            "reports:1",
            "delegate:th_1",
            "background",
            "card",
            "colleague:u2",
        ] {
            assert_eq!(used_by(source, ""), None, "{source}");
        }
        for source in ["broker:vam.schedule", "report:th_1"] {
            assert_eq!(used_by(source, "app_1"), None, "{source} in an App");
        }
    }

    #[test]
    fn a_fact_a_schedule_reads_does_not_expire() {
        let e = env();
        let read = e.save(&me(), "Reply in German", "personal");
        let unread = e.save(&me(), "Coffee", "personal");
        let schedule = Caller {
            run_source: "broker:vam.schedule".into(),
            ..me()
        };
        for _ in 0..4 {
            e.clock.advance(Duration::days(30));
            let r = e.recall(&schedule, q("German")).unwrap();
            assert_eq!(ids(&r), vec![read.clone()]);
        }
        assert!(e.store.get("acme", &unread).unwrap().is_none());
    }

    fn q(query: &str) -> Value {
        json!({"scope": "personal", "query": query, "limit": 10})
    }

    #[test]
    fn rrf_fuses_keyword_and_vector_lists() {
        // The pure fusion: 1 / (60 + rank), summed over the lists, ranks from 1.
        let x = fact_at("x", "2025-01-01");
        let y = fact_at("y", "2025-01-01");
        let z = fact_at("z", "2025-01-01");
        let fused = fuse(vec![x.clone(), y.clone()], vec![y.clone(), z.clone()]);
        assert_eq!(order(&fused), ["y", "x", "z"]);
        assert!(fused[0].by_keyword && fused[1].by_keyword && !fused[2].by_keyword);
        // Equal scores: the newest first.
        let (old, new) = (
            fact_at("a_old", "2024-01-01"),
            fact_at("b_new", "2025-06-01"),
        );
        assert_eq!(
            order(&fuse(vec![old.clone()], vec![new.clone()])),
            ["b_new", "a_old"]
        );
        assert_eq!(order(&fuse(vec![new], vec![old])), ["b_new", "a_old"]);
        assert_eq!((RRF_K, TOP_N, MIN_COSINE), (60.0, 50, 0.30));

        // End to end: a keyword-only, a vector-only and a both-lists fact.
        let e = env();
        let (cfg, fake) = (config(64), Fake::new(64));
        let emb = Embedding::new(&cfg, &fake, Some("k"));
        let vector_only = e.save_vec(&me(), &emb, "I drive a red car to work", "personal");
        let both = e.save_vec(&me(), &emb, "automobile colour chart", "personal");
        let keyword_only = e.save_vec(
            &me(),
            &emb,
            "colour wheel zebra quokka giraffe walrus pangolin",
            "personal",
        );
        let r = e.hybrid(&me(), Some(&emb), q("automobile colour"));
        let got = ids(&r);
        assert_eq!(got.len(), 3, "{r}");
        assert_eq!(got[0], both, "in both lists: first");
        assert!(got.contains(&vector_only) && got.contains(&keyword_only));
        // Keyword alone finds the two that share a word, not the meaning-only one.
        let kw = e.recall(&me(), q("automobile colour")).unwrap();
        assert!(!ids(&kw).contains(&vector_only));
        assert_eq!(kw["more"], false);
        // The usual limit and `more` still apply.
        let r = e.hybrid(
            &me(),
            Some(&emb),
            json!({"scope": "personal", "query": "automobile colour", "limit": 2}),
        );
        assert_eq!((ids(&r).len(), r["more"].clone()), (2, json!(true)));
    }

    #[test]
    fn a_weak_vector_match_is_dropped() {
        let e = env();
        let (cfg, fake) = (config(64), Fake::new(64));
        let emb = Embedding::new(&cfg, &fake, Some("k"));
        e.save_vec(&me(), &emb, "My cat sleeps all day", "personal");
        e.save_vec(&me(), &emb, "Dinner is at seven", "personal");
        // No word in common and no shared concept: cosine under 0.30 for both.
        let r = e.hybrid(&me(), Some(&emb), q("automobile colour"));
        assert!(ids(&r).is_empty(), "{r}");
        // Just under and just over the cut, on the index directly.
        let key = Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
        .key();
        let v = |x: f32| {
            let mut v = vec![0f32; 64];
            v[0] = x;
            v[1] = (1.0 - x * x).sqrt();
            v
        };
        let f = e
            .store
            .save_fact("acme", &crate::store::tests_support::new_fact("zzz", false))
            .unwrap();
        let row = |vector: Vec<f32>| crate::store::VectorRow {
            fact_id: f.id.clone(),
            scope_key: f.scope_key.clone(),
            record_id: "r".into(),
            dims: 64,
            text_sha256: String::new(),
            at: String::new(),
            vector,
        };
        e.store.upsert("acme", &[row(v(0.29))]).unwrap();
        let q1 = v(1.0);
        let near = |q: &[f32]| {
            e.store
                .nearest("acme", &f.scope_key, "r", 64, q, 50, MIN_COSINE)
                .unwrap()
        };
        assert!(near(&q1).is_empty(), "0.29 is under the cut");
        e.store.upsert("acme", &[row(v(0.31))]).unwrap();
        assert_eq!(near(&q1).len(), 1);
        let _ = key;
    }

    #[test]
    fn vectors_of_another_scope_key_are_never_candidates() {
        let e = env();
        let (cfg, fake) = (config(64), Fake::new(64));
        let emb = Embedding::new(&cfg, &fake, Some("k"));
        let theirs = person("u2", "a1", "sp2");
        e.save_vec(&theirs, &emb, "I drive a red car to work", "personal");
        e.save_vec(&theirs, &emb, "Team drives a red car", "space");
        e.save_vec(&me(), &emb, "My cat sleeps all day", "personal");
        // Another person, another agent, another Space: nothing of theirs comes back.
        for caller in [me(), person("u1", "a2", "sp1")] {
            let r = e.hybrid(&caller, Some(&emb), q("automobile colour"));
            assert!(ids(&r).is_empty(), "{r}");
        }
        let r = e.hybrid(
            &me(),
            Some(&emb),
            json!({"scope": "space", "query": "automobile colour"}),
        );
        assert!(ids(&r).is_empty(), "{r}");
        // And they do find their own.
        assert_eq!(
            ids(&e.hybrid(&theirs, Some(&emb), q("automobile colour"))).len(),
            1
        );
        // Another tenant's file holds nothing of this one.
        let foreign = Caller {
            tenant: "other".into(),
            ..theirs.clone()
        };
        assert!(ids(&e.hybrid(&foreign, Some(&emb), q("automobile colour"))).is_empty());
    }

    #[test]
    fn the_scope_filter_runs_before_the_vector_search() {
        let e = env();
        let (cfg, fake) = (config(64), Fake::new(64));
        let emb = Embedding::new(&cfg, &fake, Some("k"));
        let theirs = person("u2", "a1", "sp2");
        // 60 other-scope facts that are all nearer to the query than mine: if the search took the
        // top 50 first and filtered after, mine would be pushed out.
        for i in 0..60 {
            e.save_vec(&theirs, &emb, &format!("automobile colour {i}"), "personal");
        }
        let mine = e.save_vec(&me(), &emb, "car quokka giraffe", "personal");
        let r = e.hybrid(&me(), Some(&emb), q("automobile colour"));
        assert_eq!(ids(&r), vec![mine.clone()], "{r}");
        // Straight on the index: 50 neighbours of the other scope never include mine, and mine
        // alone is returned for my scope key.
        let my_key = Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
        .key();
        let their_key = Scope::Personal {
            user_id: "u2".into(),
            agent_urn: "a1".into(),
        }
        .key();
        let query = Fake::new(64);
        let qv = Embedding::new(&cfg, &query, Some("k"))
            .embed(&["automobile colour".to_string()])
            .unwrap()
            .remove(0);
        let theirs_near = e
            .store
            .nearest("acme", &their_key, "mock-embed", 64, &qv, 50, 0.30)
            .unwrap();
        assert_eq!(theirs_near.len(), 50);
        assert!(theirs_near.iter().all(|(id, _)| *id != mine));
        let mine_near = e
            .store
            .nearest("acme", &my_key, "mock-embed", 64, &qv, 50, 0.30)
            .unwrap();
        assert_eq!(mine_near.len(), 1);
        assert_eq!(mine_near[0].0, mine);
    }

    fn fallbacks(e: &Env, cfg: &EmbeddingConfig) -> Vec<(&'static str, Value, String)> {
        // Facts saved before any embedder: no vectors yet.
        e.save(&me(), "Red car on the drive", "personal");
        let args = || q("red car");
        let mut out = Vec::new();
        let fake = Fake::new(64);
        // unconfigured
        let (r, log) = capture_logs(|| e.hybrid(&me(), None, args()));
        out.push(("unconfigured", r, log));
        // no key
        let emb = Embedding::new(cfg, &fake, None);
        let (r, log) = capture_logs(|| e.hybrid(&me(), Some(&emb), args()));
        out.push(("no_key", r, log));
        // a key but the scope has no vectors
        let emb = Embedding::new(cfg, &fake, Some("k"));
        let (r, log) = capture_logs(|| e.hybrid(&me(), Some(&emb), args()));
        assert_eq!(fake.request_count(), 0, "no vectors: nothing is sent");
        out.push(("no_vectors", r, log));
        // Vectors exist now (a keyed save), then the embedder fails and stalls.
        e.save_vec(&me(), &emb, "Blue bicycle in the shed", "personal");
        for (word, mode) in [("failed", Mode::Fail), ("timeout", Mode::Stall)] {
            fake.set(mode);
            let emb = Embedding::new(cfg, &fake, Some("k"));
            let (r, log) = capture_logs(|| e.hybrid(&me(), Some(&emb), args()));
            out.push((word, r, log));
        }
        out
    }

    #[test]
    fn each_fallback_answers_like_keyword_search() {
        let e = env();
        let cfg = config(64);
        let results = fallbacks(&e, &cfg);
        let keyword = e.recall(&me(), q("red car")).unwrap();
        assert_eq!(ids(&keyword).len(), 1);
        assert_eq!(results.len(), 5);
        for (word, answer, log) in results {
            assert_eq!(answer, keyword, "{word}");
            assert!(
                log.contains(&format!("fallback=\"{word}\"")),
                "{word}: {log}"
            );
        }
    }

    #[test]
    fn fallback_logs_carry_no_query_text() {
        let e = env();
        let cfg = config(64);
        let fake = Fake::new(64);
        let emb = Embedding::new(&cfg, &fake, Some("k"));
        e.save_vec(&me(), &emb, "Red car on the drive", "personal");
        let secret_query = "zanzibar quokka marmalade";
        for mode in [Mode::Ok, Mode::Fail, Mode::Stall, Mode::LeakKey] {
            fake.set(mode);
            let emb = Embedding::new(&cfg, &fake, Some("sk-key-in-log-test"));
            let (_, log) = capture_logs(|| e.hybrid(&me(), Some(&emb), q(secret_query)));
            for word in ["zanzibar", "quokka", "marmalade", "sk-key-in-log-test"] {
                assert!(!log.contains(word), "{word} leaked: {log}");
            }
        }
        let (_, log) = capture_logs(|| e.hybrid(&me(), None, q(secret_query)));
        assert!(log.contains("unconfigured") && !log.contains("zanzibar"));
    }

    #[test]
    fn a_vector_only_long_episode_is_cut_to_300_chars() {
        let e = env();
        let (cfg, fake) = (config(64), Fake::new(64));
        let emb = Embedding::new(&cfg, &fake, Some("k"));
        let long = "red car ".repeat(60);
        assert!(long.chars().count() > 300);
        let id = e.episode(&long, "2025-12-30T10:00:00Z");
        let scope = mine_scope();
        embed_saved(&e.store, "acme", &scope, &emb, &id, &long);
        // The query has no word of the episode: only the vectors find it.
        let r = e.hybrid(&me(), Some(&emb), q("automobile colour"));
        let fact = &r["facts"][0];
        assert_eq!(fact["id"], json!(id));
        assert_eq!(fact["category"], "episode");
        let text = fact["text"].as_str().unwrap();
        let want: String = long.chars().take(300).chain(std::iter::once('…')).collect();
        assert_eq!(text, want);
        // A keyword match on the same episode is the snippet, at most 300 chars.
        let r = e.hybrid(&me(), Some(&emb), q("red car"));
        let text = r["facts"][0]["text"].as_str().unwrap();
        assert!(text.chars().count() <= 300, "{}", text.chars().count());
        // A short episode is whole either way.
        let short = e.episode("My red car is a Fiat", "2025-12-31T10:00:00Z");
        embed_saved(
            &e.store,
            "acme",
            &scope,
            &emb,
            &short,
            "My red car is a Fiat",
        );
        let r = e.hybrid(&me(), Some(&emb), q("automobile colour"));
        let got = r["facts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == json!(short))
            .unwrap();
        assert_eq!(got["text"], "My red car is a Fiat");
        // Space memory never holds episodes, vectors or not.
        let r = e.hybrid(
            &me(),
            Some(&emb),
            json!({"scope": "space", "query": "automobile colour"}),
        );
        assert!(ids(&r).is_empty());
    }

    fn scopes_of(v: &Value) -> Vec<(String, String)> {
        v["facts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let s = |k: &str| f[k].as_str().unwrap().to_string();
                (s("id"), s("scope"))
            })
            .collect()
    }

    fn personal_query(word: &str) -> Value {
        json!({"scope": "personal", "query": word})
    }

    #[test]
    fn personal_reads_both_lists_in_one_ranking() {
        let e = env();
        let shared = e.save(&me(), "German for the reports", "about_you");
        e.clock.advance(Duration::hours(1));
        let own = e.save(
            &me(),
            "German at lunch with the whole team of the office",
            "personal",
        );
        e.clock.advance(Duration::hours(1));
        let best = e.save(&me(), "German German German", "about_you");
        let r = e.recall(&me(), personal_query("German")).unwrap();
        // By how well they match, not one list after the other.
        assert_eq!(ids(&r), [best.clone(), shared.clone(), own.clone()]);
        // Another agent of the person reads About you, and not this agent's own facts.
        let r = e
            .recall(&person("u1", "a2", "sp1"), personal_query("German"))
            .unwrap();
        assert_eq!(ids(&r), [best, shared]);
    }

    #[test]
    fn each_fact_names_its_scope() {
        let e = env();
        let own = e.save(&me(), "German at lunch", "personal");
        let shared = e.save(&me(), "German for reports", "about_you");
        let team = e.save(&me(), "German on Mondays", "space");
        let ep = e.episode("Speak German to me", "2025-12-30T00:00:00Z");
        let got = scopes_of(&e.recall(&me(), personal_query("German")).unwrap());
        for (id, scope) in [(own, "personal"), (shared, "about_you"), (ep, "personal")] {
            assert!(got.contains(&(id, scope.to_string())), "{got:?}");
        }
        assert_eq!(got.len(), 3);
        let r = e
            .recall(&me(), json!({"scope": "space", "query": "German"}))
            .unwrap();
        assert_eq!(scopes_of(&r), [(team, "space".to_string())]);
    }

    #[test]
    fn another_agents_facts_and_messages_stay_out() {
        let e = env();
        e.save(&me(), "German at lunch", "personal");
        e.episode("Speak German to me", "2025-12-30T00:00:00Z");
        e.save(&person("u2", "a1", "sp1"), "German for u2", "about_you");
        for other in [person("u1", "a2", "sp1"), person("u3", "a1", "sp1")] {
            let r = e.recall(&other, personal_query("German")).unwrap();
            assert!(ids(&r).is_empty(), "{r}");
        }
        let r = e.recall(&me(), personal_query("u2")).unwrap();
        assert!(ids(&r).is_empty(), "{r}");
    }

    #[test]
    fn answers_with_scopes_fit_4_kb() {
        let e = env();
        for i in 0..10 {
            let text = format!("alpha {i} {}", "é".repeat(280));
            let scope = if i % 2 == 0 { "personal" } else { "about_you" };
            e.save(&me(), &text, scope);
        }
        let args = json!({"scope": "personal", "query": "alpha", "limit": 10});
        let r = e.recall(&me(), args).unwrap();
        assert!(r.to_string().len() <= MAX_ANSWER_BYTES);
        assert_eq!(r["more"], true);
        let got = scopes_of(&r);
        assert!(got.len() > 3, "{got:?}");
        assert!(got.iter().any(|(_, s)| s == "about_you"));
    }

    #[test]
    fn about_you_is_no_recall_scope() {
        let e = env();
        e.save(&me(), "Reply in German", "about_you");
        for scope in ["about_you", " about_you "] {
            let err = e
                .recall(&me(), json!({"scope": scope, "query": "German"}))
                .unwrap_err();
            assert!(err.message.starts_with("memory_bad_request:"), "{err:?}");
        }
    }

    #[test]
    fn about_you_off_is_not_read() {
        let mut e = env();
        e.save(&me(), "Reply in German", "about_you");
        let own = e.save(&me(), "German at lunch", "personal");
        e.rules.max_facts.about_you = 0;
        let r = e.recall(&me(), personal_query("German")).unwrap();
        assert_eq!(ids(&r), [own]);
    }

    #[test]
    fn meaning_works_when_one_list_has_no_vectors() {
        use crate::embed::testing::{config, Fake};
        let e = env();
        let (cfg, fake) = (config(64), Fake::new(64));
        let model = Embedding::new(&cfg, &fake, Some("k"));
        // Saved with no model: About you has no vector. The agent's own fact gets one.
        let shared = e.save(&me(), "I drive a car", "about_you");
        let args = json!({"text": "Lunch is at noon", "category": "preference",
            "scope": "personal"});
        let saved = crate::remember::remember_with(
            &e.store,
            &e.rules,
            &call(&me(), &args, "r", ""),
            Some(&model),
        )
        .unwrap();
        let own = saved.split_whitespace().nth(1).unwrap().to_string();
        let ask = |query: &str| {
            let args = json!({"scope": "personal", "query": query});
            let call = RecallCall {
                caller: &me(),
                args: &args,
            };
            recall_with(&e.store, &e.rules, &call, Some(&model)).unwrap()
        };
        // The first read embeds what is pending in both lists, under each fact's own key.
        ask("lunch");
        for id in [&own, &shared] {
            assert_eq!(e.store.vector_count("acme", id), 1, "{id}");
        }
        // And by meaning alone: the words don't say that an automobile is a car.
        assert!(ids(&ask("automobile")).contains(&shared));
        // With vectors in one list only, meaning still works.
        e.store
            .with_conn("acme", |c| {
                c.execute("DELETE FROM fact_vectors WHERE fact_id = ?1", [&own])?;
                Ok(())
            })
            .unwrap();
        assert!(ids(&ask("automobile")).contains(&shared));
    }
}
