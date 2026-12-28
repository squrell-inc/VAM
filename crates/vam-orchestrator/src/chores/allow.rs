//! A website or a tool for another agent of the person (CH4).
//!
//! The assistant names one of the person's own agents. After the person's yes, VAM writes one
//! `allow` rule in that agent's draft, with the person's rights. It works after the agent is
//! released, which only a person can do. A rule that someone wrote against the website or the tool
//! is never replaced: only the general rule, which decides when no other rule matches, gives way.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use vam_security::{explain_host, ToolEffect};
use vam_spec::v1::{AgentPermissions, AgentSpec, PermissionDecision, PermissionRule, SkillChannel};

use super::{display_name, unreadable, words_note, Asker, Chore, ONE_WEBSITE};
use crate::catalog_publish::{add_rule_if, is_legacy_permissions_draft, upsert_permission_rule};
use crate::change_proposal::{ChangeRow, Planned, SCOPE_LASTING};
use crate::error::OrchestratorError;
use crate::permissions_view::{draft_tools, DraftTools};
use crate::tool_failure::ToolFailure;
use crate::workflow::SqliteWorkflowStore;

const NOT_FOUND: &str = "propose_change: Agent not found.";
const NOT_THEIRS: &str =
    "propose_change: The person can't change this agent. Ask its owner, or look at its page.";
const NOT_YOURSELF: &str = "propose_change: You can't change your own rules. For a website, ask without `agent`: it is then for this task only.";
const OLDER_RULES: &str = "propose_change: This agent has the older kind of rules. The person must convert them on its page first.";
const ALLOWED_ALREADY: &str = "propose_change: Nothing to ask. The agent's draft allows this already. If it doesn't work yet, the agent must be released.";
const ANOTHER_RULE: &str =
    "propose_change: Another rule decides this. The person can look at it on the agent's page.";
const NO_SUCH_TOOL: &str = "propose_change: This agent has no such tool.";

const GONE: &str = "You can't change this agent any more. Nothing was changed.";
const NO_RIGHT: &str = "This sign-in may not change agents. Nothing was changed.";
const CHANGED: &str = "This agent has changed. Refuse this card and ask again.";
const UNREAD: &str = "This agent could not be read. Try again.";

/// How many ids or names a refusal lists.
const MAX_IDS: usize = 5;
const MAX_NAMES: usize = 10;
/// The shortest word that makes two tool names alike.
const MIN_WORD: usize = 3;
/// The longest title of a card.
const MAX_TITLE: usize = 300;
const MAX_ID_PART: usize = 80;

// ---- the agent -------------------------------------------------------------------------------

/// An agent whose draft belongs to the person.
#[derive(Debug, Clone)]
struct OwnAgent {
    urn: String,
    /// Its name as plain text on one line. It may be empty.
    name: String,
    spec: AgentSpec,
}

fn own_agents(store: &SqliteWorkflowStore, user: &str) -> Result<Vec<OwnAgent>, OrchestratorError> {
    let user = crate::owner::resolved_owner(user);
    Ok(store
        .list_agent_records_visible(user, false)?
        .into_iter()
        .filter(|record| {
            record.channel == SkillChannel::Draft as i32
                && crate::owner::resolved_owner(&record.owner_user_id) == user
        })
        .filter_map(|record| {
            let spec = record.spec?;
            Some(OwnAgent {
                urn: crate::run_context::agent_urn(&spec),
                name: display_name(&spec.display_name),
                spec,
            })
        })
        .collect())
}

fn is_installed(store: &SqliteWorkflowStore, urn: &str) -> Result<bool, OrchestratorError> {
    let conn = store.proposals_conn()?;
    crate::catalog_tier::is_installed_urn(&conn, urn)
}

/// CH-R401 and CH-R402: the agent that `given` names, and all of the person's own agents.
fn find(
    store: &SqliteWorkflowStore,
    asker: &Asker,
    given: Option<&Value>,
) -> Result<(OwnAgent, Vec<OwnAgent>), ToolFailure> {
    let unread = |_| unreadable("the person's agents");
    let id = given.and_then(Value::as_str).unwrap_or("").trim();
    if id == asker.agent_urn {
        return Err(NOT_YOURSELF.into());
    }
    let own = own_agents(store, &asker.user).map_err(unread)?;
    let theirs = |agent: &OwnAgent| {
        if is_installed(store, &agent.urn).map_err(unread)? {
            return Err(ToolFailure::from(NOT_THEIRS));
        }
        Ok((agent.clone(), own.clone()))
    };
    if let Some(agent) = own.iter().find(|agent| agent.urn == id) {
        return theirs(agent);
    }
    let name = display_name(id).to_lowercase();
    if name.is_empty() {
        return Err(NOT_FOUND.into());
    }
    let named: Vec<&OwnAgent> = own
        .iter()
        .filter(|agent| agent.urn != asker.agent_urn && agent.name.to_lowercase() == name)
        .collect();
    match named.as_slice() {
        [one] => return theirs(one),
        [] => {}
        _ => {
            let ids: Vec<&str> = named
                .iter()
                .take(MAX_IDS)
                .map(|agent| agent.urn.as_str())
                .collect();
            return Err(format!(
                "propose_change: More than one agent has this name. Give the id: {}",
                ids.join(", ")
            )
            .into());
        }
    }
    if asker.agent_name.to_lowercase() == name {
        return Err(NOT_YOURSELF.into());
    }
    match store.get_agent_visible(id, &asker.user, asker.users_admin) {
        // Also one that they can see and may not use yet.
        Ok(_) | Err(OrchestratorError::AgentAccessRequired { .. }) => Err(NOT_THEIRS.into()),
        Err(OrchestratorError::NotFound(_)) => Err(NOT_FOUND.into()),
        Err(_) => Err(unreadable("this agent")),
    }
}

/// The last part of an agent's id, which its page shows.
fn id_part(urn: &str) -> String {
    let last = urn.rsplit('/').next().unwrap_or(urn);
    last.chars().take(MAX_ID_PART).collect()
}

/// How the card calls the agent. An id is added when the name alone doesn't say which one it is.
fn called(agent: &OwnAgent, own: &[OwnAgent]) -> String {
    let id = id_part(&agent.urn);
    if agent.name.is_empty() {
        return id;
    }
    let name = agent.name.to_lowercase();
    let shared = own
        .iter()
        .any(|other| other.urn != agent.urn && other.name.to_lowercase() == name);
    if shared {
        format!("{} ({id})", agent.name)
    } else {
        agent.name.clone()
    }
}

// ---- what the rule would change ----------------------------------------------------------------

/// CH-R412: what the draft decides now, against what it would decide with the new rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Judged {
    Changes {
        before: Decides,
        after: Decides,
    },
    AllowedAlready,
    /// A narrower rule decides now, or the new rule would change nothing.
    AnotherRule,
}

/// From the least to the most strict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Decides {
    Allow,
    Ask,
    Refuse,
}

impl From<ToolEffect> for Decides {
    fn from(effect: ToolEffect) -> Self {
        match effect {
            ToolEffect::Allow => Self::Allow,
            ToolEffect::Hitl => Self::Ask,
            ToolEffect::Deny => Self::Refuse,
        }
    }
}

fn judge(before: Decides, general: bool, after: Decides) -> Judged {
    if before == Decides::Allow {
        Judged::AllowedAlready
    } else if general && after < before {
        Judged::Changes { before, after }
    } else {
        Judged::AnotherRule
    }
}

fn allow_rule(target: &str) -> PermissionRule {
    PermissionRule {
        target: target.to_string(),
        decision: PermissionDecision::Allow as i32,
    }
}

fn with_rule(permissions: &AgentPermissions, target: &str) -> AgentPermissions {
    let mut next = permissions.clone();
    upsert_permission_rule(&mut next, allow_rule(target));
    next
}

fn judge_host(permissions: &AgentPermissions, host: &str) -> Result<Judged, OrchestratorError> {
    let explain = |permissions: &AgentPermissions| {
        let explained = explain_host(permissions, host, "agent draft")
            .map_err(|e| OrchestratorError::InvalidContract(e.to_string()))?;
        let decides = if explained.decision.as_str() == "allow" {
            Decides::Allow
        } else {
            Decides::Refuse
        };
        Ok::<_, OrchestratorError>((decides, explained.deciding_rule == "internet:*"))
    };
    let (before, general) = explain(permissions)?;
    let (after, _) = explain(&with_rule(permissions, host))?;
    Ok(judge(before, general, after))
}

/// `None`: the agent has no such tool.
fn judge_tool(
    store: &SqliteWorkflowStore,
    user: &str,
    urn: &str,
    tools: &DraftTools,
    permissions: &AgentPermissions,
    full_name: &str,
) -> Result<Option<Judged>, OrchestratorError> {
    let (Some(now), Some(then)) = (
        tools.stand(permissions, full_name)?,
        tools.stand(&with_rule(permissions, full_name), full_name)?,
    ) else {
        return Ok(None);
    };
    // Two things outside the draft's own rules. A hand-written policy may still refuse the tool, and
    // it isn't read here. The person's "Always deny" counts only while the agent's rule asks, so an
    // `allow` would undo it.
    if !permissions.advanced.is_empty() || always_denied(store, user, urn, full_name)? {
        return Ok(Some(Judged::AnotherRule));
    }
    // `tools:*`, or a default (`tools:* default ask`).
    let general = now.agent_rule.starts_with("tools:*");
    Ok(Some(judge(now.effect.into(), general, then.effect.into())))
}

/// Whether the person chose "Always deny" for this tool in one of their workspaces of the agent.
fn always_denied(
    store: &SqliteWorkflowStore,
    user: &str,
    urn: &str,
    full_name: &str,
) -> Result<bool, OrchestratorError> {
    let choices = store.list_saved_choices(crate::owner::resolved_owner(user), urn)?;
    Ok(choices
        .iter()
        .any(|choice| choice.target == full_name && choice.decision == "deny"))
}

/// The judgement for a stored target, on this very draft. `None`: the tool is gone.
fn judge_stored(
    store: &SqliteWorkflowStore,
    user: &str,
    urn: &str,
    spec: &AgentSpec,
    change: &str,
    target: &str,
) -> Result<Option<Judged>, OrchestratorError> {
    let permissions = spec.permissions.clone().unwrap_or_default();
    if change == "ALLOW_HOST" {
        return judge_host(&permissions, target).map(Some);
    }
    let tools = draft_tools(store, user, urn, spec)?;
    judge_tool(store, user, urn, &tools, &permissions, target)
}

/// CH-R411: the full name of the one tool that `asked` names, by its short or full name.
fn find_tool(tools: &DraftTools, asked: &str) -> Result<String, String> {
    let names = tools.names();
    let full = vam_spec::Target::parse(asked)
        .map(|target| target.to_string())
        .unwrap_or_default();
    if names.iter().any(|(_, target)| *target == full) {
        return Ok(full);
    }
    let short: BTreeSet<&String> = names
        .iter()
        .filter(|(name, target)| name == asked || short_name(target) == asked)
        .map(|(_, target)| target)
        .collect();
    if let (1, Some(one)) = (short.len(), short.first()) {
        return Ok((*one).clone());
    }
    let asked = words(asked);
    let close: Vec<&str> = names
        .iter()
        .map(|(_, target)| target.as_str())
        .filter(|target| !words(target).is_disjoint(&asked))
        .take(MAX_NAMES)
        .collect();
    Err(if close.is_empty() {
        format!("{NO_SUCH_TOOL} Ask the person for its name on the agent's page.")
    } else {
        format!("{NO_SUCH_TOOL} Did you mean: {}", close.join(", "))
    })
}

/// `create_issue` of `mcp:mcp.linear.app/create_issue`.
fn short_name(target: &str) -> &str {
    target.rsplit([':', '/']).next().unwrap_or(target)
}

/// The words of a tool's name, without its kind (`builtin:`), which many tools share.
fn words(name: &str) -> BTreeSet<String> {
    let name = name.split_once(':').map_or(name, |(_, rest)| rest);
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= MIN_WORD)
        .map(str::to_lowercase)
        .collect()
}

// ---- the card ----------------------------------------------------------------------------------

/// The lines that VAM writes: title, risk and effect (CH-R420).
fn lines(change: &str, target: &str, agent: &str, before: Decides, after: Decides) -> Value {
    let (what, risk, effect) = if change == "ALLOW_HOST" {
        (
            "reach",
            "high",
            "In its draft it can't reach this website. After this it can, in every chat and schedule and for everyone who uses the agent, also with keys that are saved for this website. It works after the agent is released.".to_string(),
        )
    } else {
        let now = if before == Decides::Ask {
            "asks first"
        } else {
            "may not use this tool"
        };
        let then = if after == Decides::Ask {
            "asks first"
        } else {
            "uses it without asking"
        };
        (
            "use the tool",
            "medium",
            format!("In its draft it {now}. After this it {then}, in every chat and schedule and for everyone who uses the agent. It works after the agent is released."),
        )
    };
    json!({
        "title": title(what, change, target, agent),
        "risk": risk,
        "effect": effect,
    })
}

/// A very long name of a website is cut here. The card shows it whole as its `target`.
fn title(what: &str, change: &str, target: &str, agent: &str) -> String {
    let target = if change == "ALLOW_HOST" {
        target
    } else {
        short_name(target)
    };
    let title = format!("Allow your agent {agent} to {what} {target}");
    if title.chars().count() <= MAX_TITLE {
        return title;
    }
    let cut: String = title.chars().take(MAX_TITLE - 1).collect();
    format!("{cut}…")
}

/// Checks a website or a tool for another agent, and writes the card. Nothing is stored. The run's
/// limits come after this. Also gives the id of the agent that would change.
pub(crate) fn plan(
    store: &SqliteWorkflowStore,
    session_id: &str,
    asker: &Asker,
    planned: Planned,
    args: &Value,
) -> Result<(Planned, String), ToolFailure> {
    let unread = |_| unreadable("this agent's rules");
    let mut planned = planned;
    let (agent, own) = find(store, asker, args.get(vam_spec::outbox::AGENT_INPUT))?;
    if is_legacy_permissions_draft(&agent.spec) {
        return Err(OLDER_RULES.into());
    }
    let permissions = agent.spec.permissions.clone().unwrap_or_default();
    let judged = if planned.change == "ALLOW_HOST" {
        planned.target = crate::change_proposal::check_task_host(&planned.target)
            .map_err(|_| ToolFailure::from(ONE_WEBSITE))?;
        judge_host(&permissions, &planned.target).map_err(unread)?
    } else {
        let tools = draft_tools(store, &asker.user, &agent.urn, &agent.spec).map_err(unread)?;
        planned.target = find_tool(&tools, &planned.target)?;
        judge_tool(
            store,
            &asker.user,
            &agent.urn,
            &tools,
            &permissions,
            &planned.target,
        )
        .map_err(unread)?
        .ok_or(NO_SUCH_TOOL)?
    };
    let (before, after) = match judged {
        Judged::Changes { before, after } => (before, after),
        Judged::AllowedAlready => return Err(ALLOWED_ALREADY.into()),
        Judged::AnotherRule => return Err(ANOTHER_RULE.into()),
    };
    let name = called(&agent, &own);
    let mut card = lines(&planned.change, &planned.target, &name, before, after);
    card["change"] = json!(planned.change);
    card["target"] = json!(planned.target);
    card["form"] = json!("none");
    let note = words_note(&crate::whose_words::check_session(store, session_id));
    for (key, value) in [
        ("reason", planned.reason.as_str()),
        ("agentName", &asker.agent_name),
        ("wordsNote", note),
    ] {
        if !value.is_empty() {
            card[key] = json!(value);
        }
    }
    planned.card = card;
    planned.scope = SCOPE_LASTING.to_string();
    planned.chore = Some(Chore {
        website: String::new(),
        for_whom: String::new(),
        proposed_by: asker.agent_urn.clone(),
        auth: String::new(),
    });
    Ok((planned, agent.urn))
}

/// The host's lines of the row in the person's list of change requests (CH-R421).
pub(super) fn row_card(row: &ChangeRow) -> Value {
    let agent = id_part(&row.agent_urn);
    let (what, risk) = if row.change == "ALLOW_HOST" {
        ("reach", "high")
    } else {
        ("use the tool", "medium")
    };
    json!({
        "title": title(what, &row.change, &row.target, &agent),
        "effect": "A rule in the agent's draft, for every chat and schedule and for everyone who uses the agent. It works after the agent is released.",
        "risk": risk,
    })
}

// ---- confirming ----------------------------------------------------------------------------------

/// CH-R430, before a yes is recorded: the card is still true. `Err` is the text of the 409.
pub(super) fn check_confirm(
    store: &SqliteWorkflowStore,
    row: &ChangeRow,
    can_write_drafts: bool,
    requested: &str,
) -> Result<(), String> {
    let user = &row.requester_user_id;
    let unread = |_| UNREAD.to_string();
    let own = own_agents(store, user).map_err(unread)?;
    let agent = own.iter().find(|agent| agent.urn == row.agent_urn);
    let Some(agent) = agent.filter(|_| row.agent_urn != row.proposed_by) else {
        return Err(GONE.to_string());
    };
    if is_installed(store, &agent.urn).map_err(unread)? {
        return Err(GONE.to_string());
    }
    if !can_write_drafts {
        return Err(NO_RIGHT.to_string());
    }
    if is_legacy_permissions_draft(&agent.spec) {
        return Err(CHANGED.to_string());
    }
    let judged = judge_stored(
        store,
        user,
        &agent.urn,
        &agent.spec,
        &row.change,
        &row.target,
    )
    .map_err(unread)?;
    let (before, after) = match judged {
        Some(Judged::Changes { before, after }) => (before, after),
        Some(Judged::AllowedAlready) => return Ok(()),
        Some(Judged::AnotherRule) | None => return Err(CHANGED.to_string()),
    };
    let requested: Value = serde_json::from_str(requested).map_err(|_| UNREAD.to_string())?;
    let shown = &requested["data"];
    let now = lines(
        &row.change,
        &row.target,
        &called(agent, &own),
        before,
        after,
    );
    let same = ["title", "risk", "effect"]
        .iter()
        .all(|key| shown[key] == now[key]);
    if same {
        Ok(())
    } else {
        Err(CHANGED.to_string())
    }
}

/// What a yes has led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Saved {
    Written,
    /// The draft allows it by now, so there was nothing to write.
    AllowedAlready,
    /// Nothing was written, and it isn't allowed.
    Failed,
}

/// CH-R431: writes the one rule after a yes, or nothing when the draft allows it already. The draft
/// is judged once more in one step with the write.
pub(crate) fn write(store: &SqliteWorkflowStore, row: &ChangeRow, user: &str) -> Saved {
    let written = add_rule_if(store, &row.agent_urn, user, |spec| {
        match judge_stored(store, user, &row.agent_urn, spec, &row.change, &row.target)? {
            Some(Judged::Changes { .. }) => Ok(Some(allow_rule(&row.target))),
            Some(Judged::AllowedAlready) => Ok(None),
            Some(Judged::AnotherRule) | None => Err(OrchestratorError::Conflict(
                "the agent's draft changed after the person's yes".into(),
            )),
        }
    });
    match written {
        Ok(true) => Saved::Written,
        Ok(false) => Saved::AllowedAlready,
        Err(e) => {
            eprintln!(
                "[orchestrator] a rule for {} was not saved: {e}",
                row.agent_urn
            );
            Saved::Failed
        }
    }
}

/// What the assistant is told after a yes.
pub(crate) fn answer(store: &SqliteWorkflowStore, row: &ChangeRow, saved: Saved) -> Value {
    let name = own_agents(store, &row.requester_user_id)
        .ok()
        .and_then(|own| {
            let agent = own.iter().find(|agent| agent.urn == row.agent_urn)?;
            Some(called(agent, &own))
        })
        .unwrap_or_else(|| id_part(&row.agent_urn));
    let there = match saved {
        Saved::Written => format!("The rule is in the draft of the person's agent {name}."),
        Saved::AllowedAlready => {
            format!("The draft of the person's agent {name} allows this already.")
        }
        Saved::Failed => {
            format!("The rule for the person's agent {name} could not be saved, so nothing was changed. Tell the person, and go on without it.")
        }
    };
    let (outcome, note) = if saved == Saved::Failed {
        ("failed", there)
    } else {
        (
            "applied",
            format!("{there} Nothing works before that agent is released, and only a person can release it: tell them. Go on with your task without it."),
        )
    };
    json!({
        "outcome": outcome,
        "change": row.change,
        "target": row.target,
        "note": note,
    })
}

#[cfg(test)]
#[path = "allow_tests.rs"]
mod tests;
