//! The `list` tool (ME-R519): what memory keeps about one person. Host-only and read only: it
//! writes nothing, makes no file and calls no model.
//!
//! The person comes from the stamp alone. The stamp's agent narrows the answer to that agent's
//! list; `urn:vam:host:me` stands for all of them. No text is ever logged.
//!
//! # Arguments
//!
//! All optional, and no other name is taken:
//! - `scope`: `"agent"` or `"about_you"`; without it both. With one agent in the stamp, only that
//!   agent's list is read, so `"about_you"` is then a bad request.
//! - `kind`: `"fact"` (the default) or `"message"`.
//!
//! # Answer
//!
//! `{"memories": [memory, ...]}`, where a memory is:
//! - `id`: `f_<ULID>`.
//! - `kind`: `"fact"` or `"message"`.
//! - `scope`: `"agent"` or `"about_you"`.
//! - `text`: whole.
//! - `category`: of a fact; a message has none.
//! - `agent_urn`: the agent that was told, also for About you.
//! - `pinned`: true or false.
//! - `saved_at`: when it was saved, for a message when it was sent. RFC 3339 in UTC, as stored.
//! - `last_used_at`: the same form; left out when it was never used.
//!
//! A fact past its unused days is left out. Pinned facts and messages do not expire.

use rusqlite::params;
use serde_json::{json, Map, Value};

use crate::error::{MemoryError, ToolError};
use crate::gate::Caller;
use crate::rules::Rules;
use crate::store::{tenant_db_path, valid_tenant, Scope, Store};

/// The category and lobe of a kept message.
const MESSAGE_LOBE: &str = "episode";

/// The stamp's agent when a call names none. It is no agent and goes into no key.
pub const ALL_AGENTS: &str = "urn:vam:host:me";

/// A person must be present, outside a shared app, with no Space.
fn locked_gate(caller: &Caller) -> Result<(), ToolError> {
    if !caller.run_source.is_empty() {
        return Err(ToolError::scope_refused(
            "no person is present in this run (locked rule)",
        ));
    }
    if !caller.app_id.is_empty() {
        return Err(ToolError::scope_refused(
            "memories are not listed in a shared app (locked rule)",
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
    if !caller.space.is_empty() {
        return Err(ToolError::scope_refused(
            "a person's memories are listed with no Space (locked rule)",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListScope {
    Agent,
    AboutYou,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Fact,
    Message,
}

/// The parsed arguments.
struct Filters {
    scope: Option<ListScope>,
    kind: Kind,
}

/// A refusal names the argument's rule, never its value.
fn parse(args: &Value) -> Result<Filters, ToolError> {
    let args = args
        .as_object()
        .ok_or_else(|| ToolError::bad_request("the arguments must be an object"))?;
    if args.keys().any(|k| !matches!(k.as_str(), "scope" | "kind")) {
        return Err(ToolError::bad_request("`list` takes no such argument"));
    }
    let scope = match word(args, "scope")? {
        None => None,
        Some("agent") => Some(ListScope::Agent),
        Some("about_you") => Some(ListScope::AboutYou),
        Some(_) => return Err(ToolError::bad_request("`scope` is `agent` or `about_you`")),
    };
    let kind = match word(args, "kind")? {
        None | Some("fact") => Kind::Fact,
        Some("message") => Kind::Message,
        Some(_) => return Err(ToolError::bad_request("`kind` is `fact` or `message`")),
    };
    Ok(Filters { scope, kind })
}

/// A string argument; absent and null are `None`.
fn word<'a>(args: &'a Map<String, Value>, name: &str) -> Result<Option<&'a str>, ToolError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(ToolError::bad_request("an argument has the wrong type")),
    }
}

/// The scope keys one call reads, all made from the stamped person.
#[derive(Default)]
struct Keys {
    /// The About you list.
    about_you: Option<String>,
    /// One agent's list.
    one: Option<String>,
    /// All agent lists: from the first key, up to but not including the second.
    every: Option<(String, String)>,
}

fn keys_of(caller: &Caller, scope: Option<ListScope>) -> Result<Keys, ToolError> {
    let personal = |agent: &str| {
        Scope::Personal {
            user_id: caller.user.clone(),
            agent_urn: agent.to_string(),
        }
        .key()
    };
    if caller.agent != ALL_AGENTS {
        if scope == Some(ListScope::AboutYou) {
            return Err(ToolError::bad_request("About you is not one agent's list"));
        }
        return Ok(Keys {
            one: Some(personal(&caller.agent)),
            ..Keys::default()
        });
    }
    let about_you = (scope != Some(ListScope::Agent)).then(|| {
        Scope::AboutYou {
            user_id: caller.user.clone(),
            agent_urn: String::new(),
        }
        .key()
    });
    // `personal:<length>:<user>:` and the same with `;`, the byte after `:`. Never `LIKE`: a user
    // id may hold `_` or `%`.
    let every = (scope != Some(ListScope::AboutYou)).then(|| {
        let from = personal("");
        let mut to = from.clone();
        to.pop();
        to.push(';');
        (from, to)
    });
    Ok(Keys {
        about_you,
        every,
        one: None,
    })
}

fn memory_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let message = r.get::<_, String>(4)? == MESSAGE_LOBE;
    let scope = match r.get::<_, String>(1)?.as_str() {
        "about_you" => "about_you",
        _ => "agent",
    };
    let mut memory = json!({
        "id": r.get::<_, String>(0)?,
        "kind": if message { "message" } else { "fact" },
        "scope": scope,
        "text": r.get::<_, String>(2)?,
        "agent_urn": r.get::<_, Option<String>>(5)?.unwrap_or_default(),
        "pinned": r.get::<_, i64>(6)? != 0,
        "saved_at": r.get::<_, String>(7)?,
    });
    if !message {
        memory["category"] = json!(r.get::<_, String>(3)?);
    }
    if let Some(used) = r.get::<_, Option<String>>(8)? {
        memory["last_used_at"] = json!(used);
    }
    Ok(memory)
}

/// Run one `list` call. About you is listed also while the rules have it off: it is still kept.
pub fn list(
    store: &Store,
    _rules: &Rules,
    caller: &Caller,
    args: &Value,
) -> Result<Value, ToolError> {
    locked_gate(caller)?;
    let filters = parse(args)?;
    let keys = keys_of(caller, filters.scope)?;
    // A tenant that never saved anything has no file, and this makes none.
    let path = tenant_db_path(store.state_dir(), &caller.tenant);
    if !path.try_exists().map_err(|e| MemoryError::io(&path, e))? {
        return Ok(json!({ "memories": [] }));
    }
    let (from, to) = keys.every.unzip();
    let cutoff = store.expiry_cutoff();
    // Only SELECTs: no retire pass, no `last_used`, no removal finished (ME-R507).
    let memories = store.with_conn(&caller.tenant, |conn| {
        let mut st = conn.prepare(
            "SELECT id, scope, text, category, lobe, agent_urn, pinned, valid_from, last_used \
             FROM facts WHERE retired_at IS NULL \
             AND (scope_key = ?1 OR scope_key = ?2 OR (scope_key >= ?3 AND scope_key < ?4)) \
             AND (lobe = ?5) = ?6 \
             AND (lobe = ?5 OR pinned = 1 OR COALESCE(last_used, recorded) >= ?7)",
        )?;
        let rows = st.query_map(
            params![
                keys.about_you,
                keys.one,
                from,
                to,
                MESSAGE_LOBE,
                filters.kind == Kind::Message,
                cutoff
            ],
            memory_from_row,
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })?;
    tracing::info!(found = memories.len(), "memory list");
    Ok(json!({ "memories": memories }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{Clock, TestClock};
    use crate::ingest::{ingest, IngestCall};
    use crate::remember::remember;
    use crate::store::tests_support::store;
    use crate::store::{tenant_db_path, Asker};
    use crate::testkit::{call, capture_logs, person};

    fn save(s: &Store, who: &Caller, text: &str, scope: &str) -> String {
        let args =
            json!({"text": text, "category": "preference", "scope": scope, "keep_both": true});
        let answer = remember(s, &Rules::default(), &call(who, &args, "run1", "")).unwrap();
        answer.split_whitespace().nth(1).unwrap().to_string()
    }

    /// The call as vamd sends it: a person and an agent, no Space and no thread.
    fn host(user: &str, agent: &str) -> Caller {
        let mut c = person(user, agent, "");
        c.thread.clear();
        c
    }

    fn texts(out: &Value) -> Vec<String> {
        let mut texts: Vec<String> = out["memories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap().to_string())
            .collect();
        texts.sort();
        texts
    }

    fn found(s: &Store, who: &Caller, args: Value) -> Vec<String> {
        texts(&list(s, &Rules::default(), who, &args).unwrap())
    }

    #[test]
    fn the_person_comes_from_the_stamp() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        save(&s, &person("ana", "a1", ""), "Ana likes tea", "personal");
        save(&s, &person("ben", "a1", ""), "Ben likes coffee", "personal");
        assert_eq!(
            found(&s, &host("ana", ALL_AGENTS), json!({})),
            ["Ana likes tea"]
        );
        assert_eq!(found(&s, &host("ana", "a1"), json!({})), ["Ana likes tea"]);
        // Nothing in the arguments can name a person or a list.
        for args in [
            json!({"user_id": "ben"}),
            json!({"user": "ben"}),
            json!({"agent_urn": "a2"}),
        ] {
            let e = list(&s, &Rules::default(), &host("ana", "a1"), &args).unwrap_err();
            assert!(e.message.starts_with("memory_bad_request:"), "{e:?}");
        }
    }

    #[test]
    fn no_person_or_an_app_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        save(&s, &person("ana", "a1", ""), "Ana likes tea", "personal");
        let mut triggered = host("ana", "a1");
        triggered.run_source = "broker:vam.schedule".into();
        let mut app = host("ana", "a1");
        app.app_id = "app_1".into();
        let mut in_space = host("ana", "a1");
        in_space.space = "sp1".into();
        let mut no_tenant = host("ana", "a1");
        no_tenant.tenant.clear();
        let mut bad_tenant = host("ana", "a1");
        bad_tenant.tenant = "../acme".into();
        for who in [
            triggered,
            app,
            in_space,
            no_tenant,
            bad_tenant,
            host("", "a1"),
            host("ana", ""),
            Caller::from_context(None),
        ] {
            let open = Rules {
                shared_app_memory: true,
                ..Rules::default()
            };
            let e = list(&s, &open, &who, &json!({})).unwrap_err();
            assert!(
                e.message.starts_with("memory_scope_refused:"),
                "{who:?}: {e:?}"
            );
        }
    }

    fn say(s: &Store, clock: &TestClock, who: &Caller, text: &str) -> String {
        let args = json!({"text": text, "said_at": clock.now().to_rfc3339()});
        let call = IngestCall {
            caller: who,
            args: &args,
            run_id: "run2",
            idempotency_key: "",
        };
        let answer = ingest(s, &Rules::default(), &call).unwrap();
        answer.split_whitespace().nth(1).unwrap().to_string()
    }

    fn all(user: &str) -> Caller {
        host(user, ALL_AGENTS)
    }

    #[test]
    fn filters_are_joined() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let (one, two) = (person("ana", "a1", ""), person("ana", "a2", ""));
        save(&s, &one, "fact of one", "personal");
        save(&s, &two, "fact of two", "personal");
        save(&s, &one, "shared by one", "about_you");
        say(&s, &clock, &one, "message to one");
        say(&s, &clock, &two, "message to two");
        for (agent, args, want) in [
            (
                ALL_AGENTS,
                json!({}),
                vec!["fact of one", "fact of two", "shared by one"],
            ),
            (
                ALL_AGENTS,
                json!({"kind": "fact", "scope": null}),
                vec!["fact of one", "fact of two", "shared by one"],
            ),
            (
                ALL_AGENTS,
                json!({"scope": "agent"}),
                vec!["fact of one", "fact of two"],
            ),
            (
                ALL_AGENTS,
                json!({"scope": "about_you"}),
                vec!["shared by one"],
            ),
            (
                ALL_AGENTS,
                json!({"kind": "message"}),
                vec!["message to one", "message to two"],
            ),
            (
                ALL_AGENTS,
                json!({"kind": "message", "scope": "agent"}),
                vec!["message to one", "message to two"],
            ),
            (
                ALL_AGENTS,
                json!({"kind": "message", "scope": "about_you"}),
                vec![],
            ),
            ("a1", json!({}), vec!["fact of one"]),
            ("a1", json!({"scope": "agent"}), vec!["fact of one"]),
            ("a2", json!({"kind": "message"}), vec!["message to two"]),
            ("unknown", json!({}), vec![]),
            // A part of an agent's URN is another agent.
            ("a", json!({}), vec![]),
        ] {
            assert_eq!(
                found(&s, &host("ana", agent), args.clone()),
                want,
                "{agent} {args}"
            );
        }
        for (agent, args) in [
            ("a1", json!({"scope": "about_you"})),
            (ALL_AGENTS, json!({"scope": "space"})),
            (ALL_AGENTS, json!({"kind": "episode"})),
            (ALL_AGENTS, json!({"kind": 1})),
            (ALL_AGENTS, json!({"limit": 1})),
            (ALL_AGENTS, json!([])),
        ] {
            let e = list(&s, &Rules::default(), &host("ana", agent), &args).unwrap_err();
            assert!(e.message.starts_with("memory_bad_request:"), "{e:?}");
        }
    }

    #[test]
    fn another_persons_rows_are_never_read() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let ben = person("ben", "a1", "sp1");
        save(&s, &ben, "Ben alone", "personal");
        save(&s, &ben, "Ben shared", "about_you");
        say(&s, &clock, &ben, "Ben said");
        // A Space fact is on no list, not even its writer's.
        save(&s, &ben, "For the Space", "space");
        let mut elsewhere = person("ana", "a1", "");
        elsewhere.tenant = "other".into();
        save(&s, &elsewhere, "Ana elsewhere", "personal");
        for agent in ["a1", ALL_AGENTS] {
            for kind in ["fact", "message"] {
                let out = found(&s, &host("ana", agent), json!({"kind": kind}));
                assert!(out.is_empty(), "{agent} {kind}: {out:?}");
            }
        }
        assert_eq!(
            found(&s, &all("ben"), json!({})),
            ["Ben alone", "Ben shared"]
        );
    }

    #[test]
    fn a_person_id_that_starts_alike_is_another_person() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        // Alike at the start, or alike to `LIKE`, or holding the key's own separator.
        let users = [
            "ann", "anna", "a_n", "aXn", "a%", "abc", "a:b", "ANN", "ann;",
        ];
        for user in users {
            let who = person(user, "a1", "");
            save(&s, &who, &format!("fact {user}"), "personal");
            save(&s, &who, &format!("shared {user}"), "about_you");
            say(&s, &clock, &who, &format!("message {user}"));
        }
        for user in users {
            assert_eq!(
                found(&s, &all(user), json!({})),
                [format!("fact {user}"), format!("shared {user}")]
            );
            assert_eq!(
                found(&s, &all(user), json!({"kind": "message"})),
                [format!("message {user}")]
            );
        }
        for user in ["an", "a", "%", "_"] {
            assert!(found(&s, &all(user), json!({})).is_empty(), "{user}");
        }
    }

    #[test]
    fn a_message_is_whole() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let who = person("ana", "urn:vam:agent:a1", "");
        let text = "\u{e9} long\n".repeat(500);
        let text = text.trim();
        assert!(text.chars().count() > 3000);
        let id = say(&s, &clock, &who, text);
        let out = list(
            &s,
            &Rules::default(),
            &all("ana"),
            &json!({"kind": "message"}),
        )
        .unwrap();
        assert_eq!(
            out,
            json!({"memories": [{
                "id": id, "kind": "message", "scope": "agent", "text": text,
                "agent_urn": "urn:vam:agent:a1", "pinned": false,
                "saved_at": "2026-01-01T00:00:00.000Z",
            }]})
        );
        // A fact has its category, also one in About you, which keeps the agent that was told.
        let id = save(&s, &who, "Reply in German", "about_you");
        s.mark_used("acme", std::slice::from_ref(&id)).unwrap();
        let out = list(&s, &Rules::default(), &all("ana"), &json!({})).unwrap();
        assert_eq!(
            out,
            json!({"memories": [{
                "id": id, "kind": "fact", "scope": "about_you", "text": "Reply in German",
                "category": "preference", "agent_urn": "urn:vam:agent:a1", "pinned": false,
                "saved_at": "2026-01-01T00:00:00.000Z",
                "last_used_at": "2026-01-01T00:00:00.000Z",
            }]})
        );
    }

    #[test]
    fn reading_writes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let who = person("ana", "a1", "");
        save(&s, &who, "Old and unused", "personal");
        let gone = save(&s, &who, "Forgotten", "personal");
        // A removal that is not finished stays so.
        s.fail_rewrite
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(s.forget("acme", &gone, Asker::default(), None).is_err());
        s.fail_rewrite
            .store(false, std::sync::atomic::Ordering::SeqCst);
        clock.advance(chrono::Duration::days(91));
        save(&s, &who, "Fresh", "personal");
        say(&s, &clock, &who, "A message");
        let file = tenant_db_path(d.path(), "acme");
        let state = || {
            let facts: Vec<String> = s
                .with_conn("acme", |c| {
                    let mut st = c.prepare(
                        "SELECT id || COALESCE(last_used, '-') || COALESCE(retired_at, '-') \
                         FROM facts UNION ALL SELECT task FROM upkeep \
                         UNION ALL SELECT fact_id FROM unconfirmed \
                         UNION ALL SELECT CAST(total_changes() AS TEXT)",
                    )?;
                    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
                    Ok(rows.collect::<Result<_, _>>()?)
                })
                .unwrap();
            (
                facts,
                s.events("acme").unwrap(),
                std::fs::read(&file).unwrap(),
            )
        };
        let before = state();
        assert_eq!(found(&s, &all("ana"), json!({})), ["Fresh"]);
        assert_eq!(
            found(&s, &host("ana", "a1"), json!({"kind": "message"})),
            ["A message"]
        );
        assert!(state() == before);
        // A tenant without a file gets an empty list and no file.
        let mut other = all("ana");
        other.tenant = "new".into();
        assert!(found(&s, &other, json!({})).is_empty());
        assert!(!tenant_db_path(d.path(), "new").exists());
    }

    #[test]
    fn an_expired_fact_is_left_out() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let who = person("ana", "a1", "");
        save(&s, &who, "unused", "personal");
        save(&s, &who, "shared unused", "about_you");
        let used = save(&s, &who, "used", "personal");
        let pinned = save(&s, &who, "pinned", "personal");
        s.set_pinned("acme", &pinned, true).unwrap();
        say(&s, &clock, &who, "a message");
        clock.advance(chrono::Duration::days(1));
        s.mark_used("acme", &[used]).unwrap();
        // On the last day everything is still there.
        clock.advance(chrono::Duration::days(89));
        assert_eq!(
            found(&s, &all("ana"), json!({})),
            ["pinned", "shared unused", "unused", "used"]
        );
        clock.advance(chrono::Duration::milliseconds(1));
        assert_eq!(found(&s, &all("ana"), json!({})), ["pinned", "used"]);
        clock.advance(chrono::Duration::days(1000));
        assert_eq!(found(&s, &all("ana"), json!({})), ["pinned"]);
        assert_eq!(
            found(&s, &all("ana"), json!({"kind": "message"})),
            ["a message"]
        );
    }

    #[test]
    fn about_you_off_is_still_listed() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        save(&s, &person("ana", "a1", ""), "Reply in German", "about_you");
        let mut off = Rules::default();
        off.max_facts.about_you = 0;
        for args in [json!({}), json!({"scope": "about_you"})] {
            let out = list(&s, &off, &all("ana"), &args).unwrap();
            assert_eq!(texts(&out), ["Reply in German"], "{args}");
        }
    }

    #[test]
    fn no_words_are_logged() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let who = person("ana", "a1", "");
        save(&s, &who, "Zanzibar updates", "personal");
        say(&s, &clock, &who, "quokka message");
        let ((), log) = capture_logs(|| {
            found(&s, &all("ana"), json!({}));
            found(&s, &all("ana"), json!({"kind": "message"}));
            for args in [json!({"kind": "wombat"}), json!({"numbat": "bilby"})] {
                let e = list(&s, &Rules::default(), &all("ana"), &args).unwrap_err();
                for word in ["wombat", "numbat", "bilby"] {
                    assert!(!e.message.contains(word), "{e:?}");
                }
            }
        });
        assert!(log.contains("memory list"), "{log}");
        for word in ["anzibar", "updates", "quokka", "wombat", "bilby"] {
            assert!(!log.contains(word), "{word}: {log}");
        }
    }
}
