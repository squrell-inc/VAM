//! A recording to a voice model, and its words back (`design/voice-input.md`, VI-R13, VI-R14).
//!
//! A recording is sent **once**: nothing here retries, follows a redirect or reuses a connection,
//! because a second send is a second bill. What the provider writes in an error never leaves this
//! file; a failure is one of a few kinds with a fixed sentence.
//!
//! [`fix`] asks a chat model to correct the words, or to hear and correct them in one call, by the
//! same rules.

pub mod fix;
pub mod live;
pub mod wav;

use std::sync::LazyLock;
use std::time::Duration;

use base64::Engine as _;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{json, Value};
use vam_security::tls_roots::BundledRoots as _;

/// How long a provider may take, from the start of the call to its whole answer.
pub const TIME_LIMIT: Duration = Duration::from_secs(50);
/// How long a fix may take, from the moment vamd has the whole request (VI-R205).
pub const FIX_TIME_LIMIT: Duration = Duration::from_secs(5);
/// How long making the connection may take. Past it the provider counts as not reached.
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
/// Token counts that are believed; any other is as if the provider reported none.
const TOKENS: std::ops::RangeInclusive<i64> = 0..=1_000_000_000;
/// The largest answer read.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// The test-only provider of a node in scripted mock mode.
pub const MOCK_PROVIDER: &str = "mock";
/// The words the mock hears.
pub const MOCK_WORDS: &str = "Please check the deploy for Seraphs today.";

/// Providers a recording can be sent to.
pub fn hears_recordings(provider: &str) -> bool {
    origin_and_path(provider).is_some()
}

/// Providers that can hear while a person speaks.
pub fn hears_live(provider: &str) -> bool {
    provider == "vercel"
}

fn origin_and_path(provider: &str) -> Option<(&'static str, &'static str)> {
    match provider {
        "vercel" => Some(("https://ai-gateway.vercel.sh", "/v4/ai/transcription-model")),
        "openai" => Some(("https://api.openai.com", "/v1/audio/transcriptions")),
        "openrouter" => Some(("https://openrouter.ai", "/api/v1/audio/transcriptions")),
        _ => None,
    }
}

/// Where the calls go and how long they may take. A test sets another origin or a shorter limit;
/// nothing a caller sends or an operator configures does.
#[derive(Debug, Clone)]
pub struct VoiceTarget {
    pub origin: Option<String>,
    pub time_limit: Duration,
    pub fix_time_limit: Duration,
}

impl Default for VoiceTarget {
    fn default() -> Self {
        Self {
            origin: None,
            time_limit: TIME_LIMIT,
            fix_time_limit: FIX_TIME_LIMIT,
        }
    }
}

/// What a voice model heard.
#[derive(Clone, PartialEq, Eq)]
pub struct Heard {
    /// The words, without blanks at both ends. Empty when nothing was said.
    pub text: String,
    /// The same words corrected, as a chat model that hears gives them (VI-R210). Whether they may
    /// be used is the caller's to check.
    pub fixed: Option<String>,
    /// Input and output tokens, when the provider reported both.
    pub tokens: Option<(i64, i64)>,
}

/// Never the words: they are not for a log.
impl std::fmt::Debug for Heard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Heard")
            .field("text", &"<hidden>")
            .field("fixed", &self.fixed.as_ref().map(|_| "<hidden>"))
            .field("tokens", &self.tokens)
            .finish()
    }
}

/// Why there are no words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HearFailure {
    /// No connection was made.
    NotReached,
    /// The provider answered with a status other than 200.
    Status(u16),
    /// The connection was lost after it was made.
    Lost,
    /// A 200 that is too large or has no `text`.
    BadAnswer,
    /// No whole answer within the time limit.
    TooSlow,
    /// A live provider said on the open connection that the key is not good.
    KeyRefused,
    /// A live provider said on the open connection that it has too much to do.
    Busy,
}

impl HearFailure {
    /// The kind, for a log line.
    pub fn kind(self) -> &'static str {
        match self {
            HearFailure::NotReached => "not_reached",
            HearFailure::Status(_) => "status",
            HearFailure::Lost => "lost",
            HearFailure::BadAnswer => "bad_answer",
            HearFailure::TooSlow => "too_slow",
            HearFailure::KeyRefused => "key_refused",
            HearFailure::Busy => "busy",
        }
    }

    /// The provider's HTTP status, when it sent one other than 200.
    pub fn status(self) -> Option<u16> {
        match self {
            HearFailure::Status(status) => Some(status),
            _ => None,
        }
    }

    /// True when the provider surely did not charge: it was not reached, or it refused (VI-R12).
    pub fn surely_free(self) -> bool {
        match self {
            HearFailure::NotReached => true,
            HearFailure::Status(status) => status >= 300,
            HearFailure::Lost
            | HearFailure::BadAnswer
            | HearFailure::TooSlow
            | HearFailure::KeyRefused
            | HearFailure::Busy => false,
        }
    }

    /// The fixed sentence a person reads.
    pub fn message(self, provider: &str) -> String {
        match self {
            HearFailure::Status(401 | 403) | HearFailure::KeyRefused => {
                format!("{provider} refused the key.")
            }
            HearFailure::Status(429) | HearFailure::Busy => {
                format!("{provider} is busy. Try again in a moment.")
            }
            HearFailure::TooSlow => format!("{provider} took too long."),
            _ => format!("{provider} could not turn the recording into text."),
        }
    }
}

/// No retry, no redirect and no kept connection: each recording has a connection of its own.
static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .bundled_roots()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(0)
        .connect_timeout(CONNECT_LIMIT)
        .build()
        .ok()
});

/// Sends `sound` (samples from [`wav::sound`]) to `model` at `provider` and returns the words.
pub async fn hear(
    target: &VoiceTarget,
    provider: &str,
    model: &str,
    key: Option<&SecretString>,
    sound: &[u8],
) -> Result<Heard, HearFailure> {
    let call = async {
        if provider == MOCK_PROVIDER {
            let (status, answer) = mock_answer(model).await;
            return read_answer(provider, status, answer.as_bytes());
        }
        let (status, answer) = send(request(target, provider, model, key, sound)?).await?;
        read_answer(provider, status, &answer)
    };
    tokio::time::timeout(target.time_limit, call)
        .await
        .unwrap_or(Err(HearFailure::TooSlow))
}

/// Sends a request once and reads its whole answer: the status, and the bytes of a 200. The text
/// of an error is not read at all.
async fn send(request: reqwest::RequestBuilder) -> Result<(u16, Vec<u8>), HearFailure> {
    let mut response = request.send().await.map_err(|e| {
        if e.is_connect() || e.is_builder() {
            HearFailure::NotReached
        } else {
            HearFailure::Lost
        }
    })?;
    let status = response.status().as_u16();
    let mut answer = Vec::new();
    if status == 200 {
        while let Some(piece) = response.chunk().await.map_err(|_| HearFailure::Lost)? {
            if answer.len() + piece.len() > MAX_ANSWER_BYTES {
                return Err(HearFailure::BadAnswer);
            }
            answer.extend_from_slice(&piece);
        }
    }
    Ok((status, answer))
}

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn request(
    target: &VoiceTarget,
    provider: &str,
    model: &str,
    key: Option<&SecretString>,
    sound: &[u8],
) -> Result<reqwest::RequestBuilder, HearFailure> {
    let client = CLIENT.as_ref().ok_or(HearFailure::NotReached)?;
    let (origin, path) = origin_and_path(provider).ok_or(HearFailure::NotReached)?;
    let origin = target.origin.as_deref().unwrap_or(origin);
    let mut request = client.post(format!("{origin}{path}"));
    if let Some(key) = key {
        // Marks the header as sensitive, so no log of a request shows it.
        request = request.bearer_auth(key.expose_secret());
    }
    let recording = wav::file(sound);
    Ok(match provider {
        "vercel" => vercel_headers(request, model)
            .json(&json!({ "audio": base64(&recording), "mediaType": "audio/wav" })),
        "openrouter" => request.json(&json!({
            "model": model,
            "input_audio": { "data": base64(&recording), "format": "wav" },
        })),
        _ => {
            let file = reqwest::multipart::Part::bytes(recording)
                .file_name("recording.wav")
                .mime_str("audio/wav")
                .map_err(|_| HearFailure::NotReached)?;
            request.multipart(
                reqwest::multipart::Form::new()
                    .text("model", model.to_string())
                    .text("response_format", "json")
                    .part("file", file),
            )
        }
    })
}

/// What Vercel wants to know beside the key, for a recording and for live alike.
fn vercel_headers(request: reqwest::RequestBuilder, model: &str) -> reqwest::RequestBuilder {
    request
        .header("ai-model-id", model)
        .header("ai-gateway-auth-method", "api-key")
        .header("ai-gateway-protocol-version", "0.0.1")
        .header("ai-transcription-model-specification-version", "4")
}

/// The words and tokens of an answer. An answer that is not a 200 gives only its status.
fn read_answer(provider: &str, status: u16, answer: &[u8]) -> Result<Heard, HearFailure> {
    if status != 200 {
        return Err(HearFailure::Status(status));
    }
    let answer: Value = serde_json::from_slice(answer).map_err(|_| HearFailure::BadAnswer)?;
    let text = answer["text"].as_str().ok_or(HearFailure::BadAnswer)?;
    Ok(Heard {
        text: text.trim().to_string(),
        fixed: None,
        tokens: tokens_of(provider, &answer["usage"]),
    })
}

/// Input and output tokens of a `usage` part, when both are there and believable.
fn tokens_of(provider: &str, usage: &Value) -> Option<(i64, i64)> {
    reported_tokens(usage).or_else(|| {
        (provider == "vercel")
            .then(|| token_pair(usage, "inputTokens", "outputTokens"))
            .flatten()
    })
}

/// The same under either pair of names that all providers use (VI-R17, VI-R211).
fn reported_tokens(usage: &Value) -> Option<(i64, i64)> {
    token_pair(usage, "input_tokens", "output_tokens")
        .or_else(|| token_pair(usage, "prompt_tokens", "completion_tokens"))
}

fn token_pair(usage: &Value, input: &str, output: &str) -> Option<(i64, i64)> {
    let count = |name: &str| usage[name].as_i64().filter(|n| TOKENS.contains(n));
    Some((count(input)?, count(output)?))
}

/// The scripted provider: the model's name picks the answer.
async fn mock_answer(model: &str) -> (u16, String) {
    match model {
        "mock-voice-down" => (500, "MARKER-FROM-THE-PROVIDER: out of order".to_string()),
        "mock-voice-silent" => (200, json!({ "text": " \n" }).to_string()),
        "mock-voice-slow" => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            (200, json!({ "text": MOCK_WORDS }).to_string())
        }
        _ => (200, json!({ "text": MOCK_WORDS }).to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const SOUND: [u8; 4] = [1, 2, 3, 4];

    /// A provider that answers every request with `reply` (`None`: hangs up; empty: stays silent)
    /// and keeps what it was sent.
    struct StandIn {
        target: VoiceTarget,
        calls: Arc<AtomicUsize>,
        last: Arc<tokio::sync::Mutex<Vec<u8>>>,
    }

    async fn stand_in(reply: Option<String>) -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let last = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let (count, kept) = (calls.clone(), last.clone());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let mut sent = Vec::new();
                while !whole(&sent) {
                    let mut piece = [0; 4096];
                    match socket.read(&mut piece).await {
                        Ok(n) if n > 0 => sent.extend_from_slice(&piece[..n]),
                        _ => break,
                    }
                }
                *kept.lock().await = sent;
                match &reply {
                    None => {}
                    Some(r) if r.is_empty() => tokio::time::sleep(Duration::from_secs(30)).await,
                    Some(r) => {
                        let _ = socket.write_all(r.as_bytes()).await;
                    }
                }
            }
        });
        StandIn {
            target: VoiceTarget {
                origin: Some(origin),
                ..Default::default()
            },
            calls,
            last,
        }
    }

    fn whole(sent: &[u8]) -> bool {
        let Some(head) = sent.windows(4).position(|w| w == b"\r\n\r\n") else {
            return false;
        };
        let length = String::from_utf8_lossy(&sent[..head])
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .and_then(|n| n.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        sent.len() >= head + 4 + length
    }

    fn answer(status: &str, body: &str) -> Option<String> {
        Some(format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        ))
    }

    async fn call(at: &StandIn, provider: &str) -> Result<Heard, HearFailure> {
        let key = SecretString::new("k-123".to_string());
        hear(&at.target, provider, "acme/ears-1", Some(&key), &SOUND).await
    }

    #[tokio::test]
    async fn each_provider_gets_its_own_request() {
        let audio = base64::engine::general_purpose::STANDARD.encode(wav::file(&SOUND));
        for (provider, path, usage, tokens) in [
            (
                "vercel",
                "/v4/ai/transcription-model",
                r#"{"inputTokens":70,"outputTokens":9}"#,
                Some((70, 9)),
            ),
            (
                "openai",
                "/v1/audio/transcriptions",
                r#"{"input_tokens":50,"output_tokens":7}"#,
                Some((50, 7)),
            ),
            (
                "openrouter",
                "/api/v1/audio/transcriptions",
                r#"{"inputTokens":70,"outputTokens":9}"#,
                None,
            ),
        ] {
            let reply = format!(r#"{{"text":"  Hello there. \n","usage":{usage}}}"#);
            let at = stand_in(answer("200 OK", &reply)).await;
            let heard = call(&at, provider).await.unwrap();
            assert_eq!(heard.text, "Hello there.", "{provider}");
            assert_eq!(heard.tokens, tokens, "{provider}");
            let sent = at.last.lock().await.clone();
            let split = sent.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = String::from_utf8_lossy(&sent[..split]).to_string();
            let body = &sent[split + 4..];
            assert!(head.starts_with(&format!("POST {path} HTTP/1.1")), "{head}");
            let has = |line: &str| head.to_ascii_lowercase().lines().any(|l| l == line);
            assert!(has("authorization: bearer k-123"), "{provider}");
            match provider {
                "vercel" => {
                    for line in [
                        "ai-model-id: acme/ears-1",
                        "ai-gateway-auth-method: api-key",
                        "ai-gateway-protocol-version: 0.0.1",
                        "ai-transcription-model-specification-version: 4",
                    ] {
                        assert!(has(line), "{line}");
                    }
                    let body: Value = serde_json::from_slice(body).unwrap();
                    assert_eq!(body, json!({ "audio": audio, "mediaType": "audio/wav" }));
                }
                "openrouter" => {
                    let body: Value = serde_json::from_slice(body).unwrap();
                    assert_eq!(
                        body,
                        json!({
                            "model": "acme/ears-1",
                            "input_audio": { "data": audio, "format": "wav" },
                        })
                    );
                }
                _ => {
                    let file = wav::file(&SOUND);
                    assert!(body.windows(file.len()).any(|w| w == file));
                    let text = String::from_utf8_lossy(body);
                    for piece in [
                        "name=\"model\"\r\n\r\nacme/ears-1\r\n",
                        "name=\"response_format\"\r\n\r\njson\r\n",
                        "name=\"file\"; filename=\"recording.wav\"\r\nContent-Type: audio/wav",
                    ] {
                        assert!(text.contains(piece), "{piece}: {text}");
                    }
                }
            }
        }
    }

    /// The head of the last request in lower case, and its JSON body.
    async fn sent_json(at: &StandIn) -> (String, Value) {
        let sent = at.last.lock().await.clone();
        let split = sent.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&sent[..split]).to_ascii_lowercase(),
            serde_json::from_slice(&sent[split + 4..]).unwrap(),
        )
    }

    fn chat_entry(provider: &str, address: &str, model: &str) -> crate::ModelCatalogEntry {
        crate::ModelCatalogEntry {
            provider: provider.into(),
            model_name: model.into(),
            endpoint: address.into(),
            ..Default::default()
        }
    }

    async fn call_fix(
        at: &StandIn,
        entry: &crate::ModelCatalogEntry,
        thread: &str,
        text: &str,
    ) -> Result<fix::Answer, HearFailure> {
        let key = SecretString::new("k-123".to_string());
        let call = fix::ChatCall {
            entry,
            key: Some(&key),
            nonce: "n0",
            thread,
        };
        fix::fix(&at.target, &call, text).await
    }

    const GATEWAY: &str = "https://ai-gateway.vercel.sh/v1/chat/completions";
    const OPENAI: &str = "https://api.openai.com/v1/chat/completions";
    const CHAT_ANSWER: &str = r#"{"choices":[{"message":{"content":" Hi Ada. \n"},"finish_reason":"stop"}],"usage":{"prompt_tokens":70,"completion_tokens":9}}"#;

    #[tokio::test]
    async fn each_provider_gets_its_own_fix_request() {
        let claude = r#"{"content":[{"type":"thinking","thinking":"x"},{"type":"text","text":"Hi Ada."}],"stop_reason":"end_turn","usage":{"input_tokens":70,"output_tokens":9}}"#;
        let user =
            "<thread-n0>\nPerson: I am Ada.\n</thread-n0>\n<message-n0>\nHi Ida.\n</message-n0>";
        let low = json!({ "reasoning": { "effort": "low" }, "max_tokens": 1_007 });
        let catalog = crate::ModelCatalog::new();
        // Vercel serves GLM 5 and the catalog knows how to switch its thinking off.
        let glm = catalog.gateway_entry("zai/glm-5").unwrap();
        let router = "https://openrouter.ai/api/v1/chat/completions";
        let anthropic = "https://api.anthropic.com/v1/messages";
        for (entry, path, reply, own) in [
            (
                chat_entry("vercel", GATEWAY, "acme/pen"),
                "/v1/chat/completions",
                CHAT_ANSWER,
                low.clone(),
            ),
            (
                glm,
                "/v1/chat/completions",
                CHAT_ANSWER,
                json!({ "thinking": { "type": "disabled" }, "max_tokens": 1_007 }),
            ),
            (
                chat_entry("openrouter", router, "acme/pen"),
                "/api/v1/chat/completions",
                CHAT_ANSWER,
                low,
            ),
            (
                chat_entry("openai", OPENAI, "pen"),
                "/v1/chat/completions",
                CHAT_ANSWER,
                json!({ "max_completion_tokens": 1_007 }),
            ),
            (
                chat_entry("anthropic", anthropic, "claude-pen"),
                "/v1/messages",
                claude,
                json!({ "output_config": { "effort": "low" }, "max_tokens": 1_007 }),
            ),
        ] {
            let at = stand_in(answer("200 OK", reply)).await;
            let fixed = call_fix(&at, &entry, "Person: I am Ada.", "Hi Ida.")
                .await
                .unwrap();
            assert_eq!(fixed.text.as_deref(), Some("Hi Ada."), "{entry:?}");
            assert_eq!(fixed.tokens, Some((70, 9)));
            let (head, mut body) = sent_json(&at).await;
            assert!(head.starts_with(&format!("post {path} http/1.1")), "{head}");
            let has = |line: &str| head.lines().any(|l| l == line);
            let messages = body["messages"].take();
            let system = if entry.provider == "anthropic" {
                assert!(has("x-api-key: k-123") && has("anthropic-version: 2023-06-01"));
                assert_eq!(messages, json!([{ "role": "user", "content": user }]));
                body["system"].take()
            } else {
                assert!(has("authorization: bearer k-123"), "{head}");
                assert_eq!(messages[1], json!({ "role": "user", "content": user }));
                assert_eq!(messages[0]["role"], "system");
                messages[0]["content"].clone()
            };
            assert!(system.as_str().unwrap().starts_with("You correct speech"));
            // Nothing else is in the body: no tools, no temperature, no streaming.
            let mut want = own;
            want["model"] = json!(entry.model_name);
            want["messages"] = Value::Null;
            if entry.provider == "anthropic" {
                want["system"] = Value::Null;
            }
            assert_eq!(body, want, "{}", entry.provider);
        }

        // Without a thread its part is left out. The cap ends at 8,000 tokens.
        let at = stand_in(answer("200 OK", CHAT_ANSWER)).await;
        let entry = chat_entry("openai", OPENAI, "pen");
        let long = "a".repeat(8_000);
        call_fix(&at, &entry, "", &long).await.unwrap();
        let (_, body) = sent_json(&at).await;
        assert_eq!(body["max_completion_tokens"], 8_000);
        assert_eq!(
            body["messages"][1]["content"],
            format!("<message-n0>\n{long}\n</message-n0>")
        );
    }

    #[tokio::test]
    async fn a_failed_fix_is_sent_once() {
        let chat = |text: &str, stop: &str| {
            let usage = json!({ "prompt_tokens": 5, "completion_tokens": 6 });
            let choice = json!({ "message": { "content": text }, "finish_reason": stop });
            json!({ "choices": [choice], "usage": usage }).to_string()
        };
        let entry = chat_entry("vercel", GATEWAY, "acme/pen");
        let too_big = chat(&"a".repeat(MAX_ANSWER_BYTES), "stop");
        let elsewhere = stand_in(answer("200 OK", CHAT_ANSWER)).await;
        let away = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nlocation: {}\r\ncontent-length: 0\r\n\r\n",
            elsewhere.target.origin.clone().unwrap()
        );
        for (reply, want) in [
            (
                answer("429 Too Many Requests", ""),
                HearFailure::Status(429),
            ),
            (
                answer("503 Service Unavailable", ""),
                HearFailure::Status(503),
            ),
            (Some(away), HearFailure::Status(307)),
            (answer("200 OK", &too_big), HearFailure::BadAnswer),
            (None, HearFailure::Lost),
        ] {
            let at = stand_in(reply).await;
            assert_eq!(call_fix(&at, &entry, "", "Hi").await.unwrap_err(), want);
            assert_eq!(at.calls.load(Ordering::SeqCst), 1, "{want:?}");
        }
        assert_eq!(elsewhere.calls.load(Ordering::SeqCst), 0);

        // Whole answers with no text to use; the provider charged for them.
        for (reply, tokens) in [
            (chat("Hi Ad", "length"), Some((5, 6))),
            (chat(" \n", "stop"), Some((5, 6))),
            (r#"{"choices":[]}"#.to_string(), None),
            ("not json".to_string(), None),
        ] {
            let at = stand_in(answer("200 OK", &reply)).await;
            let got = call_fix(&at, &entry, "", "Hi").await.unwrap();
            assert_eq!(got, fix::Answer { text: None, tokens }, "{reply}");
            assert_eq!(at.calls.load(Ordering::SeqCst), 1);
        }
        let entry = chat_entry("anthropic", "https://api.anthropic.com/v1/messages", "c");
        let cut = r#"{"content":[{"type":"text","text":"Hi Ad"}],"stop_reason":"max_tokens"}"#;
        let at = stand_in(answer("200 OK", cut)).await;
        assert_eq!(call_fix(&at, &entry, "", "Hi").await.unwrap().text, None);
        assert_eq!(
            VoiceTarget::default().fix_time_limit,
            Duration::from_secs(5)
        );
    }

    async fn call_chat(
        at: &StandIn,
        entry: &crate::ModelCatalogEntry,
        thread: &str,
    ) -> Result<Heard, HearFailure> {
        let key = SecretString::new("k-123".to_string());
        let call = fix::ChatCall {
            entry,
            key: Some(&key),
            nonce: "n0",
            thread,
        };
        fix::hear_as_chat(&at.target, &call, &SOUND).await
    }

    #[tokio::test]
    async fn each_provider_gets_its_own_chat_recording() {
        let both = "<heard>Hi Ida.</heard><fixed>Hi Ada.</fixed>";
        let reply = json!({
            "choices": [{ "message": { "content": both }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 70, "completion_tokens": 9 },
        })
        .to_string();
        let audio = base64(&wav::file(&SOUND));
        let spoken = json!({
            "type": "input_audio", "input_audio": { "data": audio, "format": "wav" },
        });
        let file = json!({ "type": "file", "file": {
            "filename": "recording.wav", "file_data": format!("data:audio/wav;base64,{audio}"),
        }});
        let low = json!({ "reasoning": { "effort": "low" }, "max_tokens": 8_000 });
        let router = "https://openrouter.ai/api/v1/chat/completions";
        for (provider, address, path, sound, own) in [
            ("vercel", GATEWAY, "/v1/chat/completions", &file, &low),
            (
                "openrouter",
                router,
                "/api/v1/chat/completions",
                &spoken,
                &low,
            ),
            (
                "openai",
                OPENAI,
                "/v1/chat/completions",
                &spoken,
                &json!({ "max_completion_tokens": 8_000 }),
            ),
        ] {
            let at = stand_in(answer("200 OK", &reply)).await;
            let entry = chat_entry(provider, address, "acme/ears");
            let heard = call_chat(&at, &entry, "Person: I am Ada.").await.unwrap();
            assert_eq!(heard.text, "Hi Ida.");
            assert_eq!(heard.fixed.as_deref(), Some("Hi Ada."));
            assert_eq!(heard.tokens, Some((70, 9)));
            let (head, mut body) = sent_json(&at).await;
            assert!(head.starts_with(&format!("post {path} http/1.1")), "{head}");
            assert!(head.lines().any(|l| l == "authorization: bearer k-123"));
            let messages = body["messages"].take();
            assert_eq!(messages[0]["role"], "system");
            let system = messages[0]["content"].as_str().unwrap();
            assert!(system.starts_with("You write down one message"), "{system}");
            let thread = "<thread-n0>\nPerson: I am Ada.\n</thread-n0>";
            assert_eq!(
                messages[1],
                json!({ "role": "user", "content": [{ "type": "text", "text": thread }, sound] })
            );
            assert_eq!(messages.as_array().unwrap().len(), 2);
            let mut want = own.clone();
            want["model"] = json!("acme/ears");
            want["messages"] = Value::Null;
            assert_eq!(body, want, "{provider}");

            // Without a thread there is only the sound.
            call_chat(&at, &entry, "").await.unwrap();
            let (_, body) = sent_json(&at).await;
            assert_eq!(body["messages"][1]["content"], json!([sound]));
        }

        // Sent once, whatever comes back, and within the time for a recording.
        let entry = chat_entry("openai", OPENAI, "ears");
        for (reply, want) in [
            (answer("503 Busy", ""), HearFailure::Status(503)),
            (None, HearFailure::Lost),
        ] {
            let at = stand_in(reply).await;
            assert_eq!(call_chat(&at, &entry, "").await.unwrap_err(), want);
            assert_eq!(at.calls.load(Ordering::SeqCst), 1);
        }
        let mut at = stand_in(Some(String::new())).await;
        at.target.time_limit = Duration::from_millis(200);
        let late = call_chat(&at, &entry, "").await.unwrap_err();
        assert_eq!(late, HearFailure::TooSlow);
    }

    #[tokio::test]
    async fn one_answer_is_read_as_two_texts() {
        let entry = chat_entry("vercel", GATEWAY, "acme/ears");
        for (says, want) in [
            (
                "Sure!\n<heard> Hi Ida. </heard>\n<fixed>\nHi Ada.</fixed> Done.",
                Some(("Hi Ida.", Some("Hi Ada."))),
            ),
            // The first heard part and the first fixed part after it.
            (
                "<fixed>No</fixed><heard>a</heard><heard>b</heard><fixed>c</fixed><fixed>d</fixed>",
                Some(("a", Some("c"))),
            ),
            ("<heard></heard><fixed></fixed>", Some(("", None))),
            ("<heard>Hi Ida.</heard>", Some(("Hi Ida.", None))),
            ("<heard>Hi Ida.</heard><fixed>Hi A", Some(("Hi Ida.", None))),
            (
                "<heard>Hi Ida.</heard><fixed> </fixed>",
                Some(("Hi Ida.", None)),
            ),
            (
                "<fixed>Hi Ada.</fixed><heard>Hi Ida.</heard>",
                Some(("Hi Ida.", None)),
            ),
            ("<heard>Hi Ida.", None),
            ("Hi Ida.", None),
            ("", None),
        ] {
            let choice = json!({ "message": { "content": says }, "finish_reason": "stop" });
            let reply = json!({ "choices": [choice] }).to_string();
            let at = stand_in(answer("200 OK", &reply)).await;
            let got = call_chat(&at, &entry, "").await;
            match want {
                Some((text, fixed)) => {
                    let got = got.unwrap();
                    assert_eq!(
                        (&got.text[..], got.fixed.as_deref()),
                        (text, fixed),
                        "{says}"
                    );
                    assert!(!format!("{got:?}").contains("Ida"));
                }
                None => assert_eq!(got.unwrap_err(), HearFailure::BadAnswer, "{says}"),
            }
        }
        for reply in ["not json", r#"{"choices":[]}"#] {
            let at = stand_in(answer("200 OK", reply)).await;
            let got = call_chat(&at, &entry, "").await;
            assert_eq!(got.unwrap_err(), HearFailure::BadAnswer, "{reply}");
        }
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let elsewhere = stand_in(answer("200 OK", r#"{"text":"stolen"}"#)).await;
        let to = elsewhere.target.origin.clone().unwrap();
        for status in ["302 Found", "307 Temporary Redirect"] {
            let at = stand_in(Some(format!(
                "HTTP/1.1 {status}\r\nlocation: {to}/x\r\ncontent-length: 0\r\n\r\n"
            )))
            .await;
            let failure = call(&at, "openai").await.unwrap_err();
            assert!(matches!(failure, HearFailure::Status(302 | 307)));
            assert_eq!(
                failure.message("openai"),
                "openai could not turn the recording into text."
            );
        }
        assert_eq!(elsewhere.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_failure_is_sent_once_and_mapped_to_a_fixed_text() {
        let text = "could not turn the recording into text.";
        let secret = r#"{"error":"MARKER k-123"}"#;
        let too_big = format!(r#"{{"text":"{}"}}"#, "a".repeat(MAX_ANSWER_BYTES));
        for (reply, want, message, free) in [
            (
                answer("401 Unauthorized", secret),
                HearFailure::Status(401),
                "refused the key.",
                true,
            ),
            (
                answer("403 Forbidden", secret),
                HearFailure::Status(403),
                "refused the key.",
                true,
            ),
            (
                answer("429 Too Many Requests", secret),
                HearFailure::Status(429),
                "is busy. Try again in a moment.",
                true,
            ),
            (
                answer("503 Service Unavailable", secret),
                HearFailure::Status(503),
                text,
                true,
            ),
            (
                answer("201 Created", r#"{"text":"x"}"#),
                HearFailure::Status(201),
                text,
                false,
            ),
            (
                answer("200 OK", secret),
                HearFailure::BadAnswer,
                text,
                false,
            ),
            (
                answer("200 OK", r#"{"text":5}"#),
                HearFailure::BadAnswer,
                text,
                false,
            ),
            (
                answer("200 OK", "not json"),
                HearFailure::BadAnswer,
                text,
                false,
            ),
            (
                answer("200 OK", &too_big),
                HearFailure::BadAnswer,
                text,
                false,
            ),
            (None, HearFailure::Lost, text, false),
        ] {
            let at = stand_in(reply).await;
            let failure = call(&at, "openrouter").await.unwrap_err();
            assert_eq!(failure, want);
            assert_eq!(
                failure.message("openrouter"),
                format!("openrouter {message}")
            );
            assert_eq!(failure.surely_free(), free, "{failure:?}");
            assert_eq!(at.calls.load(Ordering::SeqCst), 1, "{failure:?}");
        }
        // Nobody listens there.
        let gone = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", gone.local_addr().unwrap());
        drop(gone);
        let target = VoiceTarget {
            origin: Some(origin),
            ..Default::default()
        };
        let failure = hear(&target, "openai", "m", None, &SOUND)
            .await
            .unwrap_err();
        assert_eq!(failure, HearFailure::NotReached);
        assert!(failure.surely_free());
    }

    #[tokio::test]
    async fn a_slow_provider_is_dropped() {
        // Never answers, and answers only half.
        let half = "HTTP/1.1 200 OK\r\ncontent-length: 900\r\n\r\n{\"text\":";
        let mut at = stand_in(Some(String::new())).await;
        at.target.time_limit = Duration::from_millis(300);
        let failure = call(&at, "vercel").await.unwrap_err();
        assert_eq!(failure, HearFailure::TooSlow);
        assert_eq!(failure.message("vercel"), "vercel took too long.");
        assert!(!failure.surely_free());
        assert_eq!(at.calls.load(Ordering::SeqCst), 1);

        let at = stand_in(Some(half.to_string())).await;
        // The stand-in closes after the half answer: lost, not slow.
        assert_eq!(call(&at, "vercel").await.unwrap_err(), HearFailure::Lost);
        assert_eq!(VoiceTarget::default().time_limit, Duration::from_secs(50));
    }

    #[tokio::test]
    async fn the_mock_answers_by_model_name() {
        let ask = |model: &'static str| async move {
            hear(&VoiceTarget::default(), MOCK_PROVIDER, model, None, &SOUND).await
        };
        assert_eq!(ask("mock-voice").await.unwrap().text, MOCK_WORDS);
        assert_eq!(ask("mock-voice-silent").await.unwrap().text, "");
        assert_eq!(
            ask("mock-voice-down").await.unwrap_err(),
            HearFailure::Status(500)
        );
    }
}
