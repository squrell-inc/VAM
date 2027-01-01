use bytes::Bytes;
use prost::Message;
use std::path::Path;
use std::time::Duration;
use tokio::time::sleep;

use vam_spec::app_ask::{
    AskAnswer, MAX_ANSWER_BYTES, MAX_DETAIL_CHARS, MAX_ROWS, MAX_ROWS_BYTES, MAX_TABLES_BYTES,
};
use vam_spec::app_files::MAX_NEW_FOLDER_BYTES;
use vam_spec::v1::{
    AskAppDataRequest, AskAppDataResponse, ExecuteTaskRequest, ExecuteTaskResponse, ExecutionLease,
    PromptAction, PutNewFolderRequest, RunAppHandlerRequest, RunAppHandlerResponse,
    ShutdownRequest, ShutdownResponse, TaskOutcome, VsockEnvelope,
};
use vam_vsock::frame::{split_payload, Frame, FrameType, MessageReassembler, MAX_PAYLOAD_SIZE};
use vam_vsock::host_dial;

/// Connects to the guest agent at vsock_uds_path port 52, sends an ExecuteTaskRequest,
/// and awaits the ExecuteTaskResponse containing the task outcome.
///
/// The caller must issue the lease on the workflow store before invoking this function.
pub async fn run_task_on_guest<P: AsRef<Path>>(
    vsock_uds_path: P,
    lease: &ExecutionLease,
    prompt_text: &str,
    inputs: Option<prost_types::Struct>,
    timeout_secs: u64,
) -> Result<TaskOutcome, String> {
    run_task_on_guest_with_trace(
        vsock_uds_path,
        lease,
        prompt_text,
        inputs,
        timeout_secs,
        None,
    )
    .await
}

/// Why an `ExecuteTask` exchange ended without an outcome. The kind decides what the host does
/// next (`resume::classify`): only [`GuestTaskError::Transport`] can be a crash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuestTaskError {
    /// The guest could not be reached; the request never left. Not a crash of a task.
    Dial(String),
    /// The host stopped waiting (`RunSpec.max_duration`). Not a crash.
    Timeout(String),
    /// The connection to the guest failed after the request was written (it died, or the link
    /// dropped). A crash unless a stop was recorded.
    Transport(String),
    /// The guest answered with an error of its own. A reported end, not a crash.
    Reported(String),
    /// The guest's answer was not a valid `ExecuteTaskResponse`. Not a crash.
    Protocol(String),
}

impl GuestTaskError {
    pub fn message(&self) -> &str {
        match self {
            Self::Dial(m)
            | Self::Timeout(m)
            | Self::Transport(m)
            | Self::Reported(m)
            | Self::Protocol(m) => m,
        }
    }
}

impl std::fmt::Display for GuestTaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl From<GuestTaskError> for String {
    fn from(err: GuestTaskError) -> String {
        err.message().to_string()
    }
}

/// Connects to the guest agent with an optional parent TraceContext for end-to-end distributed tracing.
pub async fn run_task_on_guest_with_trace<P: AsRef<Path>>(
    vsock_uds_path: P,
    lease: &ExecutionLease,
    prompt_text: &str,
    inputs: Option<prost_types::Struct>,
    timeout_secs: u64,
    trace_context: Option<vam_spec::v1::TraceContext>,
) -> Result<TaskOutcome, String> {
    run_task_on_guest_classified(
        vsock_uds_path,
        lease,
        prompt_text,
        inputs,
        timeout_secs,
        trace_context,
    )
    .await
    .map_err(String::from)
}

/// [`run_task_on_guest_with_trace`] with the failure kept typed.
pub async fn run_task_on_guest_classified<P: AsRef<Path>>(
    vsock_uds_path: P,
    lease: &ExecutionLease,
    prompt_text: &str,
    inputs: Option<prost_types::Struct>,
    timeout_secs: u64,
    trace_context: Option<vam_spec::v1::TraceContext>,
) -> Result<TaskOutcome, GuestTaskError> {
    let mut guest_conn = None;
    for _ in 0..30 {
        if let Ok(stream) = host_dial(vsock_uds_path.as_ref(), 52).await {
            guest_conn = Some(stream);
            break;
        }
        sleep(Duration::from_millis(200)).await;
    }

    let mut guest_conn = guest_conn.ok_or_else(|| {
        GuestTaskError::Dial(format!(
            "Failed to dial guest vsock Port 52 at {}",
            vsock_uds_path.as_ref().display()
        ))
    })?;

    let req = ExecuteTaskRequest {
        lease: Some(lease.clone()),
        task_action: Some(
            vam_spec::v1::execute_task_request::TaskAction::PromptAction(PromptAction {
                instruction_template: prompt_text.to_string(),
                inject_context_keys: vec![],
            }),
        ),
        inputs,
        timeout: Some(prost_types::Duration {
            seconds: timeout_secs as i64,
            nanos: 0,
        }),
        agent_ref: None,
        trace_context: trace_context.clone(),
    };

    let mut payload = Vec::new();
    req.encode(&mut payload)
        .map_err(|e| GuestTaskError::Protocol(format!("Failed to encode request: {}", e)))?;

    let env = VsockEnvelope {
        method: "ExecuteTask".to_string(),
        correlation_id: 102,
        payload,
        error: None,
        trace_context,
    };

    let mut env_payload = Vec::new();
    env.encode(&mut env_payload)
        .map_err(|e| GuestTaskError::Protocol(format!("Failed to encode envelope: {}", e)))?;

    let frame = Frame {
        frame_type: FrameType::ControlGrpc,
        correlation_id: 102,
        payload: Bytes::from(env_payload),
    };

    frame
        .write_to(&mut guest_conn)
        .await
        .map_err(|e| GuestTaskError::Transport(format!("Failed to write frame: {}", e)))?;

    // Enforce RunSpec.max_duration on the host wait; the request timeout alone does
    // not cut off an indefinitely hanging guest Frame::read_from.
    let frame_in = match tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        Frame::read_from(&mut guest_conn),
    )
    .await
    {
        Ok(Ok(frame)) => frame,
        Ok(Err(e)) => {
            return Err(GuestTaskError::Transport(format!(
                "Failed to read frame: {}",
                e
            )))
        }
        Err(_) => {
            return Err(GuestTaskError::Timeout(format!(
                "Guest task timed out after {}s (RunSpec.max_duration)",
                timeout_secs
            )));
        }
    };
    if frame_in.frame_type != FrameType::ControlGrpc {
        return Err(GuestTaskError::Protocol(format!(
            "Unexpected frame type from guest response: {:?}",
            frame_in.frame_type
        )));
    }

    let env_in = VsockEnvelope::decode(&*frame_in.payload)
        .map_err(|e| GuestTaskError::Protocol(format!("Failed to decode envelope: {}", e)))?;
    if env_in.method != "ExecuteTaskResponse" {
        return Err(GuestTaskError::Protocol(format!(
            "Expected ExecuteTaskResponse method, got '{}'",
            env_in.method
        )));
    }

    if let Some(err) = env_in.error {
        return Err(GuestTaskError::Reported(format!(
            "ExecuteTask failed with guest error (code {}): {}",
            err.code, err.message
        )));
    }

    let response = ExecuteTaskResponse::decode(&*env_in.payload)
        .map_err(|e| GuestTaskError::Protocol(format!("Failed to decode response: {}", e)))?;
    response.outcome.ok_or_else(|| {
        GuestTaskError::Protocol("Missing outcome in ExecuteTaskResponse".to_string())
    })
}

/// Why a `RunAppHandler` exchange ended without a response (design/pages-apps.md 4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppHandlerCallError {
    /// The guest could not be reached; nothing was sent.
    Dial(String),
    /// The host stopped waiting.
    Timeout(String),
    /// The link failed after the request was written.
    Transport(String),
    /// The guest's answer was not a valid `RunAppHandlerResponse`.
    Protocol(String),
    /// The guest kernel cannot deny the handler network access (Landlock ABI 4): nothing ran.
    /// The call path answers `machine_unavailable`.
    MachineUnavailable(String),
    /// The guest refused the request (bad argv, cwd or snapshot path) or failed to run it.
    Guest { code: i32, message: String },
}

/// The prefix of the guest's error message for [`AppHandlerCallError::MachineUnavailable`]
/// (`vam_runtime::app_handler::MACHINE_UNAVAILABLE`).
const APP_HANDLER_MACHINE_UNAVAILABLE: &str = "machine_unavailable";
/// `VamErrorCode::INVALID_ARGUMENT`.
const VAM_CODE_INVALID_ARGUMENT: i32 = 3;
/// `VamErrorCode::ALREADY_EXISTS`.
const VAM_CODE_ALREADY_EXISTS: i32 = 6;
/// `VamErrorCode::UNAVAILABLE`.
const VAM_CODE_UNAVAILABLE: i32 = 14;
/// `VamErrorCode::UNIMPLEMENTED`.
pub(crate) const VAM_CODE_UNIMPLEMENTED: i32 = 12;
/// The frame type of a chunked `RunAppHandler` response
/// (`vam_runtime::app_handler::RESPONSE_STREAM_FRAME`, checked by a test below).
const RESPONSE_STREAM_FRAME: FrameType = FrameType::Stdout;
/// The longest encoded response envelope the host reassembles
/// (`vam_runtime::app_handler::MAX_RESPONSE_BYTES`, checked by a test below).
const MAX_RESPONSE_BYTES: usize = 288 * 1024;

/// The frame type of the pieces of a long `RunAppHandler` request, and the longest envelope that
/// is sent (`vam_runtime::app_handler::REQUEST_STREAM_FRAME` and `MAX_REQUEST_ENVELOPE_BYTES`,
/// checked by a test below).
const REQUEST_STREAM_FRAME: FrameType = FrameType::Stdin;
const MAX_REQUEST_ENVELOPE_BYTES: usize = vam_spec::app_core::MAX_REQUEST_BYTES + 32 * 1024;

/// Dials guest port 52 at `vsock_uds_path`, sends `RunAppHandler` and waits up to `wait` for
/// the answer. The caller sets `wait` a little above the request's own timeout. No retry: a
/// handler may already have run when the link drops, so the caller decides.
pub async fn run_app_handler_on_guest<P: AsRef<Path>>(
    vsock_uds_path: P,
    req: &RunAppHandlerRequest,
    wait: Duration,
) -> Result<RunAppHandlerResponse, AppHandlerCallError> {
    let mut stream = host_dial(vsock_uds_path.as_ref(), 52).await.map_err(|e| {
        AppHandlerCallError::Dial(format!(
            "Failed to dial guest vsock Port 52 at {}: {e}",
            vsock_uds_path.as_ref().display()
        ))
    })?;
    run_app_handler_over(&mut stream, req, wait).await
}

/// Dials the guest and sends `AskAppData` (agent-apps UA-R82). A guest that does not know the
/// request, or has no `vam-ask`, answers [`AppHandlerCallError::Guest`] with
/// [`VAM_CODE_UNIMPLEMENTED`]. Dropping the future closes the connection, which ends the question.
pub async fn ask_app_data_on_guest<P: AsRef<Path>>(
    vsock_uds_path: P,
    req: &AskAppDataRequest,
    wait: Duration,
) -> Result<AskAnswer, AppHandlerCallError> {
    let mut stream = host_dial(vsock_uds_path.as_ref(), 52)
        .await
        .map_err(|e| AppHandlerCallError::Dial(e.to_string()))?;
    ask_app_data_over(&mut stream, req, wait).await
}

/// Why a `PutNewFolder` exchange did not end with "done" (team-apps TA-R132). Only
/// [`PutFolderCallError::NoAnswer`] leaves it open whether the folder is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutFolderCallError {
    /// The machine could not be reached, and the files were not sent.
    NotSent(String),
    /// The machine does not know the message: its image is older. Nothing was written.
    Unknown,
    /// Something of this name is there already. Nothing was written.
    Taken,
    /// The machine refused, or the request is too large to send. Nothing was written.
    Refused { code: i32, message: String },
    /// The files were sent and no answer that can be read came: the folder may be there.
    NoAnswer(String),
}

/// Dials the guest and puts a folder of an app's files into its workspace. No retry: after
/// [`PutFolderCallError::NoAnswer`] the folder may be there. The caller picks the machine,
/// which must be the one of the agent's own live run.
pub async fn put_new_folder_on_guest<P: AsRef<Path>>(
    vsock_uds_path: P,
    req: &PutNewFolderRequest,
    wait: Duration,
) -> Result<(), PutFolderCallError> {
    let mut stream = host_dial(vsock_uds_path.as_ref(), 52)
        .await
        .map_err(|e| PutFolderCallError::NotSent(e.to_string()))?;
    put_new_folder_over(&mut stream, req, wait).await
}

/// The `PutNewFolder` exchange over an open guest connection. `wait` is for each of its two
/// requests.
pub async fn put_new_folder_over<S>(
    stream: &mut S,
    req: &PutNewFolderRequest,
    wait: Duration,
) -> Result<(), PutFolderCallError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use PutFolderCallError as Not;
    if req.encoded_len() > MAX_NEW_FOLDER_BYTES {
        return Err(Not::Refused {
            code: VAM_CODE_INVALID_ARGUMENT,
            message: "the files are too large".to_string(),
        });
    }
    // An older machine drops the connection on a request in pieces, without an answer. So it is
    // asked first with an empty request, for which no machine writes anything.
    match app_exchange(stream, "PutNewFolder", Vec::new(), wait).await {
        Err(AppHandlerCallError::Guest {
            code: VAM_CODE_INVALID_ARGUMENT,
            ..
        }) => {}
        Err(AppHandlerCallError::Guest {
            code: VAM_CODE_UNIMPLEMENTED,
            ..
        }) => return Err(Not::Unknown),
        other => return Err(Not::NotSent(format!("{other:?}"))),
    }
    match app_exchange(stream, "PutNewFolder", req.encode_to_vec(), wait).await {
        Ok(_) => Ok(()),
        Err(AppHandlerCallError::Guest {
            code: VAM_CODE_ALREADY_EXISTS,
            ..
        }) => Err(Not::Taken),
        Err(AppHandlerCallError::Guest { code, message }) => Err(Not::Refused { code, message }),
        Err(e) => Err(Not::NoAnswer(format!("{e:?}"))),
    }
}

/// The `AskAppData` exchange over an open guest connection.
pub async fn ask_app_data_over<S>(
    stream: &mut S,
    req: &AskAppDataRequest,
    wait: Duration,
) -> Result<AskAnswer, AppHandlerCallError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let unreadable =
        || AppHandlerCallError::Protocol("The guest's answer could not be read".to_string());
    let payload = app_exchange(stream, "AskAppData", req.encode_to_vec(), wait).await?;
    let answer = AskAppDataResponse::decode(&*payload).map_err(|_| unreadable())?;
    if answer.answer_json.len() > MAX_ANSWER_BYTES {
        return Err(unreadable());
    }
    let mut answer = serde_json::from_slice(&answer.answer_json).map_err(|_| unreadable())?;
    if let AskAnswer::Stopped(stopped) = &mut answer {
        if let Some((end, _)) = stopped.detail.char_indices().nth(MAX_DETAIL_CHARS) {
            stopped.detail.truncate(end);
        }
    }
    keeps_the_limits(&answer)
        .then_some(answer)
        .ok_or_else(unreadable)
}

/// The machine is not trusted to keep the limits of `vam-ask` (UA-R91, UA-R95).
fn keeps_the_limits(answer: &AskAnswer) -> bool {
    let bytes = |json: serde_json::Result<Vec<u8>>| json.map_or(usize::MAX, |json| json.len());
    match answer {
        AskAnswer::Rows(rows) => {
            rows.rows.len() <= MAX_ROWS && bytes(serde_json::to_vec(&rows.rows)) <= MAX_ROWS_BYTES
        }
        AskAnswer::Tables(tables) => bytes(serde_json::to_vec(&tables.tables)) <= MAX_TABLES_BYTES,
        AskAnswer::Stopped(_) => true,
    }
}

/// The `RunAppHandler` exchange over an open guest connection.
pub async fn run_app_handler_over<S>(
    stream: &mut S,
    req: &RunAppHandlerRequest,
    wait: Duration,
) -> Result<RunAppHandlerResponse, AppHandlerCallError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let payload = app_exchange(stream, "RunAppHandler", req.encode_to_vec(), wait).await?;
    RunAppHandlerResponse::decode(&*payload)
        .map_err(|e| AppHandlerCallError::Protocol(format!("Failed to decode response: {e}")))
}

/// One request about an app over an open guest connection, and the payload of its answer: one
/// frame out, one back (or a chunked stream when the response is over one 64 KiB frame; the
/// handler's stdout cap is 256 KiB). A `RunAppHandler` or `PutNewFolder` request over one frame
/// goes in pieces too (FA-R41, TA-R132), up to 2 MiB.
async fn app_exchange<S>(
    stream: &mut S,
    method: &str,
    payload: Vec<u8>,
    wait: Duration,
) -> Result<Vec<u8>, AppHandlerCallError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    const CORRELATION_ID: u32 = 103;
    let env = VsockEnvelope {
        method: method.to_string(),
        correlation_id: CORRELATION_ID,
        payload,
        error: None,
        trace_context: None,
    };
    let bytes = env.encode_to_vec();
    let in_pieces = matches!(method, "RunAppHandler" | "PutNewFolder");
    let frames = if in_pieces && bytes.len() > MAX_PAYLOAD_SIZE {
        if bytes.len() > MAX_REQUEST_ENVELOPE_BYTES {
            return Err(AppHandlerCallError::Protocol(
                "The request is too large to send".to_string(),
            ));
        }
        split_payload(&bytes, CORRELATION_ID, REQUEST_STREAM_FRAME)
    } else {
        vec![Frame {
            frame_type: FrameType::ControlGrpc,
            correlation_id: CORRELATION_ID,
            payload: Bytes::from(bytes),
        }]
    };
    let write = async {
        for frame in &frames {
            frame.write_to(stream).await?;
        }
        Ok::<_, std::io::Error>(())
    };
    // A guest that stops reading must not hold a long request forever.
    match tokio::time::timeout(wait, write).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            return Err(AppHandlerCallError::Transport(format!(
                "Failed to write frame: {e}"
            )))
        }
        Err(_) => {
            return Err(AppHandlerCallError::Timeout(format!(
                "Guest app handler did not take the request within {}s",
                wait.as_secs()
            )))
        }
    }

    // One `ControlGrpc` frame, or (a response over one frame) `Stdout` chunks of the encoded
    // envelope up to the end-of-message chunk. The wait covers the whole answer.
    let read = async {
        let first = Frame::read_from(stream).await?;
        if first.frame_type != RESPONSE_STREAM_FRAME {
            return Ok(first);
        }
        let mut reassembler = MessageReassembler::new(MAX_RESPONSE_BYTES);
        let mut frame = first;
        loop {
            if frame.frame_type != RESPONSE_STREAM_FRAME || frame.correlation_id != CORRELATION_ID {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "unexpected frame inside a chunked response",
                ));
            }
            if let Some(whole) = reassembler.handle_frame(&frame)? {
                return Ok(Frame {
                    frame_type: FrameType::ControlGrpc,
                    correlation_id: CORRELATION_ID,
                    payload: whole,
                });
            }
            frame = Frame::read_from(stream).await?;
        }
    };
    let frame_in = match tokio::time::timeout(wait, read).await {
        Ok(Ok(f)) => f,
        Ok(Err(e)) => {
            return Err(AppHandlerCallError::Transport(format!(
                "Failed to read frame: {e}"
            )))
        }
        Err(_) => {
            return Err(AppHandlerCallError::Timeout(format!(
                "Guest app handler did not answer within {}s",
                wait.as_secs()
            )))
        }
    };
    if frame_in.frame_type != FrameType::ControlGrpc {
        return Err(AppHandlerCallError::Protocol(format!(
            "Unexpected frame type from guest response: {:?}",
            frame_in.frame_type
        )));
    }
    let env_in = VsockEnvelope::decode(&*frame_in.payload)
        .map_err(|e| AppHandlerCallError::Protocol(format!("Failed to decode envelope: {e}")))?;
    let expected = format!("{method}Response");
    if env_in.correlation_id != CORRELATION_ID || env_in.method != expected {
        return Err(AppHandlerCallError::Protocol(format!(
            "Expected {expected}, got '{}'",
            env_in.method
        )));
    }
    if let Some(err) = env_in.error {
        return Err(
            if err.code == VAM_CODE_UNAVAILABLE
                && err.message.starts_with(APP_HANDLER_MACHINE_UNAVAILABLE)
            {
                AppHandlerCallError::MachineUnavailable(err.message)
            } else {
                AppHandlerCallError::Guest {
                    code: err.code,
                    message: err.message,
                }
            },
        );
    }
    Ok(env_in.payload)
}

/// Sends the guest `Shutdown` RPC and waits for the grace period so the guest can flush Drive9.
pub async fn request_guest_shutdown<P: AsRef<Path>>(
    vsock_uds_path: P,
    grace_secs: u64,
) -> Result<(), String> {
    let mut stream = host_dial(vsock_uds_path.as_ref(), 52)
        .await
        .map_err(|e| format!("Failed to dial guest vsock Port 52: {}", e))?;

    let req = ShutdownRequest {
        reason: "host terminate".to_string(),
        grace_period: Some(prost_types::Duration {
            seconds: grace_secs as i64,
            nanos: 0,
        }),
    };

    let mut payload = Vec::new();
    req.encode(&mut payload)
        .map_err(|e| format!("Failed to encode ShutdownRequest: {}", e))?;

    let env = VsockEnvelope {
        method: "Shutdown".to_string(),
        correlation_id: 201,
        payload,
        error: None,
        trace_context: None,
    };

    let mut env_payload = Vec::new();
    env.encode(&mut env_payload)
        .map_err(|e| format!("Failed to encode envelope: {}", e))?;

    let frame = Frame {
        frame_type: FrameType::ControlGrpc,
        correlation_id: 201,
        payload: Bytes::from(env_payload),
    };

    frame
        .write_to(&mut stream)
        .await
        .map_err(|e| format!("Failed to write Shutdown frame: {}", e))?;

    let frame_in = tokio::time::timeout(
        Duration::from_secs(grace_secs + 2),
        Frame::read_from(&mut stream),
    )
    .await
    .map_err(|_| "Timed out waiting for ShutdownResponse".to_string())?
    .map_err(|e| format!("Failed to read ShutdownResponse frame: {}", e))?;

    if frame_in.frame_type != FrameType::ControlGrpc {
        return Err(format!(
            "Unexpected frame type from guest Shutdown response: {:?}",
            frame_in.frame_type
        ));
    }

    let env_in = VsockEnvelope::decode(&*frame_in.payload)
        .map_err(|e| format!("Failed to decode Shutdown envelope: {}", e))?;

    if let Some(err) = env_in.error {
        return Err(format!(
            "Shutdown failed with guest error (code {}): {}",
            err.code, err.message
        ));
    }

    let _response = ShutdownResponse::decode(&*env_in.payload)
        .map_err(|e| format!("Failed to decode ShutdownResponse: {}", e))?;

    sleep(Duration::from_millis(grace_secs * 1000 + 500)).await;
    Ok(())
}

/// Longest wait for the restored guest to accept the connection and answer
/// `ResumeFromSnapshot`. A healthy restore answers in under 100 ms; the 30 s is
/// slack for a slow runner. A guest that never answers (a bad bake) is the only
/// case that waits it out, then the session boots cold.
pub const RESEED_TIMEOUT: Duration = Duration::from_secs(30);

/// Env override for [`RESEED_TIMEOUT`], in whole seconds.
pub const RESEED_TIMEOUT_ENV: &str = "VAM_RESEED_TIMEOUT_SECS";

/// The reseed timeout: `VAM_RESEED_TIMEOUT_SECS` when it is a positive integer,
/// else [`RESEED_TIMEOUT`].
pub fn reseed_timeout() -> Duration {
    std::env::var(RESEED_TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(Duration::from_secs)
        .unwrap_or(RESEED_TIMEOUT)
}

/// Re-seeds guest entropy, clock, and lease generation after golden snapshot restore.
pub async fn reseed_guest_after_snapshot<P: AsRef<Path>>(
    vsock_uds_path: P,
    lease_min_generation: i64,
) -> Result<(), String> {
    reseed_with_timeout(vsock_uds_path, lease_min_generation, reseed_timeout()).await
}

/// [`reseed_guest_after_snapshot`] with an explicit timeout, applied to the dial
/// (the `CONNECT` answer) and, separately, to the response.
pub async fn reseed_with_timeout<P: AsRef<Path>>(
    vsock_uds_path: P,
    lease_min_generation: i64,
    timeout: Duration,
) -> Result<(), String> {
    use rand::RngCore;
    let t_dial = std::time::Instant::now();
    let mut stream = tokio::time::timeout(timeout, host_dial(vsock_uds_path.as_ref(), 52))
        .await
        .map_err(|_| "Timed out dialing guest vsock Port 52 for reseed".to_string())?
        .map_err(|e| format!("Failed to dial guest vsock Port 52 for reseed: {}", e))?;
    let dial_ms = t_dial.elapsed().as_millis();

    let mut entropy = [0u8; 256];
    rand::thread_rng().fill_bytes(&mut entropy);
    let clock_unix_nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);

    let req = vam_spec::v1::ResumeFromSnapshotRequest {
        entropy: entropy.to_vec(),
        clock_unix_nanos,
        lease_min_generation,
    };

    let mut payload = Vec::new();
    req.encode(&mut payload)
        .map_err(|e| format!("Failed to encode ResumeFromSnapshotRequest: {}", e))?;

    let env = VsockEnvelope {
        method: "ResumeFromSnapshot".to_string(),
        correlation_id: 301,
        payload,
        error: None,
        trace_context: None,
    };

    let mut env_payload = Vec::new();
    env.encode(&mut env_payload)
        .map_err(|e| format!("Failed to encode envelope: {}", e))?;

    let frame = Frame {
        frame_type: FrameType::ControlGrpc,
        correlation_id: 301,
        payload: Bytes::from(env_payload),
    };

    let t_write = std::time::Instant::now();
    frame
        .write_to(&mut stream)
        .await
        .map_err(|e| format!("Failed to write ResumeFromSnapshot frame: {}", e))?;
    let write_ms = t_write.elapsed().as_millis();

    let t_resp = std::time::Instant::now();
    let frame_in = tokio::time::timeout(timeout, Frame::read_from(&mut stream))
        .await
        .map_err(|_| "Timed out waiting for ResumeFromSnapshotResponse".to_string())?
        .map_err(|e| format!("Failed to read ResumeFromSnapshotResponse: {}", e))?;
    eprintln!(
        "[orchestrator] reseed timing: dial={}ms write={}ms response={}ms",
        dial_ms,
        write_ms,
        t_resp.elapsed().as_millis()
    );

    if frame_in.frame_type != FrameType::ControlGrpc {
        return Err(format!(
            "Unexpected frame type from guest reseed response: {:?}",
            frame_in.frame_type
        ));
    }

    let env_in = VsockEnvelope::decode(&*frame_in.payload)
        .map_err(|e| format!("Failed to decode reseed envelope: {}", e))?;

    if let Some(err) = env_in.error {
        return Err(format!(
            "ResumeFromSnapshot failed (code {}): {}",
            err.code, err.message
        ));
    }

    if env_in.method != "ResumeFromSnapshotResponse" {
        return Err(format!(
            "Expected ResumeFromSnapshotResponse, got '{}'",
            env_in.method
        ));
    }

    let response = vam_spec::v1::ResumeFromSnapshotResponse::decode(&*env_in.payload)
        .map_err(|e| format!("Failed to decode ResumeFromSnapshotResponse: {}", e))?;

    if !response.accepted {
        return Err("guest rejected ResumeFromSnapshot".to_string());
    }

    Ok(())
}

/// Longest the golden bake waits for the guest to confirm it is ready to be
/// snapshotted (`PrepareForSnapshot`), dial, reply and close together.
pub const BAKE_READY_TIMEOUT: Duration = Duration::from_secs(20);

/// Env override for [`BAKE_READY_TIMEOUT`], in whole seconds.
pub const BAKE_READY_TIMEOUT_ENV: &str = "VAM_BAKE_READY_TIMEOUT_SECS";

/// The bake's ready timeout: `VAM_BAKE_READY_TIMEOUT_SECS` when it is a positive
/// integer, else [`BAKE_READY_TIMEOUT`].
pub fn bake_ready_timeout() -> Duration {
    std::env::var(BAKE_READY_TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(Duration::from_secs)
        .unwrap_or(BAKE_READY_TIMEOUT)
}

/// What [`prepare_guest_for_snapshot`] saw, for the bake's timing line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrepareTiming {
    pub dial_ms: u128,
    pub reply_ms: u128,
    /// False when the guest answered but its end never closed within the wait. The
    /// bake still goes on (a short settle replaces the EOF) and logs it.
    pub eof_seen: bool,
}

/// How long the host waits for the guest's EOF after its ready reply.
const PREPARE_EOF_WAIT: Duration = Duration::from_secs(2);

/// Asks the golden bake guest to confirm it is quiescent: the guest answers from
/// its accept loop (so no dial is outstanding and, in the bake VM, no flush loop or
/// egress connector exists), then closes its end. Returns once the guest's close
/// reached the host, so the caller can pause the VM with no connection mid
/// teardown. The whole exchange is bounded by `timeout`; a guest that never
/// answers is an error, and the bake must then be thrown away.
pub async fn prepare_guest_for_snapshot<P: AsRef<Path>>(
    vsock_uds_path: P,
    timeout: Duration,
) -> Result<PrepareTiming, String> {
    use tokio::io::AsyncReadExt;
    let deadline = tokio::time::Instant::now() + timeout;
    let remaining = |what: &str| -> Result<Duration, String> {
        deadline
            .checked_duration_since(tokio::time::Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| format!("Timed out {what} (PrepareForSnapshot, {timeout:?})"))
    };

    // The guest listener exists from before registration, but a refused dial (the
    // mux is still coming up) is retried until the deadline.
    let t_dial = std::time::Instant::now();
    let mut stream = loop {
        let left = remaining("dialing the guest")?;
        match tokio::time::timeout(left, host_dial(vsock_uds_path.as_ref(), 52)).await {
            Ok(Ok(s)) => break s,
            Ok(Err(_)) => sleep(Duration::from_millis(50)).await,
            Err(_) => {
                return Err(format!(
                    "Timed out dialing the guest (PrepareForSnapshot, {timeout:?})"
                ))
            }
        }
    };
    let dial_ms = t_dial.elapsed().as_millis();

    let env = VsockEnvelope {
        method: "PrepareForSnapshot".to_string(),
        correlation_id: 302,
        payload: Vec::new(),
        error: None,
        trace_context: None,
    };
    let mut env_payload = Vec::new();
    env.encode(&mut env_payload)
        .map_err(|e| format!("Failed to encode envelope: {}", e))?;
    let frame = Frame {
        frame_type: FrameType::ControlGrpc,
        correlation_id: 302,
        payload: Bytes::from(env_payload),
    };
    frame
        .write_to(&mut stream)
        .await
        .map_err(|e| format!("Failed to write PrepareForSnapshot frame: {}", e))?;

    let t_reply = std::time::Instant::now();
    let left = remaining("waiting for the guest's ready reply")?;
    let frame_in = tokio::time::timeout(left, Frame::read_from(&mut stream))
        .await
        .map_err(|_| format!("Timed out waiting for PrepareForSnapshotResponse ({timeout:?})"))?
        .map_err(|e| format!("Failed to read PrepareForSnapshotResponse: {}", e))?;
    let reply_ms = t_reply.elapsed().as_millis();
    if frame_in.frame_type != FrameType::ControlGrpc {
        return Err(format!(
            "Unexpected frame type from guest prepare response: {:?}",
            frame_in.frame_type
        ));
    }
    let env_in = VsockEnvelope::decode(&*frame_in.payload)
        .map_err(|e| format!("Failed to decode prepare envelope: {}", e))?;
    if let Some(err) = env_in.error {
        return Err(format!(
            "PrepareForSnapshot refused (code {}): {}",
            err.code, err.message
        ));
    }
    if env_in.method != "PrepareForSnapshotResponse" {
        return Err(format!(
            "Expected PrepareForSnapshotResponse, got '{}'",
            env_in.method
        ));
    }

    // The guest closes its end right after replying. EOF (or a reset) here means
    // that close has reached the host.
    let eof_wait =
        PREPARE_EOF_WAIT.min(deadline.saturating_duration_since(tokio::time::Instant::now()));
    let mut buf = [0u8; 64];
    let eof_seen = tokio::time::timeout(eof_wait, async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
    .await
    .is_ok();
    // Settle: the guest has issued its close and has nothing left to run.
    sleep(Duration::from_millis(if eof_seen { 20 } else { 100 })).await;
    Ok(PrepareTiming {
        dial_ms,
        reply_ms,
        eof_seen,
    })
}

#[cfg(test)]
mod reseed_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;
    use vam_spec::v1::ResumeFromSnapshotResponse;

    #[derive(Clone, Copy)]
    enum Mux {
        /// Answers `OK 52`, then replies after the delay.
        ReplyAfter(Duration),
        /// Answers `OK 52`, then never replies.
        NoReply,
        /// Never answers the `CONNECT` line.
        NoOk,
    }

    /// A stand-in for Firecracker's vsock mux plus the guest's reseed handler.
    fn spawn_fake_mux(dir: &tempfile::TempDir, mode: Mux) -> std::path::PathBuf {
        let path = dir.path().join("vsock.socket");
        let listener = UnixListener::bind(&path).expect("bind fake mux");
        tokio::spawn(async move {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let mut line = [0u8; 1];
            loop {
                if s.read_exact(&mut line).await.is_err() || line[0] == b'\n' {
                    break;
                }
            }
            if matches!(mode, Mux::NoOk) {
                tokio::time::sleep(Duration::from_secs(60)).await;
                return;
            }
            let _ = s.write_all(b"OK 52\n").await;
            let Ok(req) = Frame::read_from(&mut s).await else {
                return;
            };
            match mode {
                Mux::ReplyAfter(d) => tokio::time::sleep(d).await,
                _ => {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    return;
                }
            }
            let mut payload = Vec::new();
            ResumeFromSnapshotResponse { accepted: true }
                .encode(&mut payload)
                .unwrap();
            let mut env = Vec::new();
            VsockEnvelope {
                method: "ResumeFromSnapshotResponse".to_string(),
                correlation_id: req.correlation_id,
                payload,
                error: None,
                trace_context: None,
            }
            .encode(&mut env)
            .unwrap();
            let _ = Frame {
                frame_type: FrameType::ControlGrpc,
                correlation_id: req.correlation_id,
                payload: Bytes::from(env),
            }
            .write_to(&mut s)
            .await;
        });
        path
    }

    #[tokio::test]
    async fn slow_guest_reply_is_accepted_within_the_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let path = spawn_fake_mux(&dir, Mux::ReplyAfter(Duration::from_millis(1500)));
        let r = reseed_with_timeout(&path, 1, Duration::from_secs(5)).await;
        assert!(r.is_ok(), "{r:?}");
    }

    #[tokio::test]
    async fn silent_guest_times_out_on_the_response() {
        let dir = tempfile::tempdir().unwrap();
        let path = spawn_fake_mux(&dir, Mux::NoReply);
        let r = reseed_with_timeout(&path, 1, Duration::from_millis(300)).await;
        assert_eq!(
            r.unwrap_err(),
            "Timed out waiting for ResumeFromSnapshotResponse"
        );
    }

    #[tokio::test]
    async fn dial_without_ok_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = spawn_fake_mux(&dir, Mux::NoOk);
        let r = reseed_with_timeout(&path, 1, Duration::from_millis(300)).await;
        assert_eq!(
            r.unwrap_err(),
            "Timed out dialing guest vsock Port 52 for reseed"
        );
    }

    #[test]
    fn reseed_timeout_defaults_and_honours_the_env_override() {
        // One test owns the variable so parallel tests cannot race on it.
        std::env::remove_var(RESEED_TIMEOUT_ENV);
        assert_eq!(reseed_timeout(), RESEED_TIMEOUT);
        std::env::set_var(RESEED_TIMEOUT_ENV, "45");
        assert_eq!(reseed_timeout(), Duration::from_secs(45));
        std::env::set_var(RESEED_TIMEOUT_ENV, "0");
        assert_eq!(reseed_timeout(), RESEED_TIMEOUT);
        std::env::set_var(RESEED_TIMEOUT_ENV, "soon");
        assert_eq!(reseed_timeout(), RESEED_TIMEOUT);
        std::env::remove_var(RESEED_TIMEOUT_ENV);
    }
}

#[cfg(test)]
mod prepare_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;

    #[derive(Clone, Copy)]
    enum Guest {
        /// `OK 52`, reply, close.
        ReplyAndClose,
        /// `OK 52`, reply, keep the connection open.
        ReplyKeepOpen,
        /// `OK 52`, then never reply.
        Silent,
        /// Never answers the `CONNECT` line.
        NoOk,
        /// `OK 52`, then an error envelope.
        Refuse,
    }

    fn fake_mux(dir: &tempfile::TempDir, mode: Guest) -> std::path::PathBuf {
        let path = dir.path().join("vsock.socket");
        let listener = UnixListener::bind(&path).expect("bind fake mux");
        tokio::spawn(async move {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let mut b = [0u8; 1];
            loop {
                if s.read_exact(&mut b).await.is_err() || b[0] == b'\n' {
                    break;
                }
            }
            if matches!(mode, Guest::NoOk) {
                tokio::time::sleep(Duration::from_secs(60)).await;
                return;
            }
            let _ = s.write_all(b"OK 52\n").await;
            let Ok(req) = Frame::read_from(&mut s).await else {
                return;
            };
            let env_in = VsockEnvelope::decode(&*req.payload).unwrap();
            assert_eq!(env_in.method, "PrepareForSnapshot");
            assert!(env_in.payload.is_empty());
            if matches!(mode, Guest::Silent) {
                tokio::time::sleep(Duration::from_secs(60)).await;
                return;
            }
            let error = matches!(mode, Guest::Refuse).then(|| vam_spec::v1::ErrorStatus {
                code: 12,
                message: "not a bake guest".to_string(),
                details: Vec::new(),
                retryable: false,
            });
            let mut env = Vec::new();
            VsockEnvelope {
                method: "PrepareForSnapshotResponse".to_string(),
                correlation_id: req.correlation_id,
                payload: Vec::new(),
                error,
                trace_context: None,
            }
            .encode(&mut env)
            .unwrap();
            let _ = Frame {
                frame_type: FrameType::ControlGrpc,
                correlation_id: req.correlation_id,
                payload: Bytes::from(env),
            }
            .write_to(&mut s)
            .await;
            if matches!(mode, Guest::ReplyKeepOpen) {
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            // ReplyAndClose and Refuse: dropping `s` closes it.
        });
        path
    }

    #[tokio::test]
    async fn guest_that_replies_and_closes_is_ready() {
        let dir = tempfile::tempdir().unwrap();
        let path = fake_mux(&dir, Guest::ReplyAndClose);
        let t = prepare_guest_for_snapshot(&path, Duration::from_secs(5))
            .await
            .unwrap();
        assert!(t.eof_seen, "the guest's close must be seen: {t:?}");
    }

    #[tokio::test]
    async fn guest_that_replies_but_stays_connected_is_ready_without_eof() {
        let dir = tempfile::tempdir().unwrap();
        let path = fake_mux(&dir, Guest::ReplyKeepOpen);
        // The reply is what counts; the missing EOF is reported, not fatal. The wait
        // for EOF is bounded by the overall timeout.
        let t = prepare_guest_for_snapshot(&path, Duration::from_millis(900))
            .await
            .unwrap();
        assert!(!t.eof_seen);
    }

    #[tokio::test]
    async fn silent_guest_times_out_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = fake_mux(&dir, Guest::Silent);
        let started = std::time::Instant::now();
        let err = prepare_guest_for_snapshot(&path, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(
            err.contains("Timed out waiting for PrepareForSnapshotResponse"),
            "{err}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn dial_without_ok_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = fake_mux(&dir, Guest::NoOk);
        let err = prepare_guest_for_snapshot(&path, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(err.contains("Timed out dialing the guest"), "{err}");
    }

    #[tokio::test]
    async fn missing_mux_times_out_instead_of_spinning() {
        let dir = tempfile::tempdir().unwrap();
        let err =
            prepare_guest_for_snapshot(dir.path().join("none.socket"), Duration::from_millis(300))
                .await
                .unwrap_err();
        assert!(err.contains("Timed out dialing the guest"), "{err}");
    }

    #[tokio::test]
    async fn error_reply_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = fake_mux(&dir, Guest::Refuse);
        let err = prepare_guest_for_snapshot(&path, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err.contains("PrepareForSnapshot refused"), "{err}");
    }

    #[test]
    fn bake_ready_timeout_defaults_and_honours_the_env_override() {
        // One test owns the variable so parallel tests cannot race on it.
        std::env::remove_var(BAKE_READY_TIMEOUT_ENV);
        assert_eq!(bake_ready_timeout(), BAKE_READY_TIMEOUT);
        std::env::set_var(BAKE_READY_TIMEOUT_ENV, "7");
        assert_eq!(bake_ready_timeout(), Duration::from_secs(7));
        std::env::set_var(BAKE_READY_TIMEOUT_ENV, "0");
        assert_eq!(bake_ready_timeout(), BAKE_READY_TIMEOUT);
        std::env::remove_var(BAKE_READY_TIMEOUT_ENV);
    }
}

#[cfg(test)]
mod app_handler_client_tests {
    use super::*;
    use vam_spec::v1::ErrorStatus;

    /// A guest that reads one request and answers with `answer`.
    async fn fake_guest(
        mut guest: tokio::io::DuplexStream,
        answer: Result<RunAppHandlerResponse, ErrorStatus>,
    ) -> RunAppHandlerRequest {
        let frame = Frame::read_from(&mut guest).await.unwrap();
        let env = VsockEnvelope::decode(&*frame.payload).unwrap();
        assert_eq!(env.method, "RunAppHandler");
        let req = RunAppHandlerRequest::decode(&*env.payload).unwrap();
        let (payload, error) = match answer {
            Ok(r) => (r.encode_to_vec(), None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let out = VsockEnvelope {
            method: "RunAppHandlerResponse".into(),
            correlation_id: env.correlation_id,
            payload,
            error,
            trace_context: None,
        };
        Frame {
            frame_type: FrameType::ControlGrpc,
            correlation_id: env.correlation_id,
            payload: Bytes::from(out.encode_to_vec()),
        }
        .write_to(&mut guest)
        .await
        .unwrap();
        req
    }

    fn request() -> RunAppHandlerRequest {
        RunAppHandlerRequest {
            argv: vec!["python3".into(), "handler.py".into()],
            cwd: "/mnt/drive9/workspace/app".into(),
            stdin: b"{\"v\":1}".to_vec(),
            snapshot_path: "snapshot.json".into(),
            max_output_bytes: 4096,
            ..Default::default()
        }
    }

    /// The envelope that carries `req`, as it goes out.
    fn envelope(req: &RunAppHandlerRequest) -> VsockEnvelope {
        VsockEnvelope {
            method: "RunAppHandler".into(),
            correlation_id: 103,
            payload: req.encode_to_vec(),
            error: None,
            trace_context: None,
        }
    }

    /// A request whose envelope is exactly `bytes` long.
    fn sized(bytes: usize) -> RunAppHandlerRequest {
        let mut req = request();
        req.stdin = vec![b'x'; bytes];
        let over = envelope(&req).encoded_len() - bytes;
        req.stdin.truncate(bytes - over);
        assert_eq!(envelope(&req).encoded_len(), bytes);
        req
    }

    /// The frames that `req` goes out as, read by a guest that then closes.
    async fn sent(req: RunAppHandlerRequest) -> (Vec<Frame>, AppHandlerCallError) {
        let (mut host, mut guest) = tokio::io::duplex(1 << 16);
        let reader = tokio::spawn(async move {
            let mut frames = Vec::new();
            loop {
                let Ok(frame) = Frame::read_from(&mut guest).await else {
                    break frames;
                };
                let last = frame.frame_type == FrameType::ControlGrpc
                    || vam_vsock::frame::StreamChunk::decode(&frame.payload)
                        .unwrap()
                        .end_of_message;
                frames.push(frame);
                if last {
                    break frames;
                }
            }
        });
        let error = run_app_handler_over(&mut host, &req, Duration::from_secs(5))
            .await
            .unwrap_err();
        drop(host);
        (reader.await.unwrap(), error)
    }

    #[test]
    fn the_host_and_the_guest_agree_on_long_requests() {
        assert_eq!(
            REQUEST_STREAM_FRAME,
            vam_runtime::app_handler::REQUEST_STREAM_FRAME
        );
        assert_eq!(
            MAX_REQUEST_ENVELOPE_BYTES,
            vam_runtime::app_handler::MAX_REQUEST_ENVELOPE_BYTES
        );
    }

    #[tokio::test]
    async fn an_old_apps_request_is_byte_for_byte_as_before() {
        let (frames, _) = sent(request()).await;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].frame_type, FrameType::ControlGrpc);
        assert_eq!(
            &frames[0].payload[..],
            b"\x0a\x0dRunAppHandler\x10\x67\x1a\x4b\
              \x0a\x07python3\x0a\x0ahandler.py\
              \x12\x19/mnt/drive9/workspace/app\
              \x1a\x07{\"v\":1}\
              \x28\x80\x20\
              \x32\x0dsnapshot.json"
        );
    }

    #[tokio::test]
    async fn a_request_goes_in_pieces_only_over_one_frame() {
        let (frames, _) = sent(sized(MAX_PAYLOAD_SIZE)).await;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].frame_type, FrameType::ControlGrpc);

        let req = sized(MAX_PAYLOAD_SIZE + 1);
        let (mut host, mut guest) = tokio::io::duplex(1 << 16);
        let reader = tokio::spawn(async move {
            let first = Frame::read_from(&mut guest).await.unwrap();
            assert_eq!(first.frame_type, FrameType::Stdin);
            vam_runtime::app_handler::read_request(&mut guest, first).await
        });
        let _ = run_app_handler_over(&mut host, &req, Duration::from_secs(5)).await;
        assert_eq!(reader.await.unwrap().unwrap(), envelope(&req));
    }

    #[tokio::test]
    async fn a_request_over_2_mib_is_not_sent() {
        let req = sized(MAX_REQUEST_ENVELOPE_BYTES);
        let (mut host, mut guest) = tokio::io::duplex(1 << 16);
        let reader = tokio::spawn(async move {
            let first = Frame::read_from(&mut guest).await.unwrap();
            vam_runtime::app_handler::read_request(&mut guest, first).await
        });
        let _ = run_app_handler_over(&mut host, &req, Duration::from_secs(5)).await;
        assert_eq!(reader.await.unwrap().unwrap(), envelope(&req));

        let (frames, error) = sent(sized(MAX_REQUEST_ENVELOPE_BYTES + 1)).await;
        assert!(frames.is_empty());
        assert!(
            matches!(error, AppHandlerCallError::Protocol(_)),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn the_response_comes_back_whole() {
        let (mut host, guest) = tokio::io::duplex(1 << 16);
        let resp = RunAppHandlerResponse {
            exit_code: 0,
            stdout: b"{}".to_vec(),
            stderr_tail: b"warn".to_vec(),
            snapshot_written: true,
            ..Default::default()
        };
        let g = tokio::spawn(fake_guest(guest, Ok(resp.clone())));
        let got = run_app_handler_over(&mut host, &request(), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(got, resp);
        assert_eq!(g.await.unwrap(), request());
    }

    /// A guest that answers with the envelope split into chunks, as the real guest does for a
    /// response over one frame.
    async fn chunked_guest(mut guest: tokio::io::DuplexStream, resp: RunAppHandlerResponse) {
        let frame = Frame::read_from(&mut guest).await.unwrap();
        let out = VsockEnvelope {
            method: "RunAppHandlerResponse".into(),
            correlation_id: frame.correlation_id,
            payload: resp.encode_to_vec(),
            error: None,
            trace_context: None,
        };
        let frames = vam_vsock::frame::split_payload(
            &out.encode_to_vec(),
            frame.correlation_id,
            vam_runtime::app_handler::RESPONSE_STREAM_FRAME,
        );
        assert!(frames.len() > 1, "the test needs a multi-frame answer");
        for f in frames {
            f.write_to(&mut guest).await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_response_over_one_frame_comes_back_chunked_up_to_256_kib_of_stdout() {
        assert_eq!(
            RESPONSE_STREAM_FRAME,
            vam_runtime::app_handler::RESPONSE_STREAM_FRAME
        );
        assert_eq!(
            MAX_RESPONSE_BYTES,
            vam_runtime::app_handler::MAX_RESPONSE_BYTES
        );
        let (mut host, guest) = tokio::io::duplex(1 << 16);
        let resp = RunAppHandlerResponse {
            stdout: vec![b'x'; 256 * 1024],
            stderr_tail: vec![b'e'; 4096],
            ..Default::default()
        };
        let g = tokio::spawn(chunked_guest(guest, resp.clone()));
        let got = run_app_handler_over(&mut host, &request(), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(got, resp);
        g.await.unwrap();
    }

    #[tokio::test]
    async fn a_chunked_response_over_the_ceiling_is_refused() {
        let (mut host, guest) = tokio::io::duplex(1 << 16);
        let resp = RunAppHandlerResponse {
            stdout: vec![b'x'; MAX_RESPONSE_BYTES + 1],
            ..Default::default()
        };
        let g = tokio::spawn(chunked_guest(guest, resp));
        let err = run_app_handler_over(&mut host, &request(), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(err, AppHandlerCallError::Transport(_)), "{err:?}");
        g.abort();
    }

    #[tokio::test]
    async fn the_unavailable_error_maps_to_machine_unavailable_and_others_stay_guest_errors() {
        // The text the guest sends is the one the host looks for.
        assert_eq!(
            APP_HANDLER_MACHINE_UNAVAILABLE,
            vam_runtime::app_handler::MACHINE_UNAVAILABLE
        );
        let unavailable =
            vam_runtime::app_handler::AppHandlerError::MachineUnavailable("no abi 4".into());
        let (mut host, guest) = tokio::io::duplex(1 << 16);
        tokio::spawn(fake_guest(
            guest,
            Err(ErrorStatus {
                code: unavailable.code(),
                message: unavailable.to_string(),
                details: vec![],
                retryable: false,
            }),
        ));
        let err = run_app_handler_over(&mut host, &request(), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppHandlerCallError::MachineUnavailable(_)),
            "{err:?}"
        );

        let (mut host, guest) = tokio::io::duplex(1 << 16);
        tokio::spawn(fake_guest(
            guest,
            Err(ErrorStatus {
                code: 3,
                message: "snapshot_path must not contain `..`".into(),
                details: vec![],
                retryable: false,
            }),
        ));
        let err = run_app_handler_over(&mut host, &request(), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppHandlerCallError::Guest { code: 3, .. }),
            "{err:?}"
        );
    }

    /// agent-apps UA-R85, UA-R92: an answer, a guest that is too old, junk and silence.
    #[tokio::test]
    async fn a_question_about_app_data_comes_back_or_says_why() {
        let ask = |answer: Option<(Vec<u8>, i32)>| async move {
            let (mut host, mut guest) = tokio::io::duplex(1 << 16);
            let _guest = tokio::spawn(async move {
                let frame = Frame::read_from(&mut guest).await.unwrap();
                let env = VsockEnvelope::decode(&*frame.payload).unwrap();
                assert_eq!(env.method, "AskAppData");
                let Some((answer_json, code)) = answer else {
                    return std::future::pending().await;
                };
                let out = VsockEnvelope {
                    method: "AskAppDataResponse".into(),
                    correlation_id: env.correlation_id,
                    payload: AskAppDataResponse { answer_json }.encode_to_vec(),
                    error: (code != 0).then(|| ErrorStatus {
                        code,
                        ..Default::default()
                    }),
                    trace_context: None,
                };
                for frame in vam_runtime::app_handler::response_frames(&out) {
                    frame.write_to(&mut guest).await.unwrap();
                }
            });
            let req = AskAppDataRequest::default();
            ask_app_data_over(&mut host, &req, Duration::from_millis(500)).await
        };
        let rows = AskAnswer::Rows(vam_spec::app_ask::Rows {
            columns: vec!["c".repeat(100_000)],
            ..Default::default()
        });
        let whole = ask(Some((serde_json::to_vec(&rows).unwrap(), 0))).await;
        assert_eq!(whole, Ok(rows), "over one frame");
        assert!(matches!(
            ask(Some((vec![], VAM_CODE_UNIMPLEMENTED))).await,
            Err(AppHandlerCallError::Guest { code: 12, .. })
        ));
        assert!(matches!(
            ask(Some((b"junk".to_vec(), 0))).await,
            Err(AppHandlerCallError::Protocol(_))
        ));
        // More than `vam-ask` ever gives.
        let too_much = [
            AskAnswer::Rows(vam_spec::app_ask::Rows {
                rows: vec![vec![]; MAX_ROWS + 1],
                ..Default::default()
            }),
            AskAnswer::Rows(vam_spec::app_ask::Rows {
                rows: vec![vec!["r".repeat(MAX_ROWS_BYTES).into()]],
                ..Default::default()
            }),
            AskAnswer::Tables(vam_spec::app_ask::Tables {
                tables: vec![Default::default(); 1_000],
                missing: usize::MAX,
            }),
        ];
        for answer in too_much {
            assert!(matches!(
                ask(Some((serde_json::to_vec(&answer).unwrap(), 0))).await,
                Err(AppHandlerCallError::Protocol(_))
            ));
        }
        assert!(matches!(
            ask(None).await,
            Err(AppHandlerCallError::Timeout(_))
        ));
    }

    /// What a machine does with the files: answers a code (0 is done), stays silent, or goes.
    #[derive(Clone, Copy)]
    enum Takes {
        Answer(i32),
        Nothing,
        Gone,
    }

    /// TA-R132: a machine that knows the message, gets the request whole also when long, and
    /// one that doesn't, that never answers, or goes away after the message.
    #[tokio::test]
    async fn a_new_folder_is_made_or_says_why_not() {
        let sent = PutNewFolderRequest {
            folder: "apps/todo".into(),
            files: vec![vam_spec::v1::NewFolderFile {
                name: "app.blocks".into(),
                content: vec![b'x'; 200_000],
            }],
        };
        // `old` is a machine with an image from before the message.
        let put = |old: bool, takes: Takes| {
            let sent = sent.clone();
            async move {
                let (mut host, mut guest) = tokio::io::duplex(1 << 16);
                let machine = tokio::spawn(async move {
                    let mut got = Vec::new();
                    while let Ok(frame) = Frame::read_from(&mut guest).await {
                        let env = vam_runtime::app_handler::read_request(&mut guest, frame)
                            .await
                            .unwrap();
                        assert_eq!(env.method, "PutNewFolder");
                        let req = PutNewFolderRequest::decode(&*env.payload).unwrap();
                        let probe = req.files.is_empty();
                        got.push(req);
                        let code = match (old, probe, takes) {
                            (true, ..) => VAM_CODE_UNIMPLEMENTED,
                            (false, true, _) => VAM_CODE_INVALID_ARGUMENT,
                            (false, false, Takes::Answer(code)) => code,
                            (false, false, Takes::Nothing) => return std::future::pending().await,
                            (false, false, Takes::Gone) => break,
                        };
                        let out = VsockEnvelope {
                            method: "PutNewFolderResponse".into(),
                            correlation_id: env.correlation_id,
                            payload: Vec::new(),
                            error: (code != 0).then(|| ErrorStatus {
                                code,
                                ..Default::default()
                            }),
                            trace_context: None,
                        };
                        for frame in vam_runtime::app_handler::response_frames(&out) {
                            frame.write_to(&mut guest).await.unwrap();
                        }
                    }
                    got
                });
                let answer =
                    put_new_folder_over(&mut host, &sent, Duration::from_millis(500)).await;
                drop(host);
                let got = match takes {
                    Takes::Nothing if !old => {
                        machine.abort();
                        Vec::new()
                    }
                    _ => machine.await.unwrap(),
                };
                (answer, got)
            }
        };
        let (answer, got) = put(false, Takes::Answer(0)).await;
        assert_eq!(answer, Ok(()));
        assert_eq!(got, [PutNewFolderRequest::default(), sent.clone()]);
        let (answer, got) = put(true, Takes::Answer(0)).await;
        assert_eq!(answer, Err(PutFolderCallError::Unknown));
        assert_eq!(got.len(), 1, "no file went to it");
        let taken = put(false, Takes::Answer(VAM_CODE_ALREADY_EXISTS)).await.0;
        assert_eq!(taken, Err(PutFolderCallError::Taken));
        let refused = put(false, Takes::Answer(8)).await.0;
        assert!(
            matches!(refused, Err(PutFolderCallError::Refused { code: 8, .. })),
            "{refused:?}"
        );
        for takes in [Takes::Nothing, Takes::Gone] {
            let answer = put(false, takes).await.0;
            assert!(
                matches!(answer, Err(PutFolderCallError::NoAnswer(_))),
                "{answer:?}"
            );
        }
        // Too large is not sent at all, and a machine that says nothing got no file.
        let (mut host, _guest) = tokio::io::duplex(1 << 16);
        let mut large = sent.clone();
        large.files[0].content = vec![b'x'; MAX_NEW_FOLDER_BYTES];
        let answer = put_new_folder_over(&mut host, &large, Duration::from_millis(100)).await;
        assert!(
            matches!(answer, Err(PutFolderCallError::Refused { code: 3, .. })),
            "{answer:?}"
        );
        let answer = put_new_folder_over(&mut host, &sent, Duration::from_millis(100)).await;
        assert!(
            matches!(answer, Err(PutFolderCallError::NotSent(_))),
            "{answer:?}"
        );
    }

    #[tokio::test]
    async fn a_silent_guest_times_out() {
        let (mut host, _guest) = tokio::io::duplex(1 << 16);
        let err = run_app_handler_over(&mut host, &request(), Duration::from_millis(100))
            .await
            .unwrap_err();
        assert!(matches!(err, AppHandlerCallError::Timeout(_)), "{err:?}");
    }
}
