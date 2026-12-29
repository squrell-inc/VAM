use super::testing::{config, stub, Fake, Mode};
use super::*;
use crate::rules::Rules;
use crate::store::tests_support::store as test_store;
use crate::testkit::{call, capture_logs, person};
use serde_json::json;

const KEY: &str = "sk-embed-SECRET-0123456789";

fn texts(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[test]
fn mock_is_deterministic_and_offline() {
    let m = MockEmbedder::new(64);
    let t = texts(&[
        "I drive a red car to work",
        "automobile colour",
        "My cat sleeps",
    ]);
    let a = m.embed(Some("any"), &t, TIMEOUT).unwrap();
    let b = m.embed(Some("other key"), &t, TIMEOUT).unwrap();
    assert_eq!(a.vectors, b.vectors, "the key's value is ignored");
    assert_eq!(a.tokens, 7 + 2 + 3, "tokens are words");
    // Same concept, different words: close. Unrelated: far.
    let cfg = config(64);
    let fake = Fake::new(64);
    let e = Embedding::new(&cfg, &fake, Some("k"));
    let v = e.embed(&t).unwrap();
    assert!(cosine(&v[0], &v[1]) >= 0.30, "{}", cosine(&v[0], &v[1]));
    assert!(cosine(&v[0], &v[2]) < 0.30, "{}", cosine(&v[0], &v[2]));
    // It needs a key present, and sends nothing without one.
    let err = m.embed(None, &t, TIMEOUT).unwrap_err();
    assert_eq!((err.reason, err.sent), (Reason::NoKey, false));
    let err = m.embed(Some(""), &t, TIMEOUT).unwrap_err();
    assert_eq!(err.reason, Reason::NoKey);
    // No content word still gives a finite non-zero vector.
    let v = m
        .embed(Some("k"), &texts(&["!!!"]), TIMEOUT)
        .unwrap()
        .vectors;
    assert!(v[0].iter().any(|x| *x != 0.0));
    // The mock provider makes no network embedder.
    assert!(cfg.provider.url.is_none());
}

#[test]
fn request_shape_is_openai_compatible() {
    let body = json!({
        "data": [
            {"index": 1, "embedding": [0.0, 3.0, 4.0]},
            {"index": 0, "embedding": [3.0, 0.0, 4.0]},
        ],
        "usage": {"prompt_tokens": 11, "total_tokens": 11}
    })
    .to_string();
    let (url, seen) = stub(200, Some(body));
    let embedder = OpenAiEmbedder::new(&url, "text-embedding-3-small", TIMEOUT).unwrap();
    let cfg = EmbeddingConfig {
        dims: 3,
        ..config(3)
    };
    let e = Embedding::new(&cfg, &embedder, Some(KEY));
    let v = e.embed(&texts(&["first", "second"])).unwrap();
    let seen = seen.join().unwrap();
    assert_eq!(seen.request_line, "POST /v1/embeddings HTTP/1.1");
    let header = |name: &str| {
        seen.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(header("authorization").unwrap(), format!("Bearer {KEY}"));
    assert!(header("content-type")
        .unwrap()
        .starts_with("application/json"));
    // Exactly the model and the texts: nothing else leaves (MEB-R15).
    assert_eq!(
        seen.body,
        json!({"model": "text-embedding-3-small", "input": ["first", "second"]})
    );
    // Sorted by index, L2-normalised.
    assert_eq!(v[0], vec![0.6, 0.0, 0.8]);
    assert_eq!(v[1], vec![0.0, 0.6, 0.8]);
    assert_eq!(e.usage(), vec![11]);
}

#[test]
fn wrong_count_or_dims_is_a_failure() {
    let cfg = config(64);
    let fake = Fake::new(64);
    let t = texts(&["one", "two"]);
    for mode in [Mode::WrongCount, Mode::WrongDims] {
        fake.set(mode);
        let e = Embedding::new(&cfg, &fake, Some(KEY));
        assert_eq!(e.embed(&t).unwrap_err(), Reason::Failed);
        // A request was sent and failed: one entry, 0 tokens.
        assert_eq!(e.usage(), vec![0]);
    }
    // The same through a real HTTP answer: one vector for two inputs.
    let body = json!({"data": [{"index": 0, "embedding": [1.0, 0.0, 0.0]}],
                      "usage": {"prompt_tokens": 5}})
    .to_string();
    let (url, seen) = stub(200, Some(body));
    let embedder = OpenAiEmbedder::new(&url, "m", TIMEOUT).unwrap();
    let cfg3 = EmbeddingConfig {
        dims: 3,
        ..config(3)
    };
    let e = Embedding::new(&cfg3, &embedder, Some(KEY));
    assert_eq!(e.embed(&t).unwrap_err(), Reason::Failed);
    assert_eq!(e.usage(), vec![0]);
    seen.join().unwrap();
    // A zero vector cannot be normalised: a failure too.
    assert!(finish(vec![vec![0.0, 0.0]], 1, 2).is_none());
    assert!(finish(vec![vec![f32::NAN, 1.0]], 1, 2).is_none());
    assert!(finish(vec![vec![1.0, 1.0]], 1, 2).is_some());
}

#[test]
fn a_slow_provider_times_out_at_two_seconds() {
    assert_eq!(TIMEOUT, Duration::from_secs(2));
    // A provider that takes the request and never answers; the test waits 300 ms, not 2 s.
    let (url, seen) = stub(200, None);
    let embedder = OpenAiEmbedder::new(&url, "m", Duration::from_millis(300)).unwrap();
    let cfg = config(3);
    let e = Embedding::new(&cfg, &embedder, Some(KEY));
    let started = std::time::Instant::now();
    assert_eq!(e.embed(&texts(&["x"])).unwrap_err(), Reason::Timeout);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(e.usage(), vec![0], "it was sent");
    seen.join().unwrap();
    // The stalling fake is a timeout as well.
    let fake = Fake::new(64);
    fake.set(Mode::Stall);
    let cfg = config(64);
    let e = Embedding::new(&cfg, &fake, Some(KEY));
    assert_eq!(e.embed(&texts(&["x"])).unwrap_err(), Reason::Timeout);
}

#[test]
fn provider_errors_are_redacted() {
    // A provider that echoes the key in a 401 body: the body is never read into an error.
    let (url, seen) = stub(401, Some(format!(r#"{{"error":"bad key {KEY}"}}"#)));
    let embedder = OpenAiEmbedder::new(&url, "m", TIMEOUT).unwrap();
    let fail = embedder
        .embed(Some(KEY), &texts(&["x"]), TIMEOUT)
        .unwrap_err();
    seen.join().unwrap();
    assert!(fail.sent);
    assert!(!fail.to_string().contains(KEY), "{fail}");
    assert!(!format!("{fail:?}").contains(KEY));
    // Whatever text an embedder hands to the one constructor is redacted.
    let fail = EmbedFail::new(Reason::Failed, true, Some(KEY), &format!("x {KEY} y {KEY}"));
    assert_eq!(fail.detail(), "x [redacted] y [redacted]");
    assert_eq!(redact(None, "plain"), "plain");
    assert!(redact(Some(KEY), &"z".repeat(1000)).chars().count() <= 200);
    // A connection error (nothing listens) names no key either.
    let embedder = OpenAiEmbedder::new("http://127.0.0.1:1/v1/embeddings", "m", TIMEOUT).unwrap();
    let fail = embedder
        .embed(Some(KEY), &texts(&["x"]), TIMEOUT)
        .unwrap_err();
    assert!(!fail.to_string().contains(KEY));
    assert_eq!(fail.reason, Reason::Failed);
}

#[test]
fn the_key_is_never_stored_or_logged() {
    let d = tempfile::tempdir().unwrap();
    let (store, _) = test_store(d.path());
    let cfg = config(64);
    let fake = Fake::new(64);
    let rules = Rules::default();
    let me = person("u1", "a1", "sp1");
    let (_, log) = capture_logs(|| {
        for (mode, text) in [
            (Mode::Ok, "I drive a red car"),
            (Mode::LeakKey, "I like green tea"),
            (Mode::Fail, "I read on trains"),
        ] {
            fake.set(mode);
            let e = Embedding::new(&cfg, &fake, Some(KEY));
            assert!(!format!("{e:?}").contains(KEY));
            let args = json!({"text": text, "category": "preference", "scope": "personal"});
            crate::remember::remember_with(&store, &rules, &call(&me, &args, "r1", ""), Some(&e))
                .unwrap();
            let q = json!({"scope": "personal", "query": "automobile colour"});
            crate::recall::recall_with(
                &store,
                &rules,
                &crate::recall::RecallCall {
                    caller: &me,
                    args: &q,
                },
                Some(&e),
            )
            .unwrap();
        }
    });
    assert!(log.contains("memory embedding failed"), "{log}");
    assert!(!log.contains(KEY), "the key was logged: {log}");
    // No file in the state dir holds it (database, journal, lock).
    let mut stack = vec![d.path().to_path_buf()];
    while let Some(p) = stack.pop() {
        for entry in std::fs::read_dir(&p).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                assert!(
                    !bytes.windows(KEY.len()).any(|w| w == KEY.as_bytes()),
                    "{} holds the key",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn only_text_leaves_the_broker() {
    let d = tempfile::tempdir().unwrap();
    let (store, _) = test_store(d.path());
    let cfg = config(64);
    let fake = Fake::new(64);
    let rules = Rules::default();
    let me = person("u1", "a1", "sp1");
    let e = Embedding::new(&cfg, &fake, Some(KEY));
    let args = json!({"text": "I drive a red car", "category": "preference", "scope": "personal"});
    crate::remember::remember_with(&store, &rules, &call(&me, &args, "r1", ""), Some(&e)).unwrap();
    let q = json!({"scope": "personal", "query": "automobile colour"});
    crate::recall::recall_with(
        &store,
        &rules,
        &crate::recall::RecallCall {
            caller: &me,
            args: &q,
        },
        Some(&e),
    )
    .unwrap();
    // Every request is plain texts: the saved text, then the query. No id, scope key, category,
    // user, agent, space, run or date went with them.
    let sent: Vec<Vec<String>> = fake.requests.lock().unwrap().clone();
    assert_eq!(
        sent,
        vec![texts(&["I drive a red car"]), texts(&["automobile colour"])]
    );
    for word in [
        "f_",
        "personal:",
        "preference",
        "u1",
        "a1",
        "sp1",
        "r1",
        "2026",
    ] {
        assert!(
            !sent.iter().flatten().any(|t| t.contains(word)),
            "{word} was sent"
        );
    }
}

/// Save `n` facts of `me` with no embedder (as before M9 or during an outage).
fn save_plain(store: &Store, rules: &Rules, me: &crate::gate::Caller, n: usize, tag: &str) {
    for i in 0..n {
        let args = json!({"text": format!("{tag} fact number {i}"), "category": "preference", "scope": "personal", "keep_both": true});
        crate::remember::remember(store, rules, &call(me, &args, "r0", "")).unwrap();
    }
}

fn save_keyed(
    store: &Store,
    rules: &Rules,
    me: &crate::gate::Caller,
    e: &Embedding<'_>,
    text: &str,
) {
    let args =
        json!({"text": text, "category": "preference", "scope": "personal", "keep_both": true});
    crate::remember::remember_with(store, rules, &call(me, &args, "r1", ""), Some(e)).unwrap();
}

#[test]
fn pending_texts_ride_along_up_to_32() {
    let d = tempfile::tempdir().unwrap();
    let (store, _) = test_store(d.path());
    let (cfg, fake, rules) = (config(64), Fake::new(64), Rules::default());
    let me = person("u1", "a1", "sp1");
    save_plain(&store, &rules, &me, 40, "old");
    let e = Embedding::new(&cfg, &fake, Some(KEY));
    save_keyed(&store, &rules, &me, &e, "brand new text");
    {
        let reqs = fake.requests.lock().unwrap();
        assert_eq!(reqs.len(), 1, "one request per call");
        assert_eq!(reqs[0].len(), 1 + 32);
        assert_eq!(reqs[0][0], "brand new text");
        // Oldest first.
        assert_eq!(reqs[0][1], "old fact number 0");
        assert_eq!(reqs[0][32], "old fact number 31");
    }
    save_keyed(&store, &rules, &me, &e, "another new text");
    let reqs = fake.requests.lock().unwrap();
    assert_eq!(reqs[1].len(), 1 + 8, "the 8 left over ride along");
    assert_eq!(reqs[1][1], "old fact number 32");
    drop(reqs);
    save_keyed(&store, &rules, &me, &e, "third new text");
    assert_eq!(fake.requests.lock().unwrap()[2], texts(&["third new text"]));
    // Without a key nothing is sent and the texts stay as they were.
    let keyless = Embedding::new(&cfg, &fake, None);
    save_keyed(&store, &rules, &me, &keyless, "no key here");
    assert_eq!(fake.request_count(), 3);
}

#[test]
fn backfill_stays_in_the_callers_scope_key() {
    let d = tempfile::tempdir().unwrap();
    let (store, _) = test_store(d.path());
    let (cfg, fake, rules) = (config(64), Fake::new(64), Rules::default());
    let (me, other) = (person("u1", "a1", "sp1"), person("u2", "a1", "sp1"));
    save_plain(&store, &rules, &me, 2, "mine");
    save_plain(&store, &rules, &other, 3, "theirs");
    let space = json!({"text": "space fact", "category": "preference", "scope": "space"});
    crate::remember::remember(&store, &rules, &call(&other, &space, "r0", "")).unwrap();
    let e = Embedding::new(&cfg, &fake, Some(KEY));
    save_keyed(&store, &rules, &me, &e, "my new text");
    let sent = fake.requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].len(), 3);
    assert!(sent[0]
        .iter()
        .all(|t| !t.contains("theirs") && t != "space fact"));
    // The other person's texts are still pending, untouched.
    let theirs = crate::store::Scope::Personal {
        user_id: "u2".into(),
        agent_urn: "a1".into(),
    };
    let still = store
        .pending("acme", &theirs.key(), &cfg.record_id, cfg.dims, 10)
        .unwrap();
    assert_eq!(still.len(), 3);
}

#[test]
fn a_call_can_shorten_the_timeout() {
    let (url, seen) = stub(200, None);
    let embedder = OpenAiEmbedder::new(&url, "m", TIMEOUT).unwrap();
    let started = std::time::Instant::now();
    let fail = embedder
        .embed(Some(KEY), &texts(&["x"]), Duration::from_millis(100))
        .unwrap_err();
    assert_eq!(fail.reason, Reason::Timeout);
    assert!(started.elapsed() < Duration::from_secs(1));
    seen.join().unwrap();
}
