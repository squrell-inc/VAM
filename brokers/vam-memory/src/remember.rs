//! The `remember` tool (MB-R6 to MB-R13): save, forget, pin and unpin.
//!
//! Order of every call: the locked gate (MB-R6), the argument checks (MB-R12), the scope the
//! action reaches, `retire_unused` on that scope key (MB-R16), then for a save the secret check
//! (MB-R7) and the rules gate (MB-R8), then the idempotency replay (MB-R13), then the action.
//! The caller serialises calls (one at a time), so a check and the write after it cannot
//! interleave with another call.

use serde_json::Value;

use crate::embed::{self, Embedding};
use crate::error::{MemoryError, ToolError};
use crate::gate::{self, Caller, ScopeKind};
use crate::rules::Rules;
use crate::store::{valid_tenant, Asker, Fact, Idem, NewFact, PinOutcome, Scope, Store, EPISODE};

/// One `remember` Invoke: the host-stamped caller, the model's arguments, the request's run id
/// and idempotency key (empty when none).
pub struct RememberCall<'a> {
    pub caller: &'a Caller,
    pub args: &'a Value,
    pub run_id: &'a str,
    pub idempotency_key: &'a str,
}

enum Action {
    Save {
        text: String,
        category: String,
        scope: ScopeKind,
        pin: bool,
    },
    Forget(String),
    Pin(String),
    Unpin(String),
}

/// A string argument: absent or null is `None`, any other type is a bad request.
fn string_arg(args: &Value, key: &str) -> Result<Option<String>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(ToolError::bad_request(&format!("`{key}` must be a string"))),
    }
}

fn id_arg(key: &str, id: String) -> Result<String, ToolError> {
    let id = id.trim().to_string();
    if id.is_empty() {
        Err(ToolError::bad_request(&format!("`{key}` is empty")))
    } else {
        Ok(id)
    }
}

/// MB-R12. `pin` is a boolean next to `text` (pin the new fact) and a string alone (the id to
/// pin); exactly one of `text`, `forget`, `pin` (a string) and `unpin` must be given.
fn parse(args: &Value) -> Result<Action, ToolError> {
    if !args.is_object() {
        return Err(ToolError::bad_request("the arguments must be an object"));
    }
    let text = string_arg(args, "text")?;
    let category = string_arg(args, "category")?;
    let scope = string_arg(args, "scope")?;
    let forget = string_arg(args, "forget")?;
    let unpin = string_arg(args, "unpin")?;
    let (pin_flag, pin_id) = match args.get("pin") {
        None | Some(Value::Null) => (None, None),
        Some(Value::Bool(b)) => (Some(*b), None),
        Some(Value::String(s)) => (None, Some(s.clone())),
        Some(_) => {
            return Err(ToolError::bad_request(
                "`pin` must be true or false with text, or a fact id",
            ))
        }
    };
    let given = [
        text.is_some(),
        forget.is_some(),
        pin_id.is_some(),
        unpin.is_some(),
    ]
    .iter()
    .filter(|g| **g)
    .count();
    if given != 1 {
        return Err(ToolError::bad_request(
            "give exactly one of `text`, `forget`, `pin` or `unpin`",
        ));
    }
    if let Some(id) = forget {
        return Ok(Action::Forget(id_arg("forget", id)?));
    }
    if let Some(id) = pin_id {
        return Ok(Action::Pin(id_arg("pin", id)?));
    }
    if let Some(id) = unpin {
        return Ok(Action::Unpin(id_arg("unpin", id)?));
    }
    let text = text.unwrap_or_default().trim().to_string();
    if text.is_empty() {
        return Err(ToolError::bad_request("`text` is empty"));
    }
    let category = category
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .ok_or_else(|| ToolError::bad_request("a fact needs a `category`"))?;
    let scope = scope.ok_or_else(|| ToolError::bad_request("a fact needs a `scope`"))?;
    let scope = ScopeKind::parse(scope.trim())
        .ok_or_else(|| ToolError::bad_request("`scope` must be `personal` or `space`"))?;
    Ok(Action::Save {
        text,
        category,
        scope,
        pin: pin_flag.unwrap_or(false),
    })
}

/// Run one `remember` call with no embedder. `Ok` is the answer text.
pub fn remember(
    store: &Store,
    rules: &Rules,
    call: &RememberCall<'_>,
) -> Result<String, ToolError> {
    remember_with(store, rules, call, None)
}

/// Run one `remember` call; a new save is embedded after it commits (MEB-R8, MEB-R9).
pub fn remember_with(
    store: &Store,
    rules: &Rules,
    call: &RememberCall<'_>,
    embedding: Option<&Embedding<'_>>,
) -> Result<String, ToolError> {
    let answer = run_action(store, rules, call, embedding);
    // ME-R110: whatever came of it, a person who asks to forget something wants none of what they
    // said in this run kept. A forget that found its fact has done this in its own transaction.
    if let Some(asker) = asks_to_forget(call) {
        if !store.keeps_no_message(&call.caller.tenant, asker)? {
            store.keep_no_message_of(&call.caller.tenant, asker)?;
        }
    }
    answer
}

/// The person and the run of a call that names something to forget.
pub(crate) fn asks_to_forget<'a>(call: &RememberCall<'a>) -> Option<Asker<'a>> {
    let asks = call.args.get("forget").is_some_and(|id| !id.is_null());
    let c = call.caller;
    let person = c.run_source.is_empty() && !c.user.is_empty() && valid_tenant(&c.tenant);
    (asks && person && !call.run_id.is_empty()).then_some(Asker {
        user: &c.user,
        run: call.run_id,
    })
}

fn run_action(
    store: &Store,
    rules: &Rules,
    call: &RememberCall<'_>,
    embedding: Option<&Embedding<'_>>,
) -> Result<String, ToolError> {
    let caller = call.caller;
    gate::locked_gate(caller, rules, true)?;
    let action = parse(call.args)?;
    // ME-R108: what an earlier call left is finished first.
    let finished = store.finish_removals(&caller.tenant)?;
    let key = (!call.idempotency_key.is_empty()).then_some(call.idempotency_key);
    match action {
        Action::Save {
            text,
            category,
            scope,
            pin,
        } => save(
            store, rules, call, &text, &category, scope, pin, key, embedding,
        ),
        Action::Forget(id) => by_id(store, rules, call, key, &id, Op::Forget, finished),
        Action::Pin(id) => by_id(store, rules, call, key, &id, Op::Pin, finished),
        Action::Unpin(id) => by_id(store, rules, call, key, &id, Op::Unpin, finished),
    }
}

/// `memory_full:` when one more pinned fact would pass the pinned cap.
fn check_pinned_cap(
    store: &Store,
    rules: &Rules,
    tenant: &str,
    scope: &Scope,
) -> Result<(), ToolError> {
    let (_, pinned) = store.count_live(tenant, scope)?;
    if pinned >= rules.max_facts.pinned {
        return Err(ToolError::full(&format!(
            "max_facts.pinned is {} and all are used",
            rules.max_facts.pinned
        )));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn save(
    store: &Store,
    rules: &Rules,
    call: &RememberCall<'_>,
    text: &str,
    category: &str,
    kind: ScopeKind,
    pin: bool,
    key: Option<&str>,
    embedding: Option<&Embedding<'_>>,
) -> Result<String, ToolError> {
    let caller = call.caller;
    let tenant = caller.tenant.as_str();
    let scope = gate::scope_for(caller, kind)?;
    store.retire_unused(tenant, &scope)?;
    gate::refuse_secret(text)?;
    rules.check_save(text, category, kind)?;
    if let Some(k) = key {
        if let Some(done) = store.idempotent_result(tenant, &scope.key(), k)? {
            return Ok(done);
        }
    }
    // MB-R9: an exact duplicate answers its own id; `pin: true` pins an unpinned one.
    if let Some(live) = store.find_live_by_text(tenant, &scope, text)? {
        let answer = format!("Remembered {} ({}, already saved)", live.id, scope.kind());
        if pin && !live.pinned {
            check_pinned_cap(store, rules, tenant, &scope)?;
            let idem = key.map(|k| Idem {
                key: k,
                result: &answer,
            });
            store.set_pinned_keyed(tenant, &live.id, true, idem)?;
        }
        return Ok(answer);
    }
    // MB-R10: the caps, after the duplicate rule.
    let (live, _) = store.count_live(tenant, &scope)?;
    let (cap, name) = match kind {
        ScopeKind::Personal => (rules.max_facts.personal, "max_facts.personal"),
        ScopeKind::Space => (rules.max_facts.space, "max_facts.space"),
    };
    if live >= cap {
        return Err(ToolError::full(&format!(
            "{name} is {cap} and all are used"
        )));
    }
    if pin {
        check_pinned_cap(store, rules, tenant, &scope)?;
    }
    let lobe = match category {
        "correction" => "correction",
        "current_work" => "current_work",
        _ => "profile",
    };
    let new = NewFact {
        scope,
        text: text.to_string(),
        category: category.to_string(),
        lobe: lobe.to_string(),
        run_id: (!call.run_id.is_empty()).then(|| call.run_id.to_string()),
        thread_id: (!caller.thread.is_empty()).then(|| caller.thread.clone()),
        pin,
    };
    let fact = store.save_fact_keyed(tenant, &new, key)?;
    // MEB-R8: committed exactly as before; the embedding comes after and changes nothing saved.
    if let Some(e) = embedding {
        embed::embed_saved(store, tenant, &new.scope, e, &fact.id, text);
    }
    Ok(format!("Remembered {} ({})", fact.id, fact.scope))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Forget,
    Pin,
    Unpin,
}

impl Op {
    fn word(self) -> &'static str {
        match self {
            Op::Forget => "Forgot",
            Op::Pin => "Pinned",
            Op::Unpin => "Unpinned",
        }
    }
}

/// MB-R11: forget, pin or unpin acts only on a live fact in the caller's scope key. Any other id
/// (unknown, retired, another person's, agent's or Space's) answers the same `memory_not_found:`.
///
/// While words of an earlier removal are still on the disk (`finished` is false) a forget still
/// makes its fact gone, but it does not say so before the disk is clean (ME-R108).
fn by_id(
    store: &Store,
    rules: &Rules,
    call: &RememberCall<'_>,
    key: Option<&str>,
    id: &str,
    op: Op,
    mut finished: bool,
) -> Result<String, ToolError> {
    let caller = call.caller;
    let tenant = caller.tenant.as_str();
    let c = gate::candidates(caller)?;
    let in_app = !caller.app_id.is_empty();
    // In a shared app the personal scope is looked at only to refuse; nothing in it is touched.
    let reachable: Vec<&Scope> = [c.personal.as_ref().filter(|_| !in_app), c.space.as_ref()]
        .into_iter()
        .flatten()
        .collect();
    for scope in &reachable {
        match store.retire_unused(tenant, scope) {
            Err(e) if op != Op::Forget => return Err(e.into()),
            Err(_) => finished = false,
            Ok(_) => {}
        }
    }
    let unfinished = op == Op::Forget && !finished;
    if let Some(k) = key.filter(|_| !unfinished) {
        for scope in &reachable {
            if let Some(done) = store.idempotent_result(tenant, &scope.key(), k)? {
                return Ok(done);
            }
        }
    }
    let mut found: Option<(Fact, &Scope)> = None;
    for scope in &reachable {
        if let Some(f) = store.live_in_scope(tenant, scope, id)? {
            found = Some((f, scope));
            break;
        }
    }
    if found.is_none() && in_app {
        if let Some(p) = &c.personal {
            if store.live_in_scope(tenant, p, id)?.is_some() {
                return Err(ToolError::scope_refused(
                    "personal memory is not available in a shared app (locked rule)",
                ));
            }
        }
    }
    let answer = |id: &str, scope: &Scope| format!("{} {id} ({})", op.word(), scope.kind());
    let Some((fact, scope)) = found else {
        if unfinished {
            return Err(MemoryError::Unfinished.into());
        }
        // ME-R108: an earlier forget removed it and could not say so.
        for scope in reachable.iter().filter(|_| op == Op::Forget) {
            let answer = answer(id, scope);
            let idem = key.map(|key| Idem {
                key,
                result: &answer,
            });
            if store.confirm_earlier(tenant, scope, id, idem)? {
                return Ok(answer);
            }
        }
        return Err(ToolError::not_found());
    };
    // MEI-R14: an episode is forgotten like a fact but never pinned, so it never reaches the brief.
    if fact.lobe == EPISODE && op != Op::Forget {
        return Err(ToolError::refused("an episode cannot be pinned"));
    }
    let answer = answer(&fact.id, scope);
    let idem = key.map(|k| Idem {
        key: k,
        result: &answer,
    });
    match op {
        Op::Forget => {
            let asker = Asker {
                user: &caller.user,
                run: call.run_id,
            };
            if !store.forget(tenant, &fact.id, asker, idem)? {
                return Err(ToolError::not_found());
            }
        }
        Op::Pin | Op::Unpin => {
            let pin = op == Op::Pin;
            if pin && !fact.pinned {
                check_pinned_cap(store, rules, tenant, scope)?;
            }
            if store.set_pinned_keyed(tenant, &fact.id, pin, idem)? == PinOutcome::NotFound {
                return Err(ToolError::not_found());
            }
        }
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TestClock;
    use crate::store::tests_support::{gone_why, store as test_store};
    use crate::testkit::*;
    use chrono::Duration;
    use serde_json::json;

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
        fn run(&self, caller: &Caller, args: Value) -> Result<String, ToolError> {
            remember(&self.store, &self.rules, &call(caller, &args, "run1", ""))
        }
        fn run_keyed(&self, caller: &Caller, args: Value, key: &str) -> Result<String, ToolError> {
            remember(&self.store, &self.rules, &call(caller, &args, "run1", key))
        }
        fn events(&self) -> usize {
            self.store.events("acme").unwrap().len()
        }
    }

    fn id_of(answer: &str) -> String {
        answer.split_whitespace().nth(1).unwrap().to_string()
    }

    fn save_args(text: &str, category: &str, scope: &str) -> Value {
        json!({"text": text, "category": category, "scope": scope})
    }

    fn me() -> Caller {
        person("u1", "a1", "sp1")
    }

    #[test]
    fn lobe_comes_from_the_category() {
        let e = env();
        let rules = Rules {
            may: ["preference", "correction", "current_work"]
                .map(String::from)
                .to_vec(),
            ..Rules::default()
        };
        let e = Env { rules, ..e };
        for (cat, lobe) in [
            ("preference", "profile"),
            ("correction", "correction"),
            ("current_work", "current_work"),
        ] {
            let a = e
                .run(
                    &me(),
                    save_args(&format!("fact about {cat}"), cat, "personal"),
                )
                .unwrap();
            assert!(a.starts_with("Remembered f_"), "{a}");
            let f = e.store.get("acme", &id_of(&a)).unwrap().unwrap();
            assert_eq!(f.lobe, lobe);
            assert_eq!(f.category, cat);
            assert_eq!(f.source, "said");
            // Run id from the request, thread id from the caller context, scope ids from the caller.
            assert_eq!(f.run_id.as_deref(), Some("run1"));
            assert_eq!(f.thread_id.as_deref(), Some("th1"));
            assert_eq!(f.user_id.as_deref(), Some("u1"));
            assert_eq!(f.agent_urn.as_deref(), Some("a1"));
            assert_eq!(f.scope, "personal");
        }
        // Ids in the arguments are ignored: the scope still comes from the caller.
        let args = json!({"text": "Sneaky", "category": "preference", "scope": "personal",
            "user_id": "u2", "agent_urn": "a2", "tenant_id": "other", "space_id": "sp9"});
        let a = e.run(&me(), args).unwrap();
        let f = e.store.get("acme", &id_of(&a)).unwrap().unwrap();
        assert_eq!(
            (f.user_id.as_deref(), f.agent_urn.as_deref()),
            (Some("u1"), Some("a1"))
        );
        // A Space fact carries the caller's Space.
        let a = e
            .run(&me(), save_args("Space fact", "preference", "space"))
            .unwrap();
        let f = e.store.get("acme", &id_of(&a)).unwrap().unwrap();
        assert_eq!(
            (f.scope.as_str(), f.space_id.as_deref()),
            ("space", Some("sp1"))
        );
        // The text is stored trimmed.
        let a = e
            .run(&me(), save_args("  padded  ", "preference", "personal"))
            .unwrap();
        assert_eq!(
            e.store.get("acme", &id_of(&a)).unwrap().unwrap().text,
            "padded"
        );
    }

    #[test]
    fn answers_name_the_scope() {
        let e = env();
        let p = e
            .run(&me(), save_args("mine", "preference", "personal"))
            .unwrap();
        assert_eq!(p, format!("Remembered {} (personal)", id_of(&p)));
        let sp = person("u1", "a1", "sp1");
        let s = e
            .run(&sp, save_args("ours", "preference", "space"))
            .unwrap();
        assert_eq!(s, format!("Remembered {} (space)", id_of(&s)));
        assert_eq!(
            e.run(&sp, json!({"forget": id_of(&s)})).unwrap(),
            format!("Forgot {} (space)", id_of(&s))
        );
        assert_eq!(
            e.run(&me(), json!({"pin": id_of(&p)})).unwrap(),
            format!("Pinned {} (personal)", id_of(&p))
        );
    }

    #[test]
    fn an_exact_duplicate_names_its_scope_and_says_already_saved() {
        let e = env();
        let sp = person("u1", "a1", "sp1");
        let a = e
            .run(&sp, save_args("ours", "preference", "space"))
            .unwrap();
        let n = e.events();
        let b = e
            .run(&sp, save_args("ours", "preference", "space"))
            .unwrap();
        assert_eq!(
            b,
            format!("Remembered {} (space, already saved)", id_of(&a))
        );
        assert_eq!(e.events(), n);
        // Pinning through the duplicate still says already saved.
        let mut args = save_args("ours", "preference", "space");
        args["pin"] = json!(true);
        let c = e.run(&sp, args).unwrap();
        assert_eq!(
            c,
            format!("Remembered {} (space, already saved)", id_of(&a))
        );
        assert!(e.store.get("acme", &id_of(&a)).unwrap().unwrap().pinned);
    }

    #[test]
    fn exact_duplicate_returns_the_live_id() {
        let e = env();
        let a = e
            .run(
                &me(),
                save_args("Reply in German", "preference", "personal"),
            )
            .unwrap();
        let n = e.events();
        let b = e
            .run(
                &me(),
                save_args("  Reply in German ", "preference", "personal"),
            )
            .unwrap();
        assert_eq!(
            b,
            format!("Remembered {} (personal, already saved)", id_of(&a))
        );
        assert_eq!(e.events(), n);
        // Another scope key saves its own copy.
        let c = e
            .run(
                &person("u2", "a1", "sp1"),
                save_args("Reply in German", "preference", "personal"),
            )
            .unwrap();
        assert_ne!(id_of(&a), id_of(&c));
        // A retired fact is not live: the same text saves anew.
        e.run(&me(), json!({"forget": id_of(&a)})).unwrap();
        let d = e
            .run(
                &me(),
                save_args("Reply in German", "preference", "personal"),
            )
            .unwrap();
        assert_ne!(id_of(&a), id_of(&d));
    }

    #[test]
    fn a_duplicate_with_pin_pins_the_live_fact() {
        let e = env();
        let a = e
            .run(
                &me(),
                save_args("Reply in German", "preference", "personal"),
            )
            .unwrap();
        let n = e.events();
        let mut args = save_args("Reply in German", "preference", "personal");
        args["pin"] = json!(true);
        let b = e.run(&me(), args.clone()).unwrap();
        assert_eq!(
            b,
            format!("Remembered {} (personal, already saved)", id_of(&a))
        );
        assert!(e.store.get("acme", &id_of(&a)).unwrap().unwrap().pinned);
        assert_eq!(e.events(), n + 1);
        // Already pinned: nothing more appended.
        e.run(&me(), args).unwrap();
        assert_eq!(e.events(), n + 1);
        // A fresh save with pin appends added and pinned.
        let mut args = save_args("Another", "preference", "personal");
        args["pin"] = json!(true);
        let n = e.events();
        let c = e.run(&me(), args).unwrap();
        assert_eq!(e.events(), n + 2);
        assert!(e.store.get("acme", &id_of(&c)).unwrap().unwrap().pinned);
    }

    fn episode_of(e: &Env, text: &str) -> String {
        let scope = Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        };
        e.store
            .insert_episode(
                "acme",
                &scope,
                text,
                "2025-12-31T00:00:00Z".parse().unwrap(),
                Some("run0"),
                Some("th1"),
                None,
            )
            .unwrap()
    }

    #[test]
    fn a_save_with_an_episodes_words_is_a_new_fact() {
        let e = env();
        let ep = episode_of(&e, "Reply in German");
        let a = e
            .run(
                &me(),
                save_args("Reply in German", "preference", "personal"),
            )
            .unwrap();
        // Not "already saved": the episode is not a duplicate, and the fact is its own row.
        assert!(
            a.starts_with("Remembered f_") && !a.contains("already saved"),
            "{a}"
        );
        assert_ne!(id_of(&a), ep);
        let again = e
            .run(
                &me(),
                save_args("Reply in German", "preference", "personal"),
            )
            .unwrap();
        assert_eq!(id_of(&again), id_of(&a));
        assert!(again.contains("already saved"));
    }

    #[test]
    fn an_episode_can_be_forgotten_by_id() {
        let e = env();
        let ep = episode_of(&e, "My sister Mia paints");
        assert_eq!(
            e.run(&me(), json!({"forget": ep})).unwrap(),
            format!("Forgot {ep} (personal)")
        );
        assert_eq!(
            gone_why(&e.store, "acme", &ep).as_deref(),
            Some("forgotten")
        );
        assert!(e
            .store
            .search(
                "acme",
                &Scope::Personal {
                    user_id: "u1".into(),
                    agent_urn: "a1".into()
                },
                "Mia",
                5
            )
            .unwrap()
            .is_empty());
        // A second forget, and another person's forget, answer not found.
        let err = e.run(&me(), json!({"forget": ep})).unwrap_err();
        assert!(err.message.starts_with("memory_not_found:"));
        let ep2 = episode_of(&e, "Another one");
        let err = e
            .run(&person("u2", "a1", "sp1"), json!({"forget": ep2}))
            .unwrap_err();
        assert!(err.message.starts_with("memory_not_found:"));
        // It is a write: a run with no person cannot forget it.
        let mut c = me();
        c.run_source = "broker:x".into();
        let err = e.run(&c, json!({"forget": ep2})).unwrap_err();
        assert!(err.message.starts_with("memory_scope_refused:"));
    }

    #[test]
    fn an_episode_cannot_be_pinned() {
        let e = env();
        let ep = episode_of(&e, "My sister Mia paints");
        let before = e.events();
        for args in [json!({"pin": ep}), json!({"unpin": ep})] {
            let err = e.run_keyed(&me(), args, "k1").unwrap_err();
            assert_eq!(err.message, "memory_refused: an episode cannot be pinned");
        }
        assert_eq!(e.events(), before);
        assert!(!e.store.get("acme", &ep).unwrap().unwrap().pinned);
        // No key was recorded by the refusals.
        let n: i64 = e
            .store
            .with_conn("acme", |c| {
                Ok(c.query_row("SELECT COUNT(*) FROM idempotency", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(n, 0);
    }

    fn small_caps() -> Rules {
        Rules {
            max_facts: crate::rules::MaxFacts {
                personal: 2,
                space: 1,
                pinned: 1,
            },
            ..Rules::default()
        }
    }

    #[test]
    fn caps_answer_memory_full() {
        let e = Env {
            rules: small_caps(),
            ..env()
        };
        e.run(&me(), save_args("one", "preference", "personal"))
            .unwrap();
        e.run(&me(), save_args("two", "preference", "personal"))
            .unwrap();
        let n = e.events();
        let err = e
            .run(&me(), save_args("three", "preference", "personal"))
            .unwrap_err();
        assert!(
            err.message.starts_with("memory_full:") && err.message.contains("personal"),
            "{err:?}"
        );
        // The space cap is its own.
        e.run(&me(), save_args("s1", "preference", "space"))
            .unwrap();
        let err = e
            .run(&me(), save_args("s2", "preference", "space"))
            .unwrap_err();
        assert!(
            err.message.starts_with("memory_full:") && err.message.contains("space"),
            "{err:?}"
        );
        assert_eq!(e.events(), n + 1);
        // The pinned cap: one pin allowed, a second refused for a save and for a pin.
        let first = e
            .run(
                &me(),
                json!({"text": "one", "category": "preference", "scope": "personal", "pin": true}),
            )
            .unwrap();
        let _ = first;
        let n = e.events();
        let two = e
            .store
            .find_live_by_text(
                "acme",
                &Scope::Personal {
                    user_id: "u1".into(),
                    agent_urn: "a1".into(),
                },
                "two",
            )
            .unwrap()
            .unwrap();
        let err = e.run(&me(), json!({"pin": two.id})).unwrap_err();
        assert!(
            err.message.starts_with("memory_full:") && err.message.contains("pinned"),
            "{err:?}"
        );
        // A save with pin that would pass the cap appends nothing (and a freed slot allows it).
        let err = e
            .run(
                &me(),
                json!({"text": "two", "category": "preference", "scope": "personal", "pin": true}),
            )
            .unwrap_err();
        assert!(
            err.message.starts_with("memory_full:") && err.message.contains("pinned"),
            "{err:?}"
        );
        assert_eq!(e.events(), n);
        e.run(&me(), json!({"unpin": id_of(&first)})).unwrap();
        e.run(&me(), json!({"pin": two.id})).unwrap();
    }

    #[test]
    fn a_duplicate_at_the_cap_answers_its_id() {
        let e = Env {
            rules: small_caps(),
            ..env()
        };
        let a = e
            .run(&me(), save_args("one", "preference", "personal"))
            .unwrap();
        e.run(&me(), save_args("two", "preference", "personal"))
            .unwrap();
        let n = e.events();
        assert_eq!(
            e.run(&me(), save_args("one", "preference", "personal"))
                .unwrap(),
            format!("Remembered {} (personal, already saved)", id_of(&a))
        );
        assert_eq!(e.events(), n);
        // Pinning a duplicate at the pinned cap is refused, as a pin would be.
        e.run(
            &me(),
            json!({"text": "two", "category": "preference", "scope": "personal", "pin": true}),
        )
        .unwrap();
        let err = e
            .run(
                &me(),
                json!({"text": "one", "category": "preference", "scope": "personal", "pin": true}),
            )
            .unwrap_err();
        assert!(err.message.starts_with("memory_full:"), "{err:?}");
    }

    #[test]
    fn forget_pin_and_unpin_answer_and_are_idempotent_in_state() {
        let e = env();
        let a = id_of(
            &e.run(&me(), save_args("x", "preference", "personal"))
                .unwrap(),
        );
        assert_eq!(
            e.run(&me(), json!({"pin": a})).unwrap(),
            format!("Pinned {a} (personal)")
        );
        let n = e.events();
        assert_eq!(
            e.run(&me(), json!({"pin": a})).unwrap(),
            format!("Pinned {a} (personal)")
        );
        assert_eq!(e.events(), n, "already pinned appends nothing");
        assert_eq!(
            e.run(&me(), json!({"unpin": a})).unwrap(),
            format!("Unpinned {a} (personal)")
        );
        assert_eq!(
            e.run(&me(), json!({"unpin": a})).unwrap(),
            format!("Unpinned {a} (personal)")
        );
        assert_eq!(e.events(), n + 1);
        assert_eq!(
            e.run(&me(), json!({"forget": a})).unwrap(),
            format!("Forgot {a} (personal)")
        );
        assert_eq!(gone_why(&e.store, "acme", &a).as_deref(), Some("forgotten"));
        for args in [json!({"forget": a}), json!({"pin": a}), json!({"unpin": a})] {
            let err = e.run(&me(), args).unwrap_err();
            assert_eq!(err.message, "memory_not_found: no such fact");
        }
    }

    #[test]
    fn another_scopes_fact_answers_like_a_missing_one() {
        let e = env();
        let a = id_of(
            &e.run(&me(), save_args("mine", "preference", "personal"))
                .unwrap(),
        );
        let missing = e
            .run(&me(), json!({"forget": "f_01NOSUCHFACT"}))
            .unwrap_err();
        let n = e.events();
        let others = [
            person("u2", "a1", "sp1"),
            person("u1", "a2", "sp1"),
            Caller {
                tenant: "other".into(),
                ..me()
            },
        ];
        for c in &others {
            for args in [json!({"forget": a}), json!({"pin": a}), json!({"unpin": a})] {
                let err = e.run(c, args).unwrap_err();
                assert_eq!(err, missing);
            }
        }
        // A Space fact in another Space is not reachable. (The same person in another Space still
        // reaches their own personal facts: personal scope has no Space in it.)
        let s = id_of(
            &e.run(&me(), save_args("shared", "preference", "space"))
                .unwrap(),
        );
        let err = e
            .run(&person("u1", "a1", "sp2"), json!({"forget": s}))
            .unwrap_err();
        assert_eq!(err, missing);
        assert_eq!(e.events(), n + 1, "only the Space save above appended");
        let f = e.store.get("acme", &a).unwrap().unwrap();
        assert!(f.retired_at.is_none() && !f.pinned);
    }

    #[test]
    fn anyone_in_the_space_may_forget_a_space_fact() {
        let e = env();
        let s = id_of(
            &e.run(
                &person("u1", "a1", "sp1"),
                save_args("team rule", "preference", "space"),
            )
            .unwrap(),
        );
        // Another person, another agent, same Space: may pin, unpin and forget it.
        let other = person("u2", "a2", "sp1");
        assert_eq!(
            e.run(&other, json!({"pin": s})).unwrap(),
            format!("Pinned {s} (space)")
        );
        assert_eq!(
            e.run(&other, json!({"unpin": s})).unwrap(),
            format!("Unpinned {s} (space)")
        );
        assert_eq!(
            e.run(&other, json!({"forget": s})).unwrap(),
            format!("Forgot {s} (space)")
        );
        // A Space fact is not reachable by someone with no Space.
        let s2 = id_of(
            &e.run(
                &person("u1", "a1", "sp1"),
                save_args("again", "preference", "space"),
            )
            .unwrap(),
        );
        let err = e
            .run(&person("u3", "a3", ""), json!({"forget": s2}))
            .unwrap_err();
        assert!(err.message.starts_with("memory_not_found:"), "{err:?}");
    }

    #[test]
    fn bad_arguments_are_refused() {
        let e = env();
        let ok = save_args("x", "preference", "personal");
        let bad = |v: Value| {
            let n = e.events();
            let err = e.run(&me(), v.clone()).unwrap_err();
            assert!(
                err.message.starts_with("memory_bad_request:"),
                "{v}: {err:?}"
            );
            assert_eq!(e.events(), n);
        };
        bad(json!({}));
        bad(json!({"pin": true}));
        bad(json!({"text": "   ", "category": "preference", "scope": "personal"}));
        bad(json!({"text": "x", "scope": "personal"}));
        bad(json!({"text": "x", "category": "preference"}));
        bad(json!({"text": "x", "category": "", "scope": "personal"}));
        bad(json!({"text": "x", "category": "preference", "scope": "galaxy"}));
        bad(json!({"text": "x", "category": "preference", "scope": "Personal"}));
        // More than one action.
        bad(json!({"text": "x", "category": "preference", "scope": "personal", "forget": "f_1"}));
        bad(json!({"text": "x", "category": "preference", "scope": "personal", "pin": "f_1"}));
        bad(json!({"forget": "f_1", "unpin": "f_2"}));
        bad(json!({"forget": "f_1", "pin": "f_2"}));
        // Wrong types and empty ids.
        bad(json!({"text": 5, "category": "preference", "scope": "personal"}));
        bad(json!({"text": "x", "category": ["preference"], "scope": "personal"}));
        bad(json!({"text": "x", "category": "preference", "scope": 1}));
        bad(json!({"text": "x", "category": "preference", "scope": "personal", "pin": 1}));
        bad(json!({"forget": 7}));
        bad(json!({"forget": "  "}));
        bad(json!({"unpin": {"id": "f_1"}}));
        bad(json!({"pin": ["f_1"]}));
        // Not an object.
        let n = e.events();
        let err = e.run(&me(), json!("text")).unwrap_err();
        assert!(err.message.starts_with("memory_bad_request:"));
        assert_eq!(e.events(), n);
        // The good form still works.
        assert!(e.run(&me(), ok).is_ok());
    }

    #[test]
    fn a_retry_with_the_same_key_appends_nothing() {
        let e = env();
        let args = save_args("Reply in German", "preference", "personal");
        let a = e.run_keyed(&me(), args.clone(), "k1").unwrap();
        let n = e.events();
        assert_eq!(e.run_keyed(&me(), args, "k1").unwrap(), a);
        assert_eq!(e.events(), n);
        // Even if the fact was forgotten in between, the stored answer comes back.
        e.run(&me(), json!({"forget": id_of(&a)})).unwrap();
        let n = e.events();
        let again = e
            .run_keyed(
                &me(),
                save_args("Reply in German", "preference", "personal"),
                "k1",
            )
            .unwrap();
        assert_eq!(again, a);
        assert_eq!(e.events(), n);
        // Forget, pin and unpin keep their answers too.
        let b = id_of(
            &e.run(&me(), save_args("other", "preference", "personal"))
                .unwrap(),
        );
        let p = e.run_keyed(&me(), json!({"pin": b}), "k2").unwrap();
        assert_eq!(p, format!("Pinned {b} (personal)"));
        let u = e.run_keyed(&me(), json!({"unpin": b}), "k3").unwrap();
        assert_eq!(e.run_keyed(&me(), json!({"pin": b}), "k2").unwrap(), p);
        assert_eq!(e.run_keyed(&me(), json!({"unpin": b}), "k3").unwrap(), u);
        assert!(!e.store.get("acme", &b).unwrap().unwrap().pinned);
        let f = e.run_keyed(&me(), json!({"forget": b}), "k4").unwrap();
        let n = e.events();
        assert_eq!(e.run_keyed(&me(), json!({"forget": b}), "k4").unwrap(), f);
        assert_eq!(e.events(), n);
        // The key and answer are in the tenant file and hold no fact text.
        let stored = e
            .store
            .idempotent_result("acme", &me_scope().key(), "k1")
            .unwrap();
        assert_eq!(stored.as_deref(), Some(a.as_str()));
    }

    fn me_scope() -> Scope {
        Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
    }

    #[test]
    fn the_same_key_in_another_scope_does_not_replay() {
        let e = env();
        let a = e
            .run_keyed(&me(), save_args("one", "preference", "personal"), "k1")
            .unwrap();
        // Another person with the same key is a new call.
        let b = e
            .run_keyed(
                &person("u2", "a1", "sp1"),
                save_args("one", "preference", "personal"),
                "k1",
            )
            .unwrap();
        assert_ne!(a, b);
        // So is the Space scope for the same person.
        let c = e
            .run_keyed(&me(), save_args("one", "preference", "space"), "k1")
            .unwrap();
        assert_ne!(a, c);
        assert_ne!(b, c);
    }

    #[test]
    fn a_refused_call_records_no_key() {
        let e = env();
        let key = "sk-live1234567890abcdefghij";
        let err = e
            .run_keyed(
                &me(),
                save_args(&format!("key {key}"), "preference", "personal"),
                "k1",
            )
            .unwrap_err();
        assert!(err.message.starts_with("memory_refused:"));
        assert!(e
            .store
            .idempotent_result("acme", &me_scope().key(), "k1")
            .unwrap()
            .is_none());
        // The key is still free for a good call.
        let a = e
            .run_keyed(&me(), save_args("fine", "preference", "personal"), "k1")
            .unwrap();
        assert!(a.starts_with("Remembered f_"));
        // A forget of a missing id records nothing either.
        let err = e
            .run_keyed(&me(), json!({"forget": "f_nope"}), "k9")
            .unwrap_err();
        assert!(err.message.starts_with("memory_not_found:"));
        assert!(e
            .store
            .idempotent_result("acme", &me_scope().key(), "k9")
            .unwrap()
            .is_none());
    }

    #[test]
    fn unused_facts_retire_before_a_remember_call_runs() {
        let e = env();
        let a = id_of(
            &e.run(&me(), save_args("old", "preference", "personal"))
                .unwrap(),
        );
        e.clock.advance(Duration::days(91));
        // The call reaches the scope key, which retires the stale fact first: a forget of it
        // answers not found, and a save of the same text makes a new fact.
        let err = e.run(&me(), json!({"forget": a})).unwrap_err();
        assert!(err.message.starts_with("memory_not_found:"));
        assert_eq!(gone_why(&e.store, "acme", &a).as_deref(), Some("unused"));
        let b = e
            .run(&me(), save_args("old", "preference", "personal"))
            .unwrap();
        assert_ne!(id_of(&b), a);
    }

    #[test]
    fn refusals_come_in_the_documented_order() {
        let e = env();
        // Secret first, so a secret in a category that is not allowed says `no secrets`.
        let err = e
            .run(
                &me(),
                save_args("sk-live1234567890abcdefghij", "health", "personal"),
            )
            .unwrap_err();
        assert_eq!(err.message, "memory_refused: no secrets (locked rule)");
        let err = e
            .run(&me(), save_args("x", "health", "personal"))
            .unwrap_err();
        assert_eq!(err.message, "memory_refused: must_not: health");
        let long = "a".repeat(301);
        let err = e
            .run(&me(), save_args(&long, "preference", "personal"))
            .unwrap_err();
        assert!(err.message.starts_with("memory_refused: text is over 300"));
        assert!(e.store.events("acme").unwrap().is_empty());
    }

    // ---- embeddings (M9) ----

    use crate::embed::testing::{config, Fake, Mode};
    use crate::embed::Embedding;

    #[test]
    fn a_save_stores_its_vector() {
        let e = env();
        let (cfg, fake) = (config(64), Fake::new(64));
        let emb = Embedding::new(&cfg, &fake, Some("k"));
        let args = save_args("I drive a red car to work", "preference", "personal");
        let a = remember_with(
            &e.store,
            &e.rules,
            &call(&me(), &args, "run1", ""),
            Some(&emb),
        )
        .unwrap();
        let id = id_of(&a);
        assert!(a.starts_with("Remembered f_"), "{a}");
        // The save is as before, and its vector is stored under the configured record.
        assert_eq!(e.store.vector_count("acme", &id), 1);
        let scope = Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        };
        assert!(e
            .store
            .has_vectors("acme", &scope.key(), "mock-embed", 64)
            .unwrap());
        assert!(e
            .store
            .pending("acme", &scope.key(), "mock-embed", 64, 32)
            .unwrap()
            .is_empty());
        assert_eq!(emb.usage().len(), 1);
        // A duplicate answers its id and sends nothing more.
        remember_with(
            &e.store,
            &e.rules,
            &call(&me(), &args, "run1", ""),
            Some(&emb),
        )
        .unwrap();
        assert_eq!(fake.request_count(), 1);
        // Forgetting sends nothing and drops the vector.
        let forget = json!({"forget": id});
        remember_with(
            &e.store,
            &e.rules,
            &call(&me(), &forget, "run1", ""),
            Some(&emb),
        )
        .unwrap();
        assert_eq!(fake.request_count(), 1);
        assert_eq!(e.store.vector_count("acme", &id), 0);
    }

    #[test]
    fn a_failed_embedding_still_saves_and_leaves_it_pending() {
        let e = env();
        let (cfg, fake) = (config(64), Fake::new(64));
        let scope = Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        };
        let plain = e.run(
            &me(),
            save_args("Reply in German", "preference", "personal"),
        );
        let same_shape = |a: &str| a.replace(a.split_whitespace().nth(1).unwrap(), "f_X");
        let plain = same_shape(&plain.unwrap());
        for mode in [
            Mode::Fail,
            Mode::Stall,
            Mode::WrongCount,
            Mode::WrongDims,
            Mode::LeakKey,
        ] {
            fake.set(mode);
            let emb = Embedding::new(&cfg, &fake, Some("k"));
            let args = save_args(
                &format!("text under {}", mode as u8),
                "preference",
                "personal",
            );
            let a = remember_with(
                &e.store,
                &e.rules,
                &call(&me(), &args, "run1", ""),
                Some(&emb),
            )
            .unwrap();
            // The same answer as without an embedder, and the fact is live.
            assert_eq!(same_shape(&a), plain, "{a}");
            let f = e.store.get("acme", &id_of(&a)).unwrap().unwrap();
            assert!(f.retired_at.is_none());
            assert_eq!(e.store.vector_count("acme", &f.id), 0);
            assert!(e
                .store
                .pending("acme", &scope.key(), "mock-embed", 64, 32)
                .unwrap()
                .iter()
                .any(|p| p.fact_id == f.id));
            // The request that was sent is reported with 0 tokens.
            assert_eq!(emb.usage(), vec![0]);
        }
        // No key: nothing sent at all, still saved.
        let before = fake.request_count();
        let emb = Embedding::new(&cfg, &fake, None);
        let args = save_args("saved with no key", "preference", "personal");
        remember_with(
            &e.store,
            &e.rules,
            &call(&me(), &args, "run1", ""),
            Some(&emb),
        )
        .unwrap();
        assert_eq!(fake.request_count(), before);
        assert!(emb.usage().is_empty());
    }
}
