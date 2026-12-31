//! Chores (design/chores.md): the person's own assistant asks for a secret or an account (CH1), or
//! for a website or a tool of another agent of the person (CH4, `chores/allow.rs`).
//!
//! A chore is a `propose_change` call that the agent's published rules open, in a run that the
//! person started with their chosen assistant. The assistant fills in the form, VAM checks it and
//! writes the card, and the person types the value or signs in outside the agent. Confirming the
//! card works only once the secret or the account is really there. A chore's row in
//! `change_proposals` has `proposed_by`; a proposal made the older way has none.

pub(crate) mod allow;

use std::collections::BTreeSet;

use prost_types::value::Kind;
use prost_types::Struct;
use rusqlite::params;
use serde_json::{json, Map, Value};
use vam_spec::outbox::{
    AGENT_CHANGES, AGENT_INPUT, CHORES_INPUT, CHORE_RULE_CHANGES, ONLY_OWN_ASSISTANT, SECRET_INPUTS,
};
use vam_spec::secret_auth::SecretAuth;
use vam_spec::v1::{AgentPermissions, AgentSpec, RunSpec};

use crate::api::run_start::{RunCaller, RunSource};
use crate::change_proposal::{plain, ChangeRow, Planned, SCOPE_LASTING};
use crate::connectors::CallerState;
use crate::error::OrchestratorError;
use crate::secrets::{HostSecretMetadata, SecretKind, SecretScope};
use crate::tool_failure::ToolFailure;
use crate::whose_words::{Cause, Verdict};
use crate::workflow::SqliteWorkflowStore;

/// The tool that the agent's rules must name (CH-R100).
const TARGET: &str = "builtin:propose_change";
/// Where an admin switches a connector on. Not a full address, so it also works on the desktop.
pub const CONNECTORS_PAGE: &str = "#/org-settings/connectors";
const MAX_NAME: usize = 64;
const MAX_AGENT_NAME: usize = 80;

pub const FOR_ME: &str = "me";
pub const FOR_EVERYONE: &str = "everyone";

const NEEDS_A_PERSON: &str = "propose_change: A person must be in the chat.";
const ONE_WEBSITE: &str = "propose_change: Give one website, like api.bank.com.";
const NAME_TAKEN: &str =
    "propose_change: Choose another name. Changing a secret is done in Settings.";
const NAME_KEPT: &str = "propose_change: This name is kept for VAM. Choose another name.";
const NAME_RULE: &str = "propose_change: target: must be 1 to 64 lower-case letters, digits, `-`, `_` and `/`. It starts with a letter, ends with a letter or digit, and has no `//`.";
const NAME_WAITING: &str = "propose_change: This name is already waiting for a person.";
const NO_KEYS: &str = "propose_change: Never put a key here. The person types it on the card.";
const OTHER_TYPE: &str = "propose_change: auth.type: must be bearer, header or basic here. Leave `auth` out for another key type: the person chooses it on the card.";
const NO_CONNECTOR: &str = "propose_change: There is no connector with this id.";
const NOTHING_TO_ASK: &str = "propose_change: Nothing to ask.";
const AGENT_ONLY_FOR: &str = "propose_change: agent is only for ALLOW_HOST and ALLOW_TOOL.";
const WHICH_AGENT: &str = "propose_change: Say which of the person's agents, in `agent`.";

fn unreadable(what: &str) -> ToolFailure {
    ToolFailure::fault(format!("propose_change could not read {what}"))
}

// ---- who may ask ---------------------------------------------------------------------------

/// True when a rule names exactly the tool `target` and allows it. A default, a pattern or an `ask`
/// rule doesn't.
pub fn offers(permissions: Option<&AgentPermissions>, target: &str) -> bool {
    let Ok(want) = vam_spec::Target::parse(target) else {
        return false;
    };
    let allow = vam_spec::v1::PermissionDecision::Allow as i32;
    permissions
        .and_then(|p| p.tools.as_ref())
        .is_some_and(|tools| {
            tools.rules.iter().any(|rule| {
                rule.decision == allow
                    && vam_spec::Target::parse(&rule.target).is_ok_and(|t| t == want)
            })
        })
}

/// A person started the run themselves: not a schedule, a trigger, another agent or an App.
fn person_started(caller: &RunCaller, run_app_id: &str) -> bool {
    matches!(caller.source, RunSource::Person { .. })
        && caller.app_id.is_none()
        && caller.credential_id.is_none()
        && run_app_id.is_empty()
}

fn is_chosen(
    store: &SqliteWorkflowStore,
    user: &str,
    users_admin: bool,
    agent_urn: &str,
) -> Result<bool, OrchestratorError> {
    Ok(
        crate::primary_agent::resolve_primary(store, user, users_admin)?
            .is_some_and(|p| p.agent_urn == agent_urn),
    )
}

/// CH-R100 when a run starts. `agent` is the version that the run uses.
pub(crate) fn offered_at_start(
    store: &SqliteWorkflowStore,
    agent: &AgentSpec,
    spec: &RunSpec,
    caller: &RunCaller,
) -> bool {
    let draft = spec
        .agent_ref
        .as_ref()
        .and_then(|a| a.version.as_ref())
        .is_some_and(|v| v.prerelease == "draft");
    if draft || !offers(agent.permissions.as_ref(), TARGET) || !person_started(caller, &spec.app_id)
    {
        return false;
    }
    let urn = crate::run_context::agent_urn(agent);
    // What can't be read opens nothing. The call is checked again anyway.
    is_chosen(store, &caller.owner_user_id, caller.users_admin, &urn).unwrap_or(false)
}

/// Writes the offer into the run's inputs. A value that a client sent is dropped.
pub fn insert_offer(inputs: Option<Struct>, offered: bool) -> Option<Struct> {
    let mut inputs = inputs;
    if let Some(fields) = inputs.as_mut() {
        fields.fields.remove(CHORES_INPUT);
    }
    if offered {
        inputs.get_or_insert_with(Struct::default).fields.insert(
            CHORES_INPUT.to_string(),
            prost_types::Value {
                kind: Some(Kind::StringValue("true".to_string())),
            },
        );
    }
    inputs
}

/// The person and their assistant, as they are now.
#[derive(Debug, Clone)]
pub(crate) struct Asker {
    pub user: String,
    pub users_admin: bool,
    pub agent_urn: String,
    pub agent_name: String,
}

/// What a run may do with a tool that only the person's own assistant has: `propose_change` for
/// chores, and `pin_app`.
#[derive(Debug)]
pub(crate) enum Standing {
    /// Its rules open the tool, and everything of CH-R100 holds.
    Chores(Asker),
    /// The agent's rules don't name the tool.
    NoRule,
    /// The rules do, but no person started the run.
    NoPerson,
    /// The rules do, but the agent is a draft or isn't the person's chosen assistant.
    NotChosen,
}

/// CH-R101: every condition again, from VAM's own records. `target` is the tool that the agent's
/// rules must name.
pub(crate) fn standing(
    store: &SqliteWorkflowStore,
    target: &str,
    session_id: &str,
    run_id: &str,
) -> Result<Standing, ToolFailure> {
    let loaded = crate::policy_legacy::load_session_agent(store, session_id, None)
        .map_err(|_| unreadable("this run's agent"))?;
    let Some(agent) = loaded.agent else {
        return Ok(Standing::NoRule);
    };
    if !offers(agent.permissions.as_ref(), target) {
        return Ok(Standing::NoRule);
    }
    let app_id = loaded.run_spec.map(|s| s.app_id).unwrap_or_default();
    let queued = store
        .run_caller(run_id)
        .ok()
        .flatten()
        .ok_or_else(|| unreadable("who started this run"))?;
    let source = store
        .run_source(run_id)
        .map_err(|_| unreadable("who started this run"))?;
    let app_session = store
        .session_origin(session_id)
        .map_err(|_| unreadable("this run's session"))?
        == "app";
    if source.is_some() || app_session {
        return Ok(Standing::NoPerson);
    }
    let caller = queued
        .to_caller(store)
        .map_err(|_| unreadable("the person who started this run"))?;
    if !person_started(&caller, &app_id) {
        return Ok(Standing::NoPerson);
    }
    let user = store
        .run_owner_user_id(run_id)
        .map_err(|_| unreadable("the person of this run"))?;
    let agent_urn = crate::run_context::agent_urn(&agent);
    let chosen = is_chosen(store, &user, caller.users_admin, &agent_urn)
        .map_err(|_| unreadable("the person's chosen assistant"))?;
    if loaded.draft_run || !chosen {
        return Ok(Standing::NotChosen);
    }
    Ok(Standing::Chores(Asker {
        user,
        users_admin: caller.users_admin,
        agent_urn,
        agent_name: display_name(&agent.display_name),
    }))
}

/// How one call is judged.
#[derive(Debug)]
pub(crate) enum Way {
    /// Asked by the person's assistant: a secret, an account, or a rule for another agent.
    Chore(Asker),
    /// As before chores. `rule_only`: the switch is off, so a site is for this task only.
    Today { rule_only: bool },
}

/// CH-R102 and CH-R400: which way a call goes. `args` are the call's, unchecked.
pub(crate) fn way(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    args: &Value,
    switch_on: bool,
) -> Result<Way, ToolFailure> {
    let secret_input = SECRET_INPUTS.iter().any(|name| args.get(name).is_some());
    let names_agent = args.get(AGENT_INPUT).is_some();
    let new_input = secret_input || names_agent;
    let change = args.get("change").and_then(Value::as_str).unwrap_or("");
    let change = change.trim();
    let of_chores = matches!(change, "SET_SECRET" | "CONNECT_CONNECTOR");
    // The switch opens the rest for every run, so nothing about chores is read for it.
    if switch_on && !new_input && !of_chores {
        return Ok(Way::Today { rule_only: false });
    }
    let standing = standing(store, TARGET, session_id, run_id)?;
    let only_own = || ToolFailure::refused(format!("propose_change: {ONLY_OWN_ASSISTANT}"));
    let asker = match standing {
        Standing::Chores(asker) => asker,
        _ if names_agent => return Err(only_own()),
        _ if switch_on && !new_input => return Ok(Way::Today { rule_only: false }),
        Standing::NoPerson if !switch_on => return Err(NEEDS_A_PERSON.into()),
        Standing::NoRule if !switch_on => {
            return Err(crate::change_proposal::switch_is_off().into())
        }
        _ => return Err(only_own()),
    };
    // First of all: nothing below may repeat a key that the agent wrote.
    if holds_a_key(args) {
        return Err(NO_KEYS.into());
    }
    if names_agent && !AGENT_CHANGES.contains(&change) {
        return Err(AGENT_ONLY_FOR.into());
    }
    if change != "SET_SECRET" && secret_input {
        return Err(format!(
            "propose_change: {} are only for SET_SECRET.",
            SECRET_INPUTS.join(", ")
        )
        .into());
    }
    match change {
        _ if of_chores || names_agent => Ok(Way::Chore(asker)),
        "ALLOW_HOST" => Ok(Way::Today { rule_only: true }),
        "ALLOW_TOOL" => Err(WHICH_AGENT.into()),
        _ => Err(format!(
            "propose_change: this run may ask only for {}.",
            CHORE_RULE_CHANGES.join(", ")
        )
        .into()),
    }
}

/// Held from the checks of a call until its row is written, so that two chats can't both get a card
/// for one name.
pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ASKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ---- checking a proposal -------------------------------------------------------------------

/// What only a chore has beside `change`, `target` and `reason`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chore {
    /// Only for a secret, else empty.
    pub website: String,
    /// [`FOR_ME`], [`FOR_EVERYONE`], or empty when it isn't a secret.
    pub for_whom: String,
    pub proposed_by: String,
    /// The proposed key type as JSON, or empty. It never has a value.
    pub auth: String,
}

/// Checks a secret or an account and writes its card. Nothing is stored. The run's limits come after this.
pub(crate) fn plan(
    store: &SqliteWorkflowStore,
    session_id: &str,
    asker: &Asker,
    planned: Planned,
    args: &Value,
    declared: &BTreeSet<String>,
) -> Result<Planned, ToolFailure> {
    let mut planned = planned;
    let (chore, form, effect) = if planned.change == "SET_SECRET" {
        plan_secret(store, asker, &planned.target, args, declared)?
    } else {
        plan_account(store, asker, &planned.target)?
    };
    let title = if planned.change == "SET_SECRET" {
        format!("Add the secret {}", planned.target)
    } else {
        format!("Connect your account: {}", planned.target)
    };
    let mut card = json!({
        "change": planned.change,
        "title": title,
        "target": planned.target,
        "risk": "medium",
        "effect": effect,
        "form": form,
    });
    let mut put = |key: &str, value: &str| {
        if !value.is_empty() {
            card[key] = json!(value);
        }
    };
    put("reason", &planned.reason);
    put("website", &chore.website);
    put("forWhom", &chore.for_whom);
    put("agentName", &asker.agent_name);
    put(
        "wordsNote",
        words_note(&crate::whose_words::check_session(store, session_id)),
    );
    if let Some(auth) = parse_auth(&chore.auth) {
        card["auth"] = auth.to_json();
    }
    planned.card = card;
    planned.scope = SCOPE_LASTING.to_string();
    planned.chore = Some(chore);
    Ok(planned)
}

type Form = (Chore, &'static str, String);

fn plan_secret(
    store: &SqliteWorkflowStore,
    asker: &Asker,
    name: &str,
    args: &Value,
    declared: &BTreeSet<String>,
) -> Result<Form, ToolFailure> {
    let website = check_website(args.get("website"))?;
    check_name(name)?;
    let for_whom = match args.get("forWhom") {
        None | Some(Value::Null) => FOR_ME,
        Some(Value::String(s)) if s == FOR_ME => FOR_ME,
        Some(Value::String(s)) if s == FOR_EVERYONE => FOR_EVERYONE,
        Some(_) => return Err("propose_change: forWhom: must be me or everyone.".into()),
    };
    let auth = match args.get("auth") {
        None | Some(Value::Null) => None,
        Some(auth) => {
            let auth =
                SecretAuth::from_json(auth).map_err(|rule| format!("propose_change: {rule}"))?;
            // The other types have more than the header that the card names. A client secret, say,
            // goes to a token address too, and an agent must not choose that one.
            if !matches!(
                &auth,
                SecretAuth::Bearer | SecretAuth::Header { .. } | SecretAuth::Basic { .. }
            ) {
                return Err(OTHER_TYPE.into());
            }
            if matches!(&auth, SecretAuth::Basic { username } if !plain(username)) {
                return Err("propose_change: auth.username: must be plain text.".into());
            }
            Some(auth)
        }
    };
    if is_kept(store, name, declared).map_err(|_| unreadable("this node's settings"))? {
        return Err(NAME_KEPT.into());
    }
    let unread = |_| unreadable("the names in use");
    if store
        .open_secret_chores(&asker.user)
        .map_err(unread)?
        .iter()
        .any(|open| same_name(open, name))
    {
        return Err(NAME_WAITING.into());
    }
    if is_taken(store, &asker.user, name).map_err(unread)? {
        return Err(NAME_TAKEN.into());
    }
    let (form, effect) = secret_form(for_whom, asker.users_admin);
    let chore = Chore {
        website,
        for_whom: for_whom.to_string(),
        proposed_by: asker.agent_urn.clone(),
        auth: auth.map(|a| a.to_json().to_string()).unwrap_or_default(),
    };
    Ok((chore, form, effect.to_string()))
}

/// The form that finishes a secret, and who can use the secret afterwards.
fn secret_form(for_whom: &str, users_admin: bool) -> (&'static str, &'static str) {
    match (for_whom, users_admin) {
        (FOR_EVERYONE, true) => (
            "secret",
            "You type the value, and the agent never sees it. It is sent only to this website, for any agent in your company that may reach it.",
        ),
        (FOR_EVERYONE, false) => (
            "none",
            "An admin types the value, and no agent ever sees it. It is sent only to this website, for any agent in your company that may reach it.",
        ),
        _ => (
            "secret",
            "You type the value, and the agent never sees it. It is sent only to this website, for any of your agents that may reach this website.",
        ),
    }
}

fn plan_account(store: &SqliteWorkflowStore, asker: &Asker, id: &str) -> Result<Form, ToolFailure> {
    match crate::connectors::state_for(store, &asker.user, id)
        .map_err(|_| unreadable("the connectors"))?
    {
        None => return Err(NO_CONNECTOR.into()),
        Some(CallerState::Connected) => return Err(NOTHING_TO_ASK.into()),
        Some(CallerState::AskAdmin | CallerState::WaitingForConsent) => {
            return Err(format!(
                "propose_change: An admin must switch it on first, on this page: {CONNECTORS_PAGE}"
            )
            .into())
        }
        Some(CallerState::Connect | CallerState::NeedsReconnect) => {}
    }
    let chore = Chore {
        website: String::new(),
        for_whom: String::new(),
        proposed_by: asker.agent_urn.clone(),
        auth: String::new(),
    };
    let effect = "You sign in yourself, and the agent never sees the sign-in. Any of your agents whose rules allow it can use the account.";
    Ok((chore, "connect", effect.to_string()))
}

/// CH-R103.
fn check_website(website: Option<&Value>) -> Result<String, ToolFailure> {
    let text = website.and_then(Value::as_str).unwrap_or("");
    crate::change_proposal::check_task_host(text).map_err(|_| ONE_WEBSITE.into())
}

/// CH-R104, the form of a name.
fn check_name(name: &str) -> Result<(), ToolFailure> {
    let ok = (1..=MAX_NAME).contains(&name.len())
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'/')
        })
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.ends_with(|c: char| c.is_ascii_alphanumeric())
        && !name.contains("//");
    if ok {
        Ok(())
    } else {
        Err(NAME_RULE.into())
    }
}

/// CH-R104, the names that VAM keeps for itself.
fn is_kept(
    store: &SqliteWorkflowStore,
    name: &str,
    declared: &BTreeSet<String>,
) -> Result<bool, OrchestratorError> {
    if crate::secrets::is_copies_name(name) || name.starts_with("connector/") {
        return Ok(true);
    }
    // The names that a connection to an MCP server gives its own secrets.
    let of_mcp = name.split_once('/').is_some_and(|(_, rest)| {
        rest == "auth-header" || rest.starts_with("oauth/") || rest.starts_with("header/")
    });
    if of_mcp && !declared.contains(name) {
        return Ok(true);
    }
    let is = |kept: &str| kept.trim().eq_ignore_ascii_case(name);
    if crate::secrets::WELL_KNOWN_INFERENCE
        .iter()
        .any(|(id, _)| is(id))
        || store.effective_models()?.iter().any(|m| is(&m.secret_ref))
    {
        return Ok(true);
    }
    let (notify, _) = store.node_notify_settings()?;
    if [&notify.slack.bot_token_ref, &notify.slack.app_token_ref]
        .into_iter()
        .flatten()
        .any(|r| is(r))
    {
        return Ok(true);
    }
    for broker in store.list_enabled_hsp_broker_ids()? {
        let Some(approval) = store.get_hsp_broker_approval(&broker)? else {
            continue;
        };
        if approval
            .manifest
            .secret_bindings
            .iter()
            .any(|b| is(&b.vault_key))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The same name in any letter case, or one with the same stand-in.
fn same_name(one: &str, other: &str) -> bool {
    let (one, other) = (one.to_ascii_lowercase(), other.to_ascii_lowercase());
    one == other || crate::secrets::stand_in(&one) == crate::secrets::stand_in(&other)
}

/// CH-R105: a secret of the person or the company has the name or its stand-in, or the stand-in
/// is or begins with a connector's.
fn is_taken(
    store: &SqliteWorkflowStore,
    user: &str,
    name: &str,
) -> Result<bool, OrchestratorError> {
    if store
        .list_host_secrets_visible(user)?
        .iter()
        .any(|row| same_name(&row.binding_id, name))
    {
        return Ok(true);
    }
    let stand_in = crate::secrets::stand_in(name);
    Ok(store.connector_entries()?.iter().any(|entry| {
        entry.template.bindings.iter().flatten().any(|b| {
            let theirs = b.placeholder.trim().to_ascii_lowercase();
            !theirs.is_empty() && stand_in.starts_with(&theirs)
        })
    }))
}

// ---- texts that look like a key (CH-R106) ----------------------------------------------------

/// Whether a text anywhere in `value` has the form of a known key.
fn holds_a_key(value: &Value) -> bool {
    match value {
        Value::String(text) => looks_like_a_key(text),
        Value::Array(items) => items.iter().any(holds_a_key),
        Value::Object(fields) => fields
            .iter()
            .any(|(name, value)| looks_like_a_key(name) || holds_a_key(value)),
        _ => false,
    }
}

fn looks_like_a_key(text: &str) -> bool {
    /// How many bytes at the start of `text` are ones that `ok` takes.
    fn run(text: &str, ok: impl Fn(u8) -> bool) -> &str {
        let end = text.bytes().position(|b| !ok(b)).unwrap_or(text.len());
        text.get(..end).unwrap_or("")
    }
    let token = |b: u8| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b);
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    let capital = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit();
    let starts = std::iter::once(0).chain(
        text.char_indices()
            .filter(|(_, c)| !c.is_alphanumeric())
            .map(|(at, c)| at + c.len_utf8()),
    );
    starts.filter_map(|at| text.get(at..)).any(|rest| {
        let after = |prefix: &str| rest.strip_prefix(prefix);
        let bearer = rest
            .get(..7)
            .filter(|w| w.eq_ignore_ascii_case("bearer "))
            .and_then(|_| rest.get(7..))
            .map(|t| run(t.trim_start(), token));
        bearer.is_some_and(|t| t.len() >= 16 && !t.starts_with("vamsec_"))
            || after("sk-").is_some_and(|t| {
                let t = run(t, word);
                t.len() >= 20 && t.bytes().any(|b| b.is_ascii_digit())
            })
            || after("ghp_").is_some_and(|t| run(t, |b| b.is_ascii_alphanumeric()).len() >= 36)
            || ["AKIA", "ASIA"]
                .iter()
                .any(|p| after(p).is_some_and(|t| run(t, capital).len() >= 16))
            || after("vam_sk_").is_some()
            || after("vam_rg_").is_some()
    })
}

// ---- the card ------------------------------------------------------------------------------

/// The agent's name as plain text on one line.
fn display_name(name: &str) -> String {
    name.chars()
        .filter(|c| plain(c.encode_utf8(&mut [0; 4])))
        .take(MAX_AGENT_NAME)
        .collect::<String>()
        .trim()
        .to_string()
}

/// CH-R111. Empty when the words in the chat are the person's.
pub(crate) fn words_note(verdict: &Verdict) -> &'static str {
    match verdict {
        Verdict::Clear(_) => "",
        Verdict::Paused(Cause::Colleague) => "A colleague's words are in this chat.",
        Verdict::Paused(Cause::SuspiciousText) => "Suspicious text is in this chat.",
        Verdict::Paused(
            Cause::SharedApp | Cause::OutsideTrigger | Cause::Others | Cause::AppWords(_),
        ) => "Someone else's words are in this chat.",
        Verdict::CouldNotCheck(_) | Verdict::NotCounted(_) => {
            "VAM couldn't check whose words are in this chat."
        }
    }
}

fn parse_auth(stored: &str) -> Option<SecretAuth> {
    let json: Value = serde_json::from_str(stored).ok()?;
    SecretAuth::from_json(&json).ok()
}

/// The host's lines of a chore's row in the list of change requests (CH-R130). The type and the
/// header are named, never the user name.
pub(crate) fn row_card(row: &ChangeRow) -> Value {
    if row.is_allow_chore() {
        return allow::row_card(row);
    }
    let title = if row.change == "SET_SECRET" {
        format!("Add the secret {}", row.target)
    } else {
        format!("Connect your account: {}", row.target)
    };
    let mut effect = if row.for_whom == FOR_EVERYONE {
        "Save the value for everyone first, then approve. It is sent only to this website, for any agent in your company that may reach it.".to_string()
    } else if row.change == "SET_SECRET" {
        secret_form(FOR_ME, false).1.to_string()
    } else {
        "The person signs in themselves.".to_string()
    };
    if let Some(auth) = parse_auth(&row.auth) {
        let json = auth.to_json();
        let kind = json["type"].as_str().unwrap_or("");
        effect.push_str(&format!(
            " Proposed key type: {kind}, in the header {}.",
            auth.header_name()
        ));
    }
    json!({ "title": title, "effect": effect, "risk": "medium" })
}

// ---- confirming ------------------------------------------------------------------------------

/// CH-R120: the secret of this row is saved as the card says. `Err` is the text of the 409.
fn check_saved(store: &SqliteWorkflowStore, row: &ChangeRow) -> Result<HostSecretMetadata, String> {
    let everyone = row.for_whom == FOR_EVERYONE;
    let scope = if everyone {
        SecretScope::Org
    } else {
        SecretScope::User
    };
    let saved = store
        .get_host_secret_metadata(scope, &row.requester_user_id, &row.target)
        .map_err(|e| match e {
            OrchestratorError::NotFound(_) => format!(
                "Save the value first, {}.",
                if everyone {
                    "for everyone"
                } else {
                    "for you only"
                }
            ),
            _ => "The saved secrets could not be read. Try again.".to_string(),
        })?;
    if saved.kind != SecretKind::Egress || saved.auth.is_none() {
        return Err("Save it again with a key type.".to_string());
    }
    let website = |host: &str| host.trim().trim_end_matches('.').to_ascii_lowercase();
    match saved.allowed_destinations.as_slice() {
        [one] if website(one) == row.website => Ok(saved),
        _ => Err(format!(
            "Save it again with only this website: {}",
            row.website
        )),
    }
}

/// Everything a person's yes needs, before it is recorded. `Err` is the text of the 409. Nothing is
/// written here. `requested` is the stored request with the card that the person saw.
pub(crate) fn check_yes(
    store: &SqliteWorkflowStore,
    row: &ChangeRow,
    users_admin: bool,
    can_write_drafts: bool,
    requested: &str,
) -> Result<(), String> {
    check_confirm(store, row, users_admin)?;
    if row.is_allow_chore() {
        allow::check_confirm(store, row, can_write_drafts, requested)?;
    }
    Ok(())
}

/// CH-R120 and CH-R121. A rule for another agent has more checks (`allow::check_confirm`).
fn check_confirm(
    store: &SqliteWorkflowStore,
    row: &ChangeRow,
    users_admin: bool,
) -> Result<(), String> {
    match is_chosen(
        store,
        &row.requester_user_id,
        users_admin,
        &row.proposed_by,
    ) {
        Ok(true) => {}
        Ok(false) => {
            return Err(
                "The agent that asked is not your assistant any more, or you can't use it now. Nothing was changed."
                    .to_string(),
            )
        }
        Err(_) => return Err("Your chosen assistant could not be read. Try again.".to_string()),
    }
    if row.is_allow_chore() {
        return Ok(());
    }
    if row.change != "SET_SECRET" {
        return match crate::connectors::state_for(store, &row.requester_user_id, &row.target) {
            Ok(Some(CallerState::Connected)) => Ok(()),
            Ok(_) => Err("Connect the account first.".to_string()),
            Err(_) => Err("The account could not be read. Try again.".to_string()),
        };
    }
    // An admin saves it on their own card (CH-R122).
    if row.for_whom == FOR_EVERYONE && !users_admin {
        return Ok(());
    }
    check_saved(store, row).map(|_| ())
}

/// CH-R131: the same check before an admin's yes on a request for everyone.
pub(crate) fn check_admin(store: &SqliteWorkflowStore, row: &ChangeRow) -> Result<(), String> {
    check_saved(store, row).map(|_| ())
}

/// Whether an admin must finish this chore, by the right the person has now (CH-R122).
pub(crate) fn needs_admin(row: &ChangeRow, users_admin: bool) -> bool {
    row.for_whom == FOR_EVERYONE && !users_admin
}

/// What the agent is told after a yes to a secret or an account (CH-R123): `applied`, or `sent` to the admins.
pub(crate) fn answer(
    store: &SqliteWorkflowStore,
    row: &ChangeRow,
    session_id: &str,
    sent: bool,
) -> Value {
    let mut out = json!({
        "outcome": if sent { "sent" } else { "applied" },
        "change": row.change,
        "target": row.target,
    });
    if row.change != "SET_SECRET" {
        out["note"] = json!("The account is connected. Go on with the task.");
        return out;
    }
    let stand_in = crate::secrets::stand_in(&row.target);
    // The saved type, which the person may have changed. Before it is saved, the proposed one.
    let auth = if sent {
        parse_auth(&row.auth)
    } else {
        check_saved(store, row).ok().and_then(|saved| saved.auth)
    };
    out["website"] = json!(row.website);
    out["standIn"] = json!(stand_in);
    let mut note = if sent {
        "The person agreed, and it was sent to an admin, so nothing is saved yet. Carry on without it, or tell the user.".to_string()
    } else {
        "The secret is saved. Write the stand-in, never a key: VAM puts the key in its place on the way to this website, over https only.".to_string()
    };
    if let Some(auth) = auth {
        out["header"] = json!(auth.plain_line(&stand_in));
        note.push_str(if sent {
            " Once it is saved, send the line in `header`."
        } else {
            " Send the line in `header`."
        });
    }
    use crate::change_proposal::Reach;
    match crate::change_proposal::reach(store, session_id, &row.agent_urn, &row.website) {
        Reach::Yes => {}
        Reach::MayAsk => note.push_str(
            " You can't reach this website yet: ask for it with propose_change, ALLOW_HOST and the website as `target`.",
        ),
        Reach::Refused => {
            note.push_str(" A rule refuses this website for you, so the secret can't be used here.")
        }
        Reach::Unknown => note.push_str(" VAM could not check whether you can reach this website."),
    }
    out["note"] = json!(note);
    out
}

/// CH-R142: the person just connected an account whose connector has an MCP server, so the run
/// must go on in a machine that lists its tools.
pub(crate) fn needs_fresh_machine(store: &SqliteWorkflowStore, request_id: &str) -> bool {
    store
        .get_change_row(request_id)
        .ok()
        .flatten()
        .is_some_and(|row| {
            row.is_chore() && row.change == "CONNECT_CONNECTOR" && row.state == "approved"
                // What can't be read costs a new machine, not the tool.
                && store
                    .connector_entry(&row.target)
                    .map_or(true, |entry| entry.is_some_and(|e| e.def.mcp.is_some()))
        })
}

// ---- records -----------------------------------------------------------------------------------

/// The chores of a run that the person answered, for its receipt (CH-R150).
pub(crate) fn receipt_lines(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Result<Vec<Value>, OrchestratorError> {
    let chores = store.chores_of_run(run_id)?;
    let mut lines: Vec<Value> = chores.iter().filter_map(receipt_line).collect();
    lines.extend(crate::pin_app::receipt_lines(store, run_id)?);
    Ok(lines)
}

fn receipt_line(row: &ChangeRow) -> Option<Value> {
    let result = match (row.state.as_str(), row.routed_to.as_str()) {
        ("approved", _) => "applied",
        ("refused", _) => "refused",
        // The person said yes, and the write failed (CH-R433).
        ("failed", _) => "failed",
        ("pending" | "deciding", "self") => return None,
        ("pending" | "deciding", _) => "sent",
        _ => return None,
    };
    let mut line = Map::new();
    let mut put = |key: &str, value: &str| {
        if !value.is_empty() {
            line.insert(key.to_string(), json!(value));
        }
    };
    put("change", &row.change);
    put("target", &row.target);
    put("website", &row.website);
    put("forWhom", &row.for_whom);
    // While an admin hasn't decided, the one who decided is the person who sent it on.
    put(
        "decidedBy",
        if result == "sent" {
            &row.requester_user_id
        } else {
            &row.decided_by
        },
    );
    put("result", result);
    Some(Value::Object(line))
}

impl SqliteWorkflowStore {
    /// The names of the secrets that `user` was asked for and that nobody finished yet, in any
    /// chat: a card still open, or a request that waits for an admin.
    fn open_secret_chores(&self, user: &str) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        let mut stmt = conn.prepare(
            "SELECT p.target FROM change_proposals p
             WHERE p.requester_user_id = ?1 AND p.proposed_by != '' AND p.change = 'SET_SECRET'
               AND p.state IN ('pending', 'deciding')
               AND (p.routed_to != 'self' OR (
                    NOT EXISTS (SELECT 1 FROM approvals a
                                WHERE a.request_id = p.proposal_id AND a.decision IS NOT NULL)
                    AND NOT EXISTS (SELECT 1 FROM runs r
                                    WHERE r.run_id = p.run_id AND r.state IN
                                      ('SUCCEEDED','FAILED','CANCELLED','TIMED_OUT','EXPIRED','REJECTED'))))",
        )?;
        let rows = stmt.query_map(params![crate::owner::resolved_owner(user)], |r| r.get(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// The names of the secrets that were saved on a card of `user`. Their stand-ins were given
    /// to an agent, so they are refused also after the secret is deleted (CH-R141).
    pub(crate) fn applied_secret_chores(
        &self,
        user: &str,
    ) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT target FROM change_proposals
             WHERE requester_user_id = ?1 AND proposed_by != '' AND change = 'SET_SECRET'
               AND state = 'approved'",
        )?;
        let rows = stmt.query_map(params![crate::owner::resolved_owner(user)], |r| r.get(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
pub(crate) mod tests;
