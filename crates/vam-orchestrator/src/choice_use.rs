//! Using a saved "Always allow" or "Always deny", and the pass for one waiting call.
//!
//! This is a security boundary: a wrong "allow" runs a tool without asking. A saved choice answers
//! only a plain ask, one that comes from the agent's own rule or default and nothing else, in a run
//! whose words were checked. It skips none of the checks that follow the policy, and whatever
//! cannot be told asks. A card offers "Always" under the same conditions. A "this run" choice
//! answers under them too, for one run only. The owner's own draft run uses this-run choices and
//! never "Always" ones.

use rusqlite::{params, Connection, OptionalExtension};
use vam_security::{
    DecisionOutcome, EvaluationRequest, PolicyDecisionPoint, ScopeRule, PLATFORM_ASK_POLICY_ID,
};
use vam_spec::v1::ExecutionLease;

use crate::error::{OrchestratorError, StoredApproval};
use crate::outside_action_confirm::OUTSIDE_ACTION_STEP;
use crate::saved_choices::Decision;
use crate::session::ToolCatalogEntry;
use crate::session_targets::{SessionToolTarget, RELEASED_LOCKED_REASON};
use crate::whose_words::{check_session, choice_workspace, NotCounted, Unchecked, Verdict};
use crate::workflow::SqliteWorkflowStore;

const PAGE_BUTTON_LOCKED_REASON: &str = "a page button asks every time";
const CARD_REFRESH_LOCKED_REASON: &str = "a card refresh asks every time";
const ATTACHED_POLICY_LOCKED_REASON: &str = "an attached policy asks every time";
const QUESTION_LOCKED_REASON: &str = "a question is asked each time";
const PROPOSAL_LOCKED_REASON: &str = "a proposed change is decided each time";
pub(crate) const EVERY_TIME_LOCKED_REASON: &str = "the agent's rule: asks every time";
/// A draft card that is once only with no other reason to show.
pub(crate) const DRAFT_ONCE_ONLY_REASON: &str = "approvals are once only";

/// The kinds of run in which choices may be used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RunKind {
    Released,
    /// The agent owner's own draft run.
    OwnDraft,
}

/// The kind of run the tool's session row says; `None` uses no choice. Another person's draft
/// run, an old-format agent and a skill's, connection's or organization's demand have a reason
/// of their own.
pub(crate) fn run_kind(always_offered: bool, locked_reason: &str) -> Option<RunKind> {
    if locked_reason == RELEASED_LOCKED_REASON {
        Some(RunKind::Released)
    } else if always_offered && locked_reason.is_empty() {
        Some(RunKind::OwnDraft)
    } else {
        None
    }
}

/// What the policy's ask of a call rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    /// Only the agent's own rule or default: a saved choice may answer it.
    Plain,
    AttachedPolicy,
    /// `ask_user`.
    Question,
    /// `propose_change`.
    Proposal,
    /// Everything else: the card's own text or the tool's row says why.
    Other,
}

/// What kind of ask `request` meets. `request` carries no approval. [`Ask::Plain`] only when
/// everything below holds; each condition refuses on its own.
pub(crate) fn ask_kind(
    pdp: &dyn PolicyDecisionPoint,
    row: Option<&SessionToolTarget>,
    entry: &ToolCatalogEntry,
    args: &serde_json::Value,
    request: &EvaluationRequest,
) -> Ask {
    // Outside permissions mode there is no row.
    let Some(row) = row else {
        return Ask::Other;
    };
    if row.target.is_empty() {
        return Ask::Other;
    }
    // Set at session start: a released version or the owner's own draft run, and no organization
    // or source demand.
    if run_kind(row.always_offered, &row.locked_reason).is_none() {
        return Ask::Other;
    }
    let is = |tool: &str| entry.tool_name == tool || entry.entrypoint == tool;
    if is(vam_spec::outbox::ASK_USER_TOOL) {
        return Ask::Question;
    }
    if is(vam_spec::outbox::PROPOSE_CHANGE_TOOL) {
        return Ask::Proposal;
    }
    if is(crate::ask_person::TOOL)
        || is(crate::background::TOOL)
        || is(crate::use_app::TOOL)
        || is(crate::request_reply::REPLY_TOOL)
        || is(crate::request_reply::DECLINE_TOOL)
        // A share is asked each time: no "Always" is offered or read (ME-R317).
        || crate::security::about_you::names_about_you(entry, args)
    {
        return Ask::Other;
    }
    let DecisionOutcome::Deny {
        matching_policies, ..
    } = pdp.evaluate(request)
    else {
        return Ask::Other;
    };
    let mut approved = request.clone();
    approved.context.hitl_approved = Some(true);
    if !pdp.evaluate(&approved).is_allowed() {
        return Ask::Other;
    }
    // Anything but the platform's own ask is an attached policy's.
    if matching_policies != [PLATFORM_ASK_POLICY_ID] {
        return Ask::AttachedPolicy;
    }
    if row.agent_rule != ScopeRule::Ask {
        return Ask::Other;
    }
    if matches!(
        row.source_rule,
        ScopeRule::Ask | ScopeRule::AskEveryTime | ScopeRule::Deny
    ) {
        return Ask::Other;
    }
    if matches!(
        row.org_rule,
        ScopeRule::Ask | ScopeRule::AskEveryTime | ScopeRule::Deny
    ) {
        return Ask::Other;
    }
    // A choice stands in for the agent's rule, so the call must pass if that rule said allow.
    let mut if_allowed = row.clone();
    if_allowed.agent_rule = ScopeRule::Allow;
    let mut what_if = request.clone();
    what_if.entities = vec![if_allowed.entity()];
    if !pdp.evaluate(&what_if).is_allowed() {
        return Ask::AttachedPolicy;
    }
    Ask::Plain
}

/// A saved choice that may answer this call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Chosen {
    pub decision: Decision,
    pub id: String,
}

/// An earlier session grant does not answer the call: the choices could not be read, or they are
/// paused or their run could not be checked while a saved "Always deny" may stand.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unread;

/// The saved or this-run choice that answers this call, if one may. A saved one is decided
/// first. `Ok(None)` means the call is decided as if there were no choices, which for a plain ask
/// with no grant is a card. Takes the store's connection.
pub(crate) fn consult(
    store: &SqliteWorkflowStore,
    session_id: &str,
    lease: Option<&ExecutionLease>,
    row: Option<&SessionToolTarget>,
    ask: Ask,
) -> Result<Option<Chosen>, Unread> {
    let (Ask::Plain, Some(row), Some(lease)) = (ask, row, lease) else {
        return Ok(None);
    };
    let Some(kind) = run_kind(row.always_offered, &row.locked_reason) else {
        return Ok(None);
    };
    // A call with no attempt could not be asked about either. A page button's call is not judged
    // by the run it sits in.
    if crate::security::lease_attempt_key(Some(lease)).is_none()
        || lease.step_id == OUTSIDE_ACTION_STEP
    {
        return Ok(None);
    }
    let clear = match check_session(store, session_id) {
        Verdict::Clear(clear) => clear,
        // Choices are not used here, but an earlier "Allow once" does not answer past a saved
        // "Always deny": the person is asked. Draft runs never read one.
        Verdict::Paused(_) | Verdict::CouldNotCheck(_) => {
            return if kind == RunKind::Released
                && deny_may_stand(store, session_id, &row.target, None)
            {
                Err(Unread)
            } else {
                Ok(None)
            };
        }
        Verdict::NotCounted(_) => return Ok(None),
    };
    match choice_workspace(store, clear.run_id()) {
        Ok(Some(home)) if home == clear.workspace() => {}
        Ok(_) => return Ok(None),
        Err(_) => return Err(Unread),
    }
    let unread = |err: OrchestratorError| {
        tracing::warn!(session_id, "tool choice not read, so the call asks: {err}");
        Unread
    };
    let chosen = |(decision, id)| Chosen { decision, id };
    if kind == RunKind::Released {
        if let Some(saved) = store.saved_choice(&clear, &row.target).map_err(unread)? {
            return Ok(Some(chosen(saved)));
        }
    }
    // The choice of the session's own run. A lease that names another run may only ask.
    if lease.run_id.as_ref().map(|run| run.urn.as_str()) != Some(clear.run_id()) {
        return Ok(None);
    }
    let run = store.run_choice(&clear, &row.target).map_err(unread)?;
    Ok(run.map(chosen))
}

/// What a saved "Always deny" says of an app call (FA-R121).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AppChoice {
    /// No deny stands.
    NoDeny,
    /// This one refuses the call.
    Denied(Chosen),
    /// A deny may stand and can't be used now: own settings decide.
    OwnSettings,
}

/// A saved "Always deny" is read for every app call, not only where the agent's rule asks. A
/// saved allow is not used up. `row` is the tool's row as own settings have it.
pub(crate) fn app_call_choice(
    store: &SqliteWorkflowStore,
    session_id: &str,
    lease: Option<&ExecutionLease>,
    row: &SessionToolTarget,
) -> AppChoice {
    match consult(store, session_id, lease, Some(row), Ask::Plain) {
        Ok(Some(chosen)) if chosen.decision == Decision::Deny => AppChoice::Denied(chosen),
        // Also "no answer" when choices don't count here, where a deny may still stand.
        Ok(_) if !deny_may_stand(store, session_id, &row.target, None) => AppChoice::NoDeny,
        _ => AppChoice::OwnSettings,
    }
}

/// Whether a saved "Always deny" of `target`, other than the choice `made_over`, may stand for
/// the session's run. It reads a choice with no proof of whose words drive the run, so it only
/// says yes or no, and a yes only ever makes a call stricter. What cannot be read is a yes.
fn deny_may_stand(
    store: &SqliteWorkflowStore,
    session_id: &str,
    target: &str,
    made_over: Option<&str>,
) -> bool {
    let run_id = store.find_run_id_for_session(session_id).ok().flatten();
    let workspace = run_id.map(|run_id| choice_workspace(store, &run_id));
    let Ok(connection) = store.connection.lock() else {
        return true;
    };
    let found = match workspace {
        // The run has no workspace that could hold a choice.
        Some(Ok(None)) => return false,
        Some(Ok(Some(workspace))) => connection.query_row(
            "SELECT 1 FROM tool_choices WHERE space_id = ?1 AND run_id = '' AND target = ?2 \
             AND decision IS NOT 'allow' AND choice_id IS NOT ?3",
            params![workspace, target, made_over],
            |_| Ok(()),
        ),
        // Which workspace cannot be told: a deny of the target in any of them may be its own.
        _ => connection.query_row(
            "SELECT 1 FROM tool_choices WHERE run_id = '' AND target = ?1 \
             AND decision IS NOT 'allow' AND choice_id IS NOT ?2 LIMIT 1",
            params![target, made_over],
            |_| Ok(()),
        ),
    };
    !matches!(found.optional(), Ok(None))
}

/// Whether a saved "Always deny" came after an answer that is used later than the call's own
/// decision: `made_over` is the pass's choice, `None` for a session grant. A deny answers only an
/// ask, and draft runs use no choices.
pub(crate) fn denied_since(
    store: &SqliteWorkflowStore,
    session_id: &str,
    row: Option<&SessionToolTarget>,
    made_over: Option<&str>,
) -> bool {
    row.is_some_and(|row| {
        row.locked_reason == RELEASED_LOCKED_REASON
            && row.agent_rule == ScopeRule::Ask
            && deny_may_stand(store, session_id, &row.target, made_over)
    })
}

/// What the agent is told when a saved "Always deny" refuses its call.
pub(crate) fn saved_deny_text() -> String {
    crate::denials::host_text(crate::denials::Text::SavedDeny, "", "")
}

/// Whether a run that is clear has nowhere to keep a choice for a card of `run_id`: a press
/// must save it in the workspace that the run reads choices from.
pub(crate) fn has_no_choice_workspace(
    store: &SqliteWorkflowStore,
    whose: &Verdict,
    run_id: &str,
) -> bool {
    match whose {
        Verdict::Clear(clear) => [clear.run_id(), run_id].into_iter().any(|run| {
            !matches!(choice_workspace(store, run), Ok(Some(home)) if home == clear.workspace())
        }),
        _ => false,
    }
}

/// Whether the card of an ask offers "Always". Each condition refuses on its own. The caller
/// asks only for a card that still has the released text.
pub(crate) fn offers_always(ask: Ask, step_id: &str, whose: &Verdict, no_workspace: bool) -> bool {
    // Only the agent's own rule or default asks.
    if ask != Ask::Plain {
        return false;
    }
    // A page button's call is not judged by the run it sits in.
    if step_id == OUTSIDE_ACTION_STEP {
        return false;
    }
    // The words driving the run are the owner's.
    if !matches!(whose, Verdict::Clear(_)) {
        return false;
    }
    // There is somewhere the owner can list and reset the choice.
    !no_workspace
}

/// Whether the tool's session row says `askEveryTime`: then no earlier approval answers a call.
/// A row that cannot be read is yes, no row is no. Takes the store's connection.
pub(crate) fn every_time(store: &SqliteWorkflowStore, session_id: &str, tool_name: &str) -> bool {
    match crate::session_targets::target_for(store, session_id, tool_name) {
        Ok(row) => row.is_some_and(|row| row.agent_rule == ScopeRule::AskEveryTime),
        Err(err) => {
            tracing::warn!(session_id, "tool row not read, so the call asks: {err}");
            true
        }
    }
}

/// The reason on the once-only card of an ask-every-time tool: whose words first, then what a
/// safety check, a skill, a connection or a policy says, then the agent's rule.
pub(crate) fn every_time_reason<'a>(
    ask: Ask,
    step_id: &str,
    whose: &Verdict,
    row_reason: &'a str,
) -> &'a str {
    if let Some(reason) = one_call_reason(step_id, whose).or_else(|| whose.card_reason()) {
        return reason;
    }
    if ask == Ask::AttachedPolicy {
        return ATTACHED_POLICY_LOCKED_REASON;
    }
    if !row_reason.is_empty() && row_reason != RELEASED_LOCKED_REASON {
        return row_reason;
    }
    EVERY_TIME_LOCKED_REASON
}

/// The reason of a call that is judged on its own, apart from the run it sits in.
fn one_call_reason(step_id: &str, whose: &Verdict) -> Option<&'static str> {
    if step_id == OUTSIDE_ACTION_STEP
        || matches!(whose, Verdict::NotCounted(NotCounted::PageButtonRun))
    {
        return Some(PAGE_BUTTON_LOCKED_REASON);
    }
    matches!(
        whose,
        Verdict::NotCounted(NotCounted::CardRefresh | NotCounted::StoredCall)
    )
    .then_some(CARD_REFRESH_LOCKED_REASON)
}

/// Why a released card asks every time; `None` keeps the released text. A lasting cause is said
/// before the chat's.
pub(crate) fn locked_reason(
    ask: Ask,
    step_id: &str,
    whose: &Verdict,
    no_workspace: bool,
) -> Option<&'static str> {
    if let Some(reason) = one_call_reason(step_id, whose) {
        return Some(reason);
    }
    match ask {
        Ask::AttachedPolicy => Some(ATTACHED_POLICY_LOCKED_REASON),
        Ask::Question => Some(QUESTION_LOCKED_REASON),
        Ask::Proposal => Some(PROPOSAL_LOCKED_REASON),
        Ask::Other => whose.card_reason(),
        Ask::Plain => whose.card_reason().or_else(|| {
            no_workspace
                .then(|| Verdict::CouldNotCheck(Unchecked::Workspace).card_reason())
                .flatten()
        }),
    }
}

/// What an approval of one call leaves behind.
///
/// Where the workspace holds a choice for the tool, allow or deny, saved or for this run, the
/// approval is a pass for that one call: a lasting grant would outlive a reset or the pause of a
/// this-run choice, and would let the same call run again after "Always deny". An ask-every-time
/// tool only ever gets a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Grant {
    /// The session grant: the same call runs again in this session.
    Session,
    /// A pass, whatever the choices say: the tool asks every time, or where they are could not
    /// be told.
    Once,
    /// A pass if the workspace holds a choice for the target: this run's, and, unless the run is a
    /// draft's, a saved one.
    IfChosen {
        workspace: String,
        target: String,
        run_id: String,
        saved_count: bool,
    },
}

impl Grant {
    /// Takes the store's connection: do not hold it.
    pub(crate) fn of(store: &SqliteWorkflowStore, approval: &StoredApproval) -> Self {
        // Before anything that can answer `Session`.
        if every_time(store, &approval.session_id, &approval.tool_name) {
            return Self::Once;
        }
        if approval.target.is_empty() {
            return Self::Session;
        }
        // Draft runs never use saved choices. An agent that does not load counts them.
        let draft = crate::policy_legacy::load_session_agent(store, &approval.session_id, None)
            .is_ok_and(|session| session.draft_run);
        match choice_workspace(store, &approval.run_id) {
            Ok(Some(workspace)) => Self::IfChosen {
                workspace,
                target: approval.target.clone(),
                run_id: approval.run_id.clone(),
                saved_count: !draft,
            },
            Ok(None) => Self::Session,
            Err(_) => Self::Once,
        }
    }

    /// The `hitl_grants.pass_over` value, read in the deciding transaction: `None` for a session
    /// grant, else the choice in force (`""` when it is not known, which overrides none).
    pub(crate) fn pass_over(&self, connection: &Connection) -> Option<String> {
        match self {
            Self::Session => None,
            Self::Once => Some(String::new()),
            Self::IfChosen {
                workspace,
                target,
                run_id,
                saved_count,
            } => connection
                // The saved choice comes first: a pass made over anything else would not get
                // past a saved "Always deny".
                .query_row(
                    "SELECT choice_id FROM tool_choices WHERE space_id = ?1 AND target = ?2 \
                     AND ((?3 AND run_id = '') OR (run_id = ?4 AND run_id <> '')) \
                     ORDER BY run_id = '' DESC LIMIT 1",
                    params![workspace, target, saved_count, run_id],
                    |row| row.get(0),
                )
                .optional()
                .unwrap_or_else(|_| Some(String::new())),
        }
    }
}

/// An "Always deny" that keeps the choice already saved is newer than any unused pass made over
/// it, so those passes no longer override it.
pub(crate) fn revoke_passes(
    connection: &Connection,
    choice_id: &str,
) -> Result<(), OrchestratorError> {
    connection.execute(
        "UPDATE hitl_grants SET pass_over = '' WHERE pass_over = ?1",
        params![choice_id],
    )?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
