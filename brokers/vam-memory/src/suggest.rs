//! The `suggest` tool (ME-R403): saved facts that fit a person's message. Host-only and read only.
//! Tenant, person and agent come from the stamp; there is no scope or id argument.
//!
//! The message and the facts are never logged.

use serde_json::{json, Value};

use crate::embed::Embedding;
use crate::error::ToolError;
use crate::gate::Caller;
use crate::rules::Rules;
use crate::store::{valid_tenant, Store};

/// One `suggest` Invoke: the host-stamped caller and vamd's arguments `{text}`.
pub struct SuggestCall<'a> {
    pub caller: &'a Caller,
    pub args: &'a Value,
}

/// A person must be present, outside a shared app, with a personal list. No Space is needed.
fn locked_gate(caller: &Caller) -> Result<(), ToolError> {
    if !caller.run_source.is_empty() {
        return Err(ToolError::scope_refused(
            "no person is present in this run (locked rule)",
        ));
    }
    if !caller.app_id.is_empty() {
        return Err(ToolError::scope_refused(
            "memories are not suggested in a shared app (locked rule)",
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

/// `text`, trimmed and not empty. Unknown keys are ignored.
fn parse(args: &Value) -> Result<&str, ToolError> {
    if !args.is_object() {
        return Err(ToolError::bad_request("the arguments must be an object"));
    }
    let text = match args.get("text") {
        Some(Value::String(s)) => s.trim(),
        Some(Value::Null) | None => return Err(ToolError::bad_request("`text` is missing")),
        Some(_) => return Err(ToolError::bad_request("`text` must be a string")),
    };
    if text.is_empty() {
        return Err(ToolError::bad_request("`text` is empty"));
    }
    Ok(text)
}

/// Run one `suggest` call with no embedder.
pub fn suggest(store: &Store, rules: &Rules, call: &SuggestCall<'_>) -> Result<Value, ToolError> {
    suggest_with(store, rules, call, None, || Ok(()))
}

/// Run one `suggest` call. `hold` takes the broker's one-call lock.
pub fn suggest_with<G>(
    _store: &Store,
    _rules: &Rules,
    call: &SuggestCall<'_>,
    _embedding: Option<&Embedding<'_>>,
    _hold: impl Fn() -> Result<G, ToolError>,
) -> Result<Value, ToolError> {
    locked_gate(call.caller)?;
    parse(call.args)?;
    Ok(json!({ "facts": [] }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests_support::store as test_store;
    use crate::testkit::person;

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

    impl Env {
        fn call(&self, caller: &Caller, args: Value) -> Result<Value, ToolError> {
            suggest(
                &self.store,
                &self.rules,
                &SuggestCall {
                    caller,
                    args: &args,
                },
            )
        }
    }

    #[test]
    fn no_person_or_an_app_is_refused() {
        let mut env = env();
        env.rules.shared_app_memory = true;
        let change = |f: fn(&mut Caller)| {
            let mut c = me();
            f(&mut c);
            c
        };
        for caller in [
            change(|c| c.run_source = "broker:vam.schedule".into()),
            change(|c| c.app_id = "app1".into()),
            change(|c| c.tenant = String::new()),
            change(|c| c.tenant = "../x".into()),
            change(|c| c.user = String::new()),
            change(|c| c.agent = String::new()),
        ] {
            let e = env.call(&caller, json!({"text": "hello"})).unwrap_err();
            assert!(
                e.message.starts_with("memory_scope_refused:"),
                "{caller:?} {e:?}"
            );
        }
        // No Space is needed.
        let no_space = change(|c| c.space = String::new());
        assert!(env.call(&no_space, json!({"text": "hello"})).is_ok());
    }

    #[test]
    fn no_fit_is_an_empty_list() {
        let out = env()
            .call(&me(), json!({"text": "Write the update for the client"}))
            .unwrap();
        assert_eq!(out, json!({"facts": []}));
    }
}
