//! Test-only steps for the app's server-sent event stream (`GET /v1/stream`, task board TB4):
//! `stream-open` starts reading it in the background as an identity, `stream-expect` waits for
//! frames (or for none), `stream-close` drops the connection (a dropped stream),
//! `stream-text` joins the live answer pieces (`reply.delta`) and checks the text.
//!
//! The connection is a `curl -N` child process: the runner's HTTP client has a whole-request
//! timeout and no read timeout, and a stream has no end. The bearer goes to curl on its stdin
//! (`-K -`), never on its command line. Killing the child is the connection drop. Contract and
//! examples: `e2e/README.md` ("Streams").
//!
//! This module is a child of `engine`, so it reads the engine's private state.

use super::{field_problems, parse_duration, Engine, Fail};
use crate::scenario::Class;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `stream-open: { name, as, lastEventId, after, status }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StreamOpen {
    /// Names the stream for later steps.
    pub name: String,
    /// Alias of the `org` piece whose key is the bearer; the bootstrap key when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// Sent as the `Last-Event-ID` header (`{{remembered}}` words are expanded).
    pub last_event_id: Option<String>,
    /// Sent as `?after=<seq>`.
    pub after: Option<String>,
    /// The status the open must answer (default 200). On 200 the answer must be
    /// `text/event-stream` with `Cache-Control: no-cache`.
    pub status: Option<u16>,
}

/// `stream-expect: { name, event, fields, count, absent, within, remember }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StreamExpect {
    pub name: String,
    /// The SSE `event:` name, bare or with the `vam.v1.` prefix.
    pub event: Option<String>,
    /// Dotted paths over `{ id, event, data }` of a frame (`data` is the parsed JSON):
    /// `data.runId`, `data.payload.version`, `id`. Same matchers as every `fields`.
    pub fields: Option<BTreeMap<String, serde_yaml::Value>>,
    /// Exactly this many matching frames (waits for them, then 1.5 s more for a duplicate).
    pub count: Option<usize>,
    /// No matching frame arrives within `within` (default 3 s).
    pub absent: Option<bool>,
    /// How long to wait (default 30 s; 3 s with `absent`).
    pub within: Option<String>,
    /// Keeps a field of the first matching frame (`field` defaults to `id`) as `{{<as>}}`.
    pub remember: Option<StreamRemember>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamRemember {
    pub field: Option<String>,
    #[serde(rename = "as")]
    pub as_: String,
}

/// `stream-text: { name, run, reply, equals | startsWith | absent, before, minPieces, spread,
/// within }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StreamText {
    pub name: String,
    /// Only the pieces of this run (`{{run:0}}`); every run when omitted.
    pub run: Option<String>,
    /// Which reply: a count from 0 in order of arrival, or `{{var}}` holding a reply number.
    pub reply: Option<ReplyRef>,
    pub equals: Option<String>,
    pub starts_with: Option<String>,
    /// Texts that no reply may contain.
    pub absent: Option<Vec<String>>,
    /// The reply's pieces all arrive before the first frame of this event (with `absent`: the
    /// event is waited for).
    pub before: Option<StreamBefore>,
    /// At least this many pieces (default 1).
    pub min_pieces: Option<usize>,
    /// At least this long between the arrival of the first and the last piece.
    pub spread: Option<String>,
    /// How long to wait (default 30 s).
    pub within: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ReplyRef {
    /// The nth reply seen, from 0.
    Nth(usize),
    /// The reply number itself, written as `{{var}}`.
    Number(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamBefore {
    pub event: String,
    pub fields: Option<BTreeMap<String, serde_yaml::Value>>,
}

/// The pieces of one reply, joined.
#[derive(Debug, Clone)]
struct Reply {
    run: String,
    number: u64,
    text: String,
    /// All its text that ever came, also what a `stream.reset` made the client drop.
    sent: String,
    /// Indexes of its frames on the stream.
    at: Vec<usize>,
}

/// Groups the `reply.delta` frames by run and reply number. Errs on a frame with an `id`, a
/// malformed one, an `at` that is not the UTF-16 length of the reply so far, or a reply number
/// lower than an earlier one of its run. A `stream.reset` starts every reply again.
fn join_replies(frames: &[Frame]) -> Result<Vec<Reply>, String> {
    let mut out: Vec<Reply> = Vec::new();
    let mut last: BTreeMap<String, u64> = BTreeMap::new();
    for (i, f) in frames.iter().enumerate() {
        let event = crate::events::bare(&f.event);
        if event == "stream.reset" {
            for r in &mut out {
                r.text.clear();
                r.sent.push('\n');
                r.at.clear();
            }
        }
        if event != "reply.delta" {
            continue;
        }
        if f.id.is_some() {
            return Err(format!("a reply.delta with an id: {}", f.short()));
        }
        let v = f.as_json();
        let data = &v["data"];
        let (Some(run), Some(number), Some(at), Some(text)) = (
            data["runId"].as_str(),
            data["payload"]["reply"].as_u64(),
            data["payload"]["at"].as_u64(),
            data["payload"]["text"].as_str(),
        ) else {
            return Err(format!("a malformed reply.delta: {}", f.short()));
        };
        if number >= (1u64 << 53) {
            return Err(format!("reply {number} is over 2^53 - 1"));
        }
        let prev = last.entry(run.to_string()).or_insert(number);
        if number < *prev {
            return Err(format!("reply {number} came after reply {prev} of its run"));
        }
        *prev = number;
        let n = match out.iter().position(|r| r.run == run && r.number == number) {
            Some(n) => n,
            None => {
                out.push(Reply {
                    run: run.to_string(),
                    number,
                    text: String::new(),
                    sent: String::new(),
                    at: Vec::new(),
                });
                out.len() - 1
            }
        };
        let r = &mut out[n];
        let so_far = r.text.encode_utf16().count() as u64;
        if at != so_far {
            return Err(format!(
                "reply {number}: a piece says at {at}, the text so far is {so_far} UTF-16 units: {}",
                f.short()
            ));
        }
        r.text.push_str(text);
        r.sent.push_str(text);
        r.at.push(i);
    }
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Pass,
    /// Not yet: what is missing.
    Wait(String),
    Fail(String),
}

/// Judges the frames so far. `run`, `reply` and the `before` fields are already expanded;
/// `arrived[i]` is when `frames[i]` came.
fn judge(x: &StreamText, frames: &[Frame], arrived: &[Instant]) -> Verdict {
    let replies = match join_replies(frames) {
        Ok(r) => r,
        Err(e) => return Verdict::Fail(e),
    };
    let mine: Vec<&Reply> = replies
        .iter()
        .filter(|r| x.run.as_ref().is_none_or(|run| *run == r.run))
        .collect();
    let chosen: Option<Vec<&Reply>> = x.reply.as_ref().map(|want| match want {
        ReplyRef::Nth(n) => mine.get(*n).copied().into_iter().collect(),
        ReplyRef::Number(s) => mine
            .iter()
            .copied()
            .filter(|r| r.number.to_string() == *s)
            .collect(),
    });
    let chosen = chosen.unwrap_or_else(|| mine.clone());
    let boundary = x.before.as_ref().map(|b| {
        matching(frames, Some(&b.event), b.fields.as_ref())
            .first()
            .and_then(|hit| frames.iter().position(|f| std::ptr::eq(f, *hit)))
    });
    let reached = matches!(boundary, Some(Some(_)));
    let event = x.before.as_ref().map(|b| b.event.as_str()).unwrap_or("");
    // Once the event a reply must precede is here, what is missing cannot come in time.
    let missing = |why: String| {
        if reached {
            Verdict::Fail(format!("{why} before {event}"))
        } else {
            Verdict::Wait(why)
        }
    };
    let pieces: usize = chosen.iter().map(|r| r.at.len()).sum();
    let need = x.min_pieces.unwrap_or(1).max(1);
    if let Some(needles) = &x.absent {
        for r in &replies {
            if x.run.as_ref().is_some_and(|run| *run != r.run) {
                continue;
            }
            if let Some(n) = needles.iter().find(|n| r.sent.contains(n.as_str())) {
                return Verdict::Fail(format!("reply {} holds `{n}`: {:?}", r.number, r.sent));
            }
        }
        if boundary == Some(None) {
            return Verdict::Wait(format!("no {event} yet"));
        }
        return if pieces < need {
            missing(format!("{pieces} piece(s), want {need}"))
        } else {
            Verdict::Pass
        };
    }
    let Some(r) = chosen.first() else {
        return missing(format!("no such reply ({} seen)", mine.len()));
    };
    let (want, whole) = match (&x.equals, &x.starts_with) {
        (Some(w), _) => (w.as_str(), true),
        (None, Some(w)) => (w.as_str(), false),
        (None, None) => return Verdict::Fail("no equals, startsWith or absent".into()),
    };
    let fits = if whole {
        want.starts_with(&r.text)
    } else {
        want.starts_with(&r.text) || r.text.starts_with(want)
    };
    if !fits {
        return Verdict::Fail(format!("the reply reads {:?}", r.text));
    }
    if let Some(Some(b)) = boundary {
        if r.at.iter().any(|i| *i > b) {
            return Verdict::Fail(format!("a piece of the reply came after {event}"));
        }
    }
    let done = if whole {
        r.text == want
    } else {
        r.text.starts_with(want)
    };
    if !done {
        return missing(format!("the reply reads {:?}", r.text));
    }
    if r.at.len() < need {
        return missing(format!("{} piece(s), want {need}", r.at.len()));
    }
    if let Some(spread) = x.spread.as_deref().and_then(parse_duration) {
        let got = match (r.at.first(), r.at.last()) {
            (Some(a), Some(b)) => arrived[*b].saturating_duration_since(arrived[*a]),
            _ => Duration::ZERO,
        };
        if got < spread {
            return missing(format!(
                "the pieces arrived within {got:?}, want at least {spread:?} apart"
            ));
        }
    }
    if boundary == Some(None) {
        return Verdict::Wait(format!("no {event} yet"));
    }
    Verdict::Pass
}

/// `stream-close: { name }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamClose {
    pub name: String,
}

/// One SSE frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub id: Option<String>,
    pub event: String,
    pub data: String,
}

impl Frame {
    /// The frame as JSON for `fields` matching: `{ id, event, data }`, `data` parsed when it is JSON.
    pub fn as_json(&self) -> Value {
        let data =
            serde_json::from_str::<Value>(&self.data).unwrap_or(Value::String(self.data.clone()));
        json!({ "id": self.id, "event": self.event, "data": data })
    }

    fn short(&self) -> String {
        let mut d = self.data.clone();
        if d.len() > 100 {
            let cut = (0..=100)
                .rev()
                .find(|i| d.is_char_boundary(*i))
                .unwrap_or(0);
            d.truncate(cut);
            d.push_str("...");
        }
        format!("#{} {} {d}", self.id.as_deref().unwrap_or("-"), self.event)
    }
}

/// Builds frames from the lines of an SSE body (`id:`, `event:`, `data:`, `:` comments, blank
/// line to end a frame).
#[derive(Debug, Default)]
pub struct Parser {
    id: Option<String>,
    event: Option<String>,
    data: Vec<String>,
    seen: bool,
    /// Comment lines (heartbeats) seen so far.
    pub comments: usize,
}

impl Parser {
    pub fn line(&mut self, line: &str) -> Option<Frame> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if !self.seen {
                return None;
            }
            self.seen = false;
            let f = Frame {
                id: self.id.take(),
                event: self.event.take().unwrap_or_else(|| "message".into()),
                data: std::mem::take(&mut self.data).join("\n"),
            };
            return Some(f);
        }
        if line.starts_with(':') {
            self.comments += 1;
            return None;
        }
        let (k, v) = line.split_once(':').unwrap_or((line, ""));
        let v = v.strip_prefix(' ').unwrap_or(v);
        match k {
            "id" => self.id = Some(v.to_string()),
            "event" => self.event = Some(v.to_string()),
            "data" => self.data.push(v.to_string()),
            _ => return None,
        }
        self.seen = true;
        None
    }
}

/// The matching frames among `frames`: the event name (bare compare) and every field.
pub fn matching<'a>(
    frames: &'a [Frame],
    event: Option<&str>,
    fields: Option<&BTreeMap<String, serde_yaml::Value>>,
) -> Vec<&'a Frame> {
    frames
        .iter()
        .filter(|f| {
            event.is_none_or(|e| crate::events::bare(e) == crate::events::bare(&f.event))
                && fields.is_none_or(|w| field_problems(&f.as_json(), w).is_empty())
        })
        .collect()
}

#[derive(Debug, Default)]
struct Shared {
    /// The status line and headers (names lower-cased) once the answer's head is read.
    head: Option<(u16, Vec<(String, String)>)>,
    frames: Vec<Frame>,
    /// When each of `frames` arrived.
    arrived: Vec<Instant>,
    /// The connection ended (the server closed it, or the child was killed).
    ended: bool,
    comments: usize,
}

/// A running `stream-open`. Dropping it kills the connection.
pub(super) struct Handle {
    child: Child,
    shared: Arc<Mutex<Shared>>,
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Handle")
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn product(expected: impl Into<String>, observed: impl Into<String>) -> Fail {
    Fail::new(Class::Product, expected, observed)
}

fn scenario(expected: impl Into<String>, observed: impl Into<String>) -> Fail {
    Fail::new(Class::Scenario, expected, observed)
}

impl Engine {
    pub(super) fn stream_open(&mut self, x: &StreamOpen) -> Result<(), Fail> {
        if self.ctx.streams.contains_key(&x.name) {
            return Err(scenario(
                format!("a stream name not used yet (`{}`)", x.name),
                "already open",
            ));
        }
        let bearer = match &x.as_ {
            None => self.api.key().to_string(),
            Some(a) => self
                .key_of(Some(a))?
                .ok_or_else(|| scenario(format!("an API key for `{a}`"), "none yet"))?,
        };
        let mut path = "/v1/stream".to_string();
        if let Some(a) = &x.after {
            let a = self.expand_draft_urns(a, true)?;
            path = format!("{path}?after={a}");
        }
        let url = format!("{}{path}", self.api.base());
        let mut cfg = String::new();
        cfg.push_str(&format!("url = \"{url}\"\n"));
        cfg.push_str(&format!("header = \"Authorization: Bearer {bearer}\"\n"));
        cfg.push_str("header = \"Accept: text/event-stream\"\n");
        if let Some(id) = &x.last_event_id {
            let id = self.expand_draft_urns(id, false)?;
            cfg.push_str(&format!("header = \"Last-Event-ID: {id}\"\n"));
        }
        let mut cmd = Command::new("curl");
        cmd.args(["-sS", "-N", "-i", "--max-time", "170", "-K", "-"]);
        if let Some(ca) = self.api.ca_path() {
            cmd.arg("--cacert").arg(ca);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                Fail::new(
                    Class::Harness,
                    "`curl` on PATH for stream steps",
                    e.to_string(),
                )
            })?;
        child
            .stdin
            .take()
            .ok_or_else(|| Fail::new(Class::Harness, "curl stdin", "none"))?
            .write_all(cfg.as_bytes())
            .map_err(|e| Fail::new(Class::Harness, "write curl config", e.to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Fail::new(Class::Harness, "curl stdout", "none"))?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let sh = shared.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut head_status = 0u16;
            let mut headers: Vec<(String, String)> = Vec::new();
            let mut line = String::new();
            // The head: status line, headers, blank line (a `100` or other interim head is skipped).
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        sh.lock().unwrap().ended = true;
                        return;
                    }
                    Ok(_) => {}
                }
                let t = line.trim_end_matches(['\r', '\n']);
                if t.is_empty() {
                    if head_status >= 200 {
                        break;
                    }
                    headers.clear();
                } else if t.starts_with("HTTP/") {
                    head_status = t
                        .split_whitespace()
                        .nth(1)
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                } else if let Some((k, v)) = t.split_once(':') {
                    headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                }
            }
            sh.lock().unwrap().head = Some((head_status, headers));
            let mut parser = Parser::default();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let frame = parser.line(&line);
                let mut g = sh.lock().unwrap();
                g.comments = parser.comments;
                if let Some(f) = frame {
                    g.frames.push(f);
                    g.arrived.push(Instant::now());
                }
            }
            sh.lock().unwrap().ended = true;
        });
        let handle = Handle { child, shared };
        let want_status = x.status.unwrap_or(200);
        let want = format!(
            "GET /v1/stream as `{}` answers {want_status}",
            x.as_.as_deref().unwrap_or("the bootstrap key")
        );
        let start = Instant::now();
        let head = loop {
            if let Some(h) = handle.shared.lock().unwrap().head.clone() {
                break h;
            }
            if handle.shared.lock().unwrap().ended {
                return Err(product(want, "the connection ended with no answer"));
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err(product(want, "no answer within 10s"));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        if head.0 != want_status {
            return Err(product(want, format!("status {}", head.0)));
        }
        if want_status == 200 {
            let h = |n: &str| {
                head.1
                    .iter()
                    .find(|(k, _)| k == n)
                    .map(|(_, v)| v.to_ascii_lowercase())
                    .unwrap_or_default()
            };
            if !h("content-type").contains("text/event-stream") {
                return Err(product(
                    format!("{want} as text/event-stream"),
                    format!("content-type `{}`", h("content-type")),
                ));
            }
            if !h("cache-control").contains("no-cache") {
                return Err(product(
                    format!("{want} with Cache-Control: no-cache"),
                    format!("cache-control `{}`", h("cache-control")),
                ));
            }
        }
        self.ctx.streams.insert(x.name.clone(), handle);
        Ok(())
    }

    pub(super) fn stream_expect(&mut self, x: &StreamExpect) -> Result<(), Fail> {
        let ids: Vec<String> = self.ctx.runs.iter().map(|r| r.run_id.clone()).collect();
        let words = self.piece_words();
        let mut fields = x.fields.clone();
        for v in fields.iter_mut().flat_map(|f| f.values_mut()) {
            super::delegation::expand_run_ids(v, &ids);
            super::delegation::expand_piece_words_in(v, &words);
            self.expand_chat_words_in(v)?;
        }
        let shared = match self.ctx.streams.get(&x.name) {
            Some(h) => h.shared.clone(),
            None => {
                return Err(scenario(
                    format!("a `stream-open` named `{}` before this step", x.name),
                    "none open",
                ))
            }
        };
        let absent = x.absent.unwrap_or(false);
        let within = match x.within.as_deref() {
            Some(t) => {
                parse_duration(t).ok_or_else(|| scenario("`within` like `30s`", t.to_string()))?
            }
            None if absent => Duration::from_secs(3),
            None => Duration::from_secs(30),
        };
        let what = format!(
            "stream `{}`: {} {}{}",
            x.name,
            if absent { "no frame" } else { "a frame" },
            x.event.as_deref().unwrap_or("of any event"),
            fields
                .as_ref()
                .map(|f| format!(" with {}", serde_json::to_string(f).unwrap_or_default()))
                .unwrap_or_default()
        );
        let seen = |frames: &[Frame]| {
            let tail: Vec<String> = frames.iter().rev().take(8).map(Frame::short).collect();
            if tail.is_empty() {
                "no frames".to_string()
            } else {
                format!(
                    "{} frame(s), latest first: {}",
                    frames.len(),
                    tail.join(" | ")
                )
            }
        };
        let start = Instant::now();
        let need = x.count.unwrap_or(1);
        loop {
            let (frames, ended) = {
                let g = shared.lock().unwrap();
                (g.frames.clone(), g.ended)
            };
            let hits = matching(&frames, x.event.as_deref(), fields.as_ref());
            if absent {
                if !hits.is_empty() {
                    return Err(product(what, seen(&frames)));
                }
                if start.elapsed() >= within {
                    return Ok(());
                }
            } else if hits.len() >= need {
                if x.count.is_some() {
                    std::thread::sleep(Duration::from_millis(1500));
                    let frames = shared.lock().unwrap().frames.clone();
                    let n = matching(&frames, x.event.as_deref(), fields.as_ref()).len();
                    if n != need {
                        return Err(product(
                            format!("{what}, exactly {need}"),
                            format!("{n} matched; {}", seen(&frames)),
                        ));
                    }
                }
                if let Some(r) = &x.remember {
                    let frames = shared.lock().unwrap().frames.clone();
                    let first = matching(&frames, x.event.as_deref(), fields.as_ref())
                        .first()
                        .map(|f| f.as_json())
                        .unwrap_or(Value::Null);
                    let path = r.field.as_deref().unwrap_or("id");
                    let v = super::get_path(&first, path).and_then(|v| match v {
                        Value::String(s) => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    });
                    match v {
                        Some(v) => {
                            self.ctx.cli_vars.insert(r.as_.clone(), v);
                        }
                        None => {
                            return Err(product(
                                format!("{what} with a `{path}` to remember"),
                                seen(&frames),
                            ))
                        }
                    }
                }
                return Ok(());
            } else if ended {
                return Err(product(
                    what,
                    format!("the stream ended; {}", seen(&frames)),
                ));
            }
            if start.elapsed() >= within {
                return Err(product(
                    what,
                    format!("none within {within:?}; {}", seen(&frames)),
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub(super) fn stream_text(&mut self, x: &StreamText) -> Result<(), Fail> {
        let ids: Vec<String> = self.ctx.runs.iter().map(|r| r.run_id.clone()).collect();
        let words = self.piece_words();
        let expand = |v: &mut serde_yaml::Value| -> Result<(), Fail> {
            super::delegation::expand_run_ids(v, &ids);
            super::delegation::expand_piece_words_in(v, &words);
            self.expand_chat_words_in(v)
        };
        let text = |s: &str| -> Result<String, Fail> {
            let mut v = serde_yaml::Value::String(s.to_string());
            expand(&mut v)?;
            Ok(v.as_str().unwrap_or_default().to_string())
        };
        let mut want = x.clone();
        if let Some(run) = &x.run {
            want.run = Some(text(run)?);
        }
        if let Some(ReplyRef::Number(n)) = &x.reply {
            want.reply = Some(ReplyRef::Number(text(n)?));
        }
        if let Some(fields) = want.before.as_mut().and_then(|b| b.fields.as_mut()) {
            for v in fields.values_mut() {
                expand(v)?;
            }
        }
        let shared = match self.ctx.streams.get(&x.name) {
            Some(h) => h.shared.clone(),
            None => {
                return Err(scenario(
                    format!("a `stream-open` named `{}` before this step", x.name),
                    "none open",
                ))
            }
        };
        let within = match x.within.as_deref() {
            Some(t) => {
                parse_duration(t).ok_or_else(|| scenario("`within` like `30s`", t.to_string()))?
            }
            None => Duration::from_secs(30),
        };
        let what = format!(
            "stream `{}`: live text of reply {:?} {}",
            x.name,
            want.reply,
            match (&x.equals, &x.starts_with, &x.absent) {
                (Some(t), _, _) => format!("equals {t:?}"),
                (_, Some(t), _) => format!("starts with {t:?}"),
                (_, _, a) => format!("never holds {a:?}"),
            }
        );
        let now = || {
            let g = shared.lock().unwrap();
            (judge(&want, &g.frames, &g.arrived), g.frames.len(), g.ended)
        };
        let start = Instant::now();
        loop {
            let (verdict, frames, ended) = now();
            match verdict {
                Verdict::Pass => {
                    // Text that must not come, or not grow, gets time to show up.
                    if x.absent.is_some() || (x.equals.is_some() && x.before.is_none()) {
                        std::thread::sleep(Duration::from_millis(1500));
                        match now().0 {
                            Verdict::Pass => {}
                            Verdict::Wait(w) | Verdict::Fail(w) => return Err(product(what, w)),
                        }
                    }
                    return Ok(());
                }
                Verdict::Fail(why) => return Err(product(what, why)),
                Verdict::Wait(why) if ended => {
                    return Err(product(what, format!("the stream ended; {why}")))
                }
                Verdict::Wait(why) if start.elapsed() >= within => {
                    return Err(product(
                        what,
                        format!("{why}, after {within:?}; {frames} frame(s)"),
                    ))
                }
                Verdict::Wait(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }

    pub(super) fn stream_close(&mut self, x: &StreamClose) -> Result<(), Fail> {
        match self.ctx.streams.remove(&x.name) {
            Some(h) => {
                drop(h);
                Ok(())
            }
            None => Err(scenario(
                format!("a `stream-open` named `{}` before this step", x.name),
                "none open",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(text: &str) -> Vec<Frame> {
        let mut p = Parser::default();
        text.lines().filter_map(|l| p.line(l)).collect()
    }

    #[test]
    fn parser_reads_id_event_data_and_skips_comments() {
        let f = frames(": hi\nid: 12\nevent: vam.v1.plan.snapshot\ndata: {\"runId\":\"r1\",\"payload\":{\"version\":2}}\n\nevent: stream.reset\ndata: {\"latest\":9}\n\n");
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].id.as_deref(), Some("12"));
        assert_eq!(f[0].event, "vam.v1.plan.snapshot");
        assert_eq!(f[1].id, None);
        assert_eq!(f[1].as_json()["data"]["latest"], 9);
    }

    #[test]
    fn parser_joins_data_lines_and_counts_comments() {
        let mut p = Parser::default();
        for l in [": beat", "data: a", "data: b", ""] {
            if let Some(f) = p.line(l) {
                assert_eq!(f.data, "a\nb");
                assert_eq!(f.event, "message");
            }
        }
        assert_eq!(p.comments, 1);
    }

    #[test]
    fn matching_compares_bare_names_and_fields() {
        let f = frames("id: 1\nevent: vam.v1.plan.snapshot\ndata: {\"runId\":\"r1\",\"payload\":{\"version\":1}}\n\nid: 2\nevent: vam.v1.plan.snapshot\ndata: {\"runId\":\"r2\",\"payload\":{\"version\":1}}\n\n");
        let want: BTreeMap<String, serde_yaml::Value> =
            serde_yaml::from_str("{ data.runId: r2, data.payload.version: 1 }").unwrap();
        let hits = matching(&f, Some("plan.snapshot"), Some(&want));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id.as_deref(), Some("2"));
        assert!(matching(&f, Some("plan.step"), None).is_empty());
    }

    fn delta(run: &str, reply: u64, at: u64, text: &str) -> Frame {
        Frame {
            id: None,
            event: "reply.delta".into(),
            data: json!({ "runId": run, "payload": { "reply": reply, "at": at, "text": text } })
                .to_string(),
        }
    }

    fn ended(run: &str) -> Frame {
        Frame {
            id: Some("9".into()),
            event: "vam.v1.run.completed".into(),
            data: json!({ "runId": run, "payload": {} }).to_string(),
        }
    }

    fn text_step(yaml: &str) -> StreamText {
        serde_yaml::from_str(yaml).unwrap()
    }

    /// One second apart.
    fn verdict(yaml: &str, frames: &[Frame]) -> Verdict {
        let t = Instant::now();
        let at: Vec<Instant> = (0..frames.len() as u64)
            .map(|i| t + Duration::from_secs(i))
            .collect();
        judge(&text_step(yaml), frames, &at)
    }

    #[test]
    fn replies_join_by_run_and_number_with_utf16_offsets() {
        let f = [
            delta("a", 5, 0, "é😀"),
            delta("b", 1, 0, "other"),
            delta("a", 5, 3, "x"),
            delta("a", 6, 0, "next"),
        ];
        let r = join_replies(&f).unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].text, "é😀x");
        assert_eq!(r[0].at, vec![0, 2]);
        let second = "{ name: s, run: a, reply: 1, equals: next }";
        assert_eq!(verdict(second, &f), Verdict::Pass);
        let numbered = "{ name: s, run: a, reply: \"6\", equals: next }";
        assert_eq!(verdict(numbered, &f), Verdict::Pass);
    }

    #[test]
    fn replies_refuse_an_id_a_wrong_offset_and_a_lower_number() {
        let mut with_id = delta("a", 1, 0, "x");
        with_id.id = Some("3".into());
        assert!(join_replies(&[with_id]).unwrap_err().contains("with an id"));
        for bad in [
            // Bytes, not UTF-16 units.
            vec![delta("a", 1, 0, "é"), delta("a", 1, 2, "x")],
            vec![delta("a", 1, 1, "x")],
        ] {
            assert!(join_replies(&bad).unwrap_err().contains("UTF-16"));
        }
        let lower = [delta("a", 2, 0, "x"), delta("a", 1, 0, "y")];
        assert!(join_replies(&lower).unwrap_err().contains("came after"));
        let reset = [
            delta("a", 2, 0, "ab"),
            Frame {
                id: Some("1".into()),
                event: "stream.reset".into(),
                data: "{}".into(),
            },
            delta("a", 2, 0, "abc"),
        ];
        assert_eq!(join_replies(&reset).unwrap()[0].text, "abc");
        // What came before the reset was still on the wire.
        let leaked = [
            delta("a", 1, 0, "secret-marker"),
            reset[1].clone(),
            delta("a", 2, 0, "ok"),
        ];
        assert!(matches!(
            verdict("{ name: s, absent: [secret-marker] }", &leaked),
            Verdict::Fail(_)
        ));
        // A long frame cut inside a character is reported, not a panic.
        let long = delta("a", 1, 7, &"é😀".repeat(60));
        assert!(join_replies(&[long]).unwrap_err().contains("UTF-16"));
    }

    #[test]
    fn text_must_be_complete_in_pieces_over_time_before_the_event() {
        let step = "{ name: s, run: a, reply: 0, equals: abc, minPieces: 2, spread: 1s, \
                     before: { event: run.completed, fields: { data.runId: a } } }";
        let (ab, c) = (delta("a", 1, 0, "ab"), delta("a", 1, 2, "c"));
        let good = [ab.clone(), c.clone(), ended("a")];
        assert_eq!(verdict(step, &good), Verdict::Pass);
        assert!(matches!(verdict(step, &good[..2]), Verdict::Wait(_)));
        for bad in [
            // Nothing at all, all at once, late, other text.
            vec![ended("a")],
            vec![delta("a", 1, 0, "abc"), ended("a")],
            vec![ab.clone(), ended("a"), c.clone()],
            vec![delta("a", 1, 0, "zz")],
        ] {
            assert!(matches!(verdict(step, &bad), Verdict::Fail(_)), "{bad:?}");
        }
        // Two pieces that arrive together are not live.
        let t = Instant::now();
        assert!(matches!(
            judge(&text_step(step), &good, &[t, t, t]),
            Verdict::Fail(_)
        ));
    }

    #[test]
    fn starts_with_and_absent() {
        let f = [delta("a", 1, 0, "hello "), delta("b", 2, 0, "helper")];
        let starts = "{ name: s, run: a, reply: 0, startsWith: hel }";
        assert_eq!(verdict(starts, &f), Verdict::Pass);
        let not = "{ name: s, run: a, reply: 0, startsWith: help }";
        assert!(matches!(verdict(not, &f), Verdict::Fail(_)));
        let absent = "{ name: s, absent: [helper] }";
        assert!(matches!(verdict(absent, &f), Verdict::Fail(_)));
        assert_eq!(verdict(absent, &f[..1]), Verdict::Pass);
        // No live text at all proves nothing.
        assert!(matches!(verdict(absent, &[]), Verdict::Wait(_)));
        let after = "{ name: s, absent: [zz], before: { event: run.completed } }";
        assert!(matches!(verdict(after, &f), Verdict::Wait(_)));
        assert!(matches!(verdict(after, &[ended("a")]), Verdict::Fail(_)));
    }

    #[test]
    fn steps_parse() {
        let o: StreamOpen =
            serde_yaml::from_str("{ name: s, as: bob, lastEventId: \"{{seen}}\" }").unwrap();
        assert_eq!(o.name, "s");
        let e: StreamExpect = serde_yaml::from_str(
            "{ name: s, event: run.completed, count: 1, remember: { as: seen } }",
        )
        .unwrap();
        assert_eq!(e.count, Some(1));
        assert!(serde_yaml::from_str::<StreamClose>("{ name: s, x: 1 }").is_err());
    }
}
