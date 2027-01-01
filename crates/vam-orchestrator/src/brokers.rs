//! Host-side vsock broker accept loops for a running session.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::daemon::DEFAULT_EGRESS_MAX_BYTES;
use crate::error::OrchestratorError;
use crate::guest_stream::GuestStreamReceiver;
use crate::manager::{resolve_session_identity, AgentIdentity};
use crate::timing::{mark_shared, SharedPhaseTimer};
use crate::tool_failure::{self, ToolFailure};
use crate::workflow::SqliteWorkflowStore;
use prost::Message;
use tokio::io::{AsyncRead, AsyncWrite};
use vam_spec::v1::VsockEnvelope;
use vam_spec::validation::reserved_builtin_tool_names;
use vam_storage::WorkspaceManager;
use vam_telemetry::TelemetryCapture;
use vam_vsock::frame::{Frame, FrameType};

/// `INVALID_ARGUMENT`. A known port-52 method whose payload does not decode.
const PORT52_INVALID_ARGUMENT: i32 = 3;
/// `UNIMPLEMENTED`. The envelope decoded, but the method is not one port 52 serves.
const PORT52_UNIMPLEMENTED: i32 = 12;

/// Handle a guest `StreamLogs` envelope on Port 52 and write the ack frame.
/// Does not touch Cedar / workflow state (locked decision 8).
pub async fn handle_stream_logs_frame<S>(
    stream: &mut S,
    env: &VsockEnvelope,
    receiver: &Arc<Mutex<GuestStreamReceiver>>,
) -> bool
where
    S: tokio::io::AsyncWrite + Unpin,
{
    let env_out = {
        let mut rx = match receiver.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        match rx.handle_vsock_envelope(env) {
            Ok(Some(out)) => out,
            Ok(None) | Err(_) => return false,
        }
    };
    let correlation_id = env_out.correlation_id;
    let mut env_bytes = Vec::new();
    let _ = prost::Message::encode(&env_out, &mut env_bytes);
    let frame_out = Frame {
        frame_type: FrameType::ControlGrpc,
        correlation_id,
        payload: bytes::Bytes::from(env_bytes),
    };
    let _ = frame_out.write_to(stream).await;
    true
}

fn port52_error_status(code: i32, message: impl Into<String>) -> vam_spec::v1::ErrorStatus {
    vam_spec::v1::ErrorStatus {
        code,
        message: message.into(),
        details: Vec::new(),
        retryable: false,
    }
}

fn port52_envelope(
    method: impl Into<String>,
    correlation_id: u32,
    payload: Vec<u8>,
    error: Option<vam_spec::v1::ErrorStatus>,
) -> VsockEnvelope {
    VsockEnvelope {
        method: method.into(),
        correlation_id,
        payload,
        error,
        trace_context: None,
    }
}

fn port52_typed_reply(
    request: &VsockEnvelope,
    response_method: &str,
    message: &impl Message,
) -> VsockEnvelope {
    let mut payload = Vec::new();
    let _ = message.encode(&mut payload);
    port52_envelope(response_method, request.correlation_id, payload, None)
}

fn port52_envelope_error(
    request: &VsockEnvelope,
    response_method: impl Into<String>,
    code: i32,
    message: impl Into<String>,
) -> VsockEnvelope {
    port52_envelope(
        response_method,
        request.correlation_id,
        Vec::new(),
        Some(port52_error_status(code, message)),
    )
}

fn malformed_method_message(method: &str) -> String {
    format!("malformed {method} request")
}

fn malformed_tool_intent_reply(request: &VsockEnvelope) -> VsockEnvelope {
    use vam_spec::v1::tool_intent_response::Disposition;
    use vam_spec::v1::ToolIntentResponse;
    let response = ToolIntentResponse {
        disposition: Disposition::Denied as i32,
        approval_request_id: None,
        error: Some(port52_error_status(
            PORT52_INVALID_ARGUMENT,
            malformed_method_message("RequestToolAuthorization"),
        )),
        capability_token: None,
        resource_envelope: None,
        replayed: None,
    };
    port52_typed_reply(request, "RequestToolAuthorizationResponse", &response)
}

fn malformed_execute_reply(request: &VsockEnvelope) -> VsockEnvelope {
    use vam_spec::v1::ExecuteHostToolResponse;
    let response = ExecuteHostToolResponse {
        text_result: String::new(),
        artifact_relpath: String::new(),
        artifact_bytes: Vec::new(),
        extra_artifacts: Vec::new(),
        error: Some(port52_error_status(
            PORT52_INVALID_ARGUMENT,
            malformed_method_message("ExecuteHostTool"),
        )),
    };
    port52_typed_reply(request, "ExecuteHostToolResponse", &response)
}

fn malformed_upload_reply(request: &VsockEnvelope) -> VsockEnvelope {
    use vam_spec::v1::UploadRunCheckpointResponse;
    let response = UploadRunCheckpointResponse {
        accepted: false,
        digest: String::new(),
        error: Some(port52_error_status(
            PORT52_INVALID_ARGUMENT,
            malformed_method_message("UploadRunCheckpoint"),
        )),
        received: 0,
        complete: false,
    };
    port52_typed_reply(request, "UploadRunCheckpointResponse", &response)
}

fn malformed_fetch_reply(request: &VsockEnvelope) -> VsockEnvelope {
    use vam_spec::v1::FetchRunCheckpointResponse;
    let response = FetchRunCheckpointResponse {
        chunk: Vec::new(),
        total_size: 0,
        last: false,
        error: Some(port52_error_status(
            PORT52_INVALID_ARGUMENT,
            malformed_method_message("FetchRunCheckpoint"),
        )),
    };
    port52_typed_reply(request, "FetchRunCheckpointResponse", &response)
}

fn malformed_commit_turn_reply(request: &VsockEnvelope) -> VsockEnvelope {
    use vam_spec::v1::CommitTurnResponse;
    let response = CommitTurnResponse {
        accepted: false,
        error: Some(port52_error_status(
            PORT52_INVALID_ARGUMENT,
            malformed_method_message("CommitTurn"),
        )),
        state: 0,
        manifest_hash: String::new(),
    };
    port52_typed_reply(request, "CommitTurnResponse", &response)
}

fn malformed_frame_reply(correlation_id: u32) -> VsockEnvelope {
    port52_envelope(
        "Error",
        correlation_id,
        Vec::new(),
        Some(port52_error_status(
            PORT52_INVALID_ARGUMENT,
            "malformed request",
        )),
    )
}

fn unknown_method_reply(request: &VsockEnvelope) -> VsockEnvelope {
    port52_envelope_error(
        request,
        format!("{}Response", request.method),
        PORT52_UNIMPLEMENTED,
        format!("unknown method {}", request.method),
    )
}

/// `Some` when this envelope must be answered with an error instead of dispatched.
///
/// A known method whose payload does not decode gets that method's response,
/// carrying `INVALID_ARGUMENT` and `malformed <method> request`. `ListAdvertisedTools`
/// and `StreamLogs` have no `ErrorStatus` field, so the status rides on the
/// envelope. Any other method gets a generic error envelope. `None` means the
/// payload decoded and the connection loop should run the method.
fn port52_rejection(env: &VsockEnvelope) -> Option<VsockEnvelope> {
    use vam_spec::v1::{
        CommitTurnRequest, ExecuteHostToolRequest, FetchRunCheckpointRequest,
        ListAdvertisedToolsRequest, LogFrame, ToolIntentRequest, UploadRunCheckpointRequest,
    };
    match env.method.as_str() {
        "CommitTurn" => {
            if CommitTurnRequest::decode(&*env.payload).is_err() {
                Some(malformed_commit_turn_reply(env))
            } else {
                None
            }
        }
        "RequestToolAuthorization" => {
            if ToolIntentRequest::decode(&*env.payload).is_err() {
                Some(malformed_tool_intent_reply(env))
            } else {
                None
            }
        }
        "ListAdvertisedTools" => {
            if ListAdvertisedToolsRequest::decode(&*env.payload).is_err() {
                Some(port52_envelope_error(
                    env,
                    "ListAdvertisedToolsResponse",
                    PORT52_INVALID_ARGUMENT,
                    malformed_method_message("ListAdvertisedTools"),
                ))
            } else {
                None
            }
        }
        "ExecuteHostTool" => {
            if ExecuteHostToolRequest::decode(&*env.payload).is_err() {
                Some(malformed_execute_reply(env))
            } else {
                None
            }
        }
        "UploadRunCheckpoint" => {
            if UploadRunCheckpointRequest::decode(&*env.payload).is_err() {
                Some(malformed_upload_reply(env))
            } else {
                None
            }
        }
        "FetchRunCheckpoint" => {
            if FetchRunCheckpointRequest::decode(&*env.payload).is_err() {
                Some(malformed_fetch_reply(env))
            } else {
                None
            }
        }
        "PullInbox" => {
            if vam_spec::v1::PullInboxRequest::decode(&*env.payload).is_err() {
                Some(port52_envelope_error(
                    env,
                    "PullInboxResponse",
                    PORT52_INVALID_ARGUMENT,
                    malformed_method_message("PullInbox"),
                ))
            } else {
                None
            }
        }
        "PostOutbox" => {
            if vam_spec::v1::PostOutboxRequest::decode(&*env.payload).is_err() {
                Some(port52_envelope_error(
                    env,
                    "PostOutboxResponse",
                    PORT52_INVALID_ARGUMENT,
                    malformed_method_message("PostOutbox"),
                ))
            } else {
                None
            }
        }
        "StreamLogs" => {
            if LogFrame::decode(&*env.payload).is_err() {
                Some(port52_envelope_error(
                    env,
                    "StreamLogsResponse",
                    PORT52_INVALID_ARGUMENT,
                    malformed_method_message("StreamLogs"),
                ))
            } else {
                None
            }
        }
        _ => Some(unknown_method_reply(env)),
    }
}

trait Port52Dispatch: Send {
    fn dispatch(
        &mut self,
        env: VsockEnvelope,
    ) -> impl std::future::Future<Output = VsockEnvelope> + Send;
}

/// Read port-52 frames until the peer closes the stream.
///
/// Every decoded request is answered. A frame that is not `ControlGrpc` is
/// skipped, and the connection stays open for the next request.
async fn serve_port52_connection<S, D>(
    mut stream: S,
    stream_logs: Option<Arc<Mutex<GuestStreamReceiver>>>,
    dispatch: &mut D,
) where
    S: AsyncRead + AsyncWrite + Unpin,
    D: Port52Dispatch,
{
    loop {
        let frame = match Frame::read_from(&mut stream).await {
            Ok(frame) => frame,
            Err(_) => break,
        };
        if frame.frame_type != FrameType::ControlGrpc {
            continue;
        }
        let env = match VsockEnvelope::decode(&*frame.payload) {
            Ok(env) => env,
            Err(_) => {
                if write_control_envelope(&mut stream, &malformed_frame_reply(frame.correlation_id))
                    .await
                    .is_err()
                {
                    break;
                }
                continue;
            }
        };
        if let Some(rejection) = port52_rejection(&env) {
            if write_control_envelope(&mut stream, &rejection)
                .await
                .is_err()
            {
                break;
            }
            continue;
        }
        if env.method == "StreamLogs" {
            if let Some(receiver) = stream_logs.as_ref() {
                let _ = handle_stream_logs_frame(&mut stream, &env, receiver).await;
            }
            continue;
        }
        let reply = dispatch.dispatch(env).await;
        if write_control_envelope(&mut stream, &reply).await.is_err() {
            break;
        }
    }
}

/// `RESOURCE_EXHAUSTED`. A reply that does not fit one vsock frame.
const PORT52_RESOURCE_EXHAUSTED: i32 = 8;

/// Write one reply frame. A reply whose encoding exceeds the frame limit is never sent (the
/// codec would refuse it and the caller would drop the connection): the guest gets an error
/// envelope for the same method and correlation id instead, and the stream stays usable.
async fn write_control_envelope<S>(stream: &mut S, envelope: &VsockEnvelope) -> std::io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    let mut payload = Vec::new();
    envelope
        .encode(&mut payload)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err.to_string()))?;
    if payload.len() > vam_vsock::frame::MAX_PAYLOAD_SIZE {
        let too_big = port52_envelope(
            envelope.method.clone(),
            envelope.correlation_id,
            Vec::new(),
            Some(port52_error_status(
                PORT52_RESOURCE_EXHAUSTED,
                format!(
                    "result exceeds the frame: {} bytes, at most {} fit",
                    payload.len(),
                    vam_vsock::frame::MAX_PAYLOAD_SIZE
                ),
            )),
        );
        payload = Vec::new();
        too_big
            .encode(&mut payload)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err.to_string()))?;
    }
    let frame = Frame {
        frame_type: FrameType::ControlGrpc,
        correlation_id: envelope.correlation_id,
        payload: bytes::Bytes::from(payload),
    };
    frame.write_to(stream).await
}

/// `PERMISSION_DENIED`.
const PORT52_PERMISSION_DENIED: i32 = 7;

const APP_SESSION_CONNECTOR_REFUSAL: &str =
    "an app session's guest code cannot call connector tools; outside actions run only after the owner confirms";

/// Guest code in an app session (`origin = 'app'`) never calls a connector tool (an MCP or
/// hosted adapter): an app session runs page-app handlers, never an agent, and its outside
/// actions are sent by vamd after the owner confirms (OA-R19). The confirm seeds the owner's
/// connector tools onto the session's catalog for that call; the guest still cannot use them.
/// Any other session, and any other tool, is decided as before. A session whose origin cannot
/// be read is treated as an app session (fail closed).
pub(crate) fn app_session_refuses(
    store: &SqliteWorkflowStore,
    session_id: &str,
    tool_name: &str,
) -> Option<ToolFailure> {
    let refused = || Some(ToolFailure::refused(APP_SESSION_CONNECTOR_REFUSAL));
    // A host session (`host_session.rs`) has no VM and no guest: nothing that arrives on a guest
    // path may speak for one, for any tool.
    if crate::host_session::is_host_session(store, session_id) {
        return refused();
    }
    let origin = store.session_origin(session_id);
    if origin.as_ref().is_ok_and(|origin| origin != "app") {
        return None;
    }
    match store.get_tool(session_id, tool_name) {
        Ok(Some(entry))
            if entry.entrypoint.starts_with("mcp:") || entry.entrypoint.starts_with("hosted:") =>
        {
            match origin {
                Ok(_) => refused(),
                Err(e) => Some(ToolFailure::Fault(format!(
                    "the session's origin could not be read: {e}"
                ))),
            }
        }
        // Any other tool, or one that is not in the catalog: the PEP decides.
        Ok(_) => None,
        Err(e) => Some(ToolFailure::Fault(format!(
            "the session's tools could not be read: {e}"
        ))),
    }
}

/// The run a guest names in a tool call's lease must be the run of the session the call arrived
/// on (tool-call binding TC-R1, TC-R2), as `run_checkpoint::bind_checkpoint_lease` checks for
/// checkpoints: host tools read "the leased run", and that is always the session's own.
/// `Some(reason)` refuses the call.
///
/// * The session has a run: a lease that names another run is refused. A lease that names no run
///   is let through as before; it reaches no run's rows.
/// * The session has no run (an app session): a lease that names any run is refused.
/// * The binding cannot be read: refused (fail closed).
pub(crate) fn lease_run_refusal(
    store: &SqliteWorkflowStore,
    session_id: &str,
    lease: Option<&vam_spec::v1::ExecutionLease>,
) -> Option<ToolFailure> {
    let named = lease
        .and_then(|l| l.run_id.as_ref())
        .map(|r| r.urn.as_str())
        .unwrap_or("");
    if named.is_empty() {
        return None;
    }
    match store.find_run_id_for_session(session_id) {
        Ok(Some(bound)) if bound == named => None,
        Ok(Some(_)) => Some(LEASE_RUN_REFUSAL.into()),
        Ok(None) => Some("the lease names a run, but this session has no run".into()),
        Err(e) => Some(ToolFailure::Fault(format!(
            "the session's run could not be read: {e}"
        ))),
    }
}

/// The refusal of a tool call whose lease names a run that is not the session's (TC-R1).
pub(crate) const LEASE_RUN_REFUSAL: &str = "the lease's run does not match this session";

/// The answer of the security check to a call stopped before the PEP.
fn intent_stopped(tool: &str, failure: &ToolFailure) -> vam_spec::v1::ToolIntentResponse {
    crate::security::denied_intent(if failure.is_fault() {
        tool_failure::check_fault(tool, failure)
    } else {
        port52_error_status(PORT52_PERMISSION_DENIED, failure.to_string())
    })
}

/// The answer of the run step to a call stopped before the host tool.
fn execute_stopped(tool: &str, failure: &ToolFailure) -> vam_spec::v1::ExecuteHostToolResponse {
    if failure.is_fault() {
        return tool_failure::run_fault(tool, failure);
    }
    tool_failure::error_response(port52_error_status(
        PORT52_PERMISSION_DENIED,
        failure.to_string(),
    ))
}

/// The guest's `RequestToolAuthorization` on port 52: [`app_session_refuses`], then the
/// session's policy.
pub(crate) fn guest_tool_intent(
    sec_ctx: &crate::security::SessionSecurityContext,
    store: &SqliteWorkflowStore,
    req: vam_spec::v1::ToolIntentRequest,
    gate: crate::connector_park::ConnectorGate,
) -> vam_spec::v1::ToolIntentResponse {
    if let Some(failure) = app_session_refuses(store, &sec_ctx.session_id, &req.tool_name) {
        return intent_stopped(&req.tool_name, &failure);
    }
    sec_ctx.handle_tool_intent_request_gated(store, req, gate)
}

struct Port52Session {
    sec_ctx: Arc<crate::security::SessionSecurityContext>,
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<crate::secrets::SecretsVault>,
    /// The call the PEP last authorized; the egress gate attaches a connection token only
    /// inside its declared shape (CN-2.3).
    call_window: Arc<vam_network::CallWindow>,
    /// The calls whose intent check refreshed the member's token, so the swap of the same call
    /// does not refresh again (CN-6.4). Keyed by the call id; shared with the egress gate.
    intent_refreshes: Arc<crate::connection_egress::IntentRefreshes>,
    skills_dir: std::path::PathBuf,
    registry: Arc<crate::host_tools::HostToolRegistry>,
    checkpoint_session: String,
    checkpoint_upload: crate::run_checkpoint::CheckpointUpload,
    committer: Arc<dyn crate::turn_commit::TurnCommitter>,
    log_heads: Arc<dyn crate::turn_commit::ThreadLogHeads>,
    layout: vam_storage::Drive9Layout,
}

impl Port52Dispatch for Port52Session {
    async fn dispatch(&mut self, env: VsockEnvelope) -> VsockEnvelope {
        use vam_spec::v1::{
            CommitTurnRequest, ExecuteHostToolRequest, FetchRunCheckpointRequest,
            ListAdvertisedToolsResponse, ToolIntentRequest, UploadRunCheckpointRequest,
        };

        match env.method.as_str() {
            "CommitTurn" => {
                // The turn is over: no tool call is running any more.
                self.call_window.clear();
                let Ok(req) = CommitTurnRequest::decode(&*env.payload) else {
                    return malformed_commit_turn_reply(&env);
                };
                let resp = crate::turn_commit::handle_commit_turn(
                    &self.store,
                    &self.committer,
                    &self.log_heads,
                    &self.checkpoint_session,
                    &req,
                )
                .await;
                port52_typed_reply(&env, "CommitTurnResponse", &resp)
            }
            "RequestToolAuthorization" => {
                // The previous call is over the moment the next one is asked for.
                self.call_window.clear();
                let Ok(req) = ToolIntentRequest::decode(&*env.payload) else {
                    return malformed_tool_intent_reply(&env);
                };
                // TC-R1: the lease's run is the session's own, before anything reads it.
                if let Some(failure) =
                    lease_run_refusal(&self.store, &self.sec_ctx.session_id, req.lease.as_ref())
                {
                    let resp = intent_stopped(&req.tool_name, &failure);
                    return port52_typed_reply(&env, "RequestToolAuthorizationResponse", &resp);
                }
                // A resumed call whose answer was lost is settled first (a verify read, or a
                // re-send of a read), then decided like any other.
                self.sec_ctx
                    .reconcile_unknown(
                        &self.store,
                        Some(self.vault.as_ref()),
                        self.registry.as_ref(),
                        &self.skills_dir,
                        &req,
                    )
                    .await;
                let (tool_name, call_id) = (req.tool_name.clone(), req.call_id.clone());
                let generation = req
                    .lease
                    .as_ref()
                    .map(|l| l.lifecycle_generation as u64)
                    .unwrap_or(1);
                // A skill that needs a connector: refused or parked before the policy decides.
                // An earlier mark for this call id (an approval wait, then the intent again) no
                // longer stands; the check below marks it again if it refreshes.
                self.intent_refreshes.clear(&call_id);
                // The run that makes the call: checked above to be this session's own.
                let run_id = req
                    .lease
                    .as_ref()
                    .and_then(|l| l.run_id.as_ref())
                    .map(|r| r.urn.clone())
                    .filter(|urn| !urn.is_empty());
                let (gate, refreshed) = crate::connector_park::precheck(
                    &self.store,
                    &self.vault,
                    &self.checkpoint_session,
                    run_id.as_deref(),
                    &tool_name,
                )
                .await;
                if refreshed {
                    self.intent_refreshes.mark(&call_id);
                }
                let resp = guest_tool_intent(&self.sec_ctx, &self.store, req, gate);
                crate::connection_egress::record_intent(
                    &self.call_window,
                    &self.store,
                    &self.checkpoint_session,
                    &tool_name,
                    &call_id,
                    generation,
                    run_id,
                    &resp,
                );
                port52_typed_reply(&env, "RequestToolAuthorizationResponse", &resp)
            }
            "ListAdvertisedTools" => {
                let tool_names = self.sec_ctx.advertised_tool_names(&self.store);
                let resp = ListAdvertisedToolsResponse { tool_names };
                port52_typed_reply(&env, "ListAdvertisedToolsResponse", &resp)
            }
            "ExecuteHostTool" => {
                let Ok(req) = ExecuteHostToolRequest::decode(&*env.payload) else {
                    return malformed_execute_reply(&env);
                };
                // TC-R2: the same binding on the execute half of the call.
                if let Some(failure) =
                    lease_run_refusal(&self.store, &self.sec_ctx.session_id, req.lease.as_ref())
                {
                    let resp = execute_stopped(&req.tool_name, &failure);
                    return port52_typed_reply(&env, "ExecuteHostToolResponse", &resp);
                }
                if let Some(failure) =
                    app_session_refuses(&self.store, &self.sec_ctx.session_id, &req.tool_name)
                {
                    let resp = execute_stopped(&req.tool_name, &failure);
                    return port52_typed_reply(&env, "ExecuteHostToolResponse", &resp);
                }
                let resp = self
                    .sec_ctx
                    .handle_execute_host_tool(
                        &self.store,
                        Some(self.vault.as_ref()),
                        self.registry.as_ref(),
                        &self.skills_dir,
                        req,
                    )
                    .await;
                port52_typed_reply(&env, "ExecuteHostToolResponse", &resp)
            }
            "UploadRunCheckpoint" => {
                let Ok(req) = UploadRunCheckpointRequest::decode(&*env.payload) else {
                    return malformed_upload_reply(&env);
                };
                let resp = self
                    .checkpoint_upload
                    .accept_chunk_with_log(&self.store, &self.checkpoint_session, &req)
                    .await;
                port52_typed_reply(&env, "UploadRunCheckpointResponse", &resp)
            }
            "FetchRunCheckpoint" => {
                let Ok(req) = FetchRunCheckpointRequest::decode(&*env.payload) else {
                    return malformed_fetch_reply(&env);
                };
                let resp = crate::run_checkpoint::fetch_run_checkpoint_chunk_with(
                    &self.store,
                    Some(&self.layout),
                    &self.checkpoint_session,
                    &req,
                );
                port52_typed_reply(&env, "FetchRunCheckpointResponse", &resp)
            }
            "PullInbox" => {
                let Ok(req) = vam_spec::v1::PullInboxRequest::decode(&*env.payload) else {
                    return port52_envelope_error(
                        &env,
                        "PullInboxResponse",
                        PORT52_INVALID_ARGUMENT,
                        malformed_method_message("PullInbox"),
                    );
                };
                let resp =
                    crate::inbox::handle_pull_inbox(&self.store, &self.checkpoint_session, &req);
                port52_typed_reply(&env, "PullInboxResponse", &resp)
            }
            "PostOutbox" => {
                let Ok(req) = vam_spec::v1::PostOutboxRequest::decode(&*env.payload) else {
                    return port52_envelope_error(
                        &env,
                        "PostOutboxResponse",
                        PORT52_INVALID_ARGUMENT,
                        malformed_method_message("PostOutbox"),
                    );
                };
                let resp = crate::outbox::handle_post_outbox(
                    &self.sec_ctx,
                    &self.store,
                    &self.checkpoint_session,
                    &req,
                );
                port52_typed_reply(&env, "PostOutboxResponse", &resp)
            }
            _ => unknown_method_reply(&env),
        }
    }
}

/// The prompt-cache key of a session: a hash of its owner, the run's agent
/// digest and the thread (falling back to the session id when the thread is
/// not known). `None` while the session has no run yet.
fn session_cache_key(
    store: &Arc<SqliteWorkflowStore>,
    session_id: &str,
    owner: &str,
) -> Option<vam_inference::CacheKey> {
    let run_id = store.find_run_id_for_session(session_id).ok().flatten()?;
    let agent_digest = store
        .get_run_spec_context(&run_id)
        .ok()
        .and_then(|(spec_json, _, _)| spec_json)
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .and_then(|spec| spec.agent_ref.and_then(|r| r.digest).map(|d| d.hex_hash))
        .unwrap_or_default();
    let thread = crate::run_checkpoint::thread_scope_for_session(store, session_id, &run_id)
        .map(|(_, thread_ref)| thread_ref)
        .unwrap_or_else(|_| session_id.to_string());
    Some(vam_inference::CacheKey::derive(
        owner,
        &agent_digest,
        &thread,
    ))
}

#[allow(clippy::too_many_arguments)] // flat parameter list is the established call shape; a params struct would change callers
pub async fn spawn_session_brokers(
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<crate::secrets::SecretsVault>,
    workspace_manager: Arc<WorkspaceManager>,
    session_id: String,
    workspace_id: String,
    timer: Option<SharedPhaseTimer>,
    host_listener: vam_vsock::HostListener,
    host_listener_53: vam_vsock::HostListener,
    host_listener_54: vam_vsock::HostListener,
    host_listener_55: vam_vsock::HostListener,
    telemetry_capture: TelemetryCapture,
    session_ca: Arc<vam_network::tls_ca::SessionCa>,
) -> Result<(), OrchestratorError> {
    // Fails closed for a session that belongs to a run: no brokers without the
    // run's agent. Only a session with no run may be `Unresolved`.
    let identity = resolve_session_identity(&store, &session_id, &workspace_id)?;
    let vault = Arc::new(vault.for_session());
    if matches!(identity, AgentIdentity::Unresolved) {
        eprintln!(
            "[orchestrator] WARN session {session_id} workspace={workspace_id} has unresolved agent identity; using builtins-only"
        );
    }
    let agent_urn = identity.principal_urn().to_string();
    let resolved_principal = identity.as_resolved().map(str::to_string);
    let mut resolved =
        crate::security::resolve_session_policy(&store, &session_id, identity.as_resolved())?;
    if matches!(identity, AgentIdentity::Unresolved) {
        resolved.cedar = crate::security::DEFAULT_BUILTIN_FALLBACK_POLICY.to_string();
        resolved.warning = Some(format!(
            "unresolved agent identity for workspace '{workspace_id}'; using builtins-only"
        ));
    }
    crate::security::surface_policy_resolution(&store, &session_id, &agent_urn, &resolved);

    let budget_cost = store.session_money_limit(&session_id);

    let mut budget = vam_inference::SessionBudget::new(budget_cost);
    let session_owner = store.session_owner_user_id(&session_id).unwrap_or_default();
    if !session_owner.is_empty() {
        budget = budget.with_user_id(session_owner.clone());
    }
    let budget = Arc::new(budget);
    store.register_session_budget(&session_id, budget.clone());

    let mut sec_ctx = crate::security::SessionSecurityContext::new(
        session_id.clone(),
        agent_urn.clone(),
        &resolved.cedar,
        vam_security::PolicyMode::Enforce,
        1,
        // Derived from the node's session master (never in source); fails closed
        // when the node keys are not installed.
        crate::signing::session_signing_key(&session_id)
            .map_err(|e| OrchestratorError::Core(format!("session signing key: {e}")))?,
        None,
        budget.clone(),
    )?
    .with_policy_mode(resolved.mode);
    // A run of a shared App also runs under that App's limit, for tools, files and egress.
    let app_limit = app_limit_for_session(&store, &session_id)?;
    if let Some(gate) = &app_limit {
        sec_ctx = sec_ctx.with_app_limit(gate.clone());
    }
    // ... and under its switches (spec AS2): generated forbids, one gate per reason, also when
    // the App has no limit. Tools and files only; egress is the limit's alone.
    for gate in app_switch_gates(&store, &session_id)? {
        sec_ctx = sec_ctx.with_app_limit(gate);
    }
    sec_ctx.configure_pep_telemetry(telemetry_capture, workspace_manager.chunk_store().clone());
    let sec_ctx = Arc::new(sec_ctx);

    let advertised = sec_ctx.advertised_tool_names(&store);
    eprintln!(
        "[orchestrator] session {session_id} spawn principal={agent_urn} policy_urn={} resolution={:?} monitored_tools={:?} advertised_tools={:?}",
        resolved.policy_urn.as_deref().unwrap_or("-"),
        resolved.kind,
        resolved.monitored_tools,
        advertised
    );
    if resolved.skill_ref_count > 0 {
        let only_builtins = !advertised.is_empty()
            && advertised
                .iter()
                .all(|name| reserved_builtin_tool_names().contains(&name.as_str()));
        if only_builtins || advertised.is_empty() {
            eprintln!(
                "[orchestrator] WARN session {session_id} advertises only builtin tools despite {} skill_refs (principal={agent_urn})",
                resolved.skill_ref_count
            );
        }
    }

    let run_id = store
        .find_run_id_for_session(&session_id)
        .ok()
        .flatten()
        .unwrap_or_else(|| session_id.clone());
    let guest_stream = Arc::new(Mutex::new(
        GuestStreamReceiver::new(
            &session_id,
            &run_id,
            Some(workspace_manager.chunk_store().clone()),
            Some(store.clone()),
        )
        .with_capture(telemetry_capture),
    ));

    let call_window = Arc::new(vam_network::CallWindow::new());
    let call_window_52 = call_window.clone();
    let call_window_53 = call_window.clone();
    let call_window_54 = call_window;
    let intent_refreshes = Arc::new(crate::connection_egress::IntentRefreshes::new());
    let intent_refreshes_52 = intent_refreshes.clone();
    let intent_refreshes_54 = intent_refreshes;
    let session_id_clone_52 = session_id.clone();
    let store_clone_52 = store.clone();
    let sec_ctx_clone_52 = sec_ctx.clone();
    let vault_clone_52 = vault.clone();
    let skills_dir_52 = workspace_manager
        .layout()
        .session_dir(&session_id)
        .join("materialized/skills");
    let host_registry = Arc::new(crate::host_tools_fixtures::registry_for_node(
        installed_mock_scripts().is_some(),
    ));
    let guest_stream_52 = guest_stream.clone();
    let layout_52 = workspace_manager.layout().clone();
    let recorder = Arc::new(crate::thread_recorder::ThreadRecorder::new(
        session_id.clone(),
        store.clone(),
        workspace_manager.layout().clone(),
    ));
    store.register_thread_recorder(&session_id, recorder.clone());
    let committer = crate::turn_commit::committer_for(&workspace_manager, &store);
    tokio::spawn(async move {
        eprintln!(
            "[orchestrator] Host PEP listening on Port 52 for session {}...",
            session_id_clone_52
        );
        while let Ok(stream) = host_listener.accept().await {
            let sec_ctx_inner = sec_ctx_clone_52.clone();
            let store_inner = store_clone_52.clone();
            let heads_inner: Arc<dyn crate::turn_commit::ThreadLogHeads> =
                Arc::new(crate::thread_recorder::RecorderHeads {
                    store: store_clone_52.clone(),
                });
            let vault_inner = vault_clone_52.clone();
            let skills_dir_inner = skills_dir_52.clone();
            let registry_inner = host_registry.clone();
            let guest_stream_inner = guest_stream_52.clone();
            let checkpoint_session = session_id_clone_52.clone();
            let layout_inner = layout_52.clone();
            let committer_inner = committer.clone();
            let call_window_inner = call_window_52.clone();
            let intent_refreshes_inner = intent_refreshes_52.clone();
            tokio::spawn(async move {
                let mut session = Port52Session {
                    sec_ctx: sec_ctx_inner,
                    store: store_inner,
                    vault: vault_inner,
                    call_window: call_window_inner,
                    intent_refreshes: intent_refreshes_inner,
                    skills_dir: skills_dir_inner,
                    registry: registry_inner,
                    checkpoint_session,
                    checkpoint_upload: crate::run_checkpoint::CheckpointUpload::default(),
                    committer: committer_inner,
                    log_heads: heads_inner,
                    layout: layout_inner,
                };
                serve_port52_connection(stream, Some(guest_stream_inner), &mut session).await;
            });
        }
        call_window_52.clear();
        eprintln!(
            "[orchestrator] Host PEP accept loop terminated for session {}",
            session_id_clone_52
        );
    });

    let session_id_clone_53 = session_id.clone();
    let budget_clone_53 = budget.clone();
    let vault_clone_53 = vault.clone();
    let sec_ctx_clone_53 = sec_ctx.clone();
    let store_clone_53 = store.clone();
    // Secrets and connections are read as this principal: the owner for a personal run, the App
    // itself for a shared-App run. The owner still owns the session and its budget.
    let secret_principal = store
        .session_secret_principal(&session_id)
        .unwrap_or_default();
    let session_owner_53 = secret_principal.clone();
    let chunk_store_inf = workspace_manager.chunk_store().clone();
    let capture_inf = telemetry_capture;
    let recorder_53 = recorder.clone();
    let session_owner_cache = session_owner.clone();
    tokio::spawn(async move {
        use std::sync::Arc;
        use vam_inference::{AdvertisedToolsProvider, InferenceBrokerServer};

        use crate::secrets::VaultSecretLookup;

        struct SessionAdvertisedTools {
            sec_ctx: Arc<crate::security::SessionSecurityContext>,
            store: Arc<SqliteWorkflowStore>,
            call_window: Arc<vam_network::CallWindow>,
        }

        impl std::fmt::Debug for SessionAdvertisedTools {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct("SessionAdvertisedTools")
                    .finish_non_exhaustive()
            }
        }

        impl AdvertisedToolsProvider for SessionAdvertisedTools {
            fn advertised_tool_names(&self) -> Vec<String> {
                // Asked once at the start of every inference request: the model is thinking
                // again, so the tool call that was running is over (CN-2.3, open question 1).
                self.call_window.clear();
                self.sec_ctx.advertised_tool_names(&self.store)
            }
        }

        // The session's snapshot of the shared list: a record changed later applies to sessions
        // that start after it (MR-R6).
        let catalog = store_clone_53.model_catalog();
        let secrets = Arc::new(
            VaultSecretLookup::new(vault_clone_53)
                .with_caller(session_owner_53)
                .with_audit(store_clone_53.clone(), session_id_clone_53.clone()),
        );
        let advertised = Arc::new(SessionAdvertisedTools {
            sec_ctx: sec_ctx_clone_53,
            store: store_clone_53.clone(),
            call_window: call_window_53,
        });

        let store_inf = store_clone_53.clone();
        let session_id_inf = session_id_clone_53.clone();
        let catalog_inf = catalog.clone();
        let inf_cb: vam_inference::InferenceCompletionCallback = Arc::new(
            move |model,
                  provider,
                  prompt_tokens,
                  completion_tokens,
                  duration_ms,
                  spend_micro,
                  assistant_text,
                  tool_calls_json,
                  cache,
                  extras| {
                let bound_run = store_inf
                    .find_run_id_for_session(&session_id_inf)
                    .ok()
                    .flatten();
                // Which model served the call, for the run's receipt. Evidence
                // only: the host of the catalog entry's endpoint, never more.
                if let Some(bound) = bound_run.as_deref() {
                    let host = catalog_inf
                        .get(model)
                        .map(|entry| crate::run_facts::endpoint_host(&entry.endpoint))
                        .unwrap_or_default();
                    let model_id = catalog_inf.pricing_record_id(model).unwrap_or_default();
                    if let Err(error) =
                        store_inf.record_model_usage(&crate::run_facts::ModelUsage {
                            run_id: bound,
                            model_id: &model_id,
                            model,
                            provider,
                            endpoint_host: &host,
                            prompt_tokens,
                            completion_tokens,
                            cost_micro: spend_micro.unwrap_or(0),
                            cache_read_tokens: if cache.unknown { 0 } else { cache.read },
                            cache_write_tokens: if cache.unknown { 0 } else { cache.written },
                            cache_reported: !cache.unknown,
                            role: extras.role.as_deref().unwrap_or("main"),
                            review: extras.review.as_deref(),
                        })
                    {
                        tracing::warn!(run_id = bound, %error, "could not record the served model");
                    }
                }
                let run_id = bound_run.unwrap_or_else(|| session_id_inf.clone());

                let outcome = crate::pep_capture::capture_redacted_text(
                    capture_inf,
                    Some(&chunk_store_inf),
                    assistant_text,
                );
                let tool_calls = crate::pep_capture::capture_redacted_text(
                    capture_inf,
                    Some(&chunk_store_inf),
                    tool_calls_json,
                );

                if let Ok(payload) = crate::events::inference_completed_json(
                    &run_id,
                    0,
                    model,
                    provider,
                    prompt_tokens,
                    completion_tokens,
                    duration_ms,
                    spend_micro,
                    outcome.preview.as_deref(),
                    tool_calls.preview.as_deref(),
                    outcome.cas_digest.as_deref(),
                    tool_calls.cas_digest.as_deref(),
                    cache,
                    extras,
                ) {
                    let _ = store_inf.append_outbox_event(
                        &run_id,
                        crate::events::TYPE_INFERENCE_COMPLETED,
                        &payload,
                    );
                }
            },
        );

        // Host-derived cache key: owner, agent digest and thread, hashed. It
        // is resolved when the first request arrives (the run and thread may
        // not exist when the broker is built) and never comes from the guest.
        let cache_key_source: vam_inference::CacheKeySource = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            let owner = session_owner_cache.clone();
            let resolved: Arc<std::sync::OnceLock<vam_inference::CacheKey>> =
                Arc::new(std::sync::OnceLock::new());
            Arc::new(move || {
                if let Some(key) = resolved.get() {
                    return Some(key.clone());
                }
                let key = session_cache_key(&store, &session_id, &owner)?;
                Some(resolved.get_or_init(|| key).clone())
            })
        };

        // The run's adapter switches, read per request from its stored harness. The
        // guest cannot set or read them.
        let harness_source: vam_inference::HarnessSource = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            Arc::new(move || {
                crate::thread_recorder::session_harness(&store, &session_id)
                    .map(|h| h.adapter)
                    .unwrap_or_default()
            })
        };

        // The host plan note (ledger views LV2), read per request from the run's stored harness
        // and its thread board.
        let ledger_note_source: vam_inference::LedgerNoteSource = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            Arc::new(move || {
                crate::ledger_note::note_for_session(&store, &session_id).map_err(|e| e.to_string())
            })
        };

        // The memory note (ME-R411), read per request from the run's row.
        let memory_note_source: vam_inference::MemoryNoteSource = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            Arc::new(move || {
                crate::suggested_memories::note_for_session(&store, &session_id)
                    .map_err(|e| e.to_string())
            })
        };

        let store_trace = store_clone_53.clone();
        let session_id_trace = session_id_clone_53.clone();
        let mock_trace_cb: vam_inference::MockTraceCallback =
            Arc::new(move |trace: &vam_inference::MockTrace| {
                let run_id = store_trace
                    .find_run_id_for_session(&session_id_trace)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| session_id_trace.clone());
                let (event_type, payload) = mock_trace_event(trace);
                crate::trajectory::append_trajectory_event(
                    &store_trace,
                    &run_id,
                    event_type,
                    &payload,
                );
            });

        // AR-4.8: the run's own switch and the operator allowlist decide, per request, whether a
        // failing model may give way to another; the one switch is written as `model.fallback`.
        let fallback_source: vam_inference::FallbackSource = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            Arc::new(move || store.fallback_plan_for_session(&session_id))
        };
        let fallback_notice: vam_inference::FallbackCallback = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            Arc::new(move |switch: &vam_inference::ModelFallback| {
                let run_id = store
                    .find_run_id_for_session(&session_id)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| session_id.clone());
                crate::events::append_run_event(
                    &store,
                    &run_id,
                    crate::events::TYPE_MODEL_FALLBACK,
                    &crate::events::model_fallback_payload(switch),
                );
            })
        };

        // `budget.hit` (spend): the first refusal of a run is recorded; later ones add nothing.
        let budget_refusal_cb: vam_inference::BudgetRefusalCallback = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            Arc::new(move || {
                if let Ok(Some(run_id)) = store.find_run_id_for_session(&session_id) {
                    if let Err(error) = store.record_spend_budget_hit(&run_id) {
                        tracing::warn!(run_id, %error, "budget.hit not recorded");
                    }
                }
            })
        };

        // Judge-advisor JA1: the run's model and roles, read per request from the stored run. A
        // role's failed call is still a row on the receipt (0 tokens) under that role.
        let role_source: vam_inference::RoleSource = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            Arc::new(move || store.role_plan_for_session(&session_id))
        };
        let role_failure: vam_inference::RoleFailureCallback = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            let catalog = catalog.clone();
            Arc::new(move |model: &str, provider: &str, role: &str| {
                let Ok(Some(run_id)) = store.find_run_id_for_session(&session_id) else {
                    return;
                };
                let host = catalog
                    .get(model)
                    .map(|entry| crate::run_facts::endpoint_host(&entry.endpoint))
                    .unwrap_or_default();
                let model_id = catalog.pricing_record_id(model).unwrap_or_default();
                if let Err(error) = store.record_model_usage(&crate::run_facts::ModelUsage {
                    run_id: &run_id,
                    model_id: &model_id,
                    model,
                    provider,
                    endpoint_host: &host,
                    prompt_tokens: 0,
                    completion_tokens: 0,
                    cost_micro: 0,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    cache_reported: false,
                    role,
                    // A failed judge call reads as `error` on the receipt (JA-R27, JA-R28).
                    review: (role == vam_inference::ROLE_JUDGE).then_some("error"),
                }) {
                    tracing::warn!(run_id, %error, "could not record the failed role call");
                }
            })
        };

        // Judge-advisor JA4: each document reader call is a `reader` row on the receipt, priced
        // from the reader's record (JA-R34). The broker already charged the budget; the exchange
        // observer and the thread recorder never see these calls.
        let role_usage: vam_inference::RoleUsageCallback = {
            let store = store_clone_53.clone();
            let session_id = session_id_clone_53.clone();
            let catalog = catalog.clone();
            Arc::new(move |usage: &vam_inference::RoleUsage| {
                let Ok(Some(run_id)) = store.find_run_id_for_session(&session_id) else {
                    return;
                };
                let host = catalog
                    .get(&usage.model)
                    .map(|entry| crate::run_facts::endpoint_host(&entry.endpoint))
                    .unwrap_or_default();
                let model_id = catalog.pricing_record_id(&usage.model).unwrap_or_default();
                if let Err(error) = store.record_model_usage(&crate::run_facts::ModelUsage {
                    run_id: &run_id,
                    model_id: &model_id,
                    model: &usage.model,
                    provider: &usage.provider,
                    endpoint_host: &host,
                    prompt_tokens: usage.prompt_tokens,
                    completion_tokens: usage.completion_tokens,
                    cost_micro: usage.cost_micro,
                    cache_read_tokens: if usage.cache.unknown {
                        0
                    } else {
                        usage.cache.read
                    },
                    cache_write_tokens: if usage.cache.unknown {
                        0
                    } else {
                        usage.cache.written
                    },
                    cache_reported: !usage.cache.unknown && usage.prompt_tokens > 0,
                    role: &usage.role,
                    review: None,
                }) {
                    tracing::warn!(run_id, %error, "could not record the reader call");
                }
            })
        };

        let mut broker = InferenceBrokerServer::with_advertised_tools(
            catalog,
            budget_clone_53,
            secrets,
            Some(advertised),
        )
        .with_fallback(fallback_source, Some(fallback_notice))
        .with_roles(role_source, Some(role_failure), Some(role_usage))
        .with_cache_key_source(cache_key_source)
        .with_harness_source(harness_source)
        .with_ledger_note_source(ledger_note_source)
        .with_memory_note_source(memory_note_source)
        .with_completion_callback(inf_cb)
        .with_budget_refusal_callback(budget_refusal_cb)
        // HH7: the run's token ceilings, checked before each call.
        .with_spend_limit(Arc::new(crate::spend_limit::SessionSpendLimit::new(
            store_clone_53.clone(),
            session_id_clone_53.clone(),
        )))
        .with_mock_trace_callback(mock_trace_cb)
        .with_exchange_observer(recorder_53);
        if let Some(scripts) = installed_mock_scripts() {
            broker = broker.with_mock_scripts(scripts);
        }
        // Process-guest nodes serve mock-model only, whatever a guest asks for.
        #[cfg(feature = "process-guest")]
        if crate::process_mode::is_active() {
            broker = broker.with_only_model(crate::process_mode::ONLY_MODEL);
        }
        let broker_server = Arc::new(broker);
        eprintln!(
            "[orchestrator] Inference Broker listening on Port 53 for session {}...",
            session_id_clone_53
        );

        while let Ok(stream) = host_listener_53.accept().await {
            let broker_server_clone = broker_server.clone();
            tokio::spawn(async move {
                broker_server_clone.handle_connection(stream).await;
            });
        }
        eprintln!(
            "[orchestrator] Inference Broker accept loop terminated for session {}",
            session_id_clone_53
        );
    });

    let session_mode = resolved.mode;
    let app_limit_54 = app_limit.clone();
    let session_id_clone_54 = session_id.clone();
    let vault_clone_54 = vault.clone();
    let store_clone_54 = store.clone();
    let session_owner_54 = secret_principal;
    store.register_session_ca(&session_id, Arc::clone(&session_ca));
    let session_ca_for_proxy = session_ca;
    // An app session (started for a page-app call, AP-R49) gets no egress grant: no owner secret
    // binding and an authorizer that allows nothing.
    let app_session = store
        .session_origin(&session_id)
        .map(|origin| origin == "app")
        // Fail closed: a session whose origin cannot be read gets no egress grant.
        .unwrap_or(true);
    tokio::spawn(async move {
        let egress_bindings = if app_session {
            Vec::new()
        } else {
            vault_clone_54
                .session_egress_bindings_for_caller(&session_owner_54)
                .unwrap_or_else(|e| {
                    eprintln!(
                        "[orchestrator] failed to load egress secret bindings for session {}: {}",
                        session_id_clone_54, e
                    );
                    Vec::new()
                })
        };
        let live_bindings = (!app_session).then(|| {
            crate::secrets::live_egress_bindings(
                vault_clone_54.clone(),
                session_owner_54.clone(),
                egress_bindings.clone(),
            )
        });
        // The sites a session may reach are fixed here. A secret saved later opens none (CH-R141).
        let allowed_domains = crate::secrets::broker_allowed_domains(&egress_bindings);
        let authorizer = if app_session {
            SessionEgressAuthorizer::deny_all()
        } else {
            SessionEgressAuthorizer::build(
                &store_clone_54,
                &session_id_clone_54,
                resolved_principal.as_deref(),
                session_mode,
                &allowed_domains,
            )
        }
        .with_app_limit(app_limit_54)
        .with_live_task_allows(store_clone_54.clone(), session_id_clone_54.clone());
        eprintln!(
            "[orchestrator] Egress Broker session {} bindings={} allowed_domains={:?}",
            session_id_clone_54,
            egress_bindings.len(),
            allowed_domains
        );

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let test_override = egress_test_override();
        let allowed_ports = test_override
            .as_ref()
            .map(|hook| hook.allowed_ports.clone())
            .unwrap_or_default();
        let initial_snap = vam_spec::v1::NetworkPolicySnapshot {
            session_id: session_id_clone_54.clone(),
            policy_generation: 1,
            compiled_at_timestamp: now,
            policy: Some(vam_spec::v1::NetworkPolicy {
                mode: vam_spec::v1::NetworkMode::Brokered as i32,
                max_egress_bps: 0,
                max_ingress_bps: 0,
                max_packet_rate_pps: 0,
                // Hosts are decided by the session egress policy, not this list.
                allowed_domains: vec![],
                allowed_cidr_destinations: vec![],
                allowed_ports,
            }),
            resolved_allowed_ips: vec![],
        };
        let policy_container = Arc::new(vam_network::ActivePolicyContainer::new(initial_snap));
        let connection_source = Arc::new(
            crate::connection_egress::SessionConnectionSource::new(
                call_window_54,
                store_clone_54.clone(),
                vault_clone_54.clone(),
                session_id_clone_54.clone(),
                session_owner_54.clone(),
            )
            .with_intent_refreshes(intent_refreshes_54),
        );
        let signatures = vault_clone_54.signatures().clone();
        let sent_tokens = vault_clone_54.sent_tokens().clone();
        let secret_provider = Arc::new(
            crate::secrets::VaultSecretProvider::new(vault_clone_54)
                .with_caller(session_owner_54)
                .with_audit(store_clone_54.clone(), session_id_clone_54.clone()),
        );
        let bindings = Arc::new(std::sync::Mutex::new(egress_bindings));

        let store_egress = store_clone_54.clone();
        let session_id_egress = session_id_clone_54.clone();
        let principal_egress = resolved_principal.clone();
        let denials_egress = EgressDenialCache::default();
        let egress_cb: vam_network::EgressDecisionCallback =
            Arc::new(move |domain, port, disposition, policy_id| {
                let blocked = disposition.eq_ignore_ascii_case("DENY")
                    || disposition.eq_ignore_ascii_case("BLOCK")
                    || disposition.eq_ignore_ascii_case("DENIED");
                // The denial is built from the session binding and the host's own rules; the
                // host name is the guest's and is only ever a normalized, capped subject.
                let denial = blocked
                    .then(|| {
                        denials_egress.denial(
                            &store_egress,
                            &session_id_egress,
                            principal_egress.as_deref(),
                            domain,
                            policy_id,
                        )
                    })
                    .flatten();
                crate::events::append_egress_decided_with_denial(
                    &store_egress,
                    &session_id_egress,
                    domain,
                    port,
                    disposition,
                    policy_id,
                    denial.as_ref(),
                );
                if blocked {
                    let ocsf = vam_telemetry::ocsf::from_egress_block(
                        &session_id_egress,
                        domain,
                        port as u16,
                        policy_id,
                    );
                    crate::egress::emit_ocsf(&ocsf);
                }
            });

        let mut gate = vam_network::BrokerGate::new(policy_container, secret_provider, bindings)
            .with_authorizer(Arc::new(authorizer))
            .with_decision_callback(egress_cb)
            .with_connection_tokens(connection_source)
            .with_passthrough_hosts(installed_passthrough_hosts())
            .with_max_egress_bytes(installed_egress_max_bytes())
            .with_signatures(signatures)
            .with_sent_tokens(sent_tokens);
        if let Some(read) = live_bindings {
            gate = gate.with_live_bindings(read);
        }
        // TEST ONLY (process-guest builds): `graph.microsoft.com` is answered by the runner's
        // loopback Graph mock. The code does not exist in any other build.
        #[cfg(feature = "process-guest")]
        if let Some(base) = crate::process_mode::graph_endpoint() {
            gate = gate.with_upstream_redirect("graph.microsoft.com", base.as_str());
        }
        // TEST ONLY (process-guest builds): each company host a connector binding reaches is
        // answered by that company's loopback listener (`rest:<origin>` seam keys, CN-6.4). The
        // host still passes the egress authorizer and the connection envelope.
        #[cfg(feature = "process-guest")]
        for (host, base) in crate::process_mode::rest_endpoints() {
            gate = gate.with_upstream_redirect(&host, base.as_str());
        }
        if let Some(hook) = test_override {
            gate = gate.with_resolver(hook.resolver);
            if hook.exempt_ip_deny {
                gate = gate.with_ip_deny_exemption();
            }
        }
        #[cfg(feature = "process-guest")]
        let fixture = installed_egress_fixture();
        #[cfg(feature = "process-guest")]
        if let Some(fixture) = &fixture {
            gate =
                gate.with_fixture_origin(vam_network::proxy::fixture::FIXTURE_HOST, fixture.addr());
        }
        let gate = Arc::new(gate);
        let broker_server = Arc::new(vam_network::EgressBrokerServer::shared(Arc::clone(&gate)));
        let proxy_gate: Arc<dyn vam_network::EgressGate> =
            Arc::clone(&gate) as Arc<dyn vam_network::EgressGate>;
        let proxy_ca = session_ca_for_proxy;
        let session_id_55 = session_id_clone_54.clone();
        tokio::spawn(async move {
            eprintln!(
                "[orchestrator] Egress proxy listening on Port 55 for session {session_id_55}..."
            );
            while let Ok(stream) = host_listener_55.accept().await {
                let gate = Arc::clone(&proxy_gate);
                let ca = Arc::clone(&proxy_ca);
                let session_id_conn = session_id_55.clone();
                #[cfg(feature = "process-guest")]
                let fixture = fixture.clone();
                tokio::spawn(async move {
                    #[cfg(feature = "process-guest")]
                    let served = match &fixture {
                        Some(fixture) => {
                            vam_network::proxy::serve_proxy_with_fixture(
                                stream,
                                gate,
                                Some(ca),
                                fixture,
                            )
                            .await
                        }
                        None => vam_network::proxy::serve_proxy(stream, gate, Some(ca)).await,
                    };
                    #[cfg(not(feature = "process-guest"))]
                    let served = vam_network::proxy::serve_proxy(stream, gate, Some(ca)).await;
                    if let Err(err) = served {
                        eprintln!(
                                    "[orchestrator] port 55 proxy ended for session {session_id_conn}: {err}"
                                );
                    }
                });
            }
            eprintln!(
                "[orchestrator] Egress proxy accept loop terminated for session {session_id_55}"
            );
        });
        eprintln!(
            "[orchestrator] Egress Broker listening on Port 54 for session {}...",
            session_id_clone_54
        );

        while let Ok(stream) = host_listener_54.accept().await {
            let broker_server_clone = broker_server.clone();
            tokio::spawn(async move {
                broker_server_clone.handle_connection(stream).await;
            });
        }
        eprintln!(
            "[orchestrator] Egress Broker accept loop terminated for session {}",
            session_id_clone_54
        );
    });

    mark_shared(&timer, "broker_setup");
    Ok(())
}

/// The typed denial of each refused host of one session, built once. A guest that retries a
/// refused host gets the same denial (and the same `decision_ref`) and does not write a row per
/// attempt; the cache holds at most [`EGRESS_DENIAL_HOSTS`] hosts, and a later host gets a denial
/// built each time (without a stored row past the cap).
#[derive(Default)]
struct EgressDenialCache {
    seen: std::sync::Mutex<std::collections::HashMap<String, Option<vam_spec::v1::Denial>>>,
}

const EGRESS_DENIAL_HOSTS: usize = crate::denials::MAX_DENIAL_ROWS_PER_SESSION;

impl EgressDenialCache {
    fn denial(
        &self,
        store: &SqliteWorkflowStore,
        session_id: &str,
        principal_urn: Option<&str>,
        host: &str,
        policy_label: &str,
    ) -> Option<vam_spec::v1::Denial> {
        let key = format!("{}\u{0}{policy_label}", host.trim().to_ascii_lowercase());
        if let Ok(seen) = self.seen.lock() {
            if let Some(known) = seen.get(&key) {
                return known.clone();
            }
            if seen.len() >= EGRESS_DENIAL_HOSTS {
                // Over the cap: still explain the refusal, but write no new row.
                drop(seen);
                return crate::denials::egress_denial_without_row(
                    store,
                    session_id,
                    principal_urn,
                    host,
                    policy_label,
                );
            }
        }
        let built =
            crate::denials::egress_denial(store, session_id, principal_urn, host, policy_label);
        if let Ok(mut seen) = self.seen.lock() {
            seen.insert(key, built.clone());
        }
        built
    }
}

/// Where a host rule came from, for the rule name on `egress.decided`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EgressRuleOrigin {
    /// The pinned agent's `internet` permissions.
    Agent,
    /// A legacy session: the secrets' own `allowed_destinations`.
    SecretDestination,
}

/// The session's `EgressRequest` policy, evaluated for every host the guest
/// asks to reach on port 54 and port 55 (AX-5.3d).
///
/// `BrokerGate` consults it only after DNS and the platform IP floor, so it can
/// narrow what the floor allows and never widen it. Secret injection is a
/// separate check against each secret's own `allowed_destinations`; an agent
/// allow rule does not touch it. The authorizer fails closed: a policy that
/// could not be built, or that errors at evaluation, denies.
pub(crate) struct SessionEgressAuthorizer {
    /// `None` when the policy could not be built.
    policy: Option<String>,
    origin: EgressRuleOrigin,
    /// The App's limit, when the run is a shared App's. It only ever denies.
    app_limit: Option<Arc<vam_security::app_limit::AppLimitGate>>,
    /// The agent's owner can allow a host its default refuses: a permissions agent that is not a
    /// marketplace install. Read once at build; it only words the guest-facing refusal.
    owner_can_allow: bool,
    /// Whether an org admin allowed this exact host for the session for one task (GN5). Only a
    /// permissions-mode session that is not an app session has one.
    task_allows: Option<TaskAllows>,
}

/// Looks up the hosts an org admin allowed for a session, by exact name.
type TaskAllows = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The rule an allow for one task is reported under (`egress.decided` `policyId`).
pub(crate) const TASK_ALLOW_RULE: &str = "task-only allow (org admin)";

/// The limit of the shared App a session's run belongs to, if it has one. A stored limit that no
/// longer builds is an error: the session does not start without its limit.
pub(crate) fn app_limit_for_session(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<Option<Arc<vam_security::app_limit::AppLimitGate>>, OrchestratorError> {
    let Some(run_id) = store.find_run_id_for_session(session_id)? else {
        return Ok(None);
    };
    let Some(app_id) = store.run_app_id(&run_id)? else {
        return Ok(None);
    };
    let Some(text) = store.current_app_limit_text(&app_id)? else {
        return Ok(None);
    };
    vam_security::app_limit::AppLimitGate::new(&app_id, &text)
        .map(|gate| Some(Arc::new(gate)))
        .map_err(|e| OrchestratorError::Core(format!("App limit of {app_id} is unusable: {e}")))
}

/// The App switch gates of a session's run (AS-R24 to AS-R26): none for a run that is not a
/// shared App's or carries no stamped switches. A stamp that cannot be read, or a generated set
/// that does not build, is an error: the session does not start without its switches.
pub(crate) fn app_switch_gates(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<Vec<Arc<vam_security::app_limit::AppLimitGate>>, OrchestratorError> {
    let Some(run_id) = store.find_run_id_for_session(session_id)? else {
        return Ok(Vec::new());
    };
    let Some(app_id) = store.run_shared_app_id(&run_id)? else {
        return Ok(Vec::new());
    };
    let (spec_json, _, _) = store.get_run_spec_context(&run_id)?;
    let spec = spec_json
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .ok_or_else(|| OrchestratorError::Core(format!("run spec of {run_id} is unreadable")))?;
    // A catalog that cannot be read stops the session: an empty one would drop every
    // tools forbid for the session's lifetime.
    let catalog: Vec<(String, i32)> = store
        .get_tool_catalog(session_id)?
        .into_iter()
        .map(|e| (e.tool_name, e.side_effect))
        .collect();
    switch_gates_from_spec(&run_id, &app_id, &spec, &catalog)
}

/// Builds the switch gates from the record stamped on the run spec only (AS-R20): the App's
/// current record is never read here, so a resume keeps the switches the run started with.
/// A run with no stamped record (started before switches existed) gets no switch gates.
pub(crate) fn switch_gates_from_spec(
    run_id: &str,
    app_id: &str,
    spec: &vam_spec::v1::RunSpec,
    catalog: &[(String, i32)],
) -> Result<Vec<Arc<vam_security::app_limit::AppLimitGate>>, OrchestratorError> {
    let Some(record) = spec
        .inputs
        .as_ref()
        .and_then(|i| i.fields.get(crate::app_surface::INPUT_KEY))
        .and_then(|v| match v.kind.as_ref() {
            Some(prost_types::value::Kind::StructValue(s)) => {
                Some(vam_spec::harness::struct_to_json(s))
            }
            _ => None,
        })
    else {
        return Ok(Vec::new());
    };
    let (surface, _) = crate::app_surface::Surface::from_record(&record)
        .map_err(|e| OrchestratorError::Core(format!("App switches of run {run_id}: {e}")))?;
    // TC-R5: `forbids` leaves out a name it cannot write into a policy. Such a tool would run
    // with no `tools` forbid, so the session does not start with one in its catalog.
    if let Some((name, _)) = catalog
        .iter()
        .find(|(name, _)| !crate::app_surface::policy_safe_name(name))
    {
        return Err(OrchestratorError::Core(format!(
            "App switches of {app_id}: tool name {name:?} cannot be written into a policy"
        )));
    }
    surface
        .forbids(app_id, catalog)
        .into_iter()
        .map(|(reason, text)| {
            vam_security::app_limit::AppLimitGate::for_switch(app_id, &text, &reason)
                .map(Arc::new)
                .map_err(|e| {
                    OrchestratorError::Core(format!("App switches of {app_id} are unusable: {e}"))
                })
        })
        .collect()
}

impl SessionEgressAuthorizer {
    /// Permissions mode compiles the pinned agent's internet rules (AX-5.2b).
    /// Legacy mode permits exactly `secret_destinations`.
    pub(crate) fn build(
        store: &SqliteWorkflowStore,
        session_id: &str,
        principal_urn: Option<&str>,
        mode: crate::security::SessionPolicyMode,
        secret_destinations: &[String],
    ) -> Self {
        let (policy, origin) = match mode {
            crate::security::SessionPolicyMode::Legacy => (
                crate::policy_legacy::compile_legacy_egress_policy(secret_destinations)
                    .map_err(|e| e.to_string()),
                EgressRuleOrigin::SecretDestination,
            ),
            crate::security::SessionPolicyMode::Permissions => (
                permissions_egress_policy(store, session_id, principal_urn),
                EgressRuleOrigin::Agent,
            ),
        };
        let owner_can_allow = origin == EgressRuleOrigin::Agent
            && crate::security::session_agent_urn(store, session_id, principal_urn)
                .ok()
                .flatten()
                .is_some_and(|urn| matches!(store.agent_is_installed(&urn), Ok(false)));
        match policy {
            Ok(policy) => {
                // A permissions session that is not an app session may carry task allows. A
                // snapshot is read now; the proxy swaps in a live lookup (`with_live_task_allows`).
                let task_allows = (origin == EgressRuleOrigin::Agent
                    && store
                        .session_origin(session_id)
                        .is_ok_and(|origin| origin != "app"))
                .then(|| {
                    let hosts: std::collections::BTreeSet<String> =
                        store.session_task_hosts(session_id).into_iter().collect();
                    Arc::new(move |host: &str| hosts.contains(host)) as TaskAllows
                });
                Self {
                    policy: Some(policy),
                    origin,
                    app_limit: None,
                    owner_can_allow,
                    task_allows,
                }
            }
            Err(message) => {
                eprintln!(
                    "[orchestrator] ERROR session {session_id} egress policy could not be built; denying all egress: {message}"
                );
                Self {
                    policy: None,
                    origin,
                    app_limit: None,
                    owner_can_allow: false,
                    task_allows: None,
                }
            }
        }
    }

    /// An authorizer that allows no host (an app session's: AP-R49).
    pub(crate) fn deny_all() -> Self {
        Self {
            policy: None,
            origin: EgressRuleOrigin::SecretDestination,
            app_limit: None,
            owner_can_allow: false,
            task_allows: None,
        }
    }

    /// Reads the session's allows from the store on every decision, so one an org admin gives
    /// takes effect on the next connection and one dropped at the run's end stops at once. Only
    /// where `build` made the session eligible (permissions mode, not an app session).
    pub(crate) fn with_live_task_allows(
        mut self,
        store: Arc<SqliteWorkflowStore>,
        session_id: String,
    ) -> Self {
        if self.task_allows.is_some() {
            self.task_allows = Some(Arc::new(move |host: &str| {
                store.session_has_task_allow(&session_id, host)
            }));
        }
        self
    }

    /// An allow for one task applies only where the agent's own rules refuse by default, and
    /// never past an App limit (GN-R62). An explicit deny rule, a legacy session and an app
    /// session never reach here with an allow.
    fn task_allowed(&self, host: &str) -> bool {
        self.origin == EgressRuleOrigin::Agent
            && !self
                .app_limit
                .as_ref()
                .is_some_and(|gate| gate.forbids_egress(host))
            && self.task_allows.as_ref().is_some_and(|has| {
                has(host
                    .trim()
                    .trim_end_matches('.')
                    .to_ascii_lowercase()
                    .as_str())
            })
    }

    pub(crate) fn with_app_limit(
        mut self,
        gate: Option<Arc<vam_security::app_limit::AppLimitGate>>,
    ) -> Self {
        self.app_limit = gate;
        self
    }

    fn label(&self, rule: &str) -> String {
        match (self.origin, rule) {
            (_, "") => "no egress rule matched".to_string(),
            (EgressRuleOrigin::Agent, rule) => format!("agent rule {rule}"),
            (EgressRuleOrigin::SecretDestination, "internet:*") => {
                "secret destination *".to_string()
            }
            (EgressRuleOrigin::SecretDestination, rule) => {
                format!("secret destination {rule}")
            }
        }
    }
}

fn permissions_egress_policy(
    store: &SqliteWorkflowStore,
    session_id: &str,
    principal_urn: Option<&str>,
) -> Result<String, String> {
    let session = crate::policy_legacy::load_session_agent(store, session_id, principal_urn)
        .map_err(|e| e.to_string())?;
    let permissions = session
        .agent
        .as_ref()
        .and_then(|agent| agent.permissions.as_ref())
        .ok_or_else(|| "permissions session has no agent permissions".to_string())?;
    vam_security::permissions::resolve_internet(permissions)
        .map(|internet| internet.cedar)
        .map_err(|e| e.to_string())
}

impl vam_network::EgressAuthorizer for SessionEgressAuthorizer {
    fn authorize(&self, host: &str) -> vam_network::EgressAuthorization {
        use vam_network::EgressAuthorization::{Allow, Deny};
        let Some(policy) = &self.policy else {
            return Deny {
                rule: "egress policy unavailable".to_string(),
                owner_can_allow: false,
            };
        };
        match vam_security::evaluate_egress(policy, host) {
            Ok(decision)
                if decision.allowed
                    && self
                        .app_limit
                        .as_ref()
                        .is_some_and(|gate| gate.forbids_egress(host)) =>
            {
                Deny {
                    rule: self
                        .app_limit
                        .as_ref()
                        .map(|gate| gate.reason())
                        .unwrap_or_default(),
                    owner_can_allow: false,
                }
            }
            Ok(decision) if decision.allowed => Allow {
                rule: self.label(&decision.deciding_rule),
            },
            // The agent's own default refused (no rule, or `internet:*`) and an org admin allowed
            // this exact host for this task.
            Ok(decision)
                if matches!(decision.deciding_rule.as_str(), "" | "internet:*")
                    && self.task_allowed(host) =>
            {
                Allow {
                    rule: TASK_ALLOW_RULE.to_string(),
                }
            }
            // Cedar denies by default when no permit matches; that is the
            // `internet:*` default in permissions mode.
            Ok(decision)
                if decision.deciding_rule.is_empty() && self.origin == EgressRuleOrigin::Agent =>
            {
                Deny {
                    rule: self.label("internet:*"),
                    owner_can_allow: self.owner_can_allow,
                }
            }
            Ok(decision) => Deny {
                // Only the default `internet:*` is the owner's to widen; a rule that names the
                // host is their choice, and the guest is not told otherwise.
                owner_can_allow: self.owner_can_allow && decision.deciding_rule == "internet:*",
                rule: self.label(&decision.deciding_rule),
            },
            Err(err) => {
                eprintln!("[orchestrator] ERROR egress policy evaluation failed for {host}: {err}");
                Deny {
                    rule: "egress policy error".to_string(),
                    owner_can_allow: false,
                }
            }
        }
    }
}

/// Hosts that force `CONNECT` passthrough (`egress.passthroughHosts`).
/// Empty unless `vamd` installs the parsed daemon config.
static PASSTHROUGH_HOSTS: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Per-session egress byte cap (`egress.maxBytes`). Starts at the daemon
/// default so a process that never installs its config still enforces it.
static EGRESS_MAX_BYTES: AtomicU64 = AtomicU64::new(DEFAULT_EGRESS_MAX_BYTES);

/// Scripts for the scripted mock model. `None` unless `vamd` loaded them from
/// `VAMD_E2E_MOCK_SCRIPTS`; test only.
/// The run event for one mock trace. The message preview goes through the telemetry redactor.
pub(crate) fn mock_trace_event(
    trace: &vam_inference::MockTrace,
) -> (&'static str, serde_json::Value) {
    use vam_telemetry::{DefaultRedactor, TelemetryRedactor};
    match trace {
        vam_inference::MockTrace::RuleMatched { script, rule, step } => (
            crate::events::TYPE_MOCK_RULE_MATCHED,
            crate::events::mock_rule_matched_payload(script, *rule, step.as_deref()),
        ),
        vam_inference::MockTrace::Unmatched {
            script,
            reason,
            last_role,
            preview,
            step,
        } => {
            let redacted = DefaultRedactor::default().redact_text(preview);
            (
                crate::events::TYPE_MOCK_UNMATCHED,
                crate::events::mock_unmatched_payload(
                    script,
                    reason,
                    last_role,
                    &redacted,
                    step.as_deref(),
                ),
            )
        }
    }
}

static MOCK_SCRIPTS: RwLock<Option<Arc<vam_inference::MockScripts>>> = RwLock::new(None);

/// Hermetic tests pin DNS and, when needed, skip the IP deny set so a local
/// server can stand in for an allowed host. `vamd` never sets this.
static EGRESS_TEST_OVERRIDE: Mutex<Option<EgressTestOverride>> = Mutex::new(None);

/// Resolver and port allowlist installed by hermetic tests for one process.
#[derive(Clone)]
pub struct EgressTestOverride {
    pub resolver: Arc<dyn vam_network::HostResolver>,
    pub exempt_ip_deny: bool,
    pub allowed_ports: Vec<vam_spec::v1::AllowedPortRange>,
}

pub fn install_egress_passthrough_hosts(hosts: Vec<String>) {
    let mut slot = PASSTHROUGH_HOSTS
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = hosts;
}

/// Install `egress.maxBytes` for sessions spawned after this call. `0` means
/// unlimited.
pub fn install_egress_max_bytes(max_bytes: u64) {
    EGRESS_MAX_BYTES.store(max_bytes, Ordering::SeqCst);
}

/// Loads the scripts named by `VAMD_E2E_MOCK_SCRIPTS`. An unset or blank value
/// means scripted mode is off, so `vamd` never enables it by accident.
pub fn load_mock_scripts(
    dir: Option<&str>,
) -> Result<Option<Arc<vam_inference::MockScripts>>, vam_inference::MockScriptError> {
    match dir.map(str::trim).filter(|dir| !dir.is_empty()) {
        None => Ok(None),
        Some(dir) => {
            let scripts = vam_inference::MockScripts::load_dir(std::path::Path::new(dir))?;
            Ok(Some(Arc::new(scripts)))
        }
    }
}

/// Installs the scripts for sessions spawned after this call.
pub fn install_mock_scripts(scripts: Option<Arc<vam_inference::MockScripts>>) {
    let mut slot = MOCK_SCRIPTS
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = scripts;
}

/// True on a node started with mock scripts (a test node).
pub(crate) fn mock_scripts_loaded() -> bool {
    installed_mock_scripts().is_some()
}

pub(crate) fn installed_mock_scripts() -> Option<Arc<vam_inference::MockScripts>> {
    MOCK_SCRIPTS
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// The E2E egress fixture, set once at start by a test node (mock scripts
/// loaded). Compiled only into `process-guest` builds.
#[cfg(feature = "process-guest")]
static EGRESS_FIXTURE: RwLock<Option<Arc<vam_network::proxy::fixture::EgressFixture>>> =
    RwLock::new(None);

/// Starts the fixture origin and installs it for sessions spawned after this call.
#[cfg(feature = "process-guest")]
pub async fn install_egress_fixture() -> Result<(), vam_network::VamNetworkError> {
    let fixture = vam_network::proxy::fixture::EgressFixture::start().await?;
    *EGRESS_FIXTURE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(fixture);
    Ok(())
}

#[cfg(feature = "process-guest")]
fn installed_egress_fixture() -> Option<Arc<vam_network::proxy::fixture::EgressFixture>> {
    EGRESS_FIXTURE
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

pub fn set_egress_test_override(hook: Option<EgressTestOverride>) {
    let mut slot = EGRESS_TEST_OVERRIDE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = hook;
}

fn installed_egress_max_bytes() -> u64 {
    EGRESS_MAX_BYTES.load(Ordering::SeqCst)
}

fn installed_passthrough_hosts() -> Vec<String> {
    PASSTHROUGH_HOSTS
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn egress_test_override() -> Option<EgressTestOverride> {
    EGRESS_TEST_OVERRIDE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

#[cfg(test)]
mod lease_run_tests {
    use super::{lease_run_refusal, LEASE_RUN_REFUSAL};
    use crate::workflow::SqliteWorkflowStore;
    use vam_spec::v1::{ExecutionLease, ResourceId};

    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-own";
    const OTHER: &str = "urn:vam:run:local.vam.dev/acme/run-other";

    fn lease(run: &str) -> ExecutionLease {
        ExecutionLease {
            run_id: Some(ResourceId { urn: run.into() }),
            lifecycle_generation: 1,
            ..Default::default()
        }
    }

    fn world() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        for (session, run) in [("sess-own", RUN), ("sess-other", OTHER)] {
            store
                .create_session(session, None, session, "ws", "default")
                .unwrap();
            store
                .persist_run_spec_with_owner(
                    run,
                    "{}",
                    Some(session),
                    "agent",
                    Some(run),
                    "p",
                    crate::users::LOCAL_USER_ID,
                )
                .unwrap();
        }
        store
            .create_session("sess-norun", None, "vm-3", "ws", "default")
            .unwrap();
        store
    }

    /// TC-R1, TC-R2: only the session's own run may be named.
    #[test]
    fn a_lease_for_another_sessions_run_is_refused() {
        let store = world();
        assert_eq!(
            lease_run_refusal(&store, "sess-own", Some(&lease(RUN))),
            None
        );
        assert_eq!(
            lease_run_refusal(&store, "sess-own", Some(&lease(OTHER))).as_deref(),
            Some(LEASE_RUN_REFUSAL)
        );
        // A run that does not exist is not the session's run either.
        assert!(lease_run_refusal(&store, "sess-own", Some(&lease("urn:x"))).is_some());
        // A session with no run may not name one; a lease that names none passes as before.
        assert!(lease_run_refusal(&store, "sess-norun", Some(&lease(RUN))).is_some());
        assert_eq!(
            lease_run_refusal(&store, "sess-norun", Some(&lease(""))),
            None
        );
        assert_eq!(lease_run_refusal(&store, "sess-norun", None), None);
        assert_eq!(lease_run_refusal(&store, "sess-own", None), None);
        // A binding that cannot be read refuses (fail closed).
        store
            .connection
            .lock()
            .unwrap()
            .execute("DROP TABLE runs", [])
            .unwrap();
        assert!(lease_run_refusal(&store, "sess-own", Some(&lease(RUN))).is_some());
    }
}

#[cfg(test)]
mod egress_authorizer_tests {
    use super::*;
    use vam_network::{match_domain, EgressAuthorization, EgressAuthorizer};
    use vam_spec::v1::{
        AgentPermissions, HostDefault, InternetPermissions, PermissionDecision, PermissionRule,
    };

    fn permissions(default: HostDefault, rules: &[(&str, PermissionDecision)]) -> AgentPermissions {
        AgentPermissions {
            tools: None,
            internet: Some(InternetPermissions {
                default: default as i32,
                rules: rules
                    .iter()
                    .map(|(target, decision)| PermissionRule {
                        target: target.to_string(),
                        decision: *decision as i32,
                    })
                    .collect(),
            }),
            advanced: Vec::new(),
            web: Default::default(),
        }
    }

    fn agent_authorizer(permissions: &AgentPermissions) -> SessionEgressAuthorizer {
        SessionEgressAuthorizer {
            policy: Some(
                vam_security::permissions::resolve_internet(permissions)
                    .expect("resolve")
                    .cedar,
            ),
            origin: EgressRuleOrigin::Agent,
            app_limit: None,
            owner_can_allow: true,
            task_allows: None,
        }
    }

    fn legacy_authorizer(destinations: &[&str]) -> SessionEgressAuthorizer {
        let destinations: Vec<String> = destinations.iter().map(|d| d.to_string()).collect();
        SessionEgressAuthorizer {
            policy: Some(
                crate::policy_legacy::compile_legacy_egress_policy(&destinations).expect("legacy"),
            ),
            origin: EgressRuleOrigin::SecretDestination,
            app_limit: None,
            owner_can_allow: false,
            task_allows: None,
        }
    }

    fn allow(rule: &str) -> EgressAuthorization {
        EgressAuthorization::Allow {
            rule: rule.to_string(),
        }
    }

    fn deny(rule: &str) -> EgressAuthorization {
        EgressAuthorization::Deny {
            rule: rule.to_string(),
            // Only the agent's own default is the owner's to widen.
            owner_can_allow: rule == "agent rule internet:*",
        }
    }

    fn with_task_hosts(
        mut authorizer: SessionEgressAuthorizer,
        hosts: &[&str],
    ) -> SessionEgressAuthorizer {
        let hosts: std::collections::BTreeSet<String> =
            hosts.iter().map(|h| h.to_string()).collect();
        authorizer.task_allows = Some(Arc::new(move |h: &str| hosts.contains(h)));
        authorizer
    }

    #[test]
    fn a_task_allow_is_one_exact_host() {
        let task = allow(TASK_ALLOW_RULE);
        let authorizer = with_task_hosts(
            agent_authorizer(&permissions(HostDefault::Deny, &[])),
            &["portal.vendor.com"],
        );
        assert_eq!(authorizer.authorize("portal.vendor.com"), task);
        assert_eq!(authorizer.authorize("Portal.Vendor.com."), task);
        // Not a subdomain, not the parent, not a sibling, not a name that merely ends alike.
        for other in [
            "a.portal.vendor.com",
            "vendor.com",
            "other.vendor.com",
            "xportal.vendor.com",
            "portal.vendor.com.evil.example",
        ] {
            assert_eq!(
                authorizer.authorize(other),
                deny("agent rule internet:*"),
                "{other}"
            );
        }
        // No allow row: today's answer.
        let none = with_task_hosts(agent_authorizer(&permissions(HostDefault::Deny, &[])), &[]);
        assert_eq!(
            none.authorize("portal.vendor.com"),
            deny("agent rule internet:*")
        );
    }

    #[test]
    fn explicit_deny_and_app_limit_beat_a_task_allow() {
        // An explicit rule that names the host wins, whatever the default.
        let denied = with_task_hosts(
            agent_authorizer(&permissions(
                HostDefault::Deny,
                &[("portal.vendor.com", PermissionDecision::Deny)],
            )),
            &["portal.vendor.com"],
        );
        assert_eq!(
            denied.authorize("portal.vendor.com"),
            deny("agent rule portal.vendor.com")
        );
        let wild = with_task_hosts(
            agent_authorizer(&permissions(
                HostDefault::Allow,
                &[("*.vendor.com", PermissionDecision::Deny)],
            )),
            &["portal.vendor.com"],
        );
        assert_eq!(
            wild.authorize("portal.vendor.com"),
            deny("agent rule *.vendor.com")
        );
        // An App limit forbidding the host: the answer stays the agent's refusal.
        const APP: &str = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let limit = format!(
            "forbid (principal in App::\"{APP}\", action == Action::\"EgressRequest\", resource) when {{ context.host == \"portal.vendor.com\" }};"
        );
        let gate = Arc::new(vam_security::app_limit::AppLimitGate::new(APP, &limit).unwrap());
        let limited = with_task_hosts(
            agent_authorizer(&permissions(HostDefault::Deny, &[])),
            &["portal.vendor.com", "ok.vendor.com"],
        )
        .with_app_limit(Some(gate));
        assert_eq!(
            limited.authorize("portal.vendor.com"),
            deny("agent rule internet:*")
        );
        assert_eq!(
            limited.authorize("ok.vendor.com"),
            allow(TASK_ALLOW_RULE),
            "the limit forbids only its host"
        );
        // A legacy session and an app session's deny-all are never widened.
        let legacy = with_task_hosts(legacy_authorizer(&["a.test"]), &["portal.vendor.com"]);
        assert!(matches!(
            legacy.authorize("portal.vendor.com"),
            EgressAuthorization::Deny { .. }
        ));
        let app = with_task_hosts(SessionEgressAuthorizer::deny_all(), &["portal.vendor.com"]);
        assert!(matches!(
            app.authorize("portal.vendor.com"),
            EgressAuthorization::Deny { .. }
        ));
    }

    #[test]
    fn a_task_allow_does_not_widen_secret_destinations() {
        // The authorizer decides whether a host may be reached. A secret is injected only where
        // its own `allowedDestinations` say, a separate check that never reads the task allow.
        let domains = crate::secrets::broker_allowed_domains(&[]);
        assert!(domains.is_empty(), "no binding, no destination");
        // A legacy authorizer is the secret-destination origin: a task allow adds no host to it.
        let legacy = with_task_hosts(
            legacy_authorizer(&["api.vendor.com"]),
            &["portal.vendor.com"],
        );
        assert!(matches!(
            legacy.authorize("api.vendor.com"),
            EgressAuthorization::Allow { .. }
        ));
        assert!(matches!(
            legacy.authorize("portal.vendor.com"),
            EgressAuthorization::Deny { .. }
        ));
    }

    #[test]
    fn default_permissions_reach_any_host_and_name_the_default_rule() {
        let authorizer = agent_authorizer(&permissions(HostDefault::Allow, &[]));
        assert_eq!(
            authorizer.authorize("example.com"),
            allow("agent rule internet:*")
        );
    }

    #[test]
    fn deny_rule_refuses_subdomains_and_names_itself() {
        let authorizer = agent_authorizer(&permissions(
            HostDefault::Allow,
            &[("*.pastebin.com", PermissionDecision::Deny)],
        ));
        assert_eq!(
            authorizer.authorize("paste.pastebin.com"),
            deny("agent rule *.pastebin.com")
        );
        // `*.pastebin.com` does not cover the apex.
        assert_eq!(
            authorizer.authorize("pastebin.com"),
            allow("agent rule internet:*")
        );
        assert_eq!(
            authorizer.authorize("api.github.com"),
            allow("agent rule internet:*")
        );
    }

    #[test]
    fn most_specific_rule_wins() {
        let authorizer = agent_authorizer(&permissions(
            HostDefault::Allow,
            &[
                ("*.com", PermissionDecision::Deny),
                ("*.pastebin.com", PermissionDecision::Allow),
            ],
        ));
        assert_eq!(
            authorizer.authorize("paste.pastebin.com"),
            allow("agent rule *.pastebin.com")
        );
        assert_eq!(authorizer.authorize("evil.com"), deny("agent rule *.com"));
    }

    #[test]
    fn default_deny_names_the_default_rule() {
        let authorizer = agent_authorizer(&permissions(
            HostDefault::Deny,
            &[("api.github.com", PermissionDecision::Allow)],
        ));
        assert_eq!(
            authorizer.authorize("example.com"),
            deny("agent rule internet:*")
        );
        assert_eq!(
            authorizer.authorize("api.github.com"),
            allow("agent rule api.github.com")
        );
    }

    #[test]
    fn legacy_agent_with_no_secrets_reaches_nothing() {
        let authorizer = legacy_authorizer(&[]);
        for host in ["example.com", "api.github.com", "a.b.c"] {
            assert!(
                matches!(authorizer.authorize(host), EgressAuthorization::Deny { .. }),
                "{host}"
            );
        }
    }

    #[test]
    fn legacy_agent_reaches_exactly_its_secret_destinations() {
        let authorizer = legacy_authorizer(&["api.github.com", "*.atlassian.net"]);
        assert_eq!(
            authorizer.authorize("api.github.com"),
            allow("secret destination api.github.com")
        );
        assert_eq!(
            authorizer.authorize("acme.atlassian.net"),
            allow("secret destination *.atlassian.net")
        );
        assert!(matches!(
            authorizer.authorize("atlassian.net"),
            EgressAuthorization::Deny { .. }
        ));
        assert!(matches!(
            authorizer.authorize("example.com"),
            EgressAuthorization::Deny { .. }
        ));
    }

    /// The legacy compile must agree with the matcher the allowlist used.
    #[test]
    fn legacy_compile_matches_match_domain_for_every_pattern_shape() {
        let patterns = [
            "api.github.com",
            "API.GitHub.com",
            "*.atlassian.net",
            "*",
            "foo.*.com",
            "*.",
            "*.*.com",
            "a\"b.com",
        ];
        let hosts = [
            "api.github.com",
            "github.com",
            "x.api.github.com",
            "acme.atlassian.net",
            "atlassian.net",
            "a.b.atlassian.net",
            "xatlassian.net",
            "foo.bar.com",
            "example.com",
            "a.b.com",
        ];
        for pattern in patterns {
            let authorizer = legacy_authorizer(&[pattern]);
            for host in hosts {
                let expected = pattern == "*" || match_domain(pattern, host);
                let got = matches!(
                    authorizer.authorize(host),
                    EgressAuthorization::Allow { .. }
                );
                assert_eq!(got, expected, "pattern {pattern:?} host {host:?}");
            }
        }
    }

    #[test]
    fn an_app_limit_denies_a_host_the_agent_may_reach_and_never_adds_one() {
        const APP: &str = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let limit = format!(
            "forbid (principal in App::\"{APP}\", action == Action::\"EgressRequest\", resource) when {{ context.host == \"a.test\" }};"
        );
        let gate = Arc::new(vam_security::app_limit::AppLimitGate::new(APP, &limit).unwrap());
        let authorizer = legacy_authorizer(&["a.test", "b.test"]).with_app_limit(Some(gate));
        match authorizer.authorize("a.test") {
            EgressAuthorization::Deny { rule, .. } => assert!(rule.contains("App limit"), "{rule}"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            authorizer.authorize("b.test"),
            EgressAuthorization::Allow { .. }
        ));
        // A host the agent never had stays refused.
        assert!(matches!(
            authorizer.authorize("c.test"),
            EgressAuthorization::Deny { .. }
        ));
    }

    /// TC-R5: a tool name that cannot be written into a forbid stops the session; it is never
    /// left without its `tools` forbid.
    #[test]
    fn a_tool_name_that_cannot_be_forbidden_stops_the_session() {
        use crate::app_surface::{Surface, INPUT_KEY};
        let app = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let answer = Surface::preset("answer").expect("answer");
        let record = vam_spec::harness::json_to_struct(&answer.record(false)).expect("struct");
        let spec = vam_spec::v1::RunSpec {
            inputs: Some(prost_types::Struct {
                fields: std::collections::BTreeMap::from([(
                    INPUT_KEY.to_string(),
                    prost_types::Value {
                        kind: Some(prost_types::value::Kind::StructValue(record)),
                    },
                )]),
            }),
            ..Default::default()
        };
        let good = vec![("kb.write".to_string(), 3)];
        assert!(switch_gates_from_spec("run-1", app, &spec, &good).is_ok());
        for name in ["kb\"write", "kb\\write"] {
            let bad = vec![("kb.write".to_string(), 3), (name.to_string(), 3)];
            assert!(switch_gates_from_spec("run-1", app, &spec, &bad).is_err());
        }
    }

    #[test]
    fn resume_reads_the_stamped_switches() {
        use crate::app_surface::{Surface, INPUT_KEY};
        let app = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let catalog = vec![("kb.write".to_string(), 3)];
        let spec_with = |record: Option<serde_json::Value>| {
            let mut fields = std::collections::BTreeMap::new();
            if let Some(r) = record {
                let s = vam_spec::harness::json_to_struct(&r).expect("struct");
                fields.insert(
                    INPUT_KEY.to_string(),
                    prost_types::Value {
                        kind: Some(prost_types::value::Kind::StructValue(s)),
                    },
                );
            }
            vam_spec::v1::RunSpec {
                inputs: Some(prost_types::Struct { fields }),
                ..Default::default()
            }
        };
        // Stamped as the agent preset: whatever the App says now, the gates follow the stamp.
        let mut agent = Surface::preset("agent").expect("agent");
        agent.apply_show();
        let gates = switch_gates_from_spec(
            "run-1",
            app,
            &spec_with(Some(agent.record(false))),
            &catalog,
        )
        .expect("gates");
        let answer = Surface::preset("answer").expect("answer");
        assert_eq!(gates.len(), agent.forbids(app, &catalog).len());
        assert_ne!(gates.len(), answer.forbids(app, &catalog).len());
        // No stamp (a run from before switches): no switch gates.
        assert!(
            switch_gates_from_spec("run-1", app, &spec_with(None), &catalog)
                .expect("none")
                .is_empty()
        );
        // A stamp that does not read stops the session instead of running unguarded.
        let bad = spec_with(Some(serde_json::json!({"preset": "answer"})));
        assert!(switch_gates_from_spec("run-1", app, &bad, &catalog).is_err());
    }

    #[test]
    fn an_unbuildable_policy_denies_everything() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        // No such session or agent: permissions mode cannot build, so it denies.
        let authorizer = SessionEgressAuthorizer::build(
            &store,
            "no-such-session",
            Some("urn:vam:agent:local.vam.dev/acme/missing"),
            crate::security::SessionPolicyMode::Permissions,
            &[],
        );
        assert!(authorizer.policy.is_none());
        assert_eq!(
            authorizer.authorize("example.com"),
            deny("egress policy unavailable")
        );

        let broken = SessionEgressAuthorizer {
            policy: Some("this is not cedar".to_string()),
            origin: EgressRuleOrigin::Agent,
            app_limit: None,
            owner_can_allow: false,
            task_allows: None,
        };
        assert_eq!(broken.authorize("example.com"), deny("egress policy error"));
    }
}

#[cfg(test)]
mod port52_dispatch_tests {
    use super::{serve_port52_connection, Port52Dispatch};
    use prost::Message;
    use std::sync::{Arc, Mutex};
    use vam_spec::v1::{UploadRunCheckpointRequest, UploadRunCheckpointResponse, VsockEnvelope};
    use vam_vsock::frame::{Frame, FrameType};

    struct RecordingDispatch {
        methods: Arc<Mutex<Vec<String>>>,
    }

    impl Port52Dispatch for RecordingDispatch {
        async fn dispatch(&mut self, env: VsockEnvelope) -> VsockEnvelope {
            self.methods
                .lock()
                .expect("methods")
                .push(env.method.clone());
            let response = UploadRunCheckpointResponse {
                accepted: true,
                digest: "stored".to_string(),
                error: None,
                received: 1,
                complete: true,
            };
            let mut payload = Vec::new();
            response.encode(&mut payload).expect("encode");
            VsockEnvelope {
                method: format!("{}Response", env.method),
                correlation_id: env.correlation_id,
                payload,
                error: None,
                trace_context: None,
            }
        }
    }

    fn envelope(method: &str, correlation_id: u32, payload: Vec<u8>) -> VsockEnvelope {
        VsockEnvelope {
            method: method.to_string(),
            correlation_id,
            payload,
            error: None,
            trace_context: None,
        }
    }

    async fn exchange(client: &mut tokio::io::DuplexStream, env: VsockEnvelope) -> VsockEnvelope {
        let correlation_id = env.correlation_id;
        let mut payload = Vec::new();
        env.encode(&mut payload).expect("encode request");
        let frame = Frame {
            frame_type: FrameType::ControlGrpc,
            correlation_id,
            payload: bytes::Bytes::from(payload),
        };
        frame.write_to(client).await.expect("write");
        let reply = Frame::read_from(client).await.expect("read");
        assert_eq!(reply.frame_type, FrameType::ControlGrpc);
        assert_eq!(reply.correlation_id, correlation_id);
        VsockEnvelope::decode(&*reply.payload).expect("decode reply")
    }

    fn spawn_server(methods: Arc<Mutex<Vec<String>>>) -> tokio::io::DuplexStream {
        let (client, server) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let mut dispatch = RecordingDispatch { methods };
            serve_port52_connection(server, None, &mut dispatch).await;
        });
        client
    }

    fn valid_upload() -> VsockEnvelope {
        let mut payload = Vec::new();
        UploadRunCheckpointRequest::default()
            .encode(&mut payload)
            .expect("encode");
        envelope("UploadRunCheckpoint", 2, payload)
    }

    #[tokio::test]
    async fn garbage_upload_is_answered_and_the_next_request_still_works() {
        let methods = Arc::new(Mutex::new(Vec::new()));
        let mut client = spawn_server(methods.clone());

        let error = exchange(&mut client, envelope("UploadRunCheckpoint", 1, vec![0x80])).await;
        assert_eq!(error.method, "UploadRunCheckpointResponse");
        assert_eq!(error.correlation_id, 1);
        assert!(error.error.is_none(), "status lives on the typed response");
        let response = UploadRunCheckpointResponse::decode(&*error.payload).expect("response");
        assert!(!response.accepted);
        let status = response.error.expect("error status");
        assert_eq!(status.code, 3);
        assert_eq!(status.message, "malformed UploadRunCheckpoint request");
        assert!(methods.lock().expect("methods").is_empty());

        let ok = exchange(&mut client, valid_upload()).await;
        assert_eq!(ok.correlation_id, 2);
        let response = UploadRunCheckpointResponse::decode(&*ok.payload).expect("response");
        assert!(response.accepted);
        assert_eq!(response.digest, "stored");
        assert_eq!(
            methods.lock().expect("methods").as_slice(),
            ["UploadRunCheckpoint"]
        );
    }

    #[tokio::test]
    async fn garbage_commit_turn_is_answered_with_the_typed_response() {
        use vam_spec::v1::CommitTurnResponse;
        let methods = Arc::new(Mutex::new(Vec::new()));
        let mut client = spawn_server(methods.clone());

        let error = exchange(&mut client, envelope("CommitTurn", 5, vec![0x80])).await;
        assert_eq!(error.method, "CommitTurnResponse");
        assert_eq!(error.correlation_id, 5);
        let response = CommitTurnResponse::decode(&*error.payload).expect("response");
        assert!(!response.accepted);
        let status = response.error.expect("error status");
        assert_eq!(status.code, 3);
        assert_eq!(status.message, "malformed CommitTurn request");
        assert!(methods.lock().expect("methods").is_empty());
    }

    #[tokio::test]
    async fn unknown_method_is_answered_and_the_connection_stays_open() {
        let methods = Arc::new(Mutex::new(Vec::new()));
        let mut client = spawn_server(methods.clone());

        let error = exchange(&mut client, envelope("NotARealMethod", 9, Vec::new())).await;
        assert_eq!(error.method, "NotARealMethodResponse");
        assert_eq!(error.correlation_id, 9);
        assert!(error.payload.is_empty());
        let status = error.error.expect("envelope error");
        assert_eq!(status.code, 12);
        assert_eq!(status.message, "unknown method NotARealMethod");
        assert!(methods.lock().expect("methods").is_empty());

        let ok = exchange(&mut client, valid_upload()).await;
        let response = UploadRunCheckpointResponse::decode(&*ok.payload).expect("response");
        assert!(response.accepted);
        assert_eq!(
            methods.lock().expect("methods").as_slice(),
            ["UploadRunCheckpoint"]
        );
    }

    /// Answers `ExecuteHostTool` with a payload far over one frame and everything else with
    /// the ordinary upload reply.
    struct OversizeDispatch;

    impl Port52Dispatch for OversizeDispatch {
        async fn dispatch(&mut self, env: VsockEnvelope) -> VsockEnvelope {
            if env.method == "ExecuteHostTool" {
                return envelope(
                    "ExecuteHostToolResponse",
                    env.correlation_id,
                    vec![b'x'; vam_vsock::frame::MAX_PAYLOAD_SIZE * 2],
                );
            }
            let response = UploadRunCheckpointResponse {
                accepted: true,
                digest: "stored".to_string(),
                error: None,
                received: 1,
                complete: true,
            };
            let mut payload = Vec::new();
            response.encode(&mut payload).expect("encode");
            envelope("UploadRunCheckpointResponse", env.correlation_id, payload)
        }
    }

    #[tokio::test]
    async fn a_reply_over_the_frame_becomes_an_error_envelope_and_the_connection_stays_open() {
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let mut dispatch = OversizeDispatch;
            serve_port52_connection(server, None, &mut dispatch).await;
        });
        let mut payload = Vec::new();
        vam_spec::v1::ExecuteHostToolRequest::default()
            .encode(&mut payload)
            .expect("encode");

        let too_big = exchange(
            &mut client,
            envelope("ExecuteHostTool", 11, payload.clone()),
        )
        .await;
        assert_eq!(too_big.method, "ExecuteHostToolResponse");
        assert_eq!(too_big.correlation_id, 11);
        assert!(too_big.payload.is_empty());
        let status = too_big.error.expect("error envelope");
        assert_eq!(status.code, 8);
        assert!(
            status.message.contains("exceeds the frame"),
            "{}",
            status.message
        );

        // The same connection answers the next request, oversize or not.
        let ok = exchange(&mut client, valid_upload()).await;
        let response = UploadRunCheckpointResponse::decode(&*ok.payload).expect("response");
        assert!(response.accepted);
        let again = exchange(&mut client, envelope("ExecuteHostTool", 12, payload)).await;
        assert_eq!(again.correlation_id, 12);
        assert_eq!(again.error.expect("error envelope").code, 8);
    }

    #[test]
    fn pull_inbox_is_a_known_method_and_a_malformed_request_is_rejected() {
        let mut payload = Vec::new();
        vam_spec::v1::PullInboxRequest::default()
            .encode(&mut payload)
            .expect("encode");
        assert!(super::port52_rejection(&envelope("PullInbox", 1, payload)).is_none());
        let rejected = super::port52_rejection(&envelope("PullInbox", 2, vec![0xff, 0xff, 0xff]))
            .expect("garbage is rejected");
        assert_eq!(rejected.method, "PullInboxResponse");
        assert_eq!(
            rejected.error.expect("status").code,
            super::PORT52_INVALID_ARGUMENT
        );
    }

    #[test]
    fn post_outbox_is_a_known_method_and_a_malformed_request_is_rejected() {
        let mut payload = Vec::new();
        vam_spec::v1::PostOutboxRequest::default()
            .encode(&mut payload)
            .expect("encode");
        assert!(super::port52_rejection(&envelope("PostOutbox", 1, payload)).is_none());
        let rejected = super::port52_rejection(&envelope("PostOutbox", 2, vec![0xff, 0xff, 0xff]))
            .expect("garbage is rejected");
        assert_eq!(rejected.method, "PostOutboxResponse");
        assert_eq!(
            rejected.error.expect("status").code,
            super::PORT52_INVALID_ARGUMENT
        );
    }

    #[tokio::test]
    async fn undecodable_envelope_is_answered_and_the_connection_stays_open() {
        let methods = Arc::new(Mutex::new(Vec::new()));
        let mut client = spawn_server(methods.clone());

        let frame = Frame {
            frame_type: FrameType::ControlGrpc,
            correlation_id: 4,
            payload: bytes::Bytes::from(vec![0x80]),
        };
        frame.write_to(&mut client).await.expect("write");
        let reply = Frame::read_from(&mut client).await.expect("read");
        let error = VsockEnvelope::decode(&*reply.payload).expect("envelope");
        assert_eq!(error.correlation_id, 4);
        assert_eq!(error.method, "Error");
        let status = error.error.expect("error");
        assert_eq!(status.code, 3);
        assert_eq!(status.message, "malformed request");

        let ok = exchange(&mut client, valid_upload()).await;
        let response = UploadRunCheckpointResponse::decode(&*ok.payload).expect("response");
        assert!(response.accepted);
        assert_eq!(
            methods.lock().expect("methods").as_slice(),
            ["UploadRunCheckpoint"]
        );
    }
}

#[cfg(test)]
mod mock_scripts_load_tests {
    #[test]
    fn mock_traces_become_run_events() {
        let (kind, payload) = super::mock_trace_event(&vam_inference::MockTrace::RuleMatched {
            script: "s".into(),
            rule: 1,
            step: Some("start".into()),
        });
        assert_eq!(kind, "vam.v1.mock.rule_matched");
        assert_eq!(payload["rule"], 1);
        let (kind, payload) = super::mock_trace_event(&vam_inference::MockTrace::Unmatched {
            script: "s".into(),
            reason: "no_rule",
            last_role: "user".into(),
            preview: "token sk-abcdefghijklmnopqrstuvwxyz0123456789 end".into(),
            step: None,
        });
        assert_eq!(kind, "vam.v1.mock.unmatched");
        assert_eq!(payload["reason"], "no_rule");
        assert!(!payload["preview"]
            .as_str()
            .unwrap()
            .contains("sk-abcdefghijkl"));
    }

    use super::load_mock_scripts;

    #[test]
    fn unset_or_blank_value_keeps_scripted_mode_off() {
        assert!(load_mock_scripts(None).expect("no load").is_none());
        assert!(load_mock_scripts(Some("   ")).expect("no load").is_none());
    }

    #[test]
    fn missing_directory_is_a_load_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("absent");
        let err = load_mock_scripts(Some(missing.to_str().expect("utf8 path")))
            .expect_err("missing directory");
        assert!(
            err.to_string()
                .contains("cannot read mock script directory"),
            "{err}"
        );
    }

    #[test]
    fn a_directory_of_scripts_loads_with_its_ids() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("smoke.json"),
            r#"{"id": "smoke", "rules": [{"reply": {"text": "ok"}}]}"#,
        )
        .expect("write script");
        let scripts = load_mock_scripts(Some(dir.path().to_str().expect("utf8 path")))
            .expect("loads")
            .expect("scripted mode on");
        assert_eq!(scripts.ids().collect::<Vec<_>>(), vec!["smoke"]);
    }
}

#[cfg(test)]
mod egress_denial_cache_tests {
    use super::{EgressDenialCache, EGRESS_DENIAL_HOSTS};
    use crate::workflow::SqliteWorkflowStore;
    use vam_spec::v1::{AgentSpec, ResourceId};

    const URN: &str = "urn:vam:agent:hub.example.dev/acme/helper";
    const LABEL: &str = "rule=agent rule internet:*; active-policy:terminate";

    fn rows(st: &SqliteWorkflowStore) -> i64 {
        st.connection
            .lock()
            .expect("lock")
            .query_row("SELECT COUNT(*) FROM denials", [], |r| r.get(0))
            .expect("count")
    }

    fn setup() -> SqliteWorkflowStore {
        let st = SqliteWorkflowStore::in_memory().expect("store");
        for user in ["owner1", "other1"] {
            st.create_user_with_role(user, user, crate::users::UserRole::Member)
                .expect("user");
        }
        let spec = AgentSpec {
            resource_id: Some(ResourceId { urn: URN.into() }),
            display_name: "Helper".into(),
            role: "assistant".into(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
            ),
            ..Default::default()
        };
        st.publish_agent_draft_with_owner(&spec, "owner1")
            .expect("agent");
        st.create_session("s1", None, "vm-s1", "ws", "storage-default")
            .expect("session");
        st.connection
            .lock()
            .expect("lock")
            .execute(
                "UPDATE sessions SET owner_user_id = 'other1' WHERE session_id = 's1'",
                [],
            )
            .expect("owner");
        st
    }

    #[test]
    fn a_repeated_host_gets_the_same_reference_and_one_row() {
        let st = setup();
        let cache = EgressDenialCache::default();
        let a = cache
            .denial(&st, "s1", Some(URN), "Example.com", LABEL)
            .expect("denial");
        assert!(a.decision_ref.starts_with("dnl_"), "{a:?}");
        let b = cache
            .denial(&st, "s1", Some(URN), "example.com", LABEL)
            .expect("denial");
        assert_eq!(a.decision_ref, b.decision_ref);
        assert_eq!(rows(&st), 1);
    }

    #[test]
    fn the_cache_holds_at_most_the_cap_and_later_hosts_get_no_row() {
        let st = setup();
        let cache = EgressDenialCache::default();
        assert_eq!(EGRESS_DENIAL_HOSTS, 64);
        for i in 0..EGRESS_DENIAL_HOSTS {
            let d = cache
                .denial(&st, "s1", Some(URN), &format!("h{i}.example.com"), LABEL)
                .expect("denial");
            assert!(d.decision_ref.starts_with("dnl_"));
        }
        assert_eq!(rows(&st), EGRESS_DENIAL_HOSTS as i64);
        let over = cache
            .denial(&st, "s1", Some(URN), "over.example.com", LABEL)
            .expect("denial");
        assert!(over.fix.is_some() && over.decision_ref.is_empty());
        assert_eq!(rows(&st), EGRESS_DENIAL_HOSTS as i64);
        assert_eq!(cache.seen.lock().expect("lock").len(), EGRESS_DENIAL_HOSTS);
        // A host already held still answers with its reference.
        let again = cache
            .denial(&st, "s1", Some(URN), "h0.example.com", LABEL)
            .expect("denial");
        assert!(again.decision_ref.starts_with("dnl_"));
    }
}

#[cfg(test)]
mod app_session_egress_tests {
    use super::SessionEgressAuthorizer;
    use vam_network::{EgressAuthorization, EgressAuthorizer};

    /// AP-R49: an app session's authorizer allows no host, whatever the host.
    #[test]
    fn an_app_sessions_authorizer_allows_nothing() {
        let a = SessionEgressAuthorizer::deny_all();
        for host in [
            "example.com",
            "api.openai.com",
            "93.184.216.34",
            "localhost",
        ] {
            assert!(
                matches!(
                    a.authorize(host),
                    EgressAuthorization::Deny {
                        owner_can_allow: false,
                        ..
                    }
                ),
                "{host}"
            );
        }
    }
}
