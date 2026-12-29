//! The memory routes (spec/features/memory/13-memory-routes.md): a person's own facts and
//! messages in `vam.memory`.
//!
//! The person of a call is the one of the request and no other: the stamp holds the tenant, that
//! person, and one agent or `urn:vam:host:me` for all of theirs. No text, no `q` and no error of
//! the service is logged here.
//!
//! A write runs in a task of its own, so a client that goes away cuts off neither the send nor
//! what follows it in [`crate::suggested_memories`] (ME-R520).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::time::{timeout_at, Instant};
use vam_spec::v1::{CallerContext, InvokeContext, InvokeRequest, InvokeResponse, SideEffectClass};

use crate::hsp::{HspClient, HspEndpoint, InvokeFate};
use crate::hsp_registry::{HspRegistry, PreflightError};
use crate::memory_erase::ERASE_TOOL;
use crate::memory_tool::MEMORY_BROKER;
use crate::suggested_memories::{route_removal_starts, RouteCall, Unfinished};
use crate::web_admission::AdmissionEnv;
use crate::workflow::SqliteWorkflowStore;
use crate::OrchestratorError;

/// The service's host-only exports of these routes (ME-R519); a delete uses `erase`.
const LIST_TOOL: &str = "list";
const CHANGE_TOOL: &str = "change";
/// The stamp's agent for "all of the person's agents". No request can give it: an `agentUrn`
/// starts with `urn:vam:agent:`.
const ALL_AGENTS: &str = "urn:vam:host:me";
/// What a call may take, dialing and every try included (ME-R518).
const LIST_LIMIT: Duration = Duration::from_secs(10);
const WRITE_LIMIT: Duration = Duration::from_secs(30);
/// The one `memory_bad_request:` of the service that is the person's mistake (ME-R508). The host
/// checks everything else before it calls, so any other is a fault of the service.
const MESSAGE_NOT_CHANGED: &str = "memory_bad_request: a message cannot be changed";

/// Why a memory route gives no result (ME-R502). Each message names a rule, never a stored text
/// or a value of the request.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Refusal {
    BadRequest(&'static str),
    /// A rule of memory, in the service's words.
    Refused(String),
    NotFound,
    /// A cap of memory, in the service's words.
    Full(String),
    /// The node's admission does not let the request leave.
    NotAdmitted,
    /// No answer that can be used, and nothing changed.
    Unavailable,
    /// No such answer to a write, which may have been made (ME-R518).
    MayHaveChanged,
    /// vamd's own storage.
    Storage,
}

/// The node's memory service when it is usable (ME-R501): its approval is enabled, names `list`
/// and `change`, and has an address. An approval that can't be read is the storage's refusal.
fn usable_service(store: &SqliteWorkflowStore) -> Result<Option<HspEndpoint>, Refusal> {
    let approval = store
        .get_hsp_broker_approval(MEMORY_BROKER)
        .map_err(|_| Refusal::Storage)?;
    let usable = approval.is_some_and(|approval| {
        let names = |tool| approval.manifest.tools.iter().any(|t| t.tool_name == tool);
        approval.enabled && names(LIST_TOOL) && names(CHANGE_TOOL)
    });
    if !usable {
        return Ok(None);
    }
    store
        .get_hsp_broker_endpoint(MEMORY_BROKER)
        .map_err(|_| Refusal::Storage)
}

/// A request with the stamp of a person's own memories (ME-R519): no Space, thread, run source or
/// App, and no secret (ME-R513).
fn request(
    person: &str,
    agent: &str,
    tool: &str,
    args: &Value,
    side_effect: SideEffectClass,
    limit: Duration,
    idempotency_key: String,
) -> InvokeRequest {
    InvokeRequest {
        tool_name: tool.to_string(),
        args: crate::playbook_activation::json_to_struct(args),
        context: Some(InvokeContext {
            iteration: 0,
            side_effect: side_effect as i32,
            timeout_ms: limit.as_millis().min(i32::MAX as u128) as i32,
        }),
        trace_context: Some(vam_telemetry::create_trace_context(None, None)),
        caller_context: Some(CallerContext {
            tenant_id: vam_telemetry::current_tenant_id().as_str().to_string(),
            user_id: person.to_string(),
            agent_urn: agent.to_string(),
            ..Default::default()
        }),
        idempotency_key,
        ..Default::default()
    }
}

/// Dials the service and admits the request. Nothing has left the host when this fails.
async fn dial(
    store: &SqliteWorkflowStore,
    endpoint: HspEndpoint,
    request: &InvokeRequest,
    deadline: Instant,
) -> Result<HspClient, Refusal> {
    let limit = deadline.saturating_duration_since(Instant::now());
    let connect = async {
        // The error can hold words of a gRPC status, so none is kept or passed on.
        let client = HspClient::connect_with_timeout(endpoint, limit)
            .await
            .map_err(|_| Refusal::Unavailable)?;
        HspRegistry::new(store)
            .preflight_invoke(
                MEMORY_BROKER,
                client.endpoint(),
                request,
                &AdmissionEnv::none(),
            )
            .await
            .map_err(|err| match err {
                PreflightError::Denied(OrchestratorError::StorageUnavailable) => Refusal::Storage,
                _ => Refusal::NotAdmitted,
            })?;
        Ok(client)
    };
    timeout_at(deadline, connect)
        .await
        .unwrap_or(Err(Refusal::Unavailable))
}

/// What an answered call holds.
enum Output {
    Done(Value),
    /// The tool's own refusal, its message.
    Refused(String),
    Shapeless,
}

fn output_of(response: InvokeResponse) -> Output {
    let Some(result) = response.result else {
        return Output::Shapeless;
    };
    if let Some(error) = result.error {
        return Output::Refused(error.message);
    }
    match result.output {
        Some(output) => Output::Done(crate::playbook_activation::struct_to_json(&output)),
        None => Output::Shapeless,
    }
}

/// The refusal of a write for what the service said.
fn refusal_of(message: String) -> Refusal {
    if message.starts_with("memory_not_found:") {
        Refusal::NotFound
    } else if message.starts_with("memory_refused:") {
        Refusal::Refused(message)
    } else if message.starts_with("memory_full:") {
        Refusal::Full(message)
    } else if message == MESSAGE_NOT_CHANGED {
        Refusal::BadRequest("a message can't be changed")
    } else if message.starts_with("memory_unavailable:") {
        Refusal::MayHaveChanged
    } else {
        Refusal::Unavailable
    }
}

/// One memory as the service answered it, every field checked.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Memory {
    id: String,
    message: bool,
    about_you: bool,
    text: String,
    /// Of a fact; a message has none.
    category: Option<String>,
    agent_urn: String,
    pinned: bool,
    saved_at: String,
    last_used_at: Option<String>,
}

/// Whether `value` is a time in RFC 3339 and in UTC.
fn is_time(value: &str) -> bool {
    value.len() <= 40
        && chrono::DateTime::parse_from_rfc3339(value)
            .is_ok_and(|at| at.offset().local_minus_utc() == 0)
}

/// `None` for a row of another shape than the service's `list` documents.
fn memory_of(row: &Value) -> Option<Memory> {
    let row = row.as_object()?;
    let string = |name: &str| row.get(name)?.as_str().map(str::to_string);
    let time = |name: &str| string(name).filter(|at| is_time(at));
    let message = match string("kind")?.as_str() {
        "fact" => false,
        "message" => true,
        _ => return None,
    };
    let about_you = match string("scope")?.as_str() {
        "agent" => false,
        "about_you" => true,
        _ => return None,
    };
    let category = match row.get("category") {
        None if message => None,
        Some(Value::String(category)) if !message && !category.is_empty() => Some(category.clone()),
        _ => return None,
    };
    let pinned = row.get("pinned")?.as_bool()?;
    // A message is never in About you and never pinned (ME-R503, ME-R504).
    if message && (about_you || pinned) {
        return None;
    }
    let last_used_at = match row.get("last_used_at") {
        None => None,
        Some(_) => Some(time("last_used_at")?),
    };
    Some(Memory {
        id: string("id").filter(|id| crate::hook_context::is_fact_id(id))?,
        message,
        about_you,
        text: string("text")?,
        category,
        agent_urn: string("agent_urn").filter(|urn| !urn.is_empty())?,
        pinned,
        saved_at: time("saved_at")?,
        last_used_at,
    })
}

/// One page of the list, and the time and id of its last row when more follow.
#[derive(Debug, PartialEq, Eq)]
struct Page {
    memories: Vec<Memory>,
    next: Option<(String, String)>,
}

fn page_of(answer: &Value, size: usize) -> Option<Page> {
    let rows = answer.get("memories")?.as_array()?;
    if rows.len() > size {
        return None;
    }
    let memories = rows.iter().map(memory_of).collect::<Option<Vec<_>>>()?;
    let next = match answer.get("next") {
        None => None,
        Some(next) => {
            let part = |name: &str| next.get(name)?.as_str().map(str::to_string);
            let at = part("at").filter(|at| is_time(at))?;
            let id = part("id").filter(|id| crate::hook_context::is_fact_id(id))?;
            Some((at, id))
        }
    };
    Some(Page { memories, next })
}

/// What `GET` asks the service for (ME-R503).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ListAsk {
    /// One agent's list, else all of them.
    agent: Option<String>,
    scope: Option<&'static str>,
    kind: Option<&'static str>,
    q: Option<String>,
    page_size: usize,
    /// The time and id of the last row of the page before.
    before: Option<(String, String)>,
}

/// One `list` call for `person`. It reads only, so every failure left everything as it was.
async fn read_page(
    store: &SqliteWorkflowStore,
    endpoint: HspEndpoint,
    person: &str,
    ask: &ListAsk,
    limit: Duration,
) -> Result<Page, Refusal> {
    let mut args = json!({ "page_size": ask.page_size });
    for (name, value) in [("scope", ask.scope), ("kind", ask.kind)] {
        if let Some(value) = value {
            args[name] = json!(value);
        }
    }
    if let Some(q) = &ask.q {
        args["q"] = json!(q);
    }
    if let Some((at, id)) = &ask.before {
        args["before"] = json!({ "at": at, "id": id });
    }
    let request = request(
        person,
        ask.agent.as_deref().unwrap_or(ALL_AGENTS),
        LIST_TOOL,
        &args,
        SideEffectClass::ReadOnly,
        limit,
        String::new(),
    );
    let deadline = Instant::now() + limit;
    let mut client = dial(store, endpoint, &request, deadline).await?;
    let response = match timeout_at(deadline, client.invoke_with_retry(request)).await {
        Ok(Ok(response)) => response,
        _ => return Err(Refusal::Unavailable),
    };
    match output_of(response) {
        Output::Done(answer) => page_of(&answer, ask.page_size).ok_or(Refusal::Unavailable),
        Output::Refused(_) | Output::Shapeless => Err(Refusal::Unavailable),
    }
}

/// What a `PATCH` or a `DELETE` asks the service for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Write {
    Change {
        id: String,
        text: Option<String>,
        pinned: Option<bool>,
        scope: Option<&'static str>,
    },
    Delete {
        id: String,
    },
    /// One agent's list, or About you.
    DeleteList {
        agent: Option<String>,
    },
}

/// What a write did.
#[derive(Debug, PartialEq, Eq)]
enum Done {
    /// The fact as it is now.
    Changed(Box<Memory>),
    Deleted(u64),
}

impl Write {
    fn tool(&self) -> &'static str {
        match self {
            Self::Change { .. } => CHANGE_TOOL,
            Self::Delete { .. } | Self::DeleteList { .. } => ERASE_TOOL,
        }
    }

    /// The stamp's agent: the list's own, and else all of the person's.
    fn agent(&self) -> &str {
        match self {
            Self::DeleteList { agent: Some(agent) } => agent,
            _ => ALL_AGENTS,
        }
    }

    fn args(&self) -> Value {
        match self {
            Self::Change {
                id,
                text,
                pinned,
                scope,
            } => {
                let mut args = json!({ "id": id });
                if let Some(text) = text {
                    args["text"] = json!(text);
                }
                if let Some(pinned) = pinned {
                    args["pinned"] = json!(pinned);
                }
                if let Some(scope) = scope {
                    args["scope"] = json!(scope);
                }
                args
            }
            Self::Delete { id } => json!({ "id": id }),
            Self::DeleteList { agent: Some(_) } => json!({ "all": "agent" }),
            Self::DeleteList { agent: None } => json!({ "all": "about_you" }),
        }
    }

    /// What may leave the person's notes and saved machines with this call (ME-R520).
    fn removal(&self) -> RouteCall<'_> {
        match self {
            Self::Change {
                id, text, scope, ..
            } => RouteCall::Change {
                id,
                new_text: text.as_deref(),
                new_scope: scope.is_some(),
            },
            Self::Delete { id } => RouteCall::Delete { id },
            Self::DeleteList { .. } => RouteCall::DeleteList,
        }
    }

    /// The result and the service's words about what went; `None` for an answer of another shape.
    fn read(&self, answer: &Value) -> Option<(Done, Option<String>)> {
        let words = || answer.get("result")?.as_str().map(str::to_string);
        // A number arrives as a float.
        let deleted = || {
            let n = answer.get("deleted")?.as_f64()?;
            (n.fract() == 0.0 && (0.0..=u32::MAX as f64).contains(&n))
                .then_some(Done::Deleted(n as u64))
        };
        match self {
            Self::Change { .. } => {
                let memory = memory_of(answer.get("memory")?).filter(|m| !m.message)?;
                Some((Done::Changed(Box::new(memory)), Some(words()?)))
            }
            Self::Delete { .. } => Some((deleted()?, words())),
            Self::DeleteList { .. } => Some((deleted()?, None)),
        }
    }
}

/// What the service keeps a write under (ME-R517): a digest of the person's key, the route, the id
/// or filter and the body, each with its length, so that two requests never give the same bytes.
fn request_digest(key: &str, route: &str, target: &str, body: &[u8]) -> String {
    let mut digest = Sha256::new();
    for part in [key.as_bytes(), route.as_bytes(), target.as_bytes(), body] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    format!("{:x}", digest.finalize())
}

/// One write for `person`: dial, record what may go, send once more if the connection dropped, and
/// tell [`crate::suggested_memories`] what came of it.
async fn send_write(
    store: &SqliteWorkflowStore,
    endpoint: HspEndpoint,
    person: &str,
    write: &Write,
    digest: String,
    limit: Duration,
) -> Result<Done, Refusal> {
    let request = request(
        person,
        write.agent(),
        write.tool(),
        &write.args(),
        SideEffectClass::MutableLocal,
        limit,
        digest,
    );
    let deadline = Instant::now() + limit;
    let mut client = dial(store, endpoint, &request, deadline).await?;
    let removal =
        route_removal_starts(store, person, write.removal()).map_err(|_| Refusal::Storage)?;
    // From here a `removal` that is dropped counts as a lost answer.
    let response = match timeout_at(deadline, client.invoke_with_retry(request)).await {
        Ok(Ok(response)) => response,
        Ok(Err((_, InvokeFate::NotSent))) => {
            removal.not_sent();
            return Err(Refusal::Unavailable);
        }
        Ok(Err(_)) | Err(_) => return Err(Refusal::MayHaveChanged),
    };
    match output_of(response) {
        Output::Refused(message) => {
            removal.failed(&message);
            Err(refusal_of(message))
        }
        Output::Done(answer) => {
            let Some((done, words)) = write.read(&answer) else {
                return Err(Refusal::MayHaveChanged);
            };
            removal
                .answered(words.as_deref())
                .map_err(|Unfinished| Refusal::MayHaveChanged)?;
            Ok(done)
        }
        Output::Shapeless => Err(Refusal::MayHaveChanged),
    }
}

/// [`send_write`] in a task of its own: a client that goes away drops this future only, and the
/// call and what follows it go on.
async fn write_apart(
    store: Arc<SqliteWorkflowStore>,
    endpoint: HspEndpoint,
    person: String,
    write: Write,
    digest: String,
    limit: Duration,
) -> Result<Done, Refusal> {
    let task =
        tokio::spawn(
            async move { send_write(&store, endpoint, &person, &write, digest, limit).await },
        );
    // A task that panicked left the outcome unknown.
    task.await.unwrap_or(Err(Refusal::MayHaveChanged))
}

#[cfg(all(test, unix))]
mod tests;
