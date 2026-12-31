use bytes::Bytes;
use prost::Message;
use secrecy::SecretString;
use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use vam_spec::v1::{ErrorStatus, InferenceRequest, InferenceResponseChunk, VamErrorCode};
use vam_vsock::{split_payload, Frame, FrameType, MessageReassembler, StreamChunk};

use crate::budget::SessionBudget;
use crate::cache::{is_downgraded, CacheKey, CacheKeySource, CachePlan, CacheTokens};
use crate::catalog::ModelCatalog;
use crate::error::VamInferenceError;
use crate::mock_script::MockScripts;
use crate::provider::{AnthropicProvider, InferenceProvider, MockProvider, OpenAiProvider};
use crate::wire::{
    plan_wire, thinking_bytes, ReasoningStore, ReplyStore, ThinkingMode, WireOptions,
    MAX_KEPT_REASONING_BYTES,
};

pub trait SecretLookup: Send + Sync + std::fmt::Debug {
    fn get_secret(&self, secret_ref: &str) -> Option<SecretString>;
}

/// Host-side Cedar advertise filter for defense-in-depth tool list intersection.
pub trait AdvertisedToolsProvider: Send + Sync + std::fmt::Debug {
    fn advertised_tool_names(&self) -> Vec<String>;
}

#[derive(Debug)]
pub struct SimpleSecretLookup {
    secrets: Mutex<HashMap<String, SecretString>>,
}

impl Default for SimpleSecretLookup {
    fn default() -> Self {
        Self::new()
    }
}

impl SimpleSecretLookup {
    pub fn new() -> Self {
        Self {
            secrets: Mutex::new(HashMap::new()),
        }
    }

    pub fn insert(&self, key: &str, val: &str) {
        self.secrets
            .lock()
            .unwrap()
            .insert(key.to_string(), SecretString::new(val.to_string()));
    }
}

impl SecretLookup for SimpleSecretLookup {
    fn get_secret(&self, secret_ref: &str) -> Option<SecretString> {
        self.secrets.lock().unwrap().get(secret_ref).cloned()
    }
}

/// What the broker knows about the reasoning of one inference and the options the run
/// asked for, for `inference.completed`. All empty for a request that returned no
/// reasoning and asked for nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompletionExtras {
    /// Bytes of reasoning the model returned, under every thinking mode. `None` when none.
    pub reasoning_bytes: Option<i64>,
    /// Tool calls found as markup inside the reasoning (recorded, never run).
    pub reasoning_tool_markup: Option<i64>,
    /// Effective thinking mode; set when the model returned reasoning or the mode is not `drop`.
    pub reasoning_mode: Option<String>,
    /// Options the run asked for that were not sent or applied.
    pub adapter_notes: Vec<String>,
    /// 1 when this request is the one resample of an invalid call and the run's harness
    /// has `adapter.resampleOnInvalid`; `None` otherwise.
    pub resamples: Option<i64>,
    /// The model role that served the call (`helper`, `advisor`, `judge`); `None` for the run's
    /// own model (`main`).
    pub role: Option<String>,
    /// Host-read fact of an advisor or judge call (JA2, JA3): the advisor's trigger
    /// (`loop_warning`, `repair`, `judge_fail`) or the judge's verdict (`pass`, `fail`, `error`).
    pub review: Option<String>,
}

/// The adapter note of a main call's prompt size (HH-R99): `prompt_bytes:<system>,<tools>,<history>`,
/// the bytes of the system messages, of the tool definitions (name, description and input
/// schema) and of every other message (text and tool-call names and arguments), as the request
/// reaches the provider adapter.
pub fn prompt_bytes_note(
    messages: &[vam_spec::v1::ChatMessage],
    tools: &[vam_spec::v1::ToolSpec],
) -> String {
    let (mut system, mut history) = (0usize, 0usize);
    for m in messages {
        let calls: usize = m
            .tool_calls
            .iter()
            .map(|c| c.name.len() + c.arguments.len())
            .sum();
        if m.role == "system" {
            system += m.content.len() + calls;
        } else {
            history += m.content.len() + calls;
        }
    }
    let tools: usize = tools
        .iter()
        .map(|t| t.name.len() + t.description.len() + t.input_schema_json.len())
        .sum();
    format!("{PROMPT_BYTES_NOTE}{system},{tools},{history}")
}

/// The prefix of the prompt size note on `inference.completed` (HH-R99).
pub const PROMPT_BYTES_NOTE: &str = "prompt_bytes:";

/// Called on a session's first spend-budget refusal (`check_preflight`); the host records
/// `budget.hit` for the run bound to the session. Called again on later refusals: the host
/// keeps it idempotent.
pub type BudgetRefusalCallback = Arc<dyn Fn() + Send + Sync>;

pub type InferenceCompletionCallback = Arc<
    dyn Fn(&str, &str, i64, i64, i64, Option<i64>, &str, &str, CacheTokens, &CompletionExtras)
        + Send
        + Sync,
>;

/// The adapter switches of the run now bound to the session. Read for every request,
/// never cached: a session can serve several runs, each with its own stored harness.
pub type HarnessSource = Arc<dyn Fn() -> vam_spec::harness::Adapter + Send + Sync>;

/// The host plan note for the run now bound to the session (ledger views LV2): `Ok(None)` when
/// the run has `context.ledgerNote` off or no board. Read for every main request, never cached.
pub type LedgerNoteSource = Arc<dyn Fn() -> Result<Option<String>, String> + Send + Sync>;

/// The whole memory note of the run bound to the session; `Ok(None)` with no stored lines.
/// Read for every main request.
pub type MemoryNoteSource = Arc<dyn Fn() -> Result<Option<String>, String> + Send + Sync>;

/// Host-side inputs of the wire plan, grouped to keep `process_request` readable.
#[derive(Clone, Default)]
struct HostWire {
    harness: Option<HarnessSource>,
    reasoning: Arc<Mutex<ReasoningStore>>,
    /// Whole Claude replies for replay (HB-R28).
    replies: Arc<Mutex<ReplyStore>>,
    /// The host plan note (LV2).
    ledger_note: Option<LedgerNoteSource>,
    /// The memory note.
    memory_note: Option<MemoryNoteSource>,
    /// Token ceilings (HH7).
    spend: Option<crate::spend_limit::SpendLimit>,
}

/// A request as it goes to the provider: after the host's tool intersect, with
/// the resolved catalog entry.
#[derive(Debug, Clone)]
pub struct ExchangeRequest {
    /// Unique per broker server; pairs a request with its response.
    pub exchange_id: u64,
    pub messages: Vec<vam_spec::v1::ChatMessage>,
    pub tools: Vec<vam_spec::v1::ToolSpec>,
    pub model: crate::catalog::ModelCatalogEntry,
    /// The guest's label for the request (a compaction's summary exchange).
    /// Untrusted: the observer verifies it against what it recorded.
    pub context_hint: Option<vam_spec::v1::ContextHint>,
    /// As in [`ExchangeResponse::sent_tools`].
    pub sent_tools: Vec<String>,
}

/// What the provider answered, complete.
#[derive(Debug, Clone)]
pub struct ExchangeResponse {
    pub exchange_id: u64,
    pub text: String,
    pub tool_calls: Vec<vam_spec::v1::ToolCall>,
    pub usage: Option<vam_spec::v1::TokenUsage>,
    /// The reasoning text, only when the run's effective thinking mode is `strip`
    /// (cut to a fixed size). The host recorder keeps it off the main lane; it is never
    /// sent to the guest or back to the model.
    pub reasoning: Option<String>,
    /// True size of the reasoning in bytes (0 when none).
    pub reasoning_bytes: usize,
    /// The names of the tools the guest sent with the request, before the host removed any: a
    /// reply that holds JSON is read against the list the guest itself uses (TU-R332).
    pub sent_tools: Vec<String>,
}

/// An observer's refusal of a request: the host could not record it, so the
/// broker does not forward it. `reason` is a stable token the guest can map
/// (`thread_log_quota_exceeded`, `thread_log_unavailable`); `message` is for
/// people and carries no host path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExchangeRefusal {
    pub reason: String,
    pub message: String,
}

/// The host's own classification of an exchange, decided by the observer from its own record
/// (judge-advisor JA-R13). The guest's `ContextHint` is only a claim: a summary is `Summary` only
/// when the observer verified it, and only then may the broker send it to a role's model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeLane {
    /// An ordinary model call, or any label the observer did not verify.
    Main,
    /// A compaction summary exchange the observer checked against its record.
    Summary,
    /// A todo recitation note the observer checked.
    Note,
    /// An advisor exchange the observer recognised: no tools, the fixed advisor prompt (JA-R17).
    Advisor,
    /// A judge exchange the observer recognised: no tools, the fixed judge prompt (JA-R24).
    Judge,
    /// One step of a long plan in job mode (LV-R25): recorded on its own lane, served on the
    /// run's model with its tools.
    Job,
}

/// Sees every exchange the broker serves. An observer cannot fail a response:
/// `on_response` and `on_abort` return nothing. It can refuse a *request* the
/// host cannot record (a full thread log); the broker then answers the guest
/// with a typed error and never calls the provider or charges the budget.
pub trait ExchangeObserver: Send + Sync {
    /// Awaited before the request goes to the provider. `Err` refuses it; `Ok` carries the host's
    /// classification of the exchange.
    fn on_request(
        &self,
        request: ExchangeRequest,
    ) -> futures_util::future::BoxFuture<'_, Result<ExchangeLane, ExchangeRefusal>>;
    /// The reply's next text, as the model writes it (never reasoning, never a native
    /// call). On the path of every chunk: it must only take the text and return.
    fn on_text(&self, _exchange_id: u64, _text: &str) {}
    /// Awaited before the final `end_of_message` frame is sent, so the response
    /// is durable before the guest can act on it.
    fn on_response(&self, response: ExchangeResponse) -> futures_util::future::BoxFuture<'_, ()>;
    /// The exchange ended without a complete response (provider error, stream
    /// error, budget error, the guest went away).
    fn on_abort(&self, exchange_id: u64);
}

/// Prefix of the message the guest sees when the provider says the prompt does
/// not fit the model's window. The guest compacts once and retries once.
pub const CONTEXT_TOO_LONG: &str = "context_too_long";

/// Prefix of the error a reply cut off at the output limit while writing a call gets
/// (HH-R125). The providers send it as an error chunk after the usage; it is passed on as is,
/// never moves the request to a fallback model (only an `Err` before the first byte does), and
/// ends the exchange as an abort while the usage still counts.
pub use vam_spec::call_check::OUTPUT_TRUNCATED;

/// Most reasoning text the broker holds per reply: enough for `keep` to send back and for
/// the markup count. The size recorded is the true size.
const MAX_REASONING_BUFFER: usize = 1024 * 1024;

/// True when a provider's error body says the prompt was over the model's
/// context window (Anthropic "prompt is too long", OpenAI
/// `context_length_exceeded` / "maximum context length").
pub fn is_context_too_long(details: &str) -> bool {
    let d = details.to_ascii_lowercase();
    d.contains("prompt is too long")
        || d.contains("context_length_exceeded")
        || d.contains("maximum context length")
        || d.contains("exceeds the context window")
        || d.contains("request_too_large")
}

/// The built-in tool that returns an image part (read-anything RA2).
pub const VIEW_PAGE_TOOL: &str = "view_page";
pub use vam_spec::image_part::{IMAGE_INVALID, IMAGE_REJECTED};

/// True when a provider's error body, for a request that carried image parts, says it could
/// not take an image (RA-R33).
pub fn is_image_rejection(details: &str) -> bool {
    details.to_ascii_lowercase().contains("image")
}

/// The message sent to the guest for a provider failure: a context-window
/// failure gets the stable `context_too_long:` prefix; a refused image (when the request had
/// image parts) gets `image_rejected:`, and the guest replaces the parts and retries once.
fn provider_error_message(e: &VamInferenceError, had_images: bool) -> String {
    match e {
        VamInferenceError::ProviderError { details, .. } if is_context_too_long(details) => {
            format!("{CONTEXT_TOO_LONG}: the prompt does not fit the model's context window")
        }
        VamInferenceError::ProviderError { details, .. }
            if had_images && is_image_rejection(details) =>
        {
            format!("{IMAGE_REJECTED}: the model did not accept an image ({details})")
        }
        other => other.to_string(),
    }
}

/// The models a run may move to when its own model keeps failing (AR-4.8). Built by the host
/// for one request; `None` from the source means the run has no fallback (switch off, model
/// pinned by the caller, or no allowlist).
#[derive(Debug, Clone, Default)]
pub struct FallbackPlan {
    /// The operator allowlist in its order. Only these are ever tried, and never the failing one.
    pub candidates: Vec<String>,
    /// A test node (process-guest) answers every candidate from the scripted mock: it can reach
    /// no real provider, and the candidate keeps its own model id.
    pub serve_as_mock: bool,
}

/// `VAMD_MAX_OUTPUT_TOKENS` as a number above 0.
fn output_ceiling(value: Option<String>) -> Option<i32> {
    value?.trim().parse().ok().filter(|n| *n > 0)
}

/// What a request asks to write, never above `ceiling`; 0 ("the model's cap") asks for `ceiling`.
fn capped_output(asked: i32, ceiling: i32) -> i32 {
    if asked <= 0 {
        ceiling
    } else {
        asked.min(ceiling)
    }
}

/// Where a run's fallback plan comes from, read per request. The guest can neither set nor read it.
pub type FallbackSource = Arc<dyn Fn() -> Option<FallbackPlan> + Send + Sync>;

/// The model role a compaction summary goes to (design/judge-advisor.md, JA1).
pub const ROLE_HELPER: &str = "helper";
/// The role of an advisor call (JA2).
pub const ROLE_ADVISOR: &str = "advisor";
/// The role of a judge call (JA3).
pub const ROLE_JUDGE: &str = "judge";
/// The role of a document reader call (JA4).
pub const ROLE_READER: &str = "reader";
/// The role of a job mode step call (ledger views LV3, LV-R25).
pub const ROLE_JOB: &str = "job";

/// The run's models, read per request from the run vamd stored (judge-advisor JA1). The guest can
/// neither set nor read it: it asks for the run's model, and the broker picks a role's model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RolePlan {
    /// The run's resolved model (`inputs.model`). A request naming any other model is refused.
    pub run_model: String,
    /// The provider vamd chose for it (`inputs.model_provider`), sent when a request names none.
    pub run_provider: String,
    /// The helper's model name, when the run has one.
    pub helper: Option<String>,
    /// The advisor's model name, when the run has one (JA2).
    pub advisor: Option<String>,
    /// The node's document reader, when the run has one (JA4, JA-R30): page images for a model
    /// that reads text only are turned into text by it.
    pub reader: Option<String>,
    /// A test node (process-guest) answers role models from the scripted mock, each keeping its
    /// own model id, as fallback does.
    pub serve_as_mock: bool,
    /// Advisor and judge calls the host already recorded for this run (its `run_models` rows),
    /// so the per-run caps hold across a park or a new session (JA-R18, JA-R24).
    pub advisor_calls_recorded: u32,
    pub judge_calls_recorded: u32,
}

/// What the role source found for the session (JA-R21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleLookup {
    /// No run is bound to the session: requests are served as before (no gate, no roles).
    NoRun,
    /// A run is bound but its spec or model cannot be read: every request is refused.
    Unreadable,
    /// The run's model and roles.
    Plan(RolePlan),
}

/// Where a run's role plan comes from, read per request.
pub type RoleSource = Arc<dyn Fn() -> RoleLookup + Send + Sync>;

/// Told when a role's call failed at the provider and the run's own model took the request over:
/// the role's model, its provider and the role.
pub type RoleFailureCallback = Arc<dyn Fn(&str, &str, &str) + Send + Sync>;

/// A call the host made for a role on its own (the document reader, JA-R34): recorded on
/// `run_models` with its role. Zero tokens when the call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleUsage {
    pub model: String,
    pub provider: String,
    pub role: String,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cost_micro: i64,
    pub cache: CacheTokens,
}

/// Told of each call the host made for a role on its own (JA-R34). The exchange observer and the
/// thread recorder never see these calls.
pub type RoleUsageCallback = Arc<dyn Fn(&RoleUsage) + Send + Sync>;

/// A session's document reader transcripts, keyed by the sha256 the image check verified
/// against the bytes (JA-R32). At most [`vam_spec::judge_advisor::READER_CACHE_MAX`]; the oldest
/// goes first. `None` is a page the reader could not read.
#[derive(Debug, Default)]
struct TranscriptCache {
    texts: HashMap<String, Option<String>>,
    order: std::collections::VecDeque<String>,
}

impl TranscriptCache {
    fn get(&self, sha256: &str) -> Option<Option<String>> {
        self.texts.get(sha256).cloned()
    }

    fn put(&mut self, sha256: &str, text: Option<String>) {
        if self.texts.insert(sha256.to_string(), text).is_none() {
            self.order.push_back(sha256.to_string());
        }
        while self.order.len() > vam_spec::judge_advisor::READER_CACHE_MAX {
            if let Some(oldest) = self.order.pop_front() {
                self.texts.remove(&oldest);
            }
        }
    }
}

/// Role plan and failure notice of one session's broker. Cloned per request; the counters and
/// the transcript cache are shared by every clone and dropped with the session.
#[derive(Clone)]
struct RoleHook {
    source: RoleSource,
    on_failure: Option<RoleFailureCallback>,
    on_usage: Option<RoleUsageCallback>,
    /// Advisor and judge calls this session's broker has taken, made, failed or refused alike
    /// (JA-R18, JA-R24).
    advisor_calls: Arc<std::sync::atomic::AtomicU32>,
    judge_calls: Arc<std::sync::atomic::AtomicU32>,
    /// The run's recorded advisor and judge calls when this session served its first request:
    /// the session's own calls count on top of them.
    recorded_at_start: Arc<std::sync::OnceLock<(u32, u32)>>,
    transcripts: Arc<Mutex<TranscriptCache>>,
}

/// The one switch a task made: the model that failed, the one that took over, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFallback {
    pub from: String,
    pub to: String,
    /// The provider of `to`, as `model.resolved` names it.
    pub provider: String,
    pub reason: String,
}

/// Told once, when a task switches models.
pub type FallbackCallback = Arc<dyn Fn(&ModelFallback) + Send + Sync>;

#[derive(Debug, Clone)]
struct Switched {
    from: String,
    to: String,
    as_mock: bool,
}

/// Fallback state of one task's broker: where the plan comes from, who is told, and the switch
/// made (sticky: later requests for `from` go straight to `to`, and there is no second switch).
#[derive(Clone)]
struct FallbackHook {
    source: FallbackSource,
    on_switch: Option<FallbackCallback>,
    switched: Arc<std::sync::Mutex<Option<Switched>>>,
}

impl FallbackHook {
    fn current(&self) -> Option<Switched> {
        self.switched.lock().ok().and_then(|g| g.clone())
    }

    /// Takes the one switch. False when the task already switched.
    fn claim(&self, from: &str, to: &str, as_mock: bool) -> bool {
        let Ok(mut guard) = self.switched.lock() else {
            return false;
        };
        if guard.is_some() {
            return false;
        }
        *guard = Some(Switched {
            from: from.to_string(),
            to: to.to_string(),
            as_mock,
        });
        true
    }
}

/// The image gates of a model that reads text only (read-anything RA-R26, RA-R27): no
/// `view_page` in the tools, and each image part sent as a text note. Applied to the first
/// model's request and again to a fallback model's. With a document reader (JA-R30)
/// `view_page` stays: the reader already turned the parts of the first model's request into
/// text, and a part still here gets the note.
fn apply_image_gates(
    entry: &crate::catalog::ModelCatalogEntry,
    req: &mut InferenceRequest,
    has_reader: bool,
) {
    if entry.input_image {
        return;
    }
    if !has_reader {
        req.tools.retain(|t| t.name != VIEW_PAGE_TOOL);
    }
    for message in req.messages.iter_mut() {
        vam_spec::image_part::replace_parts(message, vam_spec::image_part::text_only_note);
    }
}

/// The harness options of an advisor, judge, document reader or voice call: thinking off, and on
/// Claude, where thinking cannot be switched off (HB-R35), the lowest effort. No `tool_choice`:
/// the call has no tools.
pub(crate) fn side_call_adapter(
    entry: &crate::catalog::ModelCatalogEntry,
    adapter: &vam_spec::harness::Adapter,
) -> vam_spec::harness::Adapter {
    vam_spec::harness::Adapter {
        thinking: "off".to_string(),
        tool_choice: "auto".to_string(),
        effort: if crate::wire::is_claude_path(entry) {
            "low".to_string()
        } else {
            "default".to_string()
        },
        ..adapter.clone()
    }
}

/// What a document reader call needs (JA-R31): the reader's model, how it is served, and the
/// session's budget, secrets and transcript cache.
struct ReaderCall<'a> {
    model: &'a str,
    as_mock: bool,
    catalog: &'a ModelCatalog,
    secrets: &'a dyn SecretLookup,
    budget: &'a SessionBudget,
    mock_scripts: Option<Arc<MockScripts>>,
    mock_trace: Option<crate::mock_script::MockTraceCallback>,
    adapter: vam_spec::harness::Adapter,
    hook: &'a RoleHook,
    /// The scripted mock's script of the request (test nodes): a reader served as the mock
    /// answers from the same script, picked by model name.
    mock_script: Option<String>,
}

/// Replaces each image part of `req` with the reader's text (JA-R31): the marker line and the
/// transcript, or `[could not read this page]` (JA-R33), on a line of its own after the
/// message's text. A transcript stored for the same verified sha256 is reused with no call
/// (JA-R32).
async fn read_parts(req: &mut InferenceRequest, call: &ReaderCall<'_>) {
    for index in 0..req.messages.len() {
        let parts = std::mem::take(&mut req.messages[index].images);
        for part in &parts {
            let cached = call
                .hook
                .transcripts
                .lock()
                .ok()
                .and_then(|cache| cache.get(&part.sha256));
            let text = match cached {
                Some(text) => text,
                None => {
                    let text = read_page(part, call).await;
                    if let Ok(mut cache) = call.hook.transcripts.lock() {
                        cache.put(&part.sha256, text.clone());
                    }
                    text
                }
            };
            let message = &mut req.messages[index];
            if !message.content.is_empty() {
                message.content.push('\n');
            }
            message
                .content
                .push_str(&vam_spec::judge_advisor::reader_note(text.as_deref()));
        }
    }
}

/// The request of one reader call (JA-R31): the fixed prompt and the image alone on one user
/// message, no tools, the reply capped at 2,048 tokens. A reader served as the scripted mock also
/// gets the request's script marker, so a test picks its reply by model name.
fn reader_request(
    part: &vam_spec::v1::ImagePart,
    entry: &crate::catalog::ModelCatalogEntry,
    mock_script: Option<&str>,
) -> InferenceRequest {
    let mut messages = Vec::new();
    if let Some(script) = mock_script.filter(|_| entry.provider == "mock") {
        messages.push(vam_spec::v1::ChatMessage {
            role: "system".to_string(),
            content: format!("{}{script}", crate::mock_script::MARKER),
            ..Default::default()
        });
    }
    messages.push(vam_spec::v1::ChatMessage {
        role: "user".to_string(),
        content: vam_spec::judge_advisor::READER_PROMPT.to_string(),
        images: vec![part.clone()],
        ..Default::default()
    });
    InferenceRequest {
        model_preference: Some(vam_spec::v1::ModelPreference {
            model_name: entry.model_name.clone(),
            provider: entry.provider.clone(),
            max_completion_tokens: vam_spec::judge_advisor::READER_MAX_TOKENS,
            ..Default::default()
        }),
        messages,
        tools: Vec::new(),
        context_hint: None,
    }
}

/// One document reader call: the image alone with the fixed prompt, no tools, the reply capped
/// at 2,048 tokens, spend checked first; no `image_rejected` retry (JA-R31). `None` when the
/// pre-flight refused it, the call failed, or the reply had no text (JA-R33). A call that was
/// made is told to `on_usage` with role `reader`, charged to the budget (JA-R34); a failed one
/// with 0 tokens.
async fn read_page(part: &vam_spec::v1::ImagePart, call: &ReaderCall<'_>) -> Option<String> {
    let mut entry = call.catalog.callable_entry(call.model)?;
    if call.as_mock {
        entry.provider = "mock".to_string();
    }
    let refused = |entry: &crate::catalog::ModelCatalogEntry| {
        if let Some(cb) = call.hook.on_usage.as_ref() {
            cb(&RoleUsage {
                model: entry.model_name.clone(),
                provider: entry.provider.clone(),
                role: ROLE_READER.to_string(),
                prompt_tokens: 0,
                completion_tokens: 0,
                cost_micro: 0,
                cache: CacheTokens::default(),
            });
        }
    };
    // A pre-flight refusal makes no provider call but still leaves a 0-token row (JA-R33).
    if call.budget.check_preflight().is_err() {
        refused(&entry);
        return None;
    }
    let key = if entry.provider == "mock" {
        Some(SecretString::new("mock-key".to_string()))
    } else {
        call.secrets.get_secret(&entry.secret_ref)
    };
    let provider: Box<dyn InferenceProvider> = match entry.provider.as_str() {
        "mock" => Box::new(
            match call.mock_scripts.clone() {
                Some(scripts) => MockProvider::with_scripts(scripts),
                None => MockProvider::new(),
            }
            .with_trace(call.mock_trace.clone()),
        ),
        "openai" | "openrouter" | "vercel" => Box::new(OpenAiProvider::new()),
        "anthropic" => Box::new(AnthropicProvider::new()),
        _ => return None,
    };
    let failed = || {
        if let Some(cb) = call.hook.on_usage.as_ref() {
            cb(&RoleUsage {
                model: entry.model_name.clone(),
                provider: entry.provider.clone(),
                role: ROLE_READER.to_string(),
                prompt_tokens: 0,
                completion_tokens: 0,
                cost_micro: 0,
                cache: CacheTokens::default(),
            });
        }
    };
    let Some(key) = key else {
        failed();
        return None;
    };
    let request = reader_request(part, &entry, call.mock_script.as_deref());
    let wire = WireOptions {
        plan: plan_wire(&entry, &side_call_adapter(&entry, &call.adapter), false),
        ..Default::default()
    };
    let Ok(mut rx) = provider
        .infer_with(
            request,
            entry.clone(),
            Some(key),
            &CachePlan::implicit(),
            &wire,
        )
        .await
    else {
        failed();
        return None;
    };
    let mut text = String::new();
    let mut usage: Option<vam_spec::v1::TokenUsage> = None;
    while let Some(chunk) = rx.recv().await {
        match chunk {
            Ok(chunk) if chunk.error.is_none() => {
                text.push_str(&chunk.delta);
                if chunk.usage.is_some() {
                    usage = chunk.usage;
                }
            }
            _ => {
                failed();
                return None;
            }
        }
    }
    match usage {
        Some(usage) => {
            // Charged like any other exchange; an over-budget answer is still used, and the
            // next pre-flight refuses.
            call.budget.record_exchange(&usage, &entry);
            if let Some(cb) = call.hook.on_usage.as_ref() {
                cb(&RoleUsage {
                    model: entry.model_name.clone(),
                    provider: entry.provider.clone(),
                    role: ROLE_READER.to_string(),
                    prompt_tokens: usage.prompt_tokens as i64,
                    completion_tokens: usage.completion_tokens as i64,
                    cost_micro: entry.cost_micro(&usage),
                    cache: CacheTokens {
                        read: usage.cached_tokens as i64,
                        written: usage.cache_creation_tokens as i64,
                        unknown: usage.cached_tokens_unknown,
                    },
                });
            }
        }
        None => failed(),
    }
    Some(text).filter(|t| !t.trim().is_empty())
}

/// Why a failed provider call may move to another model: 429, 529, 5xx, or a transport error.
/// Read only for an error that arrived before the first streamed byte. A 4xx (a bad request, a
/// refused key, a full context) is the request's fault and another model would refuse it too.
pub fn fallback_reason(error: &VamInferenceError) -> Option<String> {
    match error {
        VamInferenceError::RateLimited { .. } => Some("http_429".to_string()),
        VamInferenceError::ProviderError { details, .. } => {
            let code: u16 = details
                .strip_prefix("HTTP Status ")?
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()?;
            (code == 429 || code == 529 || (500..600).contains(&code))
                .then(|| format!("http_{code}"))
        }
        // The providers report a failed connection or send as `Internal`.
        VamInferenceError::Internal(_) => Some("transport".to_string()),
        _ => None,
    }
}

/// The first allowlisted model, other than `failed`, that the node can serve and has a key for.
fn pick_fallback(
    catalog: &ModelCatalog,
    secrets: &dyn SecretLookup,
    only_model: Option<&str>,
    plan: &FallbackPlan,
    failed: &str,
) -> Option<(crate::catalog::ModelCatalogEntry, Option<SecretString>)> {
    for name in &plan.candidates {
        if name == failed {
            continue;
        }
        let Some(mut entry) = catalog.callable_entry(name) else {
            continue;
        };
        if plan.serve_as_mock {
            entry.provider = "mock".to_string();
        } else if only_model.is_some_and(|only| only != name.as_str()) {
            continue;
        }
        if entry.provider == "mock" {
            return Some((entry, Some(SecretString::new("mock-key".to_string()))));
        }
        if let Some(key) = secrets.get_secret(&entry.secret_ref) {
            return Some((entry, Some(key)));
        }
    }
    None
}

pub struct InferenceBrokerServer {
    catalog: Arc<ModelCatalog>,
    budget: Arc<SessionBudget>,
    secrets: Arc<dyn SecretLookup>,
    advertised_tools: Option<Arc<dyn AdvertisedToolsProvider>>,
    completion_callback: Option<InferenceCompletionCallback>,
    budget_refusal: Option<BudgetRefusalCallback>,
    mock_scripts: Option<Arc<MockScripts>>,
    mock_trace: Option<crate::mock_script::MockTraceCallback>,
    only_model: Option<String>,
    exchange_observer: Option<Arc<dyn ExchangeObserver>>,
    cache_key_source: Option<CacheKeySource>,
    host_wire: HostWire,
    fallback: Option<FallbackHook>,
    roles: Option<RoleHook>,
    next_exchange_id: Arc<std::sync::atomic::AtomicU64>,
}

impl std::fmt::Debug for InferenceBrokerServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InferenceBrokerServer")
            .field("catalog", &self.catalog)
            .field("budget", &self.budget)
            .finish_non_exhaustive()
    }
}

impl InferenceBrokerServer {
    pub fn new(
        catalog: Arc<ModelCatalog>,
        budget: Arc<SessionBudget>,
        secrets: Arc<dyn SecretLookup>,
    ) -> Self {
        Self::with_advertised_tools(catalog, budget, secrets, None)
    }

    pub fn with_advertised_tools(
        catalog: Arc<ModelCatalog>,
        budget: Arc<SessionBudget>,
        secrets: Arc<dyn SecretLookup>,
        advertised_tools: Option<Arc<dyn AdvertisedToolsProvider>>,
    ) -> Self {
        Self {
            catalog,
            budget,
            secrets,
            advertised_tools,
            completion_callback: None,
            budget_refusal: None,
            mock_scripts: None,
            mock_trace: None,
            only_model: None,
            exchange_observer: None,
            cache_key_source: None,
            host_wire: HostWire::default(),
            fallback: None,
            roles: None,
            next_exchange_id: Arc::new(std::sync::atomic::AtomicU64::new(1)),
        }
    }

    pub fn with_completion_callback(mut self, cb: InferenceCompletionCallback) -> Self {
        self.completion_callback = Some(cb);
        self
    }

    /// Runs `cb` when a call is refused because the session is over its spend budget.
    pub fn with_budget_refusal_callback(mut self, cb: BudgetRefusalCallback) -> Self {
        self.budget_refusal = Some(cb);
        self
    }

    /// Answers `mock` model requests that carry a `mock-script:<id>` marker from these scripts.
    pub fn with_mock_scripts(mut self, scripts: Arc<MockScripts>) -> Self {
        self.mock_scripts = Some(scripts);
        self
    }

    /// Serves only this model: a request that resolves to any other model is
    /// refused with `PermissionDenied`, before any secret lookup or provider call.
    pub fn with_only_model(mut self, model_name: impl Into<String>) -> Self {
        self.only_model = Some(model_name.into());
        self
    }

    /// Observes every exchange (request before the provider call, response
    /// before the final frame). See [`ExchangeObserver`].
    pub fn with_exchange_observer(mut self, observer: Arc<dyn ExchangeObserver>) -> Self {
        self.exchange_observer = Some(observer);
        self
    }

    /// Where the host-derived cache key comes from. Set by `vamd` when it
    /// builds the per-session broker; the guest can neither set nor read it.
    pub fn with_cache_key_source(mut self, source: CacheKeySource) -> Self {
        self.cache_key_source = Some(source);
        self
    }

    /// Where the run's `adapter` switches come from (thinking mode, `tool_choice`,
    /// effort). Set by `vamd` per session; the guest can neither set nor read it.
    /// Without it every request uses the defaults, which change nothing.
    pub fn with_harness_source(mut self, source: HarnessSource) -> Self {
        self.host_wire.harness = Some(source);
        self
    }

    /// Checks the run's token ceilings before each call (HH7, HH-R73..R77).
    pub fn with_spend_limit(mut self, host: Arc<dyn crate::spend_limit::SpendLimitHost>) -> Self {
        self.host_wire.spend = Some(crate::spend_limit::SpendLimit::new(host));
        self
    }

    /// Where the host plan note comes from (ledger views LV2). Set by `vamd` per session; the
    /// note is added to main requests after the observer has seen them, so it is never recorded.
    pub fn with_ledger_note_source(mut self, source: LedgerNoteSource) -> Self {
        self.host_wire.ledger_note = Some(source);
        self
    }

    /// Where the memory note comes from. Set by `vamd` per session; like the plan note it is
    /// added after the observer has seen the request, so it is never recorded.
    pub fn with_memory_note_source(mut self, source: MemoryNoteSource) -> Self {
        self.host_wire.memory_note = Some(source);
        self
    }

    /// Lets a task whose model keeps failing move once to another model the host names
    /// (AR-4.8). `source` says, per request, whether and where; `on_switch` is told once.
    pub fn with_fallback(
        mut self,
        source: FallbackSource,
        on_switch: Option<FallbackCallback>,
    ) -> Self {
        self.fallback = Some(FallbackHook {
            source,
            on_switch,
            switched: Arc::new(std::sync::Mutex::new(None)),
        });
        self
    }

    /// Locks each request to the run's model and sends a checked compaction summary to the
    /// run's helper (judge-advisor JA1). `source` is read per request; `on_failure` is told when a
    /// role's call failed and the run's model took it over; `on_usage` is told of each document
    /// reader call (JA-R34), which the exchange observer never sees.
    pub fn with_roles(
        mut self,
        source: RoleSource,
        on_failure: Option<RoleFailureCallback>,
        on_usage: Option<RoleUsageCallback>,
    ) -> Self {
        self.roles = Some(RoleHook {
            source,
            on_failure,
            on_usage,
            advisor_calls: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            judge_calls: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            recorded_at_start: Arc::new(std::sync::OnceLock::new()),
            transcripts: Arc::new(Mutex::new(TranscriptCache::default())),
        });
        self
    }

    /// Receives one trace per scripted mock request (rule matched or unmatched).
    pub fn with_mock_trace_callback(mut self, cb: crate::mock_script::MockTraceCallback) -> Self {
        self.mock_trace = Some(cb);
        self
    }

    pub async fn handle_connection<S>(&self, stream: S)
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (mut reader, mut writer) = tokio::io::split(stream);
        let (tx, mut rx) = mpsc::channel::<Frame>(128);

        // Spawn writer loop
        tokio::spawn(async move {
            while let Some(frame) = rx.recv().await {
                if let Err(e) = frame.write_to(&mut writer).await {
                    eprintln!("[inference-broker] Server writer error: {}", e);
                    break;
                }
            }
        });

        // Reader loop with reassembler: 16 MiB per message, room for five 2 MiB image parts
        // (read-anything RA-R24) beside the text.
        let mut reassembler = MessageReassembler::new(16 * 1024 * 1024);

        loop {
            match Frame::read_from(&mut reader).await {
                Ok(frame) => {
                    if frame.frame_type != FrameType::StreamInference {
                        continue;
                    }

                    match reassembler.handle_frame(&frame) {
                        Ok(Some(full_payload)) => {
                            let tx_clone = tx.clone();
                            let catalog = self.catalog.clone();
                            let budget = self.budget.clone();
                            let secrets = self.secrets.clone();
                            let advertised_tools = self.advertised_tools.clone();
                            let completion_callback = self.completion_callback.clone();
                            let budget_refusal = self.budget_refusal.clone();
                            let mock_scripts = self.mock_scripts.clone();
                            let mock_trace = self.mock_trace.clone();
                            let only_model = self.only_model.clone();
                            let exchange = self.exchange_observer.clone().map(|observer| {
                                let id = self
                                    .next_exchange_id
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                (observer, id)
                            });
                            let cache_key = self.cache_key_source.as_ref().and_then(|f| f());
                            let host_wire = self.host_wire.clone();
                            let fallback = self.fallback.clone();
                            let roles = self.roles.clone();
                            let correlation_id = frame.correlation_id;

                            tokio::spawn(async move {
                                if let Err(e) = Self::process_request(
                                    correlation_id,
                                    full_payload,
                                    catalog,
                                    budget,
                                    secrets,
                                    advertised_tools,
                                    completion_callback,
                                    budget_refusal,
                                    mock_scripts,
                                    mock_trace,
                                    only_model,
                                    exchange,
                                    cache_key,
                                    host_wire,
                                    fallback,
                                    roles,
                                    tx_clone,
                                )
                                .await
                                {
                                    eprintln!("[inference-broker] process_request error: {}", e);
                                }
                            });
                        }
                        Ok(None) => {} // Still reassembling
                        Err(e) => {
                            // Send error frame back
                            let err_chunk = InferenceResponseChunk {
                                delta: String::new(),
                                tool_calls: vec![],
                                usage: None,
                                error: Some(ErrorStatus {
                                    code: VamErrorCode::InvalidArgument as i32,
                                    message: format!("Reassembly error: {}", e),
                                    retryable: false,
                                    details: vec![],
                                }),
                                ..Default::default()
                            };
                            let mut payload = Vec::new();
                            err_chunk.encode(&mut payload).unwrap();
                            let response_frames = split_payload(
                                &payload,
                                frame.correlation_id,
                                FrameType::StreamInference,
                            );
                            for f in response_frames {
                                let _ = tx.send(f).await;
                            }
                        }
                    }
                }
                Err(e) => {
                    if e.kind() != io::ErrorKind::UnexpectedEof {
                        eprintln!("[inference-broker] Server reader error: {}", e);
                    }
                    break;
                }
            }
        }
    }

    // Each argument is a distinct per-request dependency; a params struct would be a refactor.
    #[allow(clippy::too_many_arguments)]
    async fn process_request(
        correlation_id: u32,
        payload: Bytes,
        catalog: Arc<ModelCatalog>,
        budget: Arc<SessionBudget>,
        secrets: Arc<dyn SecretLookup>,
        advertised_tools: Option<Arc<dyn AdvertisedToolsProvider>>,
        completion_callback: Option<InferenceCompletionCallback>,
        budget_refusal: Option<BudgetRefusalCallback>,
        mock_scripts: Option<Arc<MockScripts>>,
        mock_trace: Option<crate::mock_script::MockTraceCallback>,
        only_model: Option<String>,
        exchange: Option<(Arc<dyn ExchangeObserver>, u64)>,
        cache_key: Option<CacheKey>,
        host_wire: HostWire,
        fallback: Option<FallbackHook>,
        roles: Option<RoleHook>,
        tx: mpsc::Sender<Frame>,
    ) -> Result<(), VamInferenceError> {
        let start_time = std::time::Instant::now();
        let mut total_prompt_tokens: i64 = 0;
        let mut total_completion_tokens: i64 = 0;
        let mut total_cache = CacheTokens::default();
        let mut total_spend_micro: Option<i64> = None;

        // 1. Decode InferenceRequest
        let mut req = InferenceRequest::decode(payload.as_ref())
            .map_err(|e| VamInferenceError::Serialization(e.to_string()))?;

        let sent_tools: Vec<String> = req.tools.iter().map(|t| t.name.clone()).collect();

        // 1a. Defense-in-depth: intersect guest tools with host-advertised names. A deferred
        // tool is filtered exactly like the others (TS-R16).
        if let Some(ref provider) = advertised_tools {
            let allowed: std::collections::HashSet<String> =
                provider.advertised_tool_names().into_iter().collect();
            req.tools.retain(|t| allowed.contains(&t.name));
        }

        // 1b. Image parts and tool references come from the untrusted guest: every one is
        // checked before the provider is called or the budget charged (read-anything RA-R24,
        // tool search TS-R16). The references are checked against the tools left by 1a.
        if let Err(e) = crate::image_check::check_parts(&req.messages) {
            Self::send_error(
                correlation_id,
                VamErrorCode::InvalidArgument,
                &format!("{IMAGE_INVALID}: {e}"),
                &tx,
            )
            .await;
            return Ok(());
        }
        if let Err(e) = vam_spec::tool_defer::check_references(&req.messages, &req.tools) {
            Self::send_error(
                correlation_id,
                VamErrorCode::InvalidArgument,
                &format!("{}: {e}", vam_spec::tool_defer::TOOL_REFERENCES_INVALID),
                &tx,
            )
            .await;
            return Ok(());
        }
        let had_images = req.messages.iter().any(|m| !m.images.is_empty());

        // 2. Pre-flight budget check
        if let Err(e) = budget.check_preflight() {
            if let Some(cb) = budget_refusal.as_ref() {
                cb();
            }
            Self::send_error(
                correlation_id,
                VamErrorCode::ResourceExhausted,
                &e.to_string(),
                &tx,
            )
            .await;
            return Ok(());
        }

        // 2a. The run's token ceiling (HH-R73): a run at or over it gets no more calls; nothing is
        // resolved, sent or charged. A call already being served finishes.
        let spend = host_wire.spend.clone();
        let ceilings = spend.as_ref().and_then(|s| s.ceilings());
        if let (Some(limit), Some(c)) = (&spend, &ceilings) {
            if let Some(refusal) = limit.check_run(c) {
                let details = limit.host().refused(&refusal);
                Self::send_error_with_details(
                    correlation_id,
                    VamErrorCode::ResourceExhausted,
                    &refusal.message(),
                    details,
                    &tx,
                )
                .await;
                return Ok(());
            }
        }

        // 2b. The run's model, decided by the host (judge-advisor JA1): a request naming another
        // model is refused before anything is resolved or charged; one naming none gets it.
        let lookup = roles
            .as_ref()
            .map(|hook| (hook.source)())
            .unwrap_or(RoleLookup::NoRun);
        if lookup == RoleLookup::Unreadable {
            Self::send_error(
                correlation_id,
                VamErrorCode::PermissionDenied,
                "this run's models cannot be read; nothing is served",
                &tx,
            )
            .await;
            return Ok(());
        }
        let role_plan = match lookup {
            RoleLookup::Plan(plan) => Some(plan),
            _ => None,
        };
        if let Some(plan) = &role_plan {
            let named = req
                .model_preference
                .as_ref()
                .map(|p| p.model_name.trim().to_string())
                .unwrap_or_default();
            if named.is_empty() {
                let mut pref = req.model_preference.clone().unwrap_or_default();
                pref.model_name = plan.run_model.clone();
                pref.provider = plan.run_provider.clone();
                req.model_preference = Some(pref);
            } else if named != plan.run_model {
                Self::send_error(
                    correlation_id,
                    VamErrorCode::PermissionDenied,
                    &format!("model '{named}' is not this run's model"),
                    &tx,
                )
                .await;
                return Ok(());
            } else if !plan.run_provider.trim().is_empty() {
                // The name matches; the provider (which picks the gateway) is the host's too.
                if let Some(pref) = req.model_preference.as_mut() {
                    pref.provider = plan.run_provider.clone();
                }
            }
        }

        // 2c. An advisor or judge call (JA2, JA3): vamd picks the model from the run's roles,
        // strips tools, caps the reply and counts the call. Without a run plan, or for an advisor
        // call when the run has no advisor, nothing is served.
        let side_lane = req.context_hint.as_ref().and_then(|h| {
            if h.lane == vam_spec::v1::context_hint::Lane::Advisor as i32 {
                Some(ExchangeLane::Advisor)
            } else if h.lane == vam_spec::v1::context_hint::Lane::Judge as i32 {
                Some(ExchangeLane::Judge)
            } else {
                None
            }
        });
        let mut side_entry: Option<crate::catalog::ModelCatalogEntry> = None;
        let mut advisor_trigger: Option<&'static str> = None;
        // The run's recorded advisor and judge calls as this session first saw them.
        let recorded_side_calls = match (roles.as_ref(), role_plan.as_ref()) {
            (Some(hook), Some(plan)) => *hook
                .recorded_at_start
                .get_or_init(|| (plan.advisor_calls_recorded, plan.judge_calls_recorded)),
            _ => (0, 0),
        };
        if let Some(lane) = side_lane {
            let picked = role_plan.as_ref().and_then(|plan| match lane {
                ExchangeLane::Advisor => plan.advisor.clone().map(|m| (m, plan.serve_as_mock)),
                _ => Some((
                    plan.advisor
                        .clone()
                        .unwrap_or_else(|| plan.run_model.clone()),
                    plan.serve_as_mock,
                )),
            });
            let Some((model, as_mock)) = picked else {
                Self::send_error(
                    correlation_id,
                    VamErrorCode::PermissionDenied,
                    "this run has no model for that lane",
                    &tx,
                )
                .await;
                return Ok(());
            };
            let (counter, recorded, cap, max_tokens) = match (lane, roles.as_ref()) {
                (ExchangeLane::Advisor, Some(hook)) => (
                    &hook.advisor_calls,
                    recorded_side_calls.0,
                    vam_spec::judge_advisor::ADVISOR_PER_RUN,
                    vam_spec::judge_advisor::ADVISOR_MAX_TOKENS,
                ),
                (_, Some(hook)) => (
                    &hook.judge_calls,
                    recorded_side_calls.1,
                    vam_spec::judge_advisor::JUDGE_PER_RUN,
                    vam_spec::judge_advisor::JUDGE_MAX_TOKENS,
                ),
                (_, None) => {
                    Self::send_error(
                        correlation_id,
                        VamErrorCode::PermissionDenied,
                        "this run has no model for that lane",
                        &tx,
                    )
                    .await;
                    return Ok(());
                }
            };
            // The run's cap counts the calls recorded before this session and this session's
            // own, so a park or a new session does not reset it.
            let taken = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if recorded.saturating_add(taken) >= cap {
                Self::send_error(
                    correlation_id,
                    VamErrorCode::ResourceExhausted,
                    &format!("this run has used its {cap} calls on that lane"),
                    &tx,
                )
                .await;
                return Ok(());
            }
            // A judge with no advisor runs on the run's own model, resolved the way the run's
            // requests are (a gateway model need not be a catalog entry), on the run's provider.
            let run_pref = role_plan
                .as_ref()
                .filter(|plan| lane == ExchangeLane::Judge && plan.advisor.is_none())
                .map(|plan| vam_spec::v1::ModelPreference {
                    model_name: plan.run_model.clone(),
                    provider: plan.run_provider.clone(),
                    ..Default::default()
                });
            let resolved = match run_pref {
                Some(pref) => catalog.resolve(Some(&pref), None).ok(),
                None => catalog.callable_entry(&model),
            };
            let Some(mut found) = resolved else {
                Self::send_error(
                    correlation_id,
                    VamErrorCode::PermissionDenied,
                    &format!("model '{model}' is not in the catalog"),
                    &tx,
                )
                .await;
                return Ok(());
            };
            if as_mock {
                found.provider = "mock".to_string();
            }
            req.tools.clear();
            if lane == ExchangeLane::Advisor {
                advisor_trigger = req
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "user")
                    .and_then(|m| vam_spec::judge_advisor::trigger_of(&m.content));
            }
            let mut pref = req.model_preference.clone().unwrap_or_default();
            pref.model_name = found.model_name.clone();
            pref.max_completion_tokens = max_tokens;
            req.model_preference = Some(pref);
            side_entry = Some(found);
        }

        // A node-wide ceiling on what one call may write (`VAMD_MAX_OUTPUT_TOKENS`, unset: none),
        // so that a run whose money is watched has a dearest possible call (full-apps FA-R430).
        if let Some(ceiling) = output_ceiling(std::env::var("VAMD_MAX_OUTPUT_TOKENS").ok()) {
            let pref = req.model_preference.get_or_insert_with(Default::default);
            pref.max_completion_tokens = capped_output(pref.max_completion_tokens, ceiling);
        }

        // 3. Model catalog resolution
        let entry = match side_entry
            .clone()
            .map(Ok)
            .unwrap_or_else(|| catalog.resolve(req.model_preference.as_ref(), None))
        {
            Ok(ent) => ent,
            Err(e) => {
                Self::send_error(
                    correlation_id,
                    VamErrorCode::PermissionDenied,
                    &e.to_string(),
                    &tx,
                )
                .await;
                return Ok(());
            }
        };

        // 3b. A node pinned to one model (process-guest test nodes) never serves another. A side
        // call's model came from the run's roles, served as mock on such a node (JA-R12).
        if let Some(only) = only_model.as_deref().filter(|_| side_entry.is_none()) {
            if entry.model_name != only {
                Self::send_error(
                    correlation_id,
                    VamErrorCode::PermissionDenied,
                    &format!(
                        "model '{}' is not served on this node (only '{}')",
                        entry.model_name, only
                    ),
                    &tx,
                )
                .await;
                return Ok(());
            }
        }

        // 3c. A task that already switched models stays on the model that took over.
        let mut entry = entry;
        if let Some(switched) = fallback
            .as_ref()
            .and_then(FallbackHook::current)
            .filter(|_| side_entry.is_none())
        {
            if switched.from == entry.model_name {
                if let Some(mut next) = catalog.callable_entry(&switched.to) {
                    if switched.as_mock {
                        next.provider = "mock".to_string();
                    }
                    entry = next;
                }
            }
        }

        // 3d. A model that reads text only is never offered `view_page` (read-anything RA-R26):
        // the entry decides, never the loop. With a document reader it is (JA-R30): the reader
        // turns each page into text below. A side call has no tools at all.
        let reader = role_plan
            .as_ref()
            .filter(|_| side_entry.is_none())
            .and_then(|p| p.reader.clone().map(|r| (r, p.serve_as_mock)));
        if !entry.input_image && reader.is_none() {
            req.tools.retain(|t| t.name != VIEW_PAGE_TOOL);
        }

        // 4. Secret API Key lookup
        let api_key = if entry.provider == "mock" {
            Some(SecretString::new("mock-key".to_string()))
        } else {
            match secrets.get_secret(&entry.secret_ref) {
                Some(key) => Some(key),
                None => {
                    Self::send_error(
                        correlation_id,
                        VamErrorCode::Unauthenticated,
                        &format!(
                            "API key not found for provider '{}': bind the secret '{}' (needed for model '{}')",
                            entry.provider, entry.secret_ref, entry.model_name
                        ),
                        &tx,
                    )
                    .await;
                    return Ok(());
                }
            }
        };

        // 5. Select provider adapter
        if let Some(last_msg) = req.messages.last() {
            let role_prefix = match last_msg.role.as_str() {
                "user" => "👤 [User Instruction]",
                "tool" => "⚙️ [Tool Output]",
                "assistant" => "🤖 [Assistant Thought]",
                "system" => "📋 [System Prompt]",
                _ => "💬 [Message]",
            };
            let content_cleaned = traced_content(&req.messages).replace('\n', " ");
            let is_tool_error = last_msg.role == "tool"
                && (last_msg.content.contains("tool_error:")
                    || last_msg.content.contains("denied by security policy")
                    || last_msg.content.starts_with("Error:")
                    || last_msg.content.starts_with("error"));
            if is_tool_error {
                let preview: String = if content_cleaned.chars().count() > 500 {
                    format!(
                        "{}...",
                        content_cleaned.chars().take(500).collect::<String>()
                    )
                } else {
                    content_cleaned
                };
                println!("[broker:trace] ⚠️ [Tool Error Result] {}", preview);
            } else {
                let preview: String = if content_cleaned.chars().count() > 180 {
                    format!(
                        "{}...",
                        content_cleaned.chars().take(180).collect::<String>()
                    )
                } else {
                    content_cleaned
                };
                println!("[broker:trace] {} {}", role_prefix, preview);
            }
        }
        if let Some(sys_msg) = req.messages.iter().find(|m| m.role == "system") {
            if std::env::var("VAM_TRACE_PROMPT").ok().as_deref() == Some("1") {
                println!(
                    "[broker:trace] 📋 [System Prompt — FULL]\n{}",
                    sys_msg.content
                );
            } else {
                let content_cleaned = sys_msg.content.replace('\n', " ");
                let preview: String = if content_cleaned.chars().count() > 120 {
                    format!(
                        "{}...",
                        content_cleaned.chars().take(120).collect::<String>()
                    )
                } else {
                    content_cleaned
                };
                println!("[broker:trace] 📋 [System Prompt] {}", preview);
            }
        }
        let tool_names: Vec<&str> = req.tools.iter().map(|t| t.name.as_str()).collect();
        println!(
            "[broker:trace] 🔧 [Tools Available] {} tool(s): {:?}",
            req.tools.len(),
            tool_names
        );

        let make_provider = |name: &str| -> Option<Box<dyn InferenceProvider>> {
            match name {
                "mock" => Some(Box::new(
                    match mock_scripts.clone() {
                        Some(scripts) => MockProvider::with_scripts(scripts),
                        None => MockProvider::new(),
                    }
                    .with_trace(mock_trace.clone()),
                )),
                "openai" | "openrouter" | "vercel" => Some(Box::new(OpenAiProvider::new())),
                "anthropic" => Some(Box::new(AnthropicProvider::new())),
                _ => None,
            }
        };
        let Some(provider) = make_provider(entry.provider.as_str()) else {
            Self::send_error(
                correlation_id,
                VamErrorCode::Unimplemented,
                &format!("Unsupported provider: {}", entry.provider),
                &tx,
            )
            .await;
            return Ok(());
        };

        // 5b. The observer sees the request as the provider will, before it is sent.
        let observer = exchange.as_ref().map(|(o, _)| o.clone());
        let exchange_id = exchange.as_ref().map(|(_, id)| *id).unwrap_or(0);
        // The host's classification of this exchange; with no observer nothing is verified.
        let mut host_lane = ExchangeLane::Main;
        if let Some(observer) = &observer {
            let seen = observer
                .on_request(ExchangeRequest {
                    exchange_id,
                    messages: req.messages.clone(),
                    tools: req.tools.clone(),
                    model: entry.clone(),
                    context_hint: req.context_hint.clone(),
                    sent_tools: sent_tools.clone(),
                })
                .await;
            if let Err(refusal) = seen {
                // The conversation cannot be recorded: nothing goes to the
                // provider and nothing is charged.
                Self::send_error(
                    correlation_id,
                    VamErrorCode::ResourceExhausted,
                    &format!("{}: {}", refusal.reason, refusal.message),
                    &tx,
                )
                .await;
                return Ok(());
            }
            if let Ok(lane) = seen {
                host_lane = lane;
            }
        }
        // A job step label the host did not record on its job lane is refused (LV-R25): served
        // unrecorded, its reply would land on the main lane.
        let job_hint = req
            .context_hint
            .as_ref()
            .is_some_and(|h| h.lane == vam_spec::v1::context_hint::Lane::Job as i32);
        if job_hint && host_lane != ExchangeLane::Job {
            Self::send_error(
                correlation_id,
                VamErrorCode::PermissionDenied,
                "the host did not recognise this job step request",
                &tx,
            )
            .await;
            return Ok(());
        }
        // A job step the host recognised, by the step id in its hint (LV-R22): at or over the
        // step's token ceiling it is refused before the provider is called (HH-R77), and the
        // guest's failed-job path ends job mode.
        let job_step: Option<String> = (host_lane == ExchangeLane::Job).then(|| {
            req.context_hint
                .as_ref()
                .map(|h| h.reason.clone())
                .unwrap_or_default()
        });
        if let (Some(limit), Some(c), Some(step)) = (&spend, &ceilings, &job_step) {
            if let Some(refusal) = limit.check_step(c, step) {
                let details = limit.host().refused(&refusal);
                if let Some(observer) = &observer {
                    observer.on_abort(exchange_id);
                }
                Self::send_error_with_details(
                    correlation_id,
                    VamErrorCode::ResourceExhausted,
                    &refusal.message(),
                    details,
                    &tx,
                )
                .await;
                return Ok(());
            }
        }
        // An advisor or judge call is served only when the host itself recognised it (JA-R17,
        // JA-R24); with no observer nothing is recognised.
        if let Some(lane) = side_lane {
            if host_lane != lane {
                Self::send_error(
                    correlation_id,
                    VamErrorCode::PermissionDenied,
                    "the host did not recognise this advisor or judge request",
                    &tx,
                )
                .await;
                return Ok(());
            }
        }
        // 5c. A model that reads text only gets each image part as a text note (RA-R27), or,
        // when the run has a document reader, as the reader's text (JA-R31..R33). The observer
        // recorded the parts as the guest sent them, so the next request still extends the log,
        // and it never sees the reader's calls.
        if let (false, true, Some((reader_model, as_mock)), Some(hook)) = (
            entry.input_image,
            had_images,
            reader.as_ref(),
            roles.as_ref(),
        ) {
            let call = ReaderCall {
                model: reader_model,
                as_mock: *as_mock,
                catalog: &catalog,
                secrets: secrets.as_ref(),
                budget: &budget,
                mock_scripts: mock_scripts.clone(),
                mock_trace: mock_trace.clone(),
                adapter: host_wire.harness.as_ref().map(|f| f()).unwrap_or_default(),
                hook,
                mock_script: crate::mock_script::requested_script(&req.messages),
            };
            read_parts(&mut req, &call).await;
            // The reader's calls are charged; if they spent the rest of the budget, the request
            // itself is not sent (the reader's usage stays recorded).
            if let Err(e) = budget.check_preflight() {
                if let Some(cb) = budget_refusal.as_ref() {
                    cb();
                }
                if let Some(observer) = &observer {
                    observer.on_abort(exchange_id);
                }
                Self::send_error(
                    correlation_id,
                    VamErrorCode::ResourceExhausted,
                    &e.to_string(),
                    &tx,
                )
                .await;
                return Ok(());
            }
        }
        apply_image_gates(&entry, &mut req, reader.is_some());
        // The memory note: on main requests, a resample and a guest's todo note included.
        // Added after the observer, so it is never recorded. It goes before any plan note.
        // `notes` counts the notes at the end: the moving cache mark sits before them.
        let mut notes = 0;
        // A summary label counts on its own: the host answers Main when it could not record one.
        let summary_hint = req
            .context_hint
            .as_ref()
            .is_some_and(|h| h.lane == vam_spec::v1::context_hint::Lane::Summary as i32);
        let main = side_lane.is_none()
            && !job_hint
            && !summary_hint
            && matches!(host_lane, ExchangeLane::Main | ExchangeLane::Note);
        if let Some(source) = host_wire.memory_note.as_ref().filter(|_| main) {
            // Read before the plan note changes the hint.
            let guest = req
                .context_hint
                .as_ref()
                .is_some_and(|h| h.lane == vam_spec::v1::context_hint::Lane::Note as i32)
                && req
                    .messages
                    .last()
                    .is_some_and(vam_spec::compaction::is_recitation_note);
            match source() {
                Ok(Some(text)) => {
                    let at = req.messages.len() - usize::from(guest);
                    req.messages.insert(
                        at,
                        vam_spec::v1::ChatMessage {
                            role: "user".to_string(),
                            content: text,
                            ..Default::default()
                        },
                    );
                    notes = 1 + usize::from(guest);
                }
                Ok(None) => {}
                Err(error) => {
                    eprintln!("[inference-broker] memory note not added: {error}");
                }
            }
        }
        // 5e. The host plan note (ledger views LV2, LV-R14..R18): only on a main exchange the
        // observer has already seen, so it is never recorded; in the recitation shape on the note
        // lane, so the moving cache mark sits before it. A failed render sends the request as is.
        // A job step request never gets it: it carries the plan (LV-R26).
        if host_lane == ExchangeLane::Main
            && side_lane.is_none()
            && !job_hint
            && !vam_spec::compaction::is_resample_hint(req.context_hint.as_ref())
        {
            if let Some(source) = host_wire.ledger_note.as_ref() {
                match source() {
                    Ok(Some(text)) => {
                        req.messages
                            .push(vam_spec::compaction::recitation_note(&text));
                        if notes > 0 {
                            notes += 1;
                        }
                        req.context_hint = Some(vam_spec::v1::ContextHint {
                            lane: vam_spec::v1::context_hint::Lane::Note as i32,
                            ..Default::default()
                        });
                    }
                    Ok(None) => {}
                    Err(error) => {
                        eprintln!("[inference-broker] host plan note not added: {error}");
                    }
                }
            }
        }
        let abort = |observer: &Option<Arc<dyn ExchangeObserver>>| {
            if let Some(observer) = observer {
                observer.on_abort(exchange_id);
            }
        };
        // A failed advisor or judge call still counts on the receipt (JA-R20, JA-R28).
        // A failed job step call counts too (LV-R27).
        let side_failed = |entry: &crate::catalog::ModelCatalogEntry| {
            let role = match side_lane {
                Some(ExchangeLane::Advisor) => ROLE_ADVISOR,
                Some(ExchangeLane::Judge) => ROLE_JUDGE,
                _ if host_lane == ExchangeLane::Job => ROLE_JOB,
                _ => return,
            };
            if let Some(cb) = roles.as_ref().and_then(|r| r.on_failure.as_ref()) {
                cb(&entry.model_name, &entry.provider, role);
            }
        };

        // 6. Execute inference and stream response chunks
        // The cache plan is built here from the catalog entry and the
        // host-derived key. Nothing in the request feeds it. A provider that
        // rejected the cache fields once gets none.
        let plan = if is_downgraded(&entry.provider, &entry.model_name) {
            CachePlan::implicit()
        } else {
            CachePlan::for_entry(&entry, cache_key.clone())
        };
        // The run's harness decides thinking, `tool_choice` and effort; the entry says what
        // the model supports. `keep` re-attaches remembered reasoning on the host.
        let adapter = host_wire.harness.as_ref().map(|f| f()).unwrap_or_default();
        let is_resample = vam_spec::compaction::is_resample_hint(req.context_hint.as_ref());
        let build_wire = |entry: &crate::catalog::ModelCatalogEntry, req: &InferenceRequest| {
            // An advisor or judge call thinks as little as the model allows (JA2, JA3).
            let side = side_lane.map(|_| side_call_adapter(entry, &adapter));
            let mut wire = WireOptions {
                plan: plan_wire(
                    entry,
                    side.as_ref().unwrap_or(&adapter),
                    !req.tools.is_empty(),
                ),
                trailing_notes: notes,
                ..Default::default()
            };
            if wire.plan.claude {
                let (found, missing) = host_wire
                    .replies
                    .lock()
                    .map(|store| store.replays(&req.messages))
                    .unwrap_or_default();
                wire.replay = found;
                if missing > 0 {
                    wire.plan.notes.push(format!("reasoning_missing:{missing}"));
                }
            }
            if wire.plan.thinking == ThinkingMode::Keep && !wire.plan.claude {
                let (found, missing) = host_wire
                    .reasoning
                    .lock()
                    .map(|store| store.reattachments(&req.messages))
                    .unwrap_or_default();
                wire.reattach = found;
                if missing > 0 {
                    wire.plan.notes.push(format!("reasoning_missing:{missing}"));
                }
            }
            wire
        };
        // 5d. A compaction summary goes to the run's helper (JA1) only when the host itself
        // classified the exchange as a verified summary (JA-R13) and the host-read role plan names
        // a helper. The guest's hint is never read here. If the helper fails before its first
        // byte, the run's own model takes the request over.
        // A job step the host recognised is served like a main request and counted as `job`.
        let mut served_role: Option<&'static str> =
            (host_lane == ExchangeLane::Job).then_some(ROLE_JOB);
        let mut helper_stream = None;
        if host_lane == ExchangeLane::Summary {
            if let Some((plan_roles, helper)) = role_plan
                .as_ref()
                .and_then(|p| p.helper.as_ref().map(|h| (p, h.clone())))
            {
                let failed = |h_entry: &crate::catalog::ModelCatalogEntry| {
                    if let Some(cb) = roles.as_ref().and_then(|r| r.on_failure.as_ref()) {
                        cb(&h_entry.model_name, &h_entry.provider, ROLE_HELPER);
                    }
                };
                if let Some(mut h_entry) = catalog.callable_entry(&helper) {
                    if plan_roles.serve_as_mock {
                        h_entry.provider = "mock".to_string();
                    }
                    let h_key = if h_entry.provider == "mock" {
                        Some(SecretString::new("mock-key".to_string()))
                    } else {
                        secrets.get_secret(&h_entry.secret_ref)
                    };
                    match (h_key, make_provider(h_entry.provider.as_str())) {
                        (Some(h_key), Some(h_provider)) => {
                            let mut h_req = req.clone();
                            apply_image_gates(&h_entry, &mut h_req, reader.is_some());
                            let h_plan = if is_downgraded(&h_entry.provider, &h_entry.model_name) {
                                CachePlan::implicit()
                            } else {
                                CachePlan::for_entry(&h_entry, cache_key.clone())
                            };
                            let h_wire = build_wire(&h_entry, &h_req);
                            match h_provider
                                .infer_with(h_req, h_entry.clone(), Some(h_key), &h_plan, &h_wire)
                                .await
                            {
                                Ok(mut h_rx) => {
                                    // The whole summary is read before it is used: a stream
                                    // that errors at any point (or sends an error chunk) is
                                    // dropped unseen and the run's model takes over (JA-R7).
                                    let mut chunks = Vec::new();
                                    let mut usable = true;
                                    while let Some(chunk) = h_rx.recv().await {
                                        let bad = !matches!(&chunk, Ok(c) if c.error.is_none());
                                        chunks.push(chunk);
                                        if bad {
                                            usable = false;
                                            break;
                                        }
                                    }
                                    if usable && !chunks.is_empty() {
                                        let (b_tx, b_rx) = tokio::sync::mpsc::channel(chunks.len());
                                        let mut chunks = chunks.into_iter();
                                        let first = chunks.next();
                                        for chunk in chunks {
                                            let _ = b_tx.try_send(chunk);
                                        }
                                        helper_stream = Some((h_entry, h_wire, b_rx, first));
                                    } else {
                                        failed(&h_entry);
                                    }
                                }
                                Err(_) => failed(&h_entry),
                            }
                        }
                        _ => failed(&h_entry),
                    }
                }
            }
        }

        let mut wire = build_wire(&entry, &req);
        let mut rx;
        let mut prompt_note: Option<String> = None;
        let mut pending;
        if let Some((h_entry, h_wire, h_rx, first)) = helper_stream {
            entry = h_entry;
            wire = h_wire;
            rx = h_rx;
            pending = first;
            served_role = Some(ROLE_HELPER);
        } else {
            // The fallback plan is read before the request is sent; a copy of the request is kept
            // only when there is one.
            // An advisor or judge call never moves the run to another model: its failure only
            // counts on the receipt (JA-R20, JA-R28).
            let fallback_plan = fallback
                .as_ref()
                .filter(|hook| side_entry.is_none() && hook.current().is_none())
                .and_then(|hook| (hook.source)());
            let retry_req = fallback_plan.as_ref().map(|_| req.clone());
            // Prompt size by part, on main calls only (HH-R99): side lanes, summaries, notes
            // and job steps are not the prompt the trim target is about.
            if side_lane.is_none() && host_lane == ExchangeLane::Main {
                prompt_note = Some(prompt_bytes_note(&req.messages, &req.tools));
            }
            rx = match provider
                .infer_with(req, entry.clone(), api_key, &plan, &wire)
                .await
            {
                Ok(stream) => stream,
                Err(e) => {
                    abort(&observer);
                    side_failed(&entry);
                    Self::send_error(
                        correlation_id,
                        VamErrorCode::Internal,
                        &provider_error_message(&e, had_images),
                        &tx,
                    )
                    .await;
                    return Ok(());
                }
            };
            // The first thing the provider sent. An error here came before any streamed byte: if it is
            // one a second model could cure, the task moves to the next allowlisted model, once.
            pending = rx.recv().await;
            if let (Some(Err(error)), Some(fb_plan), Some(retry_req), Some(hook)) =
                (&pending, &fallback_plan, retry_req, &fallback)
            {
                if let Some(reason) = fallback_reason(error) {
                    if let Some((next_entry, next_key)) = pick_fallback(
                        &catalog,
                        secrets.as_ref(),
                        only_model.as_deref(),
                        fb_plan,
                        &entry.model_name,
                    ) {
                        if let Some(next_provider) = make_provider(next_entry.provider.as_str()) {
                            if hook.claim(
                                &entry.model_name,
                                &next_entry.model_name,
                                fb_plan.serve_as_mock,
                            ) {
                                let next_plan = if is_downgraded(
                                    &next_entry.provider,
                                    &next_entry.model_name,
                                ) {
                                    CachePlan::implicit()
                                } else {
                                    CachePlan::for_entry(&next_entry, cache_key.clone())
                                };
                                // The fallback model gets the same image gates as the first one
                                // (RA-R26, RA-R27): a text-only model sees no `view_page` and no parts.
                                let mut retry_req = retry_req;
                                apply_image_gates(&next_entry, &mut retry_req, reader.is_some());
                                let next_wire = build_wire(&next_entry, &retry_req);
                                match next_provider
                                    .infer_with(
                                        retry_req,
                                        next_entry.clone(),
                                        next_key,
                                        &next_plan,
                                        &next_wire,
                                    )
                                    .await
                                {
                                    Ok(next_rx) => {
                                        if let Some(notify) = &hook.on_switch {
                                            notify(&ModelFallback {
                                                from: entry.model_name.clone(),
                                                to: next_entry.model_name.clone(),
                                                provider: next_entry.provider.clone(),
                                                reason,
                                            });
                                        }
                                        rx = next_rx;
                                        pending = rx.recv().await;
                                        entry = next_entry;
                                        wire = next_wire;
                                    }
                                    Err(e) => pending = Some(Err(e)),
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut last_usage: Option<vam_spec::v1::TokenUsage> = None;
        let mut saw_error = false;

        let mut seq = 0u32;
        let mut accumulated_assistant = String::new();
        let mut accumulated_tool_calls: Vec<vam_spec::v1::ToolCall> = Vec::new();
        // Reasoning stays on the host: counted, kept (cut) for `strip` and `keep`, and
        // cleared from every chunk before it is encoded for the guest.
        let mut reasoning_bytes: usize = 0;
        let mut reasoning_text = String::new();
        loop {
            let next = if pending.is_some() {
                pending.take()
            } else {
                rx.recv().await
            };
            let Some(chunk_res) = next else { break };
            match chunk_res {
                Ok(mut chunk) => {
                    if !chunk.reasoning.is_empty() {
                        reasoning_bytes += chunk.reasoning.len();
                        if reasoning_text.len() < MAX_REASONING_BUFFER {
                            reasoning_text.push_str(crate::wire::truncate_utf8(
                                &chunk.reasoning,
                                MAX_REASONING_BUFFER - reasoning_text.len(),
                            ));
                        }
                        chunk.reasoning.clear();
                        // A chunk that carried only reasoning is not a chunk for the guest.
                        if chunk.delta.is_empty()
                            && chunk.tool_calls.is_empty()
                            && chunk.usage.is_none()
                            && chunk.error.is_none()
                        {
                            continue;
                        }
                    }
                    if !chunk.delta.is_empty() {
                        accumulated_assistant.push_str(&chunk.delta);
                        if let Some(observer) = &observer {
                            observer.on_text(exchange_id, &chunk.delta);
                        }
                    }
                    accumulated_tool_calls.extend(chunk.tool_calls.clone());
                    for tc in &chunk.tool_calls {
                        println!(
                            "[broker:trace] 🤖 [LLM Decision] Tool Call -> {}({})",
                            tc.name,
                            traced_arguments(tc)
                        );
                    }

                    // Update budget post-flight if usage is reported
                    if chunk.error.is_some() {
                        saw_error = true;
                    }
                    if let Some(ref usage) = chunk.usage {
                        last_usage = Some(*usage);
                        println!(
                            "[broker:trace] 📊 [Token Usage] prompt: {}, completion: {}, total: {}",
                            usage.prompt_tokens, usage.completion_tokens, usage.total_tokens
                        );
                        total_prompt_tokens = usage.prompt_tokens as i64;
                        total_completion_tokens = usage.completion_tokens as i64;
                        total_cache = CacheTokens {
                            read: usage.cached_tokens as i64,
                            written: usage.cache_creation_tokens as i64,
                            unknown: usage.cached_tokens_unknown,
                        };
                        total_spend_micro = Some(entry.cost_micro(usage));
                        // An answer that crosses the money limit is kept: only the next
                        // call's pre-flight refuses.
                        budget.record_exchange(usage, &entry);
                    }

                    let mut chunk_payload = Vec::new();
                    chunk.encode(&mut chunk_payload).unwrap();

                    // Send as single-frame StreamChunk
                    let stream_chunk = StreamChunk {
                        seq,
                        end_of_message: false, // will send final end_of_message frame to close
                        payload: Bytes::from(chunk_payload),
                    };

                    let frame = Frame {
                        frame_type: FrameType::StreamInference,
                        correlation_id,
                        payload: stream_chunk.encode(),
                    };

                    if tx.send(frame).await.is_err() {
                        abort(&observer);
                        return Ok(());
                    }
                    seq += 1;
                }
                Err(e) => {
                    abort(&observer);
                    side_failed(&entry);
                    Self::send_error(
                        correlation_id,
                        VamErrorCode::Internal,
                        &provider_error_message(&e, had_images),
                        &tx,
                    )
                    .await;
                    return Ok(());
                }
            }
        }

        // The call was served: its tokens go to the run's kept count and its job step (HH-R75,
        // HH-R77), before the guest can send the next request.
        if let (Some(limit), Some(c), Some(usage)) = (&spend, &ceilings, last_usage.as_ref()) {
            limit.served(
                &c.run_id,
                job_step.as_deref(),
                u64::try_from(usage.prompt_tokens.max(0)).unwrap_or(0)
                    + u64::try_from(usage.completion_tokens.max(0)).unwrap_or(0),
            );
        }

        // The observer has the complete response before the guest can see the
        // stream end (decide, persist, act). A stream that carried an error is
        // not a response.
        if let Some(observer) = &observer {
            if saw_error {
                observer.on_abort(exchange_id);
            } else {
                let kept =
                    (wire.plan.thinking == ThinkingMode::Strip && reasoning_bytes > 0).then(|| {
                        crate::wire::truncate_utf8(&reasoning_text, MAX_KEPT_REASONING_BYTES)
                            .to_string()
                    });
                observer
                    .on_response(ExchangeResponse {
                        exchange_id,
                        text: accumulated_assistant.clone(),
                        tool_calls: accumulated_tool_calls.clone(),
                        usage: last_usage,
                        reasoning: kept,
                        reasoning_bytes,
                        sent_tools: sent_tools.clone(),
                    })
                    .await;
            }
        }

        // Claude: stored before the end frame goes out, so the guest's next request finds it. The provider left the reply's blocks in the host-only slot. Store the whole
        // reply for replay, and report what the API did with earlier thinking.
        let mut notes = wire.plan.notes.clone();
        let mut claude_thinking_bytes = 0usize;
        if wire.plan.claude {
            if let Some(capture) = wire.slot.take() {
                claude_thinking_bytes = thinking_bytes(&capture.blocks);
                if capture.dropped > 0 {
                    notes.push(format!("thinking_dropped:{}", capture.dropped));
                }
                if capture.downgraded {
                    notes.push("thinking_binding_downgraded".to_string());
                } else if !saw_error {
                    let calls: Vec<(String, String, String)> = accumulated_tool_calls
                        .iter()
                        .map(|c| (c.id.clone(), c.name.clone(), c.arguments.clone()))
                        .collect();
                    let kept = host_wire
                        .replies
                        .lock()
                        .map(|mut store| {
                            store.remember(&accumulated_assistant, &calls, capture.blocks)
                        })
                        .unwrap_or(true);
                    if !kept {
                        notes.push("reply_too_large".to_string());
                    }
                }
            }
        }
        let reasoning_bytes = reasoning_bytes + claude_thinking_bytes;

        // Send final empty chunk to complete stream reassembly
        let final_stream_chunk = StreamChunk {
            seq,
            end_of_message: true,
            payload: Bytes::new(),
        };

        let final_frame = Frame {
            frame_type: FrameType::StreamInference,
            correlation_id,
            payload: final_stream_chunk.encode(),
        };

        let _ = tx.send(final_frame).await;

        // `keep`: remember this reply's reasoning for the next request's assistant message.
        if wire.plan.thinking == ThinkingMode::Keep
            && !wire.plan.claude
            && !saw_error
            && !reasoning_text.is_empty()
        {
            let calls: Vec<(String, String, String)> = accumulated_tool_calls
                .iter()
                .map(|c| (c.id.clone(), c.name.clone(), c.arguments.clone()))
                .collect();
            if let Ok(mut store) = host_wire.reasoning.lock() {
                store.remember(&accumulated_assistant, &calls, &reasoning_text);
            }
        }
        // Last, so the adapter's own notes keep their places (HH-R99).
        notes.extend(prompt_note);
        let extras = CompletionExtras {
            // Set only when the model returned reasoning; events of non-thinking
            // runs stay as they were.
            reasoning_bytes: (reasoning_bytes > 0).then_some(reasoning_bytes as i64),
            reasoning_tool_markup: (reasoning_bytes > 0)
                .then(|| {
                    vam_spec::text_tool_calls::extract_tool_calls_from_text(
                        &reasoning_text,
                        &sent_tools,
                    )
                    .len() as i64
                })
                .filter(|n| *n > 0),
            reasoning_mode: (reasoning_bytes > 0 || wire.plan.thinking != ThinkingMode::Drop)
                .then(|| wire.plan.thinking.as_str().to_string()),
            adapter_notes: notes,
            resamples: (is_resample && adapter.resample_on_invalid > 0).then_some(1),
            role: match side_lane {
                Some(ExchangeLane::Advisor) => Some(ROLE_ADVISOR.to_string()),
                Some(ExchangeLane::Judge) => Some(ROLE_JUDGE.to_string()),
                _ => served_role.map(str::to_string),
            },
            review: match side_lane {
                Some(ExchangeLane::Advisor) => advisor_trigger.map(str::to_string),
                Some(ExchangeLane::Judge) => Some(
                    vam_spec::judge_advisor::parse_verdict(&accumulated_assistant)
                        .as_str()
                        .to_string(),
                ),
                _ => None,
            },
        };

        if let Some(ref cb) = completion_callback {
            let duration_ms = start_time.elapsed().as_millis() as i64;
            let tool_calls_json = captured_tool_calls_json(&accumulated_tool_calls);
            cb(
                &entry.model_name,
                &entry.provider,
                total_prompt_tokens,
                total_completion_tokens,
                duration_ms,
                total_spend_micro,
                &accumulated_assistant,
                &tool_calls_json,
                total_cache,
                &extras,
            );
        }

        Ok(())
    }

    async fn send_error(
        correlation_id: u32,
        code: VamErrorCode,
        message: &str,
        tx: &mpsc::Sender<Frame>,
    ) {
        Self::send_error_with_details(correlation_id, code, message, vec![], tx).await;
    }

    /// An error chunk that also carries details (a typed denial, HH-R73).
    async fn send_error_with_details(
        correlation_id: u32,
        code: VamErrorCode,
        message: &str,
        details: Vec<prost_types::Any>,
        tx: &mpsc::Sender<Frame>,
    ) {
        let err_chunk = InferenceResponseChunk {
            delta: String::new(),
            tool_calls: vec![],
            usage: None,
            error: Some(ErrorStatus {
                code: code as i32,
                message: message.to_string(),
                retryable: false,
                details,
            }),
            ..Default::default()
        };

        let mut payload = Vec::new();
        err_chunk.encode(&mut payload).unwrap();

        // Encode as final stream chunk
        let stream_chunk = StreamChunk {
            seq: 0,
            end_of_message: true,
            payload: Bytes::from(payload),
        };

        let frame = Frame {
            frame_type: FrameType::StreamInference,
            correlation_id,
            payload: stream_chunk.encode(),
        };

        let _ = tx.send(frame).await;
    }
}

/// A tool call's arguments as they may appear in a log line or a telemetry capture. The
/// `choose_route` arguments hold the model's free-text `why`, which stays only in the thread
/// transcript (TR-R11), so they are left out; the guest still gets the call unchanged.
fn logged_arguments(tc: &vam_spec::v1::ToolCall) -> &str {
    if tc.name == vam_spec::triage::CHOOSE_ROUTE_TOOL {
        "{}"
    } else {
        &tc.arguments
    }
}

/// [`logged_arguments`] for the log alone, which never holds a question about an app's data
/// (agent-apps UA-R93). The run's own record keeps the query.
fn traced_arguments(tc: &vam_spec::v1::ToolCall) -> std::borrow::Cow<'_, str> {
    if tc.name != USE_APP || !tc.arguments.contains("query") {
        return logged_arguments(tc).into();
    }
    let Ok(mut args) = serde_json::from_str::<serde_json::Value>(&tc.arguments) else {
        return "(left out)".into();
    };
    if let Some(query) = args.get_mut("query") {
        *query = "(left out)".into();
    }
    args.to_string().into()
}

/// The last message as the log may show it: without what `use_app` read from an app (UA-R93).
fn traced_content(messages: &[vam_spec::v1::ChatMessage]) -> &str {
    let Some(last) = messages.last() else {
        return "";
    };
    let from_an_app = last.role == "tool"
        && messages
            .iter()
            .flat_map(|m| &m.tool_calls)
            .any(|call| call.id == last.tool_call_id && call.name == USE_APP);
    if from_an_app {
        "(an answer of use_app, left out)"
    } else {
        &last.content
    }
}

const USE_APP: &str = "use_app";

/// The tool calls handed to the completion callback, which captures them to CAS and the
/// `inference.completed` preview. Empty when the turn made no call.
fn captured_tool_calls_json(calls: &[vam_spec::v1::ToolCall]) -> String {
    if calls.is_empty() {
        return String::new();
    }
    let items: Vec<serde_json::Value> = calls
        .iter()
        .map(|tc| {
            serde_json::json!({
                "id": tc.id,
                "name": tc.name,
                "arguments": logged_arguments(tc),
            })
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
}

#[cfg(test)]
mod capture_tests {
    #[test]
    fn the_output_ceiling_bounds_every_call() {
        use super::{capped_output, output_ceiling};
        assert_eq!(output_ceiling(None), None);
        assert_eq!(output_ceiling(Some("0".into())), None);
        assert_eq!(output_ceiling(Some(" 8000 ".into())), Some(8000));
        assert_eq!(capped_output(0, 8000), 8000);
        assert_eq!(capped_output(64_000, 8000), 8000);
        assert_eq!(capped_output(1007, 8000), 1007);
    }

    #[test]
    fn choose_route_arguments_stay_out_of_the_captured_tool_calls() {
        let calls = vec![
            vam_spec::v1::ToolCall {
                id: "c1".into(),
                name: "choose_route".into(),
                arguments: r#"{"route":"do","why":"private reason"}"#.into(),
            },
            vam_spec::v1::ToolCall {
                id: "c2".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"a.txt"}"#.into(),
            },
        ];
        let json = super::captured_tool_calls_json(&calls);
        assert!(!json.contains("private reason"), "{json}");
        assert!(json.contains(r#""name":"choose_route""#) && json.contains(r#""id":"c1""#));
        assert!(json.contains("a.txt"));
        assert_eq!(super::logged_arguments(&calls[0]), "{}");
        assert_eq!(super::captured_tool_calls_json(&[]), "");
    }

    /// agent-apps UA-R93: the log has neither the query nor the rows, the run's record has the query.
    #[test]
    fn a_question_about_an_apps_data_stays_out_of_the_log() {
        let call = |arguments: &str| vam_spec::v1::ToolCall {
            id: "c1".into(),
            name: super::USE_APP.into(),
            arguments: arguments.into(),
        };
        let ask = call(r#"{"app":"apps/cash","query":"SELECT secret"}"#);
        let traced = super::traced_arguments(&ask);
        assert!(traced.contains("apps/cash") && !traced.contains("secret"));
        assert!(!super::traced_arguments(&call(r#"{"query":"SELECT secret"#)).contains("secret"));
        assert!(super::captured_tool_calls_json(std::slice::from_ref(&ask)).contains("secret"));
        let press = call(r#"{"app":"apps/cash","button":"add"}"#);
        assert_eq!(super::traced_arguments(&press), press.arguments);

        let message = |role: &str, content: &str, id: &str| vam_spec::v1::ChatMessage {
            role: role.into(),
            content: content.into(),
            tool_call_id: id.into(),
            ..Default::default()
        };
        let asked = vam_spec::v1::ChatMessage {
            tool_calls: vec![ask],
            ..message("assistant", "", "")
        };
        let rows = message("tool", "tool_error: 245.5", "c1");
        assert!(!super::traced_content(&[asked.clone(), rows]).contains("245.5"));
        let other = message("tool", "a file", "c2");
        assert_eq!(super::traced_content(&[asked, other]), "a file");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use tokio::net::{UnixListener, UnixStream};
    use vam_spec::v1::{ChatMessage, ModelPreference};

    #[tokio::test]
    async fn test_broker_loopback_workflow() {
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("broker.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();

        let catalog = Arc::new(ModelCatalog::new());
        let budget = Arc::new(SessionBudget::new(None));
        let secrets = Arc::new(SimpleSecretLookup::new());

        let server = Arc::new(InferenceBrokerServer::new(catalog, budget, secrets));

        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });

        let client_stream = UnixStream::connect(&sock_path).await.unwrap();
        let (mut reader, mut writer) = tokio::io::split(client_stream);

        // 1. Prepare InferenceRequest
        let request = InferenceRequest {
            model_preference: Some(ModelPreference {
                provider: "mock".to_string(),
                model_name: "mock-model".to_string(),
                temperature: 0.7,
                top_p: 1.0,
                max_completion_tokens: 0,
            }),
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

        let mut req_payload = Vec::new();
        request.encode(&mut req_payload).unwrap();

        // Send split payloads
        let frames = split_payload(&req_payload, 101, FrameType::StreamInference);
        for frame in frames {
            frame.write_to(&mut writer).await.unwrap();
        }

        // Receive response frames
        let mut got_tool_call = false;

        loop {
            let f = Frame::read_from(&mut reader).await.unwrap();
            assert_eq!(f.frame_type, FrameType::StreamInference);
            assert_eq!(f.correlation_id, 101);

            let chunk = StreamChunk::decode(&f.payload).unwrap();
            if chunk.end_of_message {
                break;
            }

            let resp_chunk = InferenceResponseChunk::decode(chunk.payload.as_ref()).unwrap();
            if !resp_chunk.tool_calls.is_empty() {
                assert_eq!(resp_chunk.tool_calls[0].name, "echo");
                got_tool_call = true;
            }
        }

        assert!(got_tool_call);
    }

    async fn first_chunk_error(
        only_model: Option<&str>,
        model: &str,
        provider: &str,
    ) -> Option<ErrorStatus> {
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("b.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let mut server = InferenceBrokerServer::new(
            Arc::new(ModelCatalog::new()),
            Arc::new(SessionBudget::new(None)),
            Arc::new(SimpleSecretLookup::new()),
        );
        if let Some(m) = only_model {
            server = server.with_only_model(m);
        }
        let server = Arc::new(server);
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let client = UnixStream::connect(&sock_path).await.unwrap();
        let (mut reader, mut writer) = tokio::io::split(client);
        let request = InferenceRequest {
            model_preference: Some(ModelPreference {
                provider: provider.to_string(),
                model_name: model.to_string(),
                temperature: 0.0,
                top_p: 1.0,
                max_completion_tokens: 0,
            }),
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: "hi".to_string(),
                tool_calls: vec![],
                tool_call_id: String::new(),
                images: Vec::new(),
                tool_references: Vec::new(),
            }],
            tools: vec![],
            context_hint: None,
        };
        let mut payload = Vec::new();
        request.encode(&mut payload).unwrap();
        for f in split_payload(&payload, 7, FrameType::StreamInference) {
            f.write_to(&mut writer).await.unwrap();
        }
        loop {
            let f = Frame::read_from(&mut reader).await.unwrap();
            let chunk = StreamChunk::decode(&f.payload).unwrap();
            if !chunk.payload.is_empty() {
                let resp = InferenceResponseChunk::decode(chunk.payload.as_ref()).unwrap();
                if resp.error.is_some() {
                    return resp.error;
                }
            }
            if chunk.end_of_message {
                return None;
            }
        }
    }

    #[tokio::test]
    async fn only_model_refuses_other_models_before_any_provider_call() {
        // The resolved model differs from the pinned one: refused.
        let err = first_chunk_error(Some("not-mock"), "mock-model", "mock")
            .await
            .expect("refused");
        assert_eq!(err.code, VamErrorCode::PermissionDenied as i32);
        assert!(err.message.contains("only 'not-mock'"), "{}", err.message);
        // A real-provider model is refused too, with no secret lookup error.
        let err = first_chunk_error(Some("mock-model"), "gpt-4o", "openai")
            .await
            .expect("refused");
        assert_eq!(err.code, VamErrorCode::PermissionDenied as i32);
    }

    #[derive(Default)]
    struct Recording {
        events: Mutex<Vec<String>>,
        requests: Mutex<Vec<ExchangeRequest>>,
        responses: Mutex<Vec<ExchangeResponse>>,
        /// Refuse every request with a quota reason.
        refuse: bool,
        /// Error messages the guest side received.
        errors: Mutex<Vec<String>>,
    }

    impl ExchangeObserver for Recording {
        fn on_request(
            &self,
            request: ExchangeRequest,
        ) -> futures_util::future::BoxFuture<'_, Result<ExchangeLane, ExchangeRefusal>> {
            Box::pin(async move {
                self.events.lock().unwrap().push("request".into());
                self.requests.lock().unwrap().push(request);
                if self.refuse {
                    return Err(ExchangeRefusal {
                        reason: "thread_log_quota_exceeded".into(),
                        message: "the thread log is full".into(),
                    });
                }
                Ok(ExchangeLane::Main)
            })
        }

        fn on_response(
            &self,
            response: ExchangeResponse,
        ) -> futures_util::future::BoxFuture<'_, ()> {
            Box::pin(async move {
                // Slow on purpose: the final frame must wait for it.
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                self.events.lock().unwrap().push("response".into());
                self.responses.lock().unwrap().push(response);
            })
        }

        fn on_abort(&self, _exchange_id: u64) {
            self.events.lock().unwrap().push("abort".into());
        }
    }

    #[derive(Debug)]
    struct OnlyEcho;

    impl AdvertisedToolsProvider for OnlyEcho {
        fn advertised_tool_names(&self) -> Vec<String> {
            vec!["echo".to_string()]
        }
    }

    /// Sends one request and returns the events the observer had recorded when
    /// the final frame arrived.
    async fn exchange_with_observer(
        observer: Arc<Recording>,
        only_model: Option<&str>,
        tools: Vec<&str>,
    ) -> Vec<String> {
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("o.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let mut server = InferenceBrokerServer::with_advertised_tools(
            Arc::new(ModelCatalog::new()),
            Arc::new(SessionBudget::new(None)),
            Arc::new(SimpleSecretLookup::new()),
            Some(Arc::new(OnlyEcho)),
        )
        .with_exchange_observer(observer.clone());
        if let Some(m) = only_model {
            server = server.with_only_model(m);
        }
        let server = Arc::new(server);
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let client = UnixStream::connect(&sock_path).await.unwrap();
        let (mut reader, mut writer) = tokio::io::split(client);
        let request = InferenceRequest {
            model_preference: Some(ModelPreference {
                provider: "mock".to_string(),
                model_name: "mock-model".to_string(),
                temperature: 0.0,
                top_p: 1.0,
                max_completion_tokens: 0,
            }),
            messages: vec![
                ChatMessage {
                    role: "system".to_string(),
                    content: "SYS".to_string(),
                    tool_calls: vec![],
                    tool_call_id: String::new(),
                    images: Vec::new(),
                    tool_references: Vec::new(),
                },
                ChatMessage {
                    role: "user".to_string(),
                    content: "please run-echo now".to_string(),
                    tool_calls: vec![],
                    tool_call_id: String::new(),
                    images: Vec::new(),
                    tool_references: Vec::new(),
                },
            ],
            tools: tools
                .into_iter()
                .map(|name| vam_spec::v1::ToolSpec {
                    name: name.to_string(),
                    ..Default::default()
                })
                .collect(),
            context_hint: Some(vam_spec::v1::ContextHint {
                lane: vam_spec::v1::context_hint::Lane::Summary as i32,
                keep_from_index: 1,
                keep_from_msg_sha256: "abc".to_string(),
                reason: "tokens".to_string(),
            }),
        };
        let mut payload = Vec::new();
        request.encode(&mut payload).unwrap();
        for f in split_payload(&payload, 9, FrameType::StreamInference) {
            f.write_to(&mut writer).await.unwrap();
        }
        loop {
            let f = Frame::read_from(&mut reader).await.unwrap();
            let chunk = StreamChunk::decode(&f.payload).unwrap();
            if !chunk.payload.is_empty() {
                if let Ok(resp) = InferenceResponseChunk::decode(chunk.payload.as_ref()) {
                    if let Some(err) = resp.error {
                        observer.errors.lock().unwrap().push(err.message);
                    }
                }
            }
            if chunk.end_of_message {
                return observer.events.lock().unwrap().clone();
            }
        }
    }

    /// Sends a request with `tool_references` on its messages through a broker that advertises
    /// `echo` only; returns the error the guest got, if any.
    async fn reference_error(
        messages: Vec<ChatMessage>,
        tools: Vec<(&str, bool)>,
    ) -> Option<String> {
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("r.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let server = Arc::new(InferenceBrokerServer::with_advertised_tools(
            Arc::new(ModelCatalog::new()),
            Arc::new(SessionBudget::new(None)),
            Arc::new(SimpleSecretLookup::new()),
            Some(Arc::new(OnlyEcho)),
        ));
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let client = UnixStream::connect(&sock_path).await.unwrap();
        let (mut reader, mut writer) = tokio::io::split(client);
        let request = InferenceRequest {
            model_preference: Some(ModelPreference {
                provider: "mock".to_string(),
                model_name: "mock-model".to_string(),
                temperature: 0.0,
                top_p: 1.0,
                max_completion_tokens: 0,
            }),
            messages,
            tools: tools
                .into_iter()
                .map(|(name, deferred)| vam_spec::v1::ToolSpec {
                    name: name.to_string(),
                    deferred,
                    ..Default::default()
                })
                .collect(),
            context_hint: None,
        };
        let mut payload = Vec::new();
        request.encode(&mut payload).unwrap();
        for f in split_payload(&payload, 11, FrameType::StreamInference) {
            f.write_to(&mut writer).await.unwrap();
        }
        let mut error = None;
        loop {
            let f = Frame::read_from(&mut reader).await.unwrap();
            let chunk = StreamChunk::decode(&f.payload).unwrap();
            if !chunk.payload.is_empty() {
                if let Ok(resp) = InferenceResponseChunk::decode(chunk.payload.as_ref()) {
                    if let Some(err) = resp.error {
                        error = Some(err.message);
                    }
                }
            }
            if chunk.end_of_message {
                return error;
            }
        }
    }

    fn result_with(references: &[&str]) -> ChatMessage {
        ChatMessage {
            role: "tool".to_string(),
            content: "loaded".to_string(),
            tool_call_id: "c1".to_string(),
            tool_references: references.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        }
    }

    fn user_says(text: &str) -> ChatMessage {
        ChatMessage {
            role: "user".to_string(),
            content: text.to_string(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn unknown_tool_reference_is_refused() {
        // A name no tool of the request has.
        let messages = vec![user_says("hi"), result_with(&["ghost"])];
        let error = reference_error(messages, vec![("echo", false)])
            .await
            .expect("refused");
        assert!(error.starts_with("tool_references_invalid"), "{error}");
        assert!(error.contains("ghost"), "{error}");
        // A reference on a message that is not a tool result.
        let mut on_user = user_says("hi");
        on_user.tool_references = vec!["echo".to_string()];
        let error = reference_error(vec![on_user], vec![("echo", false)])
            .await
            .expect("refused");
        assert!(error.contains("tool_references"), "{error}");
        // A name the request does have passes.
        let messages = vec![user_says("hi"), result_with(&["echo"])];
        assert_eq!(
            reference_error(messages, vec![("echo", true), ("other", false)]).await,
            None
        );
    }

    #[tokio::test]
    async fn filtered_out_reference_is_refused() {
        // `secret_tool` is deferred and not advertised: the filter drops it like any other tool,
        // so a result that references it names a tool no longer in the request.
        let messages = vec![user_says("hi"), result_with(&["secret_tool"])];
        let error = reference_error(messages, vec![("echo", false), ("secret_tool", true)])
            .await
            .expect("refused");
        assert!(error.starts_with("tool_references_invalid"), "{error}");
        assert!(error.contains("secret_tool"), "{error}");
    }

    #[tokio::test]
    async fn observer_sees_the_filtered_request_and_the_response_before_the_final_frame() {
        let observer = Arc::new(Recording::default());
        let events =
            exchange_with_observer(observer.clone(), None, vec!["echo", "secret_tool"]).await;
        // The slow `on_response` had finished when the guest saw the stream end.
        assert_eq!(events, ["request", "response"]);
        let requests = observer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        // The host's tool intersect applies before the observer sees the request.
        let names: Vec<&str> = requests[0].tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["echo"]);
        assert_eq!(requests[0].messages.len(), 2);
        assert_eq!(requests[0].model.model_name, "mock-model");
        // The guest's label reaches the observer untouched; the observer verifies it.
        let hint = requests[0]
            .context_hint
            .as_ref()
            .expect("the hint is passed on");
        assert_eq!(hint.keep_from_index, 1);
        assert_eq!(hint.reason, "tokens");
        let responses = observer.responses.lock().unwrap();
        assert_eq!(responses[0].exchange_id, requests[0].exchange_id);
        assert_eq!(responses[0].tool_calls[0].name, "echo");
        // The reply is read against the list the guest sent, not the filtered one (TU-R332).
        assert_eq!(responses[0].sent_tools, ["echo", "secret_tool"]);
    }

    #[tokio::test]
    async fn an_observer_can_refuse_a_request_it_cannot_record() {
        let observer = Arc::new(Recording {
            refuse: true,
            ..Recording::default()
        });
        let events = exchange_with_observer(observer.clone(), None, vec!["echo"]).await;
        // Seen, refused, never answered: no response was recorded and the
        // guest got the typed reason instead of a model reply.
        assert_eq!(events, ["request"]);
        assert!(observer.responses.lock().unwrap().is_empty());
        let errors = observer.errors.lock().unwrap();
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0].starts_with("thread_log_quota_exceeded: "),
            "{}",
            errors[0]
        );
    }

    #[tokio::test]
    async fn a_refused_request_is_not_observed() {
        let observer = Arc::new(Recording::default());
        // The pinned model differs: the broker refuses before any provider call.
        let events = exchange_with_observer(observer.clone(), Some("not-mock"), vec![]).await;
        assert!(events.is_empty(), "{events:?}");
    }

    #[test]
    fn provider_context_limit_errors_get_one_stable_code() {
        for body in [
            "HTTP Status 400: prompt is too long: 250000 tokens > 200000",
            "HTTP Status 400: {\"error\":{\"code\":\"context_length_exceeded\"}}",
            "This model's maximum context length is 128000 tokens",
        ] {
            let e = VamInferenceError::ProviderError {
                provider: "p".into(),
                details: body.into(),
            };
            assert!(
                provider_error_message(&e, false).starts_with("context_too_long: "),
                "{body}"
            );
        }
        let other = VamInferenceError::ProviderError {
            provider: "p".into(),
            details: "HTTP Status 500: overloaded".into(),
        };
        assert!(!provider_error_message(&other, false).starts_with("context_too_long"));
    }

    #[test]
    fn a_provider_refusal_of_an_image_is_typed_only_when_the_request_had_one() {
        let err = VamInferenceError::ProviderError {
            provider: "anthropic".into(),
            details: "400: Could not process image".into(),
        };
        assert!(provider_error_message(&err, true).starts_with("image_rejected: "));
        assert!(!provider_error_message(&err, false).starts_with("image_rejected"));
        let other = VamInferenceError::ProviderError {
            provider: "anthropic".into(),
            details: "500: overloaded".into(),
        };
        assert!(!provider_error_message(&other, true).starts_with("image_rejected"));
    }

    #[tokio::test]
    async fn only_model_serves_the_pinned_model() {
        assert!(first_chunk_error(Some("mock-model"), "mock-model", "mock")
            .await
            .is_none());
        assert!(first_chunk_error(None, "mock-model", "mock")
            .await
            .is_none());
    }

    /// A one-shot HTTP server: records the request body, answers `reply`.
    async fn fake_provider(
        reply: String,
    ) -> (u16, tokio::sync::oneshot::Receiver<serde_json::Value>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let body = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                if buf.len() >= end + 4 + len {
                    break buf[end + 4..end + 4 + len].to_vec();
                }
            };
            let _ = tx.send(serde_json::from_slice(&body).unwrap());
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.len(),
                reply
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        });
        (port, rx)
    }

    #[tokio::test]
    async fn the_host_key_reaches_the_provider_and_cost_uses_cache_prices() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1000,\"completion_tokens\":10,\"prompt_tokens_details\":{\"cached_tokens\":800}}}\n\n\
data: [DONE]\n\n";
        let (port, body_rx) = fake_provider(sse.to_string()).await;

        let mut catalog = ModelCatalog::new();
        catalog.add_entry(crate::catalog::ModelCatalogEntry {
            provider: "openai".to_string(),
            model_name: "cache-key-test".to_string(),
            endpoint: format!("http://127.0.0.1:{port}"),
            secret_ref: "openai/api-key".to_string(),
            price_prompt_micro: 1_000_000,
            price_completion_micro: 2_000_000,
            price_cache_read_micro: 100_000,
            cache_mode: crate::cache::CacheMode::PromptKey,
            cache_retention: crate::cache::CacheRetention::Long,
            ..Default::default()
        });
        let entry = catalog.get("cache-key-test").unwrap().clone();
        let secrets = Arc::new(SimpleSecretLookup::new());
        secrets.insert("openai/api-key", "k");
        let budget = Arc::new(SessionBudget::new(None));
        let host_key = CacheKey::derive("owner", "agent-digest", "thread");
        let key_for_source = host_key.clone();
        let server = Arc::new(
            InferenceBrokerServer::new(Arc::new(catalog), budget.clone(), secrets)
                .with_cache_key_source(Arc::new(move || Some(key_for_source.clone()))),
        );

        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("b.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let client = UnixStream::connect(&sock_path).await.unwrap();
        let (mut reader, mut writer) = tokio::io::split(client);
        // The guest tries to steer the cache: its text and hint carry cache words.
        let request = InferenceRequest {
            model_preference: Some(ModelPreference {
                provider: "openai".to_string(),
                model_name: "cache-key-test".to_string(),
                temperature: 0.0,
                top_p: 1.0,
                max_completion_tokens: 0,
            }),
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: "prompt_cache_key=attacker cache_control".to_string(),
                tool_calls: vec![],
                tool_call_id: String::new(),
                images: Vec::new(),
                tool_references: Vec::new(),
            }],
            tools: vec![],
            context_hint: Some(vam_spec::v1::ContextHint {
                lane: vam_spec::v1::context_hint::Lane::Main as i32,
                keep_from_index: 0,
                keep_from_msg_sha256: "prompt_cache_key".to_string(),
                reason: "tokens".to_string(),
            }),
        };
        let mut payload = Vec::new();
        request.encode(&mut payload).unwrap();
        for f in split_payload(&payload, 9, FrameType::StreamInference) {
            f.write_to(&mut writer).await.unwrap();
        }
        let mut usage = None;
        loop {
            let f = Frame::read_from(&mut reader).await.unwrap();
            let chunk = StreamChunk::decode(&f.payload).unwrap();
            if !chunk.payload.is_empty() {
                let resp = InferenceResponseChunk::decode(chunk.payload.as_ref()).unwrap();
                assert!(resp.error.is_none(), "{:?}", resp.error);
                if resp.usage.is_some() {
                    usage = resp.usage;
                }
            }
            if chunk.end_of_message {
                break;
            }
        }

        let body = body_rx.await.unwrap();
        assert_eq!(body["prompt_cache_key"], host_key.as_str());
        assert_eq!(body["prompt_cache_retention"], "24h");
        assert!(!host_key.as_str().contains("owner"));

        let usage = usage.expect("usage reached the guest");
        assert_eq!(usage.cached_tokens, 800);
        assert!(!usage.cached_tokens_unknown);
        // 200 uncached x $1 + 800 read x $0.10 + 10 out x $2, in micro-USD.
        assert_eq!(entry.cost_micro(&usage), 200 + 80 + 20);
        assert_eq!(budget.get_accumulated_cost(), 300);
    }

    // ---- reasoning stays on the host (H-1.4) and harness options (H-1.5) ----

    /// Serves one SSE reply per connection, in order; sends each request body.
    async fn serve_replies(
        replies: Vec<String>,
    ) -> (u16, tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            for reply in replies {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let body = loop {
                    let n = socket.read(&mut chunk).await.unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if buf.len() >= end + 4 + len {
                        break buf[end + 4..end + 4 + len].to_vec();
                    }
                };
                let _ = tx.send(serde_json::from_slice(&body).unwrap());
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.len(),
                    reply
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (port, rx)
    }

    #[derive(Default)]
    struct Capture {
        responses: Mutex<Vec<ExchangeResponse>>,
        /// The messages of each request the observer saw.
        seen: Mutex<Vec<Vec<ChatMessage>>>,
        /// The lane the observer answers; `None` is `Main`.
        lane: Mutex<Option<ExchangeLane>>,
    }

    impl ExchangeObserver for Capture {
        fn on_request(
            &self,
            request: ExchangeRequest,
        ) -> futures_util::future::BoxFuture<'_, Result<ExchangeLane, ExchangeRefusal>> {
            self.seen.lock().unwrap().push(request.messages);
            let lane = self.lane.lock().unwrap().unwrap_or(ExchangeLane::Main);
            Box::pin(async move { Ok(lane) })
        }
        fn on_response(
            &self,
            response: ExchangeResponse,
        ) -> futures_util::future::BoxFuture<'_, ()> {
            self.responses.lock().unwrap().push(response);
            Box::pin(async {})
        }
        fn on_abort(&self, _exchange_id: u64) {}
    }

    struct Rig {
        reader: tokio::io::ReadHalf<UnixStream>,
        writer: tokio::io::WriteHalf<UnixStream>,
        adapter: Arc<Mutex<vam_spec::harness::Adapter>>,
        extras: Arc<Mutex<Vec<CompletionExtras>>>,
        observer: Arc<Capture>,
        next_id: u32,
        model: (&'static str, &'static str),
        hint: Option<vam_spec::v1::ContextHint>,
        _dir: tempfile::TempDir,
    }

    fn think_entry(port: u16, tool_choice: bool) -> crate::catalog::ModelCatalogEntry {
        crate::catalog::ModelCatalogEntry {
            provider: "openai".to_string(),
            model_name: "think-test".to_string(),
            endpoint: format!("http://127.0.0.1:{port}"),
            secret_ref: "openai/api-key".to_string(),
            context_window: 100_000,
            supports_tools: true,
            adapter: Some(crate::catalog::AdapterSpec {
                reasoning_field: "reasoning_content".to_string(),
                thinking: "strip".to_string(),
                thinking_off: r#"{"enable_thinking":false}"#.to_string(),
                tool_choice,
                effort_field: String::new(),
            }),
            ..Default::default()
        }
    }

    async fn rig(entry: crate::catalog::ModelCatalogEntry, thinking: &str) -> Rig {
        rig_with_note(entry, thinking, None).await
    }

    async fn rig_with_note(
        entry: crate::catalog::ModelCatalogEntry,
        thinking: &str,
        note: Option<LedgerNoteSource>,
    ) -> Rig {
        rig_with_notes(entry, thinking, note, None).await
    }

    async fn rig_with_notes(
        entry: crate::catalog::ModelCatalogEntry,
        thinking: &str,
        board: Option<LedgerNoteSource>,
        memory: Option<MemoryNoteSource>,
    ) -> Rig {
        rig_server(entry, thinking, |mut server| {
            if let Some(board) = board {
                server = server.with_ledger_note_source(board);
            }
            if let Some(memory) = memory {
                server = server.with_memory_note_source(memory);
            }
            server
        })
        .await
    }

    async fn rig_server(
        entry: crate::catalog::ModelCatalogEntry,
        thinking: &str,
        set_up: impl FnOnce(InferenceBrokerServer) -> InferenceBrokerServer,
    ) -> Rig {
        let mut catalog = ModelCatalog::new();
        catalog.add_entry(entry);
        let secrets = Arc::new(SimpleSecretLookup::new());
        secrets.insert("openai/api-key", "k");
        let adapter = Arc::new(Mutex::new(vam_spec::harness::Adapter {
            thinking: thinking.to_string(),
            ..Default::default()
        }));
        let extras: Arc<Mutex<Vec<CompletionExtras>>> = Arc::default();
        let observer = Arc::new(Capture::default());
        let (a, e) = (adapter.clone(), extras.clone());
        let mut server = InferenceBrokerServer::new(
            Arc::new(catalog),
            Arc::new(SessionBudget::new(None)),
            secrets,
        )
        .with_harness_source(Arc::new(move || a.lock().unwrap().clone()))
        .with_completion_callback(Arc::new(move |_, _, _, _, _, _, _, _, _, x| {
            e.lock().unwrap().push(x.clone());
        }))
        .with_exchange_observer(observer.clone());
        server = set_up(server);
        let server = Arc::new(server);
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("t.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let (reader, writer) = tokio::io::split(UnixStream::connect(&sock_path).await.unwrap());
        Rig {
            reader,
            writer,
            adapter,
            extras,
            observer,
            next_id: 1,
            model: ("openai", "think-test"),
            hint: None,
            _dir: dir,
        }
    }

    impl Rig {
        /// Sends one request; returns every payload frame the guest received.
        async fn ask(&mut self, messages: Vec<ChatMessage>, tools: &[&str]) -> Vec<Vec<u8>> {
            let request = InferenceRequest {
                model_preference: Some(ModelPreference {
                    provider: self.model.0.to_string(),
                    model_name: self.model.1.to_string(),
                    temperature: 0.0,
                    top_p: 1.0,
                    max_completion_tokens: 0,
                }),
                messages,
                tools: tools
                    .iter()
                    .map(|n| vam_spec::v1::ToolSpec {
                        name: n.to_string(),
                        ..Default::default()
                    })
                    .collect(),
                context_hint: self.hint.clone(),
            };
            let mut payload = Vec::new();
            request.encode(&mut payload).unwrap();
            self.next_id += 1;
            for f in split_payload(&payload, self.next_id, FrameType::StreamInference) {
                f.write_to(&mut self.writer).await.unwrap();
            }
            let mut frames = Vec::new();
            loop {
                let f = Frame::read_from(&mut self.reader).await.unwrap();
                let chunk = StreamChunk::decode(&f.payload).unwrap();
                if chunk.end_of_message {
                    return frames;
                }
                let resp = InferenceResponseChunk::decode(chunk.payload.as_ref()).unwrap();
                assert!(resp.error.is_none(), "{:?}", resp.error);
                frames.push(chunk.payload.to_vec());
            }
        }
    }

    fn user(text: &str) -> ChatMessage {
        ChatMessage {
            role: "user".to_string(),
            content: text.to_string(),
            tool_calls: vec![],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    fn contains(haystack: &[u8], needle: &str) -> bool {
        haystack
            .windows(needle.len())
            .any(|w| w == needle.as_bytes())
    }

    fn sse(reasoning: &str, text: &str, call: Option<&str>) -> String {
        let mut out = String::new();
        if !reasoning.is_empty() {
            out.push_str(&format!(
                "data: {}\n\n",
                serde_json::json!({"choices":[{"delta":{"reasoning_content": reasoning}}]})
            ));
        }
        if !text.is_empty() {
            out.push_str(&format!(
                "data: {}\n\n",
                serde_json::json!({"choices":[{"delta":{"content": text}}]})
            ));
        }
        if let Some(id) = call {
            out.push_str(&format!(
                "data: {}\n\n",
                serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":id,"function":{"name":"read_file","arguments":"{}"}}]}}]})
            ));
        }
        out.push_str(
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\ndata: [DONE]\n\n",
        );
        out
    }

    #[tokio::test]
    async fn reasoning_never_reaches_the_guest_and_is_recorded_under_every_mode() {
        let reasoning = "SECRET-R {\"name\":\"read_file\",\"arguments\":{}} end";
        for mode in ["drop", "strip", "off", "catalog"] {
            let (port, mut bodies) = serve_replies(vec![sse(reasoning, "ok", None)]).await;
            let mut rig = rig(think_entry(port, true), mode).await;
            let frames = rig.ask(vec![user("hi")], &[]).await;
            // Guest frames: the text and the usage, nothing else, and no reasoning bytes.
            assert!(frames.iter().all(|f| !contains(f, "SECRET-R")), "{mode}");
            let decoded: Vec<_> = frames
                .iter()
                .map(|f| InferenceResponseChunk::decode(f.as_slice()).unwrap())
                .collect();
            assert!(decoded.iter().all(|c| c.reasoning.is_empty()), "{mode}");
            assert_eq!(decoded.len(), 2, "{mode}");
            assert_eq!(decoded[0].delta, "ok");
            // The next request never carries it (nothing to re-attach under these modes).
            assert!(!bodies
                .recv()
                .await
                .unwrap()
                .to_string()
                .contains("SECRET-R"));
            let extras = rig.extras.lock().unwrap().clone();
            assert_eq!(extras.len(), 1);
            assert_eq!(
                extras[0].reasoning_bytes,
                Some(reasoning.len() as i64),
                "{mode}"
            );
            assert_eq!(extras[0].reasoning_tool_markup, Some(1), "{mode}");
            // `catalog` on this entry means strip.
            let want = if mode == "catalog" { "strip" } else { mode };
            assert_eq!(extras[0].reasoning_mode.as_deref(), Some(want));
            // Only strip hands the text to the recorder.
            let kept = rig.observer.responses.lock().unwrap()[0].reasoning.clone();
            assert_eq!(kept.is_some(), want == "strip", "{mode}");
            if let Some(kept) = kept {
                assert_eq!(kept, reasoning);
            }
        }
    }

    // ---- ledger views LV2: the host plan note ----

    fn body_text(body: &serde_json::Value) -> String {
        body.to_string()
    }

    #[tokio::test]
    async fn the_host_note_is_appended_after_the_observer() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let note: LedgerNoteSource = Arc::new(|| {
            Ok(Some(
                "Board v1 (from vamd):\n1. [pending] water-ferns (self)".into(),
            ))
        });
        let mut rig = rig_with_note(think_entry(port, true), "drop", Some(note)).await;
        rig.ask(vec![user("hi")], &[]).await;
        let body = body_text(&bodies.recv().await.unwrap());
        assert!(body.contains("Board v1 (from vamd)"), "{body}");
        assert!(
            body.contains(vam_spec::compaction::NOTE_LABEL.trim_end()),
            "{body}"
        );
        // The observer saw the guest's request only: the note is never recorded.
        let seen = rig.observer.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].iter().all(|m| !m.content.contains("from vamd")));
    }

    #[tokio::test]
    async fn no_host_note_on_side_lanes() {
        for lane in [ExchangeLane::Summary, ExchangeLane::Note] {
            let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
            let note: LedgerNoteSource = Arc::new(|| Ok(Some("Board v1 (from vamd):".into())));
            let mut rig = rig_with_note(think_entry(port, true), "drop", Some(note)).await;
            *rig.observer.lane.lock().unwrap() = Some(lane);
            rig.ask(vec![user("hi")], &[]).await;
            let body = body_text(&bodies.recv().await.unwrap());
            assert!(!body.contains("from vamd"), "{lane:?}: {body}");
        }
        // A run with the switch off (the source answers None) gets no note either.
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let note: LedgerNoteSource = Arc::new(|| Ok(None));
        let mut rig = rig_with_note(think_entry(port, true), "drop", Some(note)).await;
        rig.ask(vec![user("hi")], &[]).await;
        assert!(!body_text(&bodies.recv().await.unwrap()).contains("Harness reminder"));
    }

    #[tokio::test]
    async fn no_host_note_on_job_requests() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let note: LedgerNoteSource = Arc::new(|| Ok(Some("Board v1 (from vamd):".into())));
        let mut rig = rig_with_note(think_entry(port, true), "drop", Some(note)).await;
        *rig.observer.lane.lock().unwrap() = Some(ExchangeLane::Job);
        rig.ask(vec![user("Do step 1 only")], &[]).await;
        let body = body_text(&bodies.recv().await.unwrap());
        assert!(!body.contains("from vamd"), "{body}");
        // A recognised job step is served on the run's model and counted under `job` (LV-R25).
        assert_eq!(
            rig.extras.lock().unwrap()[0].role.as_deref(),
            Some(ROLE_JOB)
        );
    }

    #[tokio::test]
    async fn a_job_label_the_host_did_not_record_is_refused() {
        let mut request = role_request(FIRST, false);
        request.context_hint = Some(vam_spec::v1::ContextHint {
            lane: vam_spec::v1::context_hint::Lane::Job as i32,
            reason: "1".into(),
            ..Default::default()
        });
        // The observer answers Main: the label was not recognised, so nothing is served.
        let (text, error, _, _) = role_run(
            r#"{"text": "from the helper"}"#,
            Some(plan_with_helper()),
            Some(ExchangeLane::Main),
            request.clone(),
        )
        .await;
        let error = error.expect("refused");
        assert!(
            error.message.contains("did not recognise this job step"),
            "{}",
            error.message
        );
        assert!(text.is_empty());
        // Recognised, it is served.
        let (text, error, role, _) = role_run(
            r#"{"text": "from the helper"}"#,
            Some(plan_with_helper()),
            Some(ExchangeLane::Job),
            request,
        )
        .await;
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text, "from the main model");
        assert_eq!(role.as_deref(), Some(ROLE_JOB));
    }

    #[tokio::test]
    async fn a_failed_note_sends_the_request_unchanged() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let note: LedgerNoteSource = Arc::new(|| Err("store unavailable".into()));
        let mut rig = rig_with_note(think_entry(port, true), "drop", Some(note)).await;
        let frames = rig.ask(vec![user("hi")], &[]).await;
        assert!(!frames.is_empty());
        let body = body_text(&bodies.recv().await.unwrap());
        assert!(
            body.contains("hi") && !body.contains("Harness reminder"),
            "{body}"
        );
    }

    // ---- the memory note ----

    const MEMORY: &str = "Remembered: the person likes tables.";

    fn memory_note() -> MemoryNoteSource {
        Arc::new(|| Ok(Some(MEMORY.to_string())))
    }

    fn board_note() -> LedgerNoteSource {
        Arc::new(|| Ok(Some("Board v1 (from vamd):".into())))
    }

    /// The text of each message of one body.
    fn contents(body: &serde_json::Value) -> Vec<String> {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn hint(lane: vam_spec::v1::context_hint::Lane, reason: &str) -> vam_spec::v1::ContextHint {
        vam_spec::v1::ContextHint {
            lane: lane as i32,
            reason: reason.to_string(),
            ..Default::default()
        }
    }

    /// The one body a request on `rig` sends to `bodies`.
    async fn one_body(
        mut rig: Rig,
        bodies: &mut tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    ) -> serde_json::Value {
        rig.ask(vec![user("hi")], &[]).await;
        bodies.recv().await.unwrap()
    }

    #[tokio::test]
    async fn the_memory_note_is_added_after_the_observer() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let mut rig =
            rig_with_notes(think_entry(port, true), "drop", None, Some(memory_note())).await;
        rig.ask(vec![user("hi")], &[]).await;
        let body = bodies.recv().await.unwrap();
        assert_eq!(contents(&body), ["hi", MEMORY]);
        assert_eq!(body["messages"][1]["role"], "user");
        let seen = rig.observer.seen.lock().unwrap().clone();
        assert!(seen[0].iter().all(|m| !m.content.contains(MEMORY)));

        // With no stored lines the body is the one of a run with no source.
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let none: MemoryNoteSource = Arc::new(|| Ok(None));
        let rig = rig_with_notes(think_entry(port, true), "drop", None, Some(none)).await;
        let with_source = one_body(rig, &mut bodies).await;
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let rig = rig_with_notes(think_entry(port, true), "drop", None, None).await;
        assert_eq!(with_source, one_body(rig, &mut bodies).await);
    }

    #[tokio::test]
    async fn memories_come_before_the_plan_note() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let rig = rig_with_notes(
            think_entry(port, true),
            "drop",
            Some(board_note()),
            Some(memory_note()),
        )
        .await;
        let sent = contents(&one_body(rig, &mut bodies).await);
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert_eq!(sent[1], MEMORY);
        assert!(sent[2].contains("from vamd"), "{sent:?}");
    }

    #[tokio::test]
    async fn the_moving_mark_counts_the_hosts_notes() {
        // The messages that carry a cache mark, on an entry with explicit breakpoints.
        async fn marked(memory: Option<MemoryNoteSource>) -> (Vec<bool>, serde_json::Value) {
            let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
            let mut entry = think_entry(port, true);
            entry.provider = "openrouter".to_string();
            entry.cache_mode = crate::cache::CacheMode::ExplicitBreakpoints;
            let mut rig = rig_with_notes(entry, "drop", Some(board_note()), memory).await;
            rig.model = ("openrouter", "think-test");
            let body = one_body(rig, &mut bodies).await;
            let marks = body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["content"][0].get("cache_control").is_some())
                .collect();
            (marks, body)
        }

        // Memory and plan note: the mark is before both.
        let (marks, body) = marked(Some(memory_note())).await;
        assert_eq!(marks, [true, false, false], "{body}");
        // The plan note alone is not counted: the body is the one without memories, with the
        // mark on the note.
        let (marks, body) = marked(None).await;
        assert_eq!(marks, [false, true], "{body}");
        assert_eq!(body["messages"][0]["content"], "hi");
        let empty: MemoryNoteSource = Arc::new(|| Ok(None));
        assert_eq!(marked(Some(empty)).await.1, body);
    }

    #[tokio::test]
    async fn memories_come_before_the_guests_todo_note() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let mut rig = rig_with_notes(
            think_entry(port, true),
            "drop",
            Some(board_note()),
            Some(memory_note()),
        )
        .await;
        *rig.observer.lane.lock().unwrap() = Some(ExchangeLane::Note);
        rig.hint = Some(hint(vam_spec::v1::context_hint::Lane::Note, ""));
        let todo = vam_spec::compaction::recitation_note("1. read");
        rig.ask(vec![user("hi"), todo.clone()], &[]).await;
        let sent = contents(&bodies.recv().await.unwrap());
        assert_eq!(sent, ["hi", MEMORY, todo.content.as_str()]);
    }

    #[tokio::test]
    async fn a_resample_carries_the_same_memory_note() {
        let (port, mut bodies) =
            serve_replies(vec![sse("", "ok", None), sse("", "ok", None)]).await;
        let mut rig = rig_with_notes(
            think_entry(port, true),
            "drop",
            Some(board_note()),
            Some(memory_note()),
        )
        .await;
        rig.ask(vec![user("hi")], &[]).await;
        let first = contents(&bodies.recv().await.unwrap());
        rig.hint = Some(hint(
            vam_spec::v1::context_hint::Lane::Main,
            vam_spec::compaction::REASON_RESAMPLE,
        ));
        rig.ask(vec![user("hi")], &[]).await;
        let again = contents(&bodies.recv().await.unwrap());
        assert_eq!(again, first[..2]);
        assert_eq!(again[1], MEMORY);

        // A fallback model gets the same note: the second model answers only when it is there.
        let script: crate::mock_script::MockScript = serde_json::from_str(&format!(
            r#"{{"id": "fb", "rules": [
                {{"when": {{"model": "{FIRST}"}}, "reply": {{"fail": {{"status": 503}}}}}},
                {{"when": {{"model": "{SECOND}", "anyContains": "{MEMORY}"}},
                  "reply": {{"text": "from the second"}}}}
            ]}}"#
        ))
        .unwrap();
        let scripts = Arc::new(MockScripts::from_scripts(vec![script]).unwrap());
        let mut rig = rig_server(think_entry(port, true), "drop", |server| {
            server
                .with_mock_scripts(scripts)
                .with_memory_note_source(memory_note())
                .with_fallback(Arc::new(|| Some(allowlist_plan())), None)
        })
        .await;
        rig.model = ("mock", FIRST);
        rig.hint = Some(hint(
            vam_spec::v1::context_hint::Lane::Main,
            vam_spec::compaction::REASON_RESAMPLE,
        ));
        let frames = rig.ask(vec![user("mock-script:fb hi")], &[]).await;
        let text: String = frames
            .iter()
            .map(|f| InferenceResponseChunk::decode(f.as_slice()).unwrap().delta)
            .collect();
        assert_eq!(text, "from the second");
    }

    #[tokio::test]
    async fn no_memory_note_on_side_lanes() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        let source: MemoryNoteSource = Arc::new(move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(MEMORY.to_string()))
        });
        for lane in [ExchangeLane::Summary, ExchangeLane::Job] {
            let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
            let rig =
                rig_with_notes(think_entry(port, true), "drop", None, Some(source.clone())).await;
            *rig.observer.lane.lock().unwrap() = Some(lane);
            assert_eq!(contents(&one_body(rig, &mut bodies).await), ["hi"]);
        }
        // A summary request the host answered Main for, as when it could not record it.
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let mut rig =
            rig_with_notes(think_entry(port, true), "drop", None, Some(source.clone())).await;
        rig.hint = Some(hint(vam_spec::v1::context_hint::Lane::Summary, ""));
        assert_eq!(contents(&one_body(rig, &mut bodies).await), ["hi"]);
        for (lane, side) in [
            (
                ExchangeLane::Advisor,
                vam_spec::v1::context_hint::Lane::Advisor,
            ),
            (ExchangeLane::Judge, vam_spec::v1::context_hint::Lane::Judge),
        ] {
            let (out, _) = role_run_noted(
                r#"{"text": "advice"}"#,
                Some(RoleLookup::Plan(plan_with_advisor(Some(HELPER)))),
                Some(lane),
                vec![side_request(side, "stuck\nTrigger: repair")],
                Some(source.clone()),
            )
            .await;
            assert!(out[0].1.is_none(), "{lane:?}: {:?}", out[0].1);
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn an_unreadable_memory_note_sends_the_request_unchanged() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let broken: MemoryNoteSource = Arc::new(|| Err("store unavailable".into()));
        let rig = rig_with_notes(think_entry(port, true), "drop", None, Some(broken)).await;
        assert_eq!(contents(&one_body(rig, &mut bodies).await), ["hi"]);
    }

    /// The extras without the prompt size note every main call carries (HH-R99).
    fn without_prompt_note(mut e: CompletionExtras) -> CompletionExtras {
        e.adapter_notes
            .retain(|n| !n.starts_with(PROMPT_BYTES_NOTE));
        e
    }

    #[test]
    fn prompt_bytes_note_splits_system_tools_and_history() {
        let mut sys = user("You are a tester.");
        sys.role = "system".into();
        let mut call = user("");
        call.role = "assistant".into();
        call.tool_calls = vec![vam_spec::v1::ToolCall {
            id: "c1".into(),
            name: "read_file".into(),
            arguments: "{\"path\":\"a\"}".into(),
        }];
        let tool = vam_spec::v1::ToolSpec {
            name: "read_file".into(),
            description: "Reads".into(),
            input_schema_json: "{}".into(),
            ..Default::default()
        };
        let note = prompt_bytes_note(&[sys, user("hi"), call], &[tool]);
        // system 17; tools 9 + 5 + 2; history 2 + (9 + 12).
        assert_eq!(note, "prompt_bytes:17,16,23");
    }

    #[tokio::test]
    async fn main_call_notes_prompt_bytes_by_part() {
        let (port, _bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let mut rig = rig(think_entry(port, true), "drop").await;
        rig.ask(vec![user("hello")], &["read_file"]).await;
        let notes = rig.extras.lock().unwrap()[0].adapter_notes.clone();
        let prompt: Vec<&String> = notes
            .iter()
            .filter(|n| n.starts_with(PROMPT_BYTES_NOTE))
            .collect();
        assert_eq!(prompt.len(), 1, "{notes:?}");
        let parts: Vec<u64> = prompt[0][PROMPT_BYTES_NOTE.len()..]
            .split(',')
            .map(|p| p.parse().unwrap())
            .collect();
        assert_eq!(parts.len(), 3);
        assert!(parts[1] > 0, "the offered tool counts: {notes:?}");
        assert_eq!(parts[2], 5, "history is the user's hello: {notes:?}");
    }

    #[tokio::test]
    async fn a_reply_without_reasoning_and_default_options_adds_nothing() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let mut rig = rig(think_entry(port, true), "drop").await;
        rig.ask(vec![user("hi")], &[]).await;
        let got = rig.extras.lock().unwrap()[0].clone();
        // The one note every main call carries is its prompt size (HH-R99).
        assert_eq!(got.adapter_notes, vec!["prompt_bytes:0,0,2".to_string()]);
        assert_eq!(without_prompt_note(got), CompletionExtras::default());
        let body = bodies.recv().await.unwrap();
        for key in ["tool_choice", "enable_thinking", "reasoning_effort"] {
            assert!(body.get(key).is_none(), "{key}");
        }
    }

    #[tokio::test]
    async fn keep_reattaches_reasoning_on_the_host_when_the_next_request_is_built() {
        let (port, mut bodies) = serve_replies(vec![
            sse("R-ONE", "", Some("call_1")),
            sse("", "done", None),
            sse("", "again", None),
        ])
        .await;
        let mut rig = rig(think_entry(port, true), "keep").await;
        let first = rig.ask(vec![user("go")], &["read_file"]).await;
        assert!(first.iter().all(|f| !contains(f, "R-ONE")));
        assert!(!bodies.recv().await.unwrap().to_string().contains("R-ONE"));

        // The guest builds the next request from its own copy: no reasoning in it.
        let assistant = ChatMessage {
            role: "assistant".to_string(),
            content: String::new(),
            tool_calls: vec![vam_spec::v1::ToolCall {
                id: "call_1".to_string(),
                name: "read_file".to_string(),
                arguments: "{}".to_string(),
            }],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        };
        let tool = ChatMessage {
            role: "tool".to_string(),
            content: "contents".to_string(),
            tool_calls: vec![],
            tool_call_id: "call_1".to_string(),
            images: Vec::new(),
            tool_references: Vec::new(),
        };
        let second = rig
            .ask(
                vec![user("go"), assistant.clone(), tool.clone()],
                &["read_file"],
            )
            .await;
        assert!(second.iter().all(|f| !contains(f, "R-ONE")));
        let body = bodies.recv().await.unwrap();
        assert_eq!(body["messages"][1]["reasoning_content"], "R-ONE");
        assert_eq!(
            rig.extras.lock().unwrap()[1].reasoning_mode.as_deref(),
            Some("keep")
        );

        // A tool call the broker never saw has nothing to re-attach: recorded.
        let mut stranger = assistant;
        stranger.tool_calls[0].id = "call_x".to_string();
        rig.ask(vec![user("go"), stranger, tool], &["read_file"])
            .await;
        let body = bodies.recv().await.unwrap();
        assert!(body["messages"][1].get("reasoning_content").is_none());
        assert_eq!(
            without_prompt_note(rig.extras.lock().unwrap()[2].clone()).adapter_notes,
            vec!["reasoning_missing:1".to_string()]
        );
    }

    #[tokio::test]
    async fn a_resample_is_counted_only_when_the_run_has_the_switch() {
        let (port, _bodies) = serve_replies(vec![
            sse("", "a", None),
            sse("", "b", None),
            sse("", "c", None),
            sse("", "d", None),
        ])
        .await;
        let mut rig = rig(think_entry(port, true), "drop").await;
        // No label: nothing recorded.
        rig.ask(vec![user("hi")], &[]).await;
        // Labelled, switch off: refused, nothing recorded.
        rig.hint = Some(vam_spec::v1::ContextHint {
            lane: vam_spec::v1::context_hint::Lane::Main as i32,
            reason: "resample".to_string(),
            ..Default::default()
        });
        rig.ask(vec![user("hi")], &[]).await;
        // Labelled, switch on: one resample, on either lane.
        rig.adapter.lock().unwrap().resample_on_invalid = 1;
        rig.ask(vec![user("hi")], &[]).await;
        let extras = rig.extras.lock().unwrap().clone();
        assert_eq!(
            extras.iter().map(|x| x.resamples).collect::<Vec<_>>(),
            vec![None, None, Some(1)]
        );
    }

    #[tokio::test]
    async fn tool_choice_follows_the_run_and_the_entry_and_unsupported_is_recorded() {
        for (supported, want_sent) in [(true, true), (false, false)] {
            let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
            let mut rig = rig(think_entry(port, supported), "drop").await;
            rig.adapter.lock().unwrap().tool_choice = "required".to_string();
            rig.ask(vec![user("hi")], &["read_file"]).await;
            let body = bodies.recv().await.unwrap();
            assert_eq!(body.get("tool_choice").is_some(), want_sent);
            let notes = without_prompt_note(rig.extras.lock().unwrap()[0].clone()).adapter_notes;
            assert_eq!(notes.is_empty(), want_sent, "{notes:?}");
        }
    }

    #[tokio::test]
    async fn off_sends_the_entry_fragment() {
        let (port, mut bodies) = serve_replies(vec![sse("", "ok", None)]).await;
        let mut rig = rig(think_entry(port, true), "off").await;
        rig.ask(vec![user("hi")], &[]).await;
        assert_eq!(bodies.recv().await.unwrap()["enable_thinking"], false);
    }

    #[tokio::test]
    async fn the_mock_model_streams_scripted_reasoning_through_the_same_step() {
        let scripts = MockScripts::from_scripts(vec![serde_json::from_str(
            r#"{"id":"t","rules":[{"reply":{"reasoning":"mock-secret-3","text":"hi"}}]}"#,
        )
        .unwrap()])
        .unwrap();
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("m.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let extras: Arc<Mutex<Vec<CompletionExtras>>> = Arc::default();
        let e = extras.clone();
        let server = Arc::new(
            InferenceBrokerServer::new(
                Arc::new(ModelCatalog::new()),
                Arc::new(SessionBudget::new(None)),
                Arc::new(SimpleSecretLookup::new()),
            )
            .with_mock_scripts(Arc::new(scripts))
            .with_completion_callback(Arc::new(move |_, _, _, _, _, _, _, _, _, x| {
                e.lock().unwrap().push(x.clone());
            })),
        );
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let (reader, writer) = tokio::io::split(UnixStream::connect(&sock_path).await.unwrap());
        let mut rig = Rig {
            reader,
            writer,
            adapter: Arc::default(),
            extras: extras.clone(),
            observer: Arc::default(),
            next_id: 1,
            model: ("mock", "mock-model"),
            hint: None,
            _dir: dir,
        };
        let frames = rig
            .ask(
                vec![ChatMessage {
                    role: "system".to_string(),
                    content: "mock-script:t".to_string(),
                    tool_calls: vec![],
                    tool_call_id: String::new(),
                    images: Vec::new(),
                    tool_references: Vec::new(),
                }],
                &[],
            )
            .await;
        assert!(frames.iter().all(|f| !contains(f, "mock-secret-3")));
        assert_eq!(extras.lock().unwrap()[0].reasoning_bytes, Some(13));
    }

    #[test]
    fn image_gates_strip_view_page_and_parts_for_a_text_only_entry() {
        let mut req = InferenceRequest {
            model_preference: None,
            messages: vec![ChatMessage {
                role: "tool".to_string(),
                content: "Page 7 of r.pdf, 10x10 px.".to_string(),
                tool_calls: vec![],
                tool_call_id: "c1".to_string(),
                images: vec![vam_spec::v1::ImagePart {
                    media_type: "image/png".to_string(),
                    data: vec![1, 2, 3],
                    sha256: "ab".repeat(32),
                }],
                tool_references: vec![],
            }],
            tools: vec![
                vam_spec::v1::ToolSpec {
                    name: VIEW_PAGE_TOOL.to_string(),
                    ..Default::default()
                },
                vam_spec::v1::ToolSpec {
                    name: "read_file".to_string(),
                    ..Default::default()
                },
            ],
            context_hint: None,
        };
        let catalog = ModelCatalog::new();
        let mut seeing = catalog.get(FIRST).unwrap().clone();
        seeing.input_image = true;
        let mut kept = req.clone();
        apply_image_gates(&seeing, &mut kept, false);
        assert_eq!(kept.tools.len(), 2);
        assert_eq!(kept.messages[0].images.len(), 1);
        let mut text_only = seeing.clone();
        text_only.input_image = false;
        apply_image_gates(&text_only, &mut req, false);
        assert_eq!(req.tools.len(), 1);
        assert_eq!(req.tools[0].name, "read_file");
        assert!(req.messages[0].images.is_empty());
        assert!(req.messages[0]
            .content
            .contains("this model reads text only"));
    }

    // ---- AR-4.8: fallback within the allowlist ----

    const FIRST: &str = "mock-model";
    const SECOND: &str = "openai/gpt-4o";

    fn fallback_scripts(first_reply: &str) -> Arc<MockScripts> {
        let script: crate::mock_script::MockScript = serde_json::from_str(&format!(
            r#"{{"id": "fb", "rules": [
                {{"when": {{"model": "{FIRST}"}}, "reply": {first_reply}}},
                {{"when": {{"model": "{SECOND}"}}, "reply": {{"text": "from the second"}}}}
            ]}}"#
        ))
        .unwrap();
        Arc::new(MockScripts::from_scripts(vec![script]).unwrap())
    }

    /// What one request got: its text, its error, and the switches the task had made by then.
    struct Outcome {
        text: String,
        error: Option<ErrorStatus>,
        switches: Vec<ModelFallback>,
    }

    /// Runs `requests` requests for `FIRST` through one broker (one task).
    async fn fallback_run(
        first_reply: &str,
        plan: Option<FallbackPlan>,
        requests: usize,
    ) -> Vec<Outcome> {
        fallback_run_observed(first_reply, plan, requests, None).await
    }

    /// As [`fallback_run`], with an exchange observer.
    async fn fallback_run_observed(
        first_reply: &str,
        plan: Option<FallbackPlan>,
        requests: usize,
        observer: Option<Arc<Recording>>,
    ) -> Vec<Outcome> {
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("fb.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let switches: Arc<Mutex<Vec<ModelFallback>>> = Arc::default();
        let mut server = InferenceBrokerServer::new(
            Arc::new(ModelCatalog::new()),
            Arc::new(SessionBudget::new(None)),
            Arc::new(SimpleSecretLookup::new()),
        )
        .with_mock_scripts(fallback_scripts(first_reply));
        if let Some(observer) = observer {
            server = server.with_exchange_observer(observer);
        }
        if plan.is_some() {
            let seen = switches.clone();
            server = server.with_fallback(
                Arc::new(move || plan.clone()),
                Some(Arc::new(move |s: &ModelFallback| {
                    seen.lock().unwrap().push(s.clone())
                })),
            );
        }
        let server = Arc::new(server);
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let client = UnixStream::connect(&sock_path).await.unwrap();
        let (mut reader, mut writer) = tokio::io::split(client);
        let mut outcomes = Vec::new();
        for n in 0..requests {
            let request = InferenceRequest {
                model_preference: Some(ModelPreference {
                    provider: "mock".to_string(),
                    model_name: FIRST.to_string(),
                    temperature: 0.0,
                    top_p: 1.0,
                    max_completion_tokens: 0,
                }),
                messages: vec![ChatMessage {
                    role: "user".to_string(),
                    content: "mock-script:fb hi".to_string(),
                    tool_calls: vec![],
                    tool_call_id: String::new(),
                    images: Vec::new(),
                    tool_references: Vec::new(),
                }],
                tools: vec![],
                context_hint: None,
            };
            let mut payload = Vec::new();
            request.encode(&mut payload).unwrap();
            for f in split_payload(&payload, 10 + n as u32, FrameType::StreamInference) {
                f.write_to(&mut writer).await.unwrap();
            }
            let mut text = String::new();
            let mut error = None;
            loop {
                let f = Frame::read_from(&mut reader).await.unwrap();
                let chunk = StreamChunk::decode(&f.payload).unwrap();
                if !chunk.payload.is_empty() {
                    let resp = InferenceResponseChunk::decode(chunk.payload.as_ref()).unwrap();
                    text.push_str(&resp.delta);
                    error = error.or(resp.error);
                }
                if chunk.end_of_message {
                    break;
                }
            }
            outcomes.push(Outcome {
                text,
                error,
                switches: switches.lock().unwrap().clone(),
            });
        }
        outcomes
    }

    fn allowlist_plan() -> FallbackPlan {
        FallbackPlan {
            candidates: vec![FIRST.to_string(), SECOND.to_string()],
            serve_as_mock: true,
        }
    }

    #[tokio::test]
    async fn a_503_on_every_attempt_moves_to_the_next_allowed_model_once_and_stays() {
        let out = fallback_run(r#"{"fail": {"status": 503}}"#, Some(allowlist_plan()), 3).await;
        assert!(out[0].error.is_none(), "{:?}", out[0].error);
        assert_eq!(out[0].text, "from the second");
        assert_eq!(
            out[0].switches,
            vec![ModelFallback {
                from: FIRST.into(),
                to: SECOND.into(),
                provider: "mock".into(),
                reason: "http_503".into(),
            }]
        );
        // Sticky: later requests go straight to the second model, and no second switch is made.
        for later in &out[1..] {
            assert_eq!(later.text, "from the second");
            assert_eq!(later.switches.len(), 1);
        }
    }

    #[tokio::test]
    async fn a_429_529_and_a_5xx_move_but_a_4xx_does_not() {
        for status in [429u16, 529, 500, 502] {
            let reply = format!(r#"{{"fail": {{"status": {status}}}}}"#);
            let out = fallback_run(&reply, Some(allowlist_plan()), 1).await;
            assert_eq!(out[0].text, "from the second", "status {status}");
            assert_eq!(out[0].switches[0].reason, format!("http_{status}"));
        }
        for status in [400u16, 401, 403, 404, 413, 422] {
            let reply = format!(r#"{{"fail": {{"status": {status}}}}}"#);
            let out = fallback_run(&reply, Some(allowlist_plan()), 1).await;
            assert!(out[0].error.is_some(), "status {status} must surface");
            assert!(
                out[0].switches.is_empty(),
                "status {status} must not switch"
            );
            assert!(out[0].text.is_empty());
        }
    }

    /// HH-R125: a reply cut off at the output limit never moves to a fallback model, ends the
    /// exchange as an abort, and its usage still reaches the guest before the error.
    #[tokio::test]
    async fn a_cut_off_reply_does_not_fall_back_and_aborts_the_exchange() {
        let observer = Arc::new(Recording::default());
        let out = fallback_run_observed(
            r#"{"toolCall": {"name": "write_file", "args": {"path": "a"}, "unoffered": true}, "stop": "length"}"#,
            Some(allowlist_plan()),
            1,
            Some(observer.clone()),
        )
        .await;
        let error = out[0].error.as_ref().expect("the cut-off error");
        assert!(error.message.starts_with("output_truncated: "), "{error:?}");
        assert!(error.message.contains("write_file"));
        assert_eq!(error.code, VamErrorCode::OutOfRange as i32);
        assert!(out[0].switches.is_empty(), "no fallback");
        assert!(!out[0].text.contains("from the second"));
        let events = observer.events.lock().unwrap().clone();
        assert_eq!(events, ["request", "abort"], "{events:?}");
    }

    #[tokio::test]
    async fn fallback_is_off_without_a_plan() {
        // No hook at all (the default), or a source that says no (switch off, model pinned by the
        // caller): the failure surfaces and nothing switches.
        let out = fallback_run(r#"{"fail": {"status": 503}}"#, None, 1).await;
        assert!(out[0].error.is_some());
        assert!(out[0].switches.is_empty());
    }

    #[tokio::test]
    async fn a_model_off_the_allowlist_is_never_chosen() {
        // The allowlist holds only the failing model: nothing to move to.
        let only_first = FallbackPlan {
            candidates: vec![FIRST.to_string()],
            serve_as_mock: true,
        };
        let out = fallback_run(r#"{"fail": {"status": 503}}"#, Some(only_first), 1).await;
        assert!(out[0].error.is_some());
        assert!(out[0].switches.is_empty());
        // A candidate the catalog does not know is skipped, not invented.
        let unknown = FallbackPlan {
            candidates: vec!["not-in-the-catalog".to_string()],
            serve_as_mock: true,
        };
        let out = fallback_run(r#"{"fail": {"status": 503}}"#, Some(unknown), 1).await;
        assert!(out[0].error.is_some());
        assert!(out[0].switches.is_empty());
    }

    #[tokio::test]
    async fn a_candidate_without_a_credential_is_skipped() {
        // Not a test node: the second model needs a real provider key, and the lookup has none.
        let plan = FallbackPlan {
            candidates: vec![FIRST.to_string(), SECOND.to_string()],
            serve_as_mock: false,
        };
        let out = fallback_run(r#"{"fail": {"status": 503}}"#, Some(plan), 1).await;
        assert!(out[0].error.is_some());
        assert!(out[0].switches.is_empty());
    }

    #[test]
    fn only_a_retryable_failure_before_the_first_byte_reads_as_a_reason() {
        let provider = |details: &str| VamInferenceError::ProviderError {
            provider: "openai".into(),
            details: details.into(),
        };
        assert_eq!(
            fallback_reason(&provider("HTTP Status 503 Service Unavailable: x")).as_deref(),
            Some("http_503")
        );
        assert_eq!(
            fallback_reason(&provider(
                "HTTP Status 529 <unknown status code>: overloaded"
            ))
            .as_deref(),
            Some("http_529")
        );
        assert_eq!(
            fallback_reason(&provider("HTTP Status 429 Too Many Requests: slow")).as_deref(),
            Some("http_429")
        );
        assert_eq!(
            fallback_reason(&VamInferenceError::Internal("connection reset".into())).as_deref(),
            Some("transport")
        );
        assert_eq!(
            fallback_reason(&provider("HTTP Status 400 Bad Request: x")),
            None
        );
        assert_eq!(
            fallback_reason(&provider("HTTP Status 401 Unauthorized: x")),
            None
        );
        assert_eq!(fallback_reason(&provider("something else")), None);
        assert_eq!(
            fallback_reason(&VamInferenceError::InvalidRequest { reason: "x".into() }),
            None
        );
    }

    #[test]
    fn the_pick_follows_allowlist_order_and_skips_the_failed_and_the_unserved() {
        let catalog = ModelCatalog::new();
        let secrets = SimpleSecretLookup::new();
        let plan = |names: &[&str], serve_as_mock| FallbackPlan {
            candidates: names.iter().map(|s| s.to_string()).collect(),
            serve_as_mock,
        };
        // A node pinned to one model serves nothing else.
        assert!(pick_fallback(
            &catalog,
            &secrets,
            Some(FIRST),
            &plan(&[FIRST, SECOND], false),
            FIRST
        )
        .is_none());
        // Without a key the real model is skipped; with one it is picked.
        assert!(pick_fallback(
            &catalog,
            &secrets,
            None,
            &plan(&[FIRST, SECOND], false),
            FIRST
        )
        .is_none());
        let secret_ref = catalog.get(SECOND).unwrap().secret_ref.clone();
        secrets.insert(&secret_ref, "k");
        let picked = pick_fallback(
            &catalog,
            &secrets,
            None,
            &plan(&[FIRST, SECOND], false),
            FIRST,
        )
        .expect("a model with a key");
        assert_eq!(picked.0.model_name, SECOND);
        // The failed model is never its own fallback, and a test node answers from the mock.
        assert!(pick_fallback(&catalog, &secrets, None, &plan(&[SECOND], true), SECOND).is_none());
        let picked = pick_fallback(&catalog, &secrets, None, &plan(&[SECOND], true), FIRST)
            .expect("served as the mock");
        assert_eq!(
            (picked.0.model_name.as_str(), picked.0.provider.as_str()),
            (SECOND, "mock")
        );
    }

    // ---- judge-advisor JA1: model roles ----

    const HELPER: &str = "openai/gpt-4o";

    /// Accepts every request and classifies it as `lane`, as a recorder would after its checks.
    struct AcceptAll {
        lane: ExchangeLane,
    }
    impl ExchangeObserver for AcceptAll {
        fn on_request(
            &self,
            _request: ExchangeRequest,
        ) -> futures_util::future::BoxFuture<'_, Result<ExchangeLane, ExchangeRefusal>> {
            let lane = self.lane;
            Box::pin(async move { Ok(lane) })
        }
        fn on_response(
            &self,
            _response: ExchangeResponse,
        ) -> futures_util::future::BoxFuture<'_, ()> {
            Box::pin(async {})
        }
        fn on_abort(&self, _exchange_id: u64) {}
    }

    fn role_scripts(helper_reply: &str) -> Arc<MockScripts> {
        let script: crate::mock_script::MockScript = serde_json::from_str(&format!(
            r#"{{"id": "rl", "rules": [
                {{"when": {{"model": "{HELPER}"}}, "reply": {helper_reply}}},
                {{"when": {{"model": "{FIRST}"}}, "reply": {{"text": "from the main model"}}}}
            ]}}"#
        ))
        .unwrap();
        Arc::new(MockScripts::from_scripts(vec![script]).unwrap())
    }

    fn role_request(model: &str, summary: bool) -> InferenceRequest {
        InferenceRequest {
            model_preference: Some(ModelPreference {
                provider: if model.is_empty() {
                    String::new()
                } else {
                    "mock".to_string()
                },
                model_name: model.to_string(),
                temperature: 0.0,
                top_p: 1.0,
                max_completion_tokens: 0,
            }),
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: "mock-script:rl hi".to_string(),
                tool_calls: vec![],
                tool_call_id: String::new(),
                images: Vec::new(),
                tool_references: Vec::new(),
            }],
            tools: vec![],
            context_hint: summary.then(|| vam_spec::v1::ContextHint {
                lane: vam_spec::v1::context_hint::Lane::Summary as i32,
                ..Default::default()
            }),
        }
    }

    /// One request through a broker with `plan`; the text, the error, the role on the completion
    /// and the failed role calls reported.
    async fn role_run(
        helper_reply: &str,
        plan: Option<RolePlan>,
        observer: Option<ExchangeLane>,
        request: InferenceRequest,
    ) -> (String, Option<ErrorStatus>, Option<String>, Vec<String>) {
        let out = role_run_with(
            helper_reply,
            plan.map(RoleLookup::Plan),
            observer,
            vec![request],
        )
        .await;
        let (text, error, role, _) = out.0.into_iter().next().unwrap();
        (text, error, role, out.1)
    }

    /// Several requests through one broker (so per-run counters carry); per request the text,
    /// the error, the completion's role and review; then the failed role calls.
    #[allow(clippy::type_complexity)]
    async fn role_run_with(
        helper_reply: &str,
        lookup: Option<RoleLookup>,
        observer: Option<ExchangeLane>,
        requests: Vec<InferenceRequest>,
    ) -> (
        Vec<(String, Option<ErrorStatus>, Option<String>, Option<String>)>,
        Vec<String>,
    ) {
        role_run_noted(helper_reply, lookup, observer, requests, None).await
    }

    /// As [`role_run_with`], with a memory note source.
    #[allow(clippy::type_complexity)]
    async fn role_run_noted(
        helper_reply: &str,
        lookup: Option<RoleLookup>,
        observer: Option<ExchangeLane>,
        requests: Vec<InferenceRequest>,
        memory: Option<MemoryNoteSource>,
    ) -> (
        Vec<(String, Option<ErrorStatus>, Option<String>, Option<String>)>,
        Vec<String>,
    ) {
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("rl.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let roles_seen: Arc<Mutex<Vec<(Option<String>, Option<String>)>>> = Arc::default();
        let failures: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = roles_seen.clone();
        let mut server = InferenceBrokerServer::new(
            Arc::new(ModelCatalog::new()),
            Arc::new(SessionBudget::new(None)),
            Arc::new(SimpleSecretLookup::new()),
        )
        .with_mock_scripts(role_scripts(helper_reply))
        .with_completion_callback(Arc::new(
            move |_m, _p, _pt, _ct, _d, _s, _a, _t, _c, extras: &CompletionExtras| {
                seen.lock()
                    .unwrap()
                    .push((extras.role.clone(), extras.review.clone()))
            },
        ));
        if let Some(lane) = observer {
            server = server.with_exchange_observer(Arc::new(AcceptAll { lane }));
        }
        if let Some(memory) = memory {
            server = server.with_memory_note_source(memory);
        }
        if let Some(lookup) = lookup {
            let failed = failures.clone();
            server = server.with_roles(
                Arc::new(move || lookup.clone()),
                Some(Arc::new(move |model: &str, _p: &str, role: &str| {
                    failed.lock().unwrap().push(format!("{role}:{model}"))
                })),
                None,
            );
        }
        let server = Arc::new(server);
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let client = UnixStream::connect(&sock_path).await.unwrap();
        let (mut reader, mut writer) = tokio::io::split(client);
        let mut results = Vec::new();
        for (i, request) in requests.into_iter().enumerate() {
            let served_before = roles_seen.lock().unwrap().len();
            let mut payload = Vec::new();
            request.encode(&mut payload).unwrap();
            for f in split_payload(&payload, 7 + i as u32, FrameType::StreamInference) {
                f.write_to(&mut writer).await.unwrap();
            }
            let mut text = String::new();
            let mut error = None;
            loop {
                let f = Frame::read_from(&mut reader).await.unwrap();
                let chunk = StreamChunk::decode(&f.payload).unwrap();
                if !chunk.payload.is_empty() {
                    let resp = InferenceResponseChunk::decode(chunk.payload.as_ref()).unwrap();
                    text.push_str(&resp.delta);
                    error = error.or(resp.error);
                }
                if chunk.end_of_message {
                    break;
                }
            }
            // The completion callback runs after the end frame: give it a moment.
            for _ in 0..50 {
                if roles_seen.lock().unwrap().len() > served_before || error.is_some() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let (role, review) = if roles_seen.lock().unwrap().len() > served_before {
                roles_seen
                    .lock()
                    .unwrap()
                    .last()
                    .cloned()
                    .unwrap_or_default()
            } else {
                (None, None)
            };
            results.push((text, error, role, review));
        }
        let failed = failures.lock().unwrap().clone();
        (results, failed)
    }

    fn plan_with_helper() -> RolePlan {
        RolePlan {
            run_model: FIRST.to_string(),
            run_provider: "mock".to_string(),
            helper: Some(HELPER.to_string()),
            advisor: None,
            serve_as_mock: true,
            ..RolePlan::default()
        }
    }

    #[tokio::test]
    async fn a_request_naming_another_model_is_refused_and_no_provider_is_called() {
        let (text, error, _, _) = role_run(
            r#"{"text": "from the helper"}"#,
            Some(plan_with_helper()),
            Some(ExchangeLane::Main),
            role_request(HELPER, false),
        )
        .await;
        let error = error.expect("refused");
        assert_eq!(error.code, VamErrorCode::PermissionDenied as i32);
        assert!(
            error.message.contains("is not this run's model"),
            "{}",
            error.message
        );
        assert!(text.is_empty());
    }

    #[tokio::test]
    async fn a_request_naming_no_model_gets_the_runs_model() {
        let (text, error, role, _) = role_run(
            r#"{"text": "from the helper"}"#,
            Some(plan_with_helper()),
            Some(ExchangeLane::Main),
            role_request("", false),
        )
        .await;
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text, "from the main model");
        assert_eq!(role, None);
    }

    #[tokio::test]
    async fn a_checked_summary_goes_to_the_helper_and_an_ordinary_request_does_not() {
        let (text, error, role, _) = role_run(
            r#"{"text": "from the helper"}"#,
            Some(plan_with_helper()),
            Some(ExchangeLane::Summary),
            role_request(FIRST, true),
        )
        .await;
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text, "from the helper");
        assert_eq!(role.as_deref(), Some(ROLE_HELPER));
        let (text, _, role, _) = role_run(
            r#"{"text": "from the helper"}"#,
            Some(plan_with_helper()),
            Some(ExchangeLane::Main),
            role_request(FIRST, false),
        )
        .await;
        assert_eq!(text, "from the main model");
        assert_eq!(role, None);
    }

    #[tokio::test]
    async fn a_summary_no_observer_checked_stays_on_the_runs_model() {
        let (text, _, role, _) = role_run(
            r#"{"text": "from the helper"}"#,
            Some(plan_with_helper()),
            None,
            role_request(FIRST, true),
        )
        .await;
        assert_eq!(text, "from the main model");
        assert_eq!(role, None);
    }

    #[tokio::test]
    async fn a_failing_helper_hands_the_summary_to_the_runs_model_and_is_reported() {
        let (text, error, role, failed) = role_run(
            r#"{"fail": {"status": 503}}"#,
            Some(plan_with_helper()),
            Some(ExchangeLane::Summary),
            role_request(FIRST, true),
        )
        .await;
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text, "from the main model");
        assert_eq!(role, None);
        assert_eq!(failed, vec![format!("helper:{HELPER}")]);
    }

    #[tokio::test]
    async fn without_a_role_plan_requests_are_served_as_before() {
        let (text, error, _, _) = role_run(
            r#"{"text": "from the helper"}"#,
            None,
            Some(ExchangeLane::Summary),
            role_request(FIRST, true),
        )
        .await;
        // No gate and no helper: the summary stays on the model the request names.
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text, "from the main model");
    }

    /// JA-R13: the guest labels a request a summary, but the host's record did not verify it
    /// (the recorder classified it `Main`): it never reaches the helper.
    #[tokio::test]
    async fn a_summary_label_the_host_did_not_verify_stays_on_the_runs_model() {
        let (text, error, role, failed) = role_run(
            r#"{"text": "from the helper"}"#,
            Some(plan_with_helper()),
            Some(ExchangeLane::Main),
            role_request(FIRST, true),
        )
        .await;
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text, "from the main model");
        assert_eq!(role, None);
        assert!(failed.is_empty());
    }

    // ---- judge-advisor JA2 and JA3: advisor and judge lanes ----

    fn plan_with_advisor(advisor: Option<&str>) -> RolePlan {
        RolePlan {
            run_model: FIRST.to_string(),
            run_provider: "mock".to_string(),
            helper: None,
            advisor: advisor.map(str::to_string),
            serve_as_mock: true,
            ..RolePlan::default()
        }
    }

    /// A request on `lane` with the fixed prompt and one tool offered.
    fn side_request(lane: vam_spec::v1::context_hint::Lane, body: &str) -> InferenceRequest {
        let system = if lane == vam_spec::v1::context_hint::Lane::Advisor {
            vam_spec::judge_advisor::ADVISOR_PROMPT
        } else {
            vam_spec::judge_advisor::JUDGE_PROMPT
        };
        let mut request = role_request(FIRST, false);
        request.messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: system.to_string(),
                tool_calls: vec![],
                tool_call_id: String::new(),
                images: Vec::new(),
                tool_references: Vec::new(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: format!("mock-script:rl {body}"),
                tool_calls: vec![],
                tool_call_id: String::new(),
                images: Vec::new(),
                tool_references: Vec::new(),
            },
        ];
        request.tools = vec![vam_spec::v1::ToolSpec {
            name: "write_file".to_string(),
            description: "w".to_string(),
            ..Default::default()
        }];
        request.context_hint = Some(vam_spec::v1::ContextHint {
            lane: lane as i32,
            ..Default::default()
        });
        request
    }

    #[tokio::test]
    async fn an_advisor_call_goes_to_the_runs_advisor_with_its_trigger() {
        let (out, _) = role_run_with(
            r#"{"text": "try splitting by platform"}"#,
            Some(RoleLookup::Plan(plan_with_advisor(Some(HELPER)))),
            Some(ExchangeLane::Advisor),
            vec![side_request(
                vam_spec::v1::context_hint::Lane::Advisor,
                "stuck\nTrigger: repair",
            )],
        )
        .await;
        let (text, error, role, review) = &out[0];
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text, "try splitting by platform");
        assert_eq!(role.as_deref(), Some(ROLE_ADVISOR));
        assert_eq!(review.as_deref(), Some("repair"));
    }

    #[tokio::test]
    async fn an_advisor_call_without_an_advisor_or_host_recognition_is_refused() {
        for (plan, lane) in [
            (plan_with_advisor(None), Some(ExchangeLane::Advisor)),
            (plan_with_advisor(Some(HELPER)), Some(ExchangeLane::Main)),
            (plan_with_advisor(Some(HELPER)), None),
        ] {
            let (out, _) = role_run_with(
                r#"{"text": "advice"}"#,
                Some(RoleLookup::Plan(plan)),
                lane,
                vec![side_request(vam_spec::v1::context_hint::Lane::Advisor, "x")],
            )
            .await;
            let error = out[0].1.clone().expect("refused");
            assert_eq!(error.code, VamErrorCode::PermissionDenied as i32);
            assert!(out[0].0.is_empty());
        }
    }

    #[tokio::test]
    async fn the_judge_runs_on_the_runs_model_without_an_advisor_and_its_verdict_is_read() {
        let (out, _) = role_run_with(
            r#"{"text": "unused"}"#,
            Some(RoleLookup::Plan(plan_with_advisor(None))),
            Some(ExchangeLane::Judge),
            vec![side_request(
                vam_spec::v1::context_hint::Lane::Judge,
                "check",
            )],
        )
        .await;
        let (text, error, role, review) = &out[0];
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text, "from the main model");
        assert_eq!(role.as_deref(), Some(ROLE_JUDGE));
        // "from the main model" is not the JSON asked for.
        assert_eq!(review.as_deref(), Some("error"));
    }

    #[tokio::test]
    async fn the_judge_runs_on_the_advisor_when_there_is_one() {
        let (out, _) = role_run_with(
            r#"{"text": "{\"verdict\":\"pass\"}"}"#,
            Some(RoleLookup::Plan(plan_with_advisor(Some(HELPER)))),
            Some(ExchangeLane::Judge),
            vec![side_request(
                vam_spec::v1::context_hint::Lane::Judge,
                "check",
            )],
        )
        .await;
        assert_eq!(out[0].3.as_deref(), Some("pass"));
    }

    /// HH-R41: vamd's own reading of a cut-off judge reply is `fail`, never `error`.
    #[tokio::test]
    async fn a_cut_off_judge_reply_reads_as_fail() {
        let (out, _) = role_run_with(
            r#"{"text": "{\"verdict\":\"fail\",\"reasons\":[\"the total is mis"}"#,
            Some(RoleLookup::Plan(plan_with_advisor(Some(HELPER)))),
            Some(ExchangeLane::Judge),
            vec![side_request(
                vam_spec::v1::context_hint::Lane::Judge,
                "check",
            )],
        )
        .await;
        assert_eq!(out[0].3.as_deref(), Some("fail"));
    }

    #[tokio::test]
    async fn advisor_calls_stop_at_the_run_cap() {
        let cap = vam_spec::judge_advisor::ADVISOR_PER_RUN as usize;
        let requests = (0..=cap)
            .map(|_| side_request(vam_spec::v1::context_hint::Lane::Advisor, "x"))
            .collect();
        let (out, _) = role_run_with(
            r#"{"text": "advice"}"#,
            Some(RoleLookup::Plan(plan_with_advisor(Some(HELPER)))),
            Some(ExchangeLane::Advisor),
            requests,
        )
        .await;
        assert!(out[..cap].iter().all(|r| r.1.is_none()));
        let last = out[cap].1.clone().expect("over the cap");
        assert_eq!(last.code, VamErrorCode::ResourceExhausted as i32);
    }

    /// JA-R21: a run whose models cannot be read gets nothing served, named model or not.
    #[tokio::test]
    async fn an_unreadable_run_is_refused_every_request() {
        for model in [FIRST, ""] {
            let (out, _) = role_run_with(
                r#"{"text": "x"}"#,
                Some(RoleLookup::Unreadable),
                Some(ExchangeLane::Main),
                vec![role_request(model, false)],
            )
            .await;
            let error = out[0].1.clone().expect("refused");
            assert_eq!(error.code, VamErrorCode::PermissionDenied as i32);
        }
        // With no run bound, requests are served as before.
        let (out, _) = role_run_with(
            r#"{"text": "x"}"#,
            Some(RoleLookup::NoRun),
            Some(ExchangeLane::Main),
            vec![role_request(FIRST, false)],
        )
        .await;
        assert!(out[0].1.is_none(), "{:?}", out[0].1);
    }

    // ---- JA4: the document reader ----

    const READER: &str = "claude-haiku-5-5";

    /// The built-in list with a test price on the reader's record.
    fn priced_reader_catalog() -> ModelCatalog {
        let mut catalog = ModelCatalog::new();
        let mut entry = catalog.get(READER).cloned().unwrap_or_default();
        entry.price_prompt_micro = 1_000_000;
        entry.price_completion_micro = 5_000_000;
        catalog.add_entry(entry);
        catalog
    }

    /// A small PNG part with its sha256, as the guest's `view_page` sends it.
    fn page_part(shade: u8) -> vam_spec::v1::ImagePart {
        use sha2::{Digest, Sha256};
        let img = image::RgbImage::from_pixel(4, 4, image::Rgb([shade, 0, 0]));
        let mut data = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut data),
            image::ImageFormat::Png,
        )
        .unwrap();
        let sha256 = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        vam_spec::v1::ImagePart {
            media_type: "image/png".to_string(),
            data,
            sha256,
        }
    }

    fn plan_with_reader() -> RolePlan {
        RolePlan {
            run_model: FIRST.to_string(),
            run_provider: "mock".to_string(),
            reader: Some(READER.to_string()),
            serve_as_mock: true,
            ..RolePlan::default()
        }
    }

    /// A request for the run's model whose last message is a `view_page` result with `part`.
    fn page_request(part: vam_spec::v1::ImagePart) -> InferenceRequest {
        let mut request = role_request(FIRST, false);
        request.tools = vec![
            vam_spec::v1::ToolSpec {
                name: VIEW_PAGE_TOOL.to_string(),
                ..Default::default()
            },
            vam_spec::v1::ToolSpec {
                name: "read_file".to_string(),
                ..Default::default()
            },
        ];
        request.messages.push(ChatMessage {
            role: "assistant".to_string(),
            content: String::new(),
            tool_calls: vec![vam_spec::v1::ToolCall {
                id: "c1".to_string(),
                name: VIEW_PAGE_TOOL.to_string(),
                arguments: r#"{"path":"photo.png"}"#.to_string(),
            }],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        });
        request.messages.push(ChatMessage {
            role: "tool".to_string(),
            content: "Image photo.png, 4x4 px.".to_string(),
            tool_calls: vec![],
            tool_call_id: "c1".to_string(),
            images: vec![part],
            tool_references: Vec::new(),
        });
        request
    }

    /// Runs `requests` through one broker with `rules` (script `rl`), `lookup` and, when set, a
    /// fallback plan; per request the text and error, then the role usage told and the switches.
    #[allow(clippy::type_complexity)]
    async fn reader_run(
        rules: &str,
        lookup: RoleLookup,
        fallback: Option<FallbackPlan>,
        observer: Option<ExchangeLane>,
        requests: Vec<InferenceRequest>,
    ) -> (
        Vec<(String, Option<ErrorStatus>)>,
        Vec<RoleUsage>,
        Vec<ModelFallback>,
    ) {
        let dir = tempdir().unwrap();
        let sock_path = dir.path().join("rd.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let script: crate::mock_script::MockScript =
            serde_json::from_str(&format!(r#"{{"id": "rl", "rules": [{rules}]}}"#)).unwrap();
        let usages: Arc<Mutex<Vec<RoleUsage>>> = Arc::default();
        let switches: Arc<Mutex<Vec<ModelFallback>>> = Arc::default();
        let seen = usages.clone();
        let mut server = InferenceBrokerServer::new(
            Arc::new(priced_reader_catalog()),
            Arc::new(SessionBudget::new(None)),
            Arc::new(SimpleSecretLookup::new()),
        )
        .with_mock_scripts(Arc::new(MockScripts::from_scripts(vec![script]).unwrap()))
        .with_roles(
            Arc::new(move || lookup.clone()),
            None,
            Some(Arc::new(move |u: &RoleUsage| {
                seen.lock().unwrap().push(u.clone())
            })),
        );
        if let Some(plan) = fallback {
            let seen = switches.clone();
            server = server.with_fallback(
                Arc::new(move || Some(plan.clone())),
                Some(Arc::new(move |s: &ModelFallback| {
                    seen.lock().unwrap().push(s.clone())
                })),
            );
        }
        if let Some(lane) = observer {
            server = server.with_exchange_observer(Arc::new(AcceptAll { lane }));
        }
        let server = Arc::new(server);
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                server.handle_connection(stream).await;
            }
        });
        let client = UnixStream::connect(&sock_path).await.unwrap();
        let (mut reader, mut writer) = tokio::io::split(client);
        let mut results = Vec::new();
        for (i, request) in requests.into_iter().enumerate() {
            let mut payload = Vec::new();
            request.encode(&mut payload).unwrap();
            for f in split_payload(&payload, 30 + i as u32, FrameType::StreamInference) {
                f.write_to(&mut writer).await.unwrap();
            }
            let mut text = String::new();
            let mut error = None;
            loop {
                let f = Frame::read_from(&mut reader).await.unwrap();
                let chunk = StreamChunk::decode(&f.payload).unwrap();
                if !chunk.payload.is_empty() {
                    let resp = InferenceResponseChunk::decode(chunk.payload.as_ref()).unwrap();
                    text.push_str(&resp.delta);
                    error = error.or(resp.error);
                }
                if chunk.end_of_message {
                    break;
                }
            }
            results.push((text, error));
        }
        let usages = usages.lock().unwrap().clone();
        let switches = switches.lock().unwrap().clone();
        (results, usages, switches)
    }

    fn reader_rules(reader_reply: &str) -> String {
        format!(
            r#"{{"when": {{"model": "{READER}"}}, "reply": {reader_reply}}},
               {{"when": {{"model": "{FIRST}", "anyContains": "{marker}", "offersTool": "view_page"}}, "reply": {{"text": "saw the page"}}}},
               {{"when": {{"model": "{FIRST}", "anyContains": "{failed}"}}, "reply": {{"text": "could not read"}}}},
               {{"when": {{"model": "{FIRST}"}}, "reply": {{"text": "no page text"}}}}"#,
            marker = vam_spec::judge_advisor::READER_MARKER
                .trim_start_matches('[')
                .trim_end_matches(']'),
            failed = vam_spec::judge_advisor::READER_FAILED
                .trim_start_matches('[')
                .trim_end_matches(']'),
        )
    }

    /// JA-R31: the reader's request is the fixed prompt and the image alone, no tools, capped.
    #[test]
    fn the_reader_request_is_the_prompt_and_the_image_alone_capped() {
        let part = page_part(10);
        let catalog = ModelCatalog::new();
        let entry = catalog.get(READER).unwrap().clone();
        let req = reader_request(&part, &entry, Some("rl"));
        assert!(req.tools.is_empty());
        assert_eq!(
            req.model_preference.as_ref().unwrap().max_completion_tokens,
            vam_spec::judge_advisor::READER_MAX_TOKENS
        );
        assert_eq!(
            req.messages.len(),
            1,
            "no script marker for a real provider"
        );
        assert_eq!(req.messages[0].role, "user");
        assert_eq!(
            req.messages[0].content,
            vam_spec::judge_advisor::READER_PROMPT
        );
        assert_eq!(req.messages[0].images, vec![part.clone()]);
        let mut as_mock = entry.clone();
        as_mock.provider = "mock".to_string();
        let req = reader_request(&part, &as_mock, Some("rl"));
        assert_eq!(req.messages[0].content, "mock-script:rl");
        assert_eq!(req.messages[1].images, vec![part]);
    }

    /// JA-R31, JA-R32: each part becomes the marker and the transcript on a line after the
    /// message's text; a stored transcript is used with no call.
    #[tokio::test]
    async fn a_part_is_replaced_by_the_marker_and_the_stored_transcript() {
        let part = page_part(20);
        let hook = RoleHook {
            source: Arc::new(|| RoleLookup::NoRun),
            on_failure: None,
            on_usage: Some(Arc::new(|_: &RoleUsage| panic!("no reader call"))),
            advisor_calls: Arc::default(),
            judge_calls: Arc::default(),
            recorded_at_start: Arc::default(),
            transcripts: Arc::default(),
        };
        hook.transcripts
            .lock()
            .unwrap()
            .put(&part.sha256, Some("INVOICE 42".to_string()));
        let catalog = ModelCatalog::new();
        let budget = SessionBudget::new(None);
        let secrets = SimpleSecretLookup::new();
        let call = ReaderCall {
            model: READER,
            as_mock: true,
            catalog: &catalog,
            secrets: &secrets,
            budget: &budget,
            mock_scripts: None,
            mock_trace: None,
            adapter: Default::default(),
            hook: &hook,
            mock_script: None,
        };
        let mut req = page_request(part);
        read_parts(&mut req, &call).await;
        let last = req.messages.last().unwrap();
        assert!(last.images.is_empty());
        assert_eq!(
            last.content,
            format!(
                "Image photo.png, 4x4 px.\n{}\nINVOICE 42",
                vam_spec::judge_advisor::READER_MARKER
            )
        );
    }

    /// JA-R30..R32, JA-R34: a text-only run model with a reader keeps `view_page`, gets the page as
    /// the reader's text, and N requests carrying one image make one reader call, told as a
    /// `reader` row priced from the reader's entry.
    #[tokio::test]
    async fn requests_carrying_one_image_make_one_reader_call() {
        let part = page_part(30);
        let requests = (0..3).map(|_| page_request(part.clone())).collect();
        let (out, usages, _) = reader_run(
            &reader_rules(r#"{"text": "INVOICE 42 TOTAL 9.99"}"#),
            RoleLookup::Plan(plan_with_reader()),
            None,
            None,
            requests,
        )
        .await;
        for (text, error) in &out {
            assert!(error.is_none(), "{error:?}");
            assert_eq!(text, "saw the page");
        }
        assert_eq!(usages.len(), 1, "{usages:?}");
        assert_eq!(usages[0].role, ROLE_READER);
        assert_eq!(usages[0].model, READER);
        assert!(usages[0].prompt_tokens > 0);
        assert!(usages[0].cost_micro > 0, "priced from the reader's entry");
    }

    /// Without a reader nothing changes (RA-R26, RA-R27): no reader call, the note instead.
    #[tokio::test]
    async fn without_a_reader_the_page_is_the_text_only_note() {
        let mut plan = plan_with_reader();
        plan.reader = None;
        let (out, usages, _) = reader_run(
            &reader_rules(r#"{"text": "never"}"#),
            RoleLookup::Plan(plan),
            None,
            None,
            vec![page_request(page_part(40))],
        )
        .await;
        assert_eq!(out[0].0, "no page text");
        assert!(usages.is_empty());
    }

    /// JA-R33: a failed reader call sends `[could not read this page]`, writes a 0-token `reader`
    /// row, and never moves the run to another model.
    #[tokio::test]
    async fn a_failing_reader_says_it_could_not_read_the_page() {
        let (out, usages, switches) = reader_run(
            &reader_rules(r#"{"fail": {"status": 503}}"#),
            RoleLookup::Plan(plan_with_reader()),
            Some(FallbackPlan {
                candidates: vec![FIRST.to_string(), SECOND.to_string()],
                serve_as_mock: true,
            }),
            None,
            vec![page_request(page_part(50))],
        )
        .await;
        assert!(out[0].1.is_none(), "{:?}", out[0].1);
        assert_eq!(out[0].0, "could not read");
        assert_eq!(usages.len(), 1);
        assert_eq!(usages[0].role, ROLE_READER);
        assert_eq!(usages[0].prompt_tokens, 0);
        assert!(switches.is_empty());
    }

    /// Follow-up to JA2/JA3: a failing advisor call never moves the run to another model.
    #[tokio::test]
    async fn a_failing_advisor_call_never_switches_the_run_model() {
        let rules = format!(
            r#"{{"when": {{"model": "{HELPER}"}}, "reply": {{"fail": {{"status": 503}}}}}},
               {{"when": {{}}, "reply": {{"text": "from another model"}}}}"#
        );
        let mut plan = plan_with_advisor(Some(HELPER));
        plan.reader = None;
        let (out, _, switches) = reader_run(
            &rules,
            RoleLookup::Plan(plan),
            Some(FallbackPlan {
                candidates: vec![HELPER.to_string(), "openai/gpt-4o-mini".to_string()],
                serve_as_mock: true,
            }),
            Some(ExchangeLane::Advisor),
            vec![side_request(vam_spec::v1::context_hint::Lane::Advisor, "x")],
        )
        .await;
        assert!(out[0].1.is_some(), "the advisor call fails: {:?}", out[0]);
        assert!(switches.is_empty(), "{switches:?}");
    }

    /// Follow-up to JA2/JA3: the per-run cap counts the calls the host recorded before this
    /// session, so a park or a new session does not reset it.
    #[tokio::test]
    async fn the_run_cap_counts_calls_recorded_before_the_session() {
        let cap = vam_spec::judge_advisor::ADVISOR_PER_RUN;
        let mut plan = plan_with_advisor(Some(HELPER));
        plan.advisor_calls_recorded = cap - 1;
        let requests = (0..2)
            .map(|_| side_request(vam_spec::v1::context_hint::Lane::Advisor, "x"))
            .collect();
        let (out, _) = role_run_with(
            r#"{"text": "advice"}"#,
            Some(RoleLookup::Plan(plan.clone())),
            Some(ExchangeLane::Advisor),
            requests,
        )
        .await;
        assert!(out[0].1.is_none(), "{:?}", out[0].1);
        let refused = out[1].1.clone().expect("over the cap");
        assert_eq!(refused.code, VamErrorCode::ResourceExhausted as i32);
        plan.advisor_calls_recorded = cap;
        let (out, _) = role_run_with(
            r#"{"text": "advice"}"#,
            Some(RoleLookup::Plan(plan)),
            Some(ExchangeLane::Advisor),
            vec![side_request(vam_spec::v1::context_hint::Lane::Advisor, "x")],
        )
        .await;
        assert!(out[0].1.is_some(), "a new session at the cap is refused");
    }

    /// Follow-up to JA2/JA3: advisor, judge and reader calls ask for thinking off, and on Claude,
    /// where it cannot be switched off, the lowest effort.
    #[test]
    fn side_calls_turn_thinking_off_or_down() {
        let catalog = ModelCatalog::new();
        let run = vam_spec::harness::Adapter {
            thinking: "keep".to_string(),
            effort: "high".to_string(),
            ..Default::default()
        };
        let claude = catalog.get(READER).unwrap();
        let side = side_call_adapter(claude, &run);
        assert_eq!(side.thinking, "off");
        assert_eq!(side.effort, "low");
        assert_eq!(
            plan_wire(claude, &side, false).claude_effort.as_deref(),
            Some("low")
        );
        let other = catalog.get(SECOND).unwrap();
        let side = side_call_adapter(other, &run);
        assert_eq!(side.thinking, "off");
        assert_eq!(side.effort, "default");
    }
}
