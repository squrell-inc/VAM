//! Test-only steps for live speech (`GET /v1/voice/live`, a WebSocket): `voice-live` opens a
//! connection as an identity, sends sound and reads the messages; `voice-live-end` ends one that
//! was held open. Contract and examples: `e2e/README.md` ("Live speech").
//!
//! This module is a child of `engine`, so it reads the engine's private state.

use super::identity::Credential;
use super::{field_problems, Engine, Fail};
use crate::scenario::Class;
use futures_util::{SinkExt, StreamExt};
use reqwest::header::{HeaderMap, HeaderValue};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;
use tokio_tungstenite::tungstenite::handshake::{client::generate_key, derive_accept_key};
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

const PATH: &str = "/v1/voice/live";
const PROTOCOL: &str = "vam-voice.v1";
/// Bytes of a tenth of a second of sound, as the app sends it.
const PIECE: usize = 3_200;
/// Bytes of a second.
const SECOND: usize = 32_000;
/// The longest wait for one message.
const WAIT: Duration = Duration::from_secs(20);

/// `voice-live: { as, credential, signIn, path, status, seconds, send, end, name, messages, code }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoiceLive {
    /// Alias of an `org` piece, or of an `app` piece with `credential: app-key`.
    #[serde(rename = "as")]
    pub as_: String,
    #[serde(default = "key")]
    pub credential: Credential,
    #[serde(default)]
    pub sign_in: SignIn,
    /// Another path to open (default `/v1/voice/live`).
    pub path: Option<String>,
    /// The connection is refused with this plain HTTP status. Without it, it must open.
    pub status: Option<u16>,
    /// Seconds of sound to send, in pieces of a tenth (default 0).
    #[serde(default)]
    pub seconds: u32,
    /// One more message after the sound: a text, or a binary piece of so many bytes.
    pub send: Option<Extra>,
    #[serde(default)]
    pub end: End,
    /// Keeps the open connection for `voice-live-end` (only with `end: hold`).
    pub name: Option<String>,
    /// Messages that must arrive in this order, others between them allowed. The same matchers as
    /// every `fields`.
    #[serde(default)]
    pub messages: Vec<BTreeMap<String, serde_yaml::Value>>,
    /// The close code the connection must end with.
    pub code: Option<u16>,
    /// No message may hold this text.
    pub lacks: Option<String>,
}

fn key() -> Credential {
    Credential::Key
}

/// How the sign-in is sent. With `protocol` the step also checks that neither the answer nor the
/// server's log repeats it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignIn {
    #[default]
    Header,
    Protocol,
    None,
}

/// `{ text }` or `{ bytes: n }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extra {
    pub text: Option<String>,
    pub bytes: Option<usize>,
}

/// What happens after the sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum End {
    /// Send `stop` and read to the end.
    #[default]
    Stop,
    /// Send nothing more and read to the end.
    Wait,
    /// Drop the connection, once the first `text` shows that the sound has arrived.
    Drop,
    /// Keep it open as `name`.
    Hold,
}

/// `voice-live-end: { name, end, messages, code }`: ends a held connection.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoiceLiveEnd {
    pub name: String,
    #[serde(default)]
    pub end: End,
    #[serde(default)]
    pub messages: Vec<BTreeMap<String, serde_yaml::Value>>,
    pub code: Option<u16>,
}

/// An open connection and what it has received.
pub(super) struct Live {
    runtime: tokio::runtime::Runtime,
    socket: WebSocketStream<reqwest::Upgraded>,
    seen: Vec<Value>,
    code: Option<u16>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Live")
    }
}

fn product(expected: impl Into<String>, observed: impl Into<String>) -> Fail {
    Fail::new(Class::Product, expected, observed)
}

fn scenario(expected: impl Into<String>, observed: impl Into<String>) -> Fail {
    Fail::new(Class::Scenario, expected, observed)
}

fn harness(e: impl std::fmt::Display) -> Fail {
    Fail::new(Class::Harness, "a WebSocket client", e.to_string())
}

impl Live {
    /// Reads one message; `false` when the connection has ended.
    fn read(&mut self) -> Result<bool, Fail> {
        let next = self
            .runtime
            .block_on(async { tokio::time::timeout(WAIT, self.socket.next()).await });
        match next {
            Err(_) => Err(product(
                "a message or the end of the live connection",
                format!("nothing for {WAIT:?}; so far {}", self.shown()),
            )),
            Ok(Some(Ok(Message::Text(text)))) => {
                let message = serde_json::from_str(&text).map_err(|e| {
                    product("messages that are JSON", format!("{e}: {}", text.as_str()))
                })?;
                self.seen.push(message);
                Ok(true)
            }
            Ok(Some(Ok(Message::Close(frame)))) => {
                self.code = frame.map(|f| f.code.into());
                Ok(true)
            }
            Ok(Some(Ok(_))) => Ok(true),
            Ok(Some(Err(_))) | Ok(None) => Ok(false),
        }
    }

    /// Sends, unless the server has ended the connection: its last message says why.
    fn send(&mut self, message: Message) {
        let _ = self
            .runtime
            .block_on(async { tokio::time::timeout(WAIT, self.socket.send(message)).await });
    }

    fn has(&self, kind: &str) -> bool {
        self.seen.iter().any(|m| m["type"] == kind)
    }

    /// Reads until a message of `kind` came or the connection ended.
    fn read_until(&mut self, kind: &str) -> Result<bool, Fail> {
        while !self.has(kind) {
            if !self.read()? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn end(&mut self, end: End) -> Result<(), Fail> {
        match end {
            End::Hold => return Ok(()),
            End::Drop => {
                if !self.read_until("text")? {
                    return Err(product("a `text` message", self.shown()));
                }
                return Ok(());
            }
            End::Stop => self.send(Message::text(r#"{"type":"stop"}"#)),
            End::Wait => {}
        }
        while self.read()? {}
        Ok(())
    }

    fn shown(&self) -> String {
        let all = Value::Array(self.seen.clone()).to_string();
        format!("{all}, close code {:?}", self.code)
    }

    fn check(
        &self,
        messages: &[BTreeMap<String, serde_yaml::Value>],
        code: Option<u16>,
    ) -> Result<(), Fail> {
        let mut rest = self.seen.iter();
        for want in messages {
            if !rest.any(|m| field_problems(m, want).is_empty()) {
                return Err(product(
                    format!(
                        "a message with {}, after those before it",
                        serde_json::to_string(want).unwrap_or_default()
                    ),
                    self.shown(),
                ));
            }
        }
        if code.is_some() && code != self.code {
            return Err(product(
                format!("close code {}", code.unwrap_or_default()),
                self.shown(),
            ));
        }
        Ok(())
    }
}

/// The upgrade by hand, so that a refusal keeps its status: the answer, and the connection on 101.
async fn open(
    url: String,
    certificate: Option<Vec<u8>>,
    headers: HeaderMap,
) -> Result<(u16, HeaderMap, Option<WebSocketStream<reqwest::Upgraded>>), Fail> {
    let mut client = reqwest::Client::builder()
        .http1_only()
        .connect_timeout(WAIT)
        .redirect(reqwest::redirect::Policy::none());
    if let Some(pem) = certificate {
        let certificate = reqwest::Certificate::from_pem(&pem).map_err(harness)?;
        client = client.tls_certs_only([certificate]);
    }
    let key = generate_key();
    let response = client
        .build()
        .map_err(harness)?
        .get(url)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", &key)
        .headers(headers)
        .send()
        .await
        .map_err(|e| product("an answer from the live route", e.to_string()))?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    if status != 101 {
        return Ok((status, headers, None));
    }
    let accept = headers.get("sec-websocket-accept");
    if accept.map(|v| v.as_bytes()) != Some(derive_accept_key(key.as_bytes()).as_bytes()) {
        return Err(product("a correct Sec-WebSocket-Accept", "another one"));
    }
    let io = response.upgrade().await.map_err(harness)?;
    let socket = WebSocketStream::from_raw_socket(io, Role::Client, None).await;
    Ok((status, headers, Some(socket)))
}

impl Engine {
    pub(super) fn voice_live(&mut self, x: &VoiceLive) -> Result<(), Fail> {
        let token = match x.credential {
            Credential::AppKey => self.ctx.apps.get(&x.as_).map(|a| a.secret.0.clone()),
            Credential::Key => self.key_of(Some(&x.as_))?,
            _ => return Err(scenario("credential `key` or `app-key`", "another one")),
        }
        .ok_or_else(|| scenario(format!("a key for `{}`", x.as_), "none yet"))?;
        let mut headers = HeaderMap::new();
        let mut put = |name: &'static str, value: String| {
            HeaderValue::from_str(&value)
                .map(|v| headers.insert(name, v))
                .map_err(harness)
        };
        match x.sign_in {
            SignIn::Header => put("authorization", format!("Bearer {token}"))?,
            SignIn::Protocol => put(
                "sec-websocket-protocol",
                format!("{PROTOCOL}, vam-auth.{token}"),
            )?,
            SignIn::None => None,
        };
        let path = x.path.as_deref().unwrap_or(PATH);
        let want = format!(
            "GET {path} (WebSocket) as `{}` answers {}",
            x.as_,
            x.status.unwrap_or(101)
        );
        let certificate = match self.api.ca_path() {
            Some(path) => Some(std::fs::read(path).map_err(harness)?),
            None => None,
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(harness)?;
        let url = format!("{}{path}", self.api.base());
        let (status, answer, socket) = runtime.block_on(open(url, certificate, headers))?;
        if status != x.status.unwrap_or(101) {
            return Err(product(want, format!("status {status}")));
        }
        for (name, value) in &answer {
            if String::from_utf8_lossy(value.as_bytes()).contains(&token) {
                return Err(product(
                    "an answer without the sign-in",
                    format!("it is in the header `{name}`"),
                ));
            }
        }
        let Some(socket) = socket else {
            return self.log_lacks(&token);
        };
        let chosen = answer
            .get("sec-websocket-protocol")
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
        let expected = (x.sign_in == SignIn::Protocol).then(|| PROTOCOL.to_string());
        if chosen != expected {
            return Err(product(
                format!("the chosen protocol {expected:?}"),
                format!("{chosen:?}"),
            ));
        }
        let mut live = Live {
            runtime,
            socket,
            seen: Vec::new(),
            code: None,
        };
        if live.read_until("ready")? {
            for _ in 0..x.seconds as usize * SECOND / PIECE {
                live.send(Message::binary(vec![0u8; PIECE]));
            }
            if let Some(extra) = &x.send {
                if let Some(text) = &extra.text {
                    live.send(Message::text(text.clone()));
                }
                if let Some(n) = extra.bytes {
                    live.send(Message::binary(vec![0u8; n]));
                }
            }
            live.end(x.end)?;
        }
        live.check(&x.messages, x.code)?;
        if let Some(text) = &x.lacks {
            if live.shown().contains(text.as_str()) {
                return Err(product(format!("no message with `{text}`"), live.shown()));
            }
        }
        if x.end == End::Hold {
            let name = x
                .name
                .clone()
                .ok_or_else(|| scenario("a `name` for a held connection", "none"))?;
            self.ctx.voice_lives.insert(name, live);
        }
        self.log_lacks(&token)
    }

    pub(super) fn voice_live_end(&mut self, x: &VoiceLiveEnd) -> Result<(), Fail> {
        let mut live = self.ctx.voice_lives.remove(&x.name).ok_or_else(|| {
            scenario(
                format!("a held `voice-live` named `{}`", x.name),
                "none open",
            )
        })?;
        live.end(x.end)?;
        live.check(&x.messages, x.code)
    }

    /// The server's log never holds a sign-in.
    fn log_lacks(&self, token: &str) -> Result<(), Fail> {
        match self.vamd_log_tail(usize::MAX).contains(token) {
            true => Err(product(
                "a server log without the sign-in",
                "it is in the log",
            )),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_parse() {
        let x: VoiceLive = serde_yaml::from_str(
            "{ as: ada, signIn: protocol, seconds: 2, send: { bytes: 3 }, end: hold, name: first, messages: [{ type: ready }] }",
        )
        .unwrap();
        assert_eq!(x.sign_in, SignIn::Protocol);
        assert_eq!(x.end, End::Hold);
        assert_eq!(x.send.unwrap().bytes, Some(3));
        let x: VoiceLive = serde_yaml::from_str("{ as: ada }").unwrap();
        assert_eq!((x.credential, x.end), (Credential::Key, End::Stop));
        assert!(serde_yaml::from_str::<VoiceLive>("{ as: ada, stop: true }").is_err());
        assert!(serde_yaml::from_str::<VoiceLiveEnd>("{ end: stop }").is_err());
    }
}
