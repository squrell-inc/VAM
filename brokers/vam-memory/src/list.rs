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
//! - `q`: at most 500 characters, trimmed; empty is as absent. A memory is kept when its text has
//!   every word of it, each at the start of a word, letter case not counted. Accents of Latin
//!   letters with one mark are not counted; other accented letters are matched as typed. Without
//!   a letter or digit it finds nothing. Only the word index is read, no model.
//! - `page_size`: a whole number. Absent or 0 is 50, and more than 100 counts as 100.
//! - `before`: `{"at": string, "id": string}`, the `next` of the page before. Only memories that
//!   come after that row in the order are answered. It gives no right: the person still comes
//!   from the stamp. Any two strings are taken, so the host checks a token's shape.
//!
//! # Answer
//!
//! `{"memories": [memory, ...], "next": {"at": string, "id": string}}`, newest first by `saved_at`,
//! then by id (the higher first). `next` is left out on the last page. Its `at` and `id` are the
//! `saved_at` and `id` of the last row, unchanged; give them back as `before`. A memory is:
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

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::error::{MemoryError, ToolError};
use crate::gate::Caller;
use crate::rules::Rules;
use crate::store::{tenant_db_path, valid_tenant, Scope, Store};

/// The category and lobe of a kept message.
const MESSAGE_LOBE: &str = "episode";

const DEFAULT_PAGE_SIZE: usize = 50;
const MAX_PAGE_SIZE: usize = 100;
const MAX_QUERY_CHARS: usize = 500;

/// The stamp's agent when a call names none. It is no agent and goes into no key.
pub const ALL_AGENTS: &str = "urn:vam:host:me";

/// The gate of a person's own memories, for `list` and `change`: a person must be present, outside a
/// shared app, with no Space.
pub(crate) fn person_gate(caller: &Caller) -> Result<(), ToolError> {
    if !caller.run_source.is_empty() {
        return Err(ToolError::scope_refused(
            "no person is present in this run (locked rule)",
        ));
    }
    if !caller.app_id.is_empty() {
        return Err(ToolError::scope_refused(
            "a person's memories are not reached from a shared app (locked rule)",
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
            "a person's memories are reached with no Space (locked rule)",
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
    words: Words,
    page_size: usize,
    /// The time and id of the last row of the page before.
    before: Option<(String, String)>,
}

/// What `q` asks for.
enum Words {
    Any,
    /// A `q` without a letter or digit.
    Nothing,
    /// An FTS5 query: every word, each as the start of a word.
    All(String),
}

/// A refusal names the argument's rule, never its value.
fn parse(args: &Value) -> Result<Filters, ToolError> {
    let args = args
        .as_object()
        .ok_or_else(|| ToolError::bad_request("the arguments must be an object"))?;
    const NAMES: [&str; 5] = ["scope", "kind", "q", "page_size", "before"];
    if args.keys().any(|k| !NAMES.contains(&k.as_str())) {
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
    let q = word(args, "q")?.map(str::trim).unwrap_or_default();
    if q.chars().count() > MAX_QUERY_CHARS {
        return Err(ToolError::bad_request("`q` is over 500 characters"));
    }
    Ok(Filters {
        scope,
        kind,
        words: words_of(q),
        page_size: page_size(args.get("page_size"))?,
        before: before(args.get("before"))?,
    })
}

/// Split as the word index does: an accent written as a mark of its own stays in its word. Every
/// word is quoted, so no sign in `q` acts as search syntax.
fn words_of(q: &str) -> Words {
    if q.is_empty() {
        return Words::Any;
    }
    let is_accent = |c: char| ('\u{300}'..='\u{36f}').contains(&c);
    let words: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric() && !is_accent(c))
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{w}\"*"))
        .collect();
    if words.is_empty() {
        Words::Nothing
    } else {
        Words::All(words.join(" AND "))
    }
}

/// A number arrives as a float, so a whole one is taken in either form.
fn page_size(value: Option<&Value>) -> Result<usize, ToolError> {
    let n = match value {
        None | Some(Value::Null) => return Ok(DEFAULT_PAGE_SIZE),
        Some(v) => v.as_f64().filter(|n| n.fract() == 0.0 && *n >= 0.0),
    };
    match n {
        Some(0.0) => Ok(DEFAULT_PAGE_SIZE),
        Some(n) => Ok(n.min(MAX_PAGE_SIZE as f64) as usize),
        None => Err(ToolError::bad_request("`page_size` must be a whole number")),
    }
}

fn before(value: Option<&Value>) -> Result<Option<(String, String)>, ToolError> {
    let value = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    let part = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_string);
    match (value.as_object().map(Map::len), part("at"), part("id")) {
        (Some(2), Some(at), Some(id)) => Ok(Some((at, id))),
        _ => Err(ToolError::bad_request("`before` is `{at, id}`")),
    }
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

/// The columns of `facts` that [`memory_from_row`] reads, in its order.
const MEMORY_COLS: &str =
    "id, scope, text, category, lobe, agent_urn, pinned, valid_from, last_used";

/// One live memory by id, in the shape `list` answers it. The caller has checked whose it is.
pub(crate) fn memory_by_id(
    store: &Store,
    tenant: &str,
    id: &str,
) -> Result<Option<Value>, MemoryError> {
    store.with_conn(tenant, |conn| {
        let sql = format!("SELECT {MEMORY_COLS} FROM facts WHERE id = ?1 AND retired_at IS NULL");
        Ok(conn.query_row(&sql, [id], memory_from_row).optional()?)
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
    person_gate(caller)?;
    let filters = parse(args)?;
    let keys = keys_of(caller, filters.scope)?;
    let fts = match filters.words {
        Words::Any => None,
        Words::All(fts) => Some(fts),
        Words::Nothing => return Ok(json!({ "memories": [] })),
    };
    // A tenant that never saved anything has no file, and this makes none.
    let path = tenant_db_path(store.state_dir(), &caller.tenant);
    if !path.try_exists().map_err(|e| MemoryError::io(&path, e))? {
        return Ok(json!({ "memories": [] }));
    }
    let (from, to) = keys.every.unzip();
    let (at, id) = filters.before.unzip();
    // One row more than asked says whether there is a next page.
    let limit = filters.page_size as i64 + 1;
    let cutoff = store.expiry_cutoff();
    // Only SELECTs: no retire pass, no `last_used`, no removal finished (ME-R507).
    let mut memories = store.with_conn(&caller.tenant, |conn| {
        let search = if fts.is_some() {
            "id IN (SELECT fact_id FROM facts_fts WHERE facts_fts MATCH ?8)"
        } else {
            "?8 IS NULL"
        };
        // Never `rowid`: a rewrite of the file may change it.
        let mut st = conn.prepare(&format!(
            "SELECT {MEMORY_COLS} FROM facts WHERE retired_at IS NULL \
             AND (scope_key = ?1 OR scope_key = ?2 OR (scope_key >= ?3 AND scope_key < ?4)) \
             AND (lobe = ?5) = ?6 \
             AND (lobe = ?5 OR pinned = 1 OR COALESCE(last_used, recorded) >= ?7) \
             AND {search} \
             AND (?9 IS NULL OR valid_from < ?9 OR (valid_from = ?9 AND id < ?10)) \
             ORDER BY valid_from DESC, id DESC LIMIT ?11"
        ))?;
        let rows = st.query_map(
            params![
                keys.about_you,
                keys.one,
                from,
                to,
                MESSAGE_LOBE,
                filters.kind == Kind::Message,
                cutoff,
                fts,
                at,
                id,
                limit
            ],
            memory_from_row,
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })?;
    let more = memories.len() > filters.page_size;
    memories.truncate(filters.page_size);
    let tenant = caller.tenant.as_str();
    tracing::info!(tenant, found = memories.len(), more, "memory list");
    let next = memories
        .last()
        .filter(|_| more)
        .map(|last| json!({ "at": last["saved_at"], "id": last["id"] }));
    let mut out = json!({ "memories": memories });
    if let Some(next) = next {
        out["next"] = next;
    }
    Ok(out)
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
            (ALL_AGENTS, json!({"q": 1})),
            (ALL_AGENTS, json!({"q": "x".repeat(501)})),
            (ALL_AGENTS, json!({"page_size": -1})),
            (ALL_AGENTS, json!({"page_size": 1.5})),
            (ALL_AGENTS, json!({"page_size": "2"})),
            (ALL_AGENTS, json!({"before": "f_1"})),
            (ALL_AGENTS, json!({"before": {"at": "t"}})),
            (
                ALL_AGENTS,
                json!({"before": {"at": "t", "id": "f_1", "user": "ben"}}),
            ),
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
            found(&s, &all("ana"), json!({"q": "quokka zanzibar"}));
            found(&s, &all("ana"), json!({"q": "zanzib", "kind": "message"}));
            for args in [
                json!({"kind": "wombat"}),
                json!({"numbat": "bilby"}),
                json!({"q": "wombat", "page_size": "bilby"}),
            ] {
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

    /// The texts of every page, in order, `size` at a time.
    fn pages(s: &Store, who: &Caller, size: usize) -> Vec<Vec<String>> {
        pages_of(s, who, json!({ "page_size": size }))
    }

    fn pages_of(s: &Store, who: &Caller, mut args: Value) -> Vec<Vec<String>> {
        let mut pages = Vec::new();
        loop {
            let out = list(s, &Rules::default(), who, &args).unwrap();
            pages.push(in_order(&out));
            let Some(next) = out.get("next") else {
                return pages;
            };
            args["before"] = next.clone();
        }
    }

    fn in_order(out: &Value) -> Vec<String> {
        out["memories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap().to_string())
            .collect()
    }

    /// `n` facts, three at each time, and their texts newest first.
    fn numbered(s: &Store, clock: &TestClock, n: usize) -> (Vec<String>, Vec<String>) {
        let who = person("ana", "a1", "");
        let ids: Vec<String> = (0..n)
            .map(|i| {
                if i % 3 == 0 {
                    clock.advance(chrono::Duration::seconds(1));
                }
                let scope = if i % 2 == 0 { "personal" } else { "about_you" };
                save(s, &who, &format!("fact {i:03}"), scope)
            })
            .collect();
        let texts = (0..n).rev().map(|i| format!("fact {i:03}")).collect();
        (ids, texts)
    }

    #[test]
    fn pages_have_no_gap_and_no_repeat() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let (_, newest) = numbered(&s, &clock, 120);
        for size in [1, 7, 40, 100] {
            let got = pages(&s, &all("ana"), size);
            assert_eq!(got.concat(), newest, "{size}");
            assert_eq!(got.len(), 120usize.div_ceil(size), "{size}");
        }
        // The default, 0 and more than the most.
        for (args, want) in [
            (json!({}), 50),
            (json!({"page_size": 0}), 50),
            (json!({"page_size": 2.0}), 2),
            (json!({"page_size": 101}), 100),
            (json!({"page_size": 1e30}), 100),
        ] {
            let out = list(&s, &Rules::default(), &all("ana"), &args).unwrap();
            assert_eq!(in_order(&out).len(), want, "{args}");
            let last = &out["memories"][want - 1];
            assert_eq!(
                out["next"],
                json!({"at": last["saved_at"], "id": last["id"]})
            );
        }
        // A full last page says there is no next one.
        assert_eq!(pages(&s, &all("ana"), 60).len(), 2);
    }

    /// A message that was typed first may be kept last: the time decides, not the id.
    #[test]
    fn the_order_is_by_the_time_saved_not_by_id() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let who = person("ana", "a1", "");
        let first = say(&s, &clock, &who, "kept first");
        let hour = chrono::Duration::hours(1);
        clock.advance(hour);
        let said_at = (clock.now() - hour - hour).to_rfc3339();
        let args = json!({"text": "kept second, said before", "said_at": said_at});
        let call = IngestCall {
            caller: &who,
            args: &args,
            run_id: "run3",
            idempotency_key: "",
        };
        let answer = ingest(&s, &Rules::default(), &call).unwrap();
        assert!(answer.split_whitespace().nth(1).unwrap() > first.as_str());
        let ask = json!({"kind": "message", "page_size": 1});
        assert_eq!(
            pages_of(&s, &all("ana"), ask),
            [["kept first"], ["kept second, said before"]]
        );
    }

    #[test]
    fn a_row_deleted_between_pages_moves_none() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let (ids, newest) = numbered(&s, &clock, 9);
        let ask = json!({"page_size": 4});
        let first = list(&s, &Rules::default(), &all("ana"), &ask).unwrap();
        assert_eq!(in_order(&first), newest[..4]);
        // The last row shown, one already shown and one still to come go; a new one is saved.
        for i in [5, 7, 2] {
            assert!(s.retire("acme", &ids[i]).unwrap());
        }
        clock.advance(chrono::Duration::seconds(1));
        save(&s, &person("ana", "a1", ""), "saved later", "personal");
        let ask = json!({"page_size": 4, "before": first["next"]});
        let second = list(&s, &Rules::default(), &all("ana"), &ask).unwrap();
        assert_eq!(
            in_order(&second),
            ["fact 004", "fact 003", "fact 001", "fact 000"]
        );
        assert!(second.get("next").is_none());
    }

    #[test]
    fn a_rewrite_of_the_file_moves_none() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let ben = person("ben", "a1", "");
        let gone = save(&s, &ben, "Ben's, saved first", "personal");
        let (_, newest) = numbered(&s, &clock, 9);
        let ask = json!({"page_size": 4});
        let first = list(&s, &Rules::default(), &all("ana"), &ask).unwrap();
        // A forget writes the file anew.
        assert!(s.forget("acme", &gone, Asker::default(), None).unwrap());
        s.with_conn("acme", |c| {
            Ok(c.execute_batch("UPDATE facts SET rowid = 1000 - rowid")?)
        })
        .unwrap();
        let ask = json!({"page_size": 100, "before": first["next"]});
        let rest = list(&s, &Rules::default(), &all("ana"), &ask).unwrap();
        assert_eq!([in_order(&first), in_order(&rest)].concat(), newest);
    }

    /// What `q` finds among the facts, in the order of the texts.
    fn search(s: &Store, q: &str) -> Vec<String> {
        found(s, &all("ana"), json!({ "q": q }))
    }

    fn searched() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let who = person("ana", "a1", "");
        save(&s, &who, "Client reports go to Ren\u{e9}e", "personal");
        save(&s, &who, "Client lunches are vegetarian", "about_you");
        (d, s)
    }

    const REPORTS: &str = "Client reports go to Ren\u{e9}e";
    const LUNCHES: &str = "Client lunches are vegetarian";

    #[test]
    fn every_word_must_be_there() {
        let (_d, s) = searched();
        assert_eq!(search(&s, "client"), [LUNCHES, REPORTS]);
        assert_eq!(search(&s, "reports CLIENT"), [REPORTS]);
        assert!(search(&s, "reports vegetarian").is_empty());
        // Empty is as none. The agent and the category are not searched.
        assert_eq!(search(&s, "  "), [LUNCHES, REPORTS]);
        assert!(search(&s, "preference").is_empty());
        // Many words are one query.
        assert_eq!(search(&s, &"c ".repeat(250)), [LUNCHES, REPORTS]);
        // Newest first stays the order, and the pages hold.
        let ask = json!({"q": "client", "page_size": 1});
        let first = list(&s, &Rules::default(), &all("ana"), &ask).unwrap();
        let ask = json!({"q": "client", "page_size": 1, "before": first["next"]});
        let second = list(&s, &Rules::default(), &all("ana"), &ask).unwrap();
        assert_eq!(
            [in_order(&first), in_order(&second)].concat(),
            [LUNCHES, REPORTS]
        );
        assert!(second.get("next").is_none());
    }

    #[test]
    fn q_is_joined_with_the_other_filters() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let (one, two) = (person("ana", "a1", ""), person("ana", "a2", ""));
        save(&s, &one, "lunch at noon", "personal");
        save(&s, &two, "lunch at one", "personal");
        save(&s, &one, "lunch is vegetarian", "about_you");
        save(&s, &one, "standup at nine", "personal");
        say(&s, &clock, &one, "book lunch");
        say(&s, &clock, &two, "cancel lunch");
        say(&s, &clock, &one, "book a room");
        let ben = person("ben", "a1", "");
        save(&s, &ben, "lunch with Ben", "personal");
        say(&s, &clock, &ben, "Ben asks about lunch");
        for (user, agent, args, want) in [
            (
                "ana",
                ALL_AGENTS,
                json!({}),
                vec!["lunch at noon", "lunch at one", "lunch is vegetarian"],
            ),
            (
                "ana",
                ALL_AGENTS,
                json!({"kind": "message"}),
                vec!["book lunch", "cancel lunch"],
            ),
            ("ana", "a1", json!({}), vec!["lunch at noon"]),
            ("ana", "a1", json!({"kind": "message"}), vec!["book lunch"]),
            (
                "ana",
                ALL_AGENTS,
                json!({"scope": "agent"}),
                vec!["lunch at noon", "lunch at one"],
            ),
            (
                "ana",
                ALL_AGENTS,
                json!({"scope": "about_you"}),
                vec!["lunch is vegetarian"],
            ),
            ("ben", ALL_AGENTS, json!({}), vec!["lunch with Ben"]),
            (
                "ben",
                "a1",
                json!({"kind": "message"}),
                vec!["Ben asks about lunch"],
            ),
        ] {
            let mut args = args;
            args["q"] = json!("lunch");
            assert_eq!(
                found(&s, &host(user, agent), args.clone()),
                want,
                "{user} {agent} {args}"
            );
        }
    }

    #[test]
    fn the_start_of_a_word_is_enough() {
        let (_d, s) = searched();
        assert_eq!(search(&s, "veg lun"), [LUNCHES]);
        assert!(search(&s, "getarian").is_empty());
        // Accents do not count, also one written as a mark of its own.
        for q in ["rene", "Ren\u{e9}", "rene\u{301}e", "RENE\u{301}"] {
            assert_eq!(search(&s, q), [REPORTS], "{q}");
        }
    }

    #[test]
    fn search_signs_are_only_text() {
        let (_d, s) = searched();
        for q in [
            "\"client\" lunches*",
            "client-lunches",
            "(lunches) ^client:",
            "text:lunches",
        ] {
            let want: &[&str] = if q.starts_with("text") {
                &[]
            } else {
                &[LUNCHES]
            };
            assert_eq!(search(&s, q), want, "{q}");
        }
        // Words of the search language are words here.
        for q in ["client OR nothing", "client NOT lunches", "NEAR(client)"] {
            assert!(search(&s, q).is_empty(), "{q}");
        }
        for q in ["*", "\"", "- : ()", "%", "\u{301}"] {
            assert!(search(&s, q).is_empty(), "{q}");
        }
    }
}
