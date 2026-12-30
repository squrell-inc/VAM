//! The `ingest` tool (MEI-R7 to MEI-R13): keep the person's own message as an episode. Host-only:
//! the manifest label hides it from the model, so only vamd calls it, at the end of a person's run.
//!
//! Order of every call, each refusal before any write and no idempotency key recorded on one: the
//! locked gate (here, not in `gate.rs`: no rules file loosens it), the `episode_memory` switch,
//! the mark of a run in which the person had something forgotten (ME-R110), the arguments, the
//! mark of a deleted list (ME-R516: a message sent up to that time, by `said_at` to the second),
//! the length, the secret check, the idempotency replay, the episode cap, then the write. The scope is always the caller's personal one; there is no scope argument. The text and
//! `said_at` are never logged. The caller serialises calls, so the cap check and the write after
//! it cannot interleave with another call.

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use crate::embed::{self, Embedding};
use crate::error::ToolError;
use crate::gate::{self, Caller, ScopeKind};
use crate::rules::Rules;
use crate::store::{valid_tenant, Asker, Store, EPISODE_CAP};

/// An episode is at most this many characters, trimmed (MEI-R10). Locked.
pub const MAX_EPISODE_CHARS: usize = 4000;
/// `said_at` may be at most this far ahead of the broker's clock (MEI-R10).
const MAX_SKEW_MINUTES: i64 = 5;

/// One `ingest` Invoke: the host-stamped caller, vamd's arguments `{text, said_at}`, the request's
/// run id and idempotency key (empty when none).
pub struct IngestCall<'a> {
    pub caller: &'a Caller,
    pub args: &'a Value,
    pub run_id: &'a str,
    pub idempotency_key: &'a str,
}

/// MEI-R7: the checks that need no arguments. A person must be present, and there must be a
/// personal scope to keep the message in.
fn locked_gate(caller: &Caller) -> Result<(), ToolError> {
    if !caller.run_source.is_empty() {
        return Err(ToolError::scope_refused(
            "no person is present in this run (locked rule)",
        ));
    }
    if !caller.app_id.is_empty() {
        return Err(ToolError::scope_refused(
            "episodes are not kept in a shared app (locked rule)",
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

/// MEI-R10: `text` (trimmed, not empty) and `said_at` (RFC 3339, not past `now` plus 5 minutes).
/// Unknown keys are ignored.
fn parse(args: &Value, now: DateTime<Utc>) -> Result<(String, DateTime<Utc>), ToolError> {
    if !args.is_object() {
        return Err(ToolError::bad_request("the arguments must be an object"));
    }
    let text = match args.get("text") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Null) | None => return Err(ToolError::bad_request("`text` is missing")),
        Some(_) => return Err(ToolError::bad_request("`text` must be a string")),
    };
    if text.is_empty() {
        return Err(ToolError::bad_request("`text` is empty"));
    }
    let said_at = match args.get("said_at") {
        Some(Value::String(s)) => DateTime::parse_from_rfc3339(s.trim())
            .map_err(|_| ToolError::bad_request("`said_at` is not an RFC 3339 time"))?
            .with_timezone(&Utc),
        Some(Value::Null) | None => return Err(ToolError::bad_request("`said_at` is missing")),
        Some(_) => return Err(ToolError::bad_request("`said_at` must be a string")),
    };
    if said_at > now + Duration::minutes(MAX_SKEW_MINUTES) {
        return Err(ToolError::bad_request("`said_at` is in the future"));
    }
    Ok((text, said_at))
}

/// Run one `ingest` call with no embedder. `Ok` is the answer text `Ingested f_<ULID>`.
pub fn ingest(store: &Store, rules: &Rules, call: &IngestCall<'_>) -> Result<String, ToolError> {
    ingest_with(store, rules, call, None)
}

/// Run one `ingest` call; a new episode is embedded after it commits (MEB-R8, MEB-R9).
pub fn ingest_with(
    store: &Store,
    rules: &Rules,
    call: &IngestCall<'_>,
    embedding: Option<&Embedding<'_>>,
) -> Result<String, ToolError> {
    let caller = call.caller;
    locked_gate(caller)?;
    if !rules.episode_memory {
        return Err(ToolError::refused("episode memory is off (rules file)"));
    }
    let asker = Asker {
        user: &caller.user,
        run: call.run_id,
    };
    store.finish_removals(&caller.tenant)?;
    if store.keeps_no_message(&caller.tenant, asker)? {
        return Err(ToolError::refused(
            "something was forgotten, so the messages of this run are not kept (locked rule)",
        ));
    }
    let (text, said_at) = parse(call.args, store.clock().now())?;
    // The ids come from the stamp alone, and the scope is always personal.
    let tenant = caller.tenant.as_str();
    let scope = gate::scope_for(caller, ScopeKind::Personal)?;
    if store.deleted_since(tenant, &scope, said_at)? {
        return Err(ToolError::refused(
            "this list was deleted after the message was sent",
        ));
    }
    if text.chars().count() > MAX_EPISODE_CHARS {
        return Err(ToolError::refused(&format!(
            "episode over {MAX_EPISODE_CHARS} chars (locked)"
        )));
    }
    gate::refuse_secret_in_words(&text)?;
    let key = (!call.idempotency_key.is_empty()).then_some(call.idempotency_key);
    if let Some(k) = key {
        if let Some(done) = store.idempotent_result(tenant, &scope.key(), k)? {
            return Ok(done);
        }
    }
    if store.count_live_episodes(tenant, &scope)? >= EPISODE_CAP {
        return Err(ToolError::full(&format!(
            "{EPISODE_CAP} episodes (locked until M10)"
        )));
    }
    let id = store.insert_episode(
        tenant,
        &scope,
        &text,
        said_at,
        (!call.run_id.is_empty()).then_some(call.run_id),
        (!caller.thread.is_empty()).then_some(caller.thread.as_str()),
        key,
    )?;
    if let Some(e) = embedding {
        embed::embed_saved(store, tenant, &scope, e, &id, &text);
    }
    Ok(format!("Ingested {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{Clock, TestClock};
    use crate::erase::{erase, EraseCall};
    use crate::remember::{remember, RememberCall};
    use crate::store::tests_support::store as test_store;
    use crate::store::Scope;
    use crate::testkit::person;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    struct Env {
        _dir: tempfile::TempDir,
        store: Store,
        rules: Rules,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = test_store(dir.path());
        Env {
            _dir: dir,
            store,
            rules: Rules::default(),
        }
    }

    fn me() -> Caller {
        person("u1", "a1", "sp1")
    }

    fn mine() -> Scope {
        Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
    }

    fn args(text: &str) -> Value {
        json!({"text": text, "said_at": "2025-12-31T23:00:00Z"})
    }

    impl Env {
        fn ingest_as(
            &self,
            caller: &Caller,
            args: Value,
            run: &str,
            key: &str,
        ) -> Result<String, ToolError> {
            ingest(
                &self.store,
                &self.rules,
                &IngestCall {
                    caller,
                    args: &args,
                    run_id: run,
                    idempotency_key: key,
                },
            )
        }
        fn ingest(&self, text: &str) -> Result<String, ToolError> {
            self.ingest_as(&me(), args(text), "run1", "")
        }
        fn events(&self) -> usize {
            self.store.events("acme").unwrap().len()
        }
        fn rows(&self, table: &str) -> i64 {
            self.store
                .with_conn("acme", |c| {
                    Ok(c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
                })
                .unwrap()
        }
    }

    fn id_of(answer: &str) -> String {
        answer.strip_prefix("Ingested ").unwrap().to_string()
    }

    fn starts(e: &ToolError, prefix: &str) {
        assert!(e.message.starts_with(prefix), "{e:?}");
    }

    #[test]
    fn a_password_in_plain_words_is_refused() {
        let env = env();
        let cfg = crate::embed::testing::config(64);
        let fake = crate::embed::testing::Fake::new(64);
        let embedding = Embedding::new(&cfg, &fake, Some("k"));
        let text = "my password is hunter2";
        let e = ingest_with(
            &env.store,
            &env.rules,
            &IngestCall {
                caller: &me(),
                args: &args(text),
                run_id: "run1",
                idempotency_key: "",
            },
            Some(&embedding),
        )
        .unwrap_err();
        assert!(e.message.starts_with("memory_refused:"), "{e:?}");
        assert!(env.store.events("acme").unwrap().is_empty());
        assert_eq!(fake.request_count(), 0);
        // `remember` keeps its own check: the same words still save.
        let save = json!({"text": text, "category": "preference", "scope": "personal"});
        remember(
            &env.store,
            &env.rules,
            &RememberCall {
                caller: &me(),
                args: &save,
                run_id: "run1",
                idempotency_key: "",
            },
        )
        .unwrap();
    }

    #[test]
    fn no_ingest_with_no_person_present() {
        let e = env();
        for source in ["broker:vam.schedule", "delegate:run1", "report:run2"] {
            let mut c = me();
            c.run_source = source.into();
            let err = e.ingest_as(&c, args("hello"), "run1", "").unwrap_err();
            starts(&err, "memory_scope_refused:");
        }
        assert_eq!(e.events(), 0);
        assert!(e.ingest("hello").unwrap().starts_with("Ingested f_"));
    }

    #[test]
    fn no_ingest_in_a_shared_app() {
        // No rules file loosens it: shared_app_memory true changes nothing.
        for shared_app_memory in [false, true] {
            let e = Env {
                rules: Rules {
                    shared_app_memory,
                    ..Rules::default()
                },
                ..env()
            };
            let mut c = me();
            c.app_id = "app1".into();
            let err = e.ingest_as(&c, args("hello"), "run1", "").unwrap_err();
            starts(&err, "memory_scope_refused:");
            assert_eq!(e.events(), 0);
            assert_eq!(e.rows("fact_texts"), 0);
        }
    }

    #[test]
    fn missing_ids_are_refused() {
        let e = env();
        let mut no_tenant = me();
        no_tenant.tenant = String::new();
        let mut bad_tenant = me();
        bad_tenant.tenant = "../evil".into();
        for c in [
            no_tenant,
            bad_tenant,
            person("", "a1", "sp1"),
            person("u1", "", "sp1"),
            Caller::default(),
        ] {
            let err = e.ingest_as(&c, args("hello"), "run1", "").unwrap_err();
            starts(&err, "memory_scope_refused:");
        }
        assert_eq!(e.events(), 0);
        // A Space alone is not a personal scope.
        let only_space = person("", "", "sp1");
        assert!(e.ingest_as(&only_space, args("hello"), "run1", "").is_err());
    }

    #[test]
    fn ids_come_from_the_caller_only() {
        let e = env();
        let mut a = args("hello from u1");
        a["user_id"] = json!("u2");
        a["agent_urn"] = json!("a2");
        a["tenant_id"] = json!("other");
        a["space_id"] = json!("sp9");
        a["scope"] = json!("space");
        let id = id_of(&e.ingest_as(&me(), a, "run1", "").unwrap());
        let f = e.store.get("acme", &id).unwrap().unwrap();
        assert_eq!(f.scope, "personal");
        assert_eq!(
            (f.user_id.as_deref(), f.agent_urn.as_deref(), f.space_id),
            (Some("u1"), Some("a1"), None)
        );
        assert_eq!(f.tenant, "acme");
        assert_eq!(f.scope_key, mine().key());
        // Another person finds none of it.
        let other = Scope::Personal {
            user_id: "u2".into(),
            agent_urn: "a2".into(),
        };
        assert!(e
            .store
            .search("acme", &other, "hello", 5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn episode_memory_off_refuses() {
        let e = Env {
            rules: Rules {
                episode_memory: false,
                ..Rules::default()
            },
            ..env()
        };
        let err = e.ingest("hello").unwrap_err();
        assert_eq!(
            err.message,
            "memory_refused: episode memory is off (rules file)"
        );
        assert_eq!(
            (e.events(), e.rows("fact_texts"), e.rows("facts")),
            (0, 0, 0)
        );
    }

    #[test]
    fn secret_shaped_text_is_refused_whole() {
        let e = env();
        for text in [
            "Zanzibar deploy key sk-live1234567890abcdefghij",
            "key=sk-live1234567890abcdefghij please",
            "token ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        ] {
            let err = e.ingest(text).unwrap_err();
            assert_eq!(err.message, "memory_refused: no secrets (locked rule)");
        }
        // Nothing, not even a redacted copy.
        assert_eq!(
            (e.events(), e.rows("fact_texts"), e.rows("facts_fts")),
            (0, 0, 0)
        );
        // Ordinary text with a short `sk-` word is kept.
        assert!(e.ingest("I like the sk-8 shoes").is_ok());
    }

    #[test]
    fn bad_arguments_are_refused() {
        let e = env();
        let bad = [
            json!("text"),
            json!({}),
            json!({"said_at": "2025-12-31T23:00:00Z"}),
            json!({"text": 5, "said_at": "2025-12-31T23:00:00Z"}),
            json!({"text": null, "said_at": "2025-12-31T23:00:00Z"}),
            json!({"text": "   \n ", "said_at": "2025-12-31T23:00:00Z"}),
            json!({"text": "hi"}),
            json!({"text": "hi", "said_at": 5}),
            json!({"text": "hi", "said_at": "yesterday"}),
            json!({"text": "hi", "said_at": "2025-12-31"}),
        ];
        for a in bad {
            let err = e.ingest_as(&me(), a.clone(), "run1", "").unwrap_err();
            starts(&err, "memory_bad_request:");
        }
        assert_eq!(e.events(), 0);
        // Unknown keys are ignored; the text is stored trimmed.
        let mut a = args("  padded  ");
        a["extra"] = json!(1);
        let id = id_of(&e.ingest_as(&me(), a, "run1", "").unwrap());
        assert_eq!(e.store.get("acme", &id).unwrap().unwrap().text, "padded");
    }

    #[test]
    fn text_over_4000_chars_is_refused() {
        let e = env();
        // Chars, not bytes, and trimmed: 4000 two-byte chars with padding is kept.
        let ok = format!("  {}  ", "é".repeat(4000));
        assert!(e.ingest(&ok).is_ok());
        let over = "é".repeat(4001);
        let err = e.ingest(&over).unwrap_err();
        assert_eq!(
            err.message,
            "memory_refused: episode over 4000 chars (locked)"
        );
        assert_eq!(e.rows("fact_texts"), 1);
    }

    #[test]
    fn a_future_said_at_is_refused() {
        let e = env();
        let at = |s: &str| json!({"text": "hello", "said_at": s});
        // Up to 5 minutes ahead of the broker's clock is fine (clock skew), past that is not.
        assert!(e
            .ingest_as(&me(), at("2026-01-01T00:05:00Z"), "r", "")
            .is_ok());
        let err = e
            .ingest_as(&me(), at("2026-01-01T00:05:01Z"), "r", "")
            .unwrap_err();
        starts(&err, "memory_bad_request:");
        // An offset is read as the instant it names.
        let err = e
            .ingest_as(&me(), at("2026-01-01T03:00:00+02:00"), "r", "")
            .unwrap_err();
        starts(&err, "memory_bad_request:");
        assert_eq!(e.rows("facts"), 1);
    }

    #[test]
    fn an_episode_is_one_event_one_text_row_one_fact() {
        let e = env();
        let id = id_of(
            &e.ingest_as(&me(), args("My sister Mia paints"), "run7", "")
                .unwrap(),
        );
        assert_eq!(
            (
                e.events(),
                e.rows("fact_texts"),
                e.rows("facts"),
                e.rows("facts_fts")
            ),
            (1, 1, 1, 1)
        );
        let f = e.store.get("acme", &id).unwrap().unwrap();
        assert!(id.starts_with("f_"));
        assert_eq!(
            (
                f.scope.as_str(),
                f.category.as_str(),
                f.lobe.as_str(),
                f.source.as_str()
            ),
            ("personal", "episode", "episode", "said")
        );
        assert!(!f.pinned);
        assert_eq!(f.text, "My sister Mia paints");
        assert_eq!(f.run_id.as_deref(), Some("run7"));
        assert_eq!(f.thread_id.as_deref(), Some("th1"));
        assert_eq!(e.store.search("acme", &mine(), "Mia", 5).unwrap()[0].id, id);
        let ev = &e.store.events("acme").unwrap()[0];
        assert_eq!(
            (ev.kind.as_str(), ev.fact_id.as_str()),
            ("added", id.as_str())
        );
        // No run or thread: both stay empty rather than empty strings.
        let mut c = me();
        c.thread = String::new();
        let id = id_of(&e.ingest_as(&c, args("no thread"), "", "").unwrap());
        let f = e.store.get("acme", &id).unwrap().unwrap();
        assert_eq!((f.run_id, f.thread_id), (None, None));
    }

    #[test]
    fn the_event_holds_no_text() {
        let e = env();
        e.ingest("quokka marmalade").unwrap();
        let ev = &e.store.events("acme").unwrap()[0];
        let dump = format!("{ev:?}");
        assert!(
            !dump.contains("quokka") && !dump.contains("marmalade"),
            "{dump}"
        );
        assert_eq!(ev.text_sha256.as_deref().map(str::len), Some(64));
        let d: Value = serde_json::from_str(ev.detail.as_deref().unwrap()).unwrap();
        assert_eq!(d["lobe"], "episode");
        assert_eq!(d["category"], "episode");
        assert_eq!(d["source"], "said");
    }

    #[test]
    fn valid_from_is_said_at() {
        let e = env();
        let a = json!({"text": "I moved", "said_at": "2025-06-01T12:30:00+02:00"});
        let id = id_of(&e.ingest_as(&me(), a, "run1", "").unwrap());
        let f = e.store.get("acme", &id).unwrap().unwrap();
        assert_eq!(f.valid_from, "2025-06-01T10:30:00.000Z");
        assert_eq!(f.recorded, "2026-01-01T00:00:00.000Z");
        let ev = &e.store.events("acme").unwrap()[0];
        assert_eq!(ev.valid_from, f.valid_from);
        assert_eq!(ev.recorded, f.recorded);
    }

    #[test]
    fn a_retry_of_the_same_run_stores_nothing() {
        let e = env();
        let first = e
            .ingest_as(&me(), args("hello Mia"), "run1", "ingest:run1")
            .unwrap();
        let again = e
            .ingest_as(&me(), args("hello Mia"), "run1", "ingest:run1")
            .unwrap();
        assert_eq!(first, again);
        assert_eq!(
            (e.events(), e.rows("facts"), e.rows("fact_texts")),
            (1, 1, 1)
        );
        // The stored answer is returned even when the retry is at the cap or has a new text.
        let again = e
            .ingest_as(&me(), args("other words"), "run1", "ingest:run1")
            .unwrap();
        assert_eq!(first, again);
        assert_eq!(e.rows("facts"), 1);
    }

    #[test]
    fn the_same_words_in_two_runs_are_two_episodes() {
        let e = env();
        let a = e
            .ingest_as(&me(), args("same words"), "run1", "ingest:run1")
            .unwrap();
        let b = e
            .ingest_as(&me(), args("same words"), "run2", "ingest:run2")
            .unwrap();
        assert_ne!(a, b);
        assert_eq!(e.rows("facts"), 2);
    }

    #[test]
    fn a_refused_ingest_records_no_key() {
        let e = env();
        let key = "ingest:run1";
        let err = e
            .ingest_as(&me(), args("key sk-live1234567890abcdefghij"), "run1", key)
            .unwrap_err();
        starts(&err, "memory_refused:");
        let err = e
            .ingest_as(&me(), json!({"text": "hi"}), "run1", key)
            .unwrap_err();
        starts(&err, "memory_bad_request:");
        assert_eq!(e.rows("idempotency"), 0);
        // The same key then works, and records once.
        e.ingest_as(&me(), args("fine"), "run1", key).unwrap();
        assert_eq!(e.rows("idempotency"), 1);
    }

    /// Fill a scope key with `n` live episodes by direct rows (a real insert per row is slow).
    fn fill(e: &Env, n: u32) {
        e.store
            .with_conn("acme", |c| {
                let tx = c.transaction()?;
                for i in 0..n {
                    tx.execute(
                        "INSERT INTO facts (id, tenant, scope_key, scope, user_id, agent_urn, \
                         text, category, lobe, pinned, source, valid_from, recorded) \
                         VALUES (?1,'acme',?2,'personal','u1','a1','t','episode','episode',0,\
                         'said','2025-01-01T00:00:00.000Z','2025-01-01T00:00:00.000Z')",
                        rusqlite::params![format!("f_fill{i}"), mine().key()],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn the_episode_cap_answers_memory_full() {
        let e = env();
        fill(&e, EPISODE_CAP - 1);
        // The 20000th fits, the next does not.
        e.ingest_as(&me(), args("last one"), "run1", "ingest:run1")
            .unwrap();
        let err = e
            .ingest_as(&me(), args("one too many"), "run2", "ingest:run2")
            .unwrap_err();
        assert_eq!(
            err.message,
            "memory_full: 20000 episodes (locked until M10)"
        );
        assert_eq!(e.events(), 1);
        assert_eq!(e.rows("idempotency"), 1);
        // A retry of the call that fit still answers its stored result.
        assert!(e
            .ingest_as(&me(), args("last one"), "run1", "ingest:run1")
            .unwrap()
            .starts_with("Ingested f_"));
        // The cap is per scope key.
        let other = person("u2", "a1", "sp1");
        assert!(e.ingest_as(&other, args("mine"), "run3", "").is_ok());
        // Forgetting one makes room.
        let id = e.store.search("acme", &mine(), "last", 1).unwrap()[0]
            .id
            .clone();
        assert!(e.store.retire("acme", &id).unwrap());
        assert!(e.ingest("room again").is_ok());
    }

    #[test]
    fn episodes_do_not_count_toward_the_fact_caps() {
        let mut small = Rules::default();
        small.max_facts.personal = 2;
        small.max_facts.pinned = 1;
        let e = Env {
            rules: small,
            ..env()
        };
        let save = |text: &str, pin: bool| {
            let a = json!({"text": text, "category": "preference", "scope": "personal", "pin": pin, "keep_both": true});
            remember(
                &e.store,
                &e.rules,
                &RememberCall {
                    caller: &me(),
                    args: &a,
                    run_id: "r",
                    idempotency_key: "",
                },
            )
        };
        for i in 0..5 {
            e.ingest(&format!("episode number {i}")).unwrap();
        }
        // max_facts.personal is 2 and max_facts.pinned is 1: five episodes took neither.
        assert!(save("fact one", true).is_ok());
        assert!(save("fact two", false).is_ok());
        assert!(save("fact three", false)
            .unwrap_err()
            .message
            .starts_with("memory_full:"));
        assert_eq!(e.store.count_live("acme", &mine()).unwrap(), (2, 1));
        assert_eq!(e.store.count_live_episodes("acme", &mine()).unwrap(), 5);
        // And a full fact scope does not stop an episode.
        assert!(e.ingest("still welcome").is_ok());
    }

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buf {
        type Writer = Buf;
        fn make_writer(&'a self) -> Buf {
            self.clone()
        }
    }

    #[test]
    fn episode_text_is_never_logged() {
        let e = env();
        let buf = Buf::default();
        let sub = tracing_subscriber::fmt()
            .with_writer(buf.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish();
        tracing::subscriber::with_default(sub, || {
            e.ingest_as(&me(), args("quokka marmalade"), "run1", "ingest:run1")
                .unwrap();
            e.ingest_as(&me(), args("quokka marmalade"), "run1", "ingest:run1")
                .unwrap();
            let _ = e.ingest_as(&me(), args("wombat sk-live1234567890abcdefghij"), "r", "");
            let _ = e.ingest_as(
                &me(),
                json!({"text": "numbat", "said_at": "later"}),
                "r",
                "",
            );
            let id = e.store.search("acme", &mine(), "quokka", 1).unwrap()[0]
                .id
                .clone();
            let _ = e.store.episode_snippet("acme", &id, "quokka");
            e.store.retire("acme", &id).unwrap();
        });
        let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(log.contains("memory event appended"), "nothing was logged");
        for word in ["quokka", "marmalade", "wombat", "numbat", "2025-12-31"] {
            assert!(!log.contains(word), "{word} leaked into the log: {log}");
        }
    }

    // ---- a run in which something was forgotten (ME-R110) ----

    impl Env {
        fn forget_in(&self, id: &str, run: &str) -> Result<String, ToolError> {
            let args = json!({ "forget": id });
            remember(
                &self.store,
                &self.rules,
                &crate::testkit::call(&me(), &args, run, ""),
            )
        }
    }

    #[test]
    fn a_run_that_forgot_keeps_no_message() {
        let e = env();
        let fact = id_of(
            &e.ingest_as(&me(), args("I bank at Pelican"), "run0", "")
                .unwrap(),
        );
        // One message of the run came before the forget, one comes after it.
        let before = id_of(
            &e.ingest_as(&me(), args("About Pelican"), "run1", "")
                .unwrap(),
        );
        assert!(e.forget_in(&fact, "run1").unwrap().starts_with("Forgot"));
        assert!(e.store.get("acme", &before).unwrap().is_none());
        let err = e
            .ingest_as(
                &me(),
                args("Forget that I bank there"),
                "run1",
                "ingest:run1",
            )
            .unwrap_err();
        starts(&err, "memory_refused:");
        // No key is kept for a refusal, and other runs and people go on.
        assert_eq!(e.rows("idempotency"), 0);
        assert!(e.ingest_as(&me(), args("hello"), "run2", "").is_ok());
        let other = person("u2", "a1", "sp1");
        assert!(e.ingest_as(&other, args("hello"), "run1", "").is_ok());
    }

    #[test]
    fn a_forget_that_finds_nothing_still_counts() {
        let e = env();
        for (run, id) in [
            ("run1", json!("f_unknown")),
            ("run2", json!(7)),
            ("run3", json!("")),
        ] {
            let before = id_of(&e.ingest_as(&me(), args("About Pelican"), run, "").unwrap());
            let (caller, call_args) = (me(), json!({ "forget": id }));
            let call = crate::testkit::call(&caller, &call_args, run, "");
            assert!(remember(&e.store, &e.rules, &call).is_err());
            assert!(e.store.get("acme", &before).unwrap().is_none(), "{run}");
            let err = e.ingest_as(&me(), args("late"), run, "").unwrap_err();
            starts(&err, "memory_refused:");
        }
        // A run with no person marks nothing: nobody asked.
        let mut nobody = me();
        nobody.run_source = "broker:vam.schedule".into();
        let call_args = json!({"forget": "f_unknown"});
        let call = crate::testkit::call(&nobody, &call_args, "run9", "");
        assert!(remember(&e.store, &e.rules, &call).is_err());
        assert!(e.ingest_as(&me(), args("hello"), "run9", "").is_ok());
    }

    #[test]
    fn the_mark_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let rules = Rules::default();
        let e = Env {
            store: test_store(dir.path()).0,
            _dir: tempfile::tempdir().unwrap(),
            rules: rules.clone(),
        };
        let fact = id_of(
            &e.ingest_as(&me(), args("I bank at Pelican"), "run0", "")
                .unwrap(),
        );
        e.forget_in(&fact, "run1").unwrap();
        drop(e);
        let e = Env {
            store: test_store(dir.path()).0,
            _dir: tempfile::tempdir().unwrap(),
            rules,
        };
        let err = e.ingest_as(&me(), args("late"), "run1", "").unwrap_err();
        starts(&err, "memory_refused:");
    }

    #[test]
    fn a_refused_message_is_not_embedded() {
        use crate::embed::testing::{config, Fake};
        let e = env();
        assert!(e.forget_in("f_unknown", "run1").is_err());
        let (cfg, fake) = (config(64), Fake::new(64));
        let embedding = Embedding::new(&cfg, &fake, Some("a-key"));
        let send = |run: &str| {
            let (caller, args) = (me(), args("Pelican words"));
            let call = IngestCall {
                caller: &caller,
                args: &args,
                run_id: run,
                idempotency_key: "",
            };
            ingest_with(&e.store, &e.rules, &call, Some(&embedding))
        };
        starts(&send("run1").unwrap_err(), "memory_refused:");
        assert_eq!(fake.request_count(), 0);
        send("run2").unwrap();
        assert_eq!(fake.request_count(), 1);
    }

    // ---- a deleted list (ME-R516) ----

    impl Env {
        /// What vamd sends when the person deletes this agent's list.
        fn delete_list(&self, caller: &Caller, all: &str) {
            let mut stamp = caller.clone();
            stamp.space.clear();
            stamp.thread.clear();
            let args = json!({ "all": all });
            let call = EraseCall {
                caller: &stamp,
                args: &args,
                idempotency_key: "",
            };
            erase(&self.store, &call).unwrap();
        }

        /// Ingest as `caller` a message sent at `at`.
        fn said(&self, caller: &Caller, at: DateTime<Utc>, key: &str) -> Result<String, ToolError> {
            let args = json!({"text": "My boat is red", "said_at": at.to_rfc3339()});
            self.ingest_as(caller, args, "run1", key)
        }
    }

    /// A store whose clock stands 500 ms into a second, and that time.
    fn mid_second() -> (Env, TestClock, DateTime<Utc>) {
        let dir = tempfile::tempdir().unwrap();
        let (store, clock) = test_store(dir.path());
        clock.advance(Duration::milliseconds(3_600_500));
        let now = clock.now();
        let env = Env {
            _dir: dir,
            store,
            rules: Rules::default(),
        };
        (env, clock, now)
    }

    #[test]
    fn a_message_from_before_the_delete_is_refused() {
        let (env, _, deleted) = mid_second();
        let kept_then = env.said(&me(), deleted - Duration::hours(1), "ingest:run0");
        assert!(kept_then.is_ok());
        env.delete_list(&me(), "agent");
        let cfg = crate::embed::testing::config(64);
        let fake = crate::embed::testing::Fake::new(64);
        let embedding = Embedding::new(&cfg, &fake, Some("k"));
        let events = env.events();
        // Long before, the start of that second, the delete itself and the rest of its second.
        for off in [-3_600_000, -500, 0, 1, 499] {
            let at = deleted + Duration::milliseconds(off);
            let args = json!({"text": "My boat is red", "said_at": at.to_rfc3339()});
            let call = IngestCall {
                caller: &me(),
                args: &args,
                run_id: "run1",
                idempotency_key: "",
            };
            let e = ingest_with(&env.store, &env.rules, &call, Some(&embedding)).unwrap_err();
            starts(&e, "memory_refused:");
        }
        assert_eq!(fake.request_count(), 0);
        // Also the call that was answered before, whatever its key says.
        let e = env.said(&me(), deleted - Duration::hours(1), "ingest:run0");
        starts(&e.unwrap_err(), "memory_refused:");
        // Before every other check of the message: its length and its words.
        for text in ["x".repeat(4001), "my password is hunter2".to_string()] {
            let args = json!({"text": text, "said_at": deleted.to_rfc3339()});
            let e = env.ingest_as(&me(), args, "run1", "").unwrap_err();
            assert!(e.message.contains("list was deleted"), "{e:?}");
        }
        assert_eq!(env.events(), events);
    }

    #[test]
    fn a_message_from_after_it_is_kept() {
        let (env, clock, deleted) = mid_second();
        env.delete_list(&me(), "agent");
        // The next second.
        let next = deleted + Duration::milliseconds(500);
        assert!(env.said(&me(), next, "").is_ok());
        // Another agent's list, and another person's, have no mark.
        let old = deleted - Duration::hours(1);
        for caller in [person("u1", "a2", ""), person("u2", "a1", "")] {
            assert!(env.said(&caller, old, "").is_ok());
        }
        // A fact that the agent saves is kept, whenever its words were said.
        let save = json!({"text": "Lunch at noon", "category": "preference", "scope": "personal"});
        let who = me();
        let call = crate::testkit::call(&who, &save, "run1", "");
        assert!(remember(&env.store, &env.rules, &call).is_ok());
        // A delete of About you marks no agent's list, and neither does one of an id.
        let three = person("u1", "a3", "");
        env.delete_list(&three, "about_you");
        let id = id_of(&env.said(&three, old, "").unwrap());
        let mut stamp = three.clone();
        stamp.space.clear();
        let args = json!({ "id": id });
        let call = EraseCall {
            caller: &stamp,
            args: &args,
            idempotency_key: "",
        };
        erase(&env.store, &call).unwrap();
        assert!(env.said(&three, old, "").is_ok());
        // The next delete of the list moves the mark.
        clock.advance(Duration::seconds(10));
        env.delete_list(&me(), "agent");
        starts(&env.said(&me(), next, "").unwrap_err(), "memory_refused:");
    }

    #[test]
    fn the_list_mark_survives_a_restart_and_a_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        let env = |dir: tempfile::TempDir| {
            let (store, _) = test_store(dir.path());
            Env {
                _dir: dir,
                store,
                rules: Rules::default(),
            }
        };
        let path = dir.path().to_path_buf();
        let first = env(dir);
        let old = crate::store::tests_support::t0() - Duration::hours(1);
        let new = crate::store::tests_support::t0() + Duration::seconds(1);
        // A tenant that had nothing saved gets the mark too.
        first.delete_list(&me(), "agent");
        let Env {
            _dir: dir, store, ..
        } = first;
        drop(store);
        let restarted = env(dir);
        starts(
            &restarted.said(&me(), old, "").unwrap_err(),
            "memory_refused:",
        );
        let Env {
            _dir: dir, store, ..
        } = restarted;
        drop(store);
        assert_eq!(crate::rebuild::rebuild(&path, new).unwrap(), 1);
        let rebuilt = env(dir);
        starts(
            &rebuilt.said(&me(), old, "").unwrap_err(),
            "memory_refused:",
        );
        assert!(rebuilt.said(&me(), new, "").is_ok());
    }
}
