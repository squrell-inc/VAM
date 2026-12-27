//! `request_reply` and `request_decline`: the recipient's assistant answers, or declines, the
//! request a thread was opened for (ask-colleague AC2, AC-R43 to AC-R47).
//!
//! Each tool is offered only to an agent with a tools rule of exactly `ask` on
//! `builtin:request_reply` / `builtin:request_decline`. Neither takes a request id: the host finds
//! the request from the thread the run is in, and decides who may answer from the leased run and
//! its own rows, never from the arguments.
//!
//! Order of the checks, the same before the card and again after Allow (a refusal stores nothing
//! and shows no card): the run's thread is a request thread of the run's owner
//! (`not_a_request_thread`), not an App's run (`request_from_app`), a run the person started
//! herself (`request_not_from_person`), the request still `open` (`request_closed`), then the
//! length of the text or reason (`request_invalid`).
//!
//! The end is one step: [`crate::requests::end_request`] moves the request, clears her
//! `request.received` and records the asker's notification in one transaction. The tool answers
//! only after that commit.

use prost_types::value::Kind;
use prost_types::Struct;
use vam_spec::v1::Person;

use crate::delegation::{neutralise, request_digest};
use crate::requests::{End, Ended, RequestRow};
use crate::session::ToolCatalogEntry;
use crate::tool_failure::ToolFailure;
use crate::workflow::SqliteWorkflowStore;

/// The two host tools' names.
pub const REPLY_TOOL: &str = "request_reply";
pub const DECLINE_TOOL: &str = "request_decline";
/// The permission targets that opt an agent in (each an exact `ask` rule of its own).
pub const REPLY_TARGET: &str = "builtin:request_reply";
pub const DECLINE_TARGET: &str = "builtin:request_decline";
/// `text` is 1 to 8 KiB in bytes (AC-R45).
pub const MAX_TEXT_BYTES: usize = 8192;
/// `reason` is at most 500 characters (AC-R45).
pub const MAX_REASON_CHARS: usize = 500;
/// What the decline card shows when no reason was given.
pub const NO_REASON: &str = "No reason given";

/// `locked_reason` of both cards: decided each time and never remembered.
pub const LOCKED_REASON: &str = "an answer to a colleague is approved each time";

/// Which of the two tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Reply,
    Decline,
}

impl Tool {
    /// The tool for a host tool name, `None` for any other.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            REPLY_TOOL => Some(Tool::Reply),
            DECLINE_TOOL => Some(Tool::Decline),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::Reply => REPLY_TOOL,
            Tool::Decline => DECLINE_TOOL,
        }
    }

    pub fn target(self) -> &'static str {
        match self {
            Tool::Reply => REPLY_TARGET,
            Tool::Decline => DECLINE_TARGET,
        }
    }
}

/// True for either tool's name.
pub fn is_reply_tool(name: &str) -> bool {
    Tool::from_name(name).is_some()
}

/// Whether a tools rule names exactly `target` with `decision`. Asking for `ask` also finds
/// `askEveryTime`.
fn has_rule(
    permissions: Option<&vam_spec::v1::AgentPermissions>,
    target: &str,
    decision: vam_spec::v1::PermissionDecision,
) -> bool {
    let Ok(want) = vam_spec::permissions::Target::parse(target) else {
        return false;
    };
    use vam_spec::v1::PermissionDecision;
    let matches = |found: i32| {
        found == decision as i32
            || (decision == PermissionDecision::Ask
                && found == PermissionDecision::AskEveryTime as i32)
    };
    permissions
        .and_then(|p| p.tools.as_ref())
        .is_some_and(|tools| {
            tools.rules.iter().any(|rule| {
                matches(rule.decision)
                    && vam_spec::permissions::Target::parse(&rule.target).is_ok_and(|t| t == want)
            })
        })
}

/// True when the agent has a tools rule naming exactly `builtin:request_reply` with `ask`. An
/// `allow`, a default or a wildcard never offers it.
pub fn offers_reply(permissions: Option<&vam_spec::v1::AgentPermissions>) -> bool {
    has_rule(
        permissions,
        REPLY_TARGET,
        vam_spec::v1::PermissionDecision::Ask,
    )
}

/// True when the agent has a tools rule naming exactly `builtin:request_decline` with `ask`
/// (on its own rule: one tool's rule never offers the other).
pub fn offers_decline(permissions: Option<&vam_spec::v1::AgentPermissions>) -> bool {
    has_rule(
        permissions,
        DECLINE_TARGET,
        vam_spec::v1::PermissionDecision::Ask,
    )
}

/// [`offers_reply`] or [`offers_decline`] for `tool`.
pub fn offers(tool: Tool, permissions: Option<&vam_spec::v1::AgentPermissions>) -> bool {
    match tool {
        Tool::Reply => offers_reply(permissions),
        Tool::Decline => offers_decline(permissions),
    }
}

/// The target of the first reply tool a tools rule gives `allow`: refused on release (AC-R44),
/// since an allow could never skip the card and would only mislead.
pub fn allow_rule_target(
    permissions: Option<&vam_spec::v1::AgentPermissions>,
) -> Option<&'static str> {
    [REPLY_TARGET, DECLINE_TARGET]
        .into_iter()
        .find(|target| has_rule(permissions, target, vam_spec::v1::PermissionDecision::Allow))
}

/// Host-side lookup for a session: the agent the run is pinned to, never the tool args.
pub fn session_opted_in(
    store: &SqliteWorkflowStore,
    session_id: &str,
    tool: Tool,
) -> Result<bool, ToolFailure> {
    Ok(crate::tool_failure::session_agent(store, session_id)?
        .is_some_and(|a| offers(tool, a.permissions.as_ref())))
}

/// The version a run in a request thread starts on, when it is not the Space's pin (AC-R303):
/// the thread holds an `open` request to `owner`, the pinned version is a release with no `ask`
/// rule on `builtin:request_reply`, and the latest release of the same agent has one. `None`
/// keeps the pin (AC-R304). Only the run's own spec moves; the Space row does not (AC-R305).
pub(crate) fn request_thread_version(
    store: &SqliteWorkflowStore,
    owner: &str,
    thread: &crate::spaces::ThreadRow,
    urn: &str,
    pinned: &vam_spec::v1::Version,
    include_foreign_drafts: bool,
) -> Option<vam_spec::v1::Version> {
    let request_id = thread
        .origin_request_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())?;
    let request = {
        let c = store.connection.lock().ok()?;
        crate::requests::get_request_on(&c, request_id).ok()??
    };
    if request.state != "open"
        || request.to_user_id != owner
        || request.to_space_id != thread.space_id
        || request.to_thread_id != thread.thread_id
    {
        return None;
    }
    if !pinned.prerelease.is_empty() {
        return None;
    }
    let at = |version: &vam_spec::v1::Version| {
        store
            .get_agent_at_version_visible(urn, version, owner, include_foreign_drafts)
            .ok()
            .is_some_and(|agent| offers_reply(agent.permissions.as_ref()))
    };
    if at(pinned) {
        return None;
    }
    let latest = store.latest_released_agent_version(urn).ok()??;
    let pin = vam_storage::WorkspaceAgentVersion::from_spec(pinned);
    // Only forward: a release older than the pin is never taken (a withdrawn pin stays refused).
    if !crate::space_upgrade::is_newer(&latest, &pin) {
        return None;
    }
    let latest = latest.to_spec();
    at(&latest).then_some(latest)
}

/// True when a run in a request thread names a released version newer than the Space's pin: a
/// message queued to a lifted run carries that version. It goes back to the pin before the pin
/// check, so the queued start never fails on it, and is lifted again only while AC-R303 holds.
pub(crate) fn carries_a_lift(
    bound: Option<&vam_storage::WorkspaceAgentVersion>,
    requested: Option<&vam_spec::v1::Version>,
) -> bool {
    match (bound, requested) {
        (Some(bound), Some(v)) => {
            let v = vam_storage::WorkspaceAgentVersion::from_spec(v);
            !v.is_draft() && crate::space_upgrade::is_newer(&v, bound)
        }
        _ => false,
    }
}

/// Catalog entry: a host tool that ends another person's request (PA-R202 shape).
pub fn catalog_entry(tool: Tool) -> ToolCatalogEntry {
    ToolCatalogEntry {
        tool_name: tool.name().to_string(),
        command: "host".to_string(),
        entrypoint: tool.name().to_string(),
        digest: vam_spec::validation::host_tool_digest(tool.name()),
        side_effect: vam_spec::v1::SideEffectClass::MutableExternal as i32,
        skill_name: String::new(),
        approval_required: false,
        brings_outside_words: false,
    }
}

// ---------------------------------------------------------------------------------------------
// The checks
// ---------------------------------------------------------------------------------------------

/// `<code>: <advice>`, the typed tool error shape.
fn refuse(code: &str, advice: impl std::fmt::Display) -> String {
    format!("{code}: {advice}")
}

/// A run, or its place, that could not be read: the call fails closed.
fn unchecked(what: &str) -> ToolFailure {
    ToolFailure::Fault(refuse(
        "request_unchecked",
        format!("{what} could not be checked, so nothing was answered"),
    ))
}

fn not_a_request_thread() -> String {
    refuse(
        "not_a_request_thread",
        "this tool works only in the thread of a colleague's request, in your own task; \
         nothing was answered",
    )
}

fn closed() -> String {
    refuse(
        "request_closed",
        "this request has already been answered, declined or closed; the first end stands",
    )
}

/// What the checks resolved. Holds no rows of its own.
#[derive(Debug, Clone)]
pub struct Checked {
    pub tool: Tool,
    pub run_id: String,
    /// The request, as stored when it was checked.
    pub request: RequestRow,
    /// The colleague who asked: the person the card names.
    pub asker: Person,
    /// What the person approves: the text of a reply, or the reason of a decline (`None` for a
    /// decline with no reason).
    pub body: Option<String>,
    /// The same call again: this run already ended this request with this exact text or reason.
    /// It passes with no card and answers what it answered the first time.
    pub replay: bool,
}

impl Checked {
    /// The end this call would write.
    pub fn end(&self) -> End {
        match self.tool {
            Tool::Reply => End::Replied {
                text: self.body.clone().unwrap_or_default(),
                run: self.run_id.clone(),
            },
            Tool::Decline => End::Declined {
                reason: self.body.clone(),
                run: self.run_id.clone(),
            },
        }
    }
}

/// A string argument: `None` when absent or null, an error when it is another type.
fn string_arg(args: &Struct, key: &str) -> Result<Option<String>, ToolFailure> {
    match args.fields.get(key).and_then(|v| v.kind.as_ref()) {
        None | Some(Kind::NullValue(_)) => Ok(None),
        Some(Kind::StringValue(text)) => Ok(Some(text.clone())),
        Some(_) => Err(refuse("request_invalid", format!("{key} must be a string")).into()),
    }
}

/// What the person would approve, from the arguments: a reply's `text`, a decline's `reason`
/// (blank is none). `Err` is the typed refusal for a missing, wrong-typed or over-long value.
fn body_of(tool: Tool, args: &Struct) -> Result<Option<String>, ToolFailure> {
    match tool {
        Tool::Reply => {
            let text = string_arg(args, "text")?.unwrap_or_default();
            if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
                return Err(refuse(
                    "request_invalid",
                    format!("text must be 1 to {MAX_TEXT_BYTES} bytes"),
                )
                .into());
            }
            Ok(Some(text))
        }
        Tool::Decline => {
            let reason = string_arg(args, "reason")?.filter(|r| !r.trim().is_empty());
            if reason
                .as_deref()
                .is_some_and(|r| r.chars().count() > MAX_REASON_CHARS)
            {
                return Err(refuse(
                    "request_invalid",
                    format!("reason must be at most {MAX_REASON_CHARS} characters"),
                )
                .into());
            }
            Ok(reason)
        }
    }
}

/// Whether the stored end is this very call again: this run, this end kind and the same text
/// or reason.
fn is_replay(request: &RequestRow, tool: Tool, run_id: &str, args: &Struct) -> bool {
    if request.replied_run_id.as_deref() != Some(run_id) {
        return false;
    }
    match tool {
        Tool::Reply => {
            request.state == crate::requests::STATE_REPLIED
                && string_arg(args, "text").ok().flatten().is_some_and(|text| {
                    request.reply_digest.as_deref() == Some(request_digest(&text).as_str())
                })
        }
        Tool::Decline => {
            request.state == crate::requests::STATE_DECLINED
                && string_arg(args, "reason")
                    .ok()
                    .map(|r| r.filter(|r| !r.trim().is_empty()))
                    .is_some_and(|reason| reason == request.reason)
        }
    }
}

/// Every refusal of the two tools, in the approved order (see the module doc). It only reads: a
/// refusal records nothing and shows no card. It runs before the card and again after Allow. The
/// request, her and the run's place come from the leased run and the host's rows, never from
/// `args`.
pub fn check(
    store: &SqliteWorkflowStore,
    run_id: &str,
    tool: Tool,
    args: &Struct,
) -> Result<Checked, ToolFailure> {
    if run_id.trim().is_empty() {
        return Err(unchecked("the run"));
    }
    // 1. The run's thread is the thread of a request, and the run's owner is its recipient.
    let owner = store
        .run_owner_user_id(run_id)
        .ok()
        .filter(|o| !o.trim().is_empty())
        .ok_or_else(|| unchecked("the run's owner"))?;
    let owner = crate::owner::resolved_owner(&owner).to_string();
    let (spec_json, _, _) = store
        .get_run_spec_context(run_id)
        .map_err(|_| unchecked("the run's thread"))?;
    let run_spec = spec_json.ok_or_else(not_a_request_thread)?;
    let run_spec: vam_spec::v1::RunSpec =
        vam_spec::encoding::json_to_proto("vam.v1.RunSpec", &run_spec)
            .map_err(|_| unchecked("the run's thread"))?;
    let (space_id, thread_id) = (run_spec.space_id.trim(), run_spec.thread_id.trim());
    if space_id.is_empty() || thread_id.is_empty() {
        return Err(not_a_request_thread().into());
    }
    let thread = match store.get_thread(&owner, space_id, thread_id) {
        Ok(thread) => thread,
        Err(crate::error::OrchestratorError::NotFound(_)) => {
            return Err(not_a_request_thread().into())
        }
        Err(_) => return Err(unchecked("the run's thread")),
    };
    let Some(request_id) = thread
        .origin_request_id
        .clone()
        .filter(|id| !id.trim().is_empty())
    else {
        return Err(not_a_request_thread().into());
    };
    let (request, asker) = {
        let c = store
            .connection
            .lock()
            .map_err(|_| unchecked("the store"))?;
        let request = match crate::requests::get_request_on(&c, &request_id) {
            Ok(Some(request)) => request,
            Ok(None) => return Err(not_a_request_thread().into()),
            Err(_) => return Err(unchecked("the request")),
        };
        let asker = crate::users::person_on(&c, &request.from_user_id);
        (request, asker)
    };
    // The thread row must point at a request that really sits in this Space and thread and is
    // hers: a row cannot hand her somebody else's request.
    if request.to_user_id != owner
        || request.to_space_id != space_id
        || request.to_thread_id != thread_id
    {
        return Err(not_a_request_thread().into());
    }

    // 2. App run: a shared App's run, or a run whose stored caller is an App key.
    let from_app = || {
        refuse(
            "request_from_app",
            "an App's run cannot answer a colleague's request; only the person's own task can",
        )
    };
    match store.run_shared_app_id(run_id) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(from_app().into()),
        Err(_) => return Err(unchecked("the run")),
    }
    let stored_caller = store
        .run_caller(run_id)
        .ok()
        .flatten()
        .ok_or_else(|| unchecked("the person who started the run"))?;
    // The caller as it is now: a revoked key or a deactivated user answers nothing.
    let live_caller = stored_caller.to_caller(store).map_err(|e| {
        ToolFailure::from(e).map(|e| {
            refuse(
                "request_unchecked",
                format!(
                    "the person who started this run could not be checked ({e}), so nothing was \
                 answered"
                ),
            )
        })
    })?;
    if crate::owner::resolved_owner(&live_caller.owner_user_id) != owner {
        return Err(unchecked("the person who started the run"));
    }
    if live_caller.app_id.is_some() {
        return Err(from_app().into());
    }

    // 3. Run source: only a run she started herself. A child, a report, a schedule or any other
    // trigger is refused (decision Q1).
    match store.run_source(run_id) {
        Ok(None) => {}
        Ok(Some(_)) => {
            return Err(refuse(
                "request_not_from_person",
                "only a task the person started in person may answer a colleague's request",
            )
            .into())
        }
        Err(_) => return Err(unchecked("the run")),
    }

    let asker = asker.ok_or_else(|| unchecked("the colleague who asked"))?;

    // 4. The request is still open. The same run saying the same thing again is a replay: it
    // answers what it answered, and changes nothing.
    if request.state != crate::requests::STATE_OPEN {
        if is_replay(&request, tool, run_id, args) {
            return Ok(Checked {
                tool,
                run_id: run_id.to_string(),
                body: match tool {
                    Tool::Reply => request.reply.clone(),
                    Tool::Decline => request.reason.clone(),
                },
                request,
                asker,
                replay: true,
            });
        }
        return Err(closed().into());
    }

    // 5. The text or reason.
    let body = body_of(tool, args)?;
    Ok(Checked {
        tool,
        run_id: run_id.to_string(),
        request,
        asker,
        body,
        replay: false,
    })
}

// ---------------------------------------------------------------------------------------------
// The card she approves
// ---------------------------------------------------------------------------------------------

/// The approval card's message: "Reply to {label} (@{username})" and the exact text, or "Decline
/// the request from {label} (@{username})" and the reason or "No reason given". Names and text
/// neutralised (no tag can close or forge a VAM fence).
pub fn approval_message(tool: Tool, asker: &Person, body: Option<&str>) -> String {
    let who = format!(
        "{} (@{})",
        neutralise(&asker.label),
        neutralise(&asker.username)
    );
    match tool {
        Tool::Reply => format!("Reply to {who}\n\n{}", neutralise(body.unwrap_or_default())),
        Tool::Decline => format!(
            "Decline the request from {who}\n\n{}",
            body.map(neutralise)
                .unwrap_or_else(|| NO_REASON.to_string())
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// Ending the request
// ---------------------------------------------------------------------------------------------

/// What the tool answers once the end is stored.
fn answer(request_id: &str, state: &str) -> String {
    serde_json::json!({ "requestId": request_id, "state": state }).to_string()
}

/// Answer for a call after the approval. `Err` is the text of a typed tool error. The checks run
/// again here, whatever the card showed. On a pass the end is one transaction and the answer
/// follows only the commit; a replay answers the same; a request that ended meanwhile is
/// `request_closed` with none of the writes.
pub fn run(
    store: &SqliteWorkflowStore,
    run_id: &str,
    tool: Tool,
    args: &Struct,
) -> Result<String, ToolFailure> {
    let checked = check(store, run_id, tool, args)?;
    if checked.replay {
        return Ok(answer(&checked.request.request_id, &checked.request.state));
    }
    // The end holds only while the thread it was checked in still holds the request.
    match crate::requests::end_request_in(
        store,
        &checked.request.request_id,
        checked.end(),
        Some(&checked.request.to_thread_id),
    ) {
        Ok(Ended::Now(row)) => Ok(answer(&row.request_id, &row.state)),
        Ok(Ended::Already(_)) => Err(closed().into()),
        Err(_) => Err(unchecked("the store")),
    }
}

/// Fixtures shared by this module's tests and the PEP tests in `security.rs`.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use rusqlite::params;

    pub const ADA_RUN: &str = "run-ada";

    pub fn args(tool: Tool, body: &str) -> Struct {
        let key = match tool {
            Tool::Reply => "text",
            Tool::Decline => "reason",
        };
        let mut out = Struct::default();
        out.fields.insert(
            key.to_string(),
            prost_types::Value {
                kind: Some(Kind::StringValue(body.to_string())),
            },
        );
        out
    }

    /// Gives `run_id` (owned by `owner`) the place of a thread: a session caller for `owner` and
    /// the run spec's Space and thread.
    pub fn place_run(
        store: &SqliteWorkflowStore,
        run_id: &str,
        owner: &str,
        space_id: &str,
        thread_id: &str,
    ) {
        let existing: Option<String> = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT spec_json FROM runs WHERE run_id = ?1",
                [run_id],
                |r| r.get(0),
            )
            .unwrap();
        let mut run_spec = existing
            .and_then(|j| {
                vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &j)
                    .ok()
            })
            .unwrap_or_default();
        run_spec.space_id = space_id.to_string();
        run_spec.thread_id = thread_id.to_string();
        let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &run_spec).unwrap();
        let caller = crate::inbox::QueuedCaller {
            key_id: String::new(),
            name: String::new(),
            principal: owner.to_string(),
            scopes: Vec::new(),
            owner_user_id: owner.to_string(),
            role: "member".to_string(),
            session_token: true,
            source: None,
            credential_id: None,
            not_after: None,
        };
        let c = store.connection.lock().unwrap();
        c.execute(
            "UPDATE runs SET spec_json = ?2 WHERE run_id = ?1",
            params![run_id, json],
        )
        .unwrap();
        c.execute(
            "INSERT OR REPLACE INTO run_requests (run_id, requested_by_user_id, surface, \
             created_at, caller_json) VALUES (?1, ?2, 'api', 1, ?3)",
            params![run_id, owner, serde_json::to_string(&caller).unwrap()],
        )
        .unwrap();
    }

    /// Adds a run owned by `owner` (pinned to the asker assistant) in a Space and thread.
    pub fn add_run(
        store: &SqliteWorkflowStore,
        run_id: &str,
        owner: &str,
        source: Option<&str>,
        space_id: &str,
        thread_id: &str,
    ) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO runs (run_id, state, revision, agent_urn, owner_user_id, \
                 source) VALUES (?1, 'RUNNING', 1, ?2, ?3, ?4)",
                params![
                    run_id,
                    crate::ask_person::test_support::PLAIN,
                    owner,
                    source
                ],
            )
            .unwrap();
        place_run(store, run_id, owner, space_id, thread_id);
    }

    /// `asker` asks `ada` (display name "Ada Rao" is `ada`; the asker is `asker`, label
    /// "asker") through `ask_person`, and `ADA_RUN` is ada's own run in the request thread.
    /// Returns the request id.
    pub fn open_request(store: &SqliteWorkflowStore) -> String {
        use crate::ask_person::test_support::{args as ask_args, seed_people, seed_run_place};
        seed_people(store);
        store.create_user("asker", "asker").unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT OR IGNORE INTO runs (run_id, state, revision, agent_urn, owner_user_id) \
                 VALUES ('run-asker', 'RUNNING', 1, ?1, 'asker')",
                [crate::ask_person::test_support::ASSISTANT],
            )
            .unwrap();
        seed_run_place(store, "run-asker", "asker", &["ada"]);
        let out: serde_json::Value = serde_json::from_str(
            &crate::ask_person::run_with_limits(
                store,
                "run-asker",
                &ask_args("ada", "Please send the Q3 figures"),
                &crate::ask_person::Limits::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let request_id = out["requestId"].as_str().unwrap().to_string();
        let row = request_row(store, &request_id);
        add_run(
            store,
            ADA_RUN,
            "ada",
            None,
            &row.to_space_id,
            &row.to_thread_id,
        );
        request_id
    }

    /// A request from a new user `asker` to `recipient` made directly (no `ask_person` run),
    /// with the request thread in `recipient`'s default Space for `agent_urn`. Returns the
    /// request id and the Space and thread ids.
    pub fn seed_request_to(
        store: &SqliteWorkflowStore,
        recipient: &str,
        agent_urn: &str,
    ) -> (String, String, String) {
        store.create_user("asker", "asker").unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT OR IGNORE INTO runs (run_id, state, revision, agent_urn, owner_user_id) \
                 VALUES ('run-asker', 'RUNNING', 1, ?1, 'asker')",
                [agent_urn],
            )
            .unwrap();
        let space = store
            .default_space(
                recipient,
                Some(agent_urn),
                crate::spaces::DefaultKind::Draft,
                "Recipient",
            )
            .unwrap()
            .space_id;
        let c = store.connection.lock().unwrap();
        let request_id = crate::requests::mint_request_id();
        let thread = crate::spaces::create_request_thread_in(
            &c,
            recipient,
            &space,
            "Request from asker",
            &request_id,
        )
        .unwrap();
        let message = "Please send the Q3 figures";
        crate::requests::insert_request_on(
            &c,
            &crate::requests::NewRequest {
                request_id: request_id.clone(),
                from_user_id: "asker".into(),
                from_run_id: "run-asker".into(),
                from_space_id: "sp_asker".into(),
                from_thread_id: "th_asker".into(),
                to_user_id: recipient.into(),
                to_space_id: space.clone(),
                to_thread_id: thread.thread_id.clone(),
                message: message.into(),
                message_digest: request_digest(message),
                caller_json: None,
            },
        )
        .unwrap();
        crate::notifications::record_request_received(
            &c,
            &request_id,
            "asker",
            recipient,
            &space,
            &thread.thread_id,
            agent_urn,
        )
        .unwrap();
        (request_id, space, thread.thread_id)
    }

    pub fn request_row(store: &SqliteWorkflowStore, id: &str) -> RequestRow {
        let c = store.connection.lock().unwrap();
        crate::requests::get_request_on(&c, id).unwrap().unwrap()
    }

    pub fn count(store: &SqliteWorkflowStore, table: &str) -> i64 {
        store
            .connection
            .lock()
            .unwrap()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use rusqlite::params;
    use vam_spec::v1::{AgentPermissions, PermissionDecision, PermissionRule, ToolPermissions};

    fn world() -> (SqliteWorkflowStore, String) {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let id = open_request(&store);
        (store, id)
    }

    /// Row counts a refusal must leave alone.
    fn snapshot(store: &SqliteWorkflowStore) -> [i64; 4] {
        ["requests", "notifications", "threads", "runs"].map(|t| count(store, t))
    }

    fn refused(store: &SqliteWorkflowStore, run: &str, tool: Tool, a: &Struct) -> String {
        let before = snapshot(store);
        let err = check(store, run, tool, a).unwrap_err();
        assert_eq!(snapshot(store), before, "a refusal wrote rows: {err}");
        err.to_string()
    }

    const PA: &str = "urn:vam:agent:pa-test";

    fn version(major: i32, minor: i32, patch: i32) -> vam_spec::v1::Version {
        vam_spec::v1::Version {
            major,
            minor,
            patch,
            ..Default::default()
        }
    }

    /// A released version of `PA`, with the reply rule or without it.
    fn release(store: &SqliteWorkflowStore, (major, minor, patch): (i32, i32, i32), reply: bool) {
        let agent = vam_spec::v1::AgentSpec {
            resource_id: Some(vam_spec::v1::ResourceId { urn: PA.into() }),
            display_name: format!("PA {major}.{minor}.{patch}"),
            permissions: reply.then(|| perms(REPLY_TARGET, PermissionDecision::Ask)),
            ..Default::default()
        };
        let mut bytes = Vec::new();
        prost::Message::encode(&agent, &mut bytes).unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO agents (urn, major, minor, patch, prerelease, channel, revision, \
                 digest, spec_bytes, created_at, updated_at, owner_user_id) \
                 VALUES (?1, ?2, ?3, ?4, '', 'released', 1, ?5, ?6, 1, 1, 'local')",
                params![
                    PA,
                    major,
                    minor,
                    patch,
                    format!("dig-{major}{minor}{patch}"),
                    bytes
                ],
            )
            .unwrap();
    }

    fn thread_of(
        store: &SqliteWorkflowStore,
        owner: &str,
        space: &str,
        thread: &str,
    ) -> crate::spaces::ThreadRow {
        store.get_thread(owner, space, thread).unwrap()
    }

    #[test]
    fn a_request_thread_runs_on_the_release_that_can_reply() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        release(&store, (1, 2, 0), false);
        release(&store, (1, 3, 0), true);
        let (_, space, thread) = seed_request_to(&store, "bob", PA);
        store
            .backfill_space_agent_version("bob", &space, "1.2.0")
            .unwrap();
        let pin_before = store.get_space("bob", &space).unwrap().agent_version;
        let row = thread_of(&store, "bob", &space, &thread);
        let lifted = request_thread_version(&store, "bob", &row, PA, &version(1, 2, 0), false);
        assert_eq!(lifted, Some(version(1, 3, 0)));
        // The Space keeps its pin (AC-R305).
        assert_eq!(
            store.get_space("bob", &space).unwrap().agent_version,
            pin_before
        );
    }

    #[test]
    fn other_runs_keep_the_space_pin() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        release(&store, (1, 2, 0), false);
        release(&store, (1, 3, 0), true);
        let (request_id, space, thread) = seed_request_to(&store, "bob", PA);
        let row = thread_of(&store, "bob", &space, &thread);
        let old = version(1, 2, 0);
        // Someone else's run in the thread.
        assert_eq!(
            request_thread_version(&store, "eve", &row, PA, &old, false),
            None
        );
        // A draft pin.
        let mut draft = old.clone();
        draft.prerelease = "draft".into();
        assert_eq!(
            request_thread_version(&store, "bob", &row, PA, &draft, false),
            None
        );
        // A pin that already offers the reply.
        assert_eq!(
            request_thread_version(&store, "bob", &row, PA, &version(1, 3, 0), false),
            None
        );
        // Never backwards: a newer pin without the rule keeps its pin.
        assert_eq!(
            request_thread_version(&store, "bob", &row, PA, &version(1, 4, 0), false),
            None
        );
        // A thread that is not a request thread.
        let plain = store.create_thread("bob", &space, "x", "api").unwrap();
        assert_eq!(
            request_thread_version(&store, "bob", &plain, PA, &old, false),
            None
        );
        // An ended request.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE requests SET state = 'declined' WHERE request_id = ?1",
                params![request_id],
            )
            .unwrap();
        assert_eq!(
            request_thread_version(&store, "bob", &row, PA, &old, false),
            None
        );
    }

    #[test]
    fn an_end_checked_on_a_continued_thread_ends_nothing() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let (request_id, space, thread) = seed_request_to(&store, "bob", PA);
        let next = store.continue_thread_fresh("bob", &space, &thread).unwrap();
        let end = || crate::requests::End::Closed;
        // Checked on the old thread: the request has moved, so nothing ends.
        let old =
            crate::requests::end_request_in(&store, &request_id, end(), Some(&thread)).unwrap();
        assert!(matches!(old, crate::requests::Ended::Already(_)));
        assert_eq!(request_row(&store, &request_id).state, "open");
        // The thread that holds it ends it.
        let now =
            crate::requests::end_request_in(&store, &request_id, end(), Some(&next.thread_id))
                .unwrap();
        assert!(matches!(now, crate::requests::Ended::Now(_)));
    }

    #[test]
    fn a_queued_message_after_the_request_ends_starts_on_the_space_pin() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        release(&store, (1, 2, 0), false);
        release(&store, (1, 3, 0), true);
        let (request_id, space, thread) = seed_request_to(&store, "bob", PA);
        let row = thread_of(&store, "bob", &space, &thread);
        let pin = vam_storage::WorkspaceAgentVersion::from_spec(&version(1, 2, 0));
        // The first run is lifted; a message queued to it carries 1.3.0.
        let queued =
            request_thread_version(&store, "bob", &row, PA, &version(1, 2, 0), false).unwrap();
        // The request ends before the queued start.
        crate::requests::end_request(&store, &request_id, crate::requests::End::Closed).unwrap();
        // The carried version goes back to the pin, and no lift applies any more.
        assert!(carries_a_lift(Some(&pin), Some(&queued)));
        let mut spec = vam_spec::v1::RunSpec {
            agent_ref: Some(vam_spec::v1::ResourceRef {
                version: None,
                ..Default::default()
            }),
            ..Default::default()
        };
        let meta = vam_storage::WorkspaceMeta {
            workspace_id: space.clone(),
            spec_version: String::new(),
            created_at: 0,
            agent_urn: Some(PA.into()),
            agent_digest: None,
            agent_version: Some(pin.clone()),
        };
        crate::catalog_resolve::apply_workspace_version_pin(&mut spec, Some(&meta), &space)
            .unwrap();
        let started = spec.agent_ref.unwrap().version.unwrap();
        assert_eq!(started, version(1, 2, 0));
        assert_eq!(
            request_thread_version(&store, "bob", &row, PA, &started, false),
            None
        );
        // Not a lift: the pin itself, an older release, a draft, or no pin.
        assert!(!carries_a_lift(Some(&pin), Some(&version(1, 2, 0))));
        assert!(!carries_a_lift(Some(&pin), Some(&version(1, 1, 0))));
        let mut draft = version(1, 3, 0);
        draft.prerelease = "draft".into();
        assert!(!carries_a_lift(Some(&pin), Some(&draft)));
        assert!(!carries_a_lift(None, Some(&queued)));
    }

    #[test]
    fn no_release_that_can_reply_keeps_the_pin() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        release(&store, (1, 2, 0), false);
        release(&store, (1, 3, 0), false);
        let (_, space, thread) = seed_request_to(&store, "bob", PA);
        let row = thread_of(&store, "bob", &space, &thread);
        assert_eq!(
            request_thread_version(&store, "bob", &row, PA, &version(1, 2, 0), false),
            None
        );
    }

    fn perms(target: &str, decision: PermissionDecision) -> AgentPermissions {
        AgentPermissions {
            tools: Some(ToolPermissions {
                rules: vec![PermissionRule {
                    target: target.to_string(),
                    decision: decision as i32,
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn offered_only_with_an_exact_ask_rule() {
        for (target, tool) in [(REPLY_TARGET, Tool::Reply), (DECLINE_TARGET, Tool::Decline)] {
            let other = match tool {
                Tool::Reply => Tool::Decline,
                Tool::Decline => Tool::Reply,
            };
            assert!(offers(tool, Some(&perms(target, PermissionDecision::Ask))));
            // One tool's rule never offers the other.
            assert!(!offers(
                other,
                Some(&perms(target, PermissionDecision::Ask))
            ));
            assert!(!offers(
                tool,
                Some(&perms(target, PermissionDecision::Allow))
            ));
            assert!(!offers(
                tool,
                Some(&perms(target, PermissionDecision::Deny))
            ));
            assert!(!offers(
                tool,
                Some(&perms("tools:*", PermissionDecision::Ask))
            ));
            assert!(!offers(
                tool,
                Some(&perms("builtin:ask_person", PermissionDecision::Ask))
            ));
            assert!(!offers(tool, None));
            assert_eq!(
                allow_rule_target(Some(&perms(target, PermissionDecision::Allow))),
                Some(target)
            );
            assert_eq!(
                allow_rule_target(Some(&perms(target, PermissionDecision::Ask))),
                None
            );
            assert_eq!(
                allow_rule_target(Some(&perms("tools:*", PermissionDecision::Allow))),
                None
            );
            let entry = catalog_entry(tool);
            assert_eq!(entry.tool_name, tool.name());
            assert_eq!(
                entry.side_effect,
                vam_spec::v1::SideEffectClass::MutableExternal as i32
            );
            assert!(!crate::effect_path::is_internal_adapter(&entry.entrypoint));
        }
        assert!(offers_reply(Some(&perms(
            REPLY_TARGET,
            PermissionDecision::Ask
        ))));
        assert!(offers_decline(Some(&perms(
            DECLINE_TARGET,
            PermissionDecision::Ask
        ))));
        assert!(is_reply_tool("request_reply") && is_reply_tool("request_decline"));
        assert!(!is_reply_tool("ask_person"));
    }

    #[test]
    fn checks_refuse_in_order_with_no_card() {
        let (store, id) = world();
        let reply = args(Tool::Reply, "The contract is in the shared folder");
        // The happy path first: it resolves the request from the run's thread.
        let ok = check(&store, ADA_RUN, Tool::Reply, &reply).unwrap();
        assert_eq!(ok.request.request_id, id);
        assert_eq!(ok.asker.user_id, "asker");
        assert!(!ok.replay);

        // 1. not_a_request_thread: the asker's own run (an ordinary thread, not hers) ...
        let err = refused(&store, "run-asker", Tool::Reply, &reply);
        assert!(err.starts_with("not_a_request_thread:"), "{err}");
        // ... a thread of hers with no request ...
        let ordinary = store
            .default_space(
                "ada",
                Some(crate::ask_person::test_support::PLAIN),
                crate::spaces::DefaultKind::Released,
                "Plain",
            )
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT OR IGNORE INTO threads (space_id, thread_id, label, state, created_via, \
                 created_at) VALUES (?1, 'th_plain', 't', 'live', 'api', 1)",
                [&ordinary.space_id],
            )
            .unwrap();
        add_run(
            &store,
            "run-plain",
            "ada",
            None,
            &ordinary.space_id,
            "th_plain",
        );
        let err = refused(&store, "run-plain", Tool::Reply, &reply);
        assert!(err.starts_with("not_a_request_thread:"), "{err}");
        // ... a run with no thread at all ...
        add_run(&store, "run-nothread", "ada", None, &ordinary.space_id, "");
        let err = refused(
            &store,
            "run-nothread",
            Tool::Decline,
            &args(Tool::Decline, "no"),
        );
        assert!(err.starts_with("not_a_request_thread:"), "{err}");
        // ... and the run's owner is not the recipient: bob's run claiming her thread is not
        // her Space, so the thread is not his.
        let row = request_row(&store, &id);
        add_run(
            &store,
            "run-bob",
            "bob",
            None,
            &row.to_space_id,
            &row.to_thread_id,
        );
        let err = refused(&store, "run-bob", Tool::Reply, &reply);
        assert!(err.starts_with("not_a_request_thread:"), "{err}");
        // The thread check is first: it beats every later refusal.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET source = 'delegate:x' WHERE run_id = 'run-plain'",
                [],
            )
            .unwrap();
        let err = refused(&store, "run-plain", Tool::Reply, &args(Tool::Reply, ""));
        assert!(err.starts_with("not_a_request_thread:"), "{err}");

        // 2. request_from_app: a shared App's run, before the source and the closed checks.
        let app = store
            .create_shared_app_once(
                "ada",
                "key",
                "App",
                crate::ask_person::test_support::PLAIN,
                "1.0.0",
            )
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET app_id = ?1, source = 'broker:vam.schedule' WHERE run_id = ?2",
                params![app.app_id, ADA_RUN],
            )
            .unwrap();
        let err = refused(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, ""));
        assert!(err.starts_with("request_from_app:"), "{err}");
        store
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE runs SET app_id = NULL WHERE run_id = ?1", [ADA_RUN])
            .unwrap();
        // ... or a run whose stored caller is an App key.
        store
            .create_api_key_owned("appkey", "app key", "secret", "ada", &[], "ada")
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE api_keys SET target_kind = 'app', target_id = ?1 WHERE key_id = 'appkey'",
                [&app.app_id],
            )
            .unwrap();
        let caller = crate::inbox::QueuedCaller {
            key_id: "appkey".into(),
            name: String::new(),
            principal: "ada".into(),
            scopes: Vec::new(),
            owner_user_id: "ada".into(),
            role: "member".into(),
            session_token: false,
            source: None,
            credential_id: None,
            not_after: None,
        };
        let session_caller = store.run_caller(ADA_RUN).unwrap().unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE run_requests SET caller_json = ?2 WHERE run_id = ?1",
                params![ADA_RUN, serde_json::to_string(&caller).unwrap()],
            )
            .unwrap();
        let err = refused(&store, ADA_RUN, Tool::Reply, &reply);
        assert!(err.starts_with("request_from_app:"), "{err}");
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE run_requests SET caller_json = ?2 WHERE run_id = ?1",
                params![ADA_RUN, serde_json::to_string(&session_caller).unwrap()],
            )
            .unwrap();

        // 3. request_not_from_person: a sourced run (still before the closed check).
        for source in [
            "broker:vam.schedule",
            "delegate:urn:vam:run:local.vam.dev/acme/parent",
            "report:urn:vam:run:local.vam.dev/acme/child",
            "request:rq_other",
        ] {
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE runs SET source = ?2 WHERE run_id = ?1",
                    params![ADA_RUN, source],
                )
                .unwrap();
            let err = refused(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, ""));
            assert!(
                err.starts_with("request_not_from_person:"),
                "{source}: {err}"
            );
        }
        store
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE runs SET source = NULL WHERE run_id = ?1", [ADA_RUN])
            .unwrap();

        // 5. The length checks come last: an empty or over-long text, an over-long reason.
        for bad in ["", "   \n", &"x".repeat(MAX_TEXT_BYTES + 1)] {
            let err = refused(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, bad));
            assert!(err.starts_with("request_invalid:"), "{err}");
        }
        let err = refused(
            &store,
            ADA_RUN,
            Tool::Decline,
            &args(Tool::Decline, &"é".repeat(MAX_REASON_CHARS + 1)),
        );
        assert!(err.starts_with("request_invalid:"), "{err}");
        // 8 KiB of text and 500 characters of reason pass; a decline needs no reason.
        check(
            &store,
            ADA_RUN,
            Tool::Reply,
            &args(Tool::Reply, &"x".repeat(MAX_TEXT_BYTES)),
        )
        .unwrap();
        check(
            &store,
            ADA_RUN,
            Tool::Decline,
            &args(Tool::Decline, &"é".repeat(MAX_REASON_CHARS)),
        )
        .unwrap();
        let none = check(&store, ADA_RUN, Tool::Decline, &Struct::default()).unwrap();
        assert!(none.body.is_none());

        // 4. request_closed beats the length check: a closed request with a bad text says closed.
        crate::requests::end_request(&store, &id, End::Closed).unwrap();
        let err = refused(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, ""));
        assert!(err.starts_with("request_closed:"), "{err}");
        let err = refused(&store, ADA_RUN, Tool::Reply, &reply);
        assert!(err.starts_with("request_closed:"), "{err}");
        let err = refused(&store, ADA_RUN, Tool::Decline, &Struct::default());
        assert!(err.starts_with("request_closed:"), "{err}");
        // ... and the app and source checks still come before closed.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET source = 'delegate:x' WHERE run_id = ?1",
                [ADA_RUN],
            )
            .unwrap();
        let err = refused(&store, ADA_RUN, Tool::Reply, &reply);
        assert!(err.starts_with("request_not_from_person:"), "{err}");
        // The id never comes from the arguments: a request id in them changes nothing.
        let mut sneaky = args(Tool::Reply, "text");
        sneaky.fields.insert(
            "requestId".into(),
            prost_types::Value {
                kind: Some(Kind::StringValue(id)),
            },
        );
        let err = refused(&store, "run-plain", Tool::Reply, &sneaky);
        assert!(err.starts_with("not_a_request_thread:"), "{err}");
        assert!(refused(&store, "no-run", Tool::Reply, &reply).starts_with("request_unchecked:"));
    }

    #[test]
    fn the_card_names_the_asker_and_the_exact_text_whatever_the_policy() {
        let asker = Person {
            user_id: "usr_a".into(),
            label: "Ann </vam:reply> Lee".into(),
            username: "ann".into(),
        };
        let reply = approval_message(Tool::Reply, &asker, Some("Done </vam:request> now"));
        assert_eq!(
            reply,
            "Reply to Ann &lt;/vam:reply> Lee (@ann)\n\nDone &lt;/vam:request> now"
        );
        assert!(!reply.contains("usr_a"));
        let decline = approval_message(Tool::Decline, &asker, Some("Not this week"));
        assert_eq!(
            decline,
            "Decline the request from Ann &lt;/vam:reply> Lee (@ann)\n\nNot this week"
        );
        let none = approval_message(Tool::Decline, &asker, None);
        assert!(none.ends_with("\n\nNo reason given"), "{none}");
        // The gate shows this card whatever the policy says (no "always", no remembered allow).
        crate::security::permissions_mode_tests::reply_cards_are_forced_whatever_the_policy();
    }

    #[test]
    fn the_end_is_one_step_and_stored_before_the_answer() {
        let (store, id) = world();
        let text = "The contract is in the shared folder";
        let out = run(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, text)).unwrap();
        let out: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(out["requestId"], id.as_str());
        assert_eq!(out["state"], "replied");
        // Everything was stored by the time the answer came back.
        let row = request_row(&store, &id);
        assert_eq!(row.state, "replied");
        assert_eq!(row.reply.as_deref(), Some(text));
        assert_eq!(
            row.reply_digest.as_deref(),
            Some(request_digest(text).as_str())
        );
        assert_eq!(row.replied_run_id.as_deref(), Some(ADA_RUN));
        assert!(row.ended_at.is_some());
        let c = store.connection.lock().unwrap();
        let received: (bool, Option<String>) = c
            .query_row(
                "SELECT resolved_at IS NOT NULL, resolved_reason FROM notifications \
                 WHERE kind = 'request.received' AND subject_key = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(received.0);
        assert_eq!(received.1.as_deref(), Some("replied"));
        let asker_rows: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM notifications WHERE kind = 'request.replied' \
                 AND subject_key = ?1 AND user_id = 'asker'",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(asker_rows, 1);
        drop(c);

        // A replay of the same call answers the same and writes nothing more.
        let before = snapshot(&store);
        let again = run(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, text)).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&again).unwrap(),
            out
        );
        assert_eq!(snapshot(&store), before);
        // Another text, a decline, or another run is `request_closed`, with none of the writes.
        let err = run(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, "Other")).unwrap_err();
        assert!(err.starts_with("request_closed:"), "{err}");
        let err = run(&store, ADA_RUN, Tool::Decline, &args(Tool::Decline, "no")).unwrap_err();
        assert!(err.starts_with("request_closed:"), "{err}");
        let row = request_row(&store, &id);
        add_run(
            &store,
            "run-ada-2",
            "ada",
            None,
            &row.to_space_id,
            &row.to_thread_id,
        );
        let before = snapshot(&store);
        let err = run(&store, "run-ada-2", Tool::Reply, &args(Tool::Reply, text)).unwrap_err();
        assert!(err.starts_with("request_closed:"), "{err}");
        assert_eq!(snapshot(&store), before);
        assert_eq!(request_row(&store, &id).reply.as_deref(), Some(text));
    }

    #[test]
    fn a_decline_stores_its_reason_and_replays_the_same() {
        let (store, id) = world();
        let out = run(
            &store,
            ADA_RUN,
            Tool::Decline,
            &args(Tool::Decline, "Not this week"),
        )
        .unwrap();
        assert!(out.contains("declined"), "{out}");
        let row = request_row(&store, &id);
        assert_eq!(
            (row.state.as_str(), row.reason.as_deref()),
            ("declined", Some("Not this week"))
        );
        assert!(row.reply.is_none() && row.reply_digest.is_none());
        let before = snapshot(&store);
        assert_eq!(
            run(
                &store,
                ADA_RUN,
                Tool::Decline,
                &args(Tool::Decline, "Not this week")
            )
            .unwrap(),
            out
        );
        let err = run(
            &store,
            ADA_RUN,
            Tool::Decline,
            &args(Tool::Decline, "Other"),
        )
        .unwrap_err();
        assert!(err.starts_with("request_closed:"), "{err}");
        // A later reply in the same thread is closed.
        let err = run(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, "x")).unwrap_err();
        assert!(err.starts_with("request_closed:"), "{err}");
        assert_eq!(snapshot(&store), before);
        // A decline with no reason stores none.
        let (store, id) = world();
        run(&store, ADA_RUN, Tool::Decline, &Struct::default()).unwrap();
        assert_eq!(request_row(&store, &id).reason, None);
        run(&store, ADA_RUN, Tool::Decline, &args(Tool::Decline, "  ")).unwrap();
    }

    /// The request ended between the card and the answer: nothing is written and the first end
    /// stands.
    #[test]
    fn a_request_that_ended_meanwhile_is_closed_with_none_of_the_writes() {
        let (store, id) = world();
        let card = check(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, "late")).unwrap();
        crate::requests::end_request(&store, &id, End::Expired).unwrap();
        let before = snapshot(&store);
        let err = run(&store, ADA_RUN, Tool::Reply, &args(Tool::Reply, "late")).unwrap_err();
        assert!(err.starts_with("request_closed:"), "{err}");
        assert_eq!(snapshot(&store), before);
        assert_eq!(request_row(&store, &id).state, "expired");
        // Even the end write itself, reached past the checks, finds the request not open.
        let ended = crate::requests::end_request(&store, &id, card.end()).unwrap();
        assert!(matches!(ended, Ended::Already(_)));
        assert_eq!(request_row(&store, &id).reply, None);
    }
}
