//! A blocking HTTP client for vamd: Bearer key, `Idempotency-Key` on writes, JSON bodies.

use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

/// A reply from vamd, success or not.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// A reply read as raw bytes with its headers (names lower-cased), for routes that answer binary.
#[derive(Debug, Clone)]
pub struct RawReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub bytes: Vec<u8>,
}

/// The transport failed (connection refused, timeout): vamd is not there.
#[derive(Debug, Clone)]
pub struct ConnError(pub String);

pub struct Api {
    base: String,
    key: String,
    tag: String,
    http: RefCell<reqwest::blocking::Client>,
    /// The node's certificate to trust, read the first time it exists (vamd writes it on its
    /// first start, after this client is built).
    ca_path: Option<PathBuf>,
    ca_loaded: Cell<bool>,
    n: Cell<u64>,
}

fn base_builder() -> reqwest::blocking::ClientBuilder {
    // A workspace build turns on reqwest's `gzip`, which would ask for it by itself and hide the
    // header of a packed answer. `call_raw` unpacks one that a step asked for.
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .no_gzip()
}

impl Api {
    pub fn new(base: &str, key: &str, tag: &str) -> Api {
        Api::with_ca_path(base, key, tag, None)
    }

    /// A client for an `https://` node that trusts only the certificate in `ca_path`.
    /// Until that file exists every call fails as a transport error ("no node certificate yet"),
    /// so a health wait simply keeps polling.
    pub fn with_ca_path(base: &str, key: &str, tag: &str, ca_path: Option<PathBuf>) -> Api {
        Api {
            base: base.trim_end_matches('/').to_string(),
            key: key.to_string(),
            tag: tag.to_string(),
            http: RefCell::new(base_builder().build().expect("http client")),
            ca_path,
            ca_loaded: Cell::new(false),
            n: Cell::new(0),
        }
    }

    /// The HTTP client, rebuilt once with the node's certificate when that file first exists.
    fn client(&self) -> Result<reqwest::blocking::Client, ConnError> {
        if let Some(path) = &self.ca_path {
            if !self.ca_loaded.get() {
                let pem = std::fs::read(path).map_err(|e| {
                    ConnError(format!(
                        "no node certificate at {} yet: {e}",
                        path.display()
                    ))
                })?;
                // reqwest accepts any bytes here and only trusts nothing later: check first.
                if !String::from_utf8_lossy(&pem).contains("-----BEGIN CERTIFICATE-----") {
                    return Err(ConnError(format!(
                        "unreadable node certificate {}: no PEM certificate in it",
                        path.display()
                    )));
                }
                let cert = reqwest::Certificate::from_pem(&pem).map_err(|e| {
                    ConnError(format!(
                        "unreadable node certificate {}: {e}",
                        path.display()
                    ))
                })?;
                let client = base_builder()
                    .tls_certs_only([cert])
                    .build()
                    .map_err(|e| ConnError(format!("http client: {e}")))?;
                *self.http.borrow_mut() = client;
                self.ca_loaded.set(true);
            }
        }
        Ok(self.http.borrow().clone())
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// The bootstrap key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The node certificate to trust, when the node serves https.
    pub fn ca_path(&self) -> Option<&std::path::Path> {
        self.ca_path.as_deref()
    }

    /// A fresh `Idempotency-Key` value.
    pub fn fresh_key(&self) -> String {
        self.idem()
    }

    fn idem(&self) -> String {
        self.n.set(self.n.get() + 1);
        format!("e2e-{}-{}", self.tag, self.n.get())
    }

    fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        key: Option<&str>,
    ) -> Result<Reply, ConnError> {
        self.send_with(method, path, body, key, None)
    }

    fn send_with(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        key: Option<&str>,
        surface: Option<&str>,
    ) -> Result<Reply, ConnError> {
        let mut rb = self
            .client()?
            .request(method.clone(), format!("{}{path}", self.base))
            .header(
                "Authorization",
                format!("Bearer {}", key.unwrap_or(&self.key)),
            );
        if method != reqwest::Method::GET {
            rb = rb.header("Idempotency-Key", self.idem());
        }
        if let Some(s) = surface {
            rb = rb.header("X-Vam-Surface", s);
        }
        if let Some(b) = body {
            rb = rb.json(b);
        }
        let resp = rb.send().map_err(|e| ConnError(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp.text().map_err(|e| ConnError(e.to_string()))?;
        Ok(Reply { status, body })
    }

    /// One request with a caller-chosen credential. `bearer: None` sends no `Authorization`
    /// header at all (the login route); `idempotency` adds a fresh `Idempotency-Key` header.
    pub fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        bearer: Option<&str>,
        idempotency: bool,
    ) -> Result<Reply, ConnError> {
        let key = idempotency.then(|| self.idem());
        self.call_keyed(method, path, body, bearer, key.as_deref())
    }

    /// Like `call`, with the `Idempotency-Key` header given: `Some(key)` sends exactly that value
    /// (a retry under the same key), `None` sends none.
    pub fn call_keyed(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        bearer: Option<&str>,
        idempotency_key: Option<&str>,
    ) -> Result<Reply, ConnError> {
        self.call_within(method, path, body, bearer, idempotency_key, None)
    }

    /// Like `call_keyed`, waiting up to `timeout` for the answer when given.
    pub fn call_within(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        bearer: Option<&str>,
        idempotency_key: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<Reply, ConnError> {
        let mut rb = self
            .client()?
            .request(method, format!("{}{path}", self.base));
        if let Some(b) = bearer {
            rb = rb.header("Authorization", format!("Bearer {b}"));
        }
        if let Some(k) = idempotency_key {
            rb = rb.header("Idempotency-Key", k);
        }
        if let Some(b) = body {
            rb = rb.json(b);
        }
        if let Some(t) = timeout {
            rb = rb.timeout(t);
        }
        let resp = rb.send().map_err(|e| ConnError(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp.text().map_err(|e| ConnError(e.to_string()))?;
        Ok(Reply { status, body })
    }

    /// One request with a raw body (`Content-Type` as given) and the answer as bytes with headers.
    #[allow(clippy::too_many_arguments)]
    pub fn call_raw(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Vec<u8>>,
        content_type: Option<&str>,
        bearer: Option<&str>,
        idempotency_key: Option<&str>,
        extra_headers: &[(String, String)],
    ) -> Result<RawReply, ConnError> {
        let mut rb = self
            .client()?
            .request(method, format!("{}{path}", self.base));
        if let Some(b) = bearer {
            rb = rb.header("Authorization", format!("Bearer {b}"));
        }
        if let Some(k) = idempotency_key {
            rb = rb.header("Idempotency-Key", k);
        }
        for (k, v) in extra_headers {
            rb = rb.header(k.as_str(), v.as_str());
        }
        if let Some(c) = content_type {
            rb = rb.header("Content-Type", c);
        }
        if let Some(b) = body {
            rb = rb.body(b);
        }
        let resp = rb.send().map_err(|e| ConnError(e.to_string()))?;
        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_ascii_lowercase(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();
        let mut bytes = resp.bytes().map_err(|e| ConnError(e.to_string()))?.to_vec();
        // Only a step's own `Accept-Encoding` gets a packed answer.
        let packed = |(k, v): &(String, String)| k == "content-encoding" && v == "gzip";
        if headers.iter().any(packed) {
            let mut plain = Vec::new();
            flate2::read::GzDecoder::new(bytes.as_slice())
                .read_to_end(&mut plain)
                .map_err(|e| ConnError(format!("the answer says gzip and is not: {e}")))?;
            bytes = plain;
        }
        Ok(RawReply {
            status,
            headers,
            bytes,
        })
    }

    pub fn get(&self, path: &str) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::GET, path, None, None)
    }
    pub fn put(&self, path: &str, body: &Value) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::PUT, path, Some(body), None)
    }
    pub fn post(&self, path: &str, body: &Value) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::POST, path, Some(body), None)
    }
    pub fn patch(&self, path: &str, body: &Value) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::PATCH, path, Some(body), None)
    }
    pub fn delete(&self, path: &str) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::DELETE, path, None, None)
    }
    /// DELETE with another identity's key (`None`: the bootstrap key).
    pub fn delete_as(&self, key: Option<&str>, path: &str) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::DELETE, path, None, key)
    }
    /// PUT with another identity's key (`None`: the bootstrap key).
    pub fn put_as(&self, key: Option<&str>, path: &str, body: &Value) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::PUT, path, Some(body), key)
    }
    /// GET with another identity's key (`None`: the bootstrap key).
    pub fn get_as(&self, key: Option<&str>, path: &str) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::GET, path, None, key)
    }
    /// POST with another identity's key (`None`: the bootstrap key).
    pub fn post_as(&self, key: Option<&str>, path: &str, body: &Value) -> Result<Reply, ConnError> {
        self.send(reqwest::Method::POST, path, Some(body), key)
    }
    /// POST as another identity from a surface (`X-Vam-Surface: app`).
    pub fn post_as_surface(
        &self,
        key: Option<&str>,
        path: &str,
        body: &Value,
        surface: &str,
    ) -> Result<Reply, ConnError> {
        self.send_with(reqwest::Method::POST, path, Some(body), key, Some(surface))
    }
    /// GET `path` on the same address over plain `http://`, with no `Authorization` header.
    /// A transport failure is returned as the error (the connection was refused or dropped).
    pub fn probe_plain(&self, path: &str) -> Result<Reply, ConnError> {
        let url = match self.base.strip_prefix("https://") {
            Some(rest) => format!("http://{rest}{path}"),
            None => format!("{}{path}", self.base),
        };
        // No redirects: an HTTP to HTTPS redirect must not be followed into an API answer.
        let client = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ConnError(e.to_string()))?;
        let resp = client
            .get(url)
            .timeout(Duration::from_secs(5))
            .send()
            .map_err(|e| ConnError(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp.text().unwrap_or_default();
        Ok(Reply { status, body })
    }
    /// A health probe: true when vamd answers 200.
    pub fn healthy(&self) -> bool {
        let Ok(client) = self.client() else {
            return false;
        };
        client
            .get(format!("{}/v1/health", self.base))
            .timeout(Duration::from_secs(2))
            .send()
            .map(|r| {
                r.status().is_success()
                    && r.text()
                        .map(|t| !t.contains("NOT_SERVING"))
                        .unwrap_or(false)
            })
            .unwrap_or(false)
    }
}

/// One answer of a flood: the status (0 when the transport failed) and the headers a refusal
/// carries.
#[derive(Debug, Clone, Default)]
pub struct Answer {
    pub status: u16,
    pub retry_after: Option<String>,
    pub reason: Option<String>,
    /// The `errorCode` (else `code`) string of a JSON error body; empty when there is none.
    pub error_code: String,
}

fn answer_of(r: &reqwest::blocking::Response) -> Answer {
    let h = |name: &str| {
        r.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
    };
    Answer {
        status: r.status().as_u16(),
        retry_after: h("retry-after"),
        reason: h("x-vam-rate-limited-reason"),
        error_code: String::new(),
    }
}

/// The error code a JSON error body names: `errorCode`, else `code`.
fn error_code_of(body: &[u8]) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("errorCode")
                .or_else(|| v.get("code"))
                .and_then(|c| c.as_str().map(String::from))
        })
        .unwrap_or_default()
}

impl Api {
    /// `count` GETs of `path` with `key` (`None`: the bootstrap key), spread over a few threads
    /// that share the client's keep-alive connections, as fast as vamd answers. Answers come
    /// back in no particular order.
    pub fn flood_get(
        &self,
        key: Option<&str>,
        path: &str,
        count: u32,
    ) -> Result<Vec<Answer>, ConnError> {
        self.flood_send(key, reqwest::Method::GET, path, None, count)
    }

    /// As `flood_get` with any method. A request that is not a GET carries `body` (when given)
    /// and a fresh `Idempotency-Key` of its own, so no two requests replay each other.
    pub fn flood_send(
        &self,
        key: Option<&str>,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        count: u32,
    ) -> Result<Vec<Answer>, ConnError> {
        let client = self.client()?;
        let url = format!("{}{path}", self.base);
        let bearer = format!("Bearer {}", key.unwrap_or(&self.key));
        let workers = count.clamp(1, 8);
        // Keys are drawn here, in order, so every request's key is distinct and the runner's
        // counter stays on one thread.
        let keys: Vec<Option<String>> = (0..count)
            .map(|_| (method != reqwest::Method::GET).then(|| self.idem()))
            .collect();
        let mut keys = keys.into_iter();
        let mut handles = Vec::new();
        for w in 0..workers {
            // The first workers take the remainder.
            let n = count / workers + u32::from(w < count % workers);
            let mine: Vec<Option<String>> = keys.by_ref().take(n as usize).collect();
            let (client, url, bearer) = (client.clone(), url.clone(), bearer.clone());
            let (method, body) = (method.clone(), body.cloned());
            handles.push(std::thread::spawn(move || {
                mine.into_iter()
                    .map(|idem| {
                        let mut rb = client
                            .request(method.clone(), &url)
                            .header("Authorization", &bearer);
                        if let Some(k) = idem {
                            rb = rb.header("Idempotency-Key", k);
                        }
                        if let Some(b) = &body {
                            rb = rb.json(b);
                        }
                        // A write may wait its turn in a queue (a page app's Space), longer
                        // than the 10 s the client allows a plain read.
                        if method != reqwest::Method::GET {
                            rb = rb.timeout(Duration::from_secs(90));
                        }
                        match rb.send() {
                            Ok(r) => {
                                let mut a = answer_of(&r);
                                a.error_code =
                                    r.bytes().map(|b| error_code_of(&b)).unwrap_or_default();
                                a
                            }
                            Err(_) => Answer::default(),
                        }
                    })
                    .collect::<Vec<_>>()
            }));
        }
        let mut all = Vec::new();
        for h in handles {
            all.extend(h.join().unwrap_or_default());
        }
        Ok(all)
    }

    /// One GET with `key`, keeping the refusal headers.
    pub fn get_answer(&self, key: Option<&str>, path: &str) -> Result<Answer, ConnError> {
        let r = self
            .client()?
            .get(format!("{}{path}", self.base))
            .header(
                "Authorization",
                format!("Bearer {}", key.unwrap_or(&self.key)),
            )
            .send()
            .map_err(|e| ConnError(e.to_string()))?;
        Ok(answer_of(&r))
    }

    /// POST `path` as multipart with one file field (`file`) holding `bytes`.
    pub fn post_file(
        &self,
        path: &str,
        file_name: &str,
        bytes: Vec<u8>,
    ) -> Result<Reply, ConnError> {
        self.post_file_as(None, path, file_name, bytes)
    }

    /// As `post_file`, with another identity's key (`None`: the bootstrap key).
    pub fn post_file_as(
        &self,
        key: Option<&str>,
        path: &str,
        file_name: &str,
        bytes: Vec<u8>,
    ) -> Result<Reply, ConnError> {
        let part =
            reqwest::blocking::multipart::Part::bytes(bytes).file_name(file_name.to_string());
        let form = reqwest::blocking::multipart::Form::new().part("file", part);
        let resp = self
            .client()?
            .post(format!("{}{path}", self.base))
            .header(
                "Authorization",
                format!("Bearer {}", key.unwrap_or(&self.key)),
            )
            .header("Idempotency-Key", self.idem())
            .multipart(form)
            .send()
            .map_err(|e| ConnError(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp.text().map_err(|e| ConnError(e.to_string()))?;
        Ok(Reply { status, body })
    }
}

/// Percent-encodes a URN as one path segment (as `vam` does).
pub fn seg(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => c.to_string(),
            _ => format!("%{:02X}", c as u32),
        })
        .collect()
}
