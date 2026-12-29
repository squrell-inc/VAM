//! The `list` tool (ME-R519): what memory keeps about one person. Host-only and read only: it
//! writes nothing, makes no file and calls no model.
//!
//! The person comes from the stamp alone. The stamp's agent narrows the answer to that agent's
//! list; `urn:vam:host:me` stands for all of them. No text is ever logged.

use rusqlite::params;
use serde_json::{json, Value};

use crate::error::{MemoryError, ToolError};
use crate::gate::Caller;
use crate::rules::Rules;
use crate::store::{tenant_db_path, valid_tenant, Scope, Store};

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

/// The scope keys one call reads, all made from the stamped person.
struct Keys {
    /// The About you list.
    about_you: Option<String>,
    /// One agent's list.
    one: Option<String>,
    /// All agent lists: from the first key, up to but not including the second.
    every: Option<(String, String)>,
}

fn keys_of(caller: &Caller) -> Keys {
    let personal = |agent: &str| {
        Scope::Personal {
            user_id: caller.user.clone(),
            agent_urn: agent.to_string(),
        }
        .key()
    };
    let about_you = Scope::AboutYou {
        user_id: caller.user.clone(),
        agent_urn: String::new(),
    }
    .key();
    if caller.agent != ALL_AGENTS {
        return Keys {
            about_you: None,
            one: Some(personal(&caller.agent)),
            every: None,
        };
    }
    // `personal:<length>:<user>:` and the same with `;`, the byte after `:`. Never `LIKE`: a user
    // id may hold `_` or `%`.
    let from = personal("");
    let mut to = from.clone();
    to.pop();
    to.push(';');
    Keys {
        about_you: Some(about_you),
        one: None,
        every: Some((from, to)),
    }
}

/// Run one `list` call. `Ok` is `{"memories": [{id, text}]}`.
pub fn list(
    store: &Store,
    _rules: &Rules,
    caller: &Caller,
    args: &Value,
) -> Result<Value, ToolError> {
    locked_gate(caller)?;
    if !args.as_object().is_some_and(|a| a.is_empty()) {
        return Err(ToolError::bad_request("`list` takes no such argument"));
    }
    // A tenant that never saved anything has no file, and this makes none.
    let path = tenant_db_path(store.state_dir(), &caller.tenant);
    if !path.try_exists().map_err(|e| MemoryError::io(&path, e))? {
        return Ok(json!({ "memories": [] }));
    }
    let keys = keys_of(caller);
    let (from, to) = keys.every.unzip();
    let memories = store.with_conn(&caller.tenant, |conn| {
        let mut st = conn.prepare(
            "SELECT id, text FROM facts WHERE retired_at IS NULL \
             AND (scope_key = ?1 OR scope_key = ?2 OR (scope_key >= ?3 AND scope_key < ?4))",
        )?;
        let rows = st.query_map(params![keys.about_you, keys.one, from, to], |r| {
            Ok(json!({ "id": r.get::<_, String>(0)?, "text": r.get::<_, String>(1)? }))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })?;
    tracing::info!(found = memories.len(), "memory list");
    Ok(json!({ "memories": memories }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remember::remember;
    use crate::store::tests_support::store;
    use crate::testkit::{call, person};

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
}
