use crate::cache::{is_cache_related_error, note_downgrade, CacheMode, CachePlan, CacheTtl};
use crate::catalog::ModelCatalogEntry;
use crate::error::VamInferenceError;
use crate::mock_script::{self, MockMatchError, MockPlan, MockScripts};
use crate::wire::{is_binding_related_error, note_binding_downgrade, WireOptions};
use async_trait::async_trait;
use base64::Engine as _;
use futures_util::StreamExt;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use vam_security::tls_roots::BundledRoots;
use vam_spec::v1::{
    ErrorStatus, InferenceRequest, InferenceResponseChunk, TokenUsage, ToolCall, ToolSpec,
    VamErrorCode,
};

/// OpenAI-compatible and Anthropic function names match `^[A-Za-z0-9_-]{1,64}$`.
const PROVIDER_TOOL_NAME_MAX_LEN: usize = 64;
const WIRE_ALIAS_HASH_HEX_LEN: usize = 8;
const WIRE_ALIAS_PREFIX_MAX_LEN: usize = PROVIDER_TOOL_NAME_MAX_LEN - 1 - WIRE_ALIAS_HASH_HEX_LEN;

/// Name sent to the model provider.
///
/// `.` becomes `_` so HSP tools (`echo.ping`) stay valid. A name of 64
/// characters or fewer is otherwise unchanged. A longer name is
/// `{prefix}_{8 hex}`: `prefix` is the leading provider-safe characters (at
/// most 55) and the hex is SHA-256 of the full guest name. Cedar, audit, and
/// the guest keep that full name. A returned tool call is mapped back with
/// `wire_to_canonical_names` before it leaves the broker.
fn provider_wire_tool_name(name: &str) -> String {
    let safe = name.replace('.', "_");
    if safe.chars().count() <= PROVIDER_TOOL_NAME_MAX_LEN {
        return safe;
    }
    let prefix = provider_safe_prefix(&safe, WIRE_ALIAS_PREFIX_MAX_LEN);
    let hash = sha256_hex_prefix(name.as_bytes(), WIRE_ALIAS_HASH_HEX_LEN);
    format!("{prefix}_{hash}")
}

fn provider_safe_prefix(safe: &str, max_chars: usize) -> String {
    let mut prefix = String::new();
    for ch in safe.chars().take(max_chars) {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            prefix.push(ch);
        } else {
            prefix.push('_');
        }
    }
    if prefix.is_empty() {
        "tool".to_string()
    } else {
        prefix
    }
}

fn sha256_hex_prefix(bytes: &[u8], hex_len: usize) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    if hex.len() > hex_len {
        hex.truncate(hex_len);
    }
    hex
}

fn wire_to_canonical_names(tools: &[ToolSpec]) -> HashMap<String, String> {
    tools
        .iter()
        .map(|tool| (provider_wire_tool_name(&tool.name), tool.name.clone()))
        .collect()
}

fn canonical_tool_name(wire_to_canonical: &HashMap<String, String>, wire: &str) -> String {
    wire_to_canonical
        .get(wire)
        .cloned()
        .unwrap_or_else(|| wire.to_string())
}

fn tool_parameters_schema(schema_json: &str) -> serde_json::Value {
    if schema_json.is_empty() {
        return serde_json::json!({"type": "object"});
    }
    serde_json::from_str(schema_json).unwrap_or_else(|_| serde_json::json!({"type": "object"}))
}

/// Bounded retry for provider calls. Inference has no external effect, so a
/// request that failed before the first streamed byte may be sent again.
#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    /// Total attempts, the first included.
    pub max_attempts: u32,
    /// Wait before the second attempt; each later wait is four times longer.
    pub base_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(250),
        }
    }
}

/// The longest wait a `retry-after` header can ask for.
const RETRY_AFTER_CAP: Duration = Duration::from_secs(5);

/// 429, 529 (Anthropic overloaded) and 5xx.
fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status.as_u16() == 429 || status.as_u16() == 529 || status.is_server_error()
}

/// Sends the request, again on a retryable status while attempts remain. The
/// last response is returned as it is, so the caller reports its body.
async fn send_with_retry<F>(
    policy: RetryPolicy,
    make_request: F,
) -> Result<reqwest::Response, reqwest::Error>
where
    F: Fn() -> reqwest::RequestBuilder,
{
    let attempts = policy.max_attempts.max(1);
    let mut attempt = 1u32;
    loop {
        let resp = make_request().send().await?;
        if !is_retryable_status(resp.status()) || attempt >= attempts {
            return Ok(resp);
        }
        let asked = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|secs| Duration::from_secs(secs).min(RETRY_AFTER_CAP));
        let backoff = policy
            .base_delay
            .saturating_mul(4u32.saturating_pow(attempt - 1));
        let wait = asked.unwrap_or(backoff).min(RETRY_AFTER_CAP);
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        attempt += 1;
    }
}

#[async_trait]
pub trait InferenceProvider: Send + Sync + std::fmt::Debug {
    async fn infer(
        &self,
        request: InferenceRequest,
        catalog_entry: ModelCatalogEntry,
        api_key: Option<SecretString>,
        plan: &CachePlan,
    ) -> Result<mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>, VamInferenceError>;

    /// Like `infer`, with the run's harness options for this request (thinking mode,
    /// `tool_choice`, effort, reasoning to re-attach). Only the OpenAI-compatible
    /// provider acts on them; the default ignores them.
    async fn infer_with(
        &self,
        request: InferenceRequest,
        catalog_entry: ModelCatalogEntry,
        api_key: Option<SecretString>,
        plan: &CachePlan,
        _wire: &WireOptions,
    ) -> Result<mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>, VamInferenceError>
    {
        self.infer(request, catalog_entry, api_key, plan).await
    }
}

/// The host-side mock model. A request whose messages carry a `mock-script:<id>` marker is answered
/// from that script (see `mock_script`). Every other request gets the content fixtures below.
#[derive(Clone, Default)]
pub struct MockProvider {
    scripts: Option<Arc<MockScripts>>,
    trace: Option<mock_script::MockTraceCallback>,
}

impl std::fmt::Debug for MockProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockProvider")
            .field("scripts", &self.scripts)
            .field("trace", &self.trace.is_some())
            .finish()
    }
}

impl MockProvider {
    pub fn new() -> Self {
        Self::default()
    }

    /// A provider that answers scripted requests from `scripts`.
    pub fn with_scripts(scripts: Arc<MockScripts>) -> Self {
        Self {
            scripts: Some(scripts),
            trace: None,
        }
    }

    /// Reports one `MockTrace` per scripted request to `trace`.
    pub fn with_trace(mut self, trace: Option<mock_script::MockTraceCallback>) -> Self {
        self.trace = trace;
        self
    }
}

/// Streams a scripted reply, or the error chunk that says why there is none.
async fn stream_scripted_reply(
    tx: mpsc::Sender<Result<InferenceResponseChunk, VamInferenceError>>,
    scripts: Option<Arc<MockScripts>>,
    trace: Option<mock_script::MockTraceCallback>,
    script_id: String,
    request: InferenceRequest,
    model: String,
    wire: WireOptions,
) {
    let facts = wire.plan.claude.then(|| mock_script::WireFacts {
        replayed_signatures: wire
            .replay
            .iter()
            .flat_map(|(_, blocks)| blocks.iter())
            .filter(|b| b["type"] == "thinking")
            .filter_map(|b| b["signature"].as_str().map(str::to_string))
            .collect(),
        effort: wire.plan.claude_effort.clone(),
    });
    let (planned, event) = match scripts.as_deref().and_then(|loaded| loaded.get(&script_id)) {
        Some(script) => mock_script::plan_with_trace_with(
            script,
            &request.tools,
            &request.messages,
            vam_spec::compaction::is_resample_hint(request.context_hint.as_ref()),
            Some(model.as_str()),
            facts.as_ref(),
        ),
        None => {
            let err = MockMatchError::NotLoaded { id: script_id };
            let event = mock_script::unmatched_trace(&err, &request.messages);
            (Err(err), event)
        }
    };
    if let Some(trace) = &trace {
        trace(&event);
    }
    match planned {
        Ok(plan) if plan.fail_status.is_some() => {
            let status = plan.fail_status.unwrap_or(500);
            let _ = tx
                .send(Err(VamInferenceError::ProviderError {
                    provider: "mock".to_string(),
                    details: mock_failure_details(status),
                }))
                .await;
        }
        Ok(plan) => {
            if wire.plan.claude {
                wire.slot.put(mock_capture(&plan));
            }
            stream_plan(&tx, plan).await
        }
        Err(err) => {
            let chunk = InferenceResponseChunk {
                delta: String::new(),
                tool_calls: vec![],
                usage: None,
                error: Some(ErrorStatus {
                    code: VamErrorCode::Internal as i32,
                    message: err.to_string(),
                    retryable: false,
                    details: vec![],
                }),
                ..Default::default()
            };
            let _ = tx.send(Ok(chunk)).await;
        }
    }
}

/// The blocks a Claude-path mock reply is made of, as the Anthropic provider would have parsed
/// them: thinking, redacted thinking, text, then tool calls (HB3). Tool names go out as the wire
/// name, like the real stream.
fn mock_capture(plan: &MockPlan) -> crate::wire::ReplyCapture {
    let mut blocks = Vec::new();
    if let Some(t) = &plan.thinking {
        blocks.push(serde_json::json!({
            "type": "thinking",
            "thinking": format!("{}{}", t.text, mock_script::filler(t.filler_bytes)),
            "signature": t.signature,
        }));
    }
    if let Some(data) = &plan.redacted_thinking {
        blocks.push(serde_json::json!({ "type": "redacted_thinking", "data": data }));
    }
    if !plan.text.trim().is_empty() {
        blocks.push(serde_json::json!({ "type": "text", "text": plan.text }));
    }
    for call in plan.tool_call.iter().chain(&plan.also_tool_calls) {
        let input = serde_json::from_str::<serde_json::Value>(&call.arguments)
            .ok()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}));
        blocks.push(serde_json::json!({
            "type": "tool_use",
            "id": call.id,
            "name": provider_wire_tool_name(&call.name),
            "input": input,
        }));
    }
    let dropped = plan
        .input_transformations
        .iter()
        .filter(|e| e["type"] == "thinking_dropped")
        .count();
    crate::wire::ReplyCapture {
        blocks,
        dropped,
        downgraded: false,
    }
}

/// The failure text a real provider's error carries: `HTTP Status <code> <reason>: <body>`.
fn mock_failure_details(status: u16) -> String {
    let code = reqwest::StatusCode::from_u16(status).unwrap_or(reqwest::StatusCode::BAD_GATEWAY);
    format!("HTTP Status {code}: scripted failure")
}

/// Sends a planned reply as text deltas, then its tool call, then the usage chunk.
async fn stream_plan(
    tx: &mpsc::Sender<Result<InferenceResponseChunk, VamInferenceError>>,
    plan: MockPlan,
) {
    let delayed = plan.delay_ms > 0;
    // The reply's reasoning goes first, as a reasoning model streams it.
    if let Some(reasoning) = plan.reasoning.as_deref().filter(|r| !r.is_empty()) {
        let chunk = InferenceResponseChunk {
            reasoning: reasoning.to_string(),
            ..Default::default()
        };
        if tx.send(Ok(chunk)).await.is_err() {
            return;
        }
    }
    let (deltas, pause) = mock_script::plan_deltas(&plan);
    for piece in deltas {
        let chunk = InferenceResponseChunk {
            delta: piece.to_string(),
            tool_calls: vec![],
            usage: None,
            error: None,
            ..Default::default()
        };
        if tx.send(Ok(chunk)).await.is_err() {
            return;
        }
        if delayed {
            tokio::time::sleep(pause).await;
        }
    }
    // A cut-off reply sends no call: the usage, then the error that names the last call (HH-R131).
    let cut_off = plan
        .truncated
        .then(|| {
            plan.also_tool_calls
                .last()
                .or(plan.tool_call.as_ref())
                .map(|c| c.name.clone())
        })
        .flatten();
    if let Some(call) = plan.tool_call.filter(|_| cut_off.is_none()) {
        let mut calls = vec![call];
        calls.extend(plan.also_tool_calls);
        let chunk = InferenceResponseChunk {
            delta: String::new(),
            tool_calls: calls,
            usage: None,
            error: None,
            ..Default::default()
        };
        if tx.send(Ok(chunk)).await.is_err() {
            return;
        }
    }
    let usage = TokenUsage {
        prompt_tokens: plan.prompt_tokens,
        completion_tokens: plan.completion_tokens,
        cached_tokens: plan.cache_read_tokens,
        cache_creation_tokens: plan.cache_write_tokens,
        cached_tokens_unknown: plan.cache_unknown,
        cache_creation_long_tokens: 0,
        total_tokens: plan.prompt_tokens.saturating_add(plan.completion_tokens),
    };
    let final_chunk = InferenceResponseChunk {
        delta: String::new(),
        tool_calls: vec![],
        usage: Some(usage),
        error: None,
        ..Default::default()
    };
    if tx.send(Ok(final_chunk)).await.is_err() {
        return;
    }
    if let Some(tool) = cut_off {
        let _ = tx.send(Ok(output_truncated_chunk(&tool))).await;
    }
}

/// The error chunk of a reply cut off at the output limit while writing a call to `tool`
/// (HH-R122): code `OUT_OF_RANGE`, retryable, the shared `output_truncated:` text.
pub(crate) fn output_truncated_chunk(tool: &str) -> InferenceResponseChunk {
    InferenceResponseChunk {
        error: Some(ErrorStatus {
            code: VamErrorCode::OutOfRange as i32,
            message: vam_spec::call_check::output_truncated_message(tool),
            retryable: true,
            details: vec![],
        }),
        ..Default::default()
    }
}

#[async_trait]
impl InferenceProvider for MockProvider {
    async fn infer(
        &self,
        request: InferenceRequest,
        catalog_entry: ModelCatalogEntry,
        api_key: Option<SecretString>,
        plan: &CachePlan,
    ) -> Result<mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>, VamInferenceError>
    {
        self.infer_with(
            request,
            catalog_entry,
            api_key,
            plan,
            &WireOptions::default(),
        )
        .await
    }

    /// The mock reads the wire options only for a Claude-path model (HB3): it leaves the reply's
    /// blocks in the host slot as the Anthropic provider does, and its rules can read what the
    /// request replayed and the effort it carries.
    async fn infer_with(
        &self,
        request: InferenceRequest,
        catalog_entry: ModelCatalogEntry,
        _api_key: Option<SecretString>,
        _plan: &CachePlan,
        wire: &WireOptions,
    ) -> Result<mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>, VamInferenceError>
    {
        let (tx, rx) = mpsc::channel(32);

        // Check if there are any messages
        if request.messages.is_empty() {
            return Err(VamInferenceError::InvalidRequest {
                reason: "Empty messages list".to_string(),
            });
        }

        // A marker selects a script, and the script answers even when a fixture word also appears.
        if let Some(script_id) = mock_script::requested_script(&request.messages) {
            let scripts = self.scripts.clone();
            let trace = self.trace.clone();
            tokio::spawn(stream_scripted_reply(
                tx,
                scripts,
                trace,
                script_id,
                request,
                catalog_entry.model_name.clone(),
                wire.clone(),
            ));
            return Ok(rx);
        }

        let playbook_fixture = request
            .messages
            .iter()
            .any(|message| message.content.contains("vam-playbook-finish-fixture"));
        let saw_missing_steps = request
            .messages
            .iter()
            .any(|message| message.content.contains("Missing required steps"));
        let nudge_probe = request
            .messages
            .iter()
            .any(|message| message.content.contains("vam-nudge-probe"));
        let user_messages = request
            .messages
            .iter()
            .filter(|message| message.role == "user")
            .count();
        let last_message = request.messages.last().unwrap();
        let role = last_message.role.clone();
        let content = last_message.content.clone();
        let tool_call_id = last_message.tool_call_id.clone();

        tokio::spawn(async move {
            if nudge_probe {
                // Answers in prose that sounds like deferred tool intent and reports how many user
                // messages the conversation holds, so a test can see whether the runtime added any.
                let chunk = InferenceResponseChunk {
                    delta: format!(
                        "I'll check that and fetch the details. user_messages={user_messages}"
                    ),
                    tool_calls: vec![],
                    usage: Some(TokenUsage {
                        prompt_tokens: 8,
                        completion_tokens: 8,
                        cached_tokens: 0,
                        cache_creation_tokens: 0,
                        cached_tokens_unknown: false,
                        cache_creation_long_tokens: 0,
                        total_tokens: 16,
                    }),
                    error: None,
                    ..Default::default()
                };
                let _ = tx.send(Ok(chunk)).await;
            } else if playbook_fixture {
                // Scripted playbook finish: prose, then step_complete after the
                // host observation, then a JSON run output.
                if role == "tool" {
                    let chunk = InferenceResponseChunk {
                        delta: r#"{"ok":true}"#.to_string(),
                        tool_calls: vec![],
                        usage: Some(TokenUsage {
                            prompt_tokens: 10,
                            completion_tokens: 4,
                            cached_tokens: 0,
                            cache_creation_tokens: 0,
                            cached_tokens_unknown: false,
                            cache_creation_long_tokens: 0,
                            total_tokens: 14,
                        }),
                        error: None,
                        ..Default::default()
                    };
                    let _ = tx.send(Ok(chunk)).await;
                } else if saw_missing_steps {
                    let tc = ToolCall {
                        id: "call_step_complete_1".to_string(),
                        name: "step_complete".to_string(),
                        arguments: r#"{"step_id":"first","outcome":"done"}"#.to_string(),
                    };
                    let chunk = InferenceResponseChunk {
                        delta: String::new(),
                        tool_calls: vec![tc],
                        usage: Some(TokenUsage {
                            prompt_tokens: 12,
                            completion_tokens: 8,
                            cached_tokens: 0,
                            cache_creation_tokens: 0,
                            cached_tokens_unknown: false,
                            cache_creation_long_tokens: 0,
                            total_tokens: 20,
                        }),
                        error: None,
                        ..Default::default()
                    };
                    let _ = tx.send(Ok(chunk)).await;
                } else {
                    let chunk = InferenceResponseChunk {
                        delta: "finishing early".to_string(),
                        tool_calls: vec![],
                        usage: Some(TokenUsage {
                            prompt_tokens: 8,
                            completion_tokens: 3,
                            cached_tokens: 0,
                            cache_creation_tokens: 0,
                            cached_tokens_unknown: false,
                            cache_creation_long_tokens: 0,
                            total_tokens: 11,
                        }),
                        error: None,
                        ..Default::default()
                    };
                    let _ = tx.send(Ok(chunk)).await;
                }
            } else if role == "user" && content.contains("run-echo") {
                // 1. Return a tool call to 'echo'
                let tc = ToolCall {
                    id: "call_echo_123".to_string(),
                    name: "echo".to_string(),
                    arguments: "{\"query\": \"hello from the VM\"}".to_string(),
                };
                let chunk1 = InferenceResponseChunk {
                    delta: String::new(),
                    tool_calls: vec![tc],
                    usage: None,
                    error: None,
                    ..Default::default()
                };
                let _ = tx.send(Ok(chunk1)).await;

                // Send a second chunk containing usage info to end the stream
                let usage = TokenUsage {
                    prompt_tokens: 15,
                    completion_tokens: 25,
                    cached_tokens: 0,
                    cache_creation_tokens: 0,
                    cached_tokens_unknown: false,
                    cache_creation_long_tokens: 0,
                    total_tokens: 40,
                };
                let chunk2 = InferenceResponseChunk {
                    delta: String::new(),
                    tool_calls: vec![],
                    usage: Some(usage),
                    error: None,
                    ..Default::default()
                };
                let _ = tx.send(Ok(chunk2)).await;
            } else if role == "tool" && tool_call_id == "call_echo_123" {
                // 2. Return the final answer following the tool call
                let words = ["The ", "tool ", "echo ", "returned ", "success."];
                for word in words {
                    let chunk = InferenceResponseChunk {
                        delta: word.to_string(),
                        tool_calls: vec![],
                        usage: None,
                        error: None,
                        ..Default::default()
                    };
                    let _ = tx.send(Ok(chunk)).await;
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }

                let usage = TokenUsage {
                    prompt_tokens: 50,
                    completion_tokens: 15,
                    cached_tokens: 0,
                    cache_creation_tokens: 0,
                    cached_tokens_unknown: false,
                    cache_creation_long_tokens: 0,
                    total_tokens: 65,
                };
                let final_chunk = InferenceResponseChunk {
                    delta: String::new(),
                    tool_calls: vec![],
                    usage: Some(usage),
                    error: None,
                    ..Default::default()
                };
                let _ = tx.send(Ok(final_chunk)).await;
            } else {
                // Default fallback response
                let text = "This is a mock LLM response stream.";
                for char_block in text.split_whitespace() {
                    let chunk = InferenceResponseChunk {
                        delta: format!("{} ", char_block),
                        tool_calls: vec![],
                        usage: None,
                        error: None,
                        ..Default::default()
                    };
                    let _ = tx.send(Ok(chunk)).await;
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }

                let usage = TokenUsage {
                    prompt_tokens: 10,
                    completion_tokens: 10,
                    cached_tokens: 0,
                    cache_creation_tokens: 0,
                    cached_tokens_unknown: false,
                    cache_creation_long_tokens: 0,
                    total_tokens: 20,
                };
                let final_chunk = InferenceResponseChunk {
                    delta: String::new(),
                    tool_calls: vec![],
                    usage: Some(usage),
                    error: None,
                    ..Default::default()
                };
                let _ = tx.send(Ok(final_chunk)).await;
            }
        });

        Ok(rx)
    }
}

// --- OPENAI PROVIDER IMPLEMENTATION ---

#[derive(Debug, Clone)]
pub struct OpenAiProvider {
    client: reqwest::Client,
    retry: RetryPolicy,
}

impl Default for OpenAiProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// A client that trusts the bundled Mozilla roots only (see `vam_security::tls_roots`).
fn bundled_roots_client() -> reqwest::Client {
    reqwest::Client::builder()
        .bundled_roots()
        .build()
        .unwrap_or_default()
}

impl OpenAiProvider {
    pub fn new() -> Self {
        Self {
            client: bundled_roots_client(),
            retry: RetryPolicy::default(),
        }
    }

    /// Replaces the retry policy (tests use a zero delay).
    pub fn with_retry_policy(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    pub fn parse_sse_line(
        &self,
        line: &str,
    ) -> Option<Result<InferenceResponseChunk, VamInferenceError>> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }

        if !line.starts_with("data:") {
            return None;
        }

        let data = line["data:".len()..].trim();
        if data == "[DONE]" {
            return None;
        }

        #[derive(serde::Deserialize)]
        struct OpenAiChunk {
            choices: Vec<OpenAiChoice>,
            usage: Option<serde_json::Value>,
        }

        #[derive(serde::Deserialize)]
        struct OpenAiChoice {
            delta: OpenAiDelta,
        }

        #[derive(serde::Deserialize)]
        struct OpenAiDelta {
            content: Option<String>,
            reasoning_content: Option<String>,
            reasoning: Option<String>,
            tool_calls: Option<Vec<OpenAiToolCall>>,
        }

        #[derive(serde::Deserialize)]
        struct OpenAiToolCall {
            id: Option<String>,
            function: Option<OpenAiFunctionCall>,
        }

        #[derive(serde::Deserialize)]
        struct OpenAiFunctionCall {
            name: Option<String>,
            arguments: Option<String>,
        }

        match serde_json::from_str::<OpenAiChunk>(data) {
            Ok(chunk) => {
                let mut delta = String::new();
                let mut reasoning = String::new();
                let mut tool_calls = Vec::new();

                for choice in chunk.choices {
                    if let Some(r) = reasoning_text(
                        choice.delta.reasoning_content.as_deref(),
                        choice.delta.reasoning.as_deref(),
                        None,
                    ) {
                        reasoning.push_str(r);
                    }
                    if let Some(c) = choice.delta.content {
                        delta.push_str(&c);
                    }
                    if let Some(tcs) = choice.delta.tool_calls {
                        for tc in tcs {
                            if let (Some(id), Some(func)) = (tc.id, tc.function) {
                                tool_calls.push(ToolCall {
                                    id,
                                    name: func.name.unwrap_or_default(),
                                    arguments: func.arguments.unwrap_or_default(),
                                });
                            }
                        }
                    }
                }

                let usage = chunk
                    .usage
                    .filter(|u| u.is_object())
                    .map(|u| parse_openai_usage(&u));

                Some(Ok(InferenceResponseChunk {
                    delta,
                    tool_calls,
                    usage,
                    error: None,
                    reasoning,
                }))
            }
            Err(e) => Some(Err(VamInferenceError::Serialization(e.to_string()))),
        }
    }
}

#[async_trait]
impl InferenceProvider for OpenAiProvider {
    async fn infer(
        &self,
        request: InferenceRequest,
        catalog_entry: ModelCatalogEntry,
        api_key: Option<SecretString>,
        plan: &CachePlan,
    ) -> Result<mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>, VamInferenceError>
    {
        self.infer_with(
            request,
            catalog_entry,
            api_key,
            plan,
            &WireOptions::default(),
        )
        .await
    }

    async fn infer_with(
        &self,
        request: InferenceRequest,
        catalog_entry: ModelCatalogEntry,
        api_key: Option<SecretString>,
        plan: &CachePlan,
        wire: &WireOptions,
    ) -> Result<mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>, VamInferenceError>
    {
        let key = api_key.ok_or_else(|| VamInferenceError::SecretNotFound {
            key: catalog_entry.secret_ref.clone(),
        })?;

        let endpoint = catalog_entry.endpoint.clone();

        // No deferred loading here: the model is offered the tools it saw under TS1, and no
        // reference goes on the wire (TS-R18).
        let request = vam_spec::tool_defer::render_request(request);

        // OpenAI-compatible APIs reject '.' and names over 64 characters. Send a
        // wire name and map tool calls back to the guest name before they leave.
        let api_to_canonical = wire_to_canonical_names(&request.tools);
        let body = build_openai_body_with(&request, &catalog_entry, plan, wire);
        let fallback_body = (plan.mode != CacheMode::Implicit)
            .then(|| build_openai_body_with(&request, &catalog_entry, &plan.downgraded(), wire));
        // Sent without `max_tokens`: the same body with 16,000, for one resend if the provider
        // refuses the missing field (HH-R128).
        let capped_body = body.get("max_tokens").is_none().then(|| {
            let mut capped = body.clone();
            capped["max_tokens"] = serde_json::json!(OPENAI_COMPATIBLE_REFUSED_MAX_TOKENS);
            capped
        });
        let reasoning_field = catalog_entry
            .adapter
            .as_ref()
            .map(|a| a.reasoning_field.clone())
            .filter(|f| !f.is_empty());
        let cache_scope = (
            catalog_entry.provider.clone(),
            catalog_entry.model_name.clone(),
        );

        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::AUTHORIZATION,
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", key.expose_secret()))
                .map_err(|e| VamInferenceError::Internal(e.to_string()))?,
        );

        if endpoint.contains("openrouter.ai") {
            headers.insert(
                "HTTP-Referer",
                reqwest::header::HeaderValue::from_static("https://github.com/squrell-inc/VAM"),
            );
            headers.insert("X-Title", reqwest::header::HeaderValue::from_static("VAM"));
        }

        let (tx, rx) = mpsc::channel(32);
        let client_clone = self.client.clone();
        let retry = self.retry;

        tokio::spawn(async move {
            let mut sent = send_with_retry(retry, || {
                client_clone
                    .post(&endpoint)
                    .headers(headers.clone())
                    .json(&body)
            })
            .await;
            // A 400 or 422 that names `max_tokens` on a body sent without it: remember the
            // model and send once more with 16,000 (HH-R128). A 400 that names a cache field:
            // one retry without cache fields.
            let status = sent.as_ref().map(|r| r.status().as_u16()).unwrap_or(0);
            let capped_retry = capped_body
                .as_ref()
                .filter(|_| status == 400 || status == 422);
            if capped_retry.is_some() || (status == 400 && fallback_body.is_some()) {
                let text = match sent {
                    Ok(r) => r.text().await.unwrap_or_default(),
                    Err(_) => String::new(),
                };
                if let Some(capped) = capped_retry.filter(|_| names_max_tokens(&text)) {
                    note_max_tokens_refused(&cache_scope.0, &cache_scope.1);
                    sent = send_with_retry(retry, || {
                        client_clone
                            .post(&endpoint)
                            .headers(headers.clone())
                            .json(capped)
                    })
                    .await;
                } else if let Some(fallback) = fallback_body
                    .as_ref()
                    .filter(|_| status == 400 && is_cache_related_error(&text))
                {
                    sent = send_with_retry(retry, || {
                        client_clone
                            .post(&endpoint)
                            .headers(headers.clone())
                            .json(fallback)
                    })
                    .await;
                    // Remembered only when the cache-free retry is accepted:
                    // a 400 with another cause must not turn caching off.
                    if sent.as_ref().is_ok_and(|r| r.status().is_success()) {
                        note_downgrade(&cache_scope.0, &cache_scope.1, &text);
                    }
                } else {
                    let reason = if status == 422 {
                        "422 Unprocessable Entity"
                    } else {
                        "400 Bad Request"
                    };
                    let _ = tx
                        .send(Err(VamInferenceError::ProviderError {
                            provider: "openai".to_string(),
                            details: format!("HTTP Status {reason}: {text}"),
                        }))
                        .await;
                    return;
                }
            }
            match sent {
                Ok(resp) => {
                    if !resp.status().is_success() {
                        let status_code = resp.status();
                        let error_text = resp.text().await.unwrap_or_default();
                        let _ = tx
                            .send(Err(VamInferenceError::ProviderError {
                                provider: "openai".to_string(),
                                details: format!("HTTP Status {}: {}", status_code, error_text),
                            }))
                            .await;
                        return;
                    }

                    let mut bytes_stream = resp.bytes_stream();
                    // Raw bytes until a whole line is in: a network piece may end inside a
                    // multibyte character (HH-R129).
                    let mut buffer: Vec<u8> = Vec::new();
                    let mut state = OpenAiStreamState::new(api_to_canonical, reasoning_field);

                    while let Some(chunk_res) = bytes_stream.next().await {
                        match chunk_res {
                            Ok(chunk_data) => {
                                buffer.extend_from_slice(&chunk_data);
                                while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                                    let raw: Vec<u8> = buffer.drain(..=pos).collect();
                                    let line = String::from_utf8_lossy(&raw);
                                    for chunk in state.line(&line) {
                                        if tx.send(Ok(chunk)).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                let _ = tx
                                    .send(Err(VamInferenceError::Internal(e.to_string())))
                                    .await;
                                return;
                            }
                        }
                    }
                    if !buffer.is_empty() {
                        let line = String::from_utf8_lossy(&buffer).into_owned();
                        for chunk in state.line(&line) {
                            if tx.send(Ok(chunk)).await.is_err() {
                                return;
                            }
                        }
                    }
                    for chunk in state.finish() {
                        if tx.send(Ok(chunk)).await.is_err() {
                            return;
                        }
                    }
                }
                Err(e) => {
                    let _ = tx
                        .send(Err(VamInferenceError::Internal(e.to_string())))
                        .await;
                }
            }
        });

        Ok(rx)
    }
}

/// Assembles one streamed OpenAI-compatible reply: reasoning and text deltas pass through, tool
/// call pieces are joined by index and sent once at the end with the usage. A reply whose
/// `finish_reason` is `length` after a tool call piece sends no call: the usage, then the
/// `output_truncated:` error chunk naming the last call (HH-R122). Other finish reasons, or
/// none, send the calls as before (HH-R124).
struct OpenAiStreamState {
    api_to_canonical: HashMap<String, String>,
    reasoning_field: Option<String>,
    calls: std::collections::BTreeMap<u32, ToolCall>,
    usage: Option<TokenUsage>,
    cut_off: bool,
}

impl OpenAiStreamState {
    fn new(api_to_canonical: HashMap<String, String>, reasoning_field: Option<String>) -> Self {
        Self {
            api_to_canonical,
            reasoning_field,
            calls: std::collections::BTreeMap::new(),
            usage: None,
            cut_off: false,
        }
    }

    /// One line of the event stream; returns the chunks it sends now.
    fn line(&mut self, line: &str) -> Vec<InferenceResponseChunk> {
        let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else {
            return vec![];
        };
        if data == "[DONE]" {
            return vec![];
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(data) else {
            return vec![];
        };
        let mut out = Vec::new();
        for choice in val
            .get("choices")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            if let Some(delta) = choice.get("delta") {
                self.delta(delta, &mut out);
            }
            if choice.get("finish_reason").and_then(|v| v.as_str()) == Some("length")
                && !self.calls.is_empty()
            {
                self.cut_off = true;
            }
        }
        if let Some(usage_val) = val.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(parse_openai_usage(usage_val));
        }
        out
    }

    fn delta(&mut self, delta: &serde_json::Value, out: &mut Vec<InferenceResponseChunk>) {
        // Reasoning delta (host-only).
        if let Some(r) = reasoning_text(
            delta.get("reasoning_content").and_then(|v| v.as_str()),
            delta.get("reasoning").and_then(|v| v.as_str()),
            self.reasoning_field.as_deref(),
        ) {
            out.push(InferenceResponseChunk {
                reasoning: r.to_string(),
                ..Default::default()
            });
        }
        if let Some(content) = delta.get("content").and_then(|v| v.as_str()) {
            if !content.is_empty() {
                out.push(InferenceResponseChunk {
                    delta: content.to_string(),
                    ..Default::default()
                });
            }
        }
        for tc_val in delta
            .get("tool_calls")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            let idx = tc_val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let entry = self.calls.entry(idx).or_insert_with(|| ToolCall {
                id: String::new(),
                name: String::new(),
                arguments: String::new(),
            });
            if let Some(id) = tc_val.get("id").and_then(|v| v.as_str()) {
                entry.id = id.to_string();
            }
            if let Some(func) = tc_val.get("function") {
                if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                    entry.name = canonical_tool_name(&self.api_to_canonical, name);
                }
                if let Some(args) = func.get("arguments").and_then(|v| v.as_str()) {
                    entry.arguments.push_str(args);
                }
            }
        }
    }

    /// At stream end: the calls and usage, or for a cut-off reply the usage and the error.
    fn finish(self) -> Vec<InferenceResponseChunk> {
        if self.cut_off {
            let tool = self
                .calls
                .values()
                .next_back()
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let mut out = Vec::new();
            if self.usage.is_some() {
                out.push(InferenceResponseChunk {
                    usage: self.usage,
                    ..Default::default()
                });
            }
            out.push(output_truncated_chunk(&tool));
            return out;
        }
        let tcs: Vec<ToolCall> = self.calls.into_values().collect();
        if tcs.is_empty() && self.usage.is_none() {
            return vec![];
        }
        vec![InferenceResponseChunk {
            tool_calls: tcs,
            usage: self.usage,
            ..Default::default()
        }]
    }
}

/// Usage of an OpenAI-format response (`usage` object).
///
/// `prompt_tokens` includes cached tokens. Cached tokens come from
/// `prompt_tokens_details.cached_tokens`; a cache-write count from
/// `prompt_tokens_details.cache_write_tokens`, `cache_creation_input_tokens`
/// or `cache_write_tokens` where a gateway returns one. A `usage` with no
/// `prompt_tokens_details` object (absent or null) and no top-level cache
/// field reports nothing about the cache: `cached_tokens_unknown` is set. A
/// present `cached_tokens: 0` is a real zero.
pub(crate) fn parse_openai_usage(usage: &serde_json::Value) -> TokenUsage {
    let int = |v: Option<&serde_json::Value>| -> Option<i32> {
        v.and_then(|v| v.as_i64())
            .map(|n| n.clamp(0, i32::MAX as i64) as i32)
    };
    let prompt = int(usage.get("prompt_tokens")).unwrap_or(0);
    let completion = int(usage.get("completion_tokens")).unwrap_or(0);
    let details = usage.get("prompt_tokens_details").filter(|d| d.is_object());
    let cached = int(details.and_then(|d| d.get("cached_tokens")))
        .or_else(|| int(usage.get("cache_read_input_tokens")));
    let written = int(details.and_then(|d| d.get("cache_write_tokens")))
        .or_else(|| int(usage.get("cache_creation_input_tokens")))
        .or_else(|| int(usage.get("cache_write_tokens")));
    let unknown = details.is_none() && cached.is_none() && written.is_none();
    let cached = cached.unwrap_or(0).min(prompt);
    let written = written.unwrap_or(0).min(prompt - cached);
    TokenUsage {
        prompt_tokens: prompt,
        completion_tokens: completion,
        cached_tokens: cached,
        total_tokens: prompt + completion,
        cache_creation_tokens: written,
        cached_tokens_unknown: unknown,
        cache_creation_long_tokens: 0,
    }
}

/// A `cache_control` marker: the short TTL is the default and sends no `ttl`.
fn openai_part_marker(ttl: CacheTtl) -> serde_json::Value {
    match ttl {
        CacheTtl::Short => serde_json::json!({ "type": "ephemeral" }),
        CacheTtl::Long => serde_json::json!({ "type": "ephemeral", "ttl": "1h" }),
    }
}

/// Turns a message's string content into one text part carrying `marker`.
fn mark_openai_message(msg: &mut serde_json::Value, marker: serde_json::Value) {
    let text = msg["content"].as_str().unwrap_or_default().to_string();
    msg["content"] = serde_json::json!([{
        "type": "text",
        "text": text,
        "cache_control": marker,
    }]);
}

/// The chat-completions body of an OpenAI-compatible provider, with the
/// cache plan applied for the entry's mode:
/// * `PromptKey`: `prompt_cache_key`, and `prompt_cache_retention: "24h"` when
///   the entry's retention is long.
/// * `ExplicitBreakpoints` (OpenRouter, Anthropic models): per content-part
///   markers and no top-level directive (that would pin routing to direct
///   Anthropic). The static marker is on the last system message, the moving
///   marker on the last content part of the last non-`tool` message that has
///   text (in a tool loop: the assistant message before the trailing tool
///   results). At most two markers.
/// * `GatewayAuto` (Vercel): `providerOptions.gateway.caching = "auto"`.
/// * `Implicit`: no field.
#[cfg(test)]
pub(crate) fn build_openai_body(
    request: &InferenceRequest,
    entry: &ModelCatalogEntry,
    plan: &CachePlan,
) -> serde_json::Value {
    build_openai_body_with(request, entry, plan, &WireOptions::default())
}

/// The reasoning text of one delta: the entry's own field when it names one, otherwise
/// `reasoning_content`, then `reasoning` (never both, so a gateway that echoes both is
/// not counted twice). Empty strings are no reasoning.
fn reasoning_text<'a>(
    reasoning_content: Option<&'a str>,
    reasoning: Option<&'a str>,
    field: Option<&str>,
) -> Option<&'a str> {
    let picked = match field {
        Some("reasoning") => reasoning,
        Some("reasoning_content") => reasoning_content,
        _ => reasoning_content.filter(|r| !r.is_empty()).or(reasoning),
    };
    picked.filter(|r| !r.is_empty())
}

/// `data:<media type>;base64,<bytes>` for an image part.
fn image_data_url(part: &vam_spec::v1::ImagePart) -> String {
    format!(
        "data:{};base64,{}",
        part.media_type,
        base64::engine::general_purpose::STANDARD.encode(&part.data)
    )
}

/// The user message that carries the images of a run of tool results (OpenAI-style bodies).
fn openai_image_message(parts: Vec<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({ "role": "user", "content": parts })
}

/// [`build_openai_body`] plus the run's harness options (`WireOptions::default()` adds
/// nothing, so the default body is byte-identical to the one without them):
/// * `reattach`: the remembered reasoning goes on its assistant message under the
///   entry's reasoning field (`keep`).
/// * `thinking_off`: the entry's fragment is merged into the top level.
/// * `tool_choice` and effort: set only when the plan carries them.
pub(crate) fn build_openai_body_with(
    request: &InferenceRequest,
    entry: &ModelCatalogEntry,
    plan: &CachePlan,
    wire: &WireOptions,
) -> serde_json::Value {
    let mut messages = Vec::new();
    // Where each request message landed: image messages are inserted after tool results.
    let mut positions: Vec<usize> = Vec::with_capacity(request.messages.len());
    // Image parts of the current run of tool results, sent as one user message after it
    // (read-anything RA-R28): a user message may not sit between the results of one turn.
    let mut pending_images: Vec<serde_json::Value> = Vec::new();
    for msg in &request.messages {
        if msg.role != "tool" && !pending_images.is_empty() {
            messages.push(openai_image_message(std::mem::take(&mut pending_images)));
        }
        positions.push(messages.len());
        let mut val_msg = serde_json::json!({
            "role": msg.role,
            "content": msg.content,
        });
        if msg.role == "assistant" && !msg.tool_calls.is_empty() {
            let tcs: Vec<serde_json::Value> = msg
                .tool_calls
                .iter()
                .map(|tc| {
                    serde_json::json!({
                        "id": tc.id,
                        "type": "function",
                        "function": {
                            "name": provider_wire_tool_name(&tc.name),
                            "arguments": tc.arguments,
                        }
                    })
                })
                .collect();
            val_msg["tool_calls"] = serde_json::json!(tcs);
        } else if msg.role == "user" && !msg.images.is_empty() {
            // Only the host's document reader call puts a part on a user message (JA-R31); a
            // guest's never reaches here (RA-R24 refuses it).
            let mut parts = vec![serde_json::json!({ "type": "text", "text": msg.content })];
            parts.extend(msg.images.iter().map(|part| {
                serde_json::json!({
                    "type": "image_url",
                    "image_url": { "url": image_data_url(part) },
                })
            }));
            val_msg["content"] = serde_json::Value::Array(parts);
        } else if msg.role == "tool" {
            val_msg["tool_call_id"] = serde_json::json!(msg.tool_call_id);
            pending_images.extend(msg.images.iter().map(|part| {
                serde_json::json!({
                    "type": "image_url",
                    "image_url": { "url": image_data_url(part) },
                })
            }));
        }
        messages.push(val_msg);
    }
    if !pending_images.is_empty() {
        messages.push(openai_image_message(pending_images));
    }
    if let Some(field) = wire.plan.reasoning_field.as_deref() {
        for (idx, text) in &wire.reattach {
            if let Some(m) = positions.get(*idx).and_then(|p| messages.get_mut(*p)) {
                m[field] = serde_json::json!(text);
            }
        }
    }

    if plan.mode == CacheMode::ExplicitBreakpoints && entry.provider == "openrouter" {
        let has_text = |m: &serde_json::Value| m["content"].as_str().is_some_and(|t| !t.is_empty());
        let last_system = messages
            .iter()
            .rposition(|m| m["role"] == "system" && has_text(m));
        if let Some(i) = last_system {
            mark_openai_message(&mut messages[i], openai_part_marker(plan.static_ttl));
        }
        // A system message already turned into parts keeps its static marker.
        // Not on the host's notes at the end: they are not stored.
        let notes = wire.trailing_notes.min(request.messages.len());
        let end = positions
            .get(request.messages.len() - notes)
            .copied()
            .unwrap_or(messages.len());
        let moving = messages[..end]
            .iter()
            .rposition(|m| m["role"] != "tool" && has_text(m));
        if let Some(i) = moving {
            mark_openai_message(&mut messages[i], openai_part_marker(plan.moving_ttl));
        }
    }

    let mut body = serde_json::json!({
        "model": entry.model_name,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true }
    });

    if let Some(pref) = request.model_preference.as_ref() {
        if pref.temperature > 0.0 {
            body["temperature"] = serde_json::json!(pref.temperature);
        }
    }
    if let Some(cap) = openai_output_cap(
        requested_output_tokens(request),
        entry.max_output_tokens,
        is_max_tokens_refused(&entry.provider, &entry.model_name),
    ) {
        body["max_tokens"] = serde_json::json!(cap);
    }

    if !request.tools.is_empty() {
        let tools: Vec<serde_json::Value> = request
            .tools
            .iter()
            .map(|tool| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": provider_wire_tool_name(&tool.name),
                        "description": tool.description,
                        "parameters": tool_parameters_schema(&tool.input_schema_json),
                    }
                })
            })
            .collect();
        body["tools"] = serde_json::json!(tools);
        if let Some(choice) = wire.plan.tool_choice.as_deref() {
            body["tool_choice"] = serde_json::json!(choice);
        }
    }
    if let Some((field, value)) = wire.plan.effort.as_ref() {
        body[field.as_str()] = serde_json::json!(value);
    }
    if let Some(fragment) = wire.plan.thinking_off.as_ref() {
        for (k, v) in fragment {
            body[k.as_str()] = v.clone();
        }
    }

    match plan.mode {
        CacheMode::PromptKey => {
            if let Some(key) = &plan.key {
                body["prompt_cache_key"] = serde_json::json!(key.as_str());
            }
            if plan.retention == crate::cache::CacheRetention::Long {
                body["prompt_cache_retention"] = serde_json::json!("24h");
            }
        }
        CacheMode::GatewayAuto => {
            body["providerOptions"] = serde_json::json!({ "gateway": { "caching": "auto" } });
        }
        CacheMode::ExplicitBreakpoints | CacheMode::Implicit => {}
    }
    body
}

// --- ANTHROPIC PROVIDER IMPLEMENTATION ---

/// `max_tokens` for Anthropic when the model preference sets none. Streaming is
/// used, so a large ceiling carries no timeout risk.
const ANTHROPIC_DEFAULT_MAX_TOKENS: i64 = 16_000;

/// `max_tokens` on an OpenAI-compatible body (gateway, open and OpenAI models) with no entry cap
/// and no request cap, once the provider has refused a body without it (HH-R127, HH-R128).
const OPENAI_COMPATIBLE_REFUSED_MAX_TOKENS: i64 = 16_000;

/// Providers and models that refused a body with no `max_tokens`, until vamd restarts
/// (HH-R128). Nothing is written to disk.
static MAX_TOKENS_REFUSED: std::sync::Mutex<Vec<(String, String)>> =
    std::sync::Mutex::new(Vec::new());

fn note_max_tokens_refused(provider: &str, model: &str) {
    if let Ok(mut seen) = MAX_TOKENS_REFUSED.lock() {
        let key = (provider.to_string(), model.to_string());
        if !seen.contains(&key) {
            eprintln!(
                "[inference-broker] {provider}/{model} refused a request with no max_tokens; sending 16,000 from now on"
            );
            seen.push(key);
        }
    }
}

fn is_max_tokens_refused(provider: &str, model: &str) -> bool {
    MAX_TOKENS_REFUSED
        .lock()
        .map(|seen| seen.iter().any(|(p, m)| p == provider && m == model))
        .unwrap_or(false)
}

/// True when a refusal body names the `max_tokens` field (HH-R128).
fn names_max_tokens(body: &str) -> bool {
    body.to_ascii_lowercase().contains("max_tokens")
}

/// `max_tokens` for an OpenAI-compatible body (HH-R127): the entry's cap (or the request's when
/// smaller); with no entry cap the request's own cap when above 0, else none at all, or 16,000
/// once this provider and model refused a body without it.
fn openai_output_cap(requested: i64, entry_cap: u32, refused: bool) -> Option<i64> {
    if entry_cap > 0 || requested > 0 {
        return Some(output_cap(requested, entry_cap, 0));
    }
    refused.then_some(OPENAI_COMPATIBLE_REFUSED_MAX_TOKENS)
}

/// The guest's `max_completion_tokens`; 0 (or no preference) means "the model's cap".
fn requested_output_tokens(request: &InferenceRequest) -> i64 {
    request
        .model_preference
        .as_ref()
        .map(|p| p.max_completion_tokens as i64)
        .unwrap_or(0)
}

/// The output tokens to send (HB-R11, HB-R12). Asked for the model's cap (0): the entry's cap,
/// else `fallback`. Asked for a number (an older guest image): that number, never above the
/// entry's cap when the entry has one.
fn output_cap(requested: i64, entry_cap: u32, fallback: i64) -> i64 {
    let cap = i64::from(entry_cap);
    match (requested > 0, cap > 0) {
        (true, true) => requested.min(cap),
        (true, false) => requested,
        (false, true) => cap,
        (false, false) => fallback,
    }
}

/// Marks a content block as the end of a cacheable prefix. The short TTL is
/// the API default (5 minutes) and sends no `ttl`; the long one is `1h`.
fn cache_marker(ttl: CacheTtl) -> serde_json::Value {
    openai_part_marker(ttl)
}

/// A tool result the guest reports as a failure.
fn tool_result_is_error(content: &str) -> bool {
    let head = content.trim_start();
    head.starts_with("Error:") || head.starts_with("tool_error:") || head.starts_with("error:")
}

/// The `/v1/messages` request body.
///
/// The cacheable prefix is `system` then `tools`: the last block of each
/// carries `cache_control`. The guest keeps both byte-identical between turns
/// (AR-0.7). The body never sets `temperature`, `top_p`, `tool_choice` or an
/// assistant prefill: the current Claude models reject all of them. Tool use
/// is left on the API default (`auto`).
#[cfg(test)]
fn build_anthropic_body(
    request: &InferenceRequest,
    model: &str,
    plan: &CachePlan,
) -> serde_json::Value {
    build_anthropic_body_capped(request, model, plan, 0)
}

/// The Anthropic Messages body. `max_output_tokens` is the entry's output cap (0: none).
#[cfg(test)]
fn build_anthropic_body_capped(
    request: &InferenceRequest,
    model: &str,
    plan: &CachePlan,
    max_output_tokens: u32,
) -> serde_json::Value {
    build_anthropic_body_with(
        request,
        model,
        plan,
        max_output_tokens,
        &WireOptions::default(),
    )
}

/// The `thinking` field of a replaying request (HB-R32): adaptive thinking, and the API drops a
/// stored block whose prefix changed instead of failing. Sent only together with
/// [`BINDING_BETA`].
fn thinking_field() -> serde_json::Value {
    serde_json::json!({
        "type": "adaptive",
        "block_binding": { "prefix_mismatch_behavior": "drop_block" },
    })
}

/// The beta header that goes with [`thinking_field`].
const BINDING_BETA: &str = "thinking-binding-controls-2026-08-01";

/// [`build_anthropic_body_capped`] plus the run's Claude options: stored replies sent back
/// unchanged, the `thinking` field, and `output_config.effort` (HB3).
fn build_anthropic_body_with(
    request: &InferenceRequest,
    model: &str,
    plan: &CachePlan,
    max_output_tokens: u32,
    wire: &WireOptions,
) -> serde_json::Value {
    let explicit = plan.mode == CacheMode::ExplicitBreakpoints;
    // Each non-empty system message is its own block, in order (HB-R17): the static one and the
    // per-run one cache apart.
    let system_texts: Vec<&str> = request
        .messages
        .iter()
        .filter(|m| m.role == "system" && !m.content.is_empty())
        .map(|m| m.content.as_str())
        .collect();
    // A recitation note on the note lane is not stored: the moving mark sits before it (HB-R18).
    let note_lane = request
        .context_hint
        .as_ref()
        .is_some_and(|h| h.lane == vam_spec::v1::context_hint::Lane::Note as i32);
    // The host's notes at the end are not stored either.
    let by_lane = note_lane
        && request
            .messages
            .last()
            .is_some_and(vam_spec::compaction::is_recitation_note);
    let tail = wire.trailing_notes.max(usize::from(by_lane));
    let first_note = request.messages.len() - tail.min(request.messages.len());
    // (API message, block) of the last block that may carry the moving mark.
    let mut moving_target: Option<(usize, usize)> = None;

    let mut messages: Vec<serde_json::Value> = Vec::new();
    fn push_blocks(
        messages: &mut Vec<serde_json::Value>,
        role: &str,
        blocks: Vec<serde_json::Value>,
    ) {
        if blocks.is_empty() {
            return;
        }
        if let Some(last) = messages.last_mut() {
            if last["role"] == role {
                if let Some(content) = last["content"].as_array_mut() {
                    content.extend(blocks);
                    return;
                }
            }
        }
        messages.push(serde_json::json!({ "role": role, "content": blocks }));
    }

    /// Adds a tool result to the user turn, then `after` (blocks of text that belong with it).
    /// Every `tool_result` of the turn comes first, then the other blocks, in message order
    /// (TS-R17): the result goes after the results already there, the extra blocks at the end.
    fn push_tool_result(
        messages: &mut Vec<serde_json::Value>,
        result: serde_json::Value,
        after: Vec<serde_json::Value>,
    ) {
        if let Some(last) = messages.last_mut() {
            if last["role"] == "user" {
                if let Some(content) = last["content"].as_array_mut() {
                    let at = content
                        .iter()
                        .take_while(|b| b["type"] == "tool_result")
                        .count();
                    content.insert(at, result);
                    content.extend(after);
                    return;
                }
            }
        }
        let mut content = vec![result];
        content.extend(after);
        messages.push(serde_json::json!({ "role": "user", "content": content }));
    }

    for (msg_index, msg) in request
        .messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role != "system")
    {
        let is_note = msg_index >= first_note;
        let before = (
            messages.len(),
            messages
                .last()
                .and_then(|m| m["content"].as_array())
                .map_or(0, Vec::len),
        );
        match msg.role.as_str() {
            "assistant" if wire.plan.claude && wire.replay.iter().any(|(i, _)| *i == msg_index) => {
                // The stored reply, unchanged (HB-R30).
                let stored = wire.replay.iter().find(|(i, _)| *i == msg_index);
                let blocks = stored.map(|(_, b)| b.clone()).unwrap_or_default();
                push_blocks(&mut messages, "assistant", blocks);
            }
            "assistant" => {
                let mut blocks = Vec::new();
                if !msg.content.trim().is_empty() {
                    blocks.push(serde_json::json!({ "type": "text", "text": msg.content }));
                }
                for call in &msg.tool_calls {
                    let input = serde_json::from_str::<serde_json::Value>(&call.arguments)
                        .ok()
                        .filter(|v| v.is_object())
                        .unwrap_or_else(|| serde_json::json!({}));
                    blocks.push(serde_json::json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": provider_wire_tool_name(&call.name),
                        "input": input,
                    }));
                }
                push_blocks(&mut messages, "assistant", blocks);
            }
            "tool" if !msg.tool_references.is_empty() => {
                // Tool search (TS2): the result is the references alone; the answer text (and
                // any image) follows as blocks after every result of the turn.
                let content: Vec<serde_json::Value> = msg
                    .tool_references
                    .iter()
                    .map(|name| {
                        serde_json::json!({
                            "type": "tool_reference",
                            "tool_name": provider_wire_tool_name(name),
                        })
                    })
                    .collect();
                let mut block = serde_json::json!({
                    "type": "tool_result",
                    "tool_use_id": msg.tool_call_id,
                    "content": content,
                });
                // A held-back tool called directly and then refused still loads (TS-R9): its
                // result stays marked as an error, as the plain branch marks it.
                if tool_result_is_error(&msg.content) {
                    block["is_error"] = serde_json::json!(true);
                }
                let mut after = Vec::new();
                if !msg.content.trim().is_empty() {
                    after.push(serde_json::json!({ "type": "text", "text": msg.content }));
                }
                after.extend(msg.images.iter().map(|part| {
                    serde_json::json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": part.media_type,
                            "data": base64::engine::general_purpose::STANDARD.encode(&part.data),
                        },
                    })
                }));
                push_tool_result(&mut messages, block, after);
            }
            "tool" => {
                // Image parts follow the text inside the result (read-anything RA-R28).
                let content = if msg.images.is_empty() {
                    serde_json::json!(msg.content)
                } else {
                    let mut blocks =
                        vec![serde_json::json!({ "type": "text", "text": msg.content })];
                    blocks.extend(msg.images.iter().map(|part| {
                        serde_json::json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": part.media_type,
                                "data": base64::engine::general_purpose::STANDARD.encode(&part.data),
                            },
                        })
                    }));
                    serde_json::Value::Array(blocks)
                };
                let mut block = serde_json::json!({
                    "type": "tool_result",
                    "tool_use_id": msg.tool_call_id,
                    "content": content,
                });
                if tool_result_is_error(&msg.content) {
                    block["is_error"] = serde_json::json!(true);
                }
                // Consecutive results join one user message, in call order, results first.
                push_tool_result(&mut messages, block, Vec::new());
            }
            _ => {
                let mut blocks = if msg.content.trim().is_empty() {
                    vec![]
                } else {
                    vec![serde_json::json!({ "type": "text", "text": msg.content })]
                };
                // Only the host's document reader call puts a part on a user message (JA-R31);
                // a guest's never reaches here (RA-R24 refuses it).
                blocks.extend(msg.images.iter().map(|part| {
                    serde_json::json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": part.media_type,
                            "data": base64::engine::general_purpose::STANDARD.encode(&part.data),
                        },
                    })
                }));
                push_blocks(&mut messages, "user", blocks);
            }
        }
        if !is_note {
            if let Some(found) = last_markable_since(&messages, before) {
                moving_target = Some(found);
            }
        }
    }

    let max_tokens = output_cap(
        requested_output_tokens(request),
        max_output_tokens,
        ANTHROPIC_DEFAULT_MAX_TOKENS,
    );

    let mut body = serde_json::json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "max_tokens": max_tokens,
    });
    if wire.plan.claude {
        body["thinking"] = thinking_field();
    }
    if let Some(effort) = &wire.plan.claude_effort {
        body["output_config"] = serde_json::json!({ "effort": effort });
    }
    if !system_texts.is_empty() {
        let mut blocks: Vec<serde_json::Value> = system_texts
            .iter()
            .map(|text| serde_json::json!({ "type": "text", "text": text }))
            .collect();
        if explicit {
            // Tools render before system, so the first marker caches both. The last block (the
            // per-run one, frozen for the run) gets its own marker with the same TTL; any block
            // between them gets none, so a body never carries more than 4 markers.
            blocks[0]["cache_control"] = cache_marker(plan.static_ttl);
            if let Some(last) = blocks.last_mut() {
                last["cache_control"] = cache_marker(plan.static_ttl);
            }
        }
        body["system"] = serde_json::json!(blocks);
    }
    if !request.tools.is_empty() {
        let mut tools: Vec<serde_json::Value> = request
            .tools
            .iter()
            .map(|tool| {
                let mut value = serde_json::json!({
                    "name": provider_wire_tool_name(&tool.name),
                    "description": tool.description,
                    "input_schema": tool_parameters_schema(&tool.input_schema_json),
                });
                if tool.deferred {
                    // Held back by tool search (TS2): kept out of the prompt until a result
                    // references it. A deferred tool never carries `cache_control`.
                    value["defer_loading"] = serde_json::json!(true);
                }
                value
            })
            .collect();
        if explicit && system_texts.is_empty() {
            // No system block: the static marker goes on the last tool that is not deferred.
            if let Some(index) = request.tools.iter().rposition(|t| !t.deferred) {
                tools[index]["cache_control"] = cache_marker(plan.static_ttl);
            }
        }
        body["tools"] = serde_json::json!(tools);
    }
    if explicit {
        // Moving breakpoint: the last markable block of the last stored message, never a
        // recitation note or a thinking block (HB-R18). The longer TTL (static) comes first in
        // render order, as the API requires.
        if let Some((m, b)) = moving_target {
            if let Some(block) = body["messages"]
                .as_array_mut()
                .and_then(|msgs| msgs.get_mut(m))
                .and_then(|msg| msg["content"].as_array_mut())
                .and_then(|c| c.get_mut(b))
            {
                block["cache_control"] = cache_marker(plan.moving_ttl);
            }
        }
    }
    body
}

/// A block the moving cache mark may sit on: text, tool use or tool result (never thinking).
fn is_markable_block(block: &serde_json::Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("text" | "tool_use" | "tool_result")
    )
}

/// The last markable block added since `before` (`(API messages, blocks in the last one)` as
/// they were), searching back from the end.
fn last_markable_since(
    messages: &[serde_json::Value],
    before: (usize, usize),
) -> Option<(usize, usize)> {
    let (before_len, before_blocks) = before;
    let first = before_len.saturating_sub(1);
    for m in (first..messages.len()).rev() {
        let blocks = messages[m]["content"].as_array()?;
        let start = if m + 1 == before_len {
            before_blocks
        } else {
            0
        };
        for b in (start..blocks.len()).rev() {
            if is_markable_block(&blocks[b]) {
                return Some((m, b));
            }
        }
    }
    None
}

#[derive(Debug, Default, Clone, Copy)]
struct AnthropicUsageAcc {
    input: i32,
    cache_read: i32,
    cache_creation: i32,
    /// Part of `cache_creation` written with the 1 hour TTL.
    cache_creation_long: i32,
    output: i32,
    seen: bool,
    /// A cache field was present in a usage object.
    cache_fields_seen: bool,
}

impl AnthropicUsageAcc {
    fn absorb(&mut self, usage: &serde_json::Value) {
        let field = |name: &str| usage.get(name).and_then(|v| v.as_i64()).map(|n| n as i32);
        if let Some(n) = field("input_tokens") {
            self.input = n;
        }
        if let Some(n) = field("cache_read_input_tokens") {
            self.cache_read = n;
            self.cache_fields_seen = true;
        }
        if let Some(n) = field("cache_creation_input_tokens") {
            self.cache_creation = n;
            self.cache_fields_seen = true;
        }
        if let Some(n) = usage
            .get("cache_creation")
            .and_then(|c| c.get("ephemeral_1h_input_tokens"))
            .and_then(|v| v.as_i64())
        {
            self.cache_creation_long = n as i32;
        }
        if let Some(n) = field("output_tokens") {
            self.output = n;
        }
        self.seen = true;
    }

    fn to_usage(self) -> TokenUsage {
        let prompt = self.input + self.cache_read + self.cache_creation;
        TokenUsage {
            prompt_tokens: prompt,
            completion_tokens: self.output,
            cached_tokens: self.cache_read,
            total_tokens: prompt + self.output,
            cache_creation_tokens: self.cache_creation,
            cached_tokens_unknown: !self.cache_fields_seen,
            cache_creation_long_tokens: self.cache_creation_long.min(self.cache_creation),
        }
    }
}

#[derive(Debug, Default)]
struct PendingToolUse {
    id: String,
    name: String,
    arguments: String,
}

/// Assembles one streamed Anthropic message: text deltas pass through, a
/// `tool_use` block is emitted once with its full arguments, and one usage
/// chunk follows at the end.
#[derive(Debug, Default)]
struct AnthropicStreamState {
    pending: std::collections::BTreeMap<u64, PendingToolUse>,
    usage: AnthropicUsageAcc,
    /// Every content block of the reply, by stream index (so in reply order): thinking, redacted
    /// thinking, text and finished tool calls. Unknown block types are skipped (HB-R27).
    blocks: std::collections::BTreeMap<u64, serde_json::Value>,
    /// `thinking_dropped` entries reported on `message_delta` (HB-R33).
    dropped: usize,
    /// Finished calls held until `message_delta` gives the stop reason (HH-R123).
    done: Vec<PendingToolUse>,
    /// The wire name of the last call of a reply that stopped at `max_tokens` (HH-R123).
    cut_off: Option<String>,
    /// Wire name to guest name, for the tool the cut-off error names.
    names: HashMap<String, String>,
}

/// The `tool_use` block of a finished call, as the request rebuild writes it.
fn tool_use_block(call: &PendingToolUse) -> serde_json::Value {
    let input = serde_json::from_str::<serde_json::Value>(&call.arguments)
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    serde_json::json!({
        "type": "tool_use",
        "id": call.id,
        "name": call.name,
        "input": input,
    })
}

/// Entries of type `thinking_dropped` in an `input_transformations` array found at the top of an
/// event or in its `delta`. Other entry types are ignored.
fn count_thinking_dropped(value: &serde_json::Value) -> usize {
    [
        value.get("input_transformations"),
        value.pointer("/delta/input_transformations"),
    ]
    .into_iter()
    .flatten()
    .filter_map(|v| v.as_array())
    .flatten()
    .filter(|e| e.get("type").and_then(|t| t.as_str()) == Some("thinking_dropped"))
    .count()
}

impl AnthropicStreamState {
    /// The reply as the host keeps it (call after `finish`).
    fn capture(&self, downgraded: bool) -> crate::wire::ReplyCapture {
        let blocks = self
            .blocks
            .values()
            .filter(|b| {
                b["type"].as_str() != Some("text")
                    || !b["text"].as_str().unwrap_or_default().trim().is_empty()
            })
            .cloned()
            .collect();
        crate::wire::ReplyCapture {
            blocks,
            dropped: self.dropped,
            downgraded,
        }
    }

    /// Appends `part` to a string field of the block at `index`, when that block exists.
    fn append_to_block(&mut self, index: u64, field: &str, part: &str) {
        if let Some(serde_json::Value::String(current)) =
            self.blocks.get_mut(&index).and_then(|b| b.get_mut(field))
        {
            current.push_str(part);
        }
    }

    fn tool_chunk(call: PendingToolUse) -> InferenceResponseChunk {
        let arguments = if call.arguments.trim().is_empty() {
            "{}".to_string()
        } else {
            call.arguments
        };
        InferenceResponseChunk {
            delta: String::new(),
            tool_calls: vec![ToolCall {
                id: call.id,
                name: call.name,
                arguments,
            }],
            usage: None,
            error: None,
            ..Default::default()
        }
    }

    fn handle(
        &mut self,
        event_type: &str,
        data: &str,
    ) -> Vec<Result<InferenceResponseChunk, VamInferenceError>> {
        let data = data.trim();
        if data.is_empty() {
            return vec![];
        }
        let value: serde_json::Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => return vec![Err(VamInferenceError::Serialization(e.to_string()))],
        };
        let index = value.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
        match event_type {
            "message_start" => {
                if let Some(usage) = value.get("message").and_then(|m| m.get("usage")) {
                    self.usage.absorb(usage);
                }
                vec![]
            }
            "content_block_start" => {
                let block = value.get("content_block");
                let text = |key: &str| {
                    block
                        .and_then(|b| b.get(key))
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string()
                };
                match block.and_then(|b| b.get("type")).and_then(|t| t.as_str()) {
                    Some("tool_use") => {
                        self.pending.insert(
                            index,
                            PendingToolUse {
                                id: text("id"),
                                name: text("name"),
                                arguments: String::new(),
                            },
                        );
                    }
                    Some("thinking") => {
                        self.blocks.insert(
                            index,
                            serde_json::json!({
                                "type": "thinking",
                                "thinking": text("thinking"),
                                "signature": text("signature"),
                            }),
                        );
                    }
                    Some("redacted_thinking") => {
                        self.blocks.insert(
                            index,
                            serde_json::json!({ "type": "redacted_thinking", "data": text("data") }),
                        );
                    }
                    Some("text") => {
                        self.blocks.insert(
                            index,
                            serde_json::json!({ "type": "text", "text": text("text") }),
                        );
                    }
                    _ => {}
                }
                vec![]
            }
            "content_block_delta" => {
                let delta = value.get("delta");
                match delta.and_then(|d| d.get("type")).and_then(|t| t.as_str()) {
                    Some("input_json_delta") => {
                        let part = delta
                            .and_then(|d| d.get("partial_json"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default();
                        if let Some(call) = self.pending.get_mut(&index) {
                            call.arguments.push_str(part);
                        }
                        vec![]
                    }
                    Some("thinking_delta") => {
                        let part = delta
                            .and_then(|d| d.get("thinking"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default();
                        self.append_to_block(index, "thinking", part);
                        vec![]
                    }
                    Some("signature_delta") => {
                        let part = delta
                            .and_then(|d| d.get("signature"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default();
                        self.append_to_block(index, "signature", part);
                        vec![]
                    }
                    Some("text_delta") | None => {
                        let text = delta
                            .and_then(|d| d.get("text"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default();
                        if text.is_empty() {
                            return vec![];
                        }
                        self.append_to_block(index, "text", text);
                        vec![Ok(InferenceResponseChunk {
                            delta: text.to_string(),
                            tool_calls: vec![],
                            usage: None,
                            error: None,
                            ..Default::default()
                        })]
                    }
                    _ => vec![],
                }
            }
            // A finished call is held until the stop reason is known (HH-R123).
            "content_block_stop" => {
                if let Some(call) = self.pending.remove(&index) {
                    self.blocks.insert(index, tool_use_block(&call));
                    self.done.push(call);
                }
                vec![]
            }
            "message_delta" => {
                if let Some(usage) = value.get("usage") {
                    self.usage.absorb(usage);
                }
                self.dropped += count_thinking_dropped(&value);
                match value.pointer("/delta/stop_reason").and_then(|v| v.as_str()) {
                    Some("max_tokens") if !self.done.is_empty() || !self.pending.is_empty() => {
                        // The last call in reply order is the unfinished one.
                        let last_open = self.pending.values().next_back().map(|c| c.name.clone());
                        let last_done = self.done.last().map(|c| c.name.clone());
                        self.cut_off = last_open.or(last_done);
                        self.done.clear();
                        self.pending.clear();
                        vec![]
                    }
                    Some(_) => std::mem::take(&mut self.done)
                        .into_iter()
                        .map(|call| Ok(Self::tool_chunk(call)))
                        .collect(),
                    None => vec![],
                }
            }
            "error" => {
                let message = value
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("stream error");
                vec![Err(VamInferenceError::ProviderError {
                    provider: "anthropic".to_string(),
                    details: message.to_string(),
                })]
            }
            _ => vec![],
        }
    }

    /// Held and still-open calls at the end of the stream, then the usage chunk. A reply that
    /// stopped at `max_tokens` while writing calls sends none of them: the usage, then the
    /// `output_truncated:` error chunk (HH-R123).
    fn finish(&mut self) -> Vec<InferenceResponseChunk> {
        if let Some(name) = self.cut_off.clone() {
            self.blocks
                .retain(|_, b| b["type"].as_str() != Some("tool_use"));
            let mut out = Vec::new();
            if self.usage.seen {
                out.push(InferenceResponseChunk {
                    usage: Some(self.usage.to_usage()),
                    ..Default::default()
                });
            }
            out.push(output_truncated_chunk(&canonical_tool_name(
                &self.names,
                &name,
            )));
            return out;
        }
        let open = std::mem::take(&mut self.pending);
        for (index, call) in &open {
            self.blocks.insert(*index, tool_use_block(call));
        }
        let mut out: Vec<InferenceResponseChunk> = std::mem::take(&mut self.done)
            .into_iter()
            .map(Self::tool_chunk)
            .collect();
        out.extend(open.into_values().map(Self::tool_chunk));
        if self.usage.seen {
            out.push(InferenceResponseChunk {
                delta: String::new(),
                tool_calls: vec![],
                usage: Some(self.usage.to_usage()),
                error: None,
                ..Default::default()
            });
        }
        out
    }
}

/// Which field a 400 pointed at, and so which retry was sent.
#[derive(Clone, Copy)]
enum Retry {
    /// Deferred tools (TS-R19): the request rendered as for the other providers.
    Defer,
    /// The thinking binding fields (HB-R34).
    Binding,
    /// The cache fields.
    Cache,
}

#[derive(Debug, Clone)]
pub struct AnthropicProvider {
    client: reqwest::Client,
    retry: RetryPolicy,
}

impl Default for AnthropicProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl AnthropicProvider {
    pub fn new() -> Self {
        Self {
            client: bundled_roots_client(),
            retry: RetryPolicy::default(),
        }
    }

    /// Replaces the retry policy (tests use a zero delay).
    pub fn with_retry_policy(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Parses one SSE event on its own. Streaming uses [`AnthropicStreamState`],
    /// which also joins tool arguments and usage across events.
    pub fn parse_sse_line(
        &self,
        event_type: &str,
        data: &str,
    ) -> Option<Result<InferenceResponseChunk, VamInferenceError>> {
        AnthropicStreamState::default()
            .handle(event_type, data)
            .into_iter()
            .next()
    }
}

#[async_trait]
impl InferenceProvider for AnthropicProvider {
    async fn infer(
        &self,
        request: InferenceRequest,
        catalog_entry: ModelCatalogEntry,
        api_key: Option<SecretString>,
        plan: &CachePlan,
    ) -> Result<mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>, VamInferenceError>
    {
        self.infer_with(
            request,
            catalog_entry,
            api_key,
            plan,
            &WireOptions::default(),
        )
        .await
    }

    async fn infer_with(
        &self,
        request: InferenceRequest,
        catalog_entry: ModelCatalogEntry,
        api_key: Option<SecretString>,
        plan: &CachePlan,
        wire: &WireOptions,
    ) -> Result<mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>, VamInferenceError>
    {
        let key = api_key.ok_or_else(|| VamInferenceError::SecretNotFound {
            key: catalog_entry.secret_ref.clone(),
        })?;

        let endpoint = catalog_entry.endpoint.clone();
        // Same wire alias as OpenAI: names over 64 characters are not sent raw.
        let wire_to_canonical = wire_to_canonical_names(&request.tools);
        let claude = wire.plan.claude;
        // Deferred tools (TS2): sent with `defer_loading` unless this model refused them before;
        // then the request is rendered as for every other provider (TS-R19). `defer_retry` is the
        // one retry of a request that was sent deferred.
        let has_deferred = vam_spec::tool_defer::has_deferred(&request.tools);
        let deferring = has_deferred
            && !crate::defer::is_defer_downgraded(
                &catalog_entry.provider,
                &catalog_entry.model_name,
            );
        let rendered = has_deferred.then(|| vam_spec::tool_defer::render_request(request.clone()));
        let defer_retry = deferring.then(|| {
            build_anthropic_body_with(
                rendered.as_ref().unwrap_or(&request),
                &catalog_entry.model_name,
                plan,
                catalog_entry.max_output_tokens,
                wire,
            )
        });
        let request = if has_deferred && !deferring {
            rendered.unwrap_or(request)
        } else {
            request
        };
        let body = build_anthropic_body_with(
            &request,
            &catalog_entry.model_name,
            plan,
            catalog_entry.max_output_tokens,
            wire,
        );
        // The same request with no thinking field, header or replayed blocks (HB-R34). Effort
        // is not part of the binding controls and stays.
        let binding_free = claude.then(|| {
            let plain = WireOptions {
                plan: crate::wire::WirePlan {
                    claude_effort: wire.plan.claude_effort.clone(),
                    ..Default::default()
                },
                trailing_notes: wire.trailing_notes,
                ..Default::default()
            };
            build_anthropic_body_with(
                &request,
                &catalog_entry.model_name,
                plan,
                catalog_entry.max_output_tokens,
                &plain,
            )
        });
        let fallback_body = (plan.mode != CacheMode::Implicit).then(|| {
            build_anthropic_body_with(
                &request,
                &catalog_entry.model_name,
                &plan.downgraded(),
                catalog_entry.max_output_tokens,
                wire,
            )
        });
        let slot = wire.slot.clone();
        let cache_scope = (
            catalog_entry.provider.clone(),
            catalog_entry.model_name.clone(),
        );

        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            "x-api-key",
            reqwest::header::HeaderValue::from_str(key.expose_secret())
                .map_err(|e| VamInferenceError::Internal(e.to_string()))?,
        );
        headers.insert(
            "anthropic-version",
            reqwest::header::HeaderValue::from_static("2023-06-01"),
        );
        let plain_headers = headers.clone();
        if claude {
            headers.insert(
                "anthropic-beta",
                reqwest::header::HeaderValue::from_static(BINDING_BETA),
            );
        }

        let (tx, rx) = mpsc::channel(32);
        let client = self.client.clone();
        let retry = self.retry;

        tokio::spawn(async move {
            let sent = send_with_retry(retry, || {
                client.post(&endpoint).headers(headers.clone()).json(&body)
            })
            .await;
            let mut resp = match sent {
                Ok(resp) => resp,
                Err(e) => {
                    let message = e.to_string().replace(key.expose_secret(), "***");
                    let _ = tx.send(Err(VamInferenceError::Internal(message))).await;
                    return;
                }
            };
            // A 400 that names the binding fields (one retry without them, remembered per model)
            // or a cache field (one retry without cache fields).
            let mut downgraded = false;
            if resp.status().as_u16() == 400
                && (claude || fallback_body.is_some() || defer_retry.is_some())
            {
                let text = resp.text().await.unwrap_or_default();
                let text = text.replace(key.expose_secret(), "***");
                let retry_body = match (&binding_free, &fallback_body, &defer_retry) {
                    (_, _, Some(rendered)) if crate::defer::is_defer_related_error(&text) => {
                        Some((rendered, &headers, Retry::Defer))
                    }
                    (Some(plain), _, _) if is_binding_related_error(&text) => {
                        Some((plain, &plain_headers, Retry::Binding))
                    }
                    (_, Some(fb), _) if is_cache_related_error(&text) => {
                        Some((fb, &headers, Retry::Cache))
                    }
                    _ => None,
                };
                let Some((retry_body, retry_headers, kind)) = retry_body else {
                    let _ = tx
                        .send(Err(VamInferenceError::ProviderError {
                            provider: "anthropic".to_string(),
                            details: format!("HTTP Status 400 Bad Request: {text}"),
                        }))
                        .await;
                    return;
                };
                resp = match send_with_retry(retry, || {
                    client
                        .post(&endpoint)
                        .headers(retry_headers.clone())
                        .json(retry_body)
                })
                .await
                {
                    Ok(resp) => resp,
                    Err(e) => {
                        let message = e.to_string().replace(key.expose_secret(), "***");
                        let _ = tx.send(Err(VamInferenceError::Internal(message))).await;
                        return;
                    }
                };
                // Remembered only when the retry is accepted.
                if resp.status().is_success() {
                    match kind {
                        Retry::Binding => {
                            note_binding_downgrade(&cache_scope.0, &cache_scope.1, &text);
                            downgraded = true;
                        }
                        Retry::Cache => note_downgrade(&cache_scope.0, &cache_scope.1, &text),
                        Retry::Defer => {
                            crate::defer::note_defer_downgrade(
                                &cache_scope.0,
                                &cache_scope.1,
                                &text,
                            );
                        }
                    }
                }
            }
            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                let text = text.replace(key.expose_secret(), "***");
                let _ = tx
                    .send(Err(VamInferenceError::ProviderError {
                        provider: "anthropic".to_string(),
                        details: format!("HTTP Status {status}: {text}"),
                    }))
                    .await;
                return;
            }

            let mut bytes_stream = resp.bytes_stream();
            let mut buffer: Vec<u8> = Vec::new();
            let mut current_event = String::new();
            let mut state = AnthropicStreamState {
                names: wire_to_canonical.clone(),
                ..Default::default()
            };

            let canonical = |mut chunk: InferenceResponseChunk| {
                for call in &mut chunk.tool_calls {
                    call.name = canonical_tool_name(&wire_to_canonical, &call.name);
                }
                chunk
            };

            while let Some(chunk_res) = bytes_stream.next().await {
                let chunk_data = match chunk_res {
                    Ok(data) => data,
                    Err(e) => {
                        let _ = tx
                            .send(Err(VamInferenceError::Internal(e.to_string())))
                            .await;
                        return;
                    }
                };
                buffer.extend_from_slice(&chunk_data);
                while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                    let raw: Vec<u8> = buffer.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&raw);
                    let trimmed = line.trim();
                    if let Some(rest) = trimmed.strip_prefix("event:") {
                        current_event = rest.trim().to_string();
                    } else if let Some(rest) = trimmed.strip_prefix("data:") {
                        for res in state.handle(&current_event, rest) {
                            let res = res.map(&canonical);
                            if tx.send(res).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
            let closing = state.finish();
            if claude {
                slot.put(state.capture(downgraded));
            }
            for chunk in closing {
                if tx.send(Ok(canonical(chunk))).await.is_err() {
                    return;
                }
            }
        });

        Ok(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::v1::ChatMessage;

    #[tokio::test]
    async fn test_mock_provider_user_run_echo() {
        let provider = MockProvider::new();
        let request = InferenceRequest {
            model_preference: None,
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: "please run-echo now".to_string(),
                tool_calls: vec![],
                tool_call_id: String::new(),
                images: Vec::new(),
                tool_references: Vec::new(),
            }],
            tools: vec![],
            context_hint: None,
        };

        let catalog_entry = ModelCatalogEntry {
            provider: "mock".to_string(),
            model_name: "mock-model".to_string(),
            endpoint: "http://localhost/mock-infer".to_string(),
            secret_ref: "mock/api-key".to_string(),
            price_prompt_micro: 0,
            price_completion_micro: 0,
            context_window: 1_000_000,
            supports_tools: true,
            supports_structured_output: true,
            ..Default::default()
        };

        let mut rx = provider
            .infer(request, catalog_entry, None, &CachePlan::implicit())
            .await
            .unwrap();
        let chunk1 = rx.recv().await.unwrap().unwrap();
        assert_eq!(chunk1.tool_calls.len(), 1);
        assert_eq!(chunk1.tool_calls[0].name, "echo");

        let chunk2 = rx.recv().await.unwrap().unwrap();
        assert_eq!(chunk2.usage.unwrap().total_tokens, 40);
    }

    fn mock_request(messages: Vec<ChatMessage>) -> InferenceRequest {
        InferenceRequest {
            model_preference: None,
            messages,
            tools: vec![],
            context_hint: None,
        }
    }

    fn mock_catalog_entry() -> ModelCatalogEntry {
        ModelCatalogEntry {
            provider: "mock".to_string(),
            model_name: "mock-model".to_string(),
            endpoint: "http://localhost/mock-infer".to_string(),
            secret_ref: "mock/api-key".to_string(),
            price_prompt_micro: 0,
            price_completion_micro: 0,
            context_window: 1_000_000,
            supports_tools: true,
            supports_structured_output: true,
            ..Default::default()
        }
    }

    fn chat(role: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: role.to_string(),
            content: content.to_string(),
            tool_calls: vec![],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    #[tokio::test]
    async fn test_mock_provider_marker_selects_the_script_over_fixtures() {
        let script: crate::mock_script::MockScript = serde_json::from_str(
            r#"{"id": "greet", "rules": [{"when": {}, "reply": {"text": "scripted hello"}}]}"#,
        )
        .expect("script parses");
        let scripts =
            crate::mock_script::MockScripts::from_scripts(vec![script]).expect("scripts load");
        let provider = MockProvider::with_scripts(Arc::new(scripts));
        // The user message carries the run-echo fixture word; the marker must win.
        let request = mock_request(vec![
            chat("system", "You greet people. mock-script:greet"),
            chat("user", "please run-echo now"),
        ]);
        let mut rx = provider
            .infer(request, mock_catalog_entry(), None, &CachePlan::implicit())
            .await
            .unwrap();
        let text_chunk = rx.recv().await.unwrap().unwrap();
        assert_eq!(text_chunk.delta, "scripted hello");
        assert!(text_chunk.tool_calls.is_empty());
        let final_chunk = rx.recv().await.unwrap().unwrap();
        // 54 message bytes / 4 for the prompt, 14 reply bytes / 4 for the completion.
        assert_eq!(final_chunk.usage.unwrap().total_tokens, 13 + 3);
    }

    #[tokio::test]
    async fn a_cut_off_mock_reply_sends_usage_then_the_error_and_no_call() {
        let script: crate::mock_script::MockScript = serde_json::from_str(
            r#"{"id": "cut", "rules": [{"reply": {"text": "Writing.", "toolCall": {"name": "read_file", "args": {"path": "a"}}, "alsoToolCalls": [{"name": "write_file", "args": {"path": "b"}}], "stop": "length"}}]}"#,
        )
        .expect("script parses");
        let scripts =
            crate::mock_script::MockScripts::from_scripts(vec![script]).expect("scripts load");
        let provider = MockProvider::with_scripts(Arc::new(scripts));
        let mut request = mock_request(vec![
            chat("system", "mock-script:cut"),
            chat("user", "write it"),
        ]);
        request.tools = vec![named_tool("read_file"), named_tool("write_file")];
        let mut rx = provider
            .infer(request, mock_catalog_entry(), None, &CachePlan::implicit())
            .await
            .unwrap();
        let mut chunks = Vec::new();
        while let Some(chunk) = rx.recv().await {
            chunks.push(chunk.unwrap());
        }
        assert!(chunks.iter().all(|c| c.tool_calls.is_empty()), "{chunks:?}");
        assert_eq!(chunks[0].delta, "Writing.");
        let n = chunks.len();
        assert!(chunks[n - 2].usage.is_some_and(|u| u.completion_tokens > 0));
        let error = chunks[n - 1].error.as_ref().expect("error chunk last");
        assert_eq!(error.code, VamErrorCode::OutOfRange as i32);
        assert!(error.retryable);
        assert_eq!(
            error.message,
            "output_truncated: the reply stopped at the output limit while writing a call to write_file; nothing ran"
        );
    }

    #[tokio::test]
    async fn mock_provider_reports_one_trace_per_scripted_request() {
        use crate::mock_script::MockTrace;
        let script: crate::mock_script::MockScript = serde_json::from_str(
            r#"{"id": "greet", "rules": [{"when": {"step": "a", "stepStart": true}, "reply": {"text": "hi"}}]}"#,
        )
        .expect("script parses");
        let scripts =
            crate::mock_script::MockScripts::from_scripts(vec![script]).expect("scripts load");
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let provider = MockProvider::with_scripts(Arc::new(scripts)).with_trace(Some(Arc::new(
            move |trace: &MockTrace| sink.lock().unwrap().push(trace.clone()),
        )));
        for messages in [
            vec![
                chat("system", "mock-script:greet"),
                chat("user", "e2e-step:a"),
            ],
            vec![
                chat("system", "mock-script:greet"),
                chat("user", "no label"),
            ],
            vec![chat("system", "mock-script:ghost"), chat("user", "x")],
            vec![chat("user", "plain unscripted")],
        ] {
            let mut rx = provider
                .infer(
                    mock_request(messages),
                    mock_catalog_entry(),
                    None,
                    &CachePlan::implicit(),
                )
                .await
                .unwrap();
            while rx.recv().await.is_some() {}
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(matches!(
            &seen[0],
            MockTrace::RuleMatched { script, rule: 0, step: Some(step) } if script == "greet" && step == "a"
        ));
        assert!(matches!(
            &seen[1],
            MockTrace::Unmatched {
                reason: "no_rule",
                ..
            }
        ));
        assert!(matches!(
            &seen[2],
            MockTrace::Unmatched {
                reason: "not_loaded",
                ..
            }
        ));
    }

    #[tokio::test]
    async fn test_mock_provider_unloaded_marker_is_an_error_chunk() {
        let provider = MockProvider::new();
        let request = mock_request(vec![chat("system", "mock-script:ghost")]);
        let mut rx = provider
            .infer(request, mock_catalog_entry(), None, &CachePlan::implicit())
            .await
            .unwrap();
        let chunk = rx.recv().await.unwrap().unwrap();
        let error = chunk.error.expect("an error chunk");
        assert_eq!(error.message, "mock script ghost: not loaded");
        assert!(rx.recv().await.is_none());
    }

    #[test]
    fn test_openai_sse_parsing() {
        let provider = OpenAiProvider::new();
        let sse_line = r#"data: {"id":"chatcmpl-123","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"Hello world!"},"finish_reason":null}]}"#;
        let res = provider.parse_sse_line(sse_line).unwrap().unwrap();
        assert_eq!(res.delta, "Hello world!");
        assert!(res.tool_calls.is_empty());
        assert!(res.usage.is_none());
    }

    #[test]
    fn test_anthropic_sse_parsing() {
        let provider = AnthropicProvider::new();
        let event_type = "content_block_delta";
        let data = r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello world!"}}"#;
        let res = provider.parse_sse_line(event_type, data).unwrap().unwrap();
        assert_eq!(res.delta, "Hello world!");
        assert!(res.tool_calls.is_empty());
        assert!(res.usage.is_none());
    }

    #[tokio::test]
    async fn test_openai_tool_call_accumulation() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let response = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
                data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"calc\"}}]}}]}\n\n\
                data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"a\\\"\"}}]}}]}\n\n\
                data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\":1}\"}}]}}]}\n\n\
                data: [DONE]\n\n";
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });

        let provider = OpenAiProvider::new();
        let req = InferenceRequest {
            model_preference: None,
            messages: vec![],
            tools: vec![],
            context_hint: None,
        };
        let catalog_entry = ModelCatalogEntry {
            provider: "openai".to_string(),
            model_name: "test-model".to_string(),
            endpoint: format!("http://127.0.0.1:{}", port),
            secret_ref: "openai/api-key".to_string(),
            price_prompt_micro: 0,
            price_completion_micro: 0,
            context_window: 1000,
            supports_tools: true,
            supports_structured_output: true,
            ..Default::default()
        };

        let mut rx = provider
            .infer(
                req,
                catalog_entry,
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut chunks = Vec::new();
        while let Some(res) = rx.recv().await {
            chunks.push(res.unwrap());
        }

        // The tool calls should be accumulated and sent in the final chunk
        assert!(!chunks.is_empty());
        let final_chunk = chunks.last().unwrap();
        assert_eq!(final_chunk.tool_calls.len(), 1);
        assert_eq!(final_chunk.tool_calls[0].id, "call_1");
        assert_eq!(final_chunk.tool_calls[0].name, "calc");
        assert_eq!(final_chunk.tool_calls[0].arguments, "{\"a\":1}");
    }

    fn named_tool(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.to_string(),
            description: "long tool".to_string(),
            input_schema_json: r#"{"type":"object"}"#.to_string(),
            ..Default::default()
        }
    }

    fn catalog(provider: &str, endpoint: &str) -> ModelCatalogEntry {
        ModelCatalogEntry {
            provider: provider.to_string(),
            model_name: "test-model".to_string(),
            endpoint: endpoint.to_string(),
            secret_ref: format!("{provider}/api-key"),
            price_prompt_micro: 0,
            price_completion_micro: 0,
            context_window: 1000,
            supports_tools: true,
            supports_structured_output: true,
            ..Default::default()
        }
    }

    async fn read_http_body(socket: &mut tokio::net::TcpStream) -> Vec<u8> {
        use tokio::io::AsyncReadExt;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            let n = socket.read(&mut tmp).await.unwrap();
            assert!(n > 0, "client closed before headers");
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]);
        let mut content_length = 0usize;
        for line in headers.lines() {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap();
            }
        }
        while buf.len() < header_end + content_length {
            let n = socket.read(&mut tmp).await.unwrap();
            assert!(n > 0, "client closed before body");
            buf.extend_from_slice(&tmp[..n]);
        }
        buf[header_end..header_end + content_length].to_vec()
    }

    #[test]
    fn wire_alias_keeps_short_names_and_hashes_long_ones() {
        let short = "a".repeat(64);
        assert_eq!(provider_wire_tool_name(&short), short);
        assert_eq!(provider_wire_tool_name("echo.ping"), "echo_ping");

        let name65 = "vercel_oauth__create_sandboxes_sessions_by_session_id_snapshot_v2";
        assert_eq!(name65.len(), 65);
        let alias65 = provider_wire_tool_name(name65);
        assert!(alias65.len() <= PROVIDER_TOOL_NAME_MAX_LEN, "{alias65}");
        assert_ne!(alias65, name65);
        let hash65 = sha256_hex_prefix(name65.as_bytes(), WIRE_ALIAS_HASH_HEX_LEN);
        assert_eq!(
            alias65,
            format!("{}_{hash65}", &name65[..WIRE_ALIAS_PREFIX_MAX_LEN])
        );
        assert!(alias65
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'));

        let name128 = "b".repeat(128);
        let alias128 = provider_wire_tool_name(&name128);
        assert_eq!(alias128.len(), PROVIDER_TOOL_NAME_MAX_LEN);
        let hash128 = sha256_hex_prefix(name128.as_bytes(), WIRE_ALIAS_HASH_HEX_LEN);
        assert_eq!(
            alias128,
            format!("{}_{hash128}", "b".repeat(WIRE_ALIAS_PREFIX_MAX_LEN))
        );

        let dotted = format!("{}.{}", "c".repeat(40), "d".repeat(30));
        assert!(dotted.chars().count() > PROVIDER_TOOL_NAME_MAX_LEN);
        let alias = provider_wire_tool_name(&dotted);
        assert!(alias.len() <= PROVIDER_TOOL_NAME_MAX_LEN);
        assert!(!alias.contains('.'));
        assert!(alias.ends_with(&sha256_hex_prefix(
            dotted.as_bytes(),
            WIRE_ALIAS_HASH_HEX_LEN
        )));
    }

    #[tokio::test]
    async fn long_tool_names_round_trip_as_openai_aliases() {
        let names = vec![
            "vercel_oauth__create_sandboxes_sessions_by_session_id_snapshot_v2".to_string(),
            "n".repeat(128),
        ];
        let (body_tx, mut body_rx) = tokio::sync::mpsc::channel(1);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let (mut socket, _) = listener.accept().await.unwrap();
            let body = read_http_body(&mut socket).await;
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let sent: Vec<String> = json["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["function"]["name"].as_str().unwrap().to_string())
                .collect();
            body_tx.send(sent.clone()).await.unwrap();
            let calls = sent
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    format!(
                        r#"{{"index":{index},"id":"call_{index}","function":{{"name":"{name}","arguments":"{{}}"}}}}"#
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                 data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"tool_calls\":[{calls}]}}}}]}}\n\n\
                 data: [DONE]\n\n"
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });

        let provider = OpenAiProvider::new();
        let req = InferenceRequest {
            model_preference: None,
            messages: vec![],
            tools: names.iter().map(|name| named_tool(name)).collect(),
            context_hint: None,
        };
        let mut rx = provider
            .infer(
                req,
                catalog("openai", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut returned = Vec::new();
        while let Some(chunk) = rx.recv().await {
            returned.extend(chunk.unwrap().tool_calls.into_iter().map(|call| call.name));
        }
        let sent = body_rx.recv().await.unwrap();
        assert_eq!(sent.len(), names.len());
        for (full, wire) in names.iter().zip(sent.iter()) {
            assert!(wire.chars().count() <= PROVIDER_TOOL_NAME_MAX_LEN, "{wire}");
            assert_ne!(wire, full);
            assert_eq!(wire, &provider_wire_tool_name(full));
        }
        assert_eq!(returned, names);
    }

    #[tokio::test]
    async fn long_tool_names_round_trip_as_anthropic_aliases() {
        let names = vec![
            "vercel_oauth__create_sandboxes_sessions_by_session_id_snapshot_v2".to_string(),
            "n".repeat(128),
        ];
        let (body_tx, mut body_rx) = tokio::sync::mpsc::channel(1);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let (mut socket, _) = listener.accept().await.unwrap();
            let body = read_http_body(&mut socket).await;
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let sent: Vec<String> = json["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap().to_string())
                .collect();
            body_tx.send(sent.clone()).await.unwrap();
            let mut response = String::from(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for (index, name) in sent.iter().enumerate() {
                response.push_str(&format!(
                    "event: content_block_start\n\
                     data: {{\"type\":\"content_block_start\",\"index\":{index},\"content_block\":{{\"type\":\"tool_use\",\"id\":\"toolu_{index}\",\"name\":\"{name}\",\"input\":{{}}}}}}\n\n"
                ));
            }
            socket.write_all(response.as_bytes()).await.unwrap();
        });

        let provider = AnthropicProvider::new();
        let req = InferenceRequest {
            model_preference: None,
            messages: vec![],
            tools: names.iter().map(|name| named_tool(name)).collect(),
            context_hint: None,
        };
        let mut rx = provider
            .infer(
                req,
                catalog("anthropic", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut returned = Vec::new();
        while let Some(chunk) = rx.recv().await {
            returned.extend(chunk.unwrap().tool_calls.into_iter().map(|call| call.name));
        }
        let sent = body_rx.recv().await.unwrap();
        assert_eq!(sent.len(), names.len());
        for (full, wire) in names.iter().zip(sent.iter()) {
            assert!(wire.chars().count() <= PROVIDER_TOOL_NAME_MAX_LEN, "{wire}");
            assert_ne!(wire, full);
            assert_eq!(wire, &provider_wire_tool_name(full));
        }
        assert_eq!(returned, names);
    }

    // --- Anthropic adapter (AR-0.7) ---

    /// Serves one canned HTTP response per connection, in order, and sends each
    /// request body on the returned channel.
    async fn serve_sequence(
        responses: Vec<String>,
    ) -> (u16, tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>) {
        let (body_tx, body_rx) = tokio::sync::mpsc::unbounded_channel();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            for response in responses {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let body = read_http_body(&mut socket).await;
                let _ = body_tx.send(body);
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (port, body_rx)
    }

    fn http_response(status: &str, content_type: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn sse_text_reply(text: &str) -> String {
        let body = format!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"usage\":{{\"input_tokens\":5,\"output_tokens\":1}}}}}}\n\n\
             event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{text}\"}}}}\n\n\
             event: message_delta\ndata: {{\"type\":\"message_delta\",\"usage\":{{\"output_tokens\":3}}}}\n\n"
        );
        http_response("200 OK", "text/event-stream", &body)
    }

    fn fast_retry() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::ZERO,
        }
    }

    fn msg(role: &str, content: &str) -> vam_spec::v1::ChatMessage {
        vam_spec::v1::ChatMessage {
            role: role.to_string(),
            content: content.to_string(),
            tool_calls: vec![],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    fn two_turn_request() -> InferenceRequest {
        let mut assistant = msg("assistant", "Checking.");
        assistant.tool_calls = vec![
            ToolCall {
                id: "toolu_1".to_string(),
                name: "echo.ping".to_string(),
                arguments: r#"{"a":1}"#.to_string(),
            },
            ToolCall {
                id: "toolu_2".to_string(),
                name: "read_file".to_string(),
                arguments: "not json".to_string(),
            },
        ];
        let mut first = msg("tool", "pong");
        first.tool_call_id = "toolu_1".to_string();
        let mut second = msg("tool", "Error: no such file");
        second.tool_call_id = "toolu_2".to_string();
        InferenceRequest {
            model_preference: Some(vam_spec::v1::ModelPreference {
                provider: "anthropic".to_string(),
                model_name: "claude-sonnet-5-5".to_string(),
                temperature: 0.1,
                top_p: 1.0,
                max_completion_tokens: 0,
            }),
            messages: vec![
                msg("system", "You are an agent."),
                msg("user", "ping please"),
                assistant,
                first,
                second,
                msg("user", "Continue."),
            ],
            tools: vec![named_tool("echo.ping"), named_tool("read_file")],
            context_hint: None,
        }
    }

    #[tokio::test]
    async fn anthropic_two_turn_tool_request_body() {
        let (port, mut bodies) = serve_sequence(vec![sse_text_reply("done")]).await;
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let entry = ModelCatalogEntry {
            cache_mode: CacheMode::ExplicitBreakpoints,
            cache_retention: CacheRetention::Long,
            ..catalog("anthropic", &format!("http://127.0.0.1:{port}"))
        };
        let plan = CachePlan::for_entry(&entry, None);
        let mut rx = provider
            .infer(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
            )
            .await
            .unwrap();
        let mut text = String::new();
        let mut usage = None;
        while let Some(chunk) = rx.recv().await {
            let chunk = chunk.unwrap();
            text.push_str(&chunk.delta);
            if chunk.usage.is_some() {
                usage = chunk.usage;
            }
        }
        assert_eq!(text, "done");
        let usage = usage.expect("one usage chunk");
        assert_eq!((usage.prompt_tokens, usage.completion_tokens), (5, 3));
        assert_eq!(usage.total_tokens, 8);

        let body: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], true);
        assert_eq!(body["max_tokens"], 16000);
        assert_eq!(body["system"][0]["text"], "You are an agent.");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["system"][0]["cache_control"]["ttl"], "1h");
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools[0]["name"], "echo_ping");
        assert!(tools[0].get("cache_control").is_none());
        assert!(tools[1].get("cache_control").is_none());

        let messages = body["messages"].as_array().unwrap();
        let roles: Vec<&str> = messages
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant", "user"]);
        let assistant = messages[1]["content"].as_array().unwrap();
        assert_eq!(assistant[0]["type"], "text");
        assert_eq!(assistant[1]["type"], "tool_use");
        assert_eq!(assistant[1]["id"], "toolu_1");
        assert_eq!(assistant[1]["name"], "echo_ping");
        assert_eq!(assistant[1]["input"]["a"], 1);
        assert_eq!(assistant[2]["input"], serde_json::json!({}));
        let results = messages[2]["content"].as_array().unwrap();
        assert_eq!(results[0]["type"], "tool_result");
        assert_eq!(results[0]["tool_use_id"], "toolu_1");
        assert!(results[0].get("is_error").is_none());
        assert_eq!(results[1]["tool_use_id"], "toolu_2");
        assert_eq!(results[1]["is_error"], true);
        assert_eq!(results[2]["type"], "text");

        // Corrections: no sampling parameters, no forced tool choice, no prefill.
        assert!(body.get("temperature").is_none());
        assert!(body.get("top_p").is_none());
        assert!(body.get("tool_choice").is_none());
        assert_ne!(messages.last().unwrap()["role"], "assistant");
    }

    fn asking_for(n: i32) -> InferenceRequest {
        let mut request = two_turn_request();
        request.model_preference = Some(vam_spec::v1::ModelPreference {
            provider: String::new(),
            model_name: "m".to_string(),
            temperature: 0.1,
            top_p: 0.0,
            max_completion_tokens: n,
        });
        request
    }

    #[test]
    fn anthropic_max_tokens_comes_from_the_entry() {
        let catalog = crate::catalog::ModelCatalog::new();
        let haiku = catalog.get("claude-haiku-5-5").unwrap();
        let plan = CachePlan::implicit();
        // The guest asks for the model's cap: the entry's 64,000.
        let body = build_anthropic_body_capped(&asking_for(0), "m", &plan, haiku.max_output_tokens);
        assert_eq!(body["max_tokens"], 64_000);
        // An entry with no cap keeps today's 16,000.
        let body = build_anthropic_body_capped(&asking_for(0), "m", &plan, 0);
        assert_eq!(body["max_tokens"], 16_000);
    }

    #[test]
    fn a_guest_value_never_exceeds_the_entry_cap() {
        let plan = CachePlan::implicit();
        let body = build_anthropic_body_capped(&asking_for(100_000), "m", &plan, 64_000);
        assert_eq!(body["max_tokens"], 64_000);
        let body = build_anthropic_body_capped(&asking_for(4096), "m", &plan, 64_000);
        assert_eq!(body["max_tokens"], 4096);
        let body = build_anthropic_body_capped(&asking_for(100_000), "m", &plan, 0);
        assert_eq!(body["max_tokens"], 100_000);
        let mut entry = entry_with("vercel", CacheMode::Implicit, CacheRetention::Short);
        let body = build_openai_body(&asking_for(8192), &entry, &plan_for(&entry));
        assert_eq!(body["max_tokens"], 8192);
        entry.max_output_tokens = 2000;
        let body = build_openai_body(&asking_for(8192), &entry, &plan_for(&entry));
        assert_eq!(body["max_tokens"], 2000);
    }

    #[test]
    fn anthropic_body_honours_max_tokens_and_never_sets_sampling_or_tool_choice() {
        let mut request = two_turn_request();
        request.model_preference = Some(vam_spec::v1::ModelPreference {
            provider: "anthropic".to_string(),
            model_name: "claude-haiku-5-5".to_string(),
            temperature: 0.9,
            top_p: 0.5,
            max_completion_tokens: 4096,
        });
        let body = build_anthropic_body(&request, "claude-haiku-5-5", &CachePlan::implicit());
        assert_eq!(body["max_tokens"], 4096);
        for key in ["temperature", "top_p", "top_k", "tool_choice"] {
            assert!(body.get(key).is_none(), "{key} must not be sent");
        }
        let last_role = body["messages"].as_array().unwrap().last().unwrap()["role"].clone();
        assert_eq!(last_role, "user");
    }

    fn image_request() -> InferenceRequest {
        let mut req = two_turn_request();
        req.messages[3].images = vec![vam_spec::v1::ImagePart {
            media_type: "image/png".into(),
            data: vec![1, 2, 3],
            sha256: "s".into(),
        }];
        req
    }

    #[test]
    fn anthropic_tool_result_carries_its_text_then_one_image_block_per_part() {
        let body = build_anthropic_body(&image_request(), "m", &CachePlan::implicit());
        let messages = body["messages"].as_array().unwrap();
        let results = messages[2]["content"].as_array().unwrap();
        assert_eq!(results[0]["type"], "tool_result");
        let content = results[0]["content"].as_array().unwrap();
        assert_eq!(
            content[0],
            serde_json::json!({"type": "text", "text": "pong"})
        );
        assert_eq!(
            content[1],
            serde_json::json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AQID"}})
        );
        // A result with no parts keeps its plain string content.
        assert_eq!(results[1]["content"], "Error: no such file");
    }

    #[test]
    fn openai_tool_text_then_one_user_image_message_before_the_next_turn() {
        let entry = catalog("openai", "http://x");
        let body = build_openai_body(&image_request(), &entry, &CachePlan::implicit());
        let roles: Vec<&str> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(
            roles,
            [
                "system",
                "user",
                "assistant",
                "tool",
                "tool",
                "user",
                "user"
            ]
        );
        let m = &body["messages"];
        assert_eq!(m[3]["content"], "pong");
        assert_eq!(
            m[5]["content"],
            serde_json::json!([{"type": "image_url", "image_url": {"url": "data:image/png;base64,AQID"}}])
        );
        assert_eq!(m[6]["content"], "Continue.");
    }

    #[test]
    fn anthropic_body_is_identical_for_identical_requests() {
        let a = build_anthropic_body(&two_turn_request(), "m", &CachePlan::implicit()).to_string();
        let b = build_anthropic_body(&two_turn_request(), "m", &CachePlan::implicit()).to_string();
        assert_eq!(a, b);
    }

    #[tokio::test]
    async fn anthropic_sse_tool_use_parses_arguments_and_usage() {
        let body = "event: message_start\n\
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":100,\"cache_creation_input_tokens\":20,\"output_tokens\":1}}}\n\n\
event: content_block_start\n\
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\n\
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"On it.\"}}\n\n\
event: content_block_stop\n\
data: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
event: content_block_start\n\
data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_9\",\"name\":\"echo_ping\",\"input\":{}}}\n\n\
event: content_block_delta\n\
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"a\\\":\"}}\n\n\
event: content_block_delta\n\
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"1}\"}}\n\n\
event: content_block_stop\n\
data: {\"type\":\"content_block_stop\",\"index\":1}\n\n\
event: message_delta\n\
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":42}}\n\n";
        let (port, _bodies) =
            serve_sequence(vec![http_response("200 OK", "text/event-stream", body)]).await;
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut req = two_turn_request();
        req.tools = vec![named_tool("echo.ping")];
        let mut rx = provider
            .infer(
                req,
                catalog("anthropic", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut text = String::new();
        let mut calls = Vec::new();
        let mut usages = Vec::new();
        while let Some(chunk) = rx.recv().await {
            let chunk = chunk.unwrap();
            text.push_str(&chunk.delta);
            calls.extend(chunk.tool_calls);
            usages.extend(chunk.usage);
        }
        assert_eq!(text, "On it.");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "toolu_9");
        assert_eq!(calls[0].name, "echo.ping");
        assert_eq!(calls[0].arguments, r#"{"a":1}"#);
        assert_eq!(usages.len(), 1);
        let usage = &usages[0];
        assert_eq!(usage.prompt_tokens, 130);
        assert_eq!(usage.cached_tokens, 100);
        assert_eq!(usage.cache_creation_tokens, 20);
        assert_eq!(usage.completion_tokens, 42);
        assert_eq!(usage.total_tokens, 172);
    }

    #[tokio::test]
    async fn anthropic_401_body_never_shows_the_key() {
        let secret = "sk-ant-very-secret";
        let body = format!(
            "{{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"invalid x-api-key {secret}\"}}}}"
        );
        let (port, _bodies) = serve_sequence(vec![http_response(
            "401 Unauthorized",
            "application/json",
            &body,
        )])
        .await;
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                catalog("anthropic", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new(secret.to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let err = rx.recv().await.unwrap().unwrap_err().to_string();
        assert!(err.contains("401"), "{err}");
        assert!(err.contains("authentication_error"), "{err}");
        assert!(!err.contains(secret), "{err}");
    }

    #[tokio::test]
    async fn anthropic_529_then_200_succeeds() {
        let (port, mut bodies) = serve_sequence(vec![
            http_response("529 Overloaded", "application/json", "{\"type\":\"error\"}"),
            sse_text_reply("ok"),
        ])
        .await;
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                catalog("anthropic", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut text = String::new();
        while let Some(chunk) = rx.recv().await {
            text.push_str(&chunk.unwrap().delta);
        }
        assert_eq!(text, "ok");
        bodies.recv().await.unwrap();
        bodies.recv().await.unwrap();
    }

    #[tokio::test]
    async fn anthropic_gives_up_after_the_bounded_retries() {
        let overloaded =
            || http_response("529 Overloaded", "application/json", "{\"error\":\"busy\"}");
        let (port, _bodies) = serve_sequence(vec![overloaded(), overloaded(), overloaded()]).await;
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                catalog("anthropic", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let err = rx.recv().await.unwrap().unwrap_err().to_string();
        assert!(err.contains("529") && err.contains("busy"), "{err}");
    }

    #[tokio::test]
    async fn openai_503_then_200_succeeds() {
        let ok = http_response(
            "200 OK",
            "text/event-stream",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]\n\n",
        );
        let (port, _bodies) = serve_sequence(vec![
            http_response("503 Service Unavailable", "text/plain", "later"),
            ok,
        ])
        .await;
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                InferenceRequest {
                    model_preference: None,
                    messages: vec![msg("user", "hi")],
                    tools: vec![],
                    context_hint: None,
                },
                catalog("openai", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut text = String::new();
        while let Some(chunk) = rx.recv().await {
            text.push_str(&chunk.unwrap().delta);
        }
        assert_eq!(text, "hi");
    }

    // --- prompt caching (AR-2.11): rendered bodies, usage fixtures, downgrade ---

    use crate::cache::{CacheKey, CacheMode, CachePlan, CacheRetention, CacheTtl};

    fn entry_with(provider: &str, mode: CacheMode, retention: CacheRetention) -> ModelCatalogEntry {
        ModelCatalogEntry {
            cache_mode: mode,
            cache_retention: retention,
            ..catalog(provider, "http://127.0.0.1:1")
        }
    }

    fn plan_for(entry: &ModelCatalogEntry) -> CachePlan {
        CachePlan::for_entry(entry, Some(CacheKey::derive("owner", "digest", "thread")))
    }

    fn count_markers(v: &serde_json::Value) -> usize {
        v.to_string().matches("cache_control").count()
    }

    fn explicit_long() -> ModelCatalogEntry {
        entry_with(
            "anthropic",
            CacheMode::ExplicitBreakpoints,
            CacheRetention::Long,
        )
    }

    /// `two_turn_request` with the prompt split into a static and a per-run system message.
    fn split_request(per_run: &str) -> InferenceRequest {
        let mut request = two_turn_request();
        request.messages[0] = msg("system", "You are an agent.");
        request.messages.insert(1, msg("system", per_run));
        request
    }

    #[test]
    fn anthropic_body_sends_each_system_message_as_a_marked_block() {
        let entry = explicit_long();
        let body = build_anthropic_body(
            &split_request("\n\n## Pinned context\nA"),
            "m",
            &plan_for(&entry),
        );
        let system = body["system"].as_array().unwrap();
        assert_eq!(system.len(), 2);
        assert_eq!(system[0]["text"], "You are an agent.");
        assert_eq!(system[1]["text"], "\n\n## Pinned context\nA");
        let long = serde_json::json!({ "type": "ephemeral", "ttl": "1h" });
        assert_eq!(system[0]["cache_control"], long);
        assert_eq!(system[1]["cache_control"], long);
        assert_eq!(
            count_markers(&body),
            3,
            "two system marks and the moving one"
        );
        // More than two: each its own block, marks only on the first and the last.
        let mut three = split_request("B");
        three.messages.insert(2, msg("system", "C"));
        let body = build_anthropic_body(&three, "m", &plan_for(&entry));
        let system = body["system"].as_array().unwrap();
        assert_eq!(system.len(), 3);
        assert!(system[1].get("cache_control").is_none());
        // The downgrade retry carries none.
        let body = build_anthropic_body(&three, "m", &plan_for(&entry).downgraded());
        assert_eq!(count_markers(&body), 0);
        // No system message: the static mark stays on the last tool.
        let mut bare = two_turn_request();
        bare.messages.remove(0);
        let body = build_anthropic_body(&bare, "m", &plan_for(&entry));
        assert!(body.get("system").is_none());
        assert!(body["tools"].as_array().unwrap().last().unwrap()["cache_control"].is_object());
    }

    #[test]
    fn anthropic_body_never_carries_more_than_four_marks() {
        let entry = explicit_long();
        for n in 0..6 {
            let mut request = two_turn_request();
            for i in 0..n {
                request
                    .messages
                    .insert(1, msg("system", &format!("extra {i}")));
            }
            let body = build_anthropic_body(&request, "m", &plan_for(&entry));
            assert!(count_markers(&body) <= 4, "{n} extra system messages");
        }
    }

    #[test]
    fn two_people_send_the_same_static_block() {
        let entry = explicit_long();
        let ann = build_anthropic_body(
            &split_request("\n\n## Pinned context\nAnn"),
            "m",
            &plan_for(&entry),
        );
        let bob = build_anthropic_body(
            &split_request("\n\n## Pinned context\nBob"),
            "m",
            &plan_for(&entry),
        );
        assert_eq!(ann["system"][0].to_string(), bob["system"][0].to_string());
        assert_eq!(ann["tools"].to_string(), bob["tools"].to_string());
        assert_ne!(ann["system"][1], bob["system"][1]);
    }

    #[test]
    fn moving_mark_sits_before_the_recitation_note() {
        let entry = explicit_long();
        let mut request = two_turn_request();
        request
            .messages
            .push(vam_spec::compaction::recitation_note("1. read\n2. write"));
        request.context_hint = Some(vam_spec::v1::ContextHint {
            lane: vam_spec::v1::context_hint::Lane::Note as i32,
            ..Default::default()
        });
        let body = build_anthropic_body(&request, "m", &plan_for(&entry));
        let messages = body["messages"].as_array().unwrap();
        // "Continue." and the note merge into one user message: the mark is on "Continue.".
        let last = messages.last().unwrap()["content"].as_array().unwrap();
        let note = last.last().unwrap();
        assert!(note["text"].as_str().unwrap().contains("1. read"));
        assert!(
            note.get("cache_control").is_none(),
            "the note is after the mark"
        );
        let before = &last[last.len() - 2];
        assert_eq!(before["text"], "Continue.");
        assert_eq!(
            before["cache_control"],
            serde_json::json!({ "type": "ephemeral" })
        );
        assert_eq!(count_markers(&body), 2);
        // Without the note label the last block carries the mark, as before.
        request.context_hint = None;
        let body = build_anthropic_body(&request, "m", &plan_for(&entry));
        let last = body["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_array()
            .unwrap()
            .clone();
        assert!(last.last().unwrap()["cache_control"].is_object());
    }

    /// `request` with the memory note and a todo note at its end, on the note lane.
    fn with_two_notes(mut request: InferenceRequest) -> InferenceRequest {
        request.messages.push(msg("user", "Remembered: tables."));
        request
            .messages
            .push(vam_spec::compaction::recitation_note("1. read"));
        request.context_hint = Some(vam_spec::v1::ContextHint {
            lane: vam_spec::v1::context_hint::Lane::Note as i32,
            ..Default::default()
        });
        request
    }

    fn noted(trailing_notes: usize) -> WireOptions {
        WireOptions {
            trailing_notes,
            ..Default::default()
        }
    }

    /// The text (or the result) of each block that carries a mark, system blocks left out.
    fn marked_blocks(body: &serde_json::Value) -> Vec<String> {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["content"].as_array().unwrap())
            .filter(|b| b.get("cache_control").is_some())
            .map(|b| {
                b["text"]
                    .as_str()
                    .or(b["tool_use_id"].as_str())
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn the_moving_mark_sits_before_both_notes() {
        let plan = plan_for(&explicit_long());
        let body = |request: &InferenceRequest, notes: usize| {
            build_anthropic_body_with(request, "m", &plan, 0, &noted(notes))
        };
        let both = with_two_notes(two_turn_request());
        let marked = body(&both, 2);
        assert_eq!(marked_blocks(&marked), ["Continue."]);
        // Before the notes the bytes are those of the request without them.
        let last = |b: &serde_json::Value| {
            b["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_array()
                .unwrap()
                .clone()
        };
        let plain = last(&body(&two_turn_request(), 0));
        assert_eq!(last(&marked)[..plain.len()], plain[..]);
        assert_eq!(last(&marked).len(), plain.len() + 2);

        // One note, no lane.
        let mut one = two_turn_request();
        one.messages.push(msg("user", "Remembered: tables."));
        assert_eq!(marked_blocks(&body(&one, 1)), ["Continue."]);
        // A request that ends in tool results.
        let mut after_tools = two_turn_request();
        after_tools.messages.pop();
        let marked = body(&with_two_notes(after_tools), 2);
        assert_eq!(marked_blocks(&marked), ["toolu_2"]);
    }

    #[test]
    fn the_openrouter_mark_sits_before_both_notes() {
        let entry = openrouter_entry(CacheRetention::Short);
        let plan = plan_for(&entry);
        let body = build_openai_body_with(
            &with_two_notes(two_turn_request()),
            &entry,
            &plan,
            &noted(2),
        );
        let marked = marked_parts(&body);
        assert_eq!(marked.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 5]);
        // A plan note that stands alone, with no count, keeps the mark as before.
        let mut board = two_turn_request();
        board
            .messages
            .push(vam_spec::compaction::recitation_note("board"));
        let marked = marked_parts(&build_openai_body(&board, &entry, &plan));
        assert_eq!(marked.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 6]);
    }

    #[test]
    fn moving_mark_skips_thinking_blocks() {
        let messages = vec![serde_json::json!({
            "role": "assistant",
            "content": [
                { "type": "text", "text": "a" },
                { "type": "tool_use", "id": "t", "name": "x", "input": {} },
                { "type": "thinking", "thinking": "hm", "signature": "s" },
                { "type": "redacted_thinking", "data": "d" }
            ]
        })];
        assert_eq!(last_markable_since(&messages, (0, 0)), Some((0, 1)));
        assert!(!is_markable_block(
            &serde_json::json!({ "type": "thinking" })
        ));
        assert!(!is_markable_block(
            &serde_json::json!({ "type": "redacted_thinking" })
        ));
        let only = vec![serde_json::json!({
            "role": "assistant",
            "content": [{ "type": "thinking", "thinking": "hm" }]
        })];
        assert_eq!(last_markable_since(&only, (0, 0)), None);
    }

    #[test]
    fn openai_body_keeps_both_system_messages() {
        let entry = entry_with("openrouter", CacheMode::Implicit, CacheRetention::Short);
        let body = build_openai_body(&split_request("PER RUN"), &entry, &plan_for(&entry));
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "You are an agent.");
        assert_eq!(messages[1]["role"], "system");
        assert_eq!(messages[1]["content"], "PER RUN");
    }

    #[test]
    fn anthropic_explicit_plan_puts_a_long_static_and_a_short_moving_marker() {
        let entry = entry_with(
            "anthropic",
            CacheMode::ExplicitBreakpoints,
            CacheRetention::Long,
        );
        let body = build_anthropic_body(&two_turn_request(), "m", &plan_for(&entry));
        // Static: the last system block, 1 hour. Tools carry none (system covers them).
        assert_eq!(
            body["system"][0]["cache_control"],
            serde_json::json!({ "type": "ephemeral", "ttl": "1h" })
        );
        for tool in body["tools"].as_array().unwrap() {
            assert!(tool.get("cache_control").is_none());
        }
        // Moving: the last block of the last message, 5 minutes (no ttl field).
        let messages = body["messages"].as_array().unwrap();
        let last_blocks = messages.last().unwrap()["content"].as_array().unwrap();
        assert_eq!(
            last_blocks.last().unwrap()["cache_control"],
            serde_json::json!({ "type": "ephemeral" })
        );
        assert_eq!(count_markers(&body), 2);
        // TTL order: the API renders tools, system, then messages, so the 1h
        // marker (system) comes before the 5m one (messages). The only 1h
        // marker is in `system`; none is in `messages` or `tools`.
        assert!(body["messages"].to_string().find("\"ttl\"").is_none());
        assert!(body["tools"].to_string().find("\"ttl\"").is_none());
    }

    #[test]
    fn anthropic_short_retention_sends_no_ttl_and_no_system_marks_the_last_tool() {
        let entry = entry_with(
            "anthropic",
            CacheMode::ExplicitBreakpoints,
            CacheRetention::Short,
        );
        let mut request = two_turn_request();
        let body = build_anthropic_body(&request, "m", &plan_for(&entry));
        assert!(!body.to_string().contains("\"ttl\""));
        request.messages.remove(0);
        let body = build_anthropic_body(&request, "m", &plan_for(&entry));
        assert!(body.get("system").is_none());
        let tools = body["tools"].as_array().unwrap();
        assert!(tools[0].get("cache_control").is_none());
        assert_eq!(tools[1]["cache_control"]["type"], "ephemeral");
        assert_eq!(count_markers(&body), 2);
    }

    #[test]
    fn anthropic_implicit_adds_no_fields_and_the_guest_hint_changes_nothing() {
        let entry = entry_with("anthropic", CacheMode::Implicit, CacheRetention::Long);
        let body = build_anthropic_body(&two_turn_request(), "m", &plan_for(&entry));
        assert_eq!(count_markers(&body), 0);

        let explicit = entry_with(
            "anthropic",
            CacheMode::ExplicitBreakpoints,
            CacheRetention::Long,
        );
        let plain = two_turn_request();
        let mut hinted = two_turn_request();
        hinted.context_hint = Some(vam_spec::v1::ContextHint {
            lane: vam_spec::v1::context_hint::Lane::Summary as i32,
            keep_from_index: 2,
            keep_from_msg_sha256: "x".into(),
            reason: "tokens".into(),
        });
        assert_eq!(
            build_anthropic_body(&plain, "m", &plan_for(&explicit)),
            build_anthropic_body(&hinted, "m", &plan_for(&explicit))
        );
    }

    #[test]
    fn openai_prompt_key_sends_key_and_24h_only_where_the_entry_allows_it() {
        let request = two_turn_request();
        let short = entry_with("openai", CacheMode::PromptKey, CacheRetention::Short);
        let body = build_openai_body(&request, &short, &plan_for(&short));
        let key = CacheKey::derive("owner", "digest", "thread");
        assert_eq!(body["prompt_cache_key"], key.as_str());
        assert!(body.get("prompt_cache_retention").is_none());

        let long = entry_with("openai", CacheMode::PromptKey, CacheRetention::Long);
        let body = build_openai_body(&request, &long, &plan_for(&long));
        assert_eq!(body["prompt_cache_retention"], "24h");

        // No host key: no key field.
        let no_key = CachePlan::for_entry(&short, None);
        let body = build_openai_body(&request, &short, &no_key);
        assert!(body.get("prompt_cache_key").is_none());
        // Messages stay plain strings for OpenAI.
        assert!(body["messages"][0]["content"].is_string());
    }

    #[test]
    fn openai_compatible_implicit_adds_no_fields() {
        for provider in ["openai", "openrouter", "vercel", "ollama"] {
            let entry = entry_with(provider, CacheMode::Implicit, CacheRetention::Long);
            let body = build_openai_body(&two_turn_request(), &entry, &plan_for(&entry));
            let text = body.to_string();
            for field in [
                "cache_control",
                "prompt_cache",
                "providerOptions",
                "caching",
            ] {
                assert!(!text.contains(field), "{provider}: {field}");
            }
        }
    }

    #[test]
    fn vercel_gateway_auto_sets_provider_options() {
        let entry = entry_with("vercel", CacheMode::GatewayAuto, CacheRetention::Short);
        let body = build_openai_body(&two_turn_request(), &entry, &plan_for(&entry));
        assert_eq!(
            body["providerOptions"],
            serde_json::json!({ "gateway": { "caching": "auto" } })
        );
        assert!(body.get("prompt_cache_key").is_none());
        assert_eq!(count_markers(&body), 0);
    }

    fn openrouter_entry(retention: CacheRetention) -> ModelCatalogEntry {
        entry_with("openrouter", CacheMode::ExplicitBreakpoints, retention)
    }

    fn marked_parts(body: &serde_json::Value) -> Vec<(usize, serde_json::Value)> {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let part = m["content"].as_array()?.last()?;
                part.get("cache_control").map(|c| (i, c.clone()))
            })
            .collect()
    }

    #[test]
    fn openrouter_markers_when_the_last_message_is_a_tool_result() {
        // two_turn_request ends with a user message; make it end with tool results.
        let mut request = two_turn_request();
        request.messages.pop();
        let entry = openrouter_entry(CacheRetention::Short);
        let body = build_openai_body(&request, &entry, &plan_for(&entry));
        let marked = marked_parts(&body);
        // System message (0) and the assistant message with the tool calls (2);
        // the trailing tool results (3, 4) carry nothing.
        assert_eq!(marked.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(body["messages"][4]["role"], "tool");
        assert!(body["messages"][4]["content"].is_string());
        assert_eq!(body["messages"][2]["content"][0]["text"], "Checking.");
        assert_eq!(
            body["messages"][2]["tool_calls"].as_array().unwrap().len(),
            2
        );
        // No top-level directive: routing stays open.
        assert!(body.get("cache_control").is_none());
        assert!(marked
            .iter()
            .all(|(_, c)| c == &serde_json::json!({ "type": "ephemeral" })));
    }

    #[test]
    fn openrouter_markers_when_the_last_message_is_not_a_tool_result() {
        let entry = openrouter_entry(CacheRetention::Short);
        let body = build_openai_body(&two_turn_request(), &entry, &plan_for(&entry));
        let marked = marked_parts(&body);
        // System (0) and the last user message (5).
        assert_eq!(marked.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 5]);
        assert!(count_markers(&body) <= 4);
    }

    #[test]
    fn openrouter_long_retention_marks_the_static_part_with_a_1h_ttl() {
        let entry = openrouter_entry(CacheRetention::Long);
        let body = build_openai_body(&two_turn_request(), &entry, &plan_for(&entry));
        let marked = marked_parts(&body);
        assert_eq!(marked[0].1["ttl"], "1h");
        assert!(marked[1].1.get("ttl").is_none());
    }

    #[test]
    fn openrouter_skips_an_assistant_message_with_no_text() {
        let mut request = two_turn_request();
        request.messages.pop();
        request.messages[2].content = String::new();
        let entry = openrouter_entry(CacheRetention::Short);
        let body = build_openai_body(&request, &entry, &plan_for(&entry));
        // The assistant message has no text part to mark: the user message before it is.
        assert_eq!(
            marked_parts(&body)
                .iter()
                .map(|(i, _)| *i)
                .collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn explicit_mode_changes_nothing_on_a_plain_openai_endpoint() {
        let entry = entry_with(
            "openai",
            CacheMode::ExplicitBreakpoints,
            CacheRetention::Short,
        );
        let body = build_openai_body(&two_turn_request(), &entry, &plan_for(&entry));
        assert_eq!(count_markers(&body), 0);
    }

    #[test]
    fn plan_ttls_follow_the_entry() {
        let long = entry_with(
            "anthropic",
            CacheMode::ExplicitBreakpoints,
            CacheRetention::Long,
        );
        let plan = plan_for(&long);
        assert_eq!(
            (plan.static_ttl, plan.moving_ttl),
            (CacheTtl::Long, CacheTtl::Short)
        );
    }

    // Usage fixtures: SSE as each provider returns it.

    async fn openai_usage_from(sse: &str) -> TokenUsage {
        let reply = http_response("200 OK", "text/event-stream", sse);
        let (port, _bodies) = serve_sequence(vec![reply]).await;
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                catalog("openai", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut usage = None;
        while let Some(chunk) = rx.recv().await {
            if let Some(u) = chunk.unwrap().usage {
                usage = Some(u);
            }
        }
        usage.expect("usage")
    }

    fn openai_sse(usage: &str) -> String {
        format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"hi\"}}}}]}}\n\n\
data: {{\"choices\":[],\"usage\":{usage}}}\n\n\
data: [DONE]\n\n"
        )
    }

    #[tokio::test]
    async fn openai_usage_reports_cached_tokens() {
        let usage = openai_usage_from(&openai_sse(
            r#"{"prompt_tokens":2006,"completion_tokens":300,"total_tokens":2306,"prompt_tokens_details":{"cached_tokens":1920}}"#,
        ))
        .await;
        assert_eq!(usage.prompt_tokens, 2006);
        assert_eq!(usage.cached_tokens, 1920);
        assert_eq!(usage.cache_creation_tokens, 0);
        assert!(!usage.cached_tokens_unknown);
    }

    #[tokio::test]
    async fn openai_format_gateway_with_a_cache_write_field() {
        let usage = openai_usage_from(&openai_sse(
            r#"{"prompt_tokens":3000,"completion_tokens":10,"prompt_tokens_details":{"cached_tokens":1000,"cache_write_tokens":500}}"#,
        ))
        .await;
        assert_eq!(
            (usage.cached_tokens, usage.cache_creation_tokens),
            (1000, 500)
        );
        assert!(!usage.cached_tokens_unknown);
    }

    #[tokio::test]
    async fn a_gateway_reporting_cached_zero_is_zero_not_unknown() {
        let usage = openai_usage_from(&openai_sse(
            r#"{"prompt_tokens":100,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":0}}"#,
        ))
        .await;
        assert_eq!(usage.cached_tokens, 0);
        assert!(!usage.cached_tokens_unknown);
    }

    #[tokio::test]
    async fn absent_or_null_prompt_tokens_details_is_unknown() {
        for usage in [
            r#"{"prompt_tokens":100,"completion_tokens":5}"#,
            r#"{"prompt_tokens":100,"completion_tokens":5,"prompt_tokens_details":null}"#,
        ] {
            let parsed = openai_usage_from(&openai_sse(usage)).await;
            assert_eq!(parsed.cached_tokens, 0);
            assert!(parsed.cached_tokens_unknown, "{usage}");
        }
    }

    #[test]
    fn parse_sse_line_shares_the_usage_parser() {
        let p = OpenAiProvider::new();
        let line = "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":50,\"completion_tokens\":2,\"prompt_tokens_details\":{\"cached_tokens\":40}}}";
        let chunk = p.parse_sse_line(line).unwrap().unwrap();
        let usage = chunk.usage.unwrap();
        assert_eq!((usage.prompt_tokens, usage.cached_tokens), (50, 40));
        assert!(!usage.cached_tokens_unknown);
    }

    #[tokio::test]
    async fn anthropic_usage_splits_the_one_hour_write() {
        let sse = "event: message_start\n\
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":100,\"cache_creation_input_tokens\":30,\"cache_creation\":{\"ephemeral_5m_input_tokens\":10,\"ephemeral_1h_input_tokens\":20},\"output_tokens\":1}}}\n\n\
event: message_delta\n\
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":7}}\n\n\
event: message_stop\n\
data: {\"type\":\"message_stop\"}\n\n";
        let reply = http_response("200 OK", "text/event-stream", sse);
        let (port, _bodies) = serve_sequence(vec![reply]).await;
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                catalog("anthropic", &format!("http://127.0.0.1:{port}")),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut usage = None;
        while let Some(chunk) = rx.recv().await {
            if let Some(u) = chunk.unwrap().usage {
                usage = Some(u);
            }
        }
        let usage = usage.unwrap();
        assert_eq!(usage.prompt_tokens, 140);
        assert_eq!(usage.cached_tokens, 100);
        assert_eq!(usage.cache_creation_tokens, 30);
        assert_eq!(usage.cache_creation_long_tokens, 20);
        assert!(!usage.cached_tokens_unknown);
    }

    #[tokio::test]
    async fn a_cache_related_400_is_retried_once_without_cache_fields() {
        let mut entry = entry_with("openai", CacheMode::PromptKey, CacheRetention::Long);
        entry.model_name = "downgrade-test-model".to_string();
        let first = http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"Unrecognized request argument: prompt_cache_retention"}}"#,
        );
        let second = http_response(
            "200 OK",
            "text/event-stream",
            &openai_sse(r#"{"prompt_tokens":5,"completion_tokens":1}"#),
        );
        let (port, mut bodies) = serve_sequence(vec![first, second]).await;
        entry.endpoint = format!("http://127.0.0.1:{port}");
        let plan = plan_for(&entry);
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
            )
            .await
            .unwrap();
        let mut got_usage = false;
        while let Some(chunk) = rx.recv().await {
            got_usage |= chunk.unwrap().usage.is_some();
        }
        assert!(got_usage);
        let first_body: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        let second_body: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(first_body.get("prompt_cache_key").is_some());
        assert!(second_body.get("prompt_cache_key").is_none());
        assert!(second_body.get("prompt_cache_retention").is_none());
        assert!(crate::cache::is_downgraded(
            "openai",
            "downgrade-test-model"
        ));
    }

    #[tokio::test]
    async fn an_unrelated_400_is_not_retried() {
        let mut entry = entry_with("openai", CacheMode::PromptKey, CacheRetention::Short);
        entry.model_name = "no-downgrade-test-model".to_string();
        let only = http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":"invalid model"}"#,
        );
        let (port, _bodies) = serve_sequence(vec![only]).await;
        entry.endpoint = format!("http://127.0.0.1:{port}");
        let plan = plan_for(&entry);
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
            )
            .await
            .unwrap();
        let first = rx.recv().await.unwrap();
        assert!(matches!(
            first,
            Err(VamInferenceError::ProviderError { .. })
        ));
        assert!(!crate::cache::is_downgraded(
            "openai",
            "no-downgrade-test-model"
        ));
    }

    fn sse_ok() -> String {
        http_response(
            "200 OK",
            "text/event-stream",
            &openai_sse(r#"{"prompt_tokens":5,"completion_tokens":1}"#),
        )
    }

    fn cache_400() -> String {
        http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"Unrecognized request argument: prompt_cache_retention"}}"#,
        )
    }

    async fn drain(
        rx: &mut mpsc::Receiver<Result<InferenceResponseChunk, VamInferenceError>>,
    ) -> bool {
        let mut ok = true;
        while let Some(chunk) = rx.recv().await {
            ok &= chunk.is_ok();
        }
        ok
    }

    #[tokio::test]
    async fn downgrade_is_remembered_only_after_the_cache_free_retry_succeeds_openai() {
        let mut entry = entry_with("openai", CacheMode::PromptKey, CacheRetention::Long);
        entry.model_name = "downgrade-ok-openai".to_string();
        let (port, mut bodies) = serve_sequence(vec![cache_400(), sse_ok()]).await;
        entry.endpoint = format!("http://127.0.0.1:{port}");
        let plan = plan_for(&entry);
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
            )
            .await
            .unwrap();
        assert!(drain(&mut rx).await);
        let _first = bodies.recv().await.unwrap();
        let second: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(second.get("prompt_cache_key").is_none());
        assert!(crate::cache::is_downgraded("openai", "downgrade-ok-openai"));
    }

    #[tokio::test]
    async fn a_failed_cache_free_retry_remembers_nothing_openai() {
        let mut entry = entry_with("openai", CacheMode::PromptKey, CacheRetention::Long);
        entry.model_name = "downgrade-fail-openai".to_string();
        let other = http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":"quota"}"#,
        );
        let (port, _bodies) = serve_sequence(vec![cache_400(), other]).await;
        entry.endpoint = format!("http://127.0.0.1:{port}");
        let plan = plan_for(&entry);
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
            )
            .await
            .unwrap();
        let first = rx.recv().await.unwrap();
        assert!(matches!(
            first,
            Err(VamInferenceError::ProviderError { .. })
        ));
        assert!(!crate::cache::is_downgraded(
            "openai",
            "downgrade-fail-openai"
        ));
    }

    fn anthropic_ok() -> String {
        http_response(
            "200 OK",
            "text/event-stream",
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        )
    }

    fn anthropic_cache_400() -> String {
        http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"cache_control.ttl: invalid"}}"#,
        )
    }

    #[tokio::test]
    async fn downgrade_is_remembered_only_after_the_cache_free_retry_succeeds_anthropic() {
        let mut entry = entry_with(
            "anthropic",
            CacheMode::ExplicitBreakpoints,
            CacheRetention::Long,
        );
        entry.model_name = "downgrade-ok-anthropic".to_string();
        let (port, mut bodies) = serve_sequence(vec![anthropic_cache_400(), anthropic_ok()]).await;
        entry.endpoint = format!("http://127.0.0.1:{port}");
        let plan = plan_for(&entry);
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
            )
            .await
            .unwrap();
        assert!(drain(&mut rx).await);
        let first: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        let second: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(count_markers(&first) > 0);
        assert_eq!(count_markers(&second), 0);
        assert!(crate::cache::is_downgraded(
            "anthropic",
            "downgrade-ok-anthropic"
        ));
    }

    #[tokio::test]
    async fn a_failed_cache_free_retry_remembers_nothing_anthropic() {
        let mut entry = entry_with(
            "anthropic",
            CacheMode::ExplicitBreakpoints,
            CacheRetention::Long,
        );
        entry.model_name = "downgrade-fail-anthropic".to_string();
        let other = http_response("400 Bad Request", "application/json", r#"{"error":"bad"}"#);
        let (port, _bodies) = serve_sequence(vec![anthropic_cache_400(), other]).await;
        entry.endpoint = format!("http://127.0.0.1:{port}");
        let plan = plan_for(&entry);
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
            )
            .await
            .unwrap();
        let first = rx.recv().await.unwrap();
        assert!(matches!(
            first,
            Err(VamInferenceError::ProviderError { .. })
        ));
        assert!(!crate::cache::is_downgraded(
            "anthropic",
            "downgrade-fail-anthropic"
        ));
    }

    #[tokio::test]
    async fn the_next_request_after_a_remembered_downgrade_sends_no_cache_fields() {
        let mut entry = entry_with("openai", CacheMode::PromptKey, CacheRetention::Long);
        entry.model_name = "downgrade-next-request".to_string();
        crate::cache::note_downgrade("openai", &entry.model_name, "test");
        // The broker builds the plan this way for every request.
        let plan = if crate::cache::is_downgraded(&entry.provider, &entry.model_name) {
            CachePlan::implicit()
        } else {
            plan_for(&entry)
        };
        let (port, mut bodies) = serve_sequence(vec![sse_ok()]).await;
        entry.endpoint = format!("http://127.0.0.1:{port}");
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
            )
            .await
            .unwrap();
        assert!(drain(&mut rx).await);
        let body: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(body.get("prompt_cache_key").is_none());
        assert!(body.get("prompt_cache_retention").is_none());
    }

    // ---- reasoning and harness options (H-1.4, H-1.5) ----

    fn reasoning_entry(endpoint: &str, field: &str) -> ModelCatalogEntry {
        ModelCatalogEntry {
            adapter: Some(crate::catalog::AdapterSpec {
                reasoning_field: field.to_string(),
                thinking: "strip".to_string(),
                thinking_off: r#"{"enable_thinking":false}"#.to_string(),
                tool_choice: true,
                effort_field: "reasoning_effort".to_string(),
            }),
            ..catalog("vercel", endpoint)
        }
    }

    #[test]
    fn sse_line_reads_either_reasoning_field_into_the_host_only_chunk() {
        let p = OpenAiProvider::new();
        for field in ["reasoning_content", "reasoning"] {
            let line = format!(r#"data: {{"choices":[{{"delta":{{"{field}":"weigh it"}}}}]}}"#);
            let chunk = p.parse_sse_line(&line).unwrap().unwrap();
            assert_eq!(chunk.reasoning, "weigh it", "{field}");
            assert!(chunk.delta.is_empty() && chunk.tool_calls.is_empty());
        }
        // Both on one delta are counted once.
        let both = r#"data: {"choices":[{"delta":{"reasoning_content":"a","reasoning":"a"}}]}"#;
        assert_eq!(p.parse_sse_line(both).unwrap().unwrap().reasoning, "a");
        // A plain text delta carries no reasoning.
        let text = r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#;
        let chunk = p.parse_sse_line(text).unwrap().unwrap();
        assert_eq!((chunk.delta.as_str(), chunk.reasoning.as_str()), ("hi", ""));
    }

    #[tokio::test]
    async fn the_stream_loop_keeps_reasoning_apart_from_text_and_tool_calls() {
        for field in ["reasoning_content", "reasoning"] {
            let sse = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"{field}\":\"think \"}}}}]}}\n\n\
data: {{\"choices\":[{{\"delta\":{{\"{field}\":\"hard\"}}}}]}}\n\n\
data: {{\"choices\":[{{\"delta\":{{\"content\":\"ok\"}}}}]}}\n\n\
data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"c1\",\"function\":{{\"name\":\"read_file\",\"arguments\":\"{{}}\"}}}}]}}}}]}}\n\n\
data: [DONE]\n\n"
            );
            let (port, _bodies) =
                serve_sequence(vec![http_response("200 OK", "text/event-stream", &sse)]).await;
            let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
            let mut rx = provider
                .infer(
                    two_turn_request(),
                    reasoning_entry(&format!("http://127.0.0.1:{port}"), field),
                    Some(SecretString::new("key".to_string())),
                    &CachePlan::implicit(),
                )
                .await
                .unwrap();
            let (mut reasoning, mut text, mut calls) = (String::new(), String::new(), 0);
            while let Some(chunk) = rx.recv().await {
                let chunk = chunk.unwrap();
                reasoning.push_str(&chunk.reasoning);
                text.push_str(&chunk.delta);
                calls += chunk.tool_calls.len();
            }
            assert_eq!(
                (reasoning.as_str(), text.as_str(), calls),
                ("think hard", "ok", 1),
                "{field}"
            );
        }
    }

    fn wire_for(adapter: &vam_spec::harness::Adapter, entry: &ModelCatalogEntry) -> WireOptions {
        WireOptions {
            plan: crate::wire::plan_wire(entry, adapter, true),
            ..Default::default()
        }
    }

    #[test]
    fn default_wire_options_leave_the_body_byte_identical() {
        for entry in [
            catalog("openai", "http://x"),
            reasoning_entry("http://x", "reasoning_content"),
        ] {
            let plain = build_openai_body(&two_turn_request(), &entry, &CachePlan::implicit());
            let wired = build_openai_body_with(
                &two_turn_request(),
                &entry,
                &CachePlan::implicit(),
                &wire_for(&vam_spec::harness::Adapter::default(), &entry),
            );
            assert_eq!(plain.to_string(), wired.to_string());
        }
    }

    #[test]
    fn tool_choice_and_effort_are_sent_only_when_asked_and_supported() {
        let adapter = vam_spec::harness::Adapter {
            tool_choice: "required".into(),
            effort: "high".into(),
            ..Default::default()
        };
        let entry = reasoning_entry("http://x", "reasoning_content");
        let body = build_openai_body_with(
            &two_turn_request(),
            &entry,
            &CachePlan::implicit(),
            &wire_for(&adapter, &entry),
        );
        assert_eq!(body["tool_choice"], "required");
        assert_eq!(body["reasoning_effort"], "high");
        // Unsupported: neither is sent.
        let plain = catalog("openai", "http://x");
        let body = build_openai_body_with(
            &two_turn_request(),
            &plain,
            &CachePlan::implicit(),
            &wire_for(&adapter, &plain),
        );
        assert!(body.get("tool_choice").is_none() && body.get("reasoning_effort").is_none());
    }

    #[test]
    fn off_merges_the_entry_fragment_and_keep_reattaches_reasoning() {
        let entry = reasoning_entry("http://x", "reasoning_content");
        let mut adapter = vam_spec::harness::Adapter {
            thinking: "off".into(),
            ..Default::default()
        };
        let body = build_openai_body_with(
            &two_turn_request(),
            &entry,
            &CachePlan::implicit(),
            &wire_for(&adapter, &entry),
        );
        assert_eq!(body["enable_thinking"], false);

        adapter.thinking = "keep".into();
        let request = two_turn_request();
        let idx = request
            .messages
            .iter()
            .position(|m| m.role == "assistant")
            .unwrap();
        let mut wire = wire_for(&adapter, &entry);
        wire.reattach = vec![(idx, "earlier thoughts".to_string())];
        let body = build_openai_body_with(&request, &entry, &CachePlan::implicit(), &wire);
        assert_eq!(
            body["messages"][idx]["reasoning_content"],
            "earlier thoughts"
        );
        // Only that message carries it.
        assert_eq!(body.to_string().matches("earlier thoughts").count(), 1);
        // drop and strip never re-attach, even when handed text.
        for mode in ["drop", "strip"] {
            adapter.thinking = mode.into();
            let mut wire = wire_for(&adapter, &entry);
            wire.reattach = vec![(idx, "earlier thoughts".to_string())];
            let body = build_openai_body_with(&request, &entry, &CachePlan::implicit(), &wire);
            assert!(!body.to_string().contains("earlier thoughts"), "{mode}");
        }
    }

    // ---- HB3: Claude keeps its thinking ----

    fn ev(event: &str, data: serde_json::Value) -> (String, String) {
        (event.to_string(), data.to_string())
    }

    /// Feeds recorded events to the stream state; returns the guest chunks and the capture.
    fn run_stream(
        events: Vec<(String, String)>,
    ) -> (Vec<InferenceResponseChunk>, crate::wire::ReplyCapture) {
        let mut state = AnthropicStreamState::default();
        let mut chunks = Vec::new();
        for (event, data) in events {
            for res in state.handle(&event, &data) {
                chunks.push(res.unwrap());
            }
        }
        chunks.extend(state.finish());
        let capture = state.capture(false);
        (chunks, capture)
    }

    fn start(index: u64, block: serde_json::Value) -> (String, String) {
        ev(
            "content_block_start",
            serde_json::json!({"type":"content_block_start","index":index,"content_block":block}),
        )
    }
    fn delta(index: u64, d: serde_json::Value) -> (String, String) {
        ev(
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":index,"delta":d}),
        )
    }
    fn stop(index: u64) -> (String, String) {
        ev(
            "content_block_stop",
            serde_json::json!({"type":"content_block_stop","index":index}),
        )
    }
    fn thinking_events(index: u64, text: &str, sig: &str) -> Vec<(String, String)> {
        vec![
            start(
                index,
                serde_json::json!({"type":"thinking","thinking":"","signature":""}),
            ),
            delta(
                index,
                serde_json::json!({"type":"thinking_delta","thinking":text}),
            ),
            delta(
                index,
                serde_json::json!({"type":"signature_delta","signature":sig}),
            ),
            stop(index),
        ]
    }
    fn tool_events(index: u64, id: &str, name: &str, args: &str) -> Vec<(String, String)> {
        vec![
            start(
                index,
                serde_json::json!({"type":"tool_use","id":id,"name":name,"input":{}}),
            ),
            delta(
                index,
                serde_json::json!({"type":"input_json_delta","partial_json":args}),
            ),
            stop(index),
        ]
    }
    fn text_events(index: u64, text: &str) -> Vec<(String, String)> {
        vec![
            start(index, serde_json::json!({"type":"text","text":""})),
            delta(index, serde_json::json!({"type":"text_delta","text":text})),
            stop(index),
        ]
    }

    #[test]
    fn anthropic_stream_keeps_thinking_blocks_in_order() {
        let mut events = thinking_events(0, "think-marker-1", "sig-1");
        events.extend(text_events(1, "Checking."));
        events.extend(tool_events(2, "toolu_1", "read_file", r#"{"path":"a"}"#));
        let (chunks, capture) = run_stream(events);
        let kinds: Vec<_> = capture
            .blocks
            .iter()
            .map(|b| b["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["thinking", "text", "tool_use"]);
        assert_eq!(capture.blocks[0]["thinking"], "think-marker-1");
        assert_eq!(capture.blocks[0]["signature"], "sig-1");
        assert_eq!(capture.blocks[2]["input"]["path"], "a");
        // The guest chunks carry text and the call, never thinking.
        assert!(chunks.iter().all(|c| c.reasoning.is_empty()));
        assert!(!format!("{chunks:?}").contains("think-marker-1"));
        assert!(!format!("{chunks:?}").contains("sig-1"));
        assert_eq!(
            chunks.iter().map(|c| c.delta.as_str()).collect::<String>(),
            "Checking."
        );
        assert_eq!(chunks.iter().flat_map(|c| &c.tool_calls).count(), 1);
    }

    #[test]
    fn thinking_between_tool_calls_keeps_its_place() {
        let mut events = thinking_events(0, "first", "sig-a");
        events.extend(tool_events(1, "toolu_1", "one", "{}"));
        events.extend(thinking_events(2, "second", "sig-b"));
        events.extend(tool_events(3, "toolu_2", "two", "{}"));
        events.push(start(4, serde_json::json!({"type":"future_block","x":1})));
        let (_, capture) = run_stream(events);
        let kinds: Vec<_> = capture
            .blocks
            .iter()
            .map(|b| b["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["thinking", "tool_use", "thinking", "tool_use"]);
        assert_eq!(capture.blocks[2]["signature"], "sig-b");
    }

    #[test]
    fn redacted_thinking_is_kept_verbatim() {
        let mut events = vec![
            start(
                0,
                serde_json::json!({"type":"redacted_thinking","data":"opaque+/=="}),
            ),
            stop(0),
        ];
        events.extend(text_events(1, "ok"));
        let (_, capture) = run_stream(events);
        assert_eq!(
            capture.blocks[0],
            serde_json::json!({"type":"redacted_thinking","data":"opaque+/=="})
        );
    }

    #[test]
    fn input_transformations_count_only_thinking_dropped() {
        let (_, capture) = run_stream(vec![ev(
            "message_delta",
            serde_json::json!({"type":"message_delta","usage":{"output_tokens":3},
                "input_transformations":[
                    {"type":"thinking_dropped","reason":"prefix_binding_mismatch"},
                    {"type":"something_new"},
                    {"type":"thinking_dropped","reason":"prefix_binding_mismatch"}]}),
        )]);
        assert_eq!(capture.dropped, 2);
        let (_, none) = run_stream(vec![ev(
            "message_delta",
            serde_json::json!({"type":"message_delta","usage":{"output_tokens":3}}),
        )]);
        assert_eq!(none.dropped, 0);
    }

    fn claude_wire(replay: Vec<(usize, Vec<serde_json::Value>)>) -> WireOptions {
        WireOptions {
            plan: crate::wire::WirePlan {
                claude: true,
                thinking: crate::wire::ThinkingMode::Keep,
                ..Default::default()
            },
            replay,
            ..Default::default()
        }
    }

    #[test]
    fn stored_reply_is_sent_verbatim_instead_of_rebuilt() {
        let stored = vec![
            serde_json::json!({"type":"thinking","thinking":"","signature":"sig-marker-1"}),
            serde_json::json!({"type":"redacted_thinking","data":"zzz"}),
            serde_json::json!({"type":"text","text":"Checking."}),
            serde_json::json!({"type":"tool_use","id":"toolu_1","name":"echo_ping","input":{"a":1}}),
        ];
        let request = two_turn_request();
        let plan = plan_for(&explicit_long());
        let body = build_anthropic_body_with(
            &request,
            "claude-sonnet-5-5",
            &plan,
            0,
            &claude_wire(vec![(2, stored.clone())]),
        );
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs[1]["content"], serde_json::json!(stored));
        // No mark on a thinking or redacted block; the moving mark is on a markable block.
        for m in msgs {
            for b in m["content"].as_array().unwrap() {
                if matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking")) {
                    assert!(b.get("cache_control").is_none());
                }
            }
        }
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert_eq!(
            body["thinking"]["block_binding"]["prefix_mismatch_behavior"],
            "drop_block"
        );
        assert!(body.get("output_config").is_none());
    }

    #[test]
    fn reply_without_thinking_replays_like_todays_rebuild() {
        let mut events = text_events(0, "Checking.");
        events.extend(tool_events(1, "toolu_1", "echo_ping", r#"{"a":1}"#));
        events.extend(tool_events(2, "toolu_2", "read_file", "not json"));
        let (_, capture) = run_stream(events);
        let request = two_turn_request();
        let plan = plan_for(&explicit_long());
        let rebuilt = build_anthropic_body_with(&request, "m", &plan, 0, &WireOptions::default());
        let mut wire = claude_wire(vec![(2, capture.blocks)]);
        wire.plan.claude = true;
        let replayed = build_anthropic_body_with(&request, "m", &plan, 0, &wire);
        assert_eq!(rebuilt["messages"], replayed["messages"]);
        assert_eq!(rebuilt["system"], replayed["system"]);
    }

    #[test]
    fn fallback_sends_stored_blocks_unchanged() {
        let stored = vec![
            serde_json::json!({"type":"thinking","thinking":"","signature":"sig-from-model-a"}),
            serde_json::json!({"type":"text","text":"Checking."}),
        ];
        let request = two_turn_request();
        let body = build_anthropic_body_with(
            &request,
            "another-model",
            &CachePlan::implicit(),
            0,
            &claude_wire(vec![(2, stored.clone())]),
        );
        assert_eq!(body["model"], "another-model");
        assert_eq!(body["messages"][1]["content"], serde_json::json!(stored));
    }

    #[test]
    fn claude_effort_goes_in_output_config() {
        let mut wire = claude_wire(vec![]);
        wire.plan.claude_effort = Some("high".into());
        let body =
            build_anthropic_body_with(&two_turn_request(), "m", &CachePlan::implicit(), 0, &wire);
        assert_eq!(body["output_config"], serde_json::json!({"effort":"high"}));
    }

    /// Serves canned responses and returns each request's head and body.
    async fn serve_raw(
        responses: Vec<String>,
    ) -> (u16, tokio::sync::mpsc::UnboundedReceiver<(String, Vec<u8>)>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            for response in responses {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = socket.read(&mut tmp).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        let (n, v) = l.split_once(':')?;
                        n.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())?
                    })
                    .unwrap_or(0usize);
                while buf.len() < header_end + len {
                    let n = socket.read(&mut tmp).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let _ = tx.send((head, buf[header_end..].to_vec()));
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (port, rx)
    }

    fn thinking_reply() -> String {
        let mut body = String::from(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        );
        let mut events = thinking_events(0, "", "sig-wire");
        events.extend(tool_events(1, "toolu_9", "read_file", "{}"));
        for (e, d) in events {
            body.push_str(&format!("event: {e}\ndata: {d}\n\n"));
        }
        body.push_str("event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":3},\"input_transformations\":[{\"type\":\"thinking_dropped\"}]}\n\n");
        http_response("200 OK", "text/event-stream", &body)
    }

    fn claude_entry(model: &str, port: u16) -> ModelCatalogEntry {
        let mut entry = entry_with("anthropic", CacheMode::Implicit, CacheRetention::Short);
        entry.model_name = model.to_string();
        entry.endpoint = format!("http://127.0.0.1:{port}");
        entry
    }

    #[tokio::test]
    async fn binding_field_and_header_go_together() {
        let (port, mut reqs) = serve_raw(vec![thinking_reply(), thinking_reply()]).await;
        let entry = claude_entry("binding-together", port);
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        for claude in [true, false] {
            let wire = if claude {
                claude_wire(vec![])
            } else {
                WireOptions::default()
            };
            let mut rx = provider
                .infer_with(
                    two_turn_request(),
                    entry.clone(),
                    Some(SecretString::new("key".to_string())),
                    &CachePlan::implicit(),
                    &wire,
                )
                .await
                .unwrap();
            assert!(drain(&mut rx).await);
            let (head, body) = reqs.recv().await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let header = head
                .to_ascii_lowercase()
                .contains("anthropic-beta: thinking-binding-controls-2026-08-01");
            assert_eq!(header, claude);
            assert_eq!(body.get("thinking").is_some(), claude);
        }
    }

    #[tokio::test]
    async fn anthropic_provider_fills_the_host_slot_through_infer_with() {
        let (port, _reqs) = serve_raw(vec![thinking_reply()]).await;
        let entry = claude_entry("slot-fill", port);
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let wire = claude_wire(vec![]);
        let mut rx = provider
            .infer_with(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
                &wire,
            )
            .await
            .unwrap();
        let mut chunks = Vec::new();
        while let Some(c) = rx.recv().await {
            chunks.push(c.unwrap());
        }
        let capture = wire.slot.take().expect("slot filled");
        assert_eq!(capture.blocks[0]["signature"], "sig-wire");
        assert_eq!(capture.blocks[1]["type"], "tool_use");
        assert_eq!(capture.dropped, 1);
        assert!(!capture.downgraded);
        // The guest side never carries the signature.
        assert!(!format!("{chunks:?}").contains("sig-wire"));
    }

    fn binding_400() -> String {
        http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"thinking.block_binding: unknown beta"}}"#,
        )
    }

    #[tokio::test]
    async fn the_retry_without_thinking_keeps_the_mark_before_the_notes() {
        let (port, mut reqs) = serve_raw(vec![binding_400(), anthropic_ok()]).await;
        let mut entry = claude_entry("binding-notes", port);
        entry.cache_mode = CacheMode::ExplicitBreakpoints;
        let plan = plan_for(&entry);
        let wire = WireOptions {
            trailing_notes: 2,
            ..claude_wire(vec![])
        };
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer_with(
                with_two_notes(two_turn_request()),
                entry,
                Some(SecretString::new("key".to_string())),
                &plan,
                &wire,
            )
            .await
            .unwrap();
        assert!(drain(&mut rx).await);
        reqs.recv().await.unwrap();
        let (_, retry) = reqs.recv().await.unwrap();
        let retry: serde_json::Value = serde_json::from_slice(&retry).unwrap();
        assert!(retry.get("thinking").is_none());
        assert_eq!(marked_blocks(&retry), ["Continue."]);
    }

    #[tokio::test]
    async fn binding_rejection_retries_once_without_it() {
        let (port, mut reqs) = serve_raw(vec![binding_400(), anthropic_ok()]).await;
        let entry = claude_entry("binding-rejected", port);
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let wire = claude_wire(vec![(
            2,
            vec![serde_json::json!({"type":"thinking","thinking":"","signature":"s"})],
        )]);
        let mut rx = provider
            .infer_with(
                two_turn_request(),
                entry,
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
                &wire,
            )
            .await
            .unwrap();
        assert!(drain(&mut rx).await);
        let (h1, b1) = reqs.recv().await.unwrap();
        let (h2, b2) = reqs.recv().await.unwrap();
        let (b1, b2): (serde_json::Value, serde_json::Value) = (
            serde_json::from_slice(&b1).unwrap(),
            serde_json::from_slice(&b2).unwrap(),
        );
        assert!(h1.to_ascii_lowercase().contains("anthropic-beta"));
        assert!(!h2.to_ascii_lowercase().contains("anthropic-beta"));
        assert!(b1.get("thinking").is_some() && b2.get("thinking").is_none());
        assert!(!b2.to_string().contains("\"signature\""));
        assert!(wire.slot.take().expect("slot").downgraded);
    }

    #[tokio::test]
    async fn binding_rejection_is_remembered_per_model() {
        let (port, _reqs) = serve_raw(vec![binding_400(), anthropic_ok()]).await;
        let entry = claude_entry("binding-remembered", port);
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let wire = claude_wire(vec![]);
        let mut rx = provider
            .infer_with(
                two_turn_request(),
                entry.clone(),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
                &wire,
            )
            .await
            .unwrap();
        assert!(drain(&mut rx).await);
        assert!(crate::wire::is_binding_downgraded(
            "anthropic",
            "binding-remembered"
        ));
        assert!(!crate::wire::is_binding_downgraded(
            "anthropic",
            "some-other-model"
        ));
        // The next plan for that model sends and stores nothing.
        let adapter = vam_spec::harness::Adapter::default();
        assert!(!crate::wire::plan_wire(&entry, &adapter, true).claude);
        let other = ModelCatalogEntry {
            model_name: "some-other-model".into(),
            ..entry
        };
        assert!(crate::wire::plan_wire(&other, &adapter, true).claude);
    }

    // ---- deferred tools (tool search TS2) ----

    fn deferred_tool(name: &str) -> ToolSpec {
        ToolSpec {
            deferred: true,
            ..named_tool(name)
        }
    }

    fn find_tools_call(id: &str) -> vam_spec::v1::ChatMessage {
        let mut call = msg("assistant", "");
        call.tool_calls = vec![ToolCall {
            id: id.to_string(),
            name: "find_tools".to_string(),
            arguments: r#"{"query":"invoice"}"#.to_string(),
        }];
        call
    }

    fn loaded_result(id: &str, text: &str, refs: &[&str]) -> vam_spec::v1::ChatMessage {
        let mut result = msg("tool", text);
        result.tool_call_id = id.to_string();
        result.tool_references = refs.iter().map(|r| r.to_string()).collect();
        result
    }

    /// The guest's request before a load: two plain tools, then three held-back ones.
    fn before_load() -> InferenceRequest {
        InferenceRequest {
            model_preference: None,
            messages: vec![
                msg("system", "You are an agent."),
                msg("system", "Run notes."),
                msg("user", "find the invoice"),
            ],
            tools: vec![
                named_tool("read_file"),
                named_tool("find_tools"),
                deferred_tool("box.get_invoice"),
                deferred_tool("box.list_customers"),
                deferred_tool("box__list_refunds"),
            ],
            context_hint: None,
        }
    }

    /// The same request after `find_tools` loaded one tool: only the messages grew.
    fn after_load() -> InferenceRequest {
        let mut request = before_load();
        request.messages.push(find_tools_call("toolu_1"));
        request.messages.push(loaded_result(
            "toolu_1",
            "box.get_invoice: Read one invoice\nNow available. Call them directly.",
            &["box.get_invoice"],
        ));
        request
    }

    #[test]
    fn anthropic_body_defers_held_back_tools() {
        let body = build_anthropic_body(&before_load(), "m", &CachePlan::implicit());
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);
        for (tool, deferred) in tools.iter().zip([false, false, true, true, true]) {
            assert_eq!(
                tool.get("defer_loading").is_some_and(|v| v == true),
                deferred,
                "{tool}"
            );
            assert!(deferred || tool.get("defer_loading").is_none());
        }
        // Names go through the same wire alias as tool definitions everywhere.
        assert_eq!(tools[2]["name"], provider_wire_tool_name("box.get_invoice"));
        assert_ne!(tools[2]["name"], "box.get_invoice");
    }

    #[test]
    fn anthropic_tool_result_carries_tool_references() {
        let body = build_anthropic_body(&after_load(), "m", &CachePlan::implicit());
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[2]["role"], "user");
        let blocks = messages[2]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        // The result is the references alone, each name through the wire alias ...
        assert_eq!(blocks[0]["type"], "tool_result");
        assert_eq!(blocks[0]["tool_use_id"], "toolu_1");
        assert_eq!(
            blocks[0]["content"],
            serde_json::json!([{
                "type": "tool_reference",
                "tool_name": provider_wire_tool_name("box.get_invoice"),
            }])
        );
        // ... and the answer text is a text block right after it.
        assert_eq!(blocks[1]["type"], "text");
        assert!(blocks[1]["text"]
            .as_str()
            .unwrap()
            .ends_with("Call them directly."));
    }

    #[test]
    fn a_refused_result_with_references_stays_an_error() {
        let mut request = before_load();
        let mut calls = msg("assistant", "");
        calls.tool_calls.push(ToolCall {
            id: "t1".to_string(),
            name: "box.get_invoice".to_string(),
            arguments: "{}".to_string(),
        });
        request.messages.push(calls);
        request.messages.push(loaded_result(
            "t1",
            "Error: Tool 'box.get_invoice' was denied",
            &["box.get_invoice"],
        ));
        let body = build_anthropic_body(&request, "m", &CachePlan::implicit());
        let blocks = body["messages"][2]["content"].as_array().unwrap();
        assert_eq!(blocks[0]["type"], "tool_result");
        assert_eq!(blocks[0]["is_error"], true);
        // A successful load is not marked.
        let ok = build_anthropic_body(&after_load(), "m", &CachePlan::implicit());
        assert!(ok["messages"][2]["content"][0].get("is_error").is_none());
    }

    #[test]
    fn parallel_results_put_text_after_all_results() {
        let mut request = before_load();
        let mut calls = msg("assistant", "");
        for id in ["t1", "t2", "t3"] {
            calls.tool_calls.push(ToolCall {
                id: id.to_string(),
                name: "find_tools".to_string(),
                arguments: "{}".to_string(),
            });
        }
        request.messages.push(calls);
        request
            .messages
            .push(loaded_result("t1", "first answer", &["box.get_invoice"]));
        request
            .messages
            .push(loaded_result("t2", "plain answer", &[]));
        request.messages.push(loaded_result(
            "t3",
            "third answer",
            &["box.list_customers", "box__list_refunds"],
        ));
        request.messages.push(msg("user", "steer"));
        let body = build_anthropic_body(&request, "m", &CachePlan::implicit());
        let blocks = body["messages"][2]["content"].as_array().unwrap();
        let kinds: Vec<(&str, String)> = blocks
            .iter()
            .map(|b| {
                let id = b["tool_use_id"]
                    .as_str()
                    .or_else(|| b["text"].as_str())
                    .unwrap_or_default();
                (b["type"].as_str().unwrap(), id.to_string())
            })
            .collect();
        // Every tool_result first, in call order; then the texts in message order; then the
        // user text that followed.
        assert_eq!(
            kinds,
            [
                ("tool_result", "t1".to_string()),
                ("tool_result", "t2".to_string()),
                ("tool_result", "t3".to_string()),
                ("text", "first answer".to_string()),
                ("text", "third answer".to_string()),
                ("text", "steer".to_string()),
            ]
        );
        // The plain result keeps its text inside, as before.
        assert_eq!(blocks[1]["content"], "plain answer");
        assert_eq!(blocks[2]["content"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn deferred_tools_never_carry_a_cache_mark() {
        let entry = explicit_long();
        for with_system in [true, false] {
            let mut request = after_load();
            if !with_system {
                request.messages.retain(|m| m.role != "system");
            }
            let body = build_anthropic_body(&request, "m", &plan_for(&entry));
            let tools = body["tools"].as_array().unwrap();
            for tool in tools {
                if tool.get("defer_loading").is_some() {
                    assert!(tool.get("cache_control").is_none(), "{tool}");
                }
            }
            // With no system block the static mark sits on the last tool that is not deferred.
            assert_eq!(
                tools[1].get("cache_control").is_some(),
                !with_system,
                "{with_system}"
            );
            assert!(count_markers(&body) <= 4);
        }
        // All of it deferred but one: that one carries the mark.
        let mut request = before_load();
        request.messages.retain(|m| m.role != "system");
        request.tools.remove(0);
        let body = build_anthropic_body(&request, "m", &plan_for(&entry));
        let marked: Vec<&str> = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t.get("cache_control").is_some())
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(marked, ["find_tools"].map(provider_wire_tool_name));
    }

    #[test]
    fn tools_and_system_stay_byte_identical_across_a_load() {
        let entry = explicit_long();
        let first = build_anthropic_body(&before_load(), "m", &plan_for(&entry));
        let second = build_anthropic_body(&after_load(), "m", &plan_for(&entry));
        assert_eq!(first["tools"].to_string(), second["tools"].to_string());
        assert_eq!(first["system"].to_string(), second["system"].to_string());
        // The load added messages only.
        assert_eq!(first["messages"].as_array().unwrap().len(), 1);
        assert_eq!(second["messages"].as_array().unwrap().len(), 3);
        assert!(!first.to_string().contains("tool_reference"));
        assert!(second.to_string().contains("tool_reference"));
    }

    #[test]
    fn old_requests_render_unchanged() {
        // A request from a guest that sets neither field, as the bodies looked before TS2.
        let mut request = two_turn_request();
        request.tools.truncate(1);
        let anthropic = build_anthropic_body(&request, "m", &CachePlan::implicit());
        assert_eq!(
            anthropic["tools"].to_string(),
            r#"[{"name":"echo_ping","description":"long tool","input_schema":{"type":"object"}}]"#
        );
        assert_eq!(
            anthropic["messages"].to_string(),
            r#"[{"role":"user","content":[{"type":"text","text":"ping please"}]},{"role":"assistant","content":[{"type":"text","text":"Checking."},{"type":"tool_use","id":"toolu_1","name":"echo_ping","input":{"a":1}},{"type":"tool_use","id":"toolu_2","name":"read_file","input":{}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"pong"},{"type":"tool_result","tool_use_id":"toolu_2","content":"Error: no such file","is_error":true},{"type":"text","text":"Continue."}]}]"#
        );
        assert!(!anthropic.to_string().contains("defer_loading"));
        assert!(!anthropic.to_string().contains("tool_reference"));
        // The same request through the shared renderer is the request itself.
        let again = vam_spec::tool_defer::render_request(request.clone());
        assert_eq!(again, request);
        let entry = catalog("openai", "http://127.0.0.1:1");
        assert_eq!(
            build_openai_body(&again, &entry, &CachePlan::implicit()),
            build_openai_body(&request, &entry, &CachePlan::implicit())
        );
    }

    fn tool_names_in(body: &serde_json::Value) -> Vec<String> {
        body["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .map(|t| {
                        t["function"]["name"]
                            .as_str()
                            .or_else(|| t["name"].as_str())
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn other_providers_render_the_ts1_list() {
        // Before a load: the plain tools only. After it: the loaded tool follows them. Never a
        // deferred field or a reference on the wire.
        for (request, want) in [
            (before_load(), vec!["read_file", "find_tools"]),
            (
                after_load(),
                vec!["read_file", "find_tools", "box.get_invoice"],
            ),
        ] {
            let (port, mut bodies) = serve_sequence(vec![sse_ok()]).await;
            let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
            let mut rx = provider
                .infer(
                    request,
                    catalog("openrouter", &format!("http://127.0.0.1:{port}")),
                    Some(SecretString::new("key".to_string())),
                    &CachePlan::implicit(),
                )
                .await
                .unwrap();
            assert!(drain(&mut rx).await);
            let text = String::from_utf8(bodies.recv().await.unwrap()).unwrap();
            let body: serde_json::Value = serde_json::from_str(&text).unwrap();
            let want: Vec<String> = want.iter().map(|n| provider_wire_tool_name(n)).collect();
            assert_eq!(tool_names_in(&body), want);
            assert!(!text.contains("tool_reference") && !text.contains("defer_loading"));
        }
    }

    fn defer_400() -> String {
        http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"tools.2.defer_loading: Extra inputs are not permitted"}}"#,
        )
    }

    fn deferral_entry(model: &str) -> ModelCatalogEntry {
        let mut entry = entry_with("anthropic", CacheMode::Implicit, CacheRetention::Long);
        entry.model_name = model.to_string();
        entry
    }

    async fn ask_anthropic(
        mut entry: ModelCatalogEntry,
        port: u16,
        request: InferenceRequest,
    ) -> bool {
        entry.endpoint = format!("http://127.0.0.1:{port}");
        let provider = AnthropicProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                request,
                entry,
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        drain(&mut rx).await
    }

    #[tokio::test]
    async fn rejected_defer_loading_falls_back_once() {
        let entry = deferral_entry("defer-fallback-model");
        let (port, mut bodies) =
            serve_sequence(vec![defer_400(), anthropic_ok(), anthropic_ok()]).await;
        // First request: sent deferred, refused, sent again rendered as TS1 and accepted.
        assert!(ask_anthropic(entry.clone(), port, after_load()).await);
        let first: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        let retry: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(first.to_string().contains("defer_loading"));
        assert!(first.to_string().contains("tool_reference"));
        let retry_text = retry.to_string();
        assert!(!retry_text.contains("defer_loading") && !retry_text.contains("tool_reference"));
        assert_eq!(
            tool_names_in(&retry),
            ["read_file", "find_tools", "box.get_invoice"].map(provider_wire_tool_name)
        );
        // The refusal is remembered for this provider and model, in its own store.
        assert!(crate::defer::is_defer_downgraded(
            "anthropic",
            "defer-fallback-model"
        ));
        assert!(!crate::cache::is_downgraded(
            "anthropic",
            "defer-fallback-model"
        ));
        assert!(!crate::defer::is_defer_downgraded(
            "anthropic",
            "defer-fallback-other"
        ));
        // Every later request is rendered that way at once: no refused attempt first.
        assert!(ask_anthropic(entry, port, before_load()).await);
        let later: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(!later.to_string().contains("defer_loading"));
        assert_eq!(
            tool_names_in(&later),
            ["read_file", "find_tools"].map(provider_wire_tool_name)
        );
    }

    #[tokio::test]
    async fn unrelated_400_keeps_deferral() {
        let entry = deferral_entry("defer-unrelated-model");
        let other = http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"max_tokens: must be positive"}}"#,
        );
        let (port, mut bodies) = serve_sequence(vec![other, anthropic_ok()]).await;
        // The 400 is the answer: no second attempt, nothing remembered.
        assert!(!ask_anthropic(entry.clone(), port, after_load()).await);
        let first: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(first.to_string().contains("defer_loading"));
        assert!(!crate::defer::is_defer_downgraded(
            "anthropic",
            "defer-unrelated-model"
        ));
        // The next request still goes out deferred.
        assert!(ask_anthropic(entry, port, before_load()).await);
        let next: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(next.to_string().contains("defer_loading"));
    }

    #[tokio::test]
    async fn mock_offers_only_rendered_tools() {
        // A script rule that needs a tool offered: it matches once the tool is referenced, not
        // while the tool is only deferred in the request.
        let script: crate::mock_script::MockScript = serde_json::from_str(
            r#"{"id": "defer", "rules": [
                {"when": {"offersTool": "box.get_invoice"}, "reply": {"text": "loaded"}},
                {"reply": {"text": "not loaded"}}
            ]}"#,
        )
        .unwrap();
        let scripts = std::sync::Arc::new(MockScripts::from_scripts(vec![script]).unwrap());
        for (request, want) in [(before_load(), "not loaded"), (after_load(), "loaded")] {
            let mut request = request;
            request.messages[0].content = "mock-script:defer".to_string();
            let provider = MockProvider::with_scripts(scripts.clone());
            let mut rx = provider
                .infer(request, mock_catalog_entry(), None, &CachePlan::implicit())
                .await
                .unwrap();
            let mut text = String::new();
            while let Some(chunk) = rx.recv().await {
                text.push_str(&chunk.unwrap().delta);
            }
            assert_eq!(text, want);
        }
    }

    // ---- HH12: cut-off replies, the output cap and whole-line decoding ----

    /// Serves one SSE response written in `pieces`, one write each with a pause between them, so
    /// the client gets them as separate network reads. Sends the request body on the channel.
    async fn serve_pieces(
        pieces: Vec<Vec<u8>>,
    ) -> (u16, tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>) {
        let (body_tx, body_rx) = tokio::sync::mpsc::unbounded_channel();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let body = read_http_body(&mut socket).await;
            let _ = body_tx.send(body);
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(head.as_bytes()).await;
            for piece in pieces {
                let _ = socket.write_all(&piece).await;
                let _ = socket.flush().await;
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            let _ = socket.shutdown().await;
        });
        (port, body_rx)
    }

    fn openai_entry(port: u16, model: &str) -> ModelCatalogEntry {
        ModelCatalogEntry {
            model_name: model.to_string(),
            ..catalog("openai", &format!("http://127.0.0.1:{port}"))
        }
    }

    async fn openai_chunks(entry: ModelCatalogEntry) -> Vec<InferenceResponseChunk> {
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut request = asking_for(0);
        request.tools = vec![named_tool("read_file"), named_tool("write_file")];
        let mut rx = provider
            .infer(
                request,
                entry,
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut chunks = Vec::new();
        while let Some(res) = rx.recv().await {
            chunks.push(res.unwrap());
        }
        chunks
    }

    fn openai_call_piece(index: u32, id: &str, name: &str, args: &str) -> String {
        let call = serde_json::json!({"choices":[{"index":0,"delta":{"tool_calls":[
            {"index":index,"id":id,"function":{"name":name,"arguments":args}}]}}]});
        format!("data: {call}\n\n")
    }

    fn openai_finish(reason: Option<&str>) -> String {
        let finish = serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":reason}]});
        format!("data: {finish}\n\n")
    }

    const OPENAI_USAGE: &str =
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":7,\"total_tokens\":17}}\n\ndata: [DONE]\n\n";

    /// HH-R122: a `length` finish after a call sends no call, then the usage, then the error.
    #[tokio::test]
    async fn openai_cut_off_call_sends_usage_then_the_error_and_no_call() {
        let stream = [
            openai_call_piece(
                0,
                "call_1",
                "write_file",
                "{\"path\":\"a.md\",\"content\":\"lo",
            ),
            openai_finish(Some("length")),
            OPENAI_USAGE.to_string(),
        ]
        .concat();
        let (port, _) = serve_pieces(vec![stream.into_bytes()]).await;
        let chunks = openai_chunks(openai_entry(port, "cut-one")).await;
        assert!(chunks.iter().all(|c| c.tool_calls.is_empty()), "{chunks:?}");
        let n = chunks.len();
        assert_eq!(chunks[n - 2].usage.unwrap().completion_tokens, 7);
        let error = chunks[n - 1].error.as_ref().expect("error chunk last");
        assert_eq!(error.code, VamErrorCode::OutOfRange as i32);
        assert!(error.retryable);
        assert_eq!(
            error.message,
            "output_truncated: the reply stopped at the output limit while writing a call to write_file; nothing ran"
        );
    }

    /// HH-R122: two calls with the cut in the second: neither is sent, the error names the second.
    #[tokio::test]
    async fn openai_cut_in_the_second_call_drops_both_and_names_the_second() {
        let stream = [
            openai_call_piece(0, "call_1", "read_file", "{\"path\":\"a\"}"),
            openai_call_piece(1, "call_2", "write_file", "{\"path\":\"b\",\"con"),
            openai_finish(Some("length")),
            OPENAI_USAGE.to_string(),
        ]
        .concat();
        let (port, _) = serve_pieces(vec![stream.into_bytes()]).await;
        let chunks = openai_chunks(openai_entry(port, "cut-two")).await;
        assert!(chunks.iter().all(|c| c.tool_calls.is_empty()), "{chunks:?}");
        let error = chunks.last().unwrap().error.as_ref().expect("error");
        assert!(error
            .message
            .ends_with("writing a call to write_file; nothing ran"));
    }

    /// HH-R124: other finish reasons, or none, send the calls; a `length` text reply keeps its text.
    #[tokio::test]
    async fn openai_other_finish_reasons_send_calls_as_before() {
        for reason in [Some("tool_calls"), Some("stop"), None] {
            let stream = [
                openai_call_piece(0, "call_1", "read_file", "{\"path\":\"a\"}"),
                openai_finish(reason),
                OPENAI_USAGE.to_string(),
            ]
            .concat();
            let (port, _) = serve_pieces(vec![stream.into_bytes()]).await;
            let chunks = openai_chunks(openai_entry(port, "finish-other")).await;
            let last = chunks.last().unwrap();
            assert!(last.error.is_none(), "{reason:?}");
            assert_eq!(last.tool_calls.len(), 1, "{reason:?}");
            assert_eq!(last.tool_calls[0].arguments, "{\"path\":\"a\"}");
        }
        let text = serde_json::json!({"choices":[{"index":0,"delta":{"content":"half an ans"}}]});
        let stream = [
            format!("data: {text}\n\n"),
            openai_finish(Some("length")),
            OPENAI_USAGE.to_string(),
        ]
        .concat();
        let (port, _) = serve_pieces(vec![stream.into_bytes()]).await;
        let chunks = openai_chunks(openai_entry(port, "finish-text")).await;
        assert!(chunks.iter().all(|c| c.error.is_none()), "{chunks:?}");
        assert_eq!(chunks[0].delta, "half an ans");
    }

    /// HH-R129: a network piece that ends inside a multibyte character loses nothing.
    #[tokio::test]
    async fn openai_split_multibyte_characters_arrive_whole() {
        let text =
            serde_json::json!({"choices":[{"index":0,"delta":{"content":"Total ₹500 — paid"}}]});
        let call = openai_call_piece(
            0,
            "call_1",
            "write_file",
            "{\"path\":\"a\",\"content\":\"₹ — x\"}",
        );
        let stream = [
            format!("data: {text}\n\n"),
            call,
            openai_finish(Some("tool_calls")),
            OPENAI_USAGE.to_string(),
        ]
        .concat()
        .into_bytes();
        // Cut inside every multibyte character: each piece ends mid-character.
        let mut pieces = Vec::new();
        let mut start = 0;
        for (i, b) in stream.iter().enumerate() {
            if *b >= 0xC0 {
                pieces.push(stream[start..=i].to_vec());
                start = i + 1;
            }
        }
        pieces.push(stream[start..].to_vec());
        assert!(pieces.len() > 4);
        let (port, _) = serve_pieces(pieces).await;
        let chunks = openai_chunks(openai_entry(port, "split")).await;
        let joined: String = chunks.iter().map(|c| c.delta.as_str()).collect();
        assert_eq!(joined, "Total ₹500 — paid");
        let call = &chunks.last().unwrap().tool_calls[0];
        let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap();
        assert_eq!(args["content"], "₹ — x");
    }

    /// HH-R127: the output cap on an OpenAI-compatible body.
    #[test]
    fn openai_compatible_sends_no_max_tokens_without_a_cap() {
        for provider in ["vercel", "openrouter", "zai", "openai"] {
            let entry = entry_with(provider, CacheMode::Implicit, CacheRetention::Short);
            assert_eq!(entry.max_output_tokens, 0);
            let body = build_openai_body(&asking_for(0), &entry, &plan_for(&entry));
            assert!(body.get("max_tokens").is_none(), "{provider}");
            // No preference at all reads as "the model's cap" too.
            let body = build_openai_body(&two_turn_request(), &entry, &plan_for(&entry));
            assert!(body.get("max_tokens").is_none(), "{provider}");
            // The request's own cap is sent.
            let body = build_openai_body(&asking_for(2_000), &entry, &plan_for(&entry));
            assert_eq!(body["max_tokens"], 2_000, "{provider}");
        }
        // An entry cap of 32,000 is sent.
        let mut entry = entry_with("vercel", CacheMode::Implicit, CacheRetention::Short);
        entry.max_output_tokens = 32_000;
        let body = build_openai_body(&asking_for(0), &entry, &plan_for(&entry));
        assert_eq!(body["max_tokens"], 32_000);
        // A model that refused a body without it gets 16,000.
        let mut marked = entry_with("vercel", CacheMode::Implicit, CacheRetention::Short);
        marked.model_name = "marked-for-cap-test".to_string();
        note_max_tokens_refused(&marked.provider, &marked.model_name);
        let body = build_openai_body(&asking_for(0), &marked, &plan_for(&marked));
        assert_eq!(body["max_tokens"], 16_000);
        // A gateway entry for a Claude model carries no cap (HB-R9), so none is sent.
        let gateway = crate::catalog::ModelCatalog::new()
            .gateway_entry("anthropic/claude-haiku-5.5")
            .unwrap();
        let body = build_openai_body(&asking_for(0), &gateway, &plan_for(&gateway));
        assert!(body.get("max_tokens").is_none());
    }

    async fn openai_once(
        port: u16,
        model: &str,
    ) -> Vec<Result<InferenceResponseChunk, VamInferenceError>> {
        let provider = OpenAiProvider::new().with_retry_policy(fast_retry());
        let mut rx = provider
            .infer(
                asking_for(0),
                openai_entry(port, model),
                Some(SecretString::new("key".to_string())),
                &CachePlan::implicit(),
            )
            .await
            .unwrap();
        let mut out = Vec::new();
        while let Some(res) = rx.recv().await {
            out.push(res);
        }
        out
    }

    /// HH-R128: a refusal naming max_tokens is sent once more with 16,000, and remembered.
    #[tokio::test]
    async fn a_max_tokens_refusal_resends_with_16000_and_is_remembered() {
        let refused = http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"max_tokens is required"}}"#,
        );
        let (port, mut bodies) = serve_sequence(vec![refused, sse_ok(), sse_ok()]).await;
        let out = openai_once(port, "needs-cap").await;
        assert!(out.iter().all(|r| r.is_ok()), "{out:?}");
        let first: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert!(first.get("max_tokens").is_none());
        let second: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert_eq!(second["max_tokens"], 16_000);
        // The next request for that model starts at 16,000.
        openai_once(port, "needs-cap").await;
        let third: serde_json::Value =
            serde_json::from_slice(&bodies.recv().await.unwrap()).unwrap();
        assert_eq!(third["max_tokens"], 16_000);
    }

    /// HH-R128: a 400 not naming max_tokens is not retried; a second failure is returned.
    #[tokio::test]
    async fn other_refusals_and_a_second_failure_are_passed_on() {
        let other = http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":"bad model"}"#,
        );
        let (port, mut bodies) = serve_sequence(vec![other, sse_ok()]).await;
        let out = openai_once(port, "other-400").await;
        let err = out[0].as_ref().unwrap_err().to_string();
        assert!(err.contains("bad model"), "{err}");
        bodies.recv().await.unwrap();
        assert!(bodies.try_recv().is_err(), "no second request");
        assert!(!is_max_tokens_refused("openai", "other-400"));

        let refused = http_response(
            "422 Unprocessable Entity",
            "application/json",
            r#"{"detail":"max_tokens missing"}"#,
        );
        let again = http_response(
            "400 Bad Request",
            "application/json",
            r#"{"error":"still no"}"#,
        );
        let (port, _) = serve_sequence(vec![refused, again]).await;
        let out = openai_once(port, "twice-refused").await;
        let err = out[0].as_ref().unwrap_err().to_string();
        assert!(err.contains("still no"), "{err}");
    }

    fn anthropic_tool_reply(stop_reason: Option<&str>) -> Vec<(String, String)> {
        let mut events = vec![ev(
            "message_start",
            serde_json::json!({"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}),
        )];
        events.extend(tool_events(0, "toolu_1", "read_file", "{\"path\":\"a\"}"));
        events.extend(tool_events(
            1,
            "toolu_2",
            "write_file",
            "{\"path\":\"b\",\"content\":\"lo",
        ));
        if let Some(reason) = stop_reason {
            events.push(ev(
                "message_delta",
                serde_json::json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":{"output_tokens":9}}),
            ));
        }
        events
    }

    /// HH-R123: calls go out once the stop reason is known; `tool_use` sends them as before.
    #[test]
    fn anthropic_tool_use_stop_sends_the_calls() {
        let (chunks, capture) = run_stream(anthropic_tool_reply(Some("tool_use")));
        let calls: Vec<_> = chunks.iter().flat_map(|c| c.tool_calls.iter()).collect();
        assert_eq!(calls.len(), 2);
        assert!(chunks.iter().all(|c| c.error.is_none()));
        assert_eq!(
            capture
                .blocks
                .iter()
                .filter(|b| b["type"] == "tool_use")
                .count(),
            2
        );
    }

    /// HH-R123: `max_tokens` drops every call of the reply: usage, then the error.
    #[test]
    fn anthropic_max_tokens_stop_drops_the_calls() {
        let (chunks, capture) = run_stream(anthropic_tool_reply(Some("max_tokens")));
        assert!(chunks.iter().all(|c| c.tool_calls.is_empty()), "{chunks:?}");
        let n = chunks.len();
        assert_eq!(chunks[n - 2].usage.unwrap().completion_tokens, 9);
        let error = chunks[n - 1].error.as_ref().expect("error");
        assert_eq!(error.code, VamErrorCode::OutOfRange as i32);
        assert!(error.message.starts_with("output_truncated: "));
        assert!(error
            .message
            .ends_with("writing a call to write_file; nothing ran"));
        assert!(capture.blocks.iter().all(|b| b["type"] != "tool_use"));
    }

    /// HH-R123: a stream with no `message_delta` still sends its calls at the end.
    #[test]
    fn anthropic_stream_without_a_stop_reason_sends_its_calls() {
        let (chunks, _) = run_stream(anthropic_tool_reply(None));
        let calls: Vec<_> = chunks.iter().flat_map(|c| c.tool_calls.iter()).collect();
        assert_eq!(calls.len(), 2);
        assert!(chunks.iter().all(|c| c.error.is_none()));
    }
}
