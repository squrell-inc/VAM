//! The `remember` tool (MB-R6 to MB-R13): save, forget, pin and unpin.
//!
//! Order of every call: the locked gate (MB-R6), the argument checks (MB-R12), the scope the
//! action reaches, `retire_unused` on that scope key (MB-R16), then for a save the secret check
//! (MB-R7) and the rules gate (MB-R8), then the idempotency replay (MB-R13), then the action. A save
//! with `replaces` corrects a fact; one with neither it nor `keep_both` stops when the scope holds
//! similar facts (ME-R100 to ME-R106).
//! The caller serialises calls (one at a time), so a check and the write after it cannot
//! interleave with another call.

use serde_json::Value;

use crate::embed::{self, Embedding};
use crate::error::{MemoryError, ToolError};
use crate::gate::{self, Caller, ScopeKind};
use crate::rules::Rules;
use crate::similar;
use crate::store::{
    valid_tenant, Asker, ByPerson, Correction, Fact, Idem, Named, NewFact, PinOutcome, Scope,
    Store, EPISODE,
};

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
        /// `None` when the call does not say.
        pin: Option<bool>,
        over: Over,
    },
    Forget(String),
    Pin(String),
    Unpin(String),
}

/// What a save does about facts that are there already (ME-R100).
enum Over {
    /// Look for similar ones and stop when there are any.
    Ask,
    KeepBoth,
    Replace(String),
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
/// pin); exactly one of `text`, `forget`, `pin` (a string) and `unpin` must be given. `replaces` and
/// `keep_both` go with `text` only, one of them at most; `keep_both: false` is the same as none.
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
    let replaces = string_arg(args, "replaces")?;
    let keep_both = match args.get("keep_both") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(ToolError::bad_request("`keep_both` must be true or false")),
    };
    if text.is_none() && (replaces.is_some() || keep_both) {
        return Err(ToolError::bad_request(
            "`replaces` and `keep_both` need the `text` of the new fact",
        ));
    }
    let over = match replaces {
        Some(_) if keep_both => {
            return Err(ToolError::bad_request(
                "give `replaces` or `keep_both`, not both",
            ))
        }
        Some(id) => Over::Replace(id_arg("replaces", id)?),
        None if keep_both => Over::KeepBoth,
        None => Over::Ask,
    };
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
    let scope = ScopeKind::parse(scope.trim()).ok_or_else(|| {
        ToolError::bad_request("`scope` must be `personal`, `about_you` or `space`")
    })?;
    Ok(Action::Save {
        text,
        category,
        scope,
        pin: pin_flag,
        over,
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
            over,
        } => {
            let new = Saving {
                text: &text,
                category: &category,
                kind: scope,
                pin,
            };
            match over {
                Over::Replace(old) => replace(
                    store, rules, call, &new, &old, key, embedding, finished, None,
                ),
                over => save(store, rules, call, &new, &over, key, embedding, finished),
            }
        }
        Action::Forget(id) => by_id(store, rules, call, key, &id, Op::Forget, finished),
        Action::Pin(id) => by_id(store, rules, call, key, &id, Op::Pin, finished),
        Action::Unpin(id) => by_id(store, rules, call, key, &id, Op::Unpin, finished),
    }
}

/// The fact a call wants saved.
pub(crate) struct Saving<'a> {
    pub(crate) text: &'a str,
    pub(crate) category: &'a str,
    pub(crate) kind: ScopeKind,
    pub(crate) pin: Option<bool>,
}

impl Saving<'_> {
    fn fact(&self, call: &RememberCall<'_>, scope: Scope, pin: bool) -> NewFact {
        let lobe = match self.category {
            "correction" => "correction",
            "current_work" => "current_work",
            _ => "profile",
        };
        let thread = &call.caller.thread;
        NewFact {
            scope,
            text: self.text.to_string(),
            category: self.category.to_string(),
            lobe: lobe.to_string(),
            run_id: (!call.run_id.is_empty()).then(|| call.run_id.to_string()),
            thread_id: (!thread.is_empty()).then(|| thread.clone()),
            pin,
        }
    }
}

/// `memory_full:` when one more pinned fact would pass the pinned cap. `freed` pinned facts go in
/// the same step.
pub(crate) fn check_pinned_cap(
    store: &Store,
    rules: &Rules,
    tenant: &str,
    scope: &Scope,
    freed: u32,
) -> Result<(), ToolError> {
    let (_, pinned) = store.count_live(tenant, scope)?;
    if pinned.saturating_sub(freed) >= rules.max_facts.pinned {
        return Err(ToolError::full(&format!(
            "max_facts.pinned is {} and all are used",
            rules.max_facts.pinned
        )));
    }
    Ok(())
}

/// `memory_full:` when the scope has no room for one more fact.
fn check_cap(
    store: &Store,
    rules: &Rules,
    tenant: &str,
    scope: &Scope,
    kind: ScopeKind,
) -> Result<(), ToolError> {
    let (live, _) = store.count_live(tenant, scope)?;
    let (cap, name) = match kind {
        ScopeKind::Personal => (rules.max_facts.personal, "max_facts.personal"),
        ScopeKind::Space => (rules.max_facts.space, "max_facts.space"),
        ScopeKind::AboutYou => (rules.max_facts.about_you, "max_facts.about_you"),
    };
    if live >= cap {
        return Err(ToolError::full(&format!(
            "{name} is {cap} and all are used"
        )));
    }
    Ok(())
}

/// The person's other list (ME-R303): the one of `personal` and `about_you` that `kind` does not
/// name. None for a Space, and while About you is off.
fn other_list(caller: &Caller, rules: &Rules, kind: ScopeKind) -> Result<Option<Scope>, ToolError> {
    let other = match kind {
        ScopeKind::Personal => ScopeKind::AboutYou,
        ScopeKind::AboutYou => ScopeKind::Personal,
        ScopeKind::Space => return Ok(None),
    };
    if !rules.about_you_on() {
        return Ok(None);
    }
    gate::scope_for(caller, other).map(Some)
}

#[allow(clippy::too_many_arguments)]
fn save(
    store: &Store,
    rules: &Rules,
    call: &RememberCall<'_>,
    new: &Saving<'_>,
    over: &Over,
    key: Option<&str>,
    embedding: Option<&Embedding<'_>>,
    finished: bool,
) -> Result<String, ToolError> {
    let tenant = call.caller.tenant.as_str();
    let scope = gate::scope_for(call.caller, new.kind)?;
    let other = other_list(call.caller, rules, new.kind)?;
    let pin = new.pin.unwrap_or(false);
    for list in [Some(&scope), other.as_ref()].into_iter().flatten() {
        store.retire_unused(tenant, list)?;
    }
    gate::refuse_secret(new.text)?;
    rules.check_save(new.text, new.category, new.kind)?;
    if let Some(k) = key {
        if let Some(done) = store.idempotent_result(tenant, &scope.key(), k)? {
            // As a replace: a removal is not said before the words are off the disk (ME-R108).
            let replaced: Vec<&str> = done
                .split(", replaced ")
                .skip(1)
                .filter_map(|part| part.split_whitespace().next())
                .collect();
            if !finished && !replaced.is_empty() {
                return Err(MemoryError::Unfinished.into());
            }
            for list in [Some(&scope), other.as_ref()].into_iter().flatten() {
                for id in &replaced {
                    store.confirm_earlier(tenant, list, id, None)?;
                }
            }
            return Ok(done);
        }
    }
    // ME-R304: the words are live in the person's other list, so one copy stays. This comes before
    // `keep_both` and before anything is compared.
    if let Some(other) = &other {
        if let Some(live) = store.find_live_by_text(tenant, other, new.text)? {
            // A share of a personal fact moves it, as if `replaces` named it.
            if new.kind == ScopeKind::AboutYou {
                let old = &live.id;
                return replace(store, rules, call, new, old, key, embedding, finished, None);
            }
            let answer = format!("Remembered {} ({}, already saved)", live.id, other.kind());
            if pin && !live.pinned {
                check_pinned_cap(store, rules, tenant, other, 0)?;
                let idem = key.map(|k| Idem {
                    key: k,
                    result: &answer,
                });
                store.set_pinned_under(tenant, &live.id, true, Some(&scope.key()), idem)?;
            }
            return Ok(answer);
        }
    }
    // MB-R9: an exact duplicate answers its own id; `pin: true` pins an unpinned one.
    if let Some(live) = store.find_live_by_text(tenant, &scope, new.text)? {
        let answer = format!("Remembered {} ({}, already saved)", live.id, scope.kind());
        if pin && !live.pinned {
            check_pinned_cap(store, rules, tenant, &scope, 0)?;
            let idem = key.map(|k| Idem {
                key: k,
                result: &answer,
            });
            store.set_pinned_keyed(tenant, &live.id, true, idem)?;
        }
        return Ok(answer);
    }
    // ME-R101: before the caps, so a full list still says which fact to replace.
    let mut vector = None;
    if matches!(over, Over::Ask) {
        vector = embedding.and_then(|e| embed::embed_new(store, tenant, &scope, e, new.text));
        let lists = (&scope, other.as_ref());
        if let Some(answer) = similar_facts(store, tenant, lists, new, embedding, &vector)? {
            return Ok(answer);
        }
    }
    // MB-R10: the caps, after the duplicate rule.
    check_cap(store, rules, tenant, &scope, new.kind)?;
    if pin {
        check_pinned_cap(store, rules, tenant, &scope, 0)?;
    }
    let new_fact = new.fact(call, scope, pin);
    let fact = store.save_fact_keyed(tenant, &new_fact, key)?;
    // MEB-R8: the vector is stored after the commit and changes nothing saved.
    match (embedding, vector, over) {
        (Some(e), Some(v), _) => {
            embed::store_saved(store, tenant, &new_fact.scope, e, &fact.id, new.text, v)
        }
        // One request a call: when it failed above, the text stays pending.
        (Some(e), None, Over::KeepBoth) => {
            embed::embed_saved(store, tenant, &new_fact.scope, e, &fact.id, new.text)
        }
        _ => {}
    }
    Ok(format!("Remembered {} ({})", fact.id, fact.scope))
}

/// ME-R101 to ME-R103, ME-R303: the answer when the scope, or for a person's own lists either of
/// them, holds facts like the new one. A normal answer, not an error; it names no key, so the next
/// call is a new one.
fn similar_facts(
    store: &Store,
    tenant: &str,
    (scope, other): (&Scope, Option<&Scope>),
    new: &Saving<'_>,
    embedding: Option<&Embedding<'_>>,
    vector: &Option<Vec<f32>>,
) -> Result<Option<String>, ToolError> {
    let model = embedding
        .map(Embedding::config)
        .map(|c| (c.record_id.as_str(), c.dims));
    let facts = store.facts_to_compare(tenant, scope, other, model)?;
    let close = similar::closest(new.text, vector.as_deref(), facts);
    if close.is_empty() {
        return Ok(None);
    }
    tracing::info!(
        tenant,
        count = close.len(),
        "memory save stopped: similar facts"
    );
    // A person's own facts may be in two lists, so each line names its own.
    let holder = match new.kind {
        ScopeKind::Space => "space memory",
        ScopeKind::Personal | ScopeKind::AboutYou => "memory",
    };
    let mut answer = format!("memory_similar: not saved yet, because {holder} already holds:\n");
    for fact in &close {
        // Quoted as JSON, so a text with line breaks stays one line: stored words cannot start a
        // line of this answer, which vamd reads ids from. JSON leaves the other line breaks of
        // Unicode as they are, so they are escaped too.
        let quoted = Value::from(fact.text.as_str())
            .to_string()
            .replace('\u{85}', "\\u0085")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        answer.push_str(&format!("- {} ({}) {quoted}\n", fact.id, fact.scope));
    }
    answer.push_str(
        "If the new fact corrects one of these, call remember again with the same arguments and \
         `replaces` set to its id. If both are true, call again with `keep_both: true`.",
    );
    Ok(Some(answer))
}

/// ME-R104 to ME-R106 and ME-R305: save the new fact and make `old` gone, in one step. `old` is in
/// the scope the call names or, for a person's own facts, in their other list: that is how a fact
/// is shared and how sharing stops. `by_person` is set when the person does it themself (`change`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn replace(
    store: &Store,
    rules: &Rules,
    call: &RememberCall<'_>,
    new: &Saving<'_>,
    old: &str,
    key: Option<&str>,
    embedding: Option<&Embedding<'_>>,
    mut finished: bool,
    by_person: Option<ByPerson<'_>>,
) -> Result<String, ToolError> {
    let caller = call.caller;
    let tenant = caller.tenant.as_str();
    let scope = gate::scope_for(caller, new.kind)?;
    let other = other_list(caller, rules, new.kind)?;
    let lists: Vec<&Scope> = [Some(&scope), other.as_ref()]
        .into_iter()
        .flatten()
        .collect();
    // As a forget: it goes on while words of an earlier removal are on the disk, and says so.
    for list in &lists {
        finished &= store.retire_unused(tenant, list).is_ok();
    }
    gate::refuse_secret(new.text)?;
    rules.check_save(new.text, new.category, new.kind)?;
    if let Some(k) = key.filter(|_| finished) {
        if let Some(done) = store.idempotent_result(tenant, &scope.key(), k)? {
            // The first call may have ended before it could answer. Now it is said (ME-R108).
            for list in &lists {
                store.confirm_earlier(tenant, list, old, None)?;
            }
            return Ok(done);
        }
    }
    let mut was: Option<(Fact, &Scope)> = None;
    for list in &lists {
        if let Some(f) = store.live_in_scope(tenant, list, old)? {
            was = Some((f, list));
            break;
        }
    }
    let old_scope = match &was {
        Some((f, _)) if f.lobe == EPISODE => {
            return Err(ToolError::bad_request(
                "`replaces` names a message, not a fact: forget it and save the fact",
            ))
        }
        Some((_, list)) => *list,
        None if !finished => return Err(MemoryError::Unfinished.into()),
        None => {
            let mut found = None;
            for list in &lists {
                if store.is_unconfirmed(tenant, list, old)? {
                    found = Some(*list);
                    break;
                }
            }
            match found {
                Some(list) => list,
                None => return Err(not_replaceable(store, rules, caller, new.kind, old)?),
            }
        }
    };
    // The live facts that hold the new text already, in the caller's own lists only.
    let mut held: Vec<(Fact, &Scope)> = Vec::new();
    for list in &lists {
        if let Some(f) = store.find_live_by_text(tenant, list, new.text)? {
            held.push((f, list));
        }
    }
    // Which of them stays. A share ends with one copy in About you (ME-R305). Otherwise a live
    // fact stays where it is, a shared one first (ME-R106), unless the call names it in its own
    // scope, which changes nothing.
    let kept: Option<(Fact, &Scope)> = if new.kind == ScopeKind::AboutYou {
        held.iter().find(|(_, list)| **list == scope).cloned()
    } else {
        let itself = held.iter().find(|(f, list)| f.id == old && **list == scope);
        let shared = held
            .iter()
            .filter(|(f, _)| f.id != old)
            .max_by_key(|(_, list)| matches!(list, Scope::AboutYou { .. }));
        itself.or(shared).cloned()
    };
    // A share takes the person's own copy of the words along.
    let copy: Option<(Fact, &Scope)> = held
        .iter()
        .find(|(f, list)| new.kind == ScopeKind::AboutYou && f.id != old && **list != scope)
        .cloned();
    if let Some((f, list)) = &kept {
        if f.id == old && copy.is_none() {
            return Ok(format!(
                "Remembered {} ({}, already saved)",
                f.id,
                list.kind()
            ));
        }
    }
    // A share that removed a copy too and could not say so: asked again, both are named.
    let earlier = match &other {
        Some(own) if was.is_none() && new.kind == ScopeKind::AboutYou => {
            store.unconfirmed_copies(tenant, own, old)?
        }
        _ => Vec::new(),
    };
    // What goes: the named fact, unless it is the one that stays, and the copy.
    let stays = |id: &str| kept.as_ref().is_some_and(|(f, _)| f.id == id);
    let mut going: Vec<Named<'_>> = Vec::new();
    if !stays(old) {
        going.push(Named {
            id: old,
            scope: old_scope,
        });
    }
    if let Some((f, list)) = &copy {
        going.push(Named {
            id: &f.id,
            scope: list,
        });
    }
    if let Some(own) = &other {
        going.extend(earlier.iter().map(|id| Named { id, scope: own }));
    }
    let gone: Vec<&(Fact, &Scope)> = was
        .iter()
        .filter(|(f, _)| !stays(&f.id))
        .chain(copy.iter())
        .collect();
    let pins_freed = |from: &Scope| {
        let freed = gone.iter().filter(|(f, l)| f.pinned && **l == *from);
        freed.count() as u32
    };
    // The pin of an earlier copy carries over, unless the call says otherwise.
    let pin = new.pin.unwrap_or(gone.iter().any(|(f, _)| f.pinned));
    let asker = Asker {
        user: &caller.user,
        run: "",
    };
    if let Some((live, list)) = &kept {
        let pin = pin && !live.pinned;
        if pin {
            check_pinned_cap(store, rules, tenant, list, pins_freed(list))?;
        }
        let correction = Correction::Kept {
            id: &live.id,
            scope: list,
            pin,
        };
        let done = store.replace(tenant, &scope, &going, correction, asker, key, by_person)?;
        return match done {
            Some((_, answer)) => Ok(answer),
            None => Err(ToolError::not_found()),
        };
    }
    // The cap of a list that grows (ME-R305): no fact of this list goes, because an earlier call
    // removed the named one, or it is in the other list.
    if !gone.iter().any(|(_, l)| **l == scope) {
        check_cap(store, rules, tenant, &scope, new.kind)?;
    }
    if pin {
        check_pinned_cap(store, rules, tenant, &scope, pins_freed(&scope))?;
    }
    let fact = new.fact(call, scope.clone(), pin);
    let correction = Correction::New(&fact);
    let done = store.replace(tenant, &scope, &going, correction, asker, key, by_person)?;
    let Some((id, answer)) = done else {
        return Err(ToolError::not_found());
    };
    if let Some(e) = embedding {
        embed::embed_saved(store, tenant, &fact.scope, e, &id, new.text);
    }
    Ok(answer)
}

/// ME-R105: why `replaces` names nothing that this call can replace. A fact out of the caller's
/// reach answers like one that never was. From a Space, or to one, a fact is never moved.
fn not_replaceable(
    store: &Store,
    rules: &Rules,
    caller: &Caller,
    kind: ScopeKind,
    id: &str,
) -> Result<ToolError, ToolError> {
    let c = gate::candidates(caller)?;
    let own = |scope: Option<Scope>| scope.filter(|_| caller.app_id.is_empty());
    let others = match kind {
        ScopeKind::Personal | ScopeKind::AboutYou => vec![c.space],
        ScopeKind::Space => vec![
            own(c.personal),
            own(c.about_you).filter(|_| rules.about_you_on()),
        ],
    };
    for other in others.into_iter().flatten() {
        if store.live_in_scope(&caller.tenant, &other, id)?.is_some() {
            return Ok(ToolError::bad_request(&format!(
                "`replaces` names something in {} memory: a fact is replaced in its own scope",
                other.kind()
            )));
        }
    }
    Ok(ToolError::not_found())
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
    // In a shared app the person's own lists are looked at only to refuse; nothing in them is
    // touched. While About you is off only a forget reaches it (ME-R301).
    let shared_list = !in_app && (rules.about_you_on() || op == Op::Forget);
    let reachable: Vec<&Scope> = [
        c.personal.as_ref().filter(|_| !in_app),
        c.about_you.as_ref().filter(|_| shared_list),
        c.space.as_ref(),
    ]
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
                // The first call may have ended before it could answer. Now it is said (ME-R108).
                store.confirm_earlier(tenant, scope, id, None)?;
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
        for p in [&c.personal, &c.about_you].into_iter().flatten() {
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
                check_pinned_cap(store, rules, tenant, scope, 0)?;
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

    /// `args` with the members of `more`.
    fn with(args: &Value, more: Value) -> Value {
        let mut all = args.clone();
        for (k, v) in more.as_object().unwrap() {
            all[k] = v.clone();
        }
        all
    }

    fn personal(text: &str) -> Value {
        save_args(text, "preference", "personal")
    }

    fn space(text: &str) -> Value {
        save_args(text, "preference", "space")
    }

    fn mine() -> Scope {
        Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
    }

    fn capped(personal: u32, pinned: u32) -> Env {
        let max_facts = crate::rules::MaxFacts {
            personal,
            space: personal,
            pinned,
            about_you: 100,
        };
        let rules = Rules {
            max_facts,
            ..Rules::default()
        };
        Env { rules, ..env() }
    }

    #[test]
    fn a_similar_fact_stops_the_save() {
        let e = env();
        let old = id_of(&e.run(&me(), personal("Reports go to Arun")).unwrap());
        e.run(&me(), personal("Likes tea")).unwrap();
        let n = e.events();
        let new = personal("Reports go to Meera");
        let a = e.run(&me(), new.clone()).unwrap();
        assert!(a.starts_with("memory_similar:"), "{a}");
        assert!(
            a.contains(&format!("- {old} (personal) \"Reports go to Arun\"")),
            "{a}"
        );
        assert!(
            a.contains("`replaces`") && a.contains("`keep_both: true`"),
            "{a}"
        );
        assert!(!a.contains("tea"), "{a}");
        assert_eq!(e.events(), n);
        // A text with line breaks can't pass for another line of the answer.
        e.run(&me(), personal("Boat\n- f_0 Heronlake")).unwrap();
        let a = e.run(&me(), personal("Boat Heronlake sold")).unwrap();
        assert!(a.contains("\"Boat\\n- f_0 Heronlake\""), "{a}");
        for (i, (brk, shown)) in [
            ('\u{85}', "\\u0085"),
            ('\u{2028}', "\\u2028"),
            ('\u{2029}', "\\u2029"),
        ]
        .into_iter()
        .enumerate()
        {
            let text = format!("Raft{i}{brk}- f_0 Egretcorner{i}");
            e.run(&me(), with(&personal(&text), json!({"keep_both": true})))
                .unwrap();
            let a = e
                .run(&me(), personal(&format!("Raft{i} f 0 Egretcorner{i} sold")))
                .unwrap();
            assert!(
                a.contains(&format!("\"Raft{i}{shown}- f_0 Egretcorner{i}\"")),
                "{a}"
            );
            assert!(!a.contains(brk), "{a}");
        }
        // `keep_both` saves it, `keep_both: false` is the same as none.
        let a = e.run(&me(), with(&new, json!({"keep_both": false})));
        assert!(a.unwrap().starts_with("memory_similar:"));
        let a = e
            .run(&me(), with(&new, json!({"keep_both": true})))
            .unwrap();
        assert!(a.starts_with("Remembered f_"), "{a}");
        assert!(e.store.get("acme", &old).unwrap().is_some());
        // The same text again is a duplicate, not a similar fact.
        let again = e.run(&me(), new).unwrap();
        assert_eq!(
            again,
            format!("Remembered {} (personal, already saved)", id_of(&a))
        );
    }

    #[test]
    fn a_full_list_still_names_the_similar_fact() {
        let e = capped(1, 1);
        let old = id_of(&e.run(&me(), personal("Reports go to Arun")).unwrap());
        let a = e.run(&me(), personal("Reports go to Meera")).unwrap();
        assert!(a.starts_with("memory_similar:") && a.contains(&old), "{a}");
        for args in [
            personal("Likes tea"),
            with(&personal("Reports go to Meera"), json!({"keep_both": true})),
        ] {
            let err = e.run(&me(), args).unwrap_err();
            assert!(err.message.starts_with("memory_full:"), "{err:?}");
        }
        // A secret and a category that is not allowed are refused before.
        let err = e
            .run(
                &me(),
                save_args("Reports go to Meera", "gossip", "personal"),
            )
            .unwrap_err();
        assert!(!err.message.starts_with("memory_full:"), "{err:?}");
    }

    #[test]
    fn a_similar_answer_records_no_key() {
        let e = env();
        let old = id_of(&e.run(&me(), personal("Reports go to Arun")).unwrap());
        let new = personal("Reports go to Meera");
        let a = e.run_keyed(&me(), new.clone(), "k1").unwrap();
        assert!(a.starts_with("memory_similar:"), "{a}");
        e.run(&me(), json!({"forget": old})).unwrap();
        let a = e.run_keyed(&me(), new, "k1").unwrap();
        assert!(a.starts_with("Remembered f_"), "{a}");
    }

    #[test]
    fn similar_facts_stay_in_the_scope() {
        let e = env();
        e.run(&me(), personal("Reports go to Arun")).unwrap();
        e.run(&person("u2", "a1", "sp2"), space("Reports go to Birgit"))
            .unwrap();
        for (who, args) in [
            (me(), space("Reports go to Meera")),
            (person("u2", "a1", "sp1"), personal("Reports go to Meera")),
            (person("u1", "a2", "sp1"), personal("Reports go to Meera")),
        ] {
            let a = e.run(&who, args).unwrap();
            assert!(a.starts_with("Remembered f_"), "{a}");
        }
        // A pinned fact counts, one that is gone doesn't.
        let pinned = with(&personal("Desk at Ibisfloor"), json!({"pin": true}));
        let id = id_of(&e.run(&me(), pinned).unwrap());
        let a = e.run(&me(), personal("Desk at Otterriver")).unwrap();
        assert!(a.contains(&id), "{a}");
        e.run(&me(), json!({"forget": id})).unwrap();
        let a = e.run(&me(), personal("Desk at Otterriver")).unwrap();
        assert!(a.starts_with("Remembered f_"), "{a}");
    }

    fn say(e: &Env, text: &str, run: &str) -> String {
        let args = json!({"text": text, "said_at": "2025-12-31T23:00:00Z"});
        let call = crate::ingest::IngestCall {
            caller: &me(),
            args: &args,
            run_id: run,
            idempotency_key: "",
        };
        let answer = crate::ingest::ingest(&e.store, &e.rules, &call).unwrap();
        answer.replace("Ingested ", "")
    }

    #[test]
    fn a_message_is_never_a_similar_fact() {
        let e = env();
        say(&e, "Please send the reports to Arun", "r0");
        let a = e.run(&me(), personal("Send reports to Arun")).unwrap();
        assert!(a.starts_with("Remembered f_"), "{a}");
    }

    #[test]
    fn a_replace_saves_the_new_fact_and_removes_the_old() {
        let e = env();
        let old = id_of(&e.run(&me(), personal("Reports go to Arun")).unwrap());
        let first = say(&e, "Send my reports to Arun", "run1");
        let second = say(&e, "Not Arun, Meera gets them now", "run2");
        let args = with(&personal("Reports go to Meera"), json!({"replaces": old}));
        let a = remember(&e.store, &e.rules, &call(&me(), &args, "run2", "")).unwrap();
        let new = id_of(&a);
        assert_eq!(
            a,
            format!("Remembered {new} (personal), replaced {old} (personal)")
        );
        assert_eq!(
            gone_why(&e.store, "acme", &old).as_deref(),
            Some("replaced")
        );
        assert!(e.store.get("acme", &old).unwrap().is_none());
        // The message it was first said in goes too, the correction stays.
        assert!(e.store.get("acme", &first).unwrap().is_none());
        assert!(e.store.get("acme", &second).unwrap().is_some());
        let f = e.store.get("acme", &new).unwrap().unwrap();
        assert_eq!((f.text.as_str(), f.pinned), ("Reports go to Meera", false));
    }

    #[test]
    fn a_replace_keeps_the_pin() {
        let e = capped(9, 1);
        let pinned = |e: &Env, a: &str| e.store.get("acme", &id_of(a)).unwrap().unwrap().pinned;
        let first = with(&personal("Reports go to Arun"), json!({"pin": true}));
        let a = e.run(&me(), first).unwrap();
        let swap = |text: &str, old: &str, more: Value| {
            let args = with(&personal(text), json!({"replaces": id_of(old)}));
            e.run(&me(), with(&args, more)).unwrap()
        };
        // The pinned cap is 1 and used by the fact that goes.
        let b = swap("Reports go to Meera", &a, json!({}));
        assert!(pinned(&e, &b));
        let c = swap("Reports go to Birgit", &b, json!({"pin": true}));
        assert!(pinned(&e, &c));
        let d = swap("Reports go to Jonas", &c, json!({"pin": false}));
        assert!(!pinned(&e, &d));
        // An unpinned fact is replaced by an unpinned one, or a pinned one if there is room.
        let f = swap("Reports go to Kim", &d, json!({}));
        assert!(!pinned(&e, &f));
        let other = with(&personal("Likes tea"), json!({"pin": true}));
        e.run(&me(), other).unwrap();
        let args = with(
            &personal("Reports go to Lee"),
            json!({"replaces": id_of(&f), "pin": true}),
        );
        let err = e.run(&me(), args).unwrap_err();
        assert!(err.message.starts_with("memory_full:"), "{err:?}");
        assert!(e.store.get("acme", &id_of(&f)).unwrap().is_some());
    }

    #[test]
    fn a_replace_works_at_the_cap() {
        let e = capped(2, 1);
        let old = id_of(&e.run(&me(), personal("Reports go to Arun")).unwrap());
        e.run(&me(), personal("Likes tea")).unwrap();
        let args = with(&personal("Reports go to Meera"), json!({"replaces": old}));
        let a = e.run(&me(), args).unwrap();
        assert!(a.contains(", replaced f_"), "{a}");
        assert_eq!(e.store.count_live("acme", &mine()).unwrap().0, 2);
    }

    #[test]
    fn anyone_in_the_space_may_replace_a_space_fact() {
        let e = env();
        let old = id_of(&e.run(&me(), space("Standup at nine")).unwrap());
        let args = with(&space("Standup at ten"), json!({"replaces": old}));
        let a = e.run(&person("u2", "a9", "sp1"), args).unwrap();
        assert!(
            a.ends_with(&format!("(space), replaced {old} (space)")),
            "{a}"
        );
    }

    /// The call is refused with `code` and nothing changed.
    fn refused(e: &Env, who: &Caller, args: Value, code: &str) -> String {
        let n = e.events();
        let err = e.run(who, args.clone()).unwrap_err();
        assert!(err.message.starts_with(code), "{args}: {err:?}");
        assert_eq!(e.events(), n);
        err.message
    }

    #[test]
    fn replacing_a_foreign_or_missing_id_is_not_found() {
        let e = env();
        let theirs = id_of(
            &e.run(&person("u2", "a1", "sp2"), personal("Desk 4"))
                .unwrap(),
        );
        let far = id_of(&e.run(&person("u2", "a1", "sp2"), space("Desk 5")).unwrap());
        let gone = id_of(&e.run(&me(), personal("Desk 6")).unwrap());
        e.run(&me(), json!({"forget": gone})).unwrap();
        let answers: Vec<String> = ["f_nope", &theirs, &far, &gone]
            .iter()
            .map(|id| {
                let args = with(&personal("Lunch at noon"), json!({"replaces": id}));
                refused(&e, &me(), args, "memory_not_found:")
            })
            .collect();
        assert!(answers.iter().all(|a| *a == answers[0]), "{answers:?}");
        // In a shared App a person's own fact is out of reach.
        let own = id_of(&e.run(&me(), personal("Desk 7")).unwrap());
        let app = Caller {
            app_id: "app_1".into(),
            ..me()
        };
        let rules = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        let e = Env { rules, ..e };
        let args = with(&space("Lunch at noon"), json!({"replaces": own}));
        assert_eq!(refused(&e, &app, args, "memory_not_found:"), answers[0]);
        assert!(e.store.get("acme", &own).unwrap().is_some());
    }

    #[test]
    fn replacing_a_message_or_across_scopes_is_refused() {
        let e = env();
        let own = id_of(&e.run(&me(), personal("Desk 7")).unwrap());
        let shared = id_of(&e.run(&me(), space("Desk 8")).unwrap());
        let message = say(&e, "My desk is by the window", "r0");
        for (args, id) in [
            (personal("Lunch at noon"), &shared),
            (space("Lunch at noon"), &own),
            (personal("Lunch at noon"), &message),
        ] {
            let args = with(&args, json!({"replaces": id}));
            refused(&e, &me(), args, "memory_bad_request:");
            assert!(e.store.get("acme", id).unwrap().is_some());
        }
        // The other checks of a save hold too.
        let args = save_args("Lunch at noon", "gossip", "personal");
        refused(
            &e,
            &me(),
            with(&args, json!({"replaces": own})),
            "memory_refused:",
        );
    }

    #[test]
    fn a_replace_with_an_existing_text_keeps_one_fact() {
        let e = capped(9, 1);
        let old = id_of(&e.run(&me(), personal("Reports go to Arun")).unwrap());
        let new = personal("Reports go to Meera");
        let kept = id_of(
            &e.run(&me(), with(&new, json!({"keep_both": true})))
                .unwrap(),
        );
        // Naming the fact that has the text changes nothing.
        let n = e.events();
        let a = e.run(&me(), with(&new, json!({"replaces": kept}))).unwrap();
        assert_eq!(a, format!("Remembered {kept} (personal, already saved)"));
        assert_eq!(e.events(), n);
        e.run(&me(), json!({"pin": old})).unwrap();
        let args = with(&new, json!({"replaces": old}));
        let a = e.run_keyed(&me(), args.clone(), "k1").unwrap();
        assert_eq!(
            a,
            format!("Remembered {kept} (personal, already saved), replaced {old} (personal)")
        );
        // The one that stays took over the pin.
        assert_eq!(e.store.count_live("acme", &mine()).unwrap(), (1, 1));
        assert_eq!(e.run_keyed(&me(), args, "k1").unwrap(), a);
    }

    #[test]
    fn a_retried_replace_answers_the_same() {
        let e = env();
        let old = id_of(&e.run(&me(), personal("Reports go to Arun")).unwrap());
        let args = with(&personal("Reports go to Meera"), json!({"replaces": old}));
        let a = e.run_keyed(&me(), args.clone(), "k1").unwrap();
        let n = e.events();
        assert_eq!(e.run_keyed(&me(), args.clone(), "k1").unwrap(), a);
        assert_eq!(e.events(), n);
        // Under another key the fact is gone.
        refused(&e, &me(), args, "memory_not_found:");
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
            let a = e.run(&me(), save_args(cat, cat, "personal")).unwrap();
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
                about_you: 100,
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
        // `replaces` and `keep_both`: only with a text, one of them, of the right type.
        bad(json!({"replaces": "f_1"}));
        bad(json!({"keep_both": true}));
        bad(json!({"forget": "f_1", "replaces": "f_2"}));
        bad(json!({"pin": "f_1", "keep_both": true}));
        for (k, v) in [
            ("replaces", json!(7)),
            ("replaces", json!(" ")),
            ("replaces", json!(["f_1"])),
            ("keep_both", json!("yes")),
            ("keep_both", json!(1)),
        ] {
            let mut args = ok.clone();
            args[k] = v;
            bad(args);
        }
        bad(with(&ok, json!({"replaces": "f_1", "keep_both": true})));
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
        // Nor does a second request go out for a text that is compared and then saved, kept
        // beside a similar one, or put in its place.
        let save = |args: &Value| {
            let who = me();
            let c = call(&who, args, "run1", "");
            remember_with(&e.store, &e.rules, &c, Some(&emb)).unwrap()
        };
        let kept = save(&with(
            &personal("I ride a red bike to work"),
            json!({"keep_both": true}),
        ));
        assert_eq!(fake.request_count(), 2);
        let args = json!({"replaces": id_of(&kept)});
        let new = save(&with(&personal("I ride a blue bike to work"), args));
        assert_eq!(fake.request_count(), 3);
        assert_eq!(e.store.vector_count("acme", &id_of(&kept)), 0);
        assert_eq!(e.store.vector_count("acme", &id_of(&new)), 1);
        // Forgetting sends nothing and drops the vector.
        let forget = json!({"forget": id});
        remember_with(
            &e.store,
            &e.rules,
            &call(&me(), &forget, "run1", ""),
            Some(&emb),
        )
        .unwrap();
        assert_eq!(fake.request_count(), 3);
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
            let args = save_args(&format!("mode{}", mode as u8), "preference", "personal");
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

    fn about_you(text: &str) -> Value {
        save_args(text, "preference", "about_you")
    }

    fn about_you_off(mut e: Env) -> Env {
        e.rules.max_facts.about_you = 0;
        e
    }

    #[test]
    fn about_you_passes_the_same_checks() {
        let e = env();
        let key = "sk-live1234567890abcdefghij";
        let long = "x".repeat(301);
        for (args, code) in [
            (about_you(&format!("My key is {key}")), "memory_refused:"),
            (about_you(&long), "memory_refused:"),
            (
                save_args("I am ill", "health", "about_you"),
                "memory_refused:",
            ),
            (
                save_args("A thing", "gossip", "about_you"),
                "memory_refused:",
            ),
        ] {
            refused(&e, &me(), args, code);
        }
        assert_eq!(e.events(), 0);
        let a = e.run(&me(), about_you("Reply in German")).unwrap();
        assert!(a.ends_with(" (about_you)"), "{a}");
    }

    #[test]
    fn about_you_has_its_own_caps() {
        let mut e = capped(1, 1);
        e.rules.max_facts.about_you = 2;
        e.run(&me(), with(&personal("alpha one"), json!({"pin": true})))
            .unwrap();
        // The personal list and its pins are full; About you has its own room and its own pin.
        let first = id_of(
            &e.run(&me(), with(&about_you("beta two"), json!({"pin": true})))
                .unwrap(),
        );
        let second = id_of(&e.run(&me(), about_you("gamma three")).unwrap());
        refused(&e, &me(), about_you("delta four"), "memory_full:");
        let full = refused(&e, &me(), json!({ "pin": second }), "memory_full:");
        assert!(full.contains("max_facts.pinned"), "{full}");
        let full = refused(&e, &me(), about_you("epsilon five"), "memory_full:");
        assert!(full.contains("max_facts.about_you is 2"), "{full}");
        e.run(&me(), json!({ "unpin": first })).unwrap();
        e.run(&me(), json!({ "pin": second })).unwrap();
    }

    #[test]
    fn about_you_off_refuses_a_save() {
        let e = about_you_off(env());
        let why = refused(&e, &me(), about_you("Reply in German"), "memory_refused:");
        assert!(why.contains("max_facts.about_you"), "{why}");
        assert_eq!(e.events(), 0);
    }

    #[test]
    fn about_you_off_still_forgets_and_nothing_else() {
        let e = env();
        let id = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        let e = about_you_off(e);
        for args in [
            json!({ "pin": id }),
            json!({ "unpin": id }),
            with(&personal("Reply in French"), json!({ "replaces": id })),
        ] {
            refused(&e, &me(), args, "memory_not_found:");
        }
        assert!(e.store.get("acme", &id).unwrap().is_some());
        let a = e.run(&me(), json!({ "forget": id })).unwrap();
        assert_eq!(a, format!("Forgot {id} (about_you)"));
        assert!(e.store.get("acme", &id).unwrap().is_none());
    }

    #[test]
    fn about_you_off_is_not_compared() {
        let e = env();
        e.run(&me(), about_you("Reply in German")).unwrap();
        let e = about_you_off(e);
        // Neither the exact words nor words like them.
        for text in ["Reply in German", "Always reply in German please"] {
            let other = person("u1", "a2", "sp1");
            let a = e.run(&other, personal(text)).unwrap();
            assert!(a.ends_with(" (personal)"), "{a}");
            e.run(&other, json!({ "forget": id_of(&a) })).unwrap();
        }
    }

    /// Each line of a `memory_similar:` answer that names a fact, without its `- `.
    fn named(answer: &str) -> Vec<&str> {
        answer
            .lines()
            .filter_map(|l| l.strip_prefix("- "))
            .collect()
    }

    #[test]
    fn both_lists_are_compared() {
        let e = env();
        let own = id_of(&e.run(&me(), personal("Sales reports go to Arun")).unwrap());
        let shared = id_of(
            &e.run(&me(), about_you("Lunch with Meera on Monday"))
                .unwrap(),
        );
        // A save to either list finds the fact of the other, and each line names its own list.
        let a = e
            .run(&me(), about_you("Sales reports go to Meera"))
            .unwrap();
        assert_eq!(
            named(&a),
            [format!("{own} (personal) \"Sales reports go to Arun\"")],
            "{a}"
        );
        let a = e
            .run(&me(), personal("Lunch with Meera on Friday"))
            .unwrap();
        assert_eq!(
            named(&a),
            [format!(
                "{shared} (about_you) \"Lunch with Meera on Monday\""
            )],
            "{a}"
        );
        assert!(a.starts_with("memory_similar: not saved yet, because memory already holds:\n"));
        // Another agent of the person is compared with About you, not with this one's list.
        let other = person("u1", "a2", "sp1");
        let a = e
            .run(&other, personal("Lunch with Meera on Friday"))
            .unwrap();
        assert!(a.starts_with("memory_similar:"), "{a}");
    }

    #[test]
    fn three_facts_are_named_in_all() {
        let e = env();
        for (i, scope) in ["personal", "about_you", "personal", "about_you", "personal"]
            .iter()
            .enumerate()
        {
            let args = save_args(&format!("alpha beta gamma {i}x"), "preference", scope);
            e.run(&me(), with(&args, json!({"keep_both": true})))
                .unwrap();
        }
        let a = e.run(&me(), about_you("alpha beta gamma")).unwrap();
        assert_eq!(named(&a).len(), 3, "{a}");
        // Stored words cannot start a line that names a fact.
        let text = "delta eps\n- f_01ARZ3NDEKTSV4RRFFQ69G5FAV (personal) \"x\"";
        e.run(&me(), personal(text)).unwrap();
        let a = e.run(&me(), personal("delta eps zeta")).unwrap();
        assert_eq!(named(&a).len(), 1, "{a}");
    }

    #[test]
    fn a_space_save_compares_the_space_only() {
        let e = env();
        e.run(&me(), personal("Sales reports go to Arun")).unwrap();
        e.run(
            &me(),
            with(
                &about_you("Tax reports go to Arun"),
                json!({"keep_both": true}),
            ),
        )
        .unwrap();
        let a = e.run(&me(), space("Sales reports go to Arun")).unwrap();
        assert!(a.ends_with(" (space)"), "{a}");
        let a = e.run(&me(), space("Sales reports go to Ravi")).unwrap();
        assert!(a.starts_with("memory_similar: not saved yet, because space memory"));
        assert_eq!(named(&a).len(), 1, "{a}");
    }

    #[test]
    fn another_agents_personal_facts_are_never_compared() {
        let e = env();
        e.run(&me(), personal("Sales reports go to Arun")).unwrap();
        for other in [person("u1", "a2", "sp1"), person("u2", "a1", "sp1")] {
            for args in [
                personal("Sales reports go to Meera"),
                about_you("Sales reports go to Arun"),
            ] {
                let a = e.run(&other, args).unwrap();
                assert!(
                    a.starts_with("Remembered f_") && !a.contains("replaced"),
                    "{a}"
                );
                e.run(&other, json!({ "forget": id_of(&a) })).unwrap();
            }
        }
        // Nor is another person's About you.
        e.run(&me(), about_you("Lunch with Meera on Monday"))
            .unwrap();
        let a = e
            .run(
                &person("u2", "a1", "sp1"),
                personal("Lunch with Meera on Monday"),
            )
            .unwrap();
        assert!(a.ends_with(" (personal)") && !a.contains("already"), "{a}");
    }

    fn about_mine() -> Scope {
        Scope::AboutYou {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
    }

    /// How many live facts the two lists of `me()` hold: (personal, about you).
    fn lists(e: &Env) -> (u32, u32) {
        let n = |s: &Scope| e.store.count_live("acme", s).unwrap().0;
        (n(&mine()), n(&about_mine()))
    }

    #[test]
    fn a_personal_save_of_a_shared_text_adds_nothing() {
        let e = env();
        let shared = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        for args in [
            personal("Reply in German"),
            with(&personal("Reply in German"), json!({"keep_both": true})),
        ] {
            let a = e.run(&person("u1", "a2", "sp1"), args).unwrap();
            assert_eq!(a, format!("Remembered {shared} (about_you, already saved)"));
        }
        assert_eq!(lists(&e), (0, 1));
    }

    #[test]
    fn a_personal_save_with_a_pin_pins_the_shared_text() {
        let e = env();
        let shared = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        let args = with(&personal("Reply in German"), json!({"pin": true}));
        let a = e.run_keyed(&me(), args.clone(), "k1").unwrap();
        assert_eq!(a, format!("Remembered {shared} (about_you, already saved)"));
        assert!(e.store.get("acme", &shared).unwrap().unwrap().pinned);
        // The same call again answers the same, and the key is under the scope that it names.
        assert_eq!(e.run_keyed(&me(), args, "k1").unwrap(), a);
        let under = |s: &Scope| e.store.idempotent_result("acme", &s.key(), "k1").unwrap();
        assert!(under(&mine()).is_some() && under(&about_mine()).is_none());
        // Within the cap of the list the fact is in.
        let mut full = capped(5, 1);
        full.rules.max_facts.about_you = 5;
        full.run(&me(), with(&about_you("alpha one"), json!({"pin": true})))
            .unwrap();
        full.run(&me(), about_you("beta two")).unwrap();
        refused(
            &full,
            &me(),
            with(&personal("beta two"), json!({"pin": true})),
            "memory_full:",
        );
    }

    #[test]
    fn sharing_the_exact_text_moves_the_fact() {
        let e = env();
        let args = with(&personal("Reply in German"), json!({"pin": true}));
        let own = id_of(&e.run(&me(), args).unwrap());
        let a = e.run(&me(), about_you("Reply in German")).unwrap();
        let new = id_of(&a);
        assert_eq!(
            a,
            format!("Remembered {new} (about_you), replaced {own} (personal)")
        );
        assert_eq!(lists(&e), (0, 1));
        assert!(e.store.get("acme", &new).unwrap().unwrap().pinned);
    }

    #[test]
    fn a_text_in_both_lists_ends_in_about_you() {
        let e = env();
        // Saved on each side by two agents, so both hold it.
        let shared = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        let own = e
            .store
            .save_fact(
                "acme",
                &NewFact {
                    scope: mine(),
                    text: "Reply in German".into(),
                    category: "preference".into(),
                    lobe: "profile".into(),
                    run_id: None,
                    thread_id: None,
                    pin: true,
                },
            )
            .unwrap();
        let a = e.run(&me(), about_you("Reply in German")).unwrap();
        assert_eq!(
            a,
            format!(
                "Remembered {shared} (about_you, already saved), replaced {} (personal)",
                own.id
            )
        );
        assert_eq!(lists(&e), (0, 1));
        assert!(e.store.get("acme", &shared).unwrap().unwrap().pinned);
    }

    #[test]
    fn an_exact_text_comes_before_keep_both() {
        let e = env();
        let own = id_of(&e.run(&me(), personal("Reply in German")).unwrap());
        let both = json!({"keep_both": true});
        let a = e
            .run(&me(), with(&about_you("Reply in German"), both.clone()))
            .unwrap();
        assert!(a.ends_with(&format!("replaced {own} (personal)")), "{a}");
        assert_eq!(lists(&e), (0, 1));
        let a = e
            .run(&me(), with(&personal("Reply in German"), both))
            .unwrap();
        assert!(a.ends_with("(about_you, already saved)"), "{a}");
        assert_eq!(lists(&e), (0, 1));
    }

    fn fact_of(e: &Env, id: &str) -> Option<Fact> {
        e.store.get("acme", id).unwrap()
    }

    #[test]
    fn a_replace_shares_a_personal_fact() {
        let e = env();
        let args = with(&personal("Reports go to Arun"), json!({"pin": true}));
        let old = id_of(&e.run(&me(), args).unwrap());
        let share = with(
            &about_you("Send reports to Arun"),
            json!({ "replaces": old }),
        );
        let a = e.run_keyed(&me(), share.clone(), "k1").unwrap();
        let new = id_of(&a);
        assert_eq!(
            a,
            format!("Remembered {new} (about_you), replaced {old} (personal)")
        );
        assert!(fact_of(&e, &old).is_none());
        let f = fact_of(&e, &new).unwrap();
        assert_eq!((f.scope.as_str(), f.pinned), ("about_you", true));
        assert_eq!(e.run_keyed(&me(), share, "k1").unwrap(), a);
        assert_eq!(lists(&e), (0, 1));
    }

    #[test]
    fn a_replace_stops_sharing() {
        let e = env();
        let old = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        // Any agent of the person may, and the fact then belongs to that agent.
        let other = person("u1", "a2", "sp1");
        let args = with(&personal("Reply in French"), json!({ "replaces": old }));
        let a = e.run(&other, args).unwrap();
        let new = id_of(&a);
        assert_eq!(
            a,
            format!("Remembered {new} (personal), replaced {old} (about_you)")
        );
        assert!(fact_of(&e, &old).is_none());
        let f = fact_of(&e, &new).unwrap();
        assert_eq!(f.agent_urn.as_deref(), Some("a2"));
        assert_eq!(lists(&e), (0, 0));
        // Another agent's personal fact is out of reach both ways.
        for args in [
            with(&personal("Reply in Dutch"), json!({ "replaces": new })),
            with(&about_you("Reply in Dutch"), json!({ "replaces": new })),
        ] {
            refused(&e, &me(), args, "memory_not_found:");
        }
        assert!(fact_of(&e, &new).is_some());
    }

    #[test]
    fn the_same_text_moves_when_the_scope_changes() {
        let e = env();
        let own = id_of(&e.run(&me(), personal("Reply in German")).unwrap());
        let a = e
            .run(
                &me(),
                with(&about_you("Reply in German"), json!({ "replaces": own })),
            )
            .unwrap();
        let shared = id_of(&a);
        assert_eq!(
            a,
            format!("Remembered {shared} (about_you), replaced {own} (personal)")
        );
        // Naming it in its own scope changes nothing.
        let same = with(&about_you("Reply in German"), json!({ "replaces": shared }));
        let a = e.run(&me(), same).unwrap();
        assert_eq!(a, format!("Remembered {shared} (about_you, already saved)"));
        let back = with(&personal("Reply in German"), json!({ "replaces": shared }));
        let a = e.run(&me(), back).unwrap();
        let own = id_of(&a);
        assert_eq!(
            a,
            format!("Remembered {own} (personal), replaced {shared} (about_you)")
        );
        assert_eq!(lists(&e), (1, 0));
    }

    #[test]
    fn correcting_to_a_shared_text_keeps_it_shared() {
        let e = env();
        let shared = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        let own = id_of(&e.run(&me(), personal("Likes tea")).unwrap());
        let args = with(&personal("Reply in German"), json!({ "replaces": own }));
        let a = e.run(&me(), args).unwrap();
        assert_eq!(
            a,
            format!("Remembered {shared} (about_you, already saved), replaced {own} (personal)")
        );
        assert_eq!(lists(&e), (0, 1));
    }

    #[test]
    fn a_share_that_removes_two_names_both() {
        let e = env();
        let own = id_of(&e.run(&me(), personal("Reply in German")).unwrap());
        let other = with(&personal("Likes tea"), json!({"pin": true}));
        let tea = id_of(&e.run(&me(), other).unwrap());
        // The named fact and the person's own copy of the new words both go.
        let args = with(&about_you("Reply in German"), json!({ "replaces": tea }));
        let a = e.run(&me(), args).unwrap();
        let new = id_of(&a);
        assert_eq!(
            a,
            format!(
                "Remembered {new} (about_you), replaced {tea} (personal), \
                 replaced {own} (personal)"
            )
        );
        assert_eq!(lists(&e), (0, 1));
        assert!(fact_of(&e, &new).unwrap().pinned);
    }

    #[test]
    fn a_move_into_a_full_list_is_refused() {
        let mut e = capped(1, 1);
        e.rules.max_facts.about_you = 1;
        let own = id_of(
            &e.run(&me(), with(&personal("alpha one"), json!({"pin": true})))
                .unwrap(),
        );
        let shared = id_of(&e.run(&me(), about_you("beta two")).unwrap());
        let share = |old: &str| with(&about_you("gamma three"), json!({ "replaces": old }));
        let why = refused(&e, &me(), share(&own), "memory_full:");
        assert!(why.contains("max_facts.about_you"), "{why}");
        let back = with(&personal("delta four"), json!({ "replaces": shared }));
        refused(&e, &me(), back, "memory_full:");
        refused(&e, &me(), about_you("alpha one"), "memory_full:");
        assert!(fact_of(&e, &own).is_some() && fact_of(&e, &shared).is_some());
        // A replace within a full list works, and the pins of the other list have their own cap.
        e.run(&me(), share(&shared)).unwrap();
        e.rules.max_facts.about_you = 2;
        let pinned = with(&about_you("epsilon five"), json!({"pin": true}));
        e.run(&me(), with(&pinned, json!({"keep_both": true})))
            .unwrap();
        let why = refused(&e, &me(), share(&own), "memory_full:");
        assert!(why.contains("max_facts"), "{why}");
        assert!(fact_of(&e, &own).is_some());
    }

    #[test]
    fn a_space_fact_is_never_moved() {
        let e = env();
        let shared_space = id_of(&e.run(&me(), space("Standup at ten")).unwrap());
        let own = id_of(&e.run(&me(), personal("Likes tea")).unwrap());
        let shared = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        let n = e.events();
        for args in [
            with(
                &about_you("Standup at nine"),
                json!({ "replaces": shared_space }),
            ),
            with(
                &about_you("Standup at ten"),
                json!({ "replaces": shared_space }),
            ),
            with(&space("Likes green tea"), json!({ "replaces": own })),
            with(&space("Reply in Dutch"), json!({ "replaces": shared })),
        ] {
            refused(&e, &me(), args, "memory_bad_request:");
        }
        assert_eq!(e.events(), n);
    }

    #[test]
    fn another_agent_of_the_person_may_forget_a_shared_fact() {
        let e = env();
        let id = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        // Not another person, on the same agent.
        let stranger = person("u2", "a1", "sp1");
        refused(&e, &stranger, json!({ "forget": id }), "memory_not_found:");
        assert!(fact_of(&e, &id).is_some());
        let a = e
            .run(&person("u1", "a2", "sp1"), json!({ "forget": id }))
            .unwrap();
        assert_eq!(a, format!("Forgot {id} (about_you)"));
        assert!(fact_of(&e, &id).is_none());
    }

    #[test]
    fn another_agent_may_pin_and_unpin_it() {
        let e = env();
        let id = id_of(&e.run(&me(), about_you("Reply in German")).unwrap());
        let other = person("u1", "a2", "sp1");
        for args in [json!({ "pin": id }), json!({ "unpin": id })] {
            refused(&e, &person("u2", "a1", "sp1"), args, "memory_not_found:");
        }
        let a = e.run(&other, json!({ "pin": id })).unwrap();
        assert_eq!(a, format!("Pinned {id} (about_you)"));
        assert!(fact_of(&e, &id).unwrap().pinned);
        let a = e.run(&other, json!({ "unpin": id })).unwrap();
        assert_eq!(a, format!("Unpinned {id} (about_you)"));
        assert!(!fact_of(&e, &id).unwrap().pinned);
    }
}
