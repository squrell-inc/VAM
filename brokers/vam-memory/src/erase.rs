//! The `erase` tool: the host removes memories for good. Host-only (the manifest's
//! `vam.host_only` label hides it from the model), and no text is ever logged.
//!
//! # The forms
//!
//! A call has exactly one, and the stamp must fit it; both are checked before anything is read.
//! - `{"before": ms}`: the facts of the stamped Space saved up to then, in Unix milliseconds
//!   (ME-R115). The stamp needs a Space. Messages people sent in the Space are in their own memory
//!   and stay.
//! - `{"id": "f_<ULID>"}`: one fact or message of the stamped person (ME-R514).
//! - `{"all": "agent"}`: every fact, pinned ones too, and every message in the list of the stamped
//!   agent (ME-R515). What that agent was told and is shared now is in About you and stays. The
//!   time is kept for that list, and `ingest` refuses a message for it that was sent up to then
//!   (ME-R516).
//! - `{"all": "about_you"}`: every About you fact, and the person's messages of the runs that saved
//!   them.
//!
//! `id` and `all` take no other argument. Their stamp is the one of `change`: the tenant, the
//! person and `urn:vam:host:me` or an agent, with no Space, run source or App. The person comes
//! from the stamp alone, and a memory keeps its own agent, whatever the stamp's says.
//! `{"all": "agent"}` needs an agent: `urn:vam:host:me` is refused there.
//!
//! The Invoke's `idempotency_key` is the host's digest of the person's key, the route and the id
//! or filter (ME-R517). With `id` and `all` it is kept under the person's About you key with ids
//! and the count only, in the transaction of the delete, also when the list was empty. The same
//! key again deletes nothing, also what was saved since, and gives the first answer. A refused
//! call keeps nothing. `before` takes no key: asked again, it finds nothing.
//!
//! # Answers
//!
//! An answer comes only when the words are off the disk.
//! - `before`: `{"result": "Erased <n>"}`.
//! - `id`: `{"deleted": n, "result": "Forgot f_<id> (<scope>)"}`. `n` counts the memory and the
//!   messages that went with it (ME-R109); a message takes nothing with it. `<scope>` is
//!   `personal` or `about_you`.
//! - `all`: `{"deleted": n}`, `0` for a list that is empty or that nobody knows. A fact past its
//!   unused days is on no list: it goes as expired and is not counted.
//!
//! A removal that an earlier call could not finish is finished by the next one. Asked again with
//! the same key or another, a delete or a forget that was not answered gives the count of what
//! went then.
//!
//! # Refusals
//!
//! The message starts with one of:
//! - `memory_bad_request:`, for arguments that are not one form.
//! - `memory_scope_refused:`, for a stamp that does not fit the form.
//! - `memory_not_found:`, by id: the same for an unknown, gone or expired id, another person's and
//!   a Space fact.
//! - `memory_unavailable:`. The delete may have been made; the same call again finishes it
//!   (ME-R518).

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::change::{own_fact, own_list};
use crate::error::{MemoryError, ToolError};
use crate::gate::Caller;
use crate::list::{person_gate, ALL_AGENTS};
use crate::store::{tenant_db_path, tenants, valid_tenant, Delete, Scope, Store};

/// One `erase` Invoke: the host-stamped caller, the arguments and the idempotency key (empty when
/// none).
pub struct EraseCall<'a> {
    pub caller: &'a Caller,
    pub args: &'a Value,
    pub idempotency_key: &'a str,
}

/// The one thing a call asks for.
enum Form<'a> {
    Space(DateTime<Utc>),
    One(&'a str),
    AgentList,
    AboutYou,
}

/// A refusal names the argument's rule, never its value.
fn parse(args: &Value) -> Result<Form<'_>, ToolError> {
    let args = args
        .as_object()
        .ok_or_else(|| ToolError::bad_request("the arguments must be an object"))?;
    let given = |name: &str| args.get(name).filter(|v| !v.is_null());
    let alone = |name: &str| {
        if args.iter().any(|(k, v)| k != name && !v.is_null()) {
            return Err(ToolError::bad_request("`erase` takes no such argument"));
        }
        Ok(())
    };
    match (given("before"), given("id"), given("all")) {
        // A Space erase takes its Space from the stamp and reads no other name.
        (Some(before), None, None) => Ok(Form::Space(before_arg(before)?)),
        (None, Some(id), None) => {
            alone("id")?;
            let id = id.as_str().map(str::trim).filter(|id| !id.is_empty());
            id.map(Form::One)
                .ok_or_else(|| ToolError::bad_request("`id` must be an id"))
        }
        (None, None, Some(all)) => {
            alone("all")?;
            match all.as_str() {
                Some("agent") => Ok(Form::AgentList),
                Some("about_you") => Ok(Form::AboutYou),
                _ => Err(ToolError::bad_request("`all` is `agent` or `about_you`")),
            }
        }
        _ => Err(ToolError::bad_request(
            "`erase` takes exactly one of `before`, `id` and `all`",
        )),
    }
}

fn before_arg(value: &Value) -> Result<DateTime<Utc>, ToolError> {
    value
        .as_f64()
        .filter(|ms| ms.fract() == 0.0 && *ms >= 0.0)
        .and_then(|ms| DateTime::from_timestamp_millis(ms as i64))
        .ok_or_else(|| ToolError::bad_request("`before` must be a time in milliseconds"))
}

/// Run one `erase` call.
pub fn erase(store: &Store, call: &EraseCall<'_>) -> Result<Value, ToolError> {
    match parse(call.args)? {
        Form::Space(before) => erase_space(store, call.caller, before),
        form => delete(store, call, &form),
    }
}

/// Remove every fact of the stamped Space saved up to `before` and answer `Erased <n>`; asked
/// again, `Erased 0`.
fn erase_space(store: &Store, caller: &Caller, before: DateTime<Utc>) -> Result<Value, ToolError> {
    if !valid_tenant(&caller.tenant) {
        return Err(MemoryError::BadTenant.into());
    }
    if caller.space.is_empty() {
        return Err(ToolError::scope_refused("the caller has no Space"));
    }
    let erased = |n: usize| Ok(json!({ "result": format!("Erased {n}") }));
    // A node that never saved anything has no file, and this makes none.
    if !tenants(store.state_dir())?.contains(&caller.tenant) {
        return erased(0);
    }
    if !store.finish_removals(&caller.tenant)? {
        return Err(MemoryError::Unfinished.into());
    }
    let scope = Scope::Space {
        space_id: caller.space.clone(),
    };
    erased(store.erase(&caller.tenant, &scope, before)?)
}

/// The key a person's delete is kept under: their About you key and the host's digest.
fn kept_under(caller: &Caller) -> String {
    Scope::AboutYou {
        user_id: caller.user.clone(),
        agent_urn: String::new(),
    }
    .key()
}

/// A person's own delete, by id or of a whole list.
fn delete(store: &Store, call: &EraseCall<'_>, form: &Form<'_>) -> Result<Value, ToolError> {
    let caller = call.caller;
    person_gate(caller)?;
    if matches!(form, Form::AgentList) && caller.agent == ALL_AGENTS {
        return Err(ToolError::scope_refused(
            "`{all: \"agent\"}` needs one agent in the stamp",
        ));
    }
    let tenant = caller.tenant.as_str();
    let id = match form {
        Form::One(id) => Some(*id),
        _ => None,
    };
    // By id there is nothing to find in a tenant that never saved, and no file is made for it. A
    // list's key is written all the same.
    if id.is_some() {
        let path = tenant_db_path(store.state_dir(), tenant);
        if !path.try_exists().map_err(|e| MemoryError::io(&path, e))? {
            return Err(ToolError::not_found());
        }
    }
    // ME-R108: what an earlier call left is finished first.
    let finished = store.finish_removals(tenant)?;
    let under = kept_under(caller);
    let key = (!call.idempotency_key.is_empty()).then_some((under.as_str(), call.idempotency_key));
    if let Some((under, key)) = key {
        if let Some((count, counted)) = store.kept_result(tenant, under, key)? {
            // ME-R518: the words of what went may still be on the disk.
            if !finished {
                return Err(MemoryError::Unfinished.into());
            }
            store.told(tenant, &counted)?;
            let count = count
                .parse()
                .map_err(|_| MemoryError::Internal("a delete's key holds no count".into()))?;
            return match id {
                Some(id) => {
                    let from = store.removed_from(tenant, id)?;
                    forgot(caller, id, count, from.as_deref())
                }
                None => Ok(json!({ "deleted": count })),
            };
        }
    }
    let list = match form {
        Form::AgentList => Some(Scope::Personal {
            user_id: caller.user.clone(),
            agent_urn: caller.agent.clone(),
        }),
        Form::AboutYou => Some(Scope::AboutYou {
            user_id: caller.user.clone(),
            agent_urn: String::new(),
        }),
        _ => None,
    };
    let what = match (&list, id) {
        (Some(list), _) => {
            // A fact past its unused days is on no list: it goes as expired and is not counted.
            // A rewrite that fails here is seen below.
            let _ = store.retire_unused(tenant, list);
            Delete::List(list)
        }
        (None, Some(id)) => match own_fact(store, caller, id) {
            Ok(_) => Delete::One(id),
            Err(e) if e == ToolError::not_found() => Delete::Gone(id),
            Err(e) => return Err(e),
        },
        (None, None) => return Err(ToolError::bad_request("`erase` names nothing")),
    };
    let Some(gone) = store.delete_own(tenant, &caller.user, what, key)? else {
        // What could not be finished may be the words of this id.
        if !finished {
            return Err(MemoryError::Unfinished.into());
        }
        return Err(ToolError::not_found());
    };
    // With nothing taken, the words of an earlier removal may still be there.
    if !store.finish_removals(tenant)? {
        return Err(MemoryError::Unfinished.into());
    }
    match id {
        Some(id) => {
            let from = gone.iter().find(|(gone, _)| gone == id);
            forgot(caller, id, gone.len(), from.map(|(_, key)| key.as_str()))
        }
        None => Ok(json!({ "deleted": gone.len() })),
    }
}

/// The count, and the words of a forget beside it, from which the host reads the id.
fn forgot(caller: &Caller, id: &str, count: usize, from: Option<&str>) -> Result<Value, ToolError> {
    let list = from
        .and_then(|key| own_list(caller, key))
        .ok_or_else(ToolError::not_found)?;
    Ok(json!({
        "deleted": count,
        "result": format!("Forgot {id} ({})", list.kind()),
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::SeqCst;

    use super::*;
    use crate::clock::Clock;
    use crate::ingest::{ingest, IngestCall};
    use crate::list::ALL_AGENTS;
    use crate::remember::remember;
    use crate::rules::Rules;
    use crate::store::removal_tests::files_with;
    use crate::store::tests_support::{gone_why, store};
    use crate::testkit::{call, capture_logs, person};

    fn save(s: &Store, who: &Caller, text: &str, scope: &str) -> String {
        let args =
            json!({"text": text, "category": "preference", "scope": scope, "keep_both": true});
        let answer = remember(s, &Rules::default(), &call(who, &args, "run1", "")).unwrap();
        answer.split_whitespace().nth(1).unwrap().to_string()
    }

    /// A Space erase's words.
    fn erase_as(s: &Store, who: &Caller, args: &Value) -> Result<String, ToolError> {
        let out = run(s, who, args, "")?;
        Ok(out["result"].as_str().unwrap().to_string())
    }

    fn run(s: &Store, who: &Caller, args: &Value, key: &str) -> Result<Value, ToolError> {
        let call = EraseCall {
            caller: who,
            args,
            idempotency_key: key,
        };
        erase(s, &call)
    }

    fn live(s: &Store, id: &str) -> bool {
        s.get("acme", id).unwrap().is_some()
    }

    /// The call as vamd sends it: a Space, and values that name no person and no agent.
    fn host(space: &str) -> Caller {
        person("host", "host", space)
    }

    #[test]
    fn only_the_stamped_space_is_erased() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let (ana, ben) = (person("u1", "a1", "sp1"), person("u2", "a2", "sp1"));
        let gone = [
            save(&s, &ana, "Berth at Otterriver", "space"),
            save(&s, &ben, "Desk at Ibisfloor", "space"),
        ];
        let pin = json!({ "pin": gone[0] });
        remember(&s, &Rules::default(), &call(&ana, &pin, "run1", "")).unwrap();
        let personal = save(&s, &ana, "Lunch at noon", "personal");
        let elsewhere = save(&s, &person("u1", "a1", "sp2"), "Tea at four", "space");
        let said = json!({"text": "My boat is red", "said_at": "2025-12-31T23:00:00Z"});
        let message = IngestCall {
            caller: &ana,
            args: &said,
            run_id: "run1",
            idempotency_key: "",
        };
        let message = ingest(&s, &Rules::default(), &message)
            .unwrap()
            .replace("Ingested ", "");
        // The arguments name another Space; the stamp decides.
        let args = json!({"before": clock.now().timestamp_millis(), "space_id": "sp2"});
        let (answer, log) = capture_logs(|| erase_as(&s, &host("sp1"), &args).unwrap());
        assert_eq!(answer, "Erased 2");
        for id in &gone {
            assert!(!live(&s, id));
            assert_eq!(gone_why(&s, "acme", id).as_deref(), Some("erased"));
        }
        for word in ["Otterriver", "otterriver", "Ibisfloor", "ibisfloor"] {
            assert!(files_with(d.path(), word).is_empty(), "{word}");
            assert!(!log.contains(word), "{word} leaked into the log: {log}");
        }
        for id in [&personal, &elsewhere, &message] {
            assert!(live(&s, id));
        }
    }

    #[test]
    fn a_later_fact_stays() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let who = person("u1", "a1", "sp1");
        let old = save(&s, &who, "Berth at Otterriver", "space");
        let before = clock.now().timestamp_millis();
        clock.advance(chrono::Duration::milliseconds(1));
        let new = save(&s, &who, "Desk at Ibisfloor", "space");
        let answer = erase_as(&s, &host("sp1"), &json!({ "before": before })).unwrap();
        assert_eq!(answer, "Erased 1");
        assert!(!live(&s, &old) && live(&s, &new));
    }

    #[test]
    fn twice_is_the_same_as_once() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        save(
            &s,
            &person("u1", "a1", "sp1"),
            "Berth at Otterriver",
            "space",
        );
        let args = json!({"before": clock.now().timestamp_millis()});
        // Words that are still on the disk are not erased yet.
        let fail = &s.fail_rewrite;
        fail.store(true, std::sync::atomic::Ordering::SeqCst);
        for _ in 0..2 {
            let err = erase_as(&s, &host("sp1"), &args).unwrap_err();
            assert!(err.message.starts_with("memory_unavailable:"), "{err:?}");
        }
        fail.store(false, std::sync::atomic::Ordering::SeqCst);
        for _ in 0..2 {
            assert_eq!(erase_as(&s, &host("sp1"), &args).unwrap(), "Erased 0");
            assert!(files_with(d.path(), "Otterriver").is_empty());
        }
        let n = s.events("acme").unwrap().len();
        erase_as(&s, &host("sp1"), &args).unwrap();
        assert_eq!(s.events("acme").unwrap().len(), n);
    }

    #[test]
    fn a_call_without_a_space_or_a_time_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let refused = |who: &Caller, args: Value, code: &str| {
            let err = erase_as(&s, who, &args).unwrap_err();
            assert!(err.message.starts_with(code), "{args}: {err:?}");
        };
        refused(&host(""), json!({"before": 1}), "memory_scope_refused:");
        for args in [
            json!({}),
            json!({"before": "1"}),
            json!({"before": -1}),
            json!({"before": 1.5}),
            json!({"before": 1e300}),
        ] {
            refused(&host("sp1"), args, "memory_bad_request:");
        }
        // No file is made for a tenant that has none.
        let answer = erase_as(&s, &host("sp1"), &json!({"before": 1})).unwrap();
        assert_eq!(answer, "Erased 0");
        assert!(tenants(d.path()).unwrap().is_empty());
    }

    /// The call as vamd sends it for a person: no agent of their own, no Space and no thread.
    fn me(user: &str) -> Caller {
        let mut c = person(user, ALL_AGENTS, "");
        c.thread.clear();
        c
    }

    fn pin(s: &Store, who: &Caller, id: &str) {
        let args = json!({ "pin": id });
        remember(s, &Rules::default(), &call(who, &args, "run1", "")).unwrap();
    }

    fn save_run(s: &Store, who: &Caller, text: &str, scope: &str, run: &str) -> String {
        let args =
            json!({"text": text, "category": "preference", "scope": scope, "keep_both": true});
        let answer = remember(s, &Rules::default(), &call(who, &args, run, "")).unwrap();
        answer.split_whitespace().nth(1).unwrap().to_string()
    }

    fn say(s: &Store, who: &Caller, text: &str, run: &str) -> String {
        try_say(s, who, text, run).unwrap()
    }

    fn try_say(s: &Store, who: &Caller, text: &str, run: &str) -> Result<String, ToolError> {
        let args = json!({"text": text, "said_at": s.clock().now().to_rfc3339()});
        let call = IngestCall {
            caller: who,
            args: &args,
            run_id: run,
            idempotency_key: "",
        };
        ingest(s, &Rules::default(), &call).map(|a| a.replace("Ingested ", ""))
    }

    fn delete(s: &Store, user: &str, id: &str, key: &str) -> Result<Value, ToolError> {
        run(s, &me(user), &json!({ "id": id }), key)
    }

    fn forgot(id: &str, scope: &str, count: usize) -> Value {
        json!({"deleted": count, "result": format!("Forgot {id} ({scope})")})
    }

    fn event_count(s: &Store) -> usize {
        s.events("acme").unwrap().len()
    }

    #[test]
    fn an_id_takes_its_messages_along() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let (one, two) = (person("ana", "a1", ""), person("ana", "a2", ""));
        let said = say(&s, &one, "Keep Otterriver in mind", "run7");
        let also = say(&s, &one, "And Ibisfloor", "run7");
        let other = say(&s, &one, "Another day", "run8");
        let theirs = say(&s, &person("ben", "a1", ""), "Ben in the same run", "run7");
        let fact = save_run(&s, &one, "Berth at Otterriver", "personal", "run7");
        let beside = save_run(&s, &one, "Tea at four", "personal", "run7");
        pin(&s, &one, &fact);
        let elsewhere = say(&s, &two, "To the other agent", "run9");
        let (out, log) = capture_logs(|| delete(&s, "ana", &fact, "k1").unwrap());
        assert_eq!(out, forgot(&fact, "personal", 3));
        for id in [&fact, &said, &also] {
            assert!(!live(&s, id));
            assert_eq!(gone_why(&s, "acme", id).as_deref(), Some("forgotten"));
        }
        for id in [&beside, &other, &theirs, &elsewhere] {
            assert!(live(&s, id));
        }
        for word in ["Ibisfloor", "ibisfloor"] {
            assert!(files_with(d.path(), word).is_empty(), "{word}");
        }
        assert!(!log.contains("tterriver"), "{log}");
        // Messages of that run that arrive later are refused.
        let e = try_say(&s, &one, "Once more", "run7").unwrap_err();
        assert!(e.message.starts_with("memory_refused:"), "{e:?}");
        assert_eq!(delete(&s, "ana", &fact, "k1").unwrap(), out);
        assert_eq!(
            delete(&s, "ana", &fact, "k2").unwrap_err(),
            ToolError::not_found()
        );
    }

    #[test]
    fn a_message_leaves_the_facts() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        let said = say(&s, &who, "Keep this in mind", "run7");
        let also = say(&s, &who, "And this", "run7");
        let fact = save_run(&s, &who, "Berth at Otterriver", "personal", "run7");
        assert_eq!(
            delete(&s, "ana", &said, "k1").unwrap(),
            forgot(&said, "personal", 1)
        );
        assert!(!live(&s, &said));
        assert!(live(&s, &fact) && live(&s, &also));
        // Its run goes on keeping messages.
        assert!(try_say(&s, &who, "Once more", "run7").is_ok());
    }

    #[test]
    fn about_you_off_still_deletes() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        let shared = save(&s, &who, "Berth at Otterriver", "about_you");
        // The rules are not read: the same call whether About you is on or off.
        let mut rules = Rules::default();
        rules.max_facts.about_you = 0;
        let broker = crate::broker::MemoryBroker::new(s, rules);
        let mut request = vam_spec::v1::InvokeRequest {
            tool_name: crate::tools::ERASE.into(),
            caller_context: Some(vam_spec::v1::CallerContext {
                tenant_id: "acme".into(),
                user_id: "ana".into(),
                agent_urn: ALL_AGENTS.into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let id = prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(shared.clone())),
        };
        request.args = Some(prost_types::Struct {
            fields: [("id".to_string(), id)].into(),
        });
        let out = broker.run(&request).unwrap();
        assert_eq!(out["deleted"], 1);
        assert_eq!(out["result"], format!("Forgot {shared} (about_you)"));
        assert!(!live(broker.store(), &shared));
    }

    #[test]
    fn an_id_that_is_not_the_persons_is_not_found() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let ben = person("ben", "a1", "sp1");
        let mine = person("ana", "a1", "sp1");
        let mut elsewhere = person("ana", "a1", "");
        elsewhere.tenant = "other".into();
        let old = save(&s, &mine, "Unused", "personal");
        clock.advance(chrono::Duration::days(91));
        let foreign = [
            save(&s, &ben, "Ben alone", "personal"),
            save(&s, &ben, "Ben shared", "about_you"),
            say(&s, &ben, "Ben said", "run1"),
            save(&s, &mine, "For the Space", "space"),
            save(&s, &person("anna", "a1", ""), "Anna alone", "personal"),
            save(&s, &elsewhere, "Ana elsewhere", "personal"),
            old,
            "f_01JUNKNOWN0000000000000000".to_string(),
            "nonsense".to_string(),
        ];
        let before = event_count(&s);
        for id in &foreign {
            let e = delete(&s, "ana", id, "k1").unwrap_err();
            assert_eq!(e, ToolError::not_found(), "{id}");
        }
        assert_eq!(event_count(&s), before);
        // A refused call keeps no key, and a tenant without a file gets none.
        assert_eq!(
            s.kept_result("acme", &kept_under(&me("ana")), "k1")
                .unwrap(),
            None
        );
        let mut new = me("ana");
        new.tenant = "new".into();
        let e = run(&s, &new, &json!({"id": foreign[0]}), "k1").unwrap_err();
        assert_eq!(e, ToolError::not_found());
        assert!(!tenant_db_path(d.path(), "new").exists());
    }

    #[test]
    fn a_call_has_one_form() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let id = save(&s, &person("ana", "a1", ""), "Ana likes tea", "personal");
        let before = event_count(&s);
        for args in [
            json!([]),
            json!({}),
            json!({"id": null}),
            json!({"id": id, "before": 1}),
            json!({"id": id, "user": "ben"}),
            json!({"id": 1}),
            json!({"id": " "}),
        ] {
            for who in [me("ana"), host("sp1")] {
                let e = run(&s, &who, &args, "").unwrap_err();
                assert!(
                    e.message.starts_with("memory_bad_request:"),
                    "{args}: {e:?}"
                );
            }
        }
        assert_eq!(event_count(&s), before);
    }

    #[test]
    fn a_space_call_reaches_no_person() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let who = person("ana", "a1", "sp1");
        let kept = [
            save(&s, &who, "Lunch at noon", "personal"),
            save(&s, &who, "Tea at four", "about_you"),
            say(&s, &who, "My boat is red", "run1"),
        ];
        let before = json!({"before": clock.now().timestamp_millis()});
        // As vamd sends it, and with a person in the stamp.
        for caller in [host("sp1"), who] {
            assert_eq!(erase_as(&s, &caller, &before).unwrap(), "Erased 0");
        }
        // With no Space it does nothing, so it cannot do the other forms' work.
        let e = run(&s, &me("ana"), &before, "").unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        for id in &kept {
            assert!(live(&s, id));
        }
    }

    #[test]
    fn a_persons_call_reaches_no_space() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "sp1");
        let in_space = save(&s, &who, "Berth at Otterriver", "space");
        let own = save(&s, &who, "Lunch at noon", "personal");
        let before = event_count(&s);
        let mut triggered = me("ana");
        triggered.run_source = "broker:vam.schedule".into();
        let mut app = me("ana");
        app.app_id = "app_1".into();
        let mut with_space = me("ana");
        with_space.space = "sp1".into();
        let mut no_agent = me("ana");
        no_agent.agent.clear();
        let mut bad_tenant = me("ana");
        bad_tenant.tenant = "../acme".into();
        for caller in [triggered, app, with_space, no_agent, bad_tenant, me("")] {
            for id in [&in_space, &own] {
                let e = run(&s, &caller, &json!({ "id": id }), "k1").unwrap_err();
                assert!(
                    e.message.starts_with("memory_scope_refused:"),
                    "{caller:?}: {e:?}"
                );
            }
        }
        // The Space's fact is nobody's own, not even its writer's.
        let e = delete(&s, "ana", &in_space, "k1").unwrap_err();
        assert_eq!(e, ToolError::not_found());
        assert_eq!(event_count(&s), before);
    }

    #[test]
    fn an_unfinished_delete_is_finished_when_asked_again() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        // Each with its words, a message of its run and the count its delete must give.
        let made = |text: &str, run: &str| {
            say(&s, &who, &format!("Said {text}"), run);
            save_run(&s, &who, text, "personal", run)
        };
        let facts = [made("Otterriver", "run1"), made("Ibisfloor", "run2")];
        let message = say(&s, &who, "Herongate", "run3");
        let cases = [
            (&facts[0], 2, "Otterriver"),
            (&facts[1], 2, "Ibisfloor"),
            (&message, 1, "Herongate"),
        ];
        for (i, (id, count, word)) in cases.into_iter().enumerate() {
            let first = format!("first-{i}");
            s.fail_rewrite.store(true, SeqCst);
            // The second ask finds the key, the third has another.
            for key in [first.as_str(), &first, "other"] {
                let e = delete(&s, "ana", id, key).unwrap_err();
                assert!(e.message.starts_with("memory_unavailable:"), "{e:?}");
            }
            assert!(!live(&s, id));
            s.fail_rewrite.store(false, SeqCst);
            // Another person learns nothing of it.
            let e = delete(&s, "ben", id, "bens").unwrap_err();
            assert_eq!(e, ToolError::not_found());
            // By another key or the first one: the case's turn decides which comes first.
            let key = if i == 1 { "second" } else { &first };
            let out = delete(&s, "ana", id, key).unwrap();
            assert_eq!(out, forgot(id, "personal", count), "{i}");
            assert!(files_with(d.path(), word).is_empty(), "{word}");
            // It has been said, so a further key finds nothing, and the first key its answer.
            let e = delete(&s, "ana", id, "third").unwrap_err();
            assert_eq!(e, ToolError::not_found());
            assert_eq!(delete(&s, "ana", id, &first).unwrap(), out);
        }
    }

    #[test]
    fn an_unfinished_forget_is_answered_to_a_delete() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        say(&s, &who, "Keep this in mind", "run1");
        let fact = save_run(&s, &who, "Berth at Otterriver", "personal", "run1");
        let forget = json!({ "forget": fact });
        s.fail_rewrite.store(true, SeqCst);
        assert!(remember(&s, &Rules::default(), &call(&who, &forget, "run2", "")).is_err());
        s.fail_rewrite.store(false, SeqCst);
        let out = delete(&s, "ana", &fact, "k1").unwrap();
        assert_eq!(out, forgot(&fact, "personal", 2));
        assert_eq!(delete(&s, "ana", &fact, "k1").unwrap(), out);
    }

    fn delete_list(s: &Store, caller: &Caller, all: &str, key: &str) -> Result<Value, ToolError> {
        run(s, caller, &json!({ "all": all }), key)
    }

    /// The stamp of a delete of one agent's list.
    fn me_and(user: &str, agent: &str) -> Caller {
        let mut c = me(user);
        c.agent = agent.into();
        c
    }

    fn deleted(count: usize) -> Value {
        json!({ "deleted": count })
    }

    #[test]
    fn one_agents_list_goes_and_no_other() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let (one, two) = (person("ann", "a1", "sp1"), person("ann", "a2", "sp1"));
        save(&s, &one, "Unused", "personal");
        clock.advance(chrono::Duration::days(91));
        let gone = [
            save(&s, &one, "Lunch at noon", "personal"),
            save(&s, &one, "Tea at four", "personal"),
            say(&s, &one, "My boat is red", "run1"),
        ];
        pin(&s, &one, &gone[0]);
        let kept = [
            save(&s, &two, "Of the other agent", "personal"),
            say(&s, &two, "To the other agent", "run2"),
            save_run(&s, &one, "Shared since", "about_you", "run1"),
            save(&s, &one, "For the Space", "space"),
            save(&s, &person("anna", "a1", ""), "Anna's", "personal"),
            save(&s, &person("ben", "a1", ""), "Ben's", "personal"),
        ];
        // The fact past its days goes too, and is not counted.
        let out = delete_list(&s, &me_and("ann", "a1"), "agent", "k1").unwrap();
        assert_eq!(out, deleted(3));
        for id in &gone {
            assert!(!live(&s, id));
            assert_eq!(gone_why(&s, "acme", id).as_deref(), Some("forgotten"));
        }
        for id in &kept {
            assert!(live(&s, id), "{id}");
        }
        assert!(files_with(d.path(), "Unused").is_empty());
        // An agent nobody knows has an empty list.
        let out = delete_list(&s, &me_and("ann", "a9"), "agent", "k2").unwrap();
        assert_eq!(out, deleted(0));
    }

    #[test]
    fn about_you_goes_with_its_messages() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let (one, two) = (person("ana", "a1", ""), person("ana", "a2", ""));
        let gone = [
            say(&s, &one, "Keep this for all", "run1"),
            say(&s, &one, "And this", "run1"),
            save_run(&s, &one, "Lunch at noon", "about_you", "run1"),
            say(&s, &two, "For all too", "run2"),
            save_run(&s, &two, "Tea at four", "about_you", "run2"),
            save_run(&s, &two, "Desk by the door", "about_you", "run2"),
        ];
        pin(&s, &one, &gone[2]);
        let kept = [
            save_run(&s, &one, "Of one agent", "personal", "run1"),
            say(&s, &one, "Another day", "run3"),
            save(&s, &person("ben", "a1", ""), "Ben's", "about_you"),
        ];
        let out = delete_list(&s, &me("ana"), "about_you", "k1").unwrap();
        assert_eq!(out, deleted(6));
        for id in &gone {
            assert!(!live(&s, id), "{id}");
        }
        for id in &kept {
            assert!(live(&s, id), "{id}");
        }
        // Later messages of the runs that saved them are refused.
        for (who, run) in [(&one, "run1"), (&two, "run2")] {
            let e = try_say(&s, who, "Once more", run).unwrap_err();
            assert!(e.message.starts_with("memory_refused:"), "{e:?}");
        }
    }

    #[test]
    fn all_agents_at_once_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let mut new = me("ana");
        new.tenant = "new".into();
        let e = delete_list(&s, &new, "agent", "k1").unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        assert!(!tenant_db_path(d.path(), "new").exists());
        let id = save(&s, &person("ana", "a1", ""), "Ana likes tea", "personal");
        let e = delete_list(&s, &me("ana"), "agent", "k1").unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        assert!(live(&s, &id));
        assert_eq!(
            s.kept_result("acme", &kept_under(&me("ana")), "k1")
                .unwrap(),
            None
        );
        for args in [
            json!({"all": "agents"}),
            json!({"all": true}),
            json!({"all": "agent", "kind": "fact"}),
            json!({"all": "agent", "q": "tea"}),
            json!({"all": "about_you", "id": id}),
            json!({"all": "about_you", "before": 1}),
        ] {
            let e = run(&s, &me_and("ana", "a1"), &args, "k1").unwrap_err();
            assert!(
                e.message.starts_with("memory_bad_request:"),
                "{args}: {e:?}"
            );
        }
        // A stamp that does not fit, in both forms.
        for all in ["agent", "about_you"] {
            let mut with_space = me_and("ana", "a1");
            with_space.space = "sp1".into();
            let mut app = me_and("ana", "a1");
            app.app_id = "app_1".into();
            for caller in [with_space, app, me_and("", "a1")] {
                let e = delete_list(&s, &caller, all, "k1").unwrap_err();
                assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
            }
        }
        assert!(live(&s, &id));
    }

    #[test]
    fn no_file_holds_the_words_after_a_list_is_deleted() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        say(&s, &who, "My boat is the Heronlake", "run1");
        save(&s, &who, "Berth at Otterriver", "personal");
        say(&s, &who, "Keep the Egretcorner", "run2");
        save_run(&s, &who, "Desk at Ibisfloor", "about_you", "run2");
        let words = ["Heronlake", "Otterriver", "Egretcorner", "Ibisfloor"];
        let on_disk = |word: &str| {
            !files_with(d.path(), word).is_empty()
                || !files_with(d.path(), &word.to_lowercase()).is_empty()
        };
        assert!(words.iter().all(|w| on_disk(w)));
        let ((), log) = capture_logs(|| {
            delete_list(&s, &me("ana"), "about_you", "k1").unwrap();
            assert!(!on_disk("Egretcorner") && !on_disk("Ibisfloor"));
            delete_list(&s, &me_and("ana", "a1"), "agent", "k2").unwrap();
        });
        for word in words {
            assert!(!on_disk(word), "{word}");
            assert!(!log.contains(&word[1..]), "{word}: {log}");
        }
    }

    #[test]
    fn a_list_goes_in_one_step_with_its_key() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        let kept = [
            save(&s, &who, "Lunch at noon", "personal"),
            say(&s, &who, "My boat is red", "run1"),
        ];
        let before = event_count(&s);
        s.with_conn("acme", |c| {
            Ok(c.execute_batch(
                "CREATE TRIGGER boom BEFORE INSERT ON idempotency \
                 BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )?)
        })
        .unwrap();
        let e = delete_list(&s, &me_and("ana", "a1"), "agent", "k1").unwrap_err();
        assert!(e.message.starts_with("memory_unavailable:"), "{e:?}");
        assert_eq!(event_count(&s), before);
        assert!(kept.iter().all(|id| live(&s, id)));
        // Nor is the list marked as deleted.
        let list = Scope::Personal {
            user_id: "ana".into(),
            agent_urn: "a1".into(),
        };
        let long_ago = s.clock().now() - chrono::Duration::hours(1);
        assert!(!s.deleted_since("acme", &list, long_ago).unwrap());
    }

    #[test]
    fn a_repeated_delete_answers_the_first_count() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        for (all, scope, caller) in [
            ("agent", "personal", me_and("ana", "a1")),
            ("about_you", "about_you", me("ana")),
        ] {
            save(&s, &who, &format!("First of {all}"), scope);
            save(&s, &who, &format!("Second of {all}"), scope);
            let first = format!("first-{all}");
            assert_eq!(delete_list(&s, &caller, all, &first).unwrap(), deleted(2));
            let since = save(&s, &who, &format!("Saved since, {all}"), scope);
            assert_eq!(delete_list(&s, &caller, all, &first).unwrap(), deleted(2));
            assert!(live(&s, &since));
            // Another key is another call.
            let other = format!("other-{all}");
            assert_eq!(delete_list(&s, &caller, all, &other).unwrap(), deleted(1));
            assert!(!live(&s, &since));
        }
        // By id too, and the key is the person's own.
        let id = save(&s, &who, "Alone", "personal");
        let out = delete(&s, "ana", &id, "by-id").unwrap();
        assert_eq!(out, forgot(&id, "personal", 1));
        assert_eq!(delete(&s, "ana", &id, "by-id").unwrap(), out);
        let e = delete(&s, "ben", &id, "by-id").unwrap_err();
        assert_eq!(e, ToolError::not_found());
    }

    #[test]
    fn a_repeated_empty_delete_deletes_nothing_new() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        // A tenant that never saved anything keeps the key all the same.
        assert!(tenants(d.path()).unwrap().is_empty());
        let (agent, everyone) = (me_and("ana", "a1"), me("ana"));
        assert_eq!(delete_list(&s, &agent, "agent", "k1").unwrap(), deleted(0));
        assert_eq!(
            delete_list(&s, &everyone, "about_you", "k2").unwrap(),
            deleted(0)
        );
        let who = person("ana", "a1", "");
        let since = [
            save(&s, &who, "Lunch at noon", "personal"),
            save(&s, &who, "Tea at four", "about_you"),
        ];
        assert_eq!(delete_list(&s, &agent, "agent", "k1").unwrap(), deleted(0));
        assert_eq!(
            delete_list(&s, &everyone, "about_you", "k2").unwrap(),
            deleted(0)
        );
        assert!(since.iter().all(|id| live(&s, id)));
    }

    #[test]
    fn an_unfinished_list_delete_is_finished_when_asked_again() {
        for (all, scope, caller) in [
            ("agent", "personal", me_and("ana", "a1")),
            ("about_you", "about_you", me("ana")),
        ] {
            for again in ["k1", "k2"] {
                let d = tempfile::tempdir().unwrap();
                let (s, _) = store(d.path());
                let who = person("ana", "a1", "");
                say(&s, &who, "Said Otterriver", "run1");
                save_run(&s, &who, "Berth at Otterriver", scope, "run1");
                s.fail_rewrite.store(true, SeqCst);
                for key in ["k1", "k1", "k9"] {
                    let e = delete_list(&s, &caller, all, key).unwrap_err();
                    assert!(e.message.starts_with("memory_unavailable:"), "{e:?}");
                }
                s.fail_rewrite.store(false, SeqCst);
                let out = delete_list(&s, &caller, all, again).unwrap();
                assert_eq!(out, deleted(2), "{all} {again}");
                assert!(files_with(d.path(), "Otterriver").is_empty());
                // It has been said.
                assert_eq!(delete_list(&s, &caller, all, "k3").unwrap(), deleted(0));
                assert_eq!(delete_list(&s, &caller, all, again).unwrap(), out);
            }
        }
    }

    /// A forget in a chat whose rewrite fails, so it is not answered.
    fn forget_unanswered(s: &Store, who: &Caller, id: &str) {
        let args = json!({ "forget": id });
        s.fail_rewrite.store(true, SeqCst);
        assert!(remember(s, &Rules::default(), &call(who, &args, "run9", "")).is_err());
        s.fail_rewrite.store(false, SeqCst);
    }

    fn forget_again(s: &Store, who: &Caller, id: &str) {
        let args = json!({ "forget": id });
        let out = remember(s, &Rules::default(), &call(who, &args, "run9", "")).unwrap();
        assert!(out.starts_with("Forgot"), "{out}");
    }

    #[test]
    fn a_forget_of_one_leaves_the_messages_of_a_list_delete() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        say(&s, &who, "Said Otterriver", "run1");
        let first = save_run(&s, &who, "Berth at Otterriver", "about_you", "run1");
        say(&s, &who, "Said Ibisfloor", "run2");
        save_run(&s, &who, "Desk at Ibisfloor", "about_you", "run2");
        s.fail_rewrite.store(true, SeqCst);
        assert!(delete_list(&s, &me("ana"), "about_you", "k1").is_err());
        s.fail_rewrite.store(false, SeqCst);
        forget_again(&s, &who, &first);
        // The other fact and both messages.
        let out = delete_list(&s, &me("ana"), "about_you", "k2").unwrap();
        assert_eq!(out, deleted(3));
    }

    #[test]
    fn a_retried_delete_keeps_what_it_did_not_count() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        say(&s, &who, "Said Otterriver", "run1");
        let fact = save_run(&s, &who, "Berth at Otterriver", "about_you", "run1");
        forget_unanswered(&s, &who, &fact);
        // The agent's list holds the message of that forget, not its fact.
        let agent = me_and("ana", "a1");
        s.fail_rewrite.store(true, SeqCst);
        assert!(delete_list(&s, &agent, "agent", "k1").is_err());
        s.fail_rewrite.store(false, SeqCst);
        assert_eq!(delete_list(&s, &agent, "agent", "k1").unwrap(), deleted(1));
        forget_again(&s, &who, &fact);
    }

    #[test]
    fn a_clock_that_steps_back_leaves_the_mark() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let start = clock.now();
        let agent = me_and("ana", "a1");
        clock.set(start + chrono::Duration::days(1));
        delete_list(&s, &agent, "agent", "k1").unwrap();
        clock.set(start);
        delete_list(&s, &agent, "agent", "k2").unwrap();
        // Sent after the second delete's time, before the first's.
        clock.set(start + chrono::Duration::hours(12));
        let e = try_say(&s, &person("ana", "a1", ""), "Said Otterriver", "run1").unwrap_err();
        assert!(e.message.starts_with("memory_refused:"), "{e:?}");
    }
}
