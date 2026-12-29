//! A fake [`Embedder`] for unit tests (MEB-R18): it can answer like the mock, fail, stall (time
//! out), return the wrong count or dimensions, or leak the key into its error so the tests can
//! check the redaction. It records every request it was sent.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use super::{EmbedFail, Embedded, Embedder, EmbeddingConfig, MockEmbedder, Reason};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Ok,
    Fail,
    Stall,
    WrongCount,
    WrongDims,
    /// Fails with an error text that holds the key.
    LeakKey,
}

pub(crate) struct Fake {
    mock: MockEmbedder,
    pub mode: Mutex<Mode>,
    /// Every request's texts, in order.
    pub requests: Mutex<Vec<Vec<String>>>,
    /// Every request's time limit, in order.
    pub limits: Mutex<Vec<Duration>>,
    /// The tokens each answer reports.
    pub tokens: Mutex<Option<u64>>,
}

impl Fake {
    pub fn new(dims: usize) -> Self {
        Self {
            mock: MockEmbedder::new(dims),
            mode: Mutex::new(Mode::Ok),
            requests: Mutex::new(Vec::new()),
            limits: Mutex::new(Vec::new()),
            tokens: Mutex::new(None),
        }
    }

    pub fn set(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Embedder for Fake {
    fn embed(
        &self,
        key: Option<&str>,
        texts: &[String],
        limit: Duration,
    ) -> Result<Embedded, EmbedFail> {
        self.requests.lock().unwrap().push(texts.to_vec());
        self.limits.lock().unwrap().push(limit);
        let mode = *self.mode.lock().unwrap();
        match mode {
            Mode::Fail => Err(EmbedFail::new(
                Reason::Failed,
                true,
                key,
                "provider said no",
            )),
            Mode::Stall => Err(EmbedFail::new(Reason::Timeout, true, key, "timed out")),
            Mode::LeakKey => Err(EmbedFail::new(
                Reason::Failed,
                true,
                key,
                &format!("401 for Bearer {}", key.unwrap_or("")),
            )),
            Mode::Ok | Mode::WrongCount | Mode::WrongDims => {
                let mut done = self.mock.embed(key, texts, limit)?;
                if let Some(t) = *self.tokens.lock().unwrap() {
                    done.tokens = t;
                }
                match mode {
                    Mode::WrongCount => {
                        done.vectors.pop();
                    }
                    Mode::WrongDims => {
                        for v in &mut done.vectors {
                            v.push(0.5);
                        }
                    }
                    _ => {}
                }
                Ok(done)
            }
        }
    }
}

/// A `mock` provider config of `dims` dimensions for record `mock-embed`.
pub(crate) fn config(dims: u32) -> EmbeddingConfig {
    EmbeddingConfig::from_flags(
        Some("mock-embed"),
        Some("mock-embed"),
        Some("mock"),
        Some(dims),
    )
    .unwrap()
    .unwrap()
}

/// What a stub provider saw.
#[derive(Debug, Default, Clone)]
pub(crate) struct Seen {
    pub request_line: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

/// A local TCP provider: answers one request with `status` and `body` (or never, when `body` is
/// `None`), and reports what it saw. No network beyond loopback.
pub(crate) fn stub(status: u16, body: Option<String>) -> (String, thread::JoinHandle<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/embeddings", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let (head_end, content_length) = loop {
            let n = sock.read(&mut chunk).unwrap();
            buf.extend_from_slice(&chunk[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                let len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .map(|v| v.trim().parse::<usize>().unwrap())
                    .unwrap_or(0);
                break (i + 4, len);
            }
            assert!(n > 0, "closed before headers");
        };
        while buf.len() < head_end + content_length {
            let n = sock.read(&mut chunk).unwrap();
            assert!(n > 0, "closed before body");
            buf.extend_from_slice(&chunk[..n]);
        }
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let mut lines = head.lines();
        let request_line = lines.next().unwrap_or_default().to_string();
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
            .collect();
        let body_json = serde_json::from_slice(&buf[head_end..head_end + content_length])
            .unwrap_or(Value::Null);
        if let Some(body) = body {
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(reply.as_bytes());
        } else {
            // Never answer: hold the connection until the client gives up.
            let mut sink = [0u8; 64];
            let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = sock.read(&mut sink);
        }
        Seen {
            request_line,
            headers,
            body: body_json,
        }
    });
    (url, handle)
}
