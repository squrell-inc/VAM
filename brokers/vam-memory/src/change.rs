//! The `change` tool (ME-R519): a person corrects, shares, takes back or pins one of their own
//! facts. Host-only, local write. It sends no embedding key and calls no model (ME-R513), and no
//! text is ever logged.
//!
//! # The call
//!
//! The stamp holds the tenant, the person and `urn:vam:host:me` as the agent, with no Space, run
//! source or App. The person comes from the stamp alone. The stamp's agent is not read: a fact
//! keeps its own.
//!
//! The Invoke's `idempotency_key` is the host's digest of the person's key, the route, the id and
//! the body (ME-R517), so that the same call again has the same one and any other call another.
//! It is kept under the person's About you key, with the id of the fact the call made, in the
//! transaction of the change. A call that changes nothing keeps it too, a refused one does not.
//! It goes when that fact goes.
//!
//! The same key again changes nothing: it answers that fact as it is now, or `memory_not_found:`
//! once the fact is gone. Its words name `id` as replaced if it was. They name the agent's own copy
//! that a share took along only if no answer has named it, so a host that lost an answer the
//! service gave knows that copy by the new text alone.
//!
//! # Arguments
//!
//! `id` and at least one of the other three; null is as absent, and no other name is taken.
//! - `id`: the fact, `f_<ULID>`.
//! - `text`: the new words, not empty after trimming.
//! - `pinned`: true or false.
//! - `scope`: `"agent"` or `"about_you"`.
//!
//! # Answer
//!
//! `{"result": string, "memory": memory}`. `memory` is the fact as it is now, in the shape of
//! [`crate::list`]; its id is new when the words or the scope changed. `result` says what
//! happened in the words of `remember`, where `<scope>` is `personal` or `about_you`:
//! - `Remembered f_<new> (<scope>), replaced f_<old> (<scope>)`, and one more `, replaced` for
//!   the agent's own copy that a share takes along.
//! - `Remembered f_<kept> (<scope>, already saved), replaced f_<old> (<scope>)`: the words were
//!   saved already, and one copy stays.
//! - `Pinned f_<id> (<scope>)` or `Unpinned f_<id> (<scope>)`: only the pin changed.
//! - `Remembered f_<id> (<scope>, already saved)`: nothing changed.
//!
//! A call that changes something sets the fact's `last_used` to now (ME-R510).
//!
//! A new text passes the checks of a save and the wider secret check of typed messages; a new
//! scope passes the checks of a save and the caps of the list that grows. While
//! `max_facts.about_you` is 0 an About you fact takes no change and nothing moves there.
//!
//! # Refusals
//!
//! The message starts with one of:
//! - `memory_not_found:`, the same for an unknown, gone or expired id, another person's and a
//!   Space fact.
//! - `memory_bad_request:`, for a message, and for arguments that are not as above.
//! - `memory_refused:` (a rule) and `memory_full:` (a cap).
//! - `memory_scope_refused:`, for a stamp that is not as above.
//! - `memory_unavailable:`. The change may have been made.

use serde_json::{json, Value};

use crate::error::{MemoryError, ToolError};
use crate::gate::{self, Caller, ScopeKind};
use crate::list::{memory_by_id, person_gate};
use crate::remember::{check_pinned_cap, replace, RememberCall, Saving};
use crate::rules::Rules;
use crate::store::{tenant_db_path, ByPerson, Fact, PinOutcome, Scope, Store, EPISODE};

/// One `change` Invoke: the host-stamped caller, the arguments and the idempotency key (empty when
/// none).
pub struct ChangeCall<'a> {
    pub caller: &'a Caller,
    pub args: &'a Value,
    pub idempotency_key: &'a str,
}

/// The parsed arguments.
struct Asked {
    id: String,
    text: Option<String>,
    pinned: Option<bool>,
    scope: Option<ScopeKind>,
}

/// A refusal names the argument's rule, never its value.
fn parse(args: &Value) -> Result<Asked, ToolError> {
    let args = args
        .as_object()
        .ok_or_else(|| ToolError::bad_request("the arguments must be an object"))?;
    const NAMES: [&str; 4] = ["id", "text", "pinned", "scope"];
    if args.keys().any(|k| !NAMES.contains(&k.as_str())) {
        return Err(ToolError::bad_request("`change` takes no such argument"));
    }
    let given = |name: &str| args.get(name).filter(|v| !v.is_null());
    let string = |name: &str| match given(name) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
        Some(_) => Err(ToolError::bad_request("an argument has the wrong type")),
    };
    let id = string("id")?.ok_or_else(|| ToolError::bad_request("`id` is missing"))?;
    let text = string("text")?;
    if text.as_deref() == Some("") {
        return Err(ToolError::bad_request("`text` is empty"));
    }
    let pinned = match given("pinned") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(ToolError::bad_request("`pinned` must be true or false")),
    };
    let scope = match string("scope")?.as_deref() {
        None => None,
        Some("agent") => Some(ScopeKind::Personal),
        Some("about_you") => Some(ScopeKind::AboutYou),
        Some(_) => return Err(ToolError::bad_request("`scope` is `agent` or `about_you`")),
    };
    if text.is_none() && pinned.is_none() && scope.is_none() {
        return Err(ToolError::bad_request("the change names nothing to change"));
    }
    Ok(Asked {
        id,
        text,
        pinned,
        scope,
    })
}

/// The fact `id` names and its list, if it is the stamped person's own and not past its unused
/// days. The list's key is made from that person, so every other id gets the one
/// `memory_not_found:`, and nothing else is done with its row.
fn own_fact(store: &Store, caller: &Caller, id: &str) -> Result<(Fact, Scope), ToolError> {
    let fact = store
        .get(&caller.tenant, id)?
        .ok_or_else(ToolError::not_found)?;
    let user_id = caller.user.clone();
    let agent_urn = fact.agent_urn.clone().unwrap_or_default();
    let list = match fact.scope.as_str() {
        "personal" => Scope::Personal { user_id, agent_urn },
        "about_you" => Scope::AboutYou { user_id, agent_urn },
        _ => return Err(ToolError::not_found()),
    };
    if fact.scope_key != list.key() || fact.retired_at.is_some() || store.is_expired(&fact) {
        return Err(ToolError::not_found());
    }
    Ok((fact, list))
}

/// Run one `change` call.
pub fn change(store: &Store, rules: &Rules, call: &ChangeCall<'_>) -> Result<Value, ToolError> {
    let caller = call.caller;
    person_gate(caller)?;
    let asked = parse(call.args)?;
    let tenant = caller.tenant.as_str();
    // A tenant that never saved anything has no file, and this makes none.
    let path = tenant_db_path(store.state_dir(), tenant);
    if !path.try_exists().map_err(|e| MemoryError::io(&path, e))? {
        return Err(ToolError::not_found());
    }
    // ME-R108: what an earlier call left is finished first.
    let finished = store.finish_removals(tenant)?;
    // The key is kept under the person's About you key, whatever list the fact is in.
    let under = Scope::AboutYou {
        user_id: caller.user.clone(),
        agent_urn: String::new(),
    }
    .key();
    let key = (!call.idempotency_key.is_empty()).then_some((under.as_str(), call.idempotency_key));
    if let Some((under, key)) = key {
        if let Some(made) = store.idempotent_result(tenant, under, key)? {
            // ME-R518: the words of what went may still be on the disk.
            if !finished {
                return Err(MemoryError::Unfinished.into());
            }
            return again(store, caller, &asked.id, &made);
        }
    }
    let (fact, list) = own_fact(store, caller, &asked.id)?;
    if fact.lobe == EPISODE {
        return Err(ToolError::bad_request("a message cannot be changed"));
    }
    let was = match list {
        Scope::AboutYou { .. } => ScopeKind::AboutYou,
        _ => ScopeKind::Personal,
    };
    let kind = asked.scope.unwrap_or(was);
    // ME-R512: while About you is off, its facts can only be deleted.
    if !rules.about_you_on() && [was, kind].contains(&ScopeKind::AboutYou) {
        return Err(ToolError::refused(
            "max_facts.about_you is 0: an About you fact can only be deleted",
        ));
    }
    let text = asked.text.as_deref().unwrap_or(&fact.text);
    if text == fact.text && kind == was {
        let result = change_pin(store, rules, tenant, &list, &fact, asked.pinned, key)?;
        return answer(store, tenant, result);
    }
    // The checks of a save, before the first write; the caps are checked by the replace. A person
    // typed a new text, so it gets the wider secret check too (ME-R405).
    if text != fact.text {
        gate::refuse_secret_in_words(text)?;
    }
    rules.check_save(text, &fact.category, kind)?;
    // The fact is replaced as its own agent would: the lists are About you and that agent's.
    let own = Caller {
        tenant: caller.tenant.clone(),
        user: caller.user.clone(),
        agent: fact.agent_urn.clone().unwrap_or_default(),
        ..Caller::default()
    };
    let no_args = Value::Null;
    let replacing = RememberCall {
        caller: &own,
        args: &no_args,
        run_id: "",
        idempotency_key: "",
    };
    let new = Saving {
        text,
        category: &fact.category,
        kind,
        pin: asked.pinned,
    };
    let by_person = ByPerson {
        unpin: asked.pinned == Some(false),
        key,
    };
    let result = replace(
        store,
        rules,
        &replacing,
        &new,
        &fact.id,
        None,
        None,
        finished,
        Some(by_person),
    )?;
    answer(store, tenant, result)
}

/// ME-R510: only the pin, so the id stays. Returns the words of the answer.
fn change_pin(
    store: &Store,
    rules: &Rules,
    tenant: &str,
    list: &Scope,
    fact: &Fact,
    pinned: Option<bool>,
    key: Option<(&str, &str)>,
) -> Result<String, ToolError> {
    let pinned = pinned.unwrap_or(fact.pinned);
    if pinned && !fact.pinned {
        check_pinned_cap(store, rules, tenant, list, 0)?;
    }
    // A call that changes nothing keeps its key too.
    let word = match store.change_pin(tenant, &fact.id, pinned, key)? {
        PinOutcome::NotFound => return Err(ToolError::not_found()),
        PinOutcome::Unchanged => return Ok(unchanged(&fact.id, list)),
        PinOutcome::Changed if pinned => "Pinned",
        PinOutcome::Changed => "Unpinned",
    };
    Ok(format!("{word} {} ({})", fact.id, list.kind()))
}

fn unchanged(id: &str, list: &Scope) -> String {
    format!("Remembered {id} ({}, already saved)", list.kind())
}

/// ME-R517: the call that was answered before changes nothing. It answers the fact it made, as
/// it is now, and names what went for it.
fn again(store: &Store, caller: &Caller, id: &str, made: &str) -> Result<Value, ToolError> {
    let tenant = caller.tenant.as_str();
    let (fact, list) = own_fact(store, caller, made)?;
    if made == id {
        return answer(store, tenant, unchanged(made, &list));
    }
    let mut result = format!("Remembered {made} ({})", list.kind());
    // The two lists of the fact: its agent's, then About you.
    let user_id = caller.user.clone();
    let agent_urn = fact.agent_urn.unwrap_or_default();
    let own = Scope::Personal {
        user_id: user_id.clone(),
        agent_urn: agent_urn.clone(),
    };
    let about_you = Scope::AboutYou { user_id, agent_urn };
    let from = store.replaced_from(tenant, id)?;
    let was = [&own, &about_you]
        .into_iter()
        .find(|l| from.as_deref() == Some(l.key().as_str()));
    if let Some(was) = was {
        let mut gone = vec![(id.to_string(), was)];
        // A share that removed the agent's copy too and could not say so names both.
        if matches!(list, Scope::AboutYou { .. }) {
            let copies = store.unconfirmed_copies(tenant, &own, id)?;
            gone.extend(copies.into_iter().map(|copy| (copy, &own)));
        }
        for (id, list) in gone {
            store.confirm_earlier(tenant, list, &id, None)?;
            result.push_str(&format!(", replaced {id} ({})", list.kind()));
        }
    }
    answer(store, tenant, result)
}

/// The words and the fact they name first, as it is now.
fn answer(store: &Store, tenant: &str, result: String) -> Result<Value, ToolError> {
    let id = result.split_whitespace().nth(1).unwrap_or_default();
    let memory = memory_by_id(store, tenant, id)?.ok_or_else(ToolError::not_found)?;
    Ok(json!({ "result": result, "memory": memory }))
}

#[cfg(test)]
mod tests;
