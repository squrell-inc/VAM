use serde_json::{json, Value};

use super::*;
use crate::broker::MemoryBroker;
use crate::clock::Clock;
use crate::erase::{erase, EraseCall};
use crate::ingest::{ingest, IngestCall};
use crate::list::{list, ALL_AGENTS};
use crate::remember::remember;
use crate::store::removal_tests::files_with;
use crate::store::tests_support::{gone_why, store};
use crate::testkit::{call, person};

fn save_run(s: &Store, who: &Caller, text: &str, scope: &str, run: &str) -> String {
    let args = json!({"text": text, "category": "preference", "scope": scope, "keep_both": true});
    let answer = remember(s, &Rules::default(), &call(who, &args, run, "")).unwrap();
    answer.split_whitespace().nth(1).unwrap().to_string()
}

fn save(s: &Store, who: &Caller, text: &str, scope: &str) -> String {
    save_run(s, who, text, scope, "run1")
}

fn pin(s: &Store, who: &Caller, id: &str) {
    let args = json!({ "pin": id });
    remember(s, &Rules::default(), &call(who, &args, "run1", "")).unwrap();
}

fn say(s: &Store, who: &Caller, text: &str, run: &str) -> String {
    let args = json!({"text": text, "said_at": s.clock().now().to_rfc3339()});
    let call = IngestCall {
        caller: who,
        args: &args,
        run_id: run,
        idempotency_key: "",
    };
    let answer = ingest(s, &Rules::default(), &call).unwrap();
    answer.split_whitespace().nth(1).unwrap().to_string()
}

/// The call as vamd sends it: a person, no agent of their own, no Space and no thread.
fn host(user: &str) -> Caller {
    let mut c = person(user, ALL_AGENTS, "");
    c.thread.clear();
    c
}

fn run_keyed(
    s: &Store,
    rules: &Rules,
    who: &Caller,
    args: Value,
    key: &str,
) -> Result<Value, ToolError> {
    let call = ChangeCall {
        caller: who,
        args: &args,
        idempotency_key: key,
    };
    change(s, rules, &call)
}

fn run_as(s: &Store, rules: &Rules, who: &Caller, args: Value) -> Result<Value, ToolError> {
    run_keyed(s, rules, who, args, "")
}

/// Ana's change with a key.
fn keyed(s: &Store, args: &Value, key: &str) -> Result<Value, ToolError> {
    run_keyed(s, &Rules::default(), &host("ana"), args.clone(), key)
}

/// The rows of `idempotency` whose result is the bare id.
fn digests(s: &Store, id: &str) -> i64 {
    s.with_conn("acme", |c| {
        let sql = "SELECT COUNT(*) FROM idempotency WHERE result = ?1";
        Ok(c.query_row(sql, [id], |r| r.get(0))?)
    })
    .unwrap()
}

/// Ana's change under the default rules.
fn ana(s: &Store, args: Value) -> Result<Value, ToolError> {
    run_as(s, &Rules::default(), &host("ana"), args)
}

fn new_id(out: &Value) -> String {
    out["memory"]["id"].as_str().unwrap().to_string()
}

fn live(s: &Store, id: &str) -> bool {
    s.get("acme", id).unwrap().is_some()
}

fn fact(s: &Store, id: &str) -> Fact {
    s.get("acme", id).unwrap().unwrap()
}

fn event_count(s: &Store) -> usize {
    s.events("acme").unwrap().len()
}

/// Every live memory's id, in order.
fn ids(s: &Store) -> Vec<String> {
    s.with_conn("acme", |c| {
        let mut st = c.prepare("SELECT id FROM facts ORDER BY id")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
    .unwrap()
}

/// Make the insert of one kind of event fail, as a crash in the middle of a change would.
fn break_at(s: &Store, kind: &str) {
    s.with_conn("acme", |c| {
        Ok(c.execute_batch(&format!(
            "CREATE TRIGGER boom BEFORE INSERT ON events WHEN NEW.kind = '{kind}' \
             BEGIN SELECT RAISE(ABORT, 'boom'); END;"
        ))?)
    })
    .unwrap();
}

fn repair(s: &Store) {
    s.with_conn("acme", |c| Ok(c.execute_batch("DROP TRIGGER boom")?))
        .unwrap();
}

#[test]
fn only_the_owner_changes_a_fact() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let ben = person("ben", "a1", "sp1");
    let mine = person("ana", "a1", "sp1");
    let mut elsewhere = person("ana", "a1", "");
    elsewhere.tenant = "other".into();
    let gone = save(&s, &mine, "Forgotten", "personal");
    assert!(s.forget("acme", &gone, Default::default(), None).unwrap());
    let foreign = [
        save(&s, &ben, "Ben alone", "personal"),
        save(&s, &ben, "Ben shared", "about_you"),
        say(&s, &ben, "Ben said", "run1"),
        // A Space fact is on no list, not even its writer's.
        save(&s, &ben, "For Ben's Space", "space"),
        save(&s, &mine, "For the Space", "space"),
        save(&s, &person("anna", "a1", ""), "Anna alone", "personal"),
        save(&s, &person("anna", "a1", ""), "Anna shared", "about_you"),
        save(&s, &elsewhere, "Ana elsewhere", "personal"),
        gone,
        "f_01JUNKNOWN0000000000000000".to_string(),
        "nonsense".to_string(),
    ];
    let before = (ids(&s), event_count(&s));
    let want = ToolError::not_found();
    for id in &foreign {
        for args in [
            json!({"id": id, "text": "Taken over"}),
            json!({"id": id, "pinned": true}),
            json!({"id": id, "scope": "about_you"}),
            json!({"id": id, "scope": "agent"}),
        ] {
            assert_eq!(ana(&s, args.clone()).unwrap_err(), want, "{args}");
        }
    }
    // A stamp with an agent of its own opens nothing more.
    let stamped = person("ana", "a1", "");
    let args = json!({"id": foreign[0], "text": "Taken over"});
    let e = run_as(&s, &Rules::default(), &stamped, args).unwrap_err();
    assert_eq!(e, want);
    assert_eq!((ids(&s), event_count(&s)), before);
    // A tenant without a file gets the same answer and no file.
    let mut new = host("ana");
    new.tenant = "new".into();
    let args = json!({"id": foreign[0], "pinned": true});
    let e = run_as(&s, &Rules::default(), &new, args).unwrap_err();
    assert_eq!(e, want);
    assert!(!tenant_db_path(d.path(), "new").exists());
}

#[test]
fn the_person_comes_from_the_stamp_of_a_change() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let theirs = save(&s, &person("ben", "a1", ""), "Ben alone", "personal");
    for extra in ["user", "user_id", "agent_urn", "tenant"] {
        let mut args = json!({"id": theirs, "text": "Taken over"});
        args[extra] = json!("ben");
        let e = ana(&s, args).unwrap_err();
        assert!(e.message.starts_with("memory_bad_request:"), "{e:?}");
    }
    assert_eq!(fact(&s, &theirs).text, "Ben alone");
}

#[test]
fn a_change_without_a_person_or_from_an_app_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &person("ana", "a1", ""), "Ana likes tea", "personal");
    let mut triggered = host("ana");
    triggered.run_source = "broker:vam.schedule".into();
    let mut app = host("ana");
    app.app_id = "app_1".into();
    let mut in_space = host("ana");
    in_space.space = "sp1".into();
    let mut bad_tenant = host("ana");
    bad_tenant.tenant = "../acme".into();
    let mut no_agent = host("ana");
    no_agent.agent.clear();
    let open = Rules {
        shared_app_memory: true,
        ..Rules::default()
    };
    for who in [triggered, app, in_space, bad_tenant, no_agent, host("")] {
        let args = json!({"id": id, "text": "Ana likes coffee"});
        let e = run_as(&s, &open, &who, args).unwrap_err();
        assert!(
            e.message.starts_with("memory_scope_refused:"),
            "{who:?}: {e:?}"
        );
    }
    assert_eq!(fact(&s, &id).text, "Ana likes tea");
}

#[test]
fn wrong_arguments_are_refused() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &person("ana", "a1", ""), "Ana likes tea", "personal");
    let before = event_count(&s);
    for args in [
        json!([]),
        json!({"text": "x"}),
        json!({"id": 1, "text": "x"}),
        json!({ "id": id }),
        json!({"id": id, "text": null, "pinned": null, "scope": null}),
        json!({"id": id, "text": "  "}),
        json!({"id": id, "text": 1}),
        json!({"id": id, "pinned": "yes"}),
        json!({"id": id, "scope": "personal"}),
        json!({"id": id, "scope": "space"}),
        json!({"id": id, "category": "preference"}),
    ] {
        let e = ana(&s, args.clone()).unwrap_err();
        assert!(
            e.message.starts_with("memory_bad_request:"),
            "{args}: {e:?}"
        );
    }
    assert_eq!(event_count(&s), before);
}

#[test]
fn a_message_cannot_be_changed() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = say(&s, &person("ana", "a1", ""), "I like tea", "run1");
    let before = (ids(&s), event_count(&s));
    for args in [
        json!({"id": id, "text": "I like coffee"}),
        json!({"id": id, "pinned": true}),
        json!({"id": id, "scope": "about_you"}),
        json!({"id": id, "text": "I like tea"}),
    ] {
        let e = ana(&s, args.clone()).unwrap_err();
        assert!(
            e.message.starts_with("memory_bad_request:"),
            "{args}: {e:?}"
        );
    }
    assert_eq!((ids(&s), event_count(&s)), before);
}

#[test]
fn an_expired_fact_is_not_found() {
    let d = tempfile::tempdir().unwrap();
    let (s, clock) = store(d.path());
    let who = person("ana", "a1", "");
    let own = save(&s, &who, "Unused", "personal");
    let shared = save(&s, &who, "Shared unused", "about_you");
    let pinned = save(&s, &who, "Pinned", "personal");
    pin(&s, &who, &pinned);
    // On the last day it is still there.
    clock.advance(chrono::Duration::days(90));
    assert!(ana(&s, json!({"id": own, "text": "Unused"})).is_ok());
    clock.advance(chrono::Duration::milliseconds(1));
    let before = event_count(&s);
    for id in [&own, &shared] {
        for args in [
            json!({"id": id, "text": "Fresh"}),
            json!({"id": id, "pinned": true}),
            json!({"id": id, "scope": "about_you"}),
        ] {
            assert_eq!(ana(&s, args).unwrap_err(), ToolError::not_found());
        }
    }
    assert_eq!(event_count(&s), before);
    // A pinned fact does not expire.
    let out = ana(&s, json!({"id": pinned, "text": "Still pinned"})).unwrap();
    assert_eq!(out["memory"]["pinned"], true);
}

#[test]
fn text_scope_and_pin_change_in_one_step() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let old = save(&s, &person("ana", "a1", ""), "Reports go to Bo", "personal");
    let args = json!({
        "id": old, "text": " Reports go to Cy ", "scope": "about_you", "pinned": true
    });
    let before = event_count(&s);
    // A failure at the last part leaves all of it as it was.
    break_at(&s, "pinned");
    let e = ana(&s, args.clone()).unwrap_err();
    assert!(e.message.starts_with("memory_unavailable:"), "{e:?}");
    assert_eq!((ids(&s), event_count(&s)), (vec![old.clone()], before));
    assert_eq!(fact(&s, &old).text, "Reports go to Bo");
    repair(&s);
    let out = ana(&s, args).unwrap();
    let new = new_id(&out);
    assert_ne!(new, old);
    assert_eq!(
        out["result"],
        format!("Remembered {new} (about_you), replaced {old} (personal)")
    );
    assert_eq!(out["memory"]["text"], "Reports go to Cy");
    assert_eq!(out["memory"]["scope"], "about_you");
    assert_eq!(out["memory"]["pinned"], true);
    assert_eq!(ids(&s), std::slice::from_ref(&new));
    assert_eq!(gone_why(&s, "acme", &old).as_deref(), Some("replaced"));
    // The same shape as the list gives.
    let listed = list(&s, &Rules::default(), &host("ana"), &json!({})).unwrap();
    assert_eq!(listed["memories"], json!([out["memory"]]));
}

#[test]
fn a_change_keeps_category_agent_and_pin() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let args = json!({"text": "Say less", "category": "correction", "scope": "personal"});
    let answer = remember(&s, &Rules::default(), &call(&who, &args, "run1", "")).unwrap();
    let old = answer.split_whitespace().nth(1).unwrap().to_string();
    pin(&s, &who, &old);
    let out = ana(&s, json!({"id": old, "text": "Say much less"})).unwrap();
    let new = fact(&s, &new_id(&out));
    assert_eq!(
        (new.category.as_str(), new.lobe.as_str()),
        ("correction", "correction")
    );
    assert_eq!(new.agent_urn.as_deref(), Some("a1"));
    assert_eq!(new.user_id.as_deref(), Some("ana"));
    assert!(new.pinned);
    assert_eq!((new.run_id, new.thread_id), (None, None));
    let out = ana(&s, json!({"id": new.id, "scope": "about_you"})).unwrap();
    let moved = fact(&s, &new_id(&out));
    assert_eq!(moved.agent_urn.as_deref(), Some("a1"));
    assert_eq!(moved.category, "correction");
    assert!(moved.pinned);
    // `pinned: false` with new words drops the pin.
    let args = json!({"id": moved.id, "text": "Say the least", "pinned": false});
    let out = ana(&s, args).unwrap();
    assert_eq!(out["memory"]["pinned"], false);
}

#[test]
fn a_moved_fact_goes_back_to_its_own_agent() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let one = save(&s, &person("ana", "a1", ""), "Told to one", "personal");
    let two = save(&s, &person("ana", "a2", ""), "Told to two", "about_you");
    let out = ana(&s, json!({"id": one, "scope": "about_you"})).unwrap();
    let shared = new_id(&out);
    let back = ana(&s, json!({"id": shared, "scope": "agent"})).unwrap();
    assert_eq!(back["memory"]["agent_urn"], "a1");
    assert_eq!(back["memory"]["scope"], "agent");
    let own = ana(&s, json!({"id": two, "scope": "agent"})).unwrap();
    for (out, agent) in [(&back, "a1"), (&own, "a2")] {
        let f = fact(&s, &new_id(out));
        let key = Scope::Personal {
            user_id: "ana".into(),
            agent_urn: agent.into(),
        };
        assert_eq!(f.scope_key, key.key());
    }
    // The host's agent value is no list and in no row.
    for e in s.events("acme").unwrap() {
        assert!(!format!("{e:?}").contains(ALL_AGENTS), "{e:?}");
    }
}

#[test]
fn the_messages_of_its_run_go_too() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let said = say(&s, &who, "Please keep that I like tea", "run7");
    let other = say(&s, &who, "Another day", "run8");
    let theirs = say(&s, &person("ben", "a1", ""), "Ben in the same run", "run7");
    let old = save_run(&s, &who, "Ana likes tea", "personal", "run7");
    let also = save_run(&s, &who, "Ana likes jam", "personal", "run7");
    ana(&s, json!({"id": old, "text": "Ana likes coffee"})).unwrap();
    assert!(!live(&s, &said));
    for id in [&other, &theirs, &also] {
        assert!(live(&s, id));
    }
    // Later messages of that run are not kept either.
    let asker = crate::store::Asker {
        user: "ana",
        run: "run7",
    };
    assert!(s.keeps_no_message("acme", asker).unwrap());
}

#[test]
fn an_existing_text_leaves_one_copy() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let out_of = |out: &Value| {
        let m = &out["memory"];
        (new_id(out), m["scope"].clone(), m["pinned"].clone())
    };
    // In the agent's list: the one that holds the words stays, pinned as either of the two.
    let a = save(&s, &who, "tea", "personal");
    let b = save(&s, &who, "coffee", "personal");
    pin(&s, &who, &a);
    let out = ana(&s, json!({"id": a, "text": "coffee"})).unwrap();
    assert_eq!(out_of(&out), (b.clone(), json!("agent"), json!(true)));
    assert_eq!(
        out["result"],
        format!("Remembered {b} (personal, already saved), replaced {a} (personal)")
    );
    assert!(!live(&s, &a));
    // In About you: the shared one stays, with its scope; `pinned: false` unpins it, in one step.
    let shared = save(&s, &who, "cocoa", "about_you");
    pin(&s, &who, &shared);
    let c = save(&s, &who, "water", "personal");
    let args = json!({"id": c, "text": "cocoa", "pinned": false});
    break_at(&s, "unpinned");
    assert!(ana(&s, args.clone()).is_err());
    assert!(live(&s, &c) && fact(&s, &shared).pinned);
    repair(&s);
    let out = ana(&s, args).unwrap();
    assert_eq!(
        out_of(&out),
        (shared.clone(), json!("about_you"), json!(false))
    );
    // `pinned: true` pins the one that stays.
    let e = save(&s, &who, "juice", "personal");
    let out = ana(&s, json!({"id": e, "text": "cocoa", "pinned": true})).unwrap();
    assert_eq!(out_of(&out), (shared, json!("about_you"), json!(true)));
    // A share of words that the agent's list holds ends with one copy in About you.
    let mine = save(&s, &who, "milk", "personal");
    let old = save(&s, &who, "broth", "about_you");
    let out = ana(&s, json!({"id": old, "text": "milk"})).unwrap();
    let new = new_id(&out);
    assert_eq!(
        out["result"],
        format!(
            "Remembered {new} (about_you), replaced {old} (about_you), replaced {mine} (personal)"
        )
    );
    assert!(!live(&s, &mine) && !live(&s, &old));
    assert_eq!(fact(&s, &new).text, "milk");
    // Another person's words are no copy.
    let theirs = save(&s, &person("ben", "a1", ""), "soup", "about_you");
    let f = save(&s, &who, "stew", "personal");
    let out = ana(&s, json!({"id": f, "text": "soup"})).unwrap();
    assert_ne!(new_id(&out), theirs);
    assert_eq!(out["memory"]["scope"], "agent");
    // While About you is off, its words are no copy.
    let mut off = Rules::default();
    off.max_facts.about_you = 0;
    let kept = save(&s, &who, "toast", "about_you");
    let g = save(&s, &who, "bread", "personal");
    let args = json!({"id": g, "text": "toast"});
    let out = run_as(&s, &off, &host("ana"), args).unwrap();
    assert_ne!(new_id(&out), kept);
    assert!(live(&s, &kept));
}

#[test]
fn the_same_text_changes_nothing() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let own = save_run(&s, &who, "tea", "personal", "run7");
    let shared = save(&s, &who, "coffee", "about_you");
    say(&s, &who, "a message", "run7");
    let before = (ids(&s), event_count(&s));
    for (id, scope, kind) in [
        (&own, "agent", "personal"),
        (&shared, "about_you", "about_you"),
    ] {
        for args in [
            json!({"id": id, "scope": scope}),
            json!({"id": id, "text": fact(&s, id).text}),
            json!({"id": id, "text": format!("  {} ", fact(&s, id).text), "scope": scope}),
            json!({"id": id, "pinned": false}),
        ] {
            let out = ana(&s, args).unwrap();
            assert_eq!(
                out["result"],
                format!("Remembered {id} ({kind}, already saved)")
            );
            assert_eq!(&new_id(&out), id);
            assert_eq!(fact(&s, id).last_used, None);
        }
    }
    assert_eq!((ids(&s), event_count(&s)), before);
}

#[test]
fn a_similar_fact_does_not_stop_a_change() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let near = save(&s, &who, "Client reports go to Bo on Fridays", "personal");
    let old = save(&s, &who, "Lunch is at noon", "personal");
    let args = json!({"id": old, "text": "Client reports go to Cy on Fridays"});
    let out = ana(&s, args).unwrap();
    assert!(!out["result"].as_str().unwrap().contains("memory_similar:"));
    assert_ne!(new_id(&out), near);
    assert!(live(&s, &near) && !live(&s, &old));
}

/// Small caps: two facts a list, one in About you, one pin.
fn small() -> Rules {
    let mut rules = Rules::default();
    rules.max_facts.personal = 2;
    rules.max_facts.about_you = 2;
    rules.max_facts.pinned = 1;
    rules
}

/// The call is refused with a message that starts with `code`, and nothing changes.
fn refused(s: &Store, rules: &Rules, args: Value, code: &str) {
    let before = (ids(s), event_count(s));
    let e = run_as(s, rules, &host("ana"), args.clone()).unwrap_err();
    assert!(e.message.starts_with(code), "{args}: {e:?}");
    assert_eq!((ids(s), event_count(s)), before, "{args}");
}

#[test]
fn the_checks_of_a_save_hold() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let rules = Rules::default();
    let who = person("ana", "a1", "");
    let id = save(&s, &who, "Ana likes tea", "personal");
    let long = "x".repeat(301);
    refused(
        &s,
        &rules,
        json!({"id": id, "text": long}),
        "memory_refused:",
    );
    let token = format!("the token is ghp_{}", "a1B2".repeat(9));
    refused(
        &s,
        &rules,
        json!({"id": id, "text": token}),
        "memory_refused:",
    );
    // A category that the rules no longer take: no new text and no move.
    for rules in [
        Rules {
            may: vec![],
            ..Rules::default()
        },
        Rules {
            must_not: vec!["preference".into()],
            ..Rules::default()
        },
    ] {
        for args in [
            json!({"id": id, "text": "Ana likes coffee"}),
            json!({"id": id, "scope": "about_you"}),
        ] {
            refused(&s, &rules, args, "memory_refused:");
        }
    }
    // A pin has no new text and no new scope.
    let none = Rules {
        may: vec![],
        ..Rules::default()
    };
    let args = json!({"id": id, "pinned": true});
    assert!(run_as(&s, &none, &host("ana"), args).is_ok());
    let args = json!({"id": id, "text": "x".repeat(300)});
    assert!(ana(&s, args).is_ok());
}

#[test]
fn a_password_in_plain_words_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let rules = Rules::default();
    let who = person("ana", "a1", "");
    let id = save(&s, &who, "Ana likes tea", "personal");
    for text in ["password: sunflower", "My passwort is: Sonnenblume"] {
        refused(
            &s,
            &rules,
            json!({"id": id, "text": text}),
            "memory_refused:",
        );
    }
    // Words that a `remember` saved are moved as they are: a move has no new text.
    let old = save(&s, &who, "password: sunflower", "personal");
    let out = ana(&s, json!({"id": old, "scope": "about_you"})).unwrap();
    let args = json!({"id": new_id(&out), "text": "password: sunflower", "scope": "agent"});
    assert!(ana(&s, args).is_ok());
}

#[test]
fn a_full_list_and_full_pins_say_so() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let own = save(&s, &who, "own one", "personal");
    let pinned = save(&s, &who, "own two", "personal");
    pin(&s, &who, &pinned);
    let shared = save(&s, &who, "shared one", "about_you");
    save(&s, &who, "shared two", "about_you");
    for args in [
        json!({"id": own, "scope": "about_you"}),
        json!({"id": own, "scope": "about_you", "text": "other words"}),
        json!({"id": shared, "scope": "agent"}),
        // The pins of the list are full.
        json!({"id": own, "text": "other words", "pinned": true}),
    ] {
        refused(&s, &small(), args, "memory_full:");
    }
    // A pinned fact does not move into a list whose pins are full.
    let other = save(&s, &person("ana", "a2", ""), "of another agent", "personal");
    pin(&s, &person("ana", "a2", ""), &other);
    let free = save(&s, &person("ana", "a3", ""), "of a third", "personal");
    pin(&s, &person("ana", "a3", ""), &free);
    let mut one_shared_pin = small();
    one_shared_pin.max_facts.about_you = 9;
    let out = run_as(
        &s,
        &one_shared_pin,
        &host("ana"),
        json!({"id": other, "scope": "about_you"}),
    );
    assert!(out.is_ok());
    let args = json!({"id": free, "scope": "about_you"});
    refused(&s, &one_shared_pin, args, "memory_full:");
}

#[test]
fn a_correction_works_in_a_full_list() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let own = save(&s, &who, "own one", "personal");
    save(&s, &who, "own two", "personal");
    let shared = save(&s, &who, "shared one", "about_you");
    save(&s, &who, "shared two", "about_you");
    pin(&s, &who, &own);
    pin(&s, &who, &shared);
    for (id, text) in [(own, "own, corrected"), (shared, "shared, corrected")] {
        let out = run_as(&s, &small(), &host("ana"), json!({"id": id, "text": text})).unwrap();
        assert_eq!(out["memory"]["text"], text);
        assert_eq!(out["memory"]["pinned"], true);
    }
}

#[test]
fn about_you_off_takes_no_change() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let own = save(&s, &who, "own", "personal");
    let shared = save(&s, &who, "shared", "about_you");
    let mut off = Rules::default();
    off.max_facts.about_you = 0;
    for args in [
        json!({"id": shared, "text": "other words"}),
        json!({"id": shared, "text": "shared"}),
        json!({"id": shared, "pinned": true}),
        json!({"id": shared, "pinned": false}),
        json!({"id": shared, "scope": "agent"}),
        json!({"id": shared, "scope": "about_you"}),
        json!({"id": own, "scope": "about_you"}),
    ] {
        refused(&s, &off, args, "memory_refused:");
    }
    let args = json!({"id": own, "text": "own, corrected"});
    assert!(run_as(&s, &off, &host("ana"), args).is_ok());
}

/// The call through the broker, with the key vamd would send to a tool that lists it.
fn invoke(tool: &str, agent: &str, args: &[(&str, &str)]) -> vam_spec::v1::InvokeRequest {
    let fields = args
        .iter()
        .map(|(name, value)| {
            let kind = prost_types::value::Kind::StringValue(value.to_string());
            let value = prost_types::Value { kind: Some(kind) };
            (name.to_string(), value)
        })
        .collect();
    let mut request = vam_spec::v1::InvokeRequest {
        tool_name: tool.into(),
        args: Some(prost_types::Struct { fields }),
        caller_context: Some(vam_spec::v1::CallerContext {
            tenant_id: "acme".into(),
            user_id: "ana".into(),
            agent_urn: agent.into(),
            ..Default::default()
        }),
        run_id: "run9".into(),
        ..Default::default()
    };
    request
        .resolved_secrets
        .insert(crate::embed::KEY_NAME.into(), "k".into());
    request
}

#[test]
fn a_changed_fact_waits_for_its_vector() {
    use crate::embed::testing::{config, Fake};
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let fake = std::sync::Arc::new(Fake::new(64));
    let embedder: std::sync::Arc<dyn crate::embed::Embedder> = fake.clone();
    let broker = MemoryBroker::with_embedding(s, Rules::default(), Some((config(64), embedder)));
    let save = [
        ("text", "Ana likes tea"),
        ("category", "preference"),
        ("scope", "personal"),
    ];
    let saved = broker.run(&invoke("remember", "a1", &save)).unwrap();
    let old = saved["result"].as_str().unwrap();
    let old = old.split_whitespace().nth(1).unwrap().to_string();
    // Another fact of the list keeps a vector, so that a search embeds what is pending.
    let also = [
        ("text", "Lunch is at noon"),
        ("category", "preference"),
        ("scope", "personal"),
    ];
    broker.run(&invoke("remember", "a1", &also)).unwrap();
    let s = broker.store();
    assert_eq!(s.vector_count("acme", &old), 1);
    let sent = fake.request_count();
    let args = [("id", old.as_str()), ("text", "Ana likes coffee")];
    let out = broker.run(&invoke("change", ALL_AGENTS, &args)).unwrap();
    // No model is called, so there is no use to record for a run.
    assert_eq!(fake.request_count(), sent);
    assert!(out.get("usage").is_none(), "{out}");
    let new = new_id(&out);
    assert_eq!(s.vector_count("acme", &old), 0);
    assert_eq!(s.vector_count("acme", &new), 0);
    // It is found by its words until a call of a run embeds it.
    let ask = [("query", "coffee"), ("scope", "personal")];
    let found = broker.run(&invoke("recall", "a1", &ask)).unwrap();
    assert!(found.to_string().contains(&new), "{found}");
    assert_eq!(s.vector_count("acme", &new), 1);
}

#[test]
fn no_words_are_logged() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let id = save(&s, &who, "Zanzibar updates", "personal");
    let other = save(&s, &who, "quokka facts", "about_you");
    let ((), log) = crate::testkit::capture_logs(|| {
        let out = ana(&s, json!({"id": id, "text": "wombat news", "pinned": true})).unwrap();
        let id = new_id(&out);
        ana(&s, json!({"id": id, "scope": "about_you"})).unwrap();
        let out = ana(&s, json!({"id": other, "scope": "agent"})).unwrap();
        // Each refusal is of a live fact, so that its check really runs.
        let live = new_id(&out);
        let mut full = small();
        full.max_facts.about_you = 1;
        let rules = Rules::default();
        for (rules, args, code) in [
            (
                &rules,
                json!({"id": live, "text": "bilby".repeat(100)}),
                "memory_refused:",
            ),
            (
                &rules,
                json!({"id": live, "text": "password: sunflower"}),
                "memory_refused:",
            ),
            (
                &full,
                json!({"id": live, "text": "numbat", "scope": "about_you"}),
                "memory_full:",
            ),
            (
                &rules,
                json!({"id": live, "numbat": "bilby"}),
                "memory_bad_request:",
            ),
            (
                &rules,
                json!({"id": "f_1", "text": "bilby"}),
                "memory_not_found:",
            ),
        ] {
            let e = run_as(&s, rules, &host("ana"), args.clone()).unwrap_err();
            assert!(e.message.starts_with(code), "{args}: {e:?}");
            for word in ["numbat", "bilby", "sunflower"] {
                assert!(!e.message.contains(word), "{e:?}");
            }
        }
    });
    assert!(log.contains("replaced"), "{log}");
    for word in [
        "anzibar",
        "quokka",
        "wombat",
        "numbat",
        "bilby",
        "sunflower",
    ] {
        assert!(!log.contains(word), "{word}: {log}");
    }
}

#[test]
fn a_pin_keeps_the_id() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let own = save(&s, &who, "tea", "personal");
    let shared = save(&s, &who, "coffee", "about_you");
    for (id, kind) in [(own, "personal"), (shared, "about_you")] {
        for (pinned, word) in [(true, "Pinned"), (false, "Unpinned")] {
            let before = event_count(&s);
            let out = ana(&s, json!({"id": id, "pinned": pinned})).unwrap();
            assert_eq!(out["result"], format!("{word} {id} ({kind})"));
            assert_eq!(new_id(&out), id);
            assert_eq!(out["memory"]["pinned"], pinned);
            assert_eq!(out["memory"]["last_used_at"], "2026-01-01T00:00:00.000Z");
            let events = s.events("acme").unwrap();
            assert_eq!(events.len(), before + 1);
            assert_eq!(events[before].kind, word.to_lowercase());
        }
    }
}

#[test]
fn an_eleventh_pin_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    for scope in ["personal", "about_you"] {
        let ids: Vec<String> = (0..11)
            .map(|i| save(&s, &who, &format!("{scope} {i}"), scope))
            .collect();
        for id in &ids[..10] {
            ana(&s, json!({"id": id, "pinned": true})).unwrap();
        }
        let args = json!({"id": ids[10], "pinned": true});
        refused(&s, &Rules::default(), args, "memory_full:");
        assert_eq!(fact(&s, &ids[10]).last_used, None);
        // A pin that is there already is no eleventh one.
        ana(&s, json!({"id": ids[0], "pinned": true})).unwrap();
    }
}

#[test]
fn a_fact_that_was_just_unpinned_stays() {
    let d = tempfile::tempdir().unwrap();
    let (s, clock) = store(d.path());
    let who = person("ana", "a1", "");
    let alone = save(&s, &who, "alone", "personal");
    let kept = save(&s, &who, "kept", "about_you");
    let moving = save(&s, &who, "moving", "personal");
    let other = save(&s, &who, "other", "personal");
    for id in [&alone, &kept, &moving] {
        pin(&s, &who, id);
    }
    clock.advance(chrono::Duration::days(400));
    ana(&s, json!({"id": alone, "pinned": false})).unwrap();
    // Also when the words are another fact's, and with new words.
    let fresh = save(&s, &who, "fresh", "personal");
    let args = json!({"id": fresh, "text": "kept", "pinned": false});
    assert_eq!(new_id(&ana(&s, args).unwrap()), kept);
    let args = json!({"id": moving, "scope": "about_you", "pinned": false});
    let moved = new_id(&ana(&s, args).unwrap());
    let scope = Scope::Personal {
        user_id: "ana".into(),
        agent_urn: "a1".into(),
    };
    s.retire_unused("acme", &scope).unwrap();
    s.retire_unused_everywhere("acme").unwrap();
    let now = crate::store::fmt_ts(clock.now());
    for id in [&alone, &kept, &moved] {
        let f = fact(&s, id);
        assert_eq!((f.pinned, f.last_used.as_ref()), (false, Some(&now)));
    }
    assert!(!live(&s, &other));
}

#[test]
fn a_repeated_change_answers_the_same_fact() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let old = save(&s, &who, "Reports go to Bo", "personal");
    let args = json!({"id": old, "text": "Reports go to Cy"});
    let first = keyed(&s, &args, "k1").unwrap();
    let new = new_id(&first);
    let before = (ids(&s), event_count(&s));
    assert_eq!(keyed(&s, &args, "k1").unwrap(), first);
    assert_eq!((ids(&s), event_count(&s)), before);
    // Another key is another call, and the old id is gone.
    assert_eq!(keyed(&s, &args, "k2").unwrap_err(), ToolError::not_found());
    // The key is the person's own.
    let theirs = save(&s, &person("ben", "a1", ""), "Ben's", "personal");
    let ben = json!({"id": theirs, "text": "Ben's, corrected"});
    let out = run_keyed(&s, &Rules::default(), &host("ben"), ben, "k1").unwrap();
    assert_eq!(out["memory"]["text"], "Ben's, corrected");

    // The fact as it is now.
    let pin_it = json!({"id": new, "pinned": true});
    let pinned = keyed(&s, &pin_it, "k3").unwrap();
    assert_eq!(keyed(&s, &args, "k1").unwrap()["memory"]["pinned"], true);
    // A repeated pin does not pin again.
    ana(&s, json!({"id": new, "pinned": false})).unwrap();
    let before = event_count(&s);
    let out = keyed(&s, &pin_it, "k3").unwrap();
    assert_eq!(out["memory"]["pinned"], false);
    assert_eq!(new_id(&out), new_id(&pinned));
    // A call that changed nothing is kept too.
    let unpin_it = json!({"id": new, "pinned": false});
    keyed(&s, &unpin_it, "k4").unwrap();
    ana(&s, pin_it.clone()).unwrap();
    assert_eq!(
        keyed(&s, &unpin_it, "k4").unwrap()["memory"]["pinned"],
        true
    );
    assert_eq!(event_count(&s), before + 1);
    // Once the fact it made is gone, so is the answer.
    ana(&s, json!({"id": new, "text": "Reports go to Di"})).unwrap();
    for (args, key) in [(&args, "k1"), (&pin_it, "k3"), (&unpin_it, "k4")] {
        assert_eq!(keyed(&s, args, key).unwrap_err(), ToolError::not_found());
    }
}

#[test]
fn a_refused_change_keeps_no_key() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let own = save(&s, &who, "tea", "personal");
    let pinned = save(&s, &who, "coffee", "personal");
    pin(&s, &who, &pinned);
    let mut off = small();
    off.max_facts.about_you = 0;
    for (rules, args) in [
        (small(), json!({"id": own, "pinned": true})),
        (small(), json!({"id": own, "text": "cocoa", "pinned": true})),
        (small(), json!({"id": own, "text": "x".repeat(301)})),
        (small(), json!({"id": own, "text": "password: sunflower"})),
        (off, json!({"id": own, "scope": "about_you"})),
    ] {
        assert!(run_keyed(&s, &rules, &host("ana"), args, "k1").is_err());
    }
    let rows: i64 = s
        .with_conn("acme", |c| {
            let sql = "SELECT COUNT(*) FROM idempotency WHERE key = 'k1'";
            Ok(c.query_row(sql, [], |r| r.get(0))?)
        })
        .unwrap();
    assert_eq!(rows, 0);
    // With room, the same call and key do it.
    ana(&s, json!({"id": pinned, "pinned": false})).unwrap();
    let args = json!({"id": own, "pinned": true});
    let out = run_keyed(&s, &small(), &host("ana"), args, "k1").unwrap();
    assert_eq!(out["memory"]["pinned"], true);
}

#[test]
fn an_unfinished_change_is_answered_once_its_words_are_off_the_disk() {
    use std::sync::atomic::Ordering::SeqCst;
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let who = person("ana", "a1", "");
    let copy = save(&s, &who, "Otterriver", "personal");
    let old = save(&s, &who, "Ibisfloor", "about_you");
    let args = json!({"id": old, "text": "Otterriver"});
    s.fail_rewrite.store(true, SeqCst);
    for _ in 0..2 {
        let e = keyed(&s, &args, "k1").unwrap_err();
        assert!(e.message.starts_with("memory_unavailable:"), "{e:?}");
    }
    s.fail_rewrite.store(false, SeqCst);
    for _ in 0..2 {
        let out = keyed(&s, &args, "k1").unwrap();
        let new = new_id(&out);
        // The agent's copy is named by the first answer that can be given, and by every one after.
        assert_eq!(
            out["result"],
            format!(
                "Remembered {new} (about_you), replaced {old} (about_you), \
                 replaced {copy} (personal)"
            )
        );
        assert!(files_with(d.path(), "Ibisfloor").is_empty());
    }
    assert!(!live(&s, &copy));
}

/// Told to two agents: a fact and a copy of agent `a1`, and a shared fact that `a2` was told,
/// whose words the change takes. Returns the change and the words of its first and later answers.
fn onto_another_agents_words(s: &Store, share: bool) -> (Value, String, String) {
    let (one, two) = (person("ana", "a1", ""), person("ana", "a2", ""));
    // The copy is saved first: once the words are shared, `a1` cannot save them again.
    let copy = share.then(|| save(s, &one, "Reports go to Cy", "personal"));
    let kept = save(s, &two, "Reports go to Cy", "about_you");
    let old = save(s, &one, "Reports go to Bo", "personal");
    let mut args = json!({"id": old, "text": "Reports go to Cy"});
    let mut went = format!(", replaced {old} (personal)");
    if let Some(copy) = copy {
        args["scope"] = json!("about_you");
        went.push_str(&format!(", replaced {copy} (personal)"));
    }
    let first = format!("Remembered {kept} (about_you, already saved){went}");
    let later = format!("Remembered {kept} (about_you){went}");
    (args, first, later)
}

#[test]
fn a_repeated_change_names_what_went_from_another_agents_list() {
    for share in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let (args, first, later) = onto_another_agents_words(&s, share);
        assert_eq!(keyed(&s, &args, "k1").unwrap()["result"], first);
        // The first answer may not have reached the host.
        for _ in 0..2 {
            assert_eq!(keyed(&s, &args, "k1").unwrap()["result"], later);
        }
    }
}

#[test]
fn an_unfinished_change_onto_another_agents_words_names_what_went() {
    use std::sync::atomic::Ordering::SeqCst;
    for share in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let (args, _, later) = onto_another_agents_words(&s, share);
        s.fail_rewrite.store(true, SeqCst);
        let e = keyed(&s, &args, "k1").unwrap_err();
        assert!(e.message.starts_with("memory_unavailable:"), "{e:?}");
        s.fail_rewrite.store(false, SeqCst);
        assert_eq!(keyed(&s, &args, "k1").unwrap()["result"], later);
        // All are told, so none is left as removed without an answer.
        let left: i64 = s
            .with_conn("acme", |c| {
                let sql = "SELECT COUNT(*) FROM unconfirmed WHERE message = 0";
                Ok(c.query_row(sql, [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(left, 0);
    }
}

#[test]
fn the_digest_goes_with_the_fact() {
    let d = tempfile::tempdir().unwrap();
    let (s, clock) = store(d.path());
    let who = person("ana", "a1", "sp1");
    // A fact with the key of a change under a digest that stands for its words.
    let changed = |text: &str, key: &str| {
        let id = save(&s, &who, text, "personal");
        pin(&s, &who, &id);
        keyed(&s, &json!({"id": id, "pinned": false}), key).unwrap();
        assert_eq!(digests(&s, &id), 1);
        assert!(!files_with(d.path(), key).is_empty(), "{key}");
        id
    };
    let gone = |id: &str, key: &str| {
        assert!(!live(&s, id), "{key}");
        assert_eq!(digests(&s, id), 0, "{key}");
        assert!(files_with(d.path(), key).is_empty(), "{key}");
    };
    let remembered = |args: Value| {
        remember(&s, &Rules::default(), &call(&who, &args, "run1", "")).unwrap();
    };

    let forgotten = changed("first", "digest-forget");
    remembered(json!({ "forget": forgotten }));
    gone(&forgotten, "digest-forget");

    let replaced = changed("second", "digest-replace");
    remembered(json!({
        "text": "second, corrected", "category": "preference", "scope": "personal",
        "replaces": replaced
    }));
    gone(&replaced, "digest-replace");

    let by_change = changed("third", "digest-change");
    ana(&s, json!({"id": by_change, "text": "third, corrected"})).unwrap();
    gone(&by_change, "digest-change");

    // The digest of the text change itself goes when the fact it made goes.
    let old = save(&s, &who, "fourth", "personal");
    let args = json!({"id": old, "text": "fourth, corrected"});
    let made = new_id(&keyed(&s, &args, "digest-made").unwrap());
    remembered(json!({ "forget": made }));
    gone(&made, "digest-made");

    // Both expiry passes.
    let one_list = changed("fifth", "digest-expiry");
    let all_lists = changed("sixth", "digest-daily");
    let shared = save(&s, &who, "seventh", "about_you");
    keyed(&s, &json!({"id": shared, "pinned": false}), "digest-shared").unwrap();
    clock.advance(chrono::Duration::days(91));
    let own = Scope::Personal {
        user_id: "ana".into(),
        agent_urn: "a1".into(),
    };
    s.retire_unused("acme", &own).unwrap();
    gone(&one_list, "digest-expiry");
    s.retire_unused_everywhere("acme").unwrap();
    gone(&all_lists, "digest-daily");
    gone(&shared, "digest-shared");

    // The erase of a Space. No change reaches a Space fact, so the row is put there.
    let in_space = save(&s, &who, "eighth", "space");
    s.with_conn("acme", |c| {
        Ok(c.execute(
            "INSERT INTO idempotency (scope_key, key, result, event_id, recorded) \
             VALUES ('about_you:3:ana', 'digest-erase', ?1, '', '')",
            [&in_space],
        )?)
    })
    .unwrap();
    let space = Scope::Space {
        space_id: "sp1".into(),
    };
    s.erase("acme", &space, clock.now()).unwrap();
    gone(&in_space, "digest-erase");

    // The person's own deletes: by id, and of each list.
    let by_id = changed("tenth", "digest-by-id");
    let listed = changed("eleventh", "digest-list");
    let shared = save(&s, &who, "twelfth", "about_you");
    keyed(
        &s,
        &json!({"id": shared, "pinned": false}),
        "digest-about-you",
    )
    .unwrap();
    let delete = |agent: &str, args: Value| {
        let mut caller = host("ana");
        caller.agent = agent.into();
        let call = EraseCall {
            caller: &caller,
            args: &args,
            idempotency_key: "",
        };
        erase(&s, &call).unwrap();
    };
    delete(ALL_AGENTS, json!({ "id": by_id }));
    gone(&by_id, "digest-by-id");
    delete("a1", json!({"all": "agent"}));
    gone(&listed, "digest-list");
    delete(ALL_AGENTS, json!({"all": "about_you"}));
    gone(&shared, "digest-about-you");

    // The answers that `remember` keeps in words stay.
    let args = json!({"text": "ninth", "category": "preference", "scope": "personal"});
    let answer = remember(&s, &Rules::default(), &call(&who, &args, "run1", "r1")).unwrap();
    let id = answer.split_whitespace().nth(1).unwrap();
    remembered(json!({ "forget": id }));
    let kept = s.idempotent_result("acme", &own.key(), "r1").unwrap();
    assert_eq!(kept, Some(answer));
}
