//! Requests to an S3-type storage: signed here, sent by VAM's own HTTP client.
//!
//! Only https, only the host the operator set, no redirects, no proxy from the environment
//! (DS-R603). An error keeps a code and nothing else of the storage's words, and never the
//! address, because a signed address opens the file it names (DS-R643).

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use md5::{Digest, Md5};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Body, Client, Method, Response, StatusCode};
use rusty_s3::actions::{DeleteObject, GetObject, HeadObject, PutObject, S3Action};
use rusty_s3::{Bucket, Credentials, UrlStyle};
use tokio::io::AsyncReadExt;
use url::Url;
use vam_security::tls_roots::BundledRoots;
use vam_storage::copy_format::lists::MAX_LIST_BYTES;
use vam_storage::copy_format::LIST_ID_HEADER;

use super::{random_name, Code};
use crate::node_copies::StorageSettings;

/// How long a signed address works.
const SIGNED_FOR: Duration = Duration::from_secs(15 * 60);
const CONNECT_WITHIN: Duration = Duration::from_secs(10);
/// A request that moves nothing for so long has failed.
const NO_PROGRESS: Duration = Duration::from_secs(60);
/// The most that is read of an error, of a take-over note and of one page of a listing.
const SMALL: usize = 64 * 1024;
const LISTING: usize = 8 * 1024 * 1024;
const PART: usize = 256 * 1024;

/// Why a request failed. Holds nothing that could be a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageError {
    pub code: Code,
    /// The storage's own short code: up to 64 letters and digits.
    pub storage_code: Option<String>,
    /// The condition of a write didn't hold: another write came first, or the file is gone.
    pub condition: bool,
}

impl StorageError {
    pub fn of(code: Code) -> Self {
        Self {
            code,
            storage_code: None,
            condition: false,
        }
    }
}

/// When a write counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Condition {
    Always,
    /// The file is still the one with this ETag.
    Still(String),
    /// There is no file yet.
    New,
}

/// What the storage says of a file without reading it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    pub size: u64,
    pub etag: Option<String>,
    pub list_id: Option<String>,
}

/// A list as it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadList {
    pub bytes: Vec<u8>,
    pub list_id: Option<String>,
    pub etag: Option<String>,
}

/// Why a file wasn't fetched.
#[derive(Debug)]
pub enum ReadFail {
    Storage(StorageError),
    /// It can't be written on this machine.
    Here(std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub key: String,
    /// By the storage's clock, milliseconds.
    pub modified: i64,
}

pub struct Storage {
    bucket: Bucket,
    credentials: Credentials,
    client: Client,
    /// Answers for the storage in a test node.
    stand_in: Option<Url>,
    keeps_old_files: AtomicBool,
    no_progress: Duration,
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Storage").finish_non_exhaustive()
    }
}

/// The checksum the storage compares the body with.
pub fn content_md5(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(Md5::digest(bytes))
}

impl Storage {
    /// `stand_in` answers instead of the storage: only a test has one.
    pub fn new(
        settings: &StorageSettings,
        password: &str,
        stand_in: Option<Url>,
    ) -> Result<Self, StorageError> {
        let broken = |_| StorageError::of(Code::StorageError);
        let endpoint =
            Url::parse(&settings.endpoint).map_err(|_| StorageError::of(Code::StorageError))?;
        let bucket = Bucket::new(
            endpoint,
            UrlStyle::Path,
            settings.bucket.clone(),
            settings.region.clone(),
        )
        .map_err(|_| StorageError::of(Code::StorageError))?;
        let client = Client::builder()
            .bundled_roots()
            .https_only(stand_in.is_none())
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            // Files come back as they are stored, and an answer can't unpack to something large.
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(CONNECT_WITHIN)
            .build()
            .map_err(broken)?;
        Ok(Self {
            bucket,
            credentials: Credentials::new(settings.access_key_id.clone(), password),
            client,
            stand_in,
            keeps_old_files: AtomicBool::new(false),
            no_progress: NO_PROGRESS,
        })
    }

    #[cfg(test)]
    pub(crate) fn gives_up_after(mut self, no_progress: Duration) -> Self {
        self.no_progress = no_progress;
        self
    }

    /// Whether an answer showed that the storage keeps replaced and deleted files (DS-R605).
    pub fn keeps_old_files(&self) -> bool {
        self.keeps_old_files.load(Ordering::Relaxed)
    }

    pub async fn put(
        &self,
        key: &str,
        bytes: &[u8],
        list_id: Option<&str>,
        condition: &Condition,
    ) -> Result<Option<String>, StorageError> {
        let md5 = content_md5(bytes);
        let moved = Moved::new();
        let size = bytes.len() as u64;
        // In parts, so that a long list on a slow line counts as moving.
        let told = moved.clone();
        let parts: Vec<Vec<u8>> = bytes.chunks(PART).map(<[u8]>::to_vec).collect();
        let parts = parts.into_iter().map(move |part| {
            told.now();
            Ok::<_, std::io::Error>(part)
        });
        let body = Body::wrap_stream(futures_util::stream::iter(parts));
        self.put_body(key, body, size, &md5, list_id, condition, &moved)
            .await
    }

    /// Sends a file of `size` bytes whose checksum is `md5`.
    pub async fn put_file(
        &self,
        key: &str,
        path: &Path,
        size: u64,
        md5: &str,
    ) -> Result<(), StorageError> {
        // A file that can't be read is this machine's fault, not the storage's.
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|_| StorageError::of(Code::StorageError))?;
        let moved = Moved::new();
        let told = moved.clone();
        let parts = futures_util::stream::try_unfold(file, move |mut file| {
            let told = told.clone();
            async move {
                told.now();
                let mut part = vec![0u8; PART];
                let read = file.read(&mut part).await?;
                part.truncate(read);
                Ok::<_, std::io::Error>((read > 0).then_some((part, file)))
            }
        });
        let body = Body::wrap_stream(parts);
        self.put_body(key, body, size, md5, None, &Condition::Always, &moved)
            .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // one private call for both kinds of body
    async fn put_body(
        &self,
        key: &str,
        body: Body,
        size: u64,
        md5: &str,
        list_id: Option<&str>,
        condition: &Condition,
        moved: &Moved,
    ) -> Result<Option<String>, StorageError> {
        let mut signed = PutObject::new(&self.bucket, Some(&self.credentials), key);
        let mut headers: Vec<(&'static str, String)> = vec![("content-md5", md5.to_string())];
        if let Some(id) = list_id {
            headers.push((LIST_ID_HEADER, id.to_string()));
        }
        match condition {
            Condition::Always => {}
            Condition::Still(etag) => headers.push(("if-match", etag.clone())),
            Condition::New => headers.push(("if-none-match", "*".to_string())),
        }
        for (name, value) in &headers {
            signed.headers_mut().insert(*name, value.clone());
        }
        let url = signed.sign(SIGNED_FOR);
        headers.push(("content-length", size.to_string()));
        let answer = self
            .send(Method::PUT, url, &headers, Some(body), moved)
            .await?;
        let etag = etag_of(&answer);
        self.good(answer).await?;
        Ok(etag)
    }

    /// `None` when there is no such file.
    pub async fn look(&self, key: &str) -> Result<Option<Look>, StorageError> {
        let url = HeadObject::new(&self.bucket, Some(&self.credentials), key).sign(SIGNED_FOR);
        let answer = self
            .send(Method::HEAD, url, &[], None, &Moved::new())
            .await?;
        if answer.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let answer = self.good(answer).await?;
        if !answer.headers().contains_key("content-length") {
            return Err(StorageError::of(Code::StorageError));
        }
        Ok(Some(look_of(&answer)))
    }

    /// The first 64 KiB of a file, or `None` when there is none. No small file of VAM is larger.
    pub async fn read_small(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        let Some(answer) = self.get(key).await? else {
            return Ok(None);
        };
        let (start, _) = read_start(answer, SMALL, self.no_progress).await?;
        Ok(Some(start))
    }

    /// A whole list with what the storage says of it, or `None` when there is none.
    pub async fn read_list(&self, key: &str) -> Result<Option<ReadList>, StorageError> {
        let Some(answer) = self.get(key).await? else {
            return Ok(None);
        };
        let look = look_of(&answer);
        let most = usize::try_from(MAX_LIST_BYTES).unwrap_or(usize::MAX);
        let (bytes, _) = read_start(answer, most, self.no_progress).await?;
        Ok(Some(ReadList {
            bytes,
            list_id: look.list_id,
            etag: look.etag,
        }))
    }

    /// Writes a file of the storage into `out`, at most `most` bytes of it. Answers whether it is
    /// there.
    pub async fn read_into(
        &self,
        key: &str,
        most: u64,
        out: &mut impl std::io::Write,
    ) -> Result<bool, ReadFail> {
        let Some(mut answer) = self.get(key).await.map_err(ReadFail::Storage)? else {
            return Ok(false);
        };
        let mut room = most;
        loop {
            let part = tokio::time::timeout(self.no_progress, answer.chunk()).await;
            let Ok(Ok(part)) = part else {
                return Err(ReadFail::Storage(StorageError::of(Code::Unreachable)));
            };
            let Some(part) = part else { return Ok(true) };
            // What is longer than it should be is damaged, and its size alone shows it.
            let fits = part.len().min(usize::try_from(room).unwrap_or(usize::MAX));
            out.write_all(&part[..fits]).map_err(ReadFail::Here)?;
            room -= fits as u64;
            if fits < part.len() {
                return Ok(true);
            }
        }
    }

    /// The answer with a file, or `None` when there is none. A bucket that is gone is an error.
    async fn get(&self, key: &str) -> Result<Option<Response>, StorageError> {
        let url = GetObject::new(&self.bucket, Some(&self.credentials), key).sign(SIGNED_FOR);
        let answer = self
            .send(Method::GET, url, &[], None, &Moved::new())
            .await?;
        let missing = answer.status() == StatusCode::NOT_FOUND;
        match self.good(answer).await {
            Ok(answer) => Ok(Some(answer)),
            Err(e) if missing && e.code != Code::BucketMissing => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Deleting what isn't there is fine.
    pub async fn delete(&self, key: &str) -> Result<(), StorageError> {
        let url = DeleteObject::new(&self.bucket, Some(&self.credentials), key).sign(SIGNED_FOR);
        let answer = self
            .send(Method::DELETE, url, &[], None, &Moved::new())
            .await?;
        let missing = answer.status() == StatusCode::NOT_FOUND;
        match self.good(answer).await {
            Ok(_) => Ok(()),
            Err(e) if missing && e.code != Code::BucketMissing => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Every file whose name begins with `prefix`.
    pub async fn list(&self, prefix: &str) -> Result<Vec<Listed>, StorageError> {
        let mut found = Vec::new();
        self.pages(prefix, false, |page| found.extend(page.files))
            .await?;
        Ok(found)
    }

    /// The folders directly in `prefix`, which ends with a slash or is empty.
    pub async fn folders(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let mut found = Vec::new();
        self.pages(prefix, true, |page| found.extend(page.folders))
            .await?;
        Ok(found)
    }

    async fn pages(
        &self,
        prefix: &str,
        folders: bool,
        mut each: impl FnMut(ListPage),
    ) -> Result<(), StorageError> {
        let mut next: Option<String> = None;
        loop {
            // A listing is a GET of the bucket itself.
            let mut ask = GetObject::new(&self.bucket, Some(&self.credentials), "");
            let query = ask.query_mut();
            query.insert("list-type", "2");
            query.insert("encoding-type", "url");
            query.insert("prefix", prefix.to_string());
            if folders {
                query.insert("delimiter", "/");
            }
            if let Some(next) = &next {
                query.insert("continuation-token", next.clone());
            }
            let url = ask.sign(SIGNED_FOR);
            let answer = self
                .send(Method::GET, url, &[], None, &Moved::new())
                .await?;
            let answer = self.good(answer).await?;
            let (text, whole) = read_start(answer, LISTING, self.no_progress).await?;
            let page = String::from_utf8(text)
                .ok()
                .filter(|_| whole)
                .and_then(|text| ListPage::parse(&text))
                .ok_or_else(|| StorageError::of(Code::StorageError))?;
            let more = page.next.clone();
            each(page);
            if more.is_none() {
                return Ok(());
            }
            if more == next {
                return Err(StorageError::of(Code::StorageError));
            }
            next = more;
        }
    }

    async fn send(
        &self,
        method: Method,
        mut url: Url,
        headers: &[(&'static str, String)],
        body: Option<Body>,
        moved: &Moved,
    ) -> Result<Response, StorageError> {
        if let Some(stand_in) = &self.stand_in {
            let mut there = stand_in.clone();
            there.set_path(url.path());
            there.set_query(url.query());
            url = there;
        }
        let mut sent = HeaderMap::new();
        for (name, value) in headers {
            let value =
                HeaderValue::from_str(value).map_err(|_| StorageError::of(Code::StorageError))?;
            sent.insert(HeaderName::from_static(name), value);
        }
        let mut request = self.client.request(method, url).headers(sent);
        if let Some(body) = body {
            request = request.body(body);
        }
        moved.now();
        let answer = tokio::select! {
            answer = request.send() => answer.map_err(|e| failed(&e))?,
            () = moved.stuck(self.no_progress) => return Err(StorageError::of(Code::Unreachable)),
        };
        let kept = |name: &str| {
            let value = answer.headers().get(name).and_then(|v| v.to_str().ok());
            value.is_some_and(|v| !matches!(v, "" | "null" | "false"))
        };
        if kept("x-amz-version-id") || kept("x-amz-delete-marker") {
            self.keeps_old_files.store(true, Ordering::Relaxed);
        }
        Ok(answer)
    }

    /// The answer if it is a success, else the error with what may be kept of it.
    async fn good(&self, answer: Response) -> Result<Response, StorageError> {
        let status = answer.status();
        if status.is_success() {
            return Ok(answer);
        }
        // An error whose text gets lost on the way is still that error.
        let text = read_start(answer, SMALL, self.no_progress).await;
        let (text, _) = text.unwrap_or_default();
        let storage_code = error_code(&String::from_utf8_lossy(&text));
        let named = storage_code.as_deref().unwrap_or_default();
        let code = match named {
            "RequestTimeTooSkewed" => Code::ClockWrong,
            "NoSuchBucket" => Code::BucketMissing,
            "AuthorizationHeaderMalformed"
            | "PermanentRedirect"
            | "IllegalLocationConstraintException" => Code::WrongRegion,
            _ if status.is_redirection() => Code::Redirected,
            _ if matches!(status.as_u16(), 401 | 403) => Code::Refused,
            _ => Code::StorageError,
        };
        Err(StorageError {
            code,
            // 404 on a conditional replace: the file it was meant for is gone.
            condition: status == StatusCode::PRECONDITION_FAILED
                || named == "ConditionalRequestConflict"
                || status == StatusCode::NOT_FOUND && code == Code::StorageError,
            storage_code,
        })
    }

    /// The test of a `PUT` (DS-R602): everything the sender relies on, with a file of its own.
    pub async fn try_out(&self, folder: &str, within: Duration) -> Result<(), StorageError> {
        let key = join(folder, &format!("vam-test-{}", random_name()));
        let done = tokio::time::timeout(within, self.try_out_with(folder, &key)).await;
        let done = done.unwrap_or_else(|_| Err(StorageError::of(Code::Unreachable)));
        if done.is_err() {
            // The failure is what counts, also when this fails too or takes too long.
            let _ = tokio::time::timeout(CONNECT_WITHIN, self.delete(&key)).await;
        }
        done
    }

    /// Whether the storage takes and removes a small file: then a failed upload was that file's own
    /// fault (DS-R639).
    pub async fn takes_files(&self, folder: &str) -> Result<(), StorageError> {
        let key = join(folder, &format!("vam-test-{}", random_name()));
        let content = random_name().into_bytes();
        self.put(&key, &content, None, &Condition::Always).await?;
        self.delete(&key).await
    }

    async fn try_out_with(&self, folder: &str, key: &str) -> Result<(), StorageError> {
        let wrong = || StorageError::of(Code::StorageError);
        let unsafe_replace = || StorageError::of(Code::NoSafeReplace);
        let content = [random_name(), random_name()].concat().into_bytes();
        self.put(key, &content, None, &Condition::New).await?;
        if self.read_small(key).await?.as_ref() != Some(&content) {
            return Err(wrong());
        }
        let look = self.look(key).await?.ok_or_else(wrong)?;
        if look.size != content.len() as u64 {
            return Err(wrong());
        }
        if !self.list(key).await?.iter().any(|file| file.key == key) {
            return Err(wrong());
        }
        // The folder itself has to be listable too: the daily look needs it.
        self.folders(&inside(folder)).await?;

        let etag = look.etag.ok_or_else(unsafe_replace)?;
        let other = random_name().into_bytes();
        let not_this = Condition::Still("\"00000000000000000000000000000000\"".into());
        for condition in [not_this, Condition::New] {
            match self.put(key, &other, None, &condition).await {
                Err(e) if e.condition => {}
                // It was replaced, or the storage doesn't know what a condition is.
                Ok(_) => return Err(unsafe_replace()),
                Err(e) if e.code == Code::StorageError => {
                    return Err(StorageError {
                        code: Code::NoSafeReplace,
                        ..e
                    })
                }
                Err(e) => return Err(e),
            }
        }
        match self.put(key, &other, None, &Condition::Still(etag)).await {
            Ok(_) => {}
            Err(e) if e.condition || e.code == Code::StorageError => {
                return Err(StorageError {
                    code: Code::NoSafeReplace,
                    ..e
                })
            }
            Err(e) => return Err(e),
        }
        if self.read_small(key).await?.as_ref() != Some(&other) {
            return Err(unsafe_replace());
        }
        let cant_delete = |e: StorageError| match e.code {
            Code::Unreachable | Code::NotTrusted => e,
            _ => StorageError {
                code: Code::CantDelete,
                ..e
            },
        };
        self.delete(key).await.map_err(cant_delete)?;
        if self.look(key).await?.is_some() {
            return Err(StorageError::of(Code::CantDelete));
        }
        Ok(())
    }
}

/// `name` in `folder`, which may be empty.
pub fn join(folder: &str, name: &str) -> String {
    format!("{}{name}", inside(folder))
}

/// The prefix of what lies in `folder`.
pub fn inside(folder: &str) -> String {
    if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    }
}

/// When a request last moved something.
#[derive(Clone)]
struct Moved {
    since: Instant,
    at: Arc<AtomicU64>,
}

impl Moved {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            at: Arc::default(),
        }
    }

    fn now(&self) {
        let ms = u64::try_from(self.since.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.at.store(ms, Ordering::Relaxed);
    }

    /// Ends when nothing has moved for `limit`.
    async fn stuck(&self, limit: Duration) {
        loop {
            let last = Duration::from_millis(self.at.load(Ordering::Relaxed));
            let still = self.since.elapsed().saturating_sub(last);
            match limit.checked_sub(still) {
                Some(left) if !left.is_zero() => tokio::time::sleep(left).await,
                _ => return,
            }
        }
    }
}

fn look_of(answer: &Response) -> Look {
    let text = |name: &str| {
        let value = answer.headers().get(name)?.to_str().ok()?;
        Some(value.to_string())
    };
    Look {
        size: text("content-length")
            .and_then(|size| size.parse().ok())
            .unwrap_or_default(),
        etag: etag_of(answer),
        list_id: text(LIST_ID_HEADER),
    }
}

fn etag_of(answer: &Response) -> Option<String> {
    let etag = answer.headers().get("etag")?.to_str().ok()?;
    Some(etag.to_string()).filter(|etag| !etag.is_empty() && etag.len() <= 256)
}

/// What a request that got no answer says. The error's own text holds the address, so it is
/// looked at and never kept.
fn failed(error: &reqwest::Error) -> StorageError {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(e) = source {
        if let Some(rustls::Error::InvalidCertificate(_)) = e.downcast_ref() {
            return StorageError::of(Code::NotTrusted);
        }
        // `source` of an I/O error skips the error inside it.
        let inside = e.downcast_ref::<std::io::Error>().and_then(|e| e.get_ref());
        source = match inside {
            Some(inside) => Some(inside),
            None => e.source(),
        };
    }
    StorageError::of(Code::Unreachable)
}

/// The first `most` bytes of a body, and whether that is all of it. What comes after isn't read.
async fn read_start(
    mut answer: Response,
    most: usize,
    no_progress: Duration,
) -> Result<(Vec<u8>, bool), StorageError> {
    let mut read = Vec::new();
    loop {
        match tokio::time::timeout(no_progress, answer.chunk()).await {
            Err(_) | Ok(Err(_)) => return Err(StorageError::of(Code::Unreachable)),
            Ok(Ok(None)) => return Ok((read, true)),
            Ok(Ok(Some(part))) => {
                let room = most - read.len();
                read.extend_from_slice(&part[..part.len().min(room)]);
                if part.len() > room {
                    return Ok((read, false));
                }
            }
        }
    }
}

/// The text of the first `<name>` in `xml`. Enough for the flat answers read here.
fn tag<'x>(xml: &'x str, name: &str) -> Option<&'x str> {
    let (_, rest) = xml.split_once(&format!("<{name}>"))?;
    let (text, _) = rest.split_once(&format!("</{name}>"))?;
    Some(text)
}

fn error_code(body: &str) -> Option<String> {
    let code = tag(body, "Code")?.trim();
    let fits = (1..=64).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric());
    fits.then(|| code.to_string())
}

/// One page of a listing.
struct ListPage {
    files: Vec<Listed>,
    folders: Vec<String>,
    next: Option<String>,
}

impl ListPage {
    fn parse(xml: &str) -> Option<Self> {
        xml.contains("<ListBucketResult").then_some(())?;
        let decoded = |text: &str| {
            let text = percent_encoding::percent_decode_str(text).decode_utf8();
            text.ok().map(|text| text.into_owned())
        };
        let mut files = Vec::new();
        for part in xml.split("<Contents>").skip(1) {
            let modified = chrono::DateTime::parse_from_rfc3339(tag(part, "LastModified")?).ok()?;
            files.push(Listed {
                key: decoded(tag(part, "Key")?)?,
                modified: modified.timestamp_millis(),
            });
        }
        let mut folders = Vec::new();
        for part in xml.split("<CommonPrefixes>").skip(1) {
            folders.push(decoded(tag(part, "Prefix")?)?);
        }
        let cut = tag(xml, "IsTruncated").is_some_and(|cut| cut.trim() == "true");
        let next = tag(xml, "NextContinuationToken").map(unescaped);
        // A cut listing without a way on must not read as a whole one.
        if cut && next.is_none() {
            return None;
        }
        Some(Self {
            files,
            folders,
            next: next.filter(|_| cut),
        })
    }
}

fn unescaped(text: &str) -> String {
    let named = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
    ];
    let mut text = text.trim().to_string();
    for (from, to) in named {
        text = text.replace(from, to);
    }
    text.replace("&amp;", "&")
}

#[cfg(test)]
mod tests;
