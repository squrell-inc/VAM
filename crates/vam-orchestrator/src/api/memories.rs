//! The memory routes (spec/features/memory/13-memory-routes.md): a person's own facts and
//! messages in `vam.memory`.
//!
//! The person of a call is the one of the request and no other: the stamp holds the tenant, that
//! person, and one agent or `urn:vam:host:me` for all of theirs. No text, no `q` and no error of
//! the service is logged here; the request's span has the path alone ([`request_span`]), and no
//! answer may be stored ([`no_store`]).
//!
//! A write runs in a task of its own, so a client that goes away cuts off neither the send nor
//! what follows it in [`crate::suggested_memories`] (ME-R520).
//!
//! A wrong request is refused the same way on every node: scope, then `Idempotency-Key`, then the
//! request (400), then the id's shape (404), then the service (503). Scope `runs:write`; an App key
//! is refused by the allowlist (no row, so 403 by default).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, RawQuery, State};
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch};
use axum::Router;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::time::{timeout_at, Instant};
use tower_http::trace::{DefaultMakeSpan, MakeSpan};
use vam_spec::v1::{CallerContext, InvokeContext, InvokeRequest, InvokeResponse, SideEffectClass};

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::ApiError;
use crate::api::paging::{self, PageQuery};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::hsp::{HspClient, HspEndpoint, InvokeFate};
use crate::hsp_registry::{HspRegistry, PreflightError};
use crate::memory_erase::ERASE_TOOL;
use crate::memory_tool::MEMORY_BROKER;
use crate::suggested_memories::{route_removal_starts, RouteCall, Unfinished};
use crate::web_admission::AdmissionEnv;
use crate::workflow::SqliteWorkflowStore;
use crate::OrchestratorError;

const SCOPE: &str = "runs:write";
/// The kind of this list's page tokens.
const TOKEN_KIND: &str = "memories";
/// A message can have 4,000 characters, so a page is smaller than elsewhere (ME-R505).
const MAX_PAGE: usize = 100;
const MAX_QUERY_CHARS: usize = 500;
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
/// The service's words while its file is cleaned (ME-R112): that try ran nothing. The same words
/// as `ToolError::at_work` of `vam-memory`.
const BEING_PREPARED: &str =
    "memory_unavailable: the memory is being prepared, try again in a moment";

/// Logs why a route failed: a fixed word and the tool, never an error's text (ME-R521).
fn failed(tool: &str, cause: &'static str) {
    tracing::warn!(tool, cause, "a memory route failed");
}

/// The cause word of a call that left vamd no answer.
fn cause_of(fate: InvokeFate, deadline: Instant) -> &'static str {
    match fate {
        _ if Instant::now() >= deadline => "timeout",
        InvokeFate::NotSent => "dial",
        _ => "lost",
    }
}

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
    /// This node has no usable service (ME-R501).
    NoService,
    /// The node's admission does not let the request leave.
    NotAdmitted,
    /// No answer that can be used, and nothing changed.
    Unavailable,
    /// No such answer to a write, which may have been made (ME-R518).
    MayHaveChanged,
    /// vamd's own storage.
    Storage,
}

impl Refusal {
    /// The word of the design (`code`), the status, and whether to try again.
    fn word(&self) -> (&'static str, StatusCode, bool) {
        const UNAVAILABLE: &str = "memory_unavailable";
        const UNREACHED: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
        match self {
            Self::BadRequest(_) => ("memory_bad_request", StatusCode::BAD_REQUEST, false),
            Self::Refused(_) => ("memory_refused", StatusCode::BAD_REQUEST, false),
            Self::NotFound => ("memory_not_found", StatusCode::NOT_FOUND, false),
            Self::Full(_) => ("memory_full", StatusCode::CONFLICT, false),
            Self::NoService | Self::NotAdmitted => (UNAVAILABLE, UNREACHED, false),
            Self::Unavailable | Self::MayHaveChanged | Self::Storage => {
                (UNAVAILABLE, UNREACHED, true)
            }
        }
    }

    fn message(&self) -> String {
        let rule = match self {
            // The service's words start with the code already.
            Self::Refused(message) | Self::Full(message) => return message.clone(),
            Self::BadRequest(rule) => rule,
            Self::NotFound => "no such memory",
            Self::NoService => "this node has no memory service",
            Self::NotAdmitted => "this node does not let the request reach the memory service",
            Self::Unavailable | Self::Storage => "the memory service did not answer",
            Self::MayHaveChanged => {
                "the change may have been made; the same request again finishes it"
            }
        };
        format!("{}: {rule}", self.word().0)
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        // vamd's own storage keeps the body it has everywhere.
        if self == Self::Storage {
            return ApiError::from(OrchestratorError::StorageUnavailable).into_response();
        }
        let (code, status, retryable) = self.word();
        let body = json!({ "code": code, "message": self.message(), "retryable": retryable });
        json_http_response(status, body.to_string())
    }
}

/// How a handler ends without a result: with one of today's bodies (401, 403, 429, a missing
/// `Idempotency-Key`, a node that drains, storage), or with one of ME-R502.
enum Stop {
    Usual(ApiError),
    Memory(Refusal),
}

impl From<ApiError> for Stop {
    fn from(err: ApiError) -> Self {
        Self::Usual(err)
    }
}

impl From<OrchestratorError> for Stop {
    fn from(err: OrchestratorError) -> Self {
        Self::Usual(err.into())
    }
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Memory(refusal)
    }
}

impl IntoResponse for Stop {
    fn into_response(self) -> Response {
        match self {
            Self::Usual(err) => err.into_response(),
            Self::Memory(refusal) => refusal.into_response(),
        }
    }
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
    let tool = request.tool_name.as_str();
    let connect = async {
        // The error can hold words of a gRPC status, so none is kept or passed on.
        let client = HspClient::connect_with_timeout(endpoint, limit)
            .await
            .map_err(|_| {
                failed(tool, "dial");
                Refusal::Unavailable
            })?;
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
                _ => {
                    failed(tool, "not admitted");
                    Refusal::NotAdmitted
                }
            })?;
        Ok(client)
    };
    timeout_at(deadline, connect).await.unwrap_or_else(|_| {
        failed(tool, "timeout");
        Err(Refusal::Unavailable)
    })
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
    } else if message.starts_with("memory_bad_request:")
        || message.starts_with("memory_scope_refused:")
    {
        Refusal::Unavailable
    } else {
        // `memory_unavailable:`, and words that are not known.
        Refusal::MayHaveChanged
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
        Ok(Err((_, fate))) => {
            failed(LIST_TOOL, cause_of(fate, deadline));
            return Err(Refusal::Unavailable);
        }
        Err(_) => {
            failed(LIST_TOOL, "timeout");
            return Err(Refusal::Unavailable);
        }
    };
    let page = match output_of(response) {
        Output::Refused(_) => return Err(Refusal::Unavailable),
        Output::Done(answer) => page_of(&answer, ask.page_size),
        Output::Shapeless => None,
    };
    page.ok_or_else(|| {
        failed(LIST_TOOL, "wrong shape");
        Refusal::Unavailable
    })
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
    let tool = write.tool();
    let request = request(
        person,
        write.agent(),
        tool,
        &write.args(),
        SideEffectClass::MutableLocal,
        limit,
        digest,
    );
    let deadline = Instant::now() + limit;
    let mut client = dial(store, endpoint, &request, deadline).await?;
    let removal = route_removal_starts(store, person, write.removal()).map_err(|_| {
        failed(tool, "record not written");
        Refusal::Storage
    })?;
    // From here a `removal` that is dropped counts as a lost answer.
    let response = match timeout_at(deadline, client.invoke_with_retry(request)).await {
        Ok(Ok(response)) => response,
        Ok(Err((_, fate))) => {
            failed(tool, cause_of(fate, deadline));
            if fate == InvokeFate::NotSent {
                removal.nothing_went();
                return Err(Refusal::Unavailable);
            }
            return Err(Refusal::MayHaveChanged);
        }
        Err(_) => {
            failed(tool, "timeout");
            return Err(Refusal::MayHaveChanged);
        }
    };
    let wrong_shape = || {
        failed(tool, "wrong shape");
        Refusal::MayHaveChanged
    };
    match output_of(response) {
        // After a second try it says nothing of the first, which may have run.
        Output::Refused(message) if message == BEING_PREPARED && !client.resent() => {
            removal.nothing_went();
            Err(Refusal::Unavailable)
        }
        Output::Refused(message) => {
            removal.failed(&message);
            Err(refusal_of(message))
        }
        Output::Done(answer) => {
            let (done, words) = write.read(&answer).ok_or_else(wrong_shape)?;
            // A list delete that took none changed nothing (ME-R520).
            if matches!(write, Write::DeleteList { .. }) && done == Done::Deleted(0) {
                removal.nothing_went();
                return Ok(done);
            }
            removal
                .answered(words.as_deref())
                .map_err(|why| match why {
                    Unfinished::Words => wrong_shape(),
                    Unfinished::Machines => {
                        failed(tool, "machines not dropped");
                        Refusal::MayHaveChanged
                    }
                })?;
            Ok(done)
        }
        Output::Shapeless => Err(wrong_shape()),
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

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/me/memories", get(list_memories).delete(delete_list))
        .route(
            "/v1/me/memories/{id}",
            patch(change_memory).delete(delete_memory),
        )
}

/// Whether `path` is one of these routes'.
fn is_mine(path: &str) -> bool {
    path.strip_prefix("/v1/me/memories")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `Cache-Control: private, no-store` on every answer of these routes, the refusals of the layers
/// in front of them too (ME-R521).
pub(super) async fn no_store(request: Request<Body>, next: Next) -> Response {
    let mine = is_mine(request.uri().path());
    let mut response = next.run(request).await;
    if mine {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    }
    response
}

/// The request's span. For these routes its address is the path alone, at every log level: the
/// query holds `q` (ME-R521). Every other route keeps the usual span.
pub(super) fn request_span(request: &Request<Body>) -> tracing::Span {
    if !is_mine(request.uri().path()) {
        return DefaultMakeSpan::new().make_span(request);
    }
    tracing::debug_span!(
        target: "tower_http::trace::make_span",
        "request",
        method = %request.method(),
        uri = %request.uri().path(),
        version = ?request.version(),
    )
}

/// The query, read by hand: axum's extractor refuses in a shape of its own and can repeat a value.
/// A name that is not in `names`, or one that comes twice, is refused.
fn query(
    raw: Option<&str>,
    names: &[&'static str],
) -> Result<HashMap<&'static str, String>, Refusal> {
    let mut out = HashMap::new();
    for (name, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        let name = names
            .iter()
            .find(|n| **n == name)
            .ok_or(Refusal::BadRequest(
                "the query has a name that this route doesn't take",
            ))?;
        if out.insert(*name, value.into_owned()).is_some() {
            return Err(Refusal::BadRequest("a name of the query comes twice"));
        }
    }
    Ok(out)
}

fn agent_urn(value: &str) -> Result<String, Refusal> {
    value
        .starts_with("urn:vam:agent:")
        .then(|| value.to_string())
        .ok_or(Refusal::BadRequest(
            "`agentUrn` starts with `urn:vam:agent:`",
        ))
}

/// The filters of `GET` (ME-R503, ME-R505, ME-R506).
fn list_ask(raw: Option<&str>) -> Result<ListAsk, Refusal> {
    const NAMES: [&str; 6] = ["scope", "kind", "agentUrn", "q", "pageSize", "pageToken"];
    let mut query = query(raw, &NAMES)?;
    let scope = match query.get("scope").map(String::as_str) {
        None => None,
        Some("agent") => Some("agent"),
        Some("about_you") => Some("about_you"),
        Some(_) => return Err(Refusal::BadRequest("`scope` is `agent` or `about_you`")),
    };
    let kind = match query.get("kind").map(String::as_str) {
        None => None,
        Some("fact") => Some("fact"),
        Some("message") => Some("message"),
        Some(_) => return Err(Refusal::BadRequest("`kind` is `fact` or `message`")),
    };
    let agent = query
        .get("agentUrn")
        .map(|urn| agent_urn(urn))
        .transpose()?;
    if agent.is_some() && scope == Some("about_you") {
        return Err(Refusal::BadRequest("About you is not one agent's list"));
    }
    let q = query.get("q").map(|q| q.trim().to_string());
    let q = q.filter(|q| !q.is_empty());
    if q.as_ref()
        .is_some_and(|q| q.chars().count() > MAX_QUERY_CHARS)
    {
        return Err(Refusal::BadRequest("`q` has at most 500 characters"));
    }
    let page = PageQuery {
        page_size: query.remove("pageSize"),
        page_token: query.remove("pageToken"),
    };
    let page_size = page
        .size()
        .map_err(|_| Refusal::BadRequest("`pageSize` is a whole number"))?
        .min(MAX_PAGE);
    Ok(ListAsk {
        agent,
        scope,
        kind,
        q,
        page_size,
        before: before(&page)?,
    })
}

/// The time and id that a page token holds. It gives no right: the person comes from the request.
fn before(page: &PageQuery) -> Result<Option<(String, String)>, Refusal> {
    let invalid = Refusal::BadRequest("`pageToken` is not a token this list returned");
    let Some(parts) = page.cursor(TOKEN_KIND).map_err(|_| invalid.clone())? else {
        return Ok(None);
    };
    match <[String; 2]>::try_from(parts) {
        Ok([at, id]) if is_time(&at) && crate::hook_context::is_fact_id(&id) => Ok(Some((at, id))),
        _ => Err(invalid),
    }
}

/// The one list a `DELETE` names: an agent's, or `None` for About you (ME-R515).
fn list_named(raw: Option<&str>) -> Result<Option<String>, Refusal> {
    let query = query(raw, &["agentUrn", "scope"])?;
    let scope = query.get("scope").map(String::as_str);
    match (query.get("agentUrn"), scope) {
        (Some(urn), None) => Ok(Some(agent_urn(urn)?)),
        (None, Some("about_you")) => Ok(None),
        _ => Err(Refusal::BadRequest(
            "give exactly one of `agentUrn` and `scope=about_you`",
        )),
    }
}

/// What a `PATCH` body names.
struct Change {
    text: Option<String>,
    pinned: Option<bool>,
    scope: Option<&'static str>,
}

/// The change a body asks for (ME-R508).
fn change_of(body: &[u8]) -> Result<Change, Refusal> {
    let body: Value = serde_json::from_slice(body)
        .map_err(|_| Refusal::BadRequest("the body must be a JSON object"))?;
    let fields = body
        .as_object()
        .ok_or(Refusal::BadRequest("the body must be a JSON object"))?;
    let (mut text, mut pinned, mut scope) = (None, None, None);
    for (name, value) in fields {
        match name.as_str() {
            "text" => {
                let words = value.as_str().filter(|words| !words.trim().is_empty());
                text = Some(
                    words
                        .map(str::to_string)
                        .ok_or(Refusal::BadRequest("`text` is a string that is not empty"))?,
                );
            }
            "pinned" => {
                pinned = Some(
                    value
                        .as_bool()
                        .ok_or(Refusal::BadRequest("`pinned` is true or false"))?,
                );
            }
            "scope" => {
                scope = Some(match value.as_str() {
                    Some("agent") => "agent",
                    Some("about_you") => "about_you",
                    _ => return Err(Refusal::BadRequest("`scope` is `agent` or `about_you`")),
                });
            }
            _ => {
                return Err(Refusal::BadRequest(
                    "the body takes `text`, `pinned` and `scope` only",
                ))
            }
        }
    }
    if fields.is_empty() {
        return Err(Refusal::BadRequest(
            "give at least one of `text`, `pinned` and `scope`",
        ));
    }
    Ok(Change {
        text,
        pinned,
        scope,
    })
}

/// An id of another shape names nothing, and no call is made for it.
fn fact_id(path: Result<Path<String>, PathRejection>) -> Result<String, Refusal> {
    match path {
        Ok(Path(id)) if crate::hook_context::is_fact_id(&id) => Ok(id),
        _ => Err(Refusal::NotFound),
    }
}

/// What every write needs before its request is read.
fn may_write(
    state: &AppState,
    auth: &AuthContext,
    headers: &HeaderMap,
    action: &str,
) -> Result<String, Stop> {
    ensure_ready(state, true)?;
    state.pdp.authorize(auth, action, SCOPE)?;
    Ok(require_idempotency_key(headers)?)
}

/// The name a person is shown for an agent: its display name now when they may see it, else the
/// last part of its URN, and never empty (ME-R504).
fn agent_name(store: &SqliteWorkflowStore, urn: &str, person: &str, org_admin: bool) -> String {
    store
        .get_agent_record_visible(urn, person, org_admin)
        .ok()
        .and_then(|record| record.spec)
        .map(|spec| spec.display_name.trim().to_string())
        .filter(|name| !name.is_empty())
        .or_else(|| Some(crate::notifications::agent_label_of(urn)).filter(|end| !end.is_empty()))
        .unwrap_or_else(|| urn.to_string())
}

/// The memories as answered, each agent read once.
fn memories_json(
    store: &SqliteWorkflowStore,
    auth: &AuthContext,
    memories: &[Memory],
) -> Vec<Value> {
    let mut names: HashMap<&str, String> = HashMap::new();
    memories
        .iter()
        .map(|memory| {
            let name = names.entry(&memory.agent_urn).or_insert_with(|| {
                let person = auth.owner_user_id();
                agent_name(store, &memory.agent_urn, person, auth.has_users_admin())
            });
            memory_json(memory, name)
        })
        .collect()
}

fn memory_json(memory: &Memory, agent_name: &str) -> Value {
    let mut out = json!({
        "id": memory.id,
        "kind": if memory.message { "message" } else { "fact" },
        "text": memory.text,
        "scope": if memory.about_you { "about_you" } else { "agent" },
        "agentUrn": memory.agent_urn,
        "agentName": agent_name,
        "pinned": memory.pinned,
        "savedAt": memory.saved_at,
    });
    if let Some(category) = &memory.category {
        out["category"] = json!(category);
    }
    if let Some(used) = &memory.last_used_at {
        out["lastUsedAt"] = json!(used);
    }
    out
}

fn ok(body: Value) -> Response {
    json_http_response(StatusCode::OK, body.to_string())
}

async fn list_memories(
    State(state): State<AppState>,
    auth: AuthContext,
    RawQuery(raw): RawQuery,
) -> Result<Response, Stop> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListMyMemories", SCOPE)?;
    let ask = list_ask(raw.as_deref())?;
    let Some(endpoint) = usable_service(&state.store)? else {
        return Ok(ok(
            json!({ "available": false, "memories": [], "nextPageToken": "" }),
        ));
    };
    let page = read_page(
        &state.store,
        endpoint,
        auth.owner_user_id(),
        &ask,
        LIST_LIMIT,
    )
    .await?;
    let memories = memories_json(&state.store, &auth, &page.memories);
    let next = page
        .next
        .map(|(at, id)| paging::token(TOKEN_KIND, &[at, id]))
        .unwrap_or_default();
    Ok(ok(
        json!({ "available": true, "memories": memories, "nextPageToken": next }),
    ))
}

/// The service call of a write whose request was found right.
async fn run_write(
    state: &AppState,
    auth: &AuthContext,
    write: Write,
    digest: String,
) -> Result<Response, Stop> {
    let Some(endpoint) = usable_service(&state.store)? else {
        return Err(Refusal::NoService.into());
    };
    let person = auth.owner_user_id().to_string();
    let done = write_apart(
        state.store.clone(),
        endpoint,
        person,
        write,
        digest,
        WRITE_LIMIT,
    )
    .await?;
    Ok(match done {
        Done::Changed(memory) => ok(memories_json(&state.store, auth, &[*memory])
            .pop()
            .unwrap_or_default()),
        Done::Deleted(deleted) => ok(json!({ "deleted": deleted })),
    })
}

async fn change_memory(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    RawQuery(raw): RawQuery,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Stop> {
    let key = may_write(&state, &auth, &headers, "ChangeMyMemory")?;
    query(raw.as_deref(), &[])?;
    let body = body.map_err(|_| Refusal::BadRequest("the body can't be read"))?;
    // The body is read before the id is looked at: a wrong request is a 400 before a 404.
    let change = change_of(&body)?;
    let id = fact_id(path)?;
    let digest = request_digest(&key, "PATCH /v1/me/memories/{id}", &id, &body);
    let write = Write::Change {
        id,
        text: change.text,
        pinned: change.pinned,
        scope: change.scope,
    };
    run_write(&state, &auth, write, digest).await
}

async fn delete_memory(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    RawQuery(raw): RawQuery,
) -> Result<Response, Stop> {
    let key = may_write(&state, &auth, &headers, "DeleteMyMemory")?;
    query(raw.as_deref(), &[])?;
    let id = fact_id(path)?;
    let digest = request_digest(&key, "DELETE /v1/me/memories/{id}", &id, b"");
    run_write(&state, &auth, Write::Delete { id }, digest).await
}

async fn delete_list(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, Stop> {
    let key = may_write(&state, &auth, &headers, "DeleteMyMemories")?;
    let agent = list_named(raw.as_deref())?;
    let filter = match &agent {
        Some(urn) => format!("agentUrn={urn}"),
        None => "scope=about_you".to_string(),
    };
    let digest = request_digest(&key, "DELETE /v1/me/memories", &filter, b"");
    run_write(&state, &auth, Write::DeleteList { agent }, digest).await
}

#[cfg(all(test, unix))]
mod tests;
