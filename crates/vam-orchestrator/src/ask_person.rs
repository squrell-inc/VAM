//! `ask_person`: the assistant asks a tagged colleague (ask-colleague AC1, AC-R27 to AC-R34).
//!
//! The host tool is offered only to an agent with a tools rule of exactly `ask` on
//! `builtin:ask_person`. Before the person sees a card the host checks who may be reached; after
//! the person allows the exact text it checks again and stores the request, the recipient's
//! request thread and her `request.received` notification in one transaction. No run starts.
//!
//! Everything the host decides comes from the leased run and the host's own rows, never from the
//! tool's arguments: the people listed in the schema are a hint only.
//!
//! Order of the checks, the same before the card and after Allow (a refusal stores nothing and
//! shows no card): run source, App run, recipient tagged in this task, recipient an active
//! person, recipient has a usable assistant, message, duplicate (answers the first request), then
//! the limits.

use std::sync::OnceLock;

use prost_types::value::Kind;
use prost_types::Struct;
use rusqlite::{params, Connection};
use vam_spec::v1::Person;

use crate::delegation::{neutralise, request_digest};
use crate::requests::{NewRequest, RequestRow};
use crate::session::ToolCatalogEntry;
use crate::spaces::DefaultKind;
use crate::tool_failure::ToolFailure;
use crate::workflow::SqliteWorkflowStore;

/// The host tool's name.
pub const TOOL: &str = "ask_person";
/// The permission target that opts an agent in (an exact `ask` rule).
pub const TARGET: &str = "builtin:ask_person";
/// The built-in Jig of the asking run's card (host-only: not in `SHOW_JIGS`).
pub const CARD_JIG: &str = "vam.request";
/// `message` is 1 to 4 KiB in bytes (AC-R31).
pub const MAX_MESSAGE_BYTES: usize = 4096;
/// The card's excerpt of the message, in characters.
pub const EXCERPT_CHARS: usize = 140;
/// The window of the duplicate check and of the per-sender daily limit.
pub const WINDOW_SECS: i64 = 24 * 60 * 60;

pub const ENV_MAX_PER_TASK: &str = "VAMD_MAX_REQUESTS_PER_TASK";
pub const ENV_MAX_PER_DAY: &str = "VAMD_MAX_REQUESTS_PER_DAY";
pub const ENV_MAX_OPEN_PER_PAIR: &str = "VAMD_MAX_OPEN_REQUESTS_PER_PAIR";
pub const DEFAULT_MAX_PER_TASK: u32 = 4;
pub const DEFAULT_MAX_PER_DAY: u32 = 20;
pub const DEFAULT_MAX_OPEN_PER_PAIR: u32 = 3;

/// `locked_reason` of the card: it is decided each time and never remembered.
pub const LOCKED_REASON: &str = "a request to a colleague is approved each time";

// ---------------------------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------------------------

/// The three request limits (design section 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub per_task: u32,
    pub per_day: u32,
    pub open_per_pair: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_task: DEFAULT_MAX_PER_TASK,
            per_day: DEFAULT_MAX_PER_DAY,
            open_per_pair: DEFAULT_MAX_OPEN_PER_PAIR,
        }
    }
}

impl Limits {
    /// The limits an env lookup gives, with the warning of each invalid value (0, negative or
    /// not a number reads as the default).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut read = |env: &str, default: u32| {
            let raw = lookup(env);
            let (value, warning) = crate::mentions::parse_limit(env, raw.as_deref(), default);
            warnings.extend(warning);
            value
        };
        let limits = Self {
            per_task: read(ENV_MAX_PER_TASK, DEFAULT_MAX_PER_TASK),
            per_day: read(ENV_MAX_PER_DAY, DEFAULT_MAX_PER_DAY),
            open_per_pair: read(ENV_MAX_OPEN_PER_PAIR, DEFAULT_MAX_OPEN_PER_PAIR),
        };
        (limits, warnings)
    }
}

static LIMITS: OnceLock<Limits> = OnceLock::new();

/// Reads the limits once; vamd calls this at start so an invalid value warns there.
pub fn init_limits_from_env() -> Limits {
    *LIMITS.get_or_init(|| {
        let (limits, warnings) = Limits::from_lookup(|name| std::env::var(name).ok());
        for warning in warnings {
            tracing::warn!("{warning}");
        }
        limits
    })
}

// ---------------------------------------------------------------------------------------------
// Opt-in and catalog
// ---------------------------------------------------------------------------------------------

/// True when the agent has a tools rule that names exactly `builtin:ask_person` with the
/// decision `ask` or `askEveryTime`. An `allow`, a default or a wildcard never offers it (compare
/// `delegation::offers`, which also takes `allow`).
pub fn offers(permissions: Option<&vam_spec::v1::AgentPermissions>) -> bool {
    let Ok(want) = vam_spec::permissions::Target::parse(TARGET) else {
        return false;
    };
    let ask = vam_spec::v1::PermissionDecision::Ask as i32;
    let every_time = vam_spec::v1::PermissionDecision::AskEveryTime as i32;
    permissions
        .and_then(|p| p.tools.as_ref())
        .is_some_and(|tools| {
            tools.rules.iter().any(|rule| {
                (rule.decision == ask || rule.decision == every_time)
                    && vam_spec::permissions::Target::parse(&rule.target).is_ok_and(|t| t == want)
            })
        })
}

/// True when any tools rule gives `builtin:ask_person` the decision `allow`: refused on release
/// (AC-R28), since an allow could never skip the card and would only mislead.
pub fn has_allow_rule(permissions: Option<&vam_spec::v1::AgentPermissions>) -> bool {
    let Ok(want) = vam_spec::permissions::Target::parse(TARGET) else {
        return false;
    };
    let allow = vam_spec::v1::PermissionDecision::Allow as i32;
    permissions
        .and_then(|p| p.tools.as_ref())
        .is_some_and(|tools| {
            tools.rules.iter().any(|rule| {
                rule.decision == allow
                    && vam_spec::permissions::Target::parse(&rule.target).is_ok_and(|t| t == want)
            })
        })
}

/// Host-side lookup for a session: the agent the run is pinned to, never the tool args.
pub fn session_opted_in(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<bool, ToolFailure> {
    Ok(crate::tool_failure::session_agent(store, session_id)?
        .is_some_and(|a| offers(a.permissions.as_ref())))
}

/// Catalog entry: a host tool that acts on two people's data (PA-R202 shape).
pub fn catalog_entry() -> ToolCatalogEntry {
    ToolCatalogEntry {
        tool_name: TOOL.to_string(),
        command: "host".to_string(),
        entrypoint: TOOL.to_string(),
        digest: vam_spec::validation::host_tool_digest(TOOL),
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
        format!("{what} could not be checked, so nothing was sent"),
    ))
}

/// What the checks resolved. Holds no rows of its own.
#[derive(Debug, Clone)]
pub struct Checked {
    pub run_id: String,
    pub asker: Person,
    pub from_space_id: String,
    pub from_thread_id: String,
    pub recipient: Person,
    pub recipient_agent_urn: String,
    /// The recipient's primary Space when it exists; `None` makes her default Space for that
    /// agent in the transaction.
    pub recipient_space_id: Option<String>,
    pub kind: DefaultKind,
    pub message: String,
    pub digest: String,
    /// The first request of the same sender, recipient and text within 24 hours, if any.
    pub duplicate: Option<RequestRow>,
    /// The asking run's stored caller, kept on the request for AC2's report run.
    pub caller_json: Option<String>,
    /// The board step the agent named (`step`, TB-R25): linked once the request is recorded,
    /// and never read for anything else.
    pub step: Option<String>,
}

/// A string argument: `None` when absent or null, an error when it is another type.
fn string_arg(args: &Struct, key: &str) -> Result<Option<String>, ToolFailure> {
    match args.fields.get(key).and_then(|v| v.kind.as_ref()) {
        None | Some(Kind::NullValue(_)) => Ok(None),
        Some(Kind::StringValue(text)) => Ok(Some(text.clone())),
        Some(_) => Err(refuse("request_invalid", format!("{key} must be a string")).into()),
    }
}

/// The people tagged in this task: the run's own and those of messages steered into it. A steer
/// counts from the moment it is accepted (`pending`: the guest may have pulled it already, and
/// its delivery is only acknowledged on a later pull) until it is discarded. A message queued
/// behind the task is another task's, so only `STEER` rows count.
fn task_mentions(store: &SqliteWorkflowStore, run_id: &str) -> Result<Vec<String>, ToolFailure> {
    let own = store
        .run_mentions(run_id)
        .map_err(|_| unchecked("the people tagged in this task"))?;
    let steered: Vec<Option<String>> = {
        let c = store
            .connection
            .lock()
            .map_err(|_| unchecked("the people tagged in this task"))?;
        let mut stmt = c
            .prepare(
                "SELECT mentions FROM run_inbox
                 WHERE run_id = ?1 AND mode = 'STEER' AND state IN ('pending','delivered')
                   AND mentions IS NOT NULL ORDER BY seq",
            )
            .map_err(|_| unchecked("the people tagged in this task"))?;
        let rows = stmt
            .query_map([run_id], |r| r.get::<_, Option<String>>(0))
            .map_err(|_| unchecked("the people tagged in this task"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|_| unchecked("the people tagged in this task"))?
    };
    Ok(crate::mentions::union(
        std::iter::once(own).chain(
            steered
                .iter()
                .map(|raw| crate::mentions::ids_from_json(raw.as_deref())),
        ),
    ))
}

/// The first request of `from` to `to` with this digest created in the last 24 hours.
fn find_duplicate_on(
    conn: &Connection,
    from: &str,
    to: &str,
    digest: &str,
    now: i64,
) -> Result<Option<RequestRow>, rusqlite::Error> {
    use rusqlite::OptionalExtension;
    let id: Option<String> = conn
        .query_row(
            "SELECT request_id FROM requests
             WHERE from_user_id = ?1 AND to_user_id = ?2 AND message_digest = ?3
               AND created_at > ?4
             ORDER BY created_at, rowid LIMIT 1",
            params![from, to, digest, now - WINDOW_SECS],
            |r| r.get(0),
        )
        .optional()?;
    match id {
        Some(id) => Ok(crate::requests::get_request_on(conn, &id).ok().flatten()),
        None => Ok(None),
    }
}

/// The limit this request would pass, as a `request_limit:` refusal; `None` when it may go.
fn limit_refusal_on(
    conn: &Connection,
    run_id: &str,
    from: &str,
    to: &str,
    now: i64,
    limits: &Limits,
) -> Result<Option<String>, rusqlite::Error> {
    let count = |sql: &str, args: &[&dyn rusqlite::ToSql]| -> Result<u32, rusqlite::Error> {
        conn.query_row(sql, args, |r| r.get(0))
    };
    let task = count(
        "SELECT COUNT(*) FROM requests WHERE from_run_id = ?1",
        &[&run_id],
    )?;
    if task >= limits.per_task {
        return Ok(Some(refuse(
            "request_limit",
            format!(
                "this task already sent {task} request(s) (limit {}); do not ask more in this task",
                limits.per_task
            ),
        )));
    }
    let day = count(
        "SELECT COUNT(*) FROM requests WHERE from_user_id = ?1 AND created_at > ?2",
        &[&from, &(now - WINDOW_SECS)],
    )?;
    if day >= limits.per_day {
        return Ok(Some(refuse(
            "request_limit",
            format!(
                "the person already sent {day} request(s) in the last 24 hours (limit {}); \
                 ask them to try later",
                limits.per_day
            ),
        )));
    }
    let open = count(
        "SELECT COUNT(*) FROM requests
         WHERE from_user_id = ?1 AND to_user_id = ?2 AND state = 'open'",
        &[&from, &to],
    )?;
    if open >= limits.open_per_pair {
        return Ok(Some(refuse(
            "request_limit",
            format!(
                "{open} request(s) to this person are still open (limit {}); wait for an answer",
                limits.open_per_pair
            ),
        )));
    }
    Ok(None)
}

/// Every refusal of `ask_person`, in the approved order (see the module doc). It only reads: a
/// refusal records no thread, request, notification or card. It runs before the card and again
/// after Allow. Run, asker and place come from the leased run, never from `args`.
pub fn check(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &Struct,
) -> Result<Checked, ToolFailure> {
    check_with_limits(store, run_id, args, &init_limits_from_env())
}

/// [`check`] with the limits given (tests inject them).
pub(crate) fn check_with_limits(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &Struct,
    limits: &Limits,
) -> Result<Checked, ToolFailure> {
    // 1. Run source: only a run a person started. A child, a report, a schedule or any other
    // trigger is refused (depth one).
    if run_id.trim().is_empty() {
        return Err(unchecked("the run"));
    }
    match store.run_source(run_id) {
        Ok(None) => {}
        Ok(Some(_)) => {
            return Err(refuse(
                "request_not_from_person",
                "only a task a person started in person may ask a colleague",
            )
            .into())
        }
        Err(_) => return Err(unchecked("the run")),
    }
    // 2. App run: a shared App's run, or a run whose stored caller is an App key.
    let from_app = || {
        refuse(
            "request_from_app",
            "an App's run cannot ask a colleague; only a person's own task can",
        )
    };
    match store.run_shared_app_id(run_id) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(from_app().into()),
        Err(_) => return Err(unchecked("the run")),
    }
    let owner = store
        .run_owner_user_id(run_id)
        .ok()
        .filter(|o| !o.trim().is_empty())
        .ok_or_else(|| unchecked("the run's owner"))?;
    let owner = crate::owner::resolved_owner(&owner).to_string();
    let stored_caller = store
        .run_caller(run_id)
        .ok()
        .flatten()
        .ok_or_else(|| unchecked("the person who started the run"))?;
    // The caller as it is now: a revoked key or a deactivated user sends nothing.
    let live_caller = stored_caller.to_caller(store).map_err(|e| {
        ToolFailure::from(e).map(|e| {
            refuse(
                "request_unchecked",
                format!(
                "the person who started this run could not be checked ({e}), so nothing was sent"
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
    // The asking run's place: fail closed on an unreadable spec or Space.
    let (spec_json, _, _) = store
        .get_run_spec_context(run_id)
        .map_err(|_| unchecked("the run's Space"))?;
    let run_spec = spec_json
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .ok_or_else(|| unchecked("the run's Space"))?;
    let from_space_id = run_spec.space_id.trim().to_string();
    let from_thread_id = run_spec.thread_id.trim().to_string();
    if from_space_id.is_empty() {
        return Err(unchecked("the run's Space"));
    }
    let asker = {
        let c = store
            .connection
            .lock()
            .map_err(|_| unchecked("the store"))?;
        crate::users::person_on(&c, &owner)
    }
    .ok_or_else(|| unchecked("the person who started the run"))?;

    let to_user_id = string_arg(args, "toUserId")?
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| refuse("request_invalid", "toUserId is required"))?;

    // 3. The recipient was tagged in this task (the run's own mentions and the delivered
    // steers'). A tag counts only in the task that carried it.
    let mentioned = task_mentions(store, run_id)?;
    if !mentioned.contains(&to_user_id) {
        return Err(refuse(
            "recipient_not_mentioned",
            "that person was not tagged in this task; ask the person to tag them again, then ask",
        )
        .into());
    }
    // 4. She is still an active person (never the asker, the seeded rows or a marketplace row).
    let not_found = || {
        refuse(
            "recipient_not_found",
            "that person is no longer an active colleague; nothing was sent",
        )
    };
    let (recipient, admin) = {
        let c = store
            .connection
            .lock()
            .map_err(|_| unchecked("the store"))?;
        if to_user_id == owner || !crate::mentions::is_taggable_on(&c, &to_user_id) {
            return Err(not_found().into());
        }
        let person = crate::users::person_on(&c, &to_user_id).ok_or_else(not_found)?;
        drop(c);
        let admin = store
            .get_user(&to_user_id)
            .map(|u| u.role == crate::users::UserRole::OrgAdmin)
            .unwrap_or(false);
        (person, admin)
    };
    // 5. She has an assistant she may use (PA1): her pick, else the node default.
    let primary = crate::primary_agent::resolve_primary(store, &to_user_id, admin)
        .map_err(|_| unchecked("the colleague's assistant"))?
        .ok_or_else(|| {
            refuse(
                "recipient_no_assistant",
                "that person has no assistant to receive a request; nothing was sent",
            )
        })?;
    let kind =
        match crate::primary_agent::usable_record(store, &primary.agent_urn, &to_user_id, admin) {
            Ok(record) if record.channel == vam_spec::v1::SkillChannel::Released as i32 => {
                DefaultKind::Released
            }
            Ok(_) => DefaultKind::Draft,
            Err(_) => return Err(unchecked("the colleague's assistant")),
        };

    // 6. The message: 1 to 4 KiB.
    let message = string_arg(args, "message")?.unwrap_or_default();
    if message.trim().is_empty() || message.len() > MAX_MESSAGE_BYTES {
        return Err(refuse(
            "request_invalid",
            format!("message must be 1 to {MAX_MESSAGE_BYTES} bytes"),
        )
        .into());
    }
    let digest = request_digest(&message);
    let step = string_arg(args, "step")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if step
        .as_deref()
        .is_some_and(|s| s.chars().count() > crate::task_board::STEP_REF_MAX_CHARS)
    {
        return Err(refuse(
            "request_invalid",
            format!(
                "step must be at most {} characters",
                crate::task_board::STEP_REF_MAX_CHARS
            ),
        )
        .into());
    }

    // 7. Duplicate, then 8. the limits (the duplicate check runs first, so a repeat is never
    // refused for a limit it filled itself).
    let now = crate::catalog::unix_timestamp();
    let duplicate = {
        let c = store
            .connection
            .lock()
            .map_err(|_| unchecked("the store"))?;
        if let Some(first) = find_duplicate_on(&c, &owner, &to_user_id, &digest, now)
            .map_err(|_| unchecked("the earlier requests"))?
        {
            Some(first)
        } else {
            if let Some(refusal) = limit_refusal_on(&c, run_id, &owner, &to_user_id, now, limits)
                .map_err(|_| unchecked("the earlier requests"))?
            {
                return Err(refusal.into());
            }
            None
        }
    };

    let mut caller = stored_caller;
    caller.credential_id = None;
    caller.not_after = None;
    let caller_json = serde_json::to_string(&caller).ok();

    Ok(Checked {
        run_id: run_id.to_string(),
        asker,
        from_space_id,
        from_thread_id,
        recipient,
        recipient_agent_urn: primary.agent_urn,
        recipient_space_id: primary.space_id,
        kind,
        message,
        digest,
        duplicate,
        caller_json,
        step,
    })
}

// ---------------------------------------------------------------------------------------------
// The card the asker approves
// ---------------------------------------------------------------------------------------------

/// The approval card's message: who it goes to and the exact text, names and text neutralised
/// (no tag can close or forge a VAM fence).
pub fn approval_message(recipient: &Person, message: &str) -> String {
    format!(
        "To {} (@{})\n\n{}",
        neutralise(&recipient.label),
        neutralise(&recipient.username),
        neutralise(message)
    )
}

// ---------------------------------------------------------------------------------------------
// Storing the request
// ---------------------------------------------------------------------------------------------

/// What the tool answers once the request is stored (AC-R34), or the first request on a
/// duplicate (AC-R32).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Stored {
        request_id: String,
        to: Person,
        /// The not-linked line for a `step` that is not on the board (TB-R27).
        step_note: Option<String>,
    },
    Duplicate {
        request_id: String,
        state: String,
    },
}

impl Answer {
    /// The tool result: the JSON, then the not-linked line when the step was not on the board.
    pub fn to_text(&self) -> String {
        match self {
            Answer::Stored {
                step_note: Some(note),
                ..
            } => format!("{}\n{note}", self.to_json()),
            _ => self.to_json(),
        }
    }

    pub fn to_json(&self) -> String {
        match self {
            Answer::Stored { request_id, to, .. } => serde_json::json!({
                "requestId": request_id,
                "to": { "userId": to.user_id, "label": to.label, "username": to.username },
                "state": crate::requests::STATE_OPEN,
                "note": format!(
                    "The request is stored and {} has been told. It is not an answer yet. \
                     End your turn now.",
                    to.label
                ),
            })
            .to_string(),
            Answer::Duplicate { request_id, state } => serde_json::json!({
                "requestId": request_id,
                "state": state,
                "note": "You already sent this same request recently; nothing new was sent. \
                         End your turn now.",
            })
            .to_string(),
        }
    }
}

/// Records the request in one transaction on the store's connection: the `requests` row, the
/// recipient's primary Space (her default Space for that agent made if needed), the request
/// thread there and her `request.received` notification. The duplicate and the limits are
/// checked again inside it, under the same lock as the insert, so two calls at once cannot pass
/// them. No run starts.
pub(crate) fn record_request(
    store: &SqliteWorkflowStore,
    checked: &Checked,
    limits: &Limits,
) -> Result<Answer, ToolFailure> {
    let recipient_id = checked.recipient.user_id.clone();
    let asker_id = checked.asker.user_id.clone();
    let c = store
        .connection
        .lock()
        .map_err(|_| unchecked("the store"))?;
    let tx = c
        .unchecked_transaction()
        .map_err(|_| unchecked("the store"))?;
    let db = |_: rusqlite::Error| unchecked("the store");
    let now = crate::catalog::unix_timestamp();
    if let Some(first) =
        find_duplicate_on(&tx, &asker_id, &recipient_id, &checked.digest, now).map_err(db)?
    {
        return Ok(Answer::Duplicate {
            request_id: first.request_id,
            state: first.state,
        });
    }
    if let Some(refusal) =
        limit_refusal_on(&tx, &checked.run_id, &asker_id, &recipient_id, now, limits).map_err(db)?
    {
        return Err(refusal.into());
    }
    let space_id = match &checked.recipient_space_id {
        Some(space) => space.clone(),
        None => {
            crate::spaces::default_space_in(
                &tx,
                &recipient_id,
                Some(&checked.recipient_agent_urn),
                checked.kind,
                agent_name(&checked.recipient_agent_urn),
            )
            .map_err(|_| unchecked("the colleague's Space"))?
            .space_id
        }
    };
    let request_id = crate::requests::mint_request_id();
    let thread = crate::spaces::create_request_thread_in(
        &tx,
        &recipient_id,
        &space_id,
        &format!("Request from {}", checked.asker.label),
        &request_id,
    )
    .map_err(|_| unchecked("the request thread"))?;
    crate::requests::insert_request_on(
        &tx,
        &NewRequest {
            request_id: request_id.clone(),
            from_user_id: asker_id.clone(),
            from_run_id: checked.run_id.clone(),
            from_space_id: checked.from_space_id.clone(),
            from_thread_id: checked.from_thread_id.clone(),
            to_user_id: recipient_id.clone(),
            to_space_id: space_id.clone(),
            to_thread_id: thread.thread_id.clone(),
            message: checked.message.clone(),
            message_digest: checked.digest.clone(),
            caller_json: checked.caller_json.clone(),
        },
    )
    .map_err(|_| unchecked("the request"))?;
    crate::notifications::record_request_received(
        &tx,
        &request_id,
        &asker_id,
        &recipient_id,
        &space_id,
        &thread.thread_id,
        &checked.recipient_agent_urn,
    )
    .map_err(|_| unchecked("the colleague's notification"))?;
    // The step the agent named is linked in the same store step (TB-R26, R27). A step that is not
    // on the board, or a board that cannot be written, leaves the request unlinked and never
    // fails the call.
    let link = crate::task_board::link_in_tx(
        &tx,
        &crate::task_board::HandOff {
            space_id: checked.from_space_id.clone(),
            thread_id: checked.from_thread_id.clone(),
            run_id: checked.run_id.clone(),
            kind: crate::task_board::LINK_REQUEST,
            link_id: request_id.clone(),
            assignee: crate::task_board::person_assignee(&recipient_id),
            label: checked.recipient.label.clone(),
        },
        checked.step.as_deref(),
    );
    if link.linked() {
        tx.execute(
            "UPDATE requests SET plan_step = ?2 WHERE request_id = ?1",
            rusqlite::params![request_id, checked.step],
        )
        .map_err(db)?;
    }
    tx.commit().map_err(db)?;
    drop(c);
    if let Some(pending) = link.pending {
        pending.publish(store);
    }
    Ok(Answer::Stored {
        request_id,
        to: checked.recipient.clone(),
        step_note: link.note,
    })
}

/// An agent's name: its URN's last segment (`urn:vam:agent:<host>/<ns>/<name>`).
fn agent_name(agent_urn: &str) -> &str {
    agent_urn
        .rsplit('/')
        .next()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or(agent_urn)
}

/// `text` cut to `max` characters, with an ellipsis when it was cut.
fn excerpt(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.trim();
    if flat.chars().count() <= max {
        flat.to_string()
    } else {
        let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        format!("{}\u{2026}", cut.trim_end())
    }
}

/// Writes the `vam.request` card on the asking run: `outbox.card`, `source: host`, `card_id` the
/// request id, so a later card replaces it where it stands. It carries the colleague's label and
/// username and an excerpt, never ids of hers. A card that does not fit its jig is skipped.
pub fn emit_card(
    store: &SqliteWorkflowStore,
    run_id: &str,
    request_id: &str,
    to: &Person,
    message: &str,
    state: &str,
) {
    let data = serde_json::json!({
        "label": to.label,
        "username": to.username,
        "excerpt": excerpt(message, EXCERPT_CHARS),
        "state": state,
        "direction": "sent",
        "requestId": request_id,
        "card_id": request_id,
    });
    if let Err(errors) = vam_spec::jig::check_data(CARD_JIG, &data) {
        tracing::warn!("ask_person: card for {request_id} does not fit its jig: {errors:?}");
        return;
    }
    crate::outbox::append_card_event(
        store,
        run_id,
        crate::events::TYPE_OUTBOX_CARD,
        serde_json::json!({
            "jig": CARD_JIG, "data": data, "card_id": request_id, "source": "host",
        }),
    );
}

/// The requests a run made, oldest first, for its receipt (AC-R39): ids and digests only.
pub fn receipt_requests(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Vec<crate::receipt::AskedRequest> {
    let Ok(c) = store.connection.lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = c.prepare(
        "SELECT request_id, to_user_id, message_digest FROM requests
         WHERE from_run_id = ?1 ORDER BY created_at, rowid",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([run_id], |r| {
        Ok(crate::receipt::AskedRequest {
            request_id: r.get(0)?,
            to_user_id: r.get(1)?,
            message_digest: r.get(2)?,
        })
    }) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok).collect()
}

/// Answer for an `ask_person` call after the approval. `Err` is the text of a typed tool error.
/// The checks run again here, whatever the card showed: they decide, and on a pass the request
/// is recorded before the answer.
pub fn run(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &Struct,
) -> Result<String, ToolFailure> {
    run_with_limits(store, run_id, args, &init_limits_from_env())
}

pub(crate) fn run_with_limits(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &Struct,
    limits: &Limits,
) -> Result<String, ToolFailure> {
    let checked = check_with_limits(store, run_id, args, limits)?;
    if let Some(first) = &checked.duplicate {
        return Ok(Answer::Duplicate {
            request_id: first.request_id.clone(),
            state: first.state.clone(),
        }
        .to_json());
    }
    let answer = record_request(store, &checked, limits)?;
    if let Answer::Stored { request_id, to, .. } = &answer {
        emit_card(
            store,
            run_id,
            request_id,
            to,
            &checked.message,
            crate::requests::STATE_OPEN,
        );
    }
    Ok(answer.to_text())
}

/// Fixtures shared by this module's tests and the PEP tests in `security.rs`.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use vam_spec::v1::{AgentSpec, ResourceId};

    pub const ASSISTANT: &str = "urn:vam:agent:local.vam.dev/acme/asker-assistant";
    pub const PLAIN: &str = "urn:vam:agent:local.vam.dev/acme/plain";

    pub fn agent_spec(urn: &str, label: &str) -> AgentSpec {
        AgentSpec {
            resource_id: Some(ResourceId {
                urn: urn.to_string(),
            }),
            display_name: label.to_string(),
            description: "ask_person test".to_string(),
            role: "assistant".to_string(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".to_string()),
            ),
            allow_any_playbook: true,
            ..Default::default()
        }
    }

    /// Colleagues `ada` (display name "Ada Rao", picked `PLAIN`), `bob` (picked `PLAIN`), `nora`
    /// (no pick, no node default) and `cy` (picked, then deactivated), and the two agents.
    pub fn seed_people(store: &SqliteWorkflowStore) {
        store.initialize_catalog_schema().unwrap();
        for (id, name) in [
            ("ada", "ada"),
            ("bob", "bob"),
            ("nora", "nora"),
            ("cy", "cy"),
        ] {
            store.create_user(id, name).unwrap();
        }
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE users SET display_name = 'Ada Rao' WHERE user_id = 'ada'",
                [],
            )
            .unwrap();
        for (urn, label) in [(ASSISTANT, "Assistant"), (PLAIN, "Plain")] {
            store
                .put_agent_released_with_owner(&agent_spec(urn, label), crate::users::LOCAL_USER_ID)
                .unwrap();
        }
        for user in ["ada", "bob", "cy"] {
            store.set_user_primary(user, Some((PLAIN, None))).unwrap();
        }
    }

    /// Gives the run its place (a Space and a thread), a session caller for `owner` and the
    /// people it tagged.
    pub fn seed_run_place(
        store: &SqliteWorkflowStore,
        run_id: &str,
        owner: &str,
        mentions: &[&str],
    ) {
        let space = store
            .default_space(
                owner,
                Some(ASSISTANT),
                crate::spaces::DefaultKind::Released,
                "A",
            )
            .unwrap()
            .space_id;
        // Keep what the run already carries (its agent pin); add its place.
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
        run_spec.space_id = space;
        run_spec.thread_id = "th_asking".to_string();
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
        {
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
        let ids: Vec<String> = mentions.iter().map(|m| (*m).to_string()).collect();
        store.set_run_mentions(run_id, &ids).unwrap();
    }

    pub fn args(to: &str, message: &str) -> Struct {
        let mut out = Struct::default();
        for (key, value) in [("toUserId", to), ("message", message)] {
            out.fields.insert(
                key.to_string(),
                prost_types::Value {
                    kind: Some(Kind::StringValue(value.to_string())),
                },
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::api::run_start::RunSource;

    const OWNER: &str = "u1";

    fn world() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        seed_people(&store);
        store.create_user(OWNER, "asker").unwrap();
        store
    }

    fn add_run(store: &SqliteWorkflowStore, run_id: &str, source: Option<&str>, mentions: &[&str]) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, state, revision, agent_urn, owner_user_id, source) \
                 VALUES (?1, 'RUNNING', 1, ?2, ?3, ?4)",
                params![run_id, ASSISTANT, OWNER, source],
            )
            .unwrap();
        seed_run_place(store, run_id, OWNER, mentions);
    }

    fn person_run(store: &SqliteWorkflowStore, mentions: &[&str]) -> String {
        add_run(store, "run-person", None, mentions);
        "run-person".to_string()
    }

    fn counts(store: &SqliteWorkflowStore) -> [i64; 4] {
        let c = store.connection.lock().unwrap();
        ["requests", "threads", "notifications", "spaces"].map(|t| {
            c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap()
        })
    }

    fn refused(store: &SqliteWorkflowStore, run: &str, a: &Struct) -> String {
        let before = counts(store);
        let err = check_with_limits(store, run, a, &Limits::default()).unwrap_err();
        assert_eq!(counts(store), before, "a refusal wrote rows: {err}");
        err.to_string()
    }

    #[test]
    fn offered_only_with_an_exact_ask_rule() {
        use vam_spec::v1::{AgentPermissions, PermissionDecision, PermissionRule, ToolPermissions};
        let perms = |target: &str, decision: PermissionDecision| AgentPermissions {
            tools: Some(ToolPermissions {
                rules: vec![PermissionRule {
                    target: target.to_string(),
                    decision: decision as i32,
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(offers(Some(&perms(TARGET, PermissionDecision::Ask))));
        assert!(!offers(Some(&perms(TARGET, PermissionDecision::Allow))));
        assert!(!offers(Some(&perms(TARGET, PermissionDecision::Deny))));
        assert!(!offers(Some(&perms("tools:*", PermissionDecision::Ask))));
        assert!(!offers(Some(&perms(
            "builtin:delegate_run",
            PermissionDecision::Ask
        ))));
        assert!(!offers(None));
        assert!(has_allow_rule(Some(&perms(
            TARGET,
            PermissionDecision::Allow
        ))));
        assert!(!has_allow_rule(Some(&perms(
            TARGET,
            PermissionDecision::Ask
        ))));
        assert!(!has_allow_rule(Some(&perms(
            "tools:*",
            PermissionDecision::Allow
        ))));
        let entry = catalog_entry();
        assert_eq!(
            entry.side_effect,
            vam_spec::v1::SideEffectClass::MutableExternal as i32
        );
        assert!(!crate::effect_path::is_internal_adapter(&entry.entrypoint));
    }

    #[test]
    fn refused_in_sourced_runs() {
        let store = world();
        let sources = [
            "broker:vam.schedule", // unlike delegate_run, a schedule run may not ask
            "broker:vam.other",
            "delegate:urn:vam:run:local.vam.dev/acme/parent",
            "report:urn:vam:run:local.vam.dev/acme/child",
            "vam.schedule",
        ];
        for (n, source) in sources.iter().enumerate() {
            add_run(&store, &format!("run-{n}"), Some(source), &["ada"]);
        }
        for n in 0..sources.len() {
            let err = refused(&store, &format!("run-{n}"), &args("ada", "Hello"));
            assert!(err.starts_with("request_not_from_person:"), "{err}");
            // The source is the first check: nothing after it changes the answer.
            let err = refused(&store, &format!("run-{n}"), &args("nobody", ""));
            assert!(err.starts_with("request_not_from_person:"), "{err}");
        }
        assert!(refused(&store, "no-run", &args("ada", "Hello")).starts_with("request_unchecked:"));
        let person = person_run(&store, &["ada"]);
        let ok =
            check_with_limits(&store, &person, &args("ada", "Hello"), &Limits::default()).unwrap();
        assert_eq!(ok.recipient.user_id, "ada");
        assert_eq!(ok.asker.user_id, OWNER);
        assert!(ok.duplicate.is_none());
        // The request keeps the asker's caller for AC2, with no credential.
        let caller: crate::inbox::QueuedCaller =
            serde_json::from_str(ok.caller_json.as_deref().unwrap()).unwrap();
        assert_eq!(caller.owner_user_id, OWNER);
        assert!(caller.credential_id.is_none() && caller.not_after.is_none());
        let _ = RunSource::Person {
            surface: String::new(),
        };
    }

    #[test]
    fn refused_in_app_runs() {
        let store = world();
        // A shared App's run.
        let app = store
            .create_shared_app_once(OWNER, "key", "App", ASSISTANT, "1.0.0")
            .unwrap();
        add_run(&store, "run-app", None, &["ada"]);
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET app_id = ?1 WHERE run_id = 'run-app'",
                [&app.app_id],
            )
            .unwrap();
        let err = refused(&store, "run-app", &args("ada", "Hello"));
        assert!(err.starts_with("request_from_app:"), "{err}");
        // A run whose stored caller is an App key.
        store
            .create_api_key_owned("appkey", "app key", "secret", OWNER, &[], OWNER)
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
        add_run(&store, "run-key", None, &["ada"]);
        let caller = crate::inbox::QueuedCaller {
            key_id: "appkey".into(),
            name: String::new(),
            principal: OWNER.into(),
            scopes: Vec::new(),
            owner_user_id: OWNER.into(),
            role: "member".into(),
            session_token: false,
            source: None,
            credential_id: None,
            not_after: None,
        };
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE run_requests SET caller_json = ?2 WHERE run_id = ?1",
                params!["run-key", serde_json::to_string(&caller).unwrap()],
            )
            .unwrap();
        let err = refused(&store, "run-key", &args("ada", "Hello"));
        assert!(err.starts_with("request_from_app:"), "{err}");
        // A sourced run that is also an App's still answers with the source refusal first.
        add_run(&store, "run-both", Some("broker:vam.schedule"), &["ada"]);
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET app_id = ?1 WHERE run_id = 'run-both'",
                [&app.app_id],
            )
            .unwrap();
        let err = refused(&store, "run-both", &args("ada", "Hello"));
        assert!(err.starts_with("request_not_from_person:"), "{err}");
    }

    #[test]
    fn recipient_checks_run_in_order_and_a_steer_counts_in_its_task() {
        let store = world();
        let run = person_run(&store, &["ada", "nora", "cy"]);
        // Not tagged in this task (bob exists, is active and has an assistant).
        let err = refused(&store, &run, &args("bob", "Hello"));
        assert!(err.starts_with("recipient_not_mentioned:"), "{err}");
        assert!(err.contains("tag them again"), "{err}");
        // Unknown id, the asker, a seeded row: never tagged, so not mentioned.
        for id in ["usr_nobody", OWNER, "operator", "local"] {
            let err = refused(&store, &run, &args(id, "Hello"));
            assert!(err.starts_with("recipient_not_mentioned:"), "{id}: {err}");
        }
        // Tagged but with no assistant.
        let err = refused(&store, &run, &args("nora", "Hello"));
        assert!(err.starts_with("recipient_no_assistant:"), "{err}");
        // The recipient checks come before the message check.
        let err = refused(&store, &run, &args("nora", ""));
        assert!(err.starts_with("recipient_no_assistant:"), "{err}");
        // A steered message's tag counts from the moment it is accepted (the guest may have
        // pulled it before its delivery is acknowledged), but not once it is discarded.
        let steer = |state: &str| {
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO run_inbox (run_id, seq, mode, idempotency_key, owner_user_id, \
                     text, state, created_at, mentions) \
                     VALUES (?1, 1, 'STEER', ?2, ?3, 'x', ?4, 1, '[\"bob\"]')",
                    params![run, format!("k-{state}"), OWNER, state],
                )
                .unwrap();
        };
        steer("discarded");
        let err = refused(&store, &run, &args("bob", "Hello"));
        assert!(err.starts_with("recipient_not_mentioned:"), "{err}");
        for state in ["pending", "delivered"] {
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE run_inbox SET state = ?2 WHERE run_id = ?1",
                    params![run, state],
                )
                .unwrap();
            let ok =
                check_with_limits(&store, &run, &args("bob", "Hello"), &Limits::default()).unwrap();
            assert_eq!(ok.recipient.username, "bob", "{state}");
        }
        // A queued message's tag is not this task's: only STEER rows count.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE run_inbox SET state = 'delivered', mode = 'QUEUE' WHERE run_id = ?1",
                [&run],
            )
            .unwrap();
        let err = refused(&store, &run, &args("bob", "Hello"));
        assert!(err.starts_with("recipient_not_mentioned:"), "{err}");
    }

    #[test]
    fn deactivated_recipient_is_not_found() {
        let store = world();
        let run = person_run(&store, &["cy", "ada"]);
        check_with_limits(&store, &run, &args("cy", "Hello"), &Limits::default()).unwrap();
        store.deactivate_user("cy").unwrap();
        let err = refused(&store, &run, &args("cy", "Hello"));
        assert!(err.starts_with("recipient_not_found:"), "{err}");
        check_with_limits(&store, &run, &args("ada", "Hello"), &Limits::default()).unwrap();
    }

    #[test]
    fn message_is_checked() {
        let store = world();
        let run = person_run(&store, &["ada"]);
        for bad in ["", "   \n\t ", &"x".repeat(MAX_MESSAGE_BYTES + 1)] {
            let err = refused(&store, &run, &args("ada", bad));
            assert!(err.starts_with("request_invalid:"), "{err}");
        }
        // Bytes, not characters: 2049 two-byte characters are over.
        let err = refused(
            &store,
            &run,
            &args("ada", &"é".repeat(MAX_MESSAGE_BYTES / 2 + 1)),
        );
        assert!(err.starts_with("request_invalid:"), "{err}");
        check_with_limits(
            &store,
            &run,
            &args("ada", &"x".repeat(MAX_MESSAGE_BYTES)),
            &Limits::default(),
        )
        .unwrap();
        // A missing or non-string argument is a typed error too.
        let mut missing = Struct::default();
        missing.fields.insert(
            "message".into(),
            prost_types::Value {
                kind: Some(Kind::StringValue("Hello".into())),
            },
        );
        assert!(refused(&store, &run, &missing).starts_with("request_invalid:"));
        let mut number = args("ada", "Hello");
        number.fields.insert(
            "message".into(),
            prost_types::Value {
                kind: Some(Kind::NumberValue(3.0)),
            },
        );
        assert!(refused(&store, &run, &number).starts_with("request_invalid:"));
        // A `step` over 64 characters is refused before anything is stored.
        let mut long_step = args("ada", "Hello");
        long_step.fields.insert(
            "step".into(),
            prost_types::Value {
                kind: Some(Kind::StringValue("s".repeat(65))),
            },
        );
        let err = refused(&store, &run, &long_step);
        assert!(err.starts_with("request_invalid:"), "{err}");
        assert!(err.contains("step must be at most 64"), "{err}");
    }

    fn send(
        store: &SqliteWorkflowStore,
        run: &str,
        to: &str,
        message: &str,
        limits: &Limits,
    ) -> String {
        run_with_limits(store, run, &args(to, message), limits).unwrap()
    }

    #[test]
    fn duplicate_returns_the_first() {
        let store = world();
        let run = person_run(&store, &["ada", "bob"]);
        let tight = Limits {
            per_task: 1,
            ..Limits::default()
        };
        let first: serde_json::Value =
            serde_json::from_str(&send(&store, &run, "ada", "Send the figures", &tight)).unwrap();
        assert_eq!(first["state"], "open");
        let id = first["requestId"].as_str().unwrap().to_string();
        let after_first = counts(&store);
        // The same text to the same person: the first request, nothing stored, and not refused
        // for the limit it filled itself.
        let again: serde_json::Value =
            serde_json::from_str(&send(&store, &run, "ada", "Send the figures", &tight)).unwrap();
        assert_eq!(again["requestId"], id.as_str());
        assert_eq!(again["state"], "open");
        assert!(again.get("to").is_none() && again["note"].is_string());
        assert_eq!(counts(&store), after_first);
        // The check itself finds it (the PEP gate shows no card for it).
        let checked =
            check_with_limits(&store, &run, &args("ada", "Send the figures"), &tight).unwrap();
        assert_eq!(checked.duplicate.unwrap().request_id, id);
        // Another text is a new request, so the limit applies.
        let err = run_with_limits(&store, &run, &args("ada", "Another"), &tight).unwrap_err();
        assert!(err.starts_with("request_limit:"), "{err}");
        // The same text to another person is a new request too (in another task's limits).
        let run2 = {
            add_run(&store, "run-2", None, &["bob"]);
            "run-2"
        };
        let other: serde_json::Value =
            serde_json::from_str(&send(&store, run2, "bob", "Send the figures", &tight)).unwrap();
        assert_ne!(other["requestId"], id.as_str());
        // Older than 24 hours is not a duplicate any more.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE requests SET created_at = created_at - ?2 WHERE request_id = ?1",
                params![id, WINDOW_SECS + 5],
            )
            .unwrap();
        let checked = check_with_limits(
            &store,
            "run-2",
            &args("bob", "Send the figures"),
            &Limits::default(),
        )
        .unwrap();
        assert!(checked.duplicate.is_some(), "bob's request is still fresh");
        let run3 = {
            add_run(&store, "run-3", None, &["ada"]);
            "run-3"
        };
        let checked = check_with_limits(
            &store,
            run3,
            &args("ada", "Send the figures"),
            &Limits::default(),
        )
        .unwrap();
        assert!(checked.duplicate.is_none());
    }

    #[test]
    fn limits_read_the_env_overrides() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            Limits::from_lookup(move |name| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| (*v).to_string())
            })
        };
        assert_eq!(env(&[]), (Limits::default(), vec![]));
        let (limits, warnings) = env(&[
            (ENV_MAX_PER_TASK, "2"),
            (ENV_MAX_PER_DAY, " 7 "),
            (ENV_MAX_OPEN_PER_PAIR, "1"),
        ]);
        assert_eq!(
            limits,
            Limits {
                per_task: 2,
                per_day: 7,
                open_per_pair: 1
            }
        );
        assert!(warnings.is_empty());
        for bad in ["0", "-1", "many", ""] {
            let lookup = |name: &str| (name == ENV_MAX_PER_DAY).then(|| bad.to_string());
            let (limits, warnings) = Limits::from_lookup(lookup);
            assert_eq!(limits, Limits::default(), "{bad}");
            assert_eq!(warnings.len(), 1, "{bad}");
            assert!(warnings[0].contains(ENV_MAX_PER_DAY));
        }
        assert_eq!(
            (
                DEFAULT_MAX_PER_TASK,
                DEFAULT_MAX_PER_DAY,
                DEFAULT_MAX_OPEN_PER_PAIR
            ),
            (4, 20, 3)
        );

        // Each limit refuses with `request_limit:` at its own number.
        let store = world();
        let run = person_run(&store, &["ada", "bob"]);
        let per_task = Limits {
            per_task: 2,
            ..Limits::default()
        };
        send(&store, &run, "ada", "one", &per_task);
        send(&store, &run, "bob", "two", &per_task);
        let err = run_with_limits(&store, &run, &args("ada", "three"), &per_task).unwrap_err();
        assert!(
            err.starts_with("request_limit:") && err.contains("task"),
            "{err}"
        );
        // Per sender per day, across tasks; older requests do not count.
        let per_day = Limits {
            per_day: 2,
            ..Limits::default()
        };
        add_run(&store, "run-b", None, &["ada"]);
        let err = run_with_limits(&store, "run-b", &args("ada", "four"), &per_day).unwrap_err();
        assert!(
            err.starts_with("request_limit:") && err.contains("24 hours"),
            "{err}"
        );
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE requests SET created_at = created_at - ?1",
                [WINDOW_SECS + 5],
            )
            .unwrap();
        send(&store, "run-b", "ada", "four", &per_day);
        // Open per pair: only `open` requests count.
        store
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE requests SET state = 'replied'", [])
            .unwrap();
        let pair = Limits {
            open_per_pair: 2,
            per_day: 100,
            per_task: 100,
        };
        send(&store, "run-b", "ada", "five", &pair);
        send(&store, "run-b", "ada", "five too", &pair);
        let err = run_with_limits(&store, "run-b", &args("ada", "six"), &pair).unwrap_err();
        assert!(
            err.starts_with("request_limit:") && err.contains("open"),
            "{err}"
        );
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE requests SET state = 'replied' WHERE message = 'five'",
                [],
            )
            .unwrap();
        send(&store, "run-b", "ada", "six", &pair);
    }

    #[test]
    fn request_thread_and_notification_in_one_step() {
        let store = world();
        let run = person_run(&store, &["ada", "nora"]);
        // Ada picked PLAIN and has no default Space for it: one is made.
        assert!(store
            .find_default_space("ada", PLAIN, DefaultKind::Released)
            .unwrap()
            .is_none());
        let before = counts(&store);
        let out: serde_json::Value = serde_json::from_str(
            &run_with_limits(
                &store,
                &run,
                &args("ada", "Please send the Q3 figures"),
                &Limits::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let id = out["requestId"].as_str().unwrap();
        assert!(id.starts_with("rq_"), "{id}");
        assert_eq!(out["state"], "open");
        assert_eq!(out["to"]["userId"], "ada");
        assert_eq!(out["to"]["username"], "ada");
        assert_eq!(out["to"]["label"], "Ada Rao");
        assert!(out["note"].as_str().unwrap().contains("End your turn"));
        // The four rows: request, request thread, her default Space, her notification.
        let after = counts(&store);
        assert_eq!(after[0] - before[0], 1, "requests");
        assert_eq!(after[1] - before[1], 1, "threads");
        assert_eq!(after[2] - before[2], 1, "notifications");
        assert_eq!(after[3] - before[3], 1, "her default Space");
        let space = store
            .find_default_space("ada", PLAIN, DefaultKind::Released)
            .unwrap()
            .expect("default Space made");
        let c = store.connection.lock().unwrap();
        let row = crate::requests::get_request_on(&c, id).unwrap().unwrap();
        assert_eq!(row.state, "open");
        assert_eq!(
            (
                row.from_user_id.as_str(),
                row.from_run_id.as_str(),
                row.to_user_id.as_str()
            ),
            (OWNER, run.as_str(), "ada")
        );
        assert_eq!(row.to_space_id, space.space_id);
        assert_eq!(
            row.message_digest,
            request_digest("Please send the Q3 figures")
        );
        assert!(row.caller_json.is_some());
        let (label, origin, origin_request): (String, String, String) = c
            .query_row(
                "SELECT label, origin_kind, origin_request_id FROM threads WHERE thread_id = ?1",
                [&row.to_thread_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(label, format!("Request from {}", "asker"));
        assert_eq!((origin.as_str(), origin_request.as_str()), ("request", id));
        // The notification: hers, `request.received`, subject the request, never the message.
        let (user, kind, subject, thread, title, body): (
            String,
            String,
            String,
            Option<String>,
            String,
            String,
        ) = c
            .query_row(
                "SELECT user_id, kind, subject_key, thread_id, title, body FROM notifications",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            (user.as_str(), kind.as_str(), subject.as_str()),
            ("ada", "request.received", id)
        );
        assert_eq!(thread.as_deref(), Some(row.to_thread_id.as_str()));
        assert!(
            !title.contains("Q3") && !body.contains("Q3"),
            "{title} {body}"
        );
        // No run started: the only run is the asker's.
        let runs: i64 = c
            .query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(runs, 1);
        drop(c);
        // The asker's receipt lists it, ids and digest only.
        let facts = receipt_requests(&store, &run);
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].to_user_id, "ada");
        // The asking run has the `vam.request` card, open, with no recipient id.
        let cards: Vec<String> = {
            let c = store.connection.lock().unwrap();
            let mut stmt = c
                .prepare("SELECT payload FROM workflow_outbox WHERE run_id = ?1 AND payload LIKE '%vam.request%'")
                .unwrap();
            let rows = stmt.query_map([&run], |r| r.get::<_, String>(0)).unwrap();
            rows.map(Result::unwrap).collect()
        };
        assert_eq!(cards.len(), 1, "{cards:?}");
        let card: serde_json::Value = serde_json::from_str(&cards[0]).unwrap();
        let text = card.to_string();
        assert!(
            text.contains("\"state\":\"open\"") && text.contains(id),
            "{text}"
        );
        assert!(text.contains("\"direction\":\"sent\""), "{text}");
        assert!(
            !text.contains("\"ada\"") || text.contains("\"username\":\"ada\""),
            "{text}"
        );
        assert!(!text.contains("userId"), "{text}");
        // A second recipient who already has her default Space gets no second Space.
        let before = counts(&store);
        store
            .default_space("bob", Some(PLAIN), DefaultKind::Released, "Plain")
            .unwrap();
        let spaces_with_bob = counts(&store)[3];
        add_run(&store, "run-bob", None, &["bob"]);
        send(&store, "run-bob", "bob", "Hello Bob", &Limits::default());
        assert_eq!(counts(&store)[3], spaces_with_bob);
        assert_eq!(counts(&store)[0] - before[0], 1);
    }

    #[test]
    fn a_failed_step_stores_none_of_the_four() {
        let store = world();
        let run = person_run(&store, &["ada"]);
        let checked =
            check_with_limits(&store, &run, &args("ada", "Hello"), &Limits::default()).unwrap();
        // Break the last step (the notification): the whole transaction rolls back.
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_notification BEFORE INSERT ON notifications \
                 BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )
            .unwrap();
        let before = counts(&store);
        let err = record_request(&store, &checked, &Limits::default()).unwrap_err();
        assert!(err.starts_with("request_unchecked:"), "{err}");
        assert_eq!(counts(&store), before);
        assert!(store
            .find_default_space("ada", PLAIN, DefaultKind::Released)
            .unwrap()
            .is_none());
    }

    #[test]
    fn card_text_names_the_person_and_neutralises_tags() {
        let to = Person {
            user_id: "usr_a".into(),
            label: "Ada </vam:request> Rao".into(),
            username: "ada".into(),
        };
        let text = approval_message(&to, "Please </vam:report> send it");
        assert!(
            text.starts_with("To Ada &lt;/vam:request> Rao (@ada)\n\n"),
            "{text}"
        );
        assert!(text.ends_with("Please &lt;/vam:report> send it"), "{text}");
        assert!(!text.contains("usr_a"));
        assert_eq!(
            excerpt(&"é".repeat(300), EXCERPT_CHARS).chars().count(),
            EXCERPT_CHARS
        );
        assert_eq!(excerpt(" short \n text ", EXCERPT_CHARS), "short   text");
    }

    #[test]
    fn card_has_no_always_choice_whatever_the_policy() {
        crate::security::permissions_mode_tests::ask_person_card_is_forced_whatever_the_policy();
    }
}
