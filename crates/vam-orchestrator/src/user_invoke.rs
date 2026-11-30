//! A signed-in user's direct call of a broker tool (`POST /v1/brokers/{id}/tools/{tool}:invoke`).
//!
//! This is the one place a grant is minted with no agent run behind it, so every check the agent
//! path makes is made here too, by the same code:
//!
//! 1. The broker is approved and enabled; its manifest lists the tool in `user_tools`.
//! 2. A grant tool needs `run`: `grants::check_call` decodes and resolves it with run-less
//!    [`CallFacts`] (`run_id: None`). Only the loop guard and the shared-App check differ, because
//!    both read a run. The workspace must be an `sp_` id the caller owns, the thread a `th_` id
//!    of it or NEW, the agent named and the Space's own.
//! 3. The same identity, admission and trust checks as a run's call, then `grants::mint`, then
//!    `Invoke`. A failed Invoke drops the [`crate::grants::GrantGuard`], which revokes the grant.
//!
//! The caller is the user plus the target agent, so a row the broker stores is visible to that
//! agent in chat. The route is for a user session only; the HTTP layer refuses everything else
//! before this runs.
//!
//! A retry with the same `Idempotency-Key` returns the first answer (kept 24 hours, per user,
//! broker and tool) and issues nothing. Only a success is kept; a refusal can be retried.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use vam_security::secret_forms::SecretRedactor;
use vam_spec::v1::{
    CallerContext, InvokeContext, InvokeRequest, PlaceMode, RunGrantRequest, SideEffectClass,
};

use crate::error::OrchestratorError;
use crate::grants::{self, CallFacts};
use crate::hsp::HspClient;
use crate::hsp_registry::HspRegistry;
use crate::web_admission::AdmissionEnv;
use crate::workflow::SqliteWorkflowStore;

/// How long the broker may take to answer.
const INVOKE_TIMEOUT: Duration = Duration::from_secs(30);
/// A kept answer is dropped after this long.
const REPLAY_TTL_SECS: i64 = 86_400;

/// Why a direct call was refused: an HTTP status, a short code and the advice.
#[derive(Debug)]
pub struct Refusal {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl Refusal {
    fn new(status: u16, code: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.to_string(),
            message: message.into(),
        }
    }
}

/// How a refusal reaches the caller.
#[derive(Debug)]
pub enum UserInvokeError {
    Refused(Refusal),
    Orchestrator(OrchestratorError),
}

impl From<OrchestratorError> for UserInvokeError {
    fn from(e: OrchestratorError) -> Self {
        Self::Orchestrator(e)
    }
}

impl From<Refusal> for UserInvokeError {
    fn from(r: Refusal) -> Self {
        Self::Refused(r)
    }
}

/// What the route hands over: who calls, what and under which key.
pub struct UserInvoke<'a> {
    pub owner: &'a str,
    pub broker_id: &'a str,
    pub tool: &'a str,
    pub idempotency_key: &'a str,
    /// The request body: `{ "arguments": {...}, "agentUrn": "..." }`.
    pub body: &'a Value,
}

/// The HTTP status of a grant refusal (`<code>: <advice>`): an id the caller cannot see is a 404,
/// a full quota a 429, everything else the caller can repair is a 400.
fn status_of_grant_refusal(code: &str) -> u16 {
    match code {
        "space_not_found" | "thread_not_found" | "agent_not_found" => 404,
        "grant_limit" => 429,
        "loop_guard_unavailable" | "app_run_unavailable" | "grant_unavailable" => 503,
        _ => 400,
    }
}

fn refusal_from_grant(message: String) -> Refusal {
    let (code, advice) = match message.split_once(": ") {
        Some((code, advice)) if !code.contains(' ') => (code.to_string(), advice.to_string()),
        _ => ("refused".to_string(), message.clone()),
    };
    let status = status_of_grant_refusal(&code);
    Refusal {
        status,
        code,
        message: advice,
    }
}

/// One lock per key, so two calls with the same key run one after the other and the second
/// finds the first's answer.
fn key_lock(id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map.lock().unwrap_or_else(|p| p.into_inner());
    // Forget locks nobody holds (the map holds one reference, a waiter or holder another).
    map.retain(|_, lock| Arc::strong_count(lock) > 1);
    map.entry(id.to_string()).or_default().clone()
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(i64::MAX)
}

impl SqliteWorkflowStore {
    fn replay_get(
        &self,
        owner: &str,
        broker_id: &str,
        tool: &str,
        key: &str,
    ) -> Result<Option<(String, String)>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS user_invoke_replays (
                owner_user_id   TEXT NOT NULL,
                broker_id       TEXT NOT NULL,
                tool            TEXT NOT NULL,
                idempotency_key TEXT NOT NULL,
                fingerprint     TEXT NOT NULL,
                body            TEXT NOT NULL,
                created_at      INTEGER NOT NULL,
                PRIMARY KEY (owner_user_id, broker_id, tool, idempotency_key)
            );",
        )?;
        connection.execute(
            "DELETE FROM user_invoke_replays WHERE created_at < ?1",
            params![unix_now() - REPLAY_TTL_SECS],
        )?;
        Ok(connection
            .query_row(
                "SELECT fingerprint, body FROM user_invoke_replays
                 WHERE owner_user_id = ?1 AND broker_id = ?2 AND tool = ?3
                   AND idempotency_key = ?4",
                params![owner, broker_id, tool, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    fn replay_put(
        &self,
        owner: &str,
        broker_id: &str,
        tool: &str,
        key: &str,
        fingerprint: &str,
        body: &str,
    ) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "INSERT OR IGNORE INTO user_invoke_replays
               (owner_user_id, broker_id, tool, idempotency_key, fingerprint, body, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![owner, broker_id, tool, key, fingerprint, body, unix_now()],
        )?;
        Ok(())
    }
}

/// Runs the call. `Ok` is the JSON answer: `{ tool, brokerId, item, resolved? }`.
pub async fn user_invoke(
    store: &SqliteWorkflowStore,
    call: UserInvoke<'_>,
) -> Result<Value, UserInvokeError> {
    let fingerprint = crate::agent_access::replay_fingerprint(&[
        call.broker_id,
        call.tool,
        &call.body.to_string(),
    ]);
    let lock = key_lock(&format!(
        "{}\n{}\n{}\n{}",
        call.owner, call.broker_id, call.tool, call.idempotency_key
    ));
    let _held = lock.lock().await;
    if let Some((stored, body)) =
        store.replay_get(call.owner, call.broker_id, call.tool, call.idempotency_key)?
    {
        if stored != fingerprint {
            return Err(OrchestratorError::Conflict(
                "Idempotency-Key was already used for a different request".to_string(),
            )
            .into());
        }
        return serde_json::from_str(&body)
            .map_err(|e| OrchestratorError::CorruptState(format!("kept answer: {e}")).into());
    }
    let answer = invoke_once(store, &call).await?;
    // A failure to keep the answer must not turn a made schedule into an error: the retry would
    // make a second one. The grant is already in use, so report what was made.
    let _ = store.replay_put(
        call.owner,
        call.broker_id,
        call.tool,
        call.idempotency_key,
        &fingerprint,
        &answer.to_string(),
    );
    Ok(answer)
}

async fn invoke_once(
    store: &SqliteWorkflowStore,
    call: &UserInvoke<'_>,
) -> Result<Value, UserInvokeError> {
    let (broker_id, tool, owner) = (call.broker_id, call.tool, call.owner);

    // The broker and the tool.
    let approval = store
        .get_hsp_broker_approval(broker_id)?
        .filter(|a| a.enabled)
        .ok_or_else(|| Refusal::new(404, "broker_not_found", "no such broker"))?;
    let manifest = &approval.manifest;
    let permission = manifest.run_request_permission.as_ref();
    let listed = permission.is_some_and(|p| p.user_tools.iter().any(|t| t == tool));
    let export = manifest.tools.iter().find(|t| t.tool_name == tool);
    let (true, Some(export), Some(permission)) = (listed, export, permission) else {
        return Err(OrchestratorError::PermissionDenied(format!(
            "tool '{tool}' of broker '{broker_id}' is not one a user may call directly"
        ))
        .into());
    };

    // The body: `arguments` (an object) and an optional top-level `agentUrn`.
    let Some(body) = call.body.as_object() else {
        return Err(Refusal::new(400, "run_invalid", "the body must be a JSON object").into());
    };
    if let Some(extra) = body.keys().find(|k| *k != "arguments" && *k != "agentUrn") {
        return Err(Refusal::new(
            400,
            "run_invalid",
            format!("unknown field `{extra}`; the body has `arguments` and `agentUrn`"),
        )
        .into());
    }
    let arguments = match body.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(v @ Value::Object(_)) => v.clone(),
        Some(_) => {
            return Err(Refusal::new(400, "run_invalid", "`arguments` must be an object").into())
        }
    };
    let top_agent = match body.get("agentUrn") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => {
            return Err(Refusal::new(400, "run_invalid", "`agentUrn` must be a string").into())
        }
    };

    // The agent the call is made as, and for a grant tool the place the grant binds.
    let is_grant_tool = permission.grant_tools.iter().any(|t| t == tool);
    let run_arg = arguments.get("run").filter(|v| !v.is_null()).cloned();
    let agent_urn = if is_grant_tool {
        let run_arg = run_arg.clone().ok_or_else(|| {
            Refusal::new(
                400,
                "run_invalid",
                "`arguments.run` is required: what each fire runs, in which workspace",
            )
        })?;
        let request: RunGrantRequest =
            vam_spec::encoding::json_to_proto("vam.v1.RunGrantRequest", &run_arg.to_string())
                .map_err(|e| {
                    Refusal::new(
                        400,
                        "run_invalid",
                        format!("the run request is not valid: {e}"),
                    )
                })?;
        let agent = request.agent_urn.trim().to_string();
        if agent.is_empty() {
            return Err(Refusal::new(
                400,
                "run_invalid",
                "`run.agentUrn` is required: the agent the schedule runs as",
            )
            .into());
        }
        if !top_agent.is_empty() && top_agent != agent {
            return Err(Refusal::new(
                400,
                "run_invalid",
                "`agentUrn` and `run.agentUrn` name different agents",
            )
            .into());
        }
        // A user's call has no calling place: SAME (or an unset mode) and NEW name none.
        let workspace = request.workspace.clone().unwrap_or_default();
        if workspace.mode != PlaceMode::Id as i32 {
            return Err(Refusal::new(
                400,
                "run_invalid",
                "`run.workspace` must be mode ID with an sp_ id; a direct call has no calling \
                 workspace to reuse and creates none",
            )
            .into());
        }
        let thread = request.thread.clone().unwrap_or_default();
        if thread.mode != PlaceMode::Id as i32 && thread.mode != PlaceMode::New as i32 {
            return Err(Refusal::new(
                400,
                "run_invalid",
                "`run.thread` must be mode ID with a th_ id of that workspace, or NEW",
            )
            .into());
        }
        agent
    } else {
        if top_agent.is_empty() {
            return Err(Refusal::new(
                400,
                "run_invalid",
                "`agentUrn` is required: the agent whose schedules this reads or changes",
            )
            .into());
        }
        top_agent
    };

    // The same read-only checks as the agent path, with no run to read.
    let facts = CallFacts {
        broker_id,
        tool,
        run_id: None,
        owner,
        // Empty on purpose: no agent is running, so the named agent gets the catalog check the
        // agent path makes for any agent other than the caller.
        calling_agent: "",
        calling_space_fallback: "",
    };
    let plan = grants::check_call(store, manifest, &facts, run_arg)
        .map_err(|m| UserInvokeError::Refused(refusal_from_grant(m)))?;
    if is_grant_tool && plan.is_none() {
        // `check_call` issues nothing for a grant tool only when `run` is absent, refused above.
        return Err(Refusal::new(400, "run_invalid", "no grant could be planned").into());
    }

    // Identity, then admission and the trust tier (a first-party broker reached by a user).
    let caller = CallerContext {
        tenant_id: vam_telemetry::current_tenant_id().as_str().to_string(),
        user_id: owner.to_string(),
        agent_urn,
        ..Default::default()
    };
    crate::caller_context::assert_identity_satisfied(
        manifest.identity_requirement.as_ref(),
        Some(&caller),
    )?;
    let endpoint = store
        .get_hsp_broker_endpoint(broker_id)?
        .ok_or_else(|| OrchestratorError::Hsp("hsp denied: no endpoint".to_string()))?;
    let args = crate::playbook_activation::json_to_struct(&arguments).unwrap_or_default();
    let read_only = export.side_effect == SideEffectClass::ReadOnly as i32;
    let mut request = InvokeRequest {
        session_id: String::new(),
        run_id: String::new(),
        tool_name: tool.to_string(),
        args: Some(args),
        resolved_secrets: HashMap::new(),
        context: Some(InvokeContext {
            iteration: 0,
            side_effect: export.side_effect,
            timeout_ms: INVOKE_TIMEOUT.as_millis() as i32,
        }),
        trace_context: Some(vam_telemetry::create_trace_context(None, None)),
        caller_context: Some(caller),
        run_grant: None,
        idempotency_key: call.idempotency_key.to_string(),
    };
    HspRegistry::new(store)
        .preflight_invoke(broker_id, &endpoint, &request, &AdmissionEnv::none())
        .await
        .map_err(|e| e.into_orchestrator())?;
    let mut client = HspClient::connect_with_timeout(endpoint, INVOKE_TIMEOUT).await?;

    // Mint after everything that can refuse. The guard undoes it on every path out below.
    let mut secrets: Vec<String> = Vec::new();
    let mut guard = None;
    let mut resolved = None;
    if let Some(plan) = plan {
        let (grant, g) = grants::mint(store, plan, &facts)
            .map_err(|m| UserInvokeError::Refused(Refusal::new(503, "grant_unavailable", m)))?;
        secrets.push(grant.token.clone());
        if let Some((_, secret_part)) = grant.token.split_once('.') {
            secrets.push(secret_part.to_string());
        }
        if let Some(target) = grant.target.as_ref() {
            let mut r = json!({
                "grantId": grant.grant_id,
                "agentUrn": target.agent_urn,
                "spaceId": target.space_id,
                "spaceName": target.space_name,
                "threadId": target.thread_id,
                "threadName": target.thread_name,
            });
            if !target.agent_version.is_empty() {
                r["spaceAgentVersion"] = json!(target.agent_version);
            }
            resolved = Some(r);
        }
        request.run_grant = Some(grant);
        guard = Some(g);
    }

    let response = if read_only {
        client.invoke(request).await
    } else {
        // Sent once: a lost answer is not resent (the broker may have acted).
        client.invoke_once(request).await.map_err(|(e, _)| e)
    };
    let redactor = SecretRedactor::new(&secrets);
    let response = response.map_err(|e| {
        OrchestratorError::Hsp(crate::host_tools::redact_secrets(e.to_string(), &secrets))
    })?;
    if let Some(error) = response.result.as_ref().and_then(|r| r.error.as_ref()) {
        use vam_spec::v1::VamErrorCode as Code;
        let status = match Code::try_from(error.code) {
            Ok(Code::InvalidArgument) => 400,
            Ok(Code::NotFound) => 404,
            Ok(Code::AlreadyExists | Code::FailedPrecondition) => 409,
            Ok(Code::PermissionDenied) => 403,
            _ => 502,
        };
        let code = format!("{:?}", Code::try_from(error.code).unwrap_or(Code::Internal));
        // The guard drops here and revokes the grant.
        return Err(Refusal::new(
            status,
            &code,
            crate::host_tools::redact_secrets(error.message.clone(), &secrets),
        )
        .into());
    }
    if let Some(guard) = guard {
        guard.disarm();
    }
    let item = response
        .result
        .and_then(|r| r.output)
        .map(|s| crate::host_tools::redact_json(crate::host_tools::struct_to_value(&s), &redactor))
        .unwrap_or(Value::Null);
    let mut answer = json!({ "tool": tool, "brokerId": broker_id, "item": item });
    if let Some(resolved) = resolved {
        answer["resolved"] = resolved;
    }
    Ok(answer)
}
