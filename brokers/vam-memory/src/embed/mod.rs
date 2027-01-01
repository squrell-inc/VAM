//! Embeddings (M9, MEB-R6 to MEB-R9, MEB-R15, MEB-R18): the org's embedding model, an
//! OpenAI-compatible `/embeddings` call, and the per-call wrapper the tools use.
//!
//! The broker learns the model from its install flags ([`EmbeddingConfig`]) and the key from the
//! call (`InvokeRequest.resolved_secrets`). The key lives only on the stack of
//! [`crate::broker::MemoryBroker::run`]: [`Embedding`] borrows it for that one call and nothing
//! here stores, logs or returns it. Every error text goes through [`redact`] once, in
//! [`EmbedFail::new`], and logs carry reason words only (`no_key`, `failed`, `timeout`).
//!
//! What leaves the broker is the text to embed and the model name: no ids, scope keys, categories
//! or dates (MEB-R15).

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::store::{sha256_hex, Scope, Store, VectorIndex, VectorRow};

pub mod mock_concepts;
pub mod providers;

/// The logical name of the optional key binding (MEB-R2); the key arrives under it in
/// `resolved_secrets`.
pub const KEY_NAME: &str = "embedding-api-key";
/// At most this long for one embedding request, in total (MEB-R7).
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// Pending live texts that ride along with a call's one request (MEB-R9).
pub const PENDING_BATCH: usize = 32;
/// The most dimensions a record may have (MEB-R1, MEB-R3).
pub const MAX_DIMS: u32 = 4096;
/// The longest error text kept (after redaction).
const MAX_DETAIL_CHARS: usize = 200;
/// The most response bytes read from a provider.
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// The model the broker embeds with, from the four install flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingConfig {
    /// The model record id (the manifest label's value).
    pub record_id: String,
    /// The provider's model name, sent as `model`.
    pub model: String,
    /// A row of [`providers::PROVIDERS`].
    pub provider: &'static providers::ProviderInfo,
    pub dims: usize,
}

/// A bad embedding flag; the message names the flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

impl EmbeddingConfig {
    /// The four flags, all or none (MEB-R3): `Ok(None)` when none is given.
    pub fn from_flags(
        record_id: Option<&str>,
        model: Option<&str>,
        provider: Option<&str>,
        dims: Option<u32>,
    ) -> Result<Option<Self>, ConfigError> {
        let given = [
            ("--embedding-model-id", record_id.is_some()),
            ("--embedding-model", model.is_some()),
            ("--embedding-provider", provider.is_some()),
            ("--embedding-dims", dims.is_some()),
        ];
        if given.iter().all(|(_, g)| !g) {
            return Ok(None);
        }
        if let Some((flag, _)) = given.iter().find(|(_, g)| !g) {
            return Err(ConfigError(format!(
                "{flag} is missing: give all four embedding flags or none"
            )));
        }
        let (record_id, model, provider, dims) = (
            record_id.unwrap_or_default().trim(),
            model.unwrap_or_default().trim(),
            provider.unwrap_or_default().trim(),
            dims.unwrap_or_default(),
        );
        if record_id.is_empty() {
            return Err(ConfigError("--embedding-model-id is empty".into()));
        }
        if model.is_empty() {
            return Err(ConfigError("--embedding-model is empty".into()));
        }
        let Some(provider) = providers::lookup(provider) else {
            return Err(ConfigError(format!(
                "--embedding-provider `{provider}` is unknown: use one of {}",
                providers::names().join(", ")
            )));
        };
        if !(1..=MAX_DIMS).contains(&dims) {
            return Err(ConfigError(format!(
                "--embedding-dims {dims} is out of range: use 1 to {MAX_DIMS}"
            )));
        }
        Ok(Some(Self {
            record_id: record_id.to_string(),
            model: model.to_string(),
            provider,
            dims: dims as usize,
        }))
    }
}

/// Why a request produced nothing. The word is what the logs carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    NoKey,
    Failed,
    Timeout,
}

impl Reason {
    pub fn word(self) -> &'static str {
        match self {
            Reason::NoKey => "no_key",
            Reason::Failed => "failed",
            Reason::Timeout => "timeout",
        }
    }
}

/// A failed embedding request. `sent` says whether a request left the broker, which decides
/// whether the call reports a usage entry (MEB-R16). The detail is redacted and never logged.
#[derive(Debug)]
pub struct EmbedFail {
    pub reason: Reason,
    pub sent: bool,
    detail: String,
}

impl EmbedFail {
    /// The one place an error text is made: the key is removed and the text is cut.
    pub fn new(reason: Reason, sent: bool, key: Option<&str>, detail: &str) -> Self {
        Self {
            reason,
            sent,
            detail: redact(key, detail),
        }
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl std::fmt::Display for EmbedFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.reason.word(), self.detail)
    }
}

/// `text` with every occurrence of the key removed, cut to a short length. The one redaction of
/// the embeddings path (MEB-R6): every error and log line goes through it.
pub fn redact(key: Option<&str>, text: &str) -> String {
    let mut out = match key.filter(|k| !k.is_empty()) {
        Some(k) => text.replace(k, "[redacted]"),
        None => text.to_string(),
    };
    if out.chars().count() > MAX_DETAIL_CHARS {
        out = out.chars().take(MAX_DETAIL_CHARS).collect();
    }
    out
}

/// What a request returned: one vector per input and the provider's input token count.
#[derive(Debug)]
pub struct Embedded {
    pub vectors: Vec<Vec<f32>>,
    pub tokens: u64,
}

/// Embeds texts (blocking: called on the call's blocking thread under the broker's one-call
/// mutex, but `suggest` lets go of it first). An implementation takes at most `limit`, and never
/// more than [`TIMEOUT`], and never keeps the key.
pub trait Embedder: Send + Sync {
    fn embed(
        &self,
        key: Option<&str>,
        texts: &[String],
        limit: Duration,
    ) -> Result<Embedded, EmbedFail>;
}

/// One call's use of the embedder: the configured model, the call's key and the requests it
/// sent. Built per call from the key in the request; dropped with the call.
pub struct Embedding<'a> {
    config: &'a EmbeddingConfig,
    embedder: &'a dyn Embedder,
    key: Option<&'a str>,
    usage: RefCell<Vec<u64>>,
}

impl std::fmt::Debug for Embedding<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Embedding")
            .field("record_id", &self.config.record_id)
            .field("has_key", &self.key.is_some())
            .finish()
    }
}

impl<'a> Embedding<'a> {
    pub fn new(
        config: &'a EmbeddingConfig,
        embedder: &'a dyn Embedder,
        key: Option<&'a str>,
    ) -> Self {
        Self {
            config,
            embedder,
            key: key.filter(|k| !k.is_empty()),
            usage: RefCell::new(Vec::new()),
        }
    }

    pub fn config(&self) -> &EmbeddingConfig {
        self.config
    }

    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }

    /// The input tokens of each request this call sent, in order (MEB-R16).
    pub fn usage(&self) -> Vec<u64> {
        self.usage.borrow().clone()
    }

    /// One request for `texts`: accepted only with one finite vector of exactly the configured
    /// dimensions per input, L2-normalised (MEB-R7). A request that was sent but failed counts
    /// as a request with 0 tokens. The failure is logged as a reason word only.
    pub fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, Reason> {
        self.embed_within(texts, TIMEOUT)
    }

    /// [`Embedding::embed`] with a shorter time limit for this request.
    pub fn embed_within(&self, texts: &[String], limit: Duration) -> Result<Vec<Vec<f32>>, Reason> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let Some(_) = self.key else {
            return Err(Reason::NoKey);
        };
        match self.embedder.embed(self.key, texts, limit) {
            Ok(done) => match finish(done.vectors, texts.len(), self.config.dims) {
                Some(vectors) => {
                    self.usage.borrow_mut().push(done.tokens);
                    Ok(vectors)
                }
                None => {
                    self.usage.borrow_mut().push(0);
                    tracing::info!(reason = Reason::Failed.word(), "memory embedding failed");
                    Err(Reason::Failed)
                }
            },
            Err(fail) => {
                if fail.sent {
                    self.usage.borrow_mut().push(0);
                }
                tracing::info!(reason = fail.reason.word(), "memory embedding failed");
                Err(fail.reason)
            }
        }
    }
}

/// MEB-R7: the right count, each of exactly `dims` finite numbers and not all zero; L2-normalised.
fn finish(vectors: Vec<Vec<f32>>, count: usize, dims: usize) -> Option<Vec<Vec<f32>>> {
    if vectors.len() != count {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for mut v in vectors {
        if v.len() != dims || v.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let norm = v
            .iter()
            .map(|x| f64::from(*x) * f64::from(*x))
            .sum::<f64>()
            .sqrt();
        if norm == 0.0 || !norm.is_finite() {
            return None;
        }
        for x in &mut v {
            *x = (f64::from(*x) / norm) as f32;
        }
        out.push(v);
    }
    Some(out)
}

/// The embedder for a config: `mock` in process, any other provider over HTTPS.
pub fn embedder_for(config: &EmbeddingConfig) -> Result<Arc<dyn Embedder>, String> {
    match config.provider.url {
        None => Ok(Arc::new(MockEmbedder::new(config.dims))),
        Some(url) => Ok(Arc::new(OpenAiEmbedder::new(url, &config.model, TIMEOUT)?)),
    }
}

// ---- the OpenAI-compatible embedder ------------------------------------------------------

#[derive(Deserialize)]
struct ApiResponse {
    data: Vec<ApiItem>,
    usage: Option<ApiUsage>,
}

#[derive(Deserialize)]
struct ApiItem {
    index: Option<usize>,
    embedding: Vec<f64>,
}

#[derive(Deserialize)]
struct ApiUsage {
    prompt_tokens: Option<u64>,
}

/// `POST {url}` with `{"model", "input"}` and `Authorization: Bearer <key>`: the OpenAI
/// `/embeddings` shape that OpenRouter and the Vercel gateway share (MEB-R7).
pub struct OpenAiEmbedder {
    client: reqwest::Client,
    // Its own small runtime, so the blocking call works from any thread.
    runtime: Option<tokio::runtime::Runtime>,
    url: String,
    model: String,
    timeout: Duration,
}

impl OpenAiEmbedder {
    pub fn new(url: &str, model: &str, timeout: Duration) -> Result<Self, String> {
        use vam_security::tls_roots::BundledRoots;
        let client = reqwest::Client::builder()
            .bundled_roots()
            .redirect(reqwest::redirect::Policy::none())
            // Each call is its own connection: the key is per call, nothing idles between.
            .pool_max_idle_per_host(0)
            .build()
            .map_err(|_| "the embeddings client could not be built".to_string())?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|_| "the embeddings runtime could not be built".to_string())?;
        Ok(Self {
            client,
            runtime: Some(runtime),
            url: url.to_string(),
            model: model.to_string(),
            timeout,
        })
    }

    async fn request(&self, key: &str, texts: &[String]) -> Result<Embedded, EmbedFail> {
        let fail = |reason, detail: &str| EmbedFail::new(reason, true, Some(key), detail);
        let body = json!({ "model": self.model, "input": texts });
        let mut resp = self
            .client
            .post(&self.url)
            .bearer_auth(key)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                let reason = if e.is_timeout() {
                    Reason::Timeout
                } else {
                    Reason::Failed
                };
                fail(reason, &e.without_url().to_string())
            })?;
        let status = resp.status();
        if !status.is_success() {
            // The body is never read into an error: a provider may echo what it was sent.
            return Err(fail(Reason::Failed, &format!("status {}", status.as_u16())));
        }
        let mut bytes: Vec<u8> = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| fail(Reason::Failed, &e.without_url().to_string()))?
        {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_RESPONSE_BYTES {
                return Err(fail(Reason::Failed, "response too large"));
            }
        }
        let parsed: ApiResponse = serde_json::from_slice(&bytes)
            .map_err(|_| fail(Reason::Failed, "response is not an embeddings answer"))?;
        let mut items = parsed.data;
        if items.iter().all(|i| i.index.is_some()) {
            items.sort_by_key(|i| i.index);
        }
        let vectors = items
            .into_iter()
            .map(|i| i.embedding.into_iter().map(|x| x as f32).collect())
            .collect();
        Ok(Embedded {
            vectors,
            tokens: parsed.usage.and_then(|u| u.prompt_tokens).unwrap_or(0),
        })
    }
}

impl Drop for OpenAiEmbedder {
    fn drop(&mut self) {
        // The embedder may be dropped inside an async task (the broker is): do not wait on the
        // runtime's threads there.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl Embedder for OpenAiEmbedder {
    fn embed(
        &self,
        key: Option<&str>,
        texts: &[String],
        limit: Duration,
    ) -> Result<Embedded, EmbedFail> {
        let Some(key) = key.filter(|k| !k.is_empty()) else {
            return Err(EmbedFail::new(Reason::NoKey, false, None, "no key"));
        };
        let Some(runtime) = &self.runtime else {
            return Err(EmbedFail::new(Reason::Failed, false, Some(key), "stopped"));
        };
        let limit = self.timeout.min(limit);
        let done =
            runtime.block_on(async { tokio::time::timeout(limit, self.request(key, texts)).await });
        match done {
            Ok(result) => result,
            Err(_) => Err(EmbedFail::new(
                Reason::Timeout,
                true,
                Some(key),
                "timed out",
            )),
        }
    }
}

// ---- the mock embedder -------------------------------------------------------------------

/// The `mock` provider (MEB-R18): in process, no network. A word is hashed, through the fixed
/// concept table, into one of `dims` buckets; the vector is the bucket counts. It needs a key to
/// be present and ignores its value; input tokens are the words.
pub struct MockEmbedder {
    dims: usize,
}

impl MockEmbedder {
    pub fn new(dims: usize) -> Self {
        Self { dims: dims.max(1) }
    }

    fn vector(&self, text: &str) -> Vec<f32> {
        const STOP: &[&str] = &[
            "a", "an", "the", "to", "i", "of", "is", "in", "and", "my", "me", "it",
        ];
        let lowered = text.to_lowercase();
        let words: Vec<&str> = lowered
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let mut v = vec![0f32; self.dims];
        let mut put = |word: &str| {
            let digest = Sha256::digest(mock_concepts::concept(word).as_bytes());
            let mut first = [0u8; 8];
            first.copy_from_slice(&digest[..8]);
            let n = u64::from_le_bytes(first);
            v[(n % self.dims as u64) as usize] += 1.0;
        };
        for w in words.iter().filter(|w| !STOP.contains(w)) {
            put(w);
        }
        if v.iter().all(|x| *x == 0.0) {
            // No content word at all: every such text shares one bucket, never a zero vector.
            v[0] = 1.0;
        }
        v
    }
}

impl Embedder for MockEmbedder {
    fn embed(
        &self,
        key: Option<&str>,
        texts: &[String],
        _limit: Duration,
    ) -> Result<Embedded, EmbedFail> {
        if key.is_none_or(str::is_empty) {
            return Err(EmbedFail::new(Reason::NoKey, false, None, "no key"));
        }
        let tokens = texts
            .iter()
            .map(|t| t.split_whitespace().count() as u64)
            .sum();
        Ok(Embedded {
            vectors: texts.iter().map(|t| self.vector(t)).collect(),
            tokens,
        })
    }
}

// ---- saving a text's vector --------------------------------------------------------------

/// MEB-R9: one request for `text` and up to [`PENDING_BATCH`] pending texts of the same scope key.
/// The pending ones are stored; the vector of `text` is returned. `None` when any step failed: the
/// log says why in a word, and nothing that was saved changes.
pub fn embed_new(
    store: &Store,
    tenant: &str,
    scope: &Scope,
    embedding: &Embedding<'_>,
    text: &str,
) -> Option<Vec<f32>> {
    embed_text(store, tenant, scope, embedding, None, text)
}

/// MEB-R8: [`embed_new`] for a text that was saved (committed exactly as before) as `fact_id`, and
/// store its vector too. After a failure the text stays pending.
pub fn embed_saved(
    store: &Store,
    tenant: &str,
    scope: &Scope,
    embedding: &Embedding<'_>,
    fact_id: &str,
    text: &str,
) {
    if let Some(vector) = embed_text(store, tenant, scope, embedding, Some(fact_id), text) {
        store_saved(store, tenant, scope, embedding, fact_id, text, vector);
    }
}

/// Store the vector of a text that was embedded before it was saved.
pub fn store_saved(
    store: &Store,
    tenant: &str,
    scope: &Scope,
    embedding: &Embedding<'_>,
    fact_id: &str,
    text: &str,
    vector: Vec<f32>,
) {
    let (ids, texts) = ([fact_id.to_string()], [text.to_string()]);
    let cfg = embedding.config();
    store_vectors(store, tenant, &scope.key(), cfg, &ids, &texts, vec![vector]);
}

fn embed_text(
    store: &Store,
    tenant: &str,
    scope: &Scope,
    embedding: &Embedding<'_>,
    saved_as: Option<&str>,
    text: &str,
) -> Option<Vec<f32>> {
    if !embedding.has_key() {
        tracing::info!(reason = Reason::NoKey.word(), "memory embedding skipped");
        return None;
    }
    let cfg = embedding.config();
    let scope_key = scope.key();
    let limit = PENDING_BATCH + 1;
    let Ok(pending) = store.pending(tenant, &scope_key, &cfg.record_id, cfg.dims, limit) else {
        tracing::info!(reason = Reason::Failed.word(), "memory embedding skipped");
        return None;
    };
    let mut ids = Vec::new();
    let mut texts = vec![text.to_string()];
    for p in pending
        .into_iter()
        .filter(|p| Some(p.fact_id.as_str()) != saved_as)
        .take(PENDING_BATCH)
    {
        ids.push(p.fact_id);
        texts.push(p.text);
    }
    let mut vectors = embedding.embed(&texts).ok()?;
    let vector = vectors.remove(0);
    if !ids.is_empty() {
        store_vectors(store, tenant, &scope_key, cfg, &ids, &texts[1..], vectors);
    }
    Some(vector)
}

/// Store accepted vectors, one row per text. A store error is logged as a word and changes nothing
/// else.
pub fn store_vectors(
    store: &Store,
    tenant: &str,
    scope_key: &str,
    cfg: &EmbeddingConfig,
    ids: &[String],
    texts: &[String],
    vectors: Vec<Vec<f32>>,
) {
    let at = crate::store::fmt_ts(store.clock().now());
    let rows: Vec<VectorRow> = ids
        .iter()
        .zip(texts)
        .zip(vectors)
        .map(|((id, text), vector)| VectorRow {
            fact_id: id.clone(),
            scope_key: scope_key.to_string(),
            record_id: cfg.record_id.clone(),
            dims: cfg.dims,
            text_sha256: sha256_hex(text),
            at: at.clone(),
            vector,
        })
        .collect();
    if store.upsert(tenant, &rows).is_err() {
        tracing::info!(reason = Reason::Failed.word(), "memory vectors not stored");
    }
}

#[cfg(test)]
pub(crate) mod testing;

#[cfg(test)]
mod tests;
