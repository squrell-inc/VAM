//! A pretend S3-type storage on loopback, for the copies of app data (DS6). It lives in the
//! process that starts it, so it outlasts a killed node.
//!
//! It knows what VAM uses: PUT with `Content-MD5`, `If-Match` and `If-None-Match: *`, HEAD, GET,
//! DELETE and `ListObjectsV2` with pages and a delimiter, all with addresses of the form
//! `/<bucket>/<key>`. A hook sees each request first: it may wait, or name a [`Fault`].

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use md5::Digest;

const LIST_ID_HEADER: &str = "x-amz-meta-vam-list";

/// What goes wrong with one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// This status with this code in the body. Nothing happens to the files.
    Answer(u16, String),
    /// A redirect to this address.
    Redirect(String),
    /// The connection ends without an answer. Nothing happens to the files.
    Silence,
    /// The request is done, but its answer says 500.
    DoneButFailed,
    /// The request is done, but the connection ends without an answer.
    DoneButSilent,
    /// The connection ends now, and [`ObjectStorage::late`] does the request later.
    Late,
    /// One byte of the body changes on the way, and the checksum isn't looked at.
    ChangedByte,
}

/// A request as it came in.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    /// Empty for a listing.
    pub key: String,
    pub bucket: String,
    pub query: BTreeMap<String, String>,
    /// Names in lower case.
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// One stored file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub bytes: Vec<u8>,
    pub etag: String,
    pub list_id: Option<String>,
    /// Milliseconds since 1970.
    pub modified: i64,
}

type Hook = Arc<dyn Fn(&Request) -> Option<Fault> + Send + Sync>;

#[derive(Default)]
struct State {
    /// By `<bucket>/<key>`.
    objects: BTreeMap<String, Object>,
    writes: u64,
    log: Vec<Request>,
    late: Vec<Request>,
    hook: Option<Hook>,
    keeps_old_files: bool,
    ignores_conditions: bool,
    page: usize,
}

#[derive(Clone)]
pub struct ObjectStorage {
    /// `http://127.0.0.1:<port>`.
    pub base: String,
    pub port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl std::fmt::Debug for ObjectStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectStorage")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl State {
    fn new() -> Self {
        Self {
            page: 1000,
            ..Self::default()
        }
    }
}

struct Answer {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn error(status: u16, code: &str) -> Self {
        let body = format!(
            "<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>a secret-looking text the \
             storage adds</Message></Error>"
        );
        Self {
            body: body.into_bytes(),
            ..Self::new(status)
        }
    }
}

pub fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl ObjectStorage {
    /// Starts it on a free port. It runs until [`ObjectStorage::stop`] or the process ends.
    pub fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let storage = Self {
            base: format!("http://127.0.0.1:{port}"),
            port,
            state: Arc::new(Mutex::new(State::new())),
            stop: Arc::default(),
        };
        let serving = storage.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if serving.stop.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                let serving = serving.clone();
                std::thread::spawn(move || {
                    let _ = serving.serve(stream);
                });
            }
        });
        Ok(storage)
    }

    /// One that another process runs. Only its address is of use here.
    pub fn elsewhere(port: u16) -> Self {
        Self {
            base: format!("http://127.0.0.1:{port}"),
            port,
            state: Arc::new(Mutex::new(State::new())),
            stop: Arc::default(),
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// As it was when it started: no files, no faults.
    pub fn reset(&self) {
        *self.state() = State::new();
    }

    /// `hook` sees each request before it is done.
    pub fn before(&self, hook: impl Fn(&Request) -> Option<Fault> + Send + Sync + 'static) {
        self.state().hook = Some(Arc::new(hook));
    }

    pub fn no_hook(&self) {
        self.state().hook = None;
    }

    pub fn keep_old_files(&self, keep: bool) {
        self.state().keeps_old_files = keep;
    }

    pub fn ignore_conditions(&self, ignore: bool) {
        self.state().ignores_conditions = ignore;
    }

    /// How many names one page of a listing holds.
    pub fn page_of(&self, names: usize) {
        self.state().page = names.max(1);
    }

    /// All files, by `<bucket>/<key>`.
    pub fn objects(&self) -> BTreeMap<String, Object> {
        self.state().objects.clone()
    }

    /// Lays a file there as another machine would.
    pub fn place(&self, name: &str, bytes: &[u8], list_id: Option<&str>) {
        let mut state = self.state();
        state.store(name, bytes.to_vec(), list_id.map(str::to_string));
    }

    pub fn remove(&self, name: &str) -> Option<Object> {
        self.state().objects.remove(name)
    }

    /// Changes one stored file, its date for example.
    pub fn change(&self, name: &str, change: impl FnOnce(&mut Object)) -> bool {
        self.state().objects.get_mut(name).map(change).is_some()
    }

    pub fn log(&self) -> Vec<Request> {
        self.state().log.clone()
    }

    pub fn clear_log(&self) {
        self.state().log.clear();
    }

    /// Does the requests that were held back, in their order. Says how many changed something.
    pub fn late(&self) -> usize {
        let held = std::mem::take(&mut self.state().late);
        held.iter()
            .filter(|request| self.state().answer(request).status < 300)
            .count()
    }

    fn serve(&self, stream: TcpStream) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(120)))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let Some(mut request) = read_request(&mut reader)? else {
            return Ok(());
        };
        let hook = {
            let mut state = self.state();
            let mut logged = request.clone();
            logged.body = Vec::new();
            state.log.push(logged);
            state.hook.clone()
        };
        let fault = hook.and_then(|hook| hook(&request));
        let answer = match fault {
            None => self.state().answer(&request),
            Some(Fault::Answer(status, code)) => Answer::error(status, &code),
            Some(Fault::Redirect(to)) => {
                let mut answer = Answer::new(307);
                answer.headers.push(("Location", to));
                answer
            }
            Some(Fault::Silence) => return Ok(()),
            Some(Fault::DoneButFailed) => {
                let _ = self.state().answer(&request);
                Answer::error(500, "InternalError")
            }
            Some(Fault::DoneButSilent) => {
                let _ = self.state().answer(&request);
                return Ok(());
            }
            Some(Fault::Late) => {
                self.state().late.push(request);
                return Ok(());
            }
            Some(Fault::ChangedByte) => {
                if let Some(byte) = request.body.last_mut() {
                    *byte ^= 1;
                }
                request.headers.remove("content-md5");
                self.state().answer(&request)
            }
        };
        respond(stream, &request, &answer)
    }
}

impl State {
    fn store(&mut self, name: &str, bytes: Vec<u8>, list_id: Option<String>) -> String {
        self.writes += 1;
        // Not only the content: a file written again has another mark here.
        let mut hash = md5::Md5::new();
        md5::Digest::update(&mut hash, &bytes);
        md5::Digest::update(&mut hash, self.writes.to_be_bytes());
        let etag = format!("\"{}\"", hex(&md5::Digest::finalize(hash)));
        let object = Object {
            bytes,
            etag: etag.clone(),
            list_id,
            modified: now_ms(),
        };
        self.objects.insert(name.to_string(), object);
        etag
    }

    fn answer(&mut self, request: &Request) -> Answer {
        let signed = request.query.get("X-Amz-SignedHeaders");
        let signed = signed.map(String::as_str).unwrap_or_default();
        let must_sign = ["content-md5", "if-match", "if-none-match", LIST_ID_HEADER];
        let unsigned = must_sign.iter().any(|name| {
            request.headers.contains_key(*name) && !signed.split(';').any(|s| s == *name)
        });
        if unsigned || !request.query.contains_key("X-Amz-Signature") {
            return Answer::error(403, "SignatureDoesNotMatch");
        }
        let name = format!("{}/{}", request.bucket, request.key);
        match request.method.as_str() {
            "GET" if request.key.is_empty() => self.list(request),
            "GET" | "HEAD" => match self.objects.get(&name) {
                None => Answer::error(404, "NoSuchKey"),
                Some(object) => {
                    let mut answer = Answer::new(200);
                    answer.headers.push(("ETag", object.etag.clone()));
                    if let Some(id) = &object.list_id {
                        answer.headers.push((LIST_ID_HEADER, id.clone()));
                    }
                    answer.body = object.bytes.clone();
                    answer
                }
            },
            "PUT" => self.put(request, &name),
            "DELETE" => {
                self.objects.remove(&name);
                let mut answer = Answer::new(204);
                if self.keeps_old_files {
                    answer.headers.push(("x-amz-delete-marker", "true".into()));
                }
                answer
            }
            _ => Answer::error(405, "MethodNotAllowed"),
        }
    }

    fn put(&mut self, request: &Request, name: &str) -> Answer {
        if let Some(sent) = request.headers.get("content-md5") {
            let is = md5::Md5::digest(&request.body);
            let is = base64::engine::general_purpose::STANDARD.encode(is);
            if &is != sent {
                return Answer::error(400, "BadDigest");
            }
        }
        if !self.ignores_conditions {
            let there = self.objects.get(name);
            if let Some(etag) = request.headers.get("if-match") {
                match there {
                    None => return Answer::error(404, "NoSuchKey"),
                    Some(object) if &object.etag != etag => {
                        return Answer::error(412, "PreconditionFailed")
                    }
                    Some(_) => {}
                }
            }
            if request.headers.contains_key("if-none-match") && there.is_some() {
                return Answer::error(412, "PreconditionFailed");
            }
        }
        let list_id = request.headers.get(LIST_ID_HEADER).cloned();
        let etag = self.store(name, request.body.clone(), list_id);
        let mut answer = Answer::new(200);
        answer.headers.push(("ETag", etag));
        if self.keeps_old_files {
            let version = format!("v{}", self.writes);
            answer.headers.push(("x-amz-version-id", version));
        }
        answer
    }

    fn list(&self, request: &Request) -> Answer {
        let ask = |name: &str| request.query.get(name).cloned().unwrap_or_default();
        let (prefix, delimiter, after) =
            (ask("prefix"), ask("delimiter"), ask("continuation-token"));
        let within = format!("{}/", request.bucket);
        // A file, or the folder that stands for all in it.
        let mut names: Vec<(String, Option<&Object>)> = Vec::new();
        for (name, object) in &self.objects {
            let Some(key) = name.strip_prefix(&within) else {
                continue;
            };
            let Some(rest) = key.strip_prefix(prefix.as_str()) else {
                continue;
            };
            let folder = (!delimiter.is_empty())
                .then(|| rest.find(&delimiter))
                .flatten()
                .map(|at| format!("{prefix}{}", &rest[..at + delimiter.len()]));
            match folder {
                Some(folder) if names.last().is_some_and(|(last, _)| *last == folder) => {}
                Some(folder) => names.push((folder, None)),
                None => names.push((key.to_string(), Some(object))),
            }
        }
        let mut left = names.into_iter().filter(|(name, _)| *name > after);
        let page: Vec<_> = left.by_ref().take(self.page).collect();
        let more = left.next().is_some();
        let mut xml =
            format!("<?xml version=\"1.0\"?><ListBucketResult><IsTruncated>{more}</IsTruncated>");
        if let Some((last, _)) = page.last().filter(|_| more) {
            xml += &format!("<NextContinuationToken>{last}</NextContinuationToken>");
        }
        for (name, object) in page {
            let name = encoded(&name);
            match object {
                Some(object) => {
                    let (at, size) = (rfc3339(object.modified), object.bytes.len());
                    xml += &format!(
                        "<Contents><Key>{name}</Key><LastModified>{at}</LastModified><Size>{size}\
                         </Size></Contents>"
                    );
                }
                None => xml += &format!("<CommonPrefixes><Prefix>{name}</Prefix></CommonPrefixes>"),
            }
        }
        xml += "</ListBucketResult>";
        let mut answer = Answer::new(200);
        answer.body = xml.into_bytes();
        answer
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn encoded(name: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~/".contains(&b);
    let mut text = String::new();
    for b in name.bytes() {
        if plain(b) {
            text.push(char::from(b));
        } else {
            text += &format!("%{b:02X}");
        }
    }
    text
}

fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let two = bytes.get(i + 1..i + 3).filter(|_| bytes[i] == b'%');
        let two = two.and_then(|two| std::str::from_utf8(two).ok());
        match two.and_then(|two| u8::from_str_radix(two, 16).ok()) {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Days to a date after Howard Hinnant's `civil_from_days`.
fn rfc3339(ms: i64) -> String {
    let (secs, ms) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (days, time) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (hour, minute, second) = (time / 3600, time / 60 % 60, time % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

fn read_request(reader: &mut BufReader<TcpStream>) -> std::io::Result<Option<Request>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut words = line.split_whitespace();
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Ok(None);
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = decoded(path.trim_start_matches('/'));
    let (bucket, key) = path.split_once('/').unwrap_or((&path, ""));
    let mut request = Request {
        method: method.to_string(),
        bucket: bucket.to_string(),
        key: key.to_string(),
        ..Request::default()
    };
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        // As form data: `+` is a space.
        let value = decoded(&value.replace('+', " "));
        request.query.insert(decoded(name), value);
    }
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        let name = name.trim().to_ascii_lowercase();
        request.headers.insert(name, value.trim().to_string());
    }
    let size = request.headers.get("content-length");
    let size: usize = size.and_then(|size| size.parse().ok()).unwrap_or(0);
    request.body = vec![0; size];
    // A sender that dies half way stores nothing.
    match reader.read_exact(&mut request.body) {
        Ok(()) => Ok(Some(request)),
        Err(_) => Ok(None),
    }
}

fn respond(mut stream: TcpStream, request: &Request, answer: &Answer) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {} Status\r\n", answer.status);
    for (name, value) in &answer.headers {
        head += &format!("{name}: {value}\r\n");
    }
    let size = answer.body.len();
    head += &format!("Content-Length: {size}\r\nConnection: close\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    if request.method != "HEAD" {
        stream.write_all(&answer.body)?;
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_right() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(rfc3339(1_798_200_000_123), "2026-12-25T12:00:00.123Z");
        assert_eq!(rfc3339(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn names_are_encoded_and_decoded() {
        assert_eq!(decoded(&encoded("a b/ü%2F+")), "a b/ü%2F+");
    }
}
