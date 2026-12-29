use serde_json::{json, Value};

use super::*;
use crate::ingest::{ingest, IngestCall};
use crate::list::{list, ALL_AGENTS};
use crate::remember::remember;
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

fn run_as(s: &Store, rules: &Rules, who: &Caller, args: Value) -> Result<Value, ToolError> {
    let call = ChangeCall {
        caller: who,
        args: &args,
    };
    change(s, rules, &call)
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
        ] {
            let out = ana(&s, args).unwrap();
            assert_eq!(
                out["result"],
                format!("Remembered {id} ({kind}, already saved)")
            );
            assert_eq!(&new_id(&out), id);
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
