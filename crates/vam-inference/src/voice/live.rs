//! Speech to a live voice model and its words back while the person speaks (VI-R412 to VI-R415).
//!
//! The protocol is that of Vercel's own SDK (`@ai-sdk/gateway` 4.0.180). One call is one
//! connection: nothing here connects a second time. What the provider writes in an error never
//! leaves this file.

use std::pin::Pin;
use std::sync::LazyLock;
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use reqwest::header::HeaderValue;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream};
use tokio_tungstenite::tungstenite::handshake::{client::generate_key, derive_accept_key};
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;
use vam_security::tls_roots::BundledRoots as _;

use super::{tokens_of, vercel_headers, HearFailure, VoiceTarget, MOCK_PROVIDER, MOCK_WORDS};

/// Samples a second of the sound: 16-bit, one channel.
const RATE: u32 = 16_000;
/// The largest message read from a provider.
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const ORIGIN: &str = "https://ai-gateway.vercel.sh";
const PATH: &str = "/v4/ai/transcription-model";
const PROTOCOL: &str = "ai-gateway-transcription.v1";

trait Pipe: AsyncRead + AsyncWrite + Send {}
impl<T: AsyncRead + AsyncWrite + Send> Pipe for T {}
type Socket = WebSocketStream<Pin<Box<dyn Pipe>>>;

/// One message of the provider that matters.
pub enum Part {
    Words(WordsPart),
    /// The provider is done. `text` is empty when it gave none.
    Finish {
        text: String,
        tokens: Option<(i64, i64)>,
    },
}

/// Words for one segment, the one named `id` or, without a name, the newest open one.
pub struct WordsPart {
    pub id: Option<String>,
    pub kind: WordsKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordsKind {
    /// Added to the settled words.
    Delta,
    /// The uncertain words from now on.
    Partial,
    /// All words of the segment, which is closed with it.
    Final,
}

/// The sending half. Dropping both halves drops the connection, which the provider takes as an
/// abort.
pub struct LiveSender(SplitSink<Socket, Message>);

/// The receiving half.
pub struct LiveReceiver {
    stream: SplitStream<Socket>,
    provider: String,
}

/// Connects to `model` at `provider` and says what sound will come. The caller limits the time.
pub async fn open(
    target: &VoiceTarget,
    provider: &str,
    model: &str,
    key: Option<&SecretString>,
) -> Result<(LiveSender, LiveReceiver), HearFailure> {
    let pipe: Pin<Box<dyn Pipe>> = match provider {
        MOCK_PROVIDER => {
            let (ours, theirs) = tokio::io::duplex(64 * 1024);
            tokio::spawn(mock(theirs, model.to_string()));
            Box::pin(ours)
        }
        "vercel" => Box::pin(connect(target, model, key).await?),
        _ => return Err(HearFailure::NotReached),
    };
    let limits = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let socket = WebSocketStream::from_raw_socket(pipe, Role::Client, Some(limits)).await;
    let (sink, stream) = socket.split();
    let mut sender = LiveSender(sink);
    let start = json!({
        "type": "transcription-stream.start",
        "inputAudioFormat": { "type": "audio/pcm", "rate": RATE },
    });
    sender.put(Message::text(start.to_string())).await?;
    sender.flush().await?;
    let provider = provider.to_string();
    Ok((sender, LiveReceiver { stream, provider }))
}

/// No redirect and no kept connection. HTTP/1.1, because the upgrade needs it.
static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .bundled_roots()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(10))
        .build()
        .ok()
});

/// The WebSocket opening, made with the same HTTP client as every other provider call.
async fn connect(
    target: &VoiceTarget,
    model: &str,
    key: Option<&SecretString>,
) -> Result<reqwest::Upgraded, HearFailure> {
    let client = CLIENT.as_ref().ok_or(HearFailure::NotReached)?;
    let origin = target.origin.as_deref().unwrap_or(ORIGIN);
    let mut protocols = PROTOCOL.to_string();
    let mut request = vercel_headers(client.get(format!("{origin}{PATH}")), model)
        .query(&[("ai-model-id", model)]);
    if let Some(key) = key {
        let key = key.expose_secret();
        request = request.bearer_auth(key);
        protocols.push_str(", ai-gateway-auth.");
        protocols.push_str(key);
    }
    let mut protocols = HeaderValue::from_str(&protocols).map_err(|_| HearFailure::KeyRefused)?;
    // No log of a request shows a sensitive header.
    protocols.set_sensitive(true);
    let nonce = generate_key();
    let response = request
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", &nonce)
        .header("sec-websocket-protocol", protocols)
        .send()
        .await
        .map_err(|e| {
            if e.is_connect() || e.is_builder() {
                HearFailure::NotReached
            } else {
                HearFailure::Lost
            }
        })?;
    let status = response.status().as_u16();
    if status != 101 {
        return Err(HearFailure::Status(status));
    }
    let accept = response.headers().get("sec-websocket-accept");
    if accept.map(HeaderValue::as_bytes) != Some(derive_accept_key(nonce.as_bytes()).as_bytes()) {
        return Err(HearFailure::BadAnswer);
    }
    response.upgrade().await.map_err(|_| HearFailure::Lost)
}

impl LiveSender {
    /// Takes a piece of sound. Follow it with [`Self::flush`], which waits until the provider has
    /// taken it.
    pub async fn sound(&mut self, piece: Bytes) -> Result<(), HearFailure> {
        self.put(Message::Binary(piece)).await
    }

    /// Says that the sound is over. Follow it with [`Self::flush`].
    pub async fn stop(&mut self) -> Result<(), HearFailure> {
        let done = json!({ "type": "transcription-stream.audio-done" });
        self.put(Message::text(done.to_string())).await
    }

    async fn put(&mut self, message: Message) -> Result<(), HearFailure> {
        self.0.feed(message).await.map_err(|_| HearFailure::Lost)
    }

    /// Can be dropped and called again.
    pub async fn flush(&mut self) -> Result<(), HearFailure> {
        self.0.flush().await.map_err(|_| HearFailure::Lost)
    }
}

impl LiveReceiver {
    /// The next part that matters. Can be dropped and called again.
    pub async fn next(&mut self) -> Result<Part, HearFailure> {
        loop {
            match self.stream.next().await {
                Some(Ok(Message::Text(text))) => {
                    if let Some(part) = read_part(&self.provider, &text) {
                        return part;
                    }
                }
                // Before `finish`, whatever code it carries.
                Some(Ok(Message::Close(_))) | None => return Err(HearFailure::Lost),
                Some(Ok(_)) => {}
                Some(Err(tokio_tungstenite::tungstenite::Error::Capacity(_))) => {
                    return Err(HearFailure::BadAnswer)
                }
                Some(Err(_)) => return Err(HearFailure::Lost),
            }
        }
    }
}

/// `None` for what is ignored: an unknown part, or one that can't be read.
fn read_part(provider: &str, text: &str) -> Option<Result<Part, HearFailure>> {
    let part: Value = serde_json::from_str(text).ok()?;
    let (kind, words) = match part["type"].as_str()? {
        "transcript-delta" => (WordsKind::Delta, &part["delta"]),
        "transcript-partial" => (WordsKind::Partial, &part["text"]),
        "transcript-final" => (WordsKind::Final, &part["text"]),
        "finish" => {
            let text = match &part["text"] {
                Value::Null => "",
                text => text.as_str()?,
            };
            return Some(Ok(Part::Finish {
                text: text.trim().to_string(),
                tokens: tokens_of(provider, &part["usage"]),
            }));
        }
        "error" => {
            return Some(Err(match part["error"]["type"].as_str() {
                Some("authentication_error" | "forbidden") => HearFailure::KeyRefused,
                Some("rate_limit_exceeded") => HearFailure::Busy,
                _ => HearFailure::BadAnswer,
            }))
        }
        _ => return None,
    };
    let id = match &part["id"] {
        Value::Null => None,
        id => Some(id.as_str()?.to_string()),
    };
    Some(Ok(Part::Words(WordsPart {
        id,
        kind,
        text: words.as_str()?.to_string(),
    })))
}

#[derive(Default)]
struct Segment {
    id: Option<String>,
    settled: String,
    uncertain: String,
    is_final: bool,
}

/// All words so far, by segment in the order the segments first came (VI-R412).
#[derive(Default)]
pub struct Words(Vec<Segment>);

impl Words {
    pub fn apply(&mut self, part: WordsPart) {
        let found = match &part.id {
            Some(_) => self.0.iter().position(|s| s.id == part.id),
            None => self.0.iter().rposition(|s| !s.is_final),
        };
        let at = found.unwrap_or_else(|| {
            self.0.push(Segment {
                id: part.id.clone(),
                ..Default::default()
            });
            self.0.len() - 1
        });
        let segment = &mut self.0[at];
        if segment.is_final {
            return;
        }
        match part.kind {
            WordsKind::Delta => {
                segment.settled.push_str(&part.text);
                segment.uncertain.clear();
            }
            WordsKind::Partial => segment.uncertain = part.text,
            WordsKind::Final => {
                segment.settled = part.text;
                segment.uncertain.clear();
                segment.is_final = true;
            }
        }
    }

    /// `text`, the settled words, and `tail`, the uncertain ones. Shown one after the other they
    /// read right: `tail` brings its own space.
    pub fn shown(&self) -> (String, String) {
        let mut text = String::new();
        let mut tail = String::new();
        for segment in self.0.iter().filter(|s| !s.settled.is_empty()) {
            join(&mut text, &segment.settled);
        }
        let last_settled = self.0.iter().rposition(|s| !s.settled.is_empty());
        for (at, segment) in self.0.iter().enumerate() {
            if segment.uncertain.is_empty() {
                continue;
            }
            if tail.is_empty() {
                // Words that go on in the segment the text ends with come as the provider wrote
                // them.
                if last_settled != Some(at) && needs_space(&text, &segment.uncertain) {
                    tail.push(' ');
                }
                tail.push_str(&segment.uncertain);
            } else {
                join(&mut tail, &segment.uncertain);
            }
        }
        (text, tail)
    }
}

fn needs_space(before: &str, after: &str) -> bool {
    !before.is_empty()
        && !before.ends_with(char::is_whitespace)
        && !after.starts_with(char::is_whitespace)
}

fn join(all: &mut String, more: &str) {
    if needs_space(all, more) {
        all.push(' ');
    }
    all.push_str(more);
}

/// The scripted provider: speaks the same protocol over a pipe in memory, and the model's name
/// picks what it does.
async fn mock(pipe: DuplexStream, model: String) {
    let mut socket = WebSocketStream::from_raw_socket(pipe, Role::Server, None).await;
    let mut parts = Vec::new();
    let mut heard = false;
    while let Some(Ok(message)) = socket.next().await {
        match message {
            Message::Binary(_) if !heard => {
                heard = true;
                match model.as_str() {
                    "mock-voice-down" => parts.push(json!({
                        "type": "error",
                        "error": { "type": "internal_server_error", "message": "MARKER-FROM-THE-PROVIDER: out of order" },
                    })),
                    "mock-voice-silent" => {}
                    _ => {
                        parts.push(json!({ "type": "transcript-delta", "id": "1", "delta": "Please check the deploy" }));
                        parts.push(json!({ "type": "transcript-partial", "id": "1", "text": " for ser" }));
                    }
                }
            }
            Message::Text(text) if text.contains("audio-done") => match model.as_str() {
                "mock-voice-slow" => {}
                "mock-voice-silent" => parts.push(json!({ "type": "finish", "text": "" })),
                _ => {
                    // The last words take a moment, so an app sees the uncertain ones before.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    parts
                        .push(json!({ "type": "transcript-final", "id": "1", "text": MOCK_WORDS }));
                    parts.push(json!({ "type": "finish", "text": MOCK_WORDS }));
                }
            },
            _ => {}
        }
        for part in parts.drain(..) {
            if socket.send(Message::text(part.to_string())).await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    fn words(id: &str, kind: WordsKind, text: &str) -> WordsPart {
        WordsPart {
            id: (!id.is_empty()).then(|| id.to_string()),
            kind,
            text: text.to_string(),
        }
    }

    #[test]
    fn parts_become_text_and_tail() {
        use WordsKind::{Delta, Final, Partial};
        // Each row: the part, then `text` and `tail` after it.
        type Row = (
            &'static str,
            WordsKind,
            &'static str,
            &'static str,
            &'static str,
        );
        let runs: [&[Row]; 7] = [
            // Google and AssemblyAI: partials that are replaced, then a final, turn by turn.
            &[
                ("a", Partial, "please", "", "please"),
                ("a", Partial, "Please check", "", "Please check"),
                ("a", Final, "Please check it.", "Please check it.", ""),
                ("b", Partial, "then", "Please check it.", " then"),
                ("b", Final, "Then go.", "Please check it. Then go.", ""),
            ],
            // OpenAI: deltas, and a final that says the same.
            &[
                ("a", Delta, "Please", "Please", ""),
                ("a", Delta, " check", "Please check", ""),
                ("a", Final, "Please check.", "Please check.", ""),
                ("b", Delta, "Now", "Please check. Now", ""),
            ],
            // Settled and uncertain words of one segment.
            &[
                ("a", Delta, "Please", "Please", ""),
                ("a", Partial, " che", "Please", " che"),
                ("a", Delta, " check", "Please check", ""),
            ],
            // Without names: the newest open segment, else a new one.
            &[
                ("", Partial, "one", "", "one"),
                ("", Final, "One.", "One.", ""),
                ("", Partial, "two", "One.", " two"),
                ("", Delta, "Two", "One. Two", ""),
                ("", Final, "Two!", "One. Two!", ""),
            ],
            // A nameless part joins the newest open segment, also a named one.
            &[
                ("a", Partial, "one", "", "one"),
                ("b", Final, "Two.", "Two.", " one"),
                ("", Final, "One.", "One. Two.", ""),
            ],
            // A part for a closed segment is ignored; the order is that of the first parts.
            &[
                ("a", Partial, "x", "", "x"),
                ("b", Delta, "second", "second", " x"),
                ("a", Final, "first", "first second", ""),
                ("a", Delta, " more", "first second", ""),
                ("a", Partial, " more", "first second", ""),
            ],
            // A space that is there already is not doubled.
            &[
                ("a", Final, "One. ", "One. ", ""),
                ("b", Partial, "two", "One. ", "two"),
                ("c", Partial, " three", "One. ", "two three"),
                ("d", Partial, "four", "One. ", "two three four"),
            ],
        ];
        for run in runs {
            let mut all = Words::default();
            for (id, kind, said, text, tail) in run {
                all.apply(words(id, *kind, said));
                assert_eq!(all.shown(), (text.to_string(), tail.to_string()), "{said}");
            }
        }
    }

    #[test]
    fn unreadable_parts_are_ignored() {
        for text in [
            "",
            "not json",
            "[]",
            "5",
            r#"{"text":"x"}"#,
            r#"{"type":"raw","rawValue":"x"}"#,
            r#"{"type":"stream-start","warnings":[]}"#,
            r#"{"type":"transcript-delta"}"#,
            r#"{"type":"transcript-delta","text":"x"}"#,
            r#"{"type":"transcript-final","text":5}"#,
            r#"{"type":"transcript-final","id":5,"text":"x"}"#,
            r#"{"type":"finish","text":5}"#,
        ] {
            assert!(read_part("vercel", text).is_none(), "{text}");
        }
        let finish =
            r#"{"type":"finish","text":" Hi. ","usage":{"inputTokens":7,"outputTokens":2}}"#;
        let Some(Ok(Part::Finish { text, tokens })) = read_part("vercel", finish) else {
            panic!("not a finish");
        };
        assert_eq!((text.as_str(), tokens), ("Hi.", Some((7, 2))));
        assert!(matches!(
            read_part("vercel", r#"{"type":"finish"}"#),
            Some(Ok(Part::Finish { tokens: None, .. }))
        ));
    }

    /// Reads the head of an HTTP request.
    async fn head(socket: &mut TcpStream) -> String {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.unwrap());
        }
        String::from_utf8(head).unwrap()
    }

    fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then_some(value)
        })
    }

    /// Accepts one connection at a time, answers with `status`, and after a 101 sends `parts` and
    /// closes. Keeps the heads and the messages it got.
    #[derive(Clone, Default)]
    struct Seen {
        heads: Arc<Mutex<Vec<String>>>,
        messages: Arc<Mutex<Vec<Message>>>,
    }

    async fn stand_in(status: &'static str, parts: Vec<String>) -> (VoiceTarget, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let seen = Seen::default();
        let kept = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let head = head(&mut socket).await;
                let accept = derive_accept_key(
                    header(&head, "sec-websocket-key")
                        .unwrap_or_default()
                        .as_bytes(),
                );
                kept.heads.lock().unwrap().push(head);
                let answer = match status {
                    "101 Switching Protocols" => format!(
                        "HTTP/1.1 {status}\r\nconnection: upgrade\r\nupgrade: websocket\r\n\
                         sec-websocket-accept: {accept}\r\n\r\n"
                    ),
                    "101 Wrong Accept" => "HTTP/1.1 101 Switching Protocols\r\n\
                         connection: upgrade\r\nupgrade: websocket\r\n\
                         sec-websocket-accept: AAAA\r\n\r\n"
                        .to_string(),
                    _ => format!(
                        "HTTP/1.1 {status}\r\nlocation: /elsewhere\r\ncontent-length: 11\r\n\r\nMARKER k-12"
                    ),
                };
                socket.write_all(answer.as_bytes()).await.unwrap();
                if !status.starts_with("101") {
                    continue;
                }
                let mut socket = WebSocketStream::from_raw_socket(socket, Role::Server, None).await;
                // Everything up to the end of the sound, then the answer.
                while let Some(Ok(message)) = socket.next().await {
                    let done = message.to_text().is_ok_and(|t| t.contains("audio-done"));
                    kept.messages.lock().unwrap().push(message);
                    if done {
                        break;
                    }
                }
                for part in &parts {
                    let _ = socket.send(Message::text(part.clone())).await;
                }
                let _ = socket.close(None).await;
                while let Some(Ok(_)) = socket.next().await {}
            }
        });
        let target = VoiceTarget {
            origin: Some(origin),
            ..Default::default()
        };
        (target, seen)
    }

    /// One call with two pieces of sound: the finished text, or the failure.
    async fn call(target: &VoiceTarget) -> Result<String, HearFailure> {
        let key = SecretString::new("k-123".to_string());
        let (mut sender, mut receiver) = open(target, "vercel", "acme/live-1", Some(&key)).await?;
        for piece in [&[1u8, 2, 3, 4][..], &[5, 6]] {
            sender.sound(Bytes::from_static(piece)).await?;
            sender.flush().await?;
        }
        sender.stop().await?;
        sender.flush().await?;
        loop {
            if let Part::Finish { text, .. } = receiver.next().await? {
                return Ok(text);
            }
        }
    }

    const OPEN: &str = "101 Switching Protocols";

    #[tokio::test]
    async fn vercel_gets_its_own_protocol() {
        let finish = r#"{"type":"finish","text":"Hello."}"#.to_string();
        let (target, seen) = stand_in(OPEN, vec![finish]).await;
        assert_eq!(call(&target).await.unwrap(), "Hello.");
        let heads = seen.heads.lock().unwrap().clone();
        assert_eq!(heads.len(), 1);
        assert!(
            heads[0].starts_with(
                "GET /v4/ai/transcription-model?ai-model-id=acme%2Flive-1 HTTP/1.1\r\n"
            ),
            "{}",
            heads[0]
        );
        for (name, value) in [
            ("authorization", "Bearer k-123"),
            ("ai-model-id", "acme/live-1"),
            ("ai-gateway-auth-method", "api-key"),
            ("ai-gateway-protocol-version", "0.0.1"),
            ("ai-transcription-model-specification-version", "4"),
            (
                "sec-websocket-protocol",
                "ai-gateway-transcription.v1, ai-gateway-auth.k-123",
            ),
            ("sec-websocket-version", "13"),
            ("upgrade", "websocket"),
        ] {
            assert_eq!(header(&heads[0], name), Some(value), "{name}");
        }
        let messages = seen.messages.lock().unwrap().clone();
        let text = |m: &Message| -> Value { serde_json::from_str(m.to_text().unwrap()).unwrap() };
        assert_eq!(messages.len(), 4);
        assert_eq!(
            text(&messages[0]),
            json!({
                "type": "transcription-stream.start",
                "inputAudioFormat": { "type": "audio/pcm", "rate": 16000 },
            })
        );
        assert_eq!(messages[1], Message::binary(vec![1, 2, 3, 4]));
        assert_eq!(messages[2], Message::binary(vec![5, 6]));
        assert_eq!(
            text(&messages[3]),
            json!({ "type": "transcription-stream.audio-done" })
        );
    }

    #[tokio::test]
    async fn each_live_failure_has_a_fixed_text() {
        let general = "vercel could not turn the recording into text.";
        let refused = "vercel refused the key.";
        let busy = "vercel is busy. Try again in a moment.";
        let error = |kind: &str| {
            vec![
                json!({ "type": "error", "error": { "type": kind, "message": "MARKER k-123" } })
                    .to_string(),
            ]
        };
        for (status, parts, want) in [
            ("401 Unauthorized", vec![], refused),
            ("403 Forbidden", vec![], refused),
            ("429 Too Many Requests", vec![], busy),
            ("500 Oops", vec![], general),
            ("302 Found", vec![], general),
            ("200 OK", vec![], general),
            ("101 Wrong Accept", vec![], general),
            (OPEN, error("authentication_error"), refused),
            (OPEN, error("forbidden"), refused),
            (OPEN, error("rate_limit_exceeded"), busy),
            (OPEN, error("model_not_found"), general),
            (OPEN, vec![r#"{"type":"error"}"#.to_string()], general),
            // Closed without `finish`, and a message that is too large.
            (OPEN, vec![], general),
            (OPEN, vec!["a".repeat(MAX_MESSAGE_BYTES + 1)], general),
        ] {
            let what = format!(
                "{status} {}",
                parts.first().map_or("", |p| &p[..p.len().min(80)])
            );
            let (target, seen) = stand_in(status, parts).await;
            let failure = call(&target).await.unwrap_err();
            assert_eq!(failure.message("vercel"), want, "{what}");
            assert_eq!(
                seen.heads.lock().unwrap().len(),
                1,
                "{what}: one connection"
            );
        }
        let gone = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = VoiceTarget {
            origin: Some(format!("http://{}", gone.local_addr().unwrap())),
            ..Default::default()
        };
        drop(gone);
        assert_eq!(call(&target).await.unwrap_err(), HearFailure::NotReached);
        // Only Vercel, and nothing is sent anywhere else.
        let other = open(&target, "openai", "m", None).await;
        assert!(matches!(other, Err(HearFailure::NotReached)));
    }
}
