//! The `HostedBroker`: accepts `Register`, lists the tools from the rules in force and runs
//! `remember` and `recall`. Scope ids come from the host-stamped `CallerContext` only.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{json, Value};
use vam_spec::v1::hosted_broker_server::HostedBroker;
use vam_spec::v1::{
    ErrorStatus, HookDisposition, InvokeRequest, InvokeResponse, ListToolsRequest,
    ListToolsResponse, OnCompleteRequest, OnCompleteResponse, OnPausedRequest, OnPausedResponse,
    OnRequestRequest, OnRequestResponse, OnResponseRequest, OnResponseResponse, RegisterRequest,
    RegisterResponse, ToolResult, VamErrorCode,
};

use crate::brief::{self, Brief};
use crate::change::{self, ChangeCall};
use crate::embed::{Embedder, Embedding, EmbeddingConfig, KEY_NAME};
use crate::erase::{self, EraseCall};
use crate::error::ToolError;
use crate::gate::Caller;
use crate::ingest::{self, IngestCall};
use crate::list;
use crate::recall::{self, RecallCall};
use crate::remember::{self, RememberCall};
use crate::rules::Rules;
use crate::store::{Asker, Store};
use crate::suggest::{self, SuggestCall};
use crate::tools;
use crate::usage;

struct Inner {
    store: Store,
    rules: Rules,
    /// The org's embedding model and how to call it; `None` is a keyword-only broker (MEB-R14).
    embedding: Option<(EmbeddingConfig, Arc<dyn Embedder>)>,
    /// Tenants whose file is being cleaned (ME-R112): their calls are turned away meanwhile.
    at_work: Mutex<HashSet<String>>,
    /// Runs in which a person asked to forget something while the tenant's file could not be
    /// written (ME-R110): tenant, person, run. The next call that can marks them.
    asked: Mutex<Vec<(String, String, String)>>,
    /// One call at a time: a check (duplicate, cap, idempotency key) and the write after it must
    /// not interleave with another call. Each call is a few SQLite statements.
    serial: Mutex<()>,
}

#[derive(Clone)]
pub struct MemoryBroker {
    inner: Arc<Inner>,
}

impl MemoryBroker {
    pub fn new(store: Store, rules: Rules) -> Self {
        Self::with_embedding(store, rules, None)
    }

    /// A broker that embeds with `embedding` when a call carries the key (M9).
    pub fn with_embedding(
        store: Store,
        rules: Rules,
        embedding: Option<(EmbeddingConfig, Arc<dyn Embedder>)>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                rules,
                embedding,
                at_work: Mutex::new(HashSet::new()),
                asked: Mutex::new(Vec::new()),
                serial: Mutex::new(()),
            }),
        }
    }

    pub fn rules(&self) -> &Rules {
        &self.inner.rules
    }

    pub(crate) fn store(&self) -> &Store {
        &self.inner.store
    }

    /// The tenants whose file is being cleaned.
    pub(crate) fn at_work(&self) -> MutexGuard<'_, HashSet<String>> {
        self.inner.at_work.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Wait for the call that runs and hold back the next.
    pub(crate) fn one_at_a_time(&self) -> MutexGuard<'_, ()> {
        self.inner.serial.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Mark the runs of the tenant whose forget could not be written down when it came.
    fn mark_asked(&self, tenant: &str) -> Result<(), ToolError> {
        let mut asked = self.inner.asked.lock().unwrap_or_else(|p| p.into_inner());
        while let Some(i) = asked.iter().position(|(t, _, _)| t == tenant) {
            let (_, user, run) = &asked[i];
            self.inner
                .store
                .keep_no_message_of(tenant, Asker { user, run })?;
            asked.swap_remove(i);
        }
        Ok(())
    }

    /// Run one Invoke to its answer JSON. Blocking (SQLite): call from a blocking thread.
    pub fn run(&self, req: &InvokeRequest) -> Result<Value, ToolError> {
        let out = self.run_once(req);
        if matches!(&out, Err(e) if e.code == VamErrorCode::Unavailable)
            && req.tool_name == tools::REMEMBER
        {
            self.note_asked(req);
        }
        out
    }

    /// ME-R110 holds whatever the call answered, so also when its mark may not be on the disk.
    fn note_asked(&self, req: &InvokeRequest) {
        let caller = Caller::from_context(req.caller_context.as_ref());
        let args = req.args.as_ref().map(struct_to_json).unwrap_or_default();
        let call = RememberCall {
            caller: &caller,
            args: &args,
            run_id: &req.run_id,
            idempotency_key: "",
        };
        if let Some(Asker { user, run }) = remember::asks_to_forget(&call) {
            let asked = (caller.tenant.clone(), user.to_string(), run.to_string());
            let mut list = self.inner.asked.lock().unwrap_or_else(|p| p.into_inner());
            if !list.contains(&asked) {
                list.push(asked);
            }
        }
    }

    fn run_once(&self, req: &InvokeRequest) -> Result<Value, ToolError> {
        let inner = &self.inner;
        let caller = Caller::from_context(req.caller_context.as_ref());
        let args = req
            .args
            .as_ref()
            .map(struct_to_json)
            .unwrap_or_else(|| json!({}));
        // `suggest` takes the lock itself, so that it can let go of it while it embeds.
        if req.tool_name == tools::SUGGEST {
            return self.suggest_once(req, &caller, &args);
        }
        if self.at_work().contains(&caller.tenant) {
            return Err(ToolError::at_work());
        }
        let _one_at_a_time = self.one_at_a_time();
        // `list` writes nothing (ME-R507), so it marks no run: the next other call does.
        if req.tool_name == tools::LIST {
            return list::list(&inner.store, &inner.rules, &caller, &args);
        }
        self.mark_asked(&caller.tenant)?;
        // ME-R513: no embedder and no key, so there is no use to record for a run.
        if req.tool_name == tools::CHANGE {
            let call = ChangeCall {
                caller: &caller,
                args: &args,
                idempotency_key: &req.idempotency_key,
            };
            return change::change(&inner.store, &inner.rules, &call);
        }
        let embedding = self.embedding_for(req);
        let embedding = embedding.as_ref();
        let mut out = match req.tool_name.as_str() {
            tools::REMEMBER => remember::remember_with(
                &inner.store,
                &inner.rules,
                &RememberCall {
                    caller: &caller,
                    args: &args,
                    run_id: &req.run_id,
                    idempotency_key: &req.idempotency_key,
                },
                embedding,
            )
            .map(|answer| json!({ "result": answer })),
            tools::RECALL => recall::recall_with(
                &inner.store,
                &inner.rules,
                &RecallCall {
                    caller: &caller,
                    args: &args,
                },
                embedding,
            ),
            tools::INGEST => ingest::ingest_with(
                &inner.store,
                &inner.rules,
                &IngestCall {
                    caller: &caller,
                    args: &args,
                    run_id: &req.run_id,
                    idempotency_key: &req.idempotency_key,
                },
                embedding,
            )
            .map(|answer| json!({ "result": answer })),
            tools::ERASE => erase::erase(
                &inner.store,
                &EraseCall {
                    caller: &caller,
                    args: &args,
                    idempotency_key: &req.idempotency_key,
                },
            ),
            _ => Err(ToolError::bad_request("unknown tool")),
        }?;
        // MEB-R16: one entry per embedding request this call sent, on success and fallback alike.
        if let Some(e) = embedding {
            usage::attach(&mut out, &e.usage());
        }
        Ok(out)
    }

    /// The embedding of one call, with the call's key (MEB-R6): borrowed from the request for this
    /// call only, held by nothing that outlives it, never logged, stored or returned.
    fn embedding_for<'a>(&'a self, req: &'a InvokeRequest) -> Option<Embedding<'a>> {
        let key = req
            .resolved_secrets
            .get(KEY_NAME)
            .map(String::as_str)
            .filter(|k| !k.is_empty());
        self.inner
            .embedding
            .as_ref()
            .map(|(config, embedder)| Embedding::new(config, embedder.as_ref(), key))
    }

    fn suggest_once(
        &self,
        req: &InvokeRequest,
        caller: &Caller,
        args: &Value,
    ) -> Result<Value, ToolError> {
        let embedding = self.embedding_for(req);
        let hold = || {
            if self.at_work().contains(&caller.tenant) {
                return Err(ToolError::at_work());
            }
            Ok(self.one_at_a_time())
        };
        let mut out = suggest::suggest_with(
            &self.inner.store,
            &self.inner.rules,
            &SuggestCall { caller, args },
            embedding.as_ref(),
            hold,
        )?;
        if let Some(e) = &embedding {
            usage::attach(&mut out, &e.usage());
        }
        Ok(out)
    }
}

fn struct_to_json(s: &prost_types::Struct) -> Value {
    Value::Object(
        s.fields
            .iter()
            .map(|(k, v)| (k.clone(), value_to_json(v)))
            .collect(),
    )
}

fn value_to_json(v: &prost_types::Value) -> Value {
    use prost_types::value::Kind;
    match &v.kind {
        None | Some(Kind::NullValue(_)) => Value::Null,
        Some(Kind::BoolValue(b)) => Value::Bool(*b),
        Some(Kind::NumberValue(n)) => serde_json::Number::from_f64(*n)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        Some(Kind::StringValue(s)) => Value::String(s.clone()),
        Some(Kind::ListValue(l)) => Value::Array(l.values.iter().map(value_to_json).collect()),
        Some(Kind::StructValue(s)) => struct_to_json(s),
    }
}

fn json_to_struct(v: &Value) -> prost_types::Struct {
    match v {
        Value::Object(map) => prost_types::Struct {
            fields: map
                .iter()
                .map(|(k, v)| (k.clone(), json_to_value(v)))
                .collect(),
        },
        _ => prost_types::Struct::default(),
    }
}

fn json_to_value(v: &Value) -> prost_types::Value {
    use prost_types::value::Kind;
    prost_types::Value {
        kind: Some(match v {
            Value::Null => Kind::NullValue(0),
            Value::Bool(b) => Kind::BoolValue(*b),
            Value::Number(n) => Kind::NumberValue(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => Kind::StringValue(s.clone()),
            Value::Array(a) => Kind::ListValue(prost_types::ListValue {
                values: a.iter().map(json_to_value).collect(),
            }),
            Value::Object(_) => Kind::StructValue(json_to_struct(v)),
        }),
    }
}

fn answer(result: Result<Value, ToolError>) -> InvokeResponse {
    let result = match result {
        Ok(v) => ToolResult {
            output: Some(json_to_struct(&v)),
            error: None,
        },
        Err(e) => ToolResult {
            output: None,
            error: Some(ErrorStatus {
                code: e.code as i32,
                message: e.message,
                retryable: e.code == VamErrorCode::Unavailable,
                details: vec![],
            }),
        },
    };
    InvokeResponse {
        result: Some(result),
        output_blocks: vec![],
        artifact: None,
        sources: vec![],
    }
}

#[tonic::async_trait]
impl HostedBroker for MemoryBroker {
    async fn register(
        &self,
        _request: tonic::Request<RegisterRequest>,
    ) -> Result<tonic::Response<RegisterResponse>, tonic::Status> {
        Ok(tonic::Response::new(RegisterResponse {
            error: None,
            session_policy_version: String::new(),
        }))
    }

    async fn list_tools(
        &self,
        _request: tonic::Request<ListToolsRequest>,
    ) -> Result<tonic::Response<ListToolsResponse>, tonic::Status> {
        Ok(tonic::Response::new(ListToolsResponse {
            tools: tools::tool_specs(&self.inner.rules),
        }))
    }

    async fn invoke(
        &self,
        request: tonic::Request<InvokeRequest>,
    ) -> Result<tonic::Response<InvokeResponse>, tonic::Status> {
        // Never log the arguments or the query: tool name and outcome only (MB-R21).
        let req = request.into_inner();
        let broker = self.clone();
        let done = tokio::task::spawn_blocking(move || {
            let out = broker.run(&req);
            tracing::info!(
                tool = %req.tool_name,
                ok = out.is_ok(),
                code = out.as_ref().err().map(|e| e.code as i32),
                "memory invoke"
            );
            out
        })
        .await
        .map_err(|e| tonic::Status::internal(format!("memory worker failed: {e}")))?;
        Ok(tonic::Response::new(answer(done)))
    }

    async fn on_request(
        &self,
        request: tonic::Request<OnRequestRequest>,
    ) -> Result<tonic::Response<OnRequestResponse>, tonic::Status> {
        // The pinned brief (MPB-R2): read-only, built on a blocking thread under the same mutex as
        // Invoke, scope ids from the stamp only. It never answers `FAIL` or `error` (MPB-R5).
        let req = request.into_inner();
        let broker = self.clone();
        let brief = tokio::task::spawn_blocking(move || {
            let inner = &broker.inner;
            let caller = Caller::from_context(req.caller_context.as_ref());
            if broker.at_work().contains(&caller.tenant) {
                return Brief::Degraded;
            }
            let _one_at_a_time = broker.one_at_a_time();
            brief::build(&inner.store, &inner.rules, &caller)
        })
        .await
        .unwrap_or_else(|e| {
            tracing::error!(error = %e, "memory brief worker failed");
            Brief::Degraded
        });
        Ok(tonic::Response::new(brief.into_response()))
    }

    async fn on_complete(
        &self,
        _request: tonic::Request<OnCompleteRequest>,
    ) -> Result<tonic::Response<OnCompleteResponse>, tonic::Status> {
        Ok(tonic::Response::new(OnCompleteResponse {
            error: None,
            retention_labels: vec![],
            disposition: HookDisposition::Ok as i32,
        }))
    }

    async fn on_response(
        &self,
        _request: tonic::Request<OnResponseRequest>,
    ) -> Result<tonic::Response<OnResponseResponse>, tonic::Status> {
        Ok(tonic::Response::new(OnResponseResponse {
            error: None,
            response_blocks: vec![],
            disposition: HookDisposition::Ok as i32,
        }))
    }

    async fn on_paused(
        &self,
        _request: tonic::Request<OnPausedRequest>,
    ) -> Result<tonic::Response<OnPausedResponse>, tonic::Status> {
        Ok(tonic::Response::new(OnPausedResponse {
            error: None,
            disposition: HookDisposition::Ok as i32,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests_support::store as test_store;
    use vam_spec::v1::CallerContext;

    fn broker() -> (MemoryBroker, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = test_store(dir.path());
        (MemoryBroker::new(store, Rules::default()), dir)
    }

    fn request(tool: &str, args: Value, run_source: &str) -> InvokeRequest {
        InvokeRequest {
            run_id: "run1".into(),
            tool_name: tool.into(),
            args: Some(json_to_struct(&args)),
            caller_context: Some(CallerContext {
                tenant_id: "acme".into(),
                user_id: "u1".into(),
                agent_urn: "a1".into(),
                space_id: "sp1".into(),
                thread_id: "th1".into(),
                run_source: run_source.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    async fn invoke(b: &MemoryBroker, req: InvokeRequest) -> ToolResult {
        b.invoke(tonic::Request::new(req))
            .await
            .unwrap()
            .into_inner()
            .result
            .unwrap()
    }

    fn text(r: &ToolResult) -> String {
        let out = struct_to_json(r.output.as_ref().expect("an answer"));
        out["result"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn list_tools_answers_all_seven() {
        let (b, _d) = broker();
        let r = b
            .list_tools(tonic::Request::new(ListToolsRequest::default()))
            .await
            .unwrap()
            .into_inner();
        let names: Vec<_> = r.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            ["remember", "recall", "ingest", "erase", "suggest", "list", "change"]
        );
        assert!(r.tools[0].description.contains("Allowed categories"));
    }

    #[test]
    fn list_marks_no_run_and_waits_for_cleanup() {
        let (b, _d) = broker();
        b.run(&request(
            "remember",
            json!({"text": "Reply in German", "category": "preference", "scope": "personal"}),
            "",
        ))
        .unwrap();
        let waits = ("acme".to_string(), "u1".to_string(), "run1".to_string());
        b.inner.asked.lock().unwrap().push(waits.clone());
        let mut list = request("list", json!({}), "");
        let ctx = list.caller_context.as_mut().unwrap();
        ctx.space_id.clear();
        ctx.thread_id.clear();
        let out = b.run(&list).unwrap();
        assert_eq!(out["memories"].as_array().unwrap().len(), 1, "{out}");
        assert_eq!(*b.inner.asked.lock().unwrap(), [waits]);
        b.at_work().insert("acme".into());
        assert_eq!(b.run(&list).unwrap_err(), ToolError::at_work());
    }

    #[test]
    fn change_marks_waiting_runs_and_waits_for_cleanup() {
        let (b, _d) = broker();
        let saved = b
            .run(&request(
                "remember",
                json!({"text": "Reply in German", "category": "preference", "scope": "personal"}),
                "",
            ))
            .unwrap();
        let id = saved["result"].as_str().unwrap();
        let id = id.split_whitespace().nth(1).unwrap();
        let waits = ("acme".to_string(), "u1".to_string(), "run1".to_string());
        b.inner.asked.lock().unwrap().push(waits);
        let mut change = request("change", json!({"id": id, "text": "Reply in French"}), "");
        let ctx = change.caller_context.as_mut().unwrap();
        ctx.space_id.clear();
        ctx.thread_id.clear();
        let out = b.run(&change).unwrap();
        assert_eq!(out["memory"]["text"], "Reply in French", "{out}");
        assert!(b.inner.asked.lock().unwrap().is_empty());
        b.at_work().insert("acme".into());
        assert_eq!(b.run(&change).unwrap_err(), ToolError::at_work());
    }

    #[tokio::test]
    async fn remember_then_recall_then_forget_over_invoke() {
        let (b, _d) = broker();
        let save = invoke(
            &b,
            request(
                "remember",
                json!({"text": "Reply in German", "category": "preference", "scope": "personal"}),
                "",
            ),
        )
        .await;
        let said = text(&save);
        assert!(said.starts_with("Remembered f_"), "{said}");
        let id = said.split_whitespace().nth(1).unwrap().to_string();
        let found = invoke(
            &b,
            request(
                "recall",
                json!({"scope": "personal", "query": "german"}),
                "",
            ),
        )
        .await;
        let out = struct_to_json(found.output.as_ref().unwrap());
        assert_eq!(out["facts"][0]["id"], json!(id));
        assert_eq!(out["facts"][0]["text"], "Reply in German");
        assert_eq!(out["more"], json!(false));
        let gone = invoke(&b, request("remember", json!({"forget": id}), "")).await;
        assert_eq!(text(&gone), format!("Forgot {id} (personal)"));
        let again = invoke(&b, request("remember", json!({"forget": id}), "")).await;
        let e = again.error.unwrap();
        assert!(e.message.starts_with("memory_not_found:"));
        assert_eq!(e.code, VamErrorCode::NotFound as i32);
    }

    #[tokio::test]
    async fn ingest_then_recall_over_invoke() {
        let (b, _d) = broker();
        let mut req = request(
            "ingest",
            json!({"text": "My sister Mia paints watercolours", "said_at": "2025-12-30T10:00:00Z"}),
            "",
        );
        req.idempotency_key = "ingest:run1".into();
        let first = invoke(&b, req.clone()).await;
        let said = text(&first);
        assert!(said.starts_with("Ingested f_"), "{said}");
        // A retry answers the stored result and stores nothing more.
        assert_eq!(text(&invoke(&b, req).await), said);
        let found = invoke(
            &b,
            request(
                "recall",
                json!({"scope": "personal", "query": "Mia paints"}),
                "",
            ),
        )
        .await;
        let out = struct_to_json(found.output.as_ref().unwrap());
        assert_eq!(out["facts"].as_array().unwrap().len(), 1);
        assert_eq!(out["facts"][0]["category"], "episode");
        assert_eq!(out["facts"][0]["text"], "My sister Mia paints watercolours");
        // A run started by a trigger keeps nothing.
        let refused = invoke(
            &b,
            request(
                "ingest",
                json!({"text": "hello", "said_at": "2025-12-30T10:00:00Z"}),
                "broker:vam.schedule",
            ),
        )
        .await;
        assert!(refused
            .error
            .unwrap()
            .message
            .starts_with("memory_scope_refused:"));
    }

    #[tokio::test]
    async fn on_request_answers_the_brief_over_the_hook() {
        let (b, _d) = broker();
        let hook = |ctx: Option<CallerContext>| OnRequestRequest {
            run_id: "run1".into(),
            caller_context: ctx,
            ..Default::default()
        };
        let ctx = request("remember", json!({}), "").caller_context;
        // Nothing pinned: OK, no block.
        let r = b
            .on_request(tonic::Request::new(hook(ctx.clone())))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(r.disposition, HookDisposition::Ok as i32);
        assert!(r.injected_context.is_empty() && r.error.is_none());
        let save = invoke(
            &b,
            request(
                "remember",
                json!({"text": "Reply in German", "category": "preference", "scope": "personal", "pin": true}),
                "",
            ),
        )
        .await;
        let id = text(&save).split_whitespace().nth(1).unwrap().to_string();
        let r = b
            .on_request(tonic::Request::new(hook(ctx)))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(r.disposition, HookDisposition::Ok as i32);
        assert_eq!(r.injected_context.len(), 1);
        assert!(r.injected_context[0].content.contains("Reply in German"));
        assert_eq!(r.injected_context[0].citations[0].label, id);
        // No stamp at all: degraded, never an error.
        let r = b
            .on_request(tonic::Request::new(hook(None)))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(r.disposition, HookDisposition::Degraded as i32);
        assert!(r.injected_context.is_empty() && r.error.is_none());
    }

    #[tokio::test]
    async fn refusals_are_tool_errors_with_the_memory_prefixes() {
        let (b, _d) = broker();
        let secret = invoke(
            &b,
            request(
                "remember",
                json!({"text": "My key is sk-live1234567890abcdefghij", "category": "fact", "scope": "personal"}),
                "",
            ),
        )
        .await;
        assert_eq!(
            secret.error.unwrap().message,
            "memory_refused: no secrets (locked rule)"
        );
        let triggered = invoke(
            &b,
            request(
                "remember",
                json!({"text": "x", "category": "preference", "scope": "personal"}),
                "broker:vam.schedule",
            ),
        )
        .await;
        assert!(triggered
            .error
            .unwrap()
            .message
            .starts_with("memory_scope_refused:"));
        let unknown = invoke(&b, request("nope", json!({}), "")).await;
        assert!(unknown
            .error
            .unwrap()
            .message
            .starts_with("memory_bad_request:"));
        // No caller context at all: refused, never served.
        let mut bare = request(
            "remember",
            json!({"text": "x", "category": "preference", "scope": "personal"}),
            "",
        );
        bare.caller_context = None;
        assert!(invoke(&b, bare)
            .await
            .error
            .unwrap()
            .message
            .starts_with("memory_scope_refused:"));
        // The idempotency key of the Invoke is honoured.
        let mut a = request(
            "remember",
            json!({"text": "keyed", "category": "preference", "scope": "personal"}),
            "",
        );
        a.idempotency_key = "k1".into();
        let first = text(&invoke(&b, a.clone()).await);
        let second = text(&invoke(&b, a).await);
        assert_eq!(first, second);
    }

    // The proto Struct carries numbers as f64, so the counts read back as 7.0.
    // ---- embeddings (M9) ----

    use crate::embed::testing::{config, stub, Fake, Mode};
    use crate::embed::{OpenAiEmbedder, TIMEOUT};

    fn embedding_broker(fake: Arc<Fake>) -> (MemoryBroker, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = test_store(dir.path());
        let embedder: Arc<dyn crate::embed::Embedder> = fake;
        (
            MemoryBroker::with_embedding(store, Rules::default(), Some((config(64), embedder))),
            dir,
        )
    }

    fn with_key(mut req: InvokeRequest, key: &str) -> InvokeRequest {
        req.resolved_secrets
            .insert("embedding-api-key".into(), key.into());
        req
    }

    fn output(r: &ToolResult) -> Value {
        struct_to_json(r.output.as_ref().expect("an answer"))
    }

    fn save_req(text: &str) -> InvokeRequest {
        request(
            "remember",
            json!({"text": text, "category": "preference", "scope": "personal"}),
            "",
        )
    }

    /// The mock, which stops at a message with `waits` in it until the test lets it go.
    struct Stops {
        entered: std::sync::mpsc::Sender<()>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl Embedder for Stops {
        fn embed(
            &self,
            key: Option<&str>,
            texts: &[String],
            limit: std::time::Duration,
        ) -> Result<crate::embed::Embedded, crate::embed::EmbedFail> {
            if texts.iter().any(|t| t.contains("waits")) {
                self.entered.send(()).unwrap();
                self.release.lock().unwrap().recv().unwrap();
            }
            crate::embed::MockEmbedder::new(64).embed(key, texts, limit)
        }
    }

    #[test]
    fn other_calls_go_on_while_suggest_waits() {
        use std::sync::mpsc::channel;
        let patience = std::time::Duration::from_secs(10);
        let (entered, is_in) = channel();
        let (release, held) = channel();
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = test_store(dir.path());
        let stops = Stops {
            entered,
            release: Mutex::new(held),
        };
        let b = MemoryBroker::with_embedding(
            store,
            Rules::default(),
            Some((config(64), Arc::new(stops))),
        );
        b.run(&with_key(save_req("Client updates hold numbers"), "k"))
            .unwrap();

        let waiting = {
            let b = b.clone();
            let ask = request(
                "suggest",
                json!({"text": "waits for client updates numbers"}),
                "",
            );
            std::thread::spawn(move || b.run(&with_key(ask, "k")))
        };
        is_in.recv_timeout(patience).expect("suggest embeds");
        let (done, other) = channel();
        {
            let b = b.clone();
            std::thread::spawn(move || done.send(b.run(&save_req("Lunch is vegetarian"))));
        }
        let saved = other.recv_timeout(patience);
        release.send(()).unwrap();
        saved.expect("a save goes on while suggest waits").unwrap();
        let out = waiting.join().unwrap().unwrap();
        assert_eq!(out["facts"].as_array().unwrap().len(), 1, "{out}");
        assert_eq!(out["usage"].as_array().unwrap().len(), 1, "{out}");
    }

    #[test]
    fn suggest_refuses_when_cleanup_began_while_it_waited() {
        use std::sync::mpsc::channel;
        let patience = std::time::Duration::from_secs(10);
        let (entered, is_in) = channel();
        let (release, held) = channel();
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = test_store(dir.path());
        let stops = Stops {
            entered,
            release: Mutex::new(held),
        };
        let b = MemoryBroker::with_embedding(
            store,
            Rules::default(),
            Some((config(64), Arc::new(stops))),
        );
        b.run(&with_key(save_req("Client updates hold numbers"), "k"))
            .unwrap();

        let ask = request(
            "suggest",
            json!({"text": "waits for client updates numbers"}),
            "",
        );
        let tenant = Caller::from_context(ask.caller_context.as_ref()).tenant;
        let waiting = {
            let b = b.clone();
            std::thread::spawn(move || b.run(&with_key(ask, "k")))
        };
        is_in.recv_timeout(patience).expect("suggest embeds");
        b.at_work().insert(tenant);
        release.send(()).unwrap();
        assert_eq!(waiting.join().unwrap().unwrap_err(), ToolError::at_work());
    }

    #[tokio::test]
    async fn usage_lists_one_entry_per_request() {
        let fake = Arc::new(Fake::new(64));
        *fake.tokens.lock().unwrap() = Some(7);
        let (b, _d) = embedding_broker(fake.clone());
        // remember: one request, its tokens.
        let r = invoke(&b, with_key(save_req("I drive a red car to work"), "k1")).await;
        let out = output(&r);
        assert!(out["result"].as_str().unwrap().starts_with("Remembered f_"));
        assert_eq!(out["usage"], json!([{"input_tokens": 7.0}]));
        // recall: one request for the query, on success...
        let recall = |q: &str| {
            with_key(
                request("recall", json!({"scope": "personal", "query": q}), ""),
                "k1",
            )
        };
        let out = output(&invoke(&b, recall("automobile colour")).await);
        assert_eq!(out["facts"].as_array().unwrap().len(), 1);
        assert_eq!(out["usage"], json!([{"input_tokens": 7.0}]));
        // ...and on fallback: the request was sent and failed, so one entry of 0.
        fake.set(Mode::Fail);
        let out = output(&invoke(&b, recall("car")).await);
        assert_eq!(out["facts"].as_array().unwrap().len(), 1, "keyword answer");
        assert_eq!(out["usage"], json!([{"input_tokens": 0.0}]));
        // A save with backfill is still one request: one entry.
        fake.set(Mode::Ok);
        let out = output(&invoke(&b, with_key(save_req("I like green tea"), "k1")).await);
        assert_eq!(out["usage"], json!([{"input_tokens": 7.0}]));
        assert_eq!(fake.request_count(), 4);
    }

    #[tokio::test]
    async fn no_request_no_usage_key() {
        let fake = Arc::new(Fake::new(64));
        let (b, _d) = embedding_broker(fake.clone());
        // No key: nothing is sent, no usage key, the save and the answer are as before.
        let out = output(&invoke(&b, save_req("I drive a red car")).await);
        assert!(out.get("usage").is_none(), "{out}");
        let out = output(
            &invoke(
                &b,
                request("recall", json!({"scope": "personal", "query": "car"}), ""),
            )
            .await,
        );
        assert!(out.get("usage").is_none());
        // A key but no vectors yet in the scope: the recall sends nothing either.
        let out = output(
            &invoke(
                &b,
                with_key(
                    request("recall", json!({"scope": "personal", "query": "car"}), ""),
                    "k1",
                ),
            )
            .await,
        );
        assert!(out.get("usage").is_none());
        // A forget, a duplicate and a refusal send nothing.
        let forget = request("remember", json!({"forget": "f_nope"}), "");
        assert!(invoke(&b, with_key(forget, "k1")).await.error.is_some());
        assert_eq!(fake.request_count(), 0);
        // A broker with no embedding at all never has a usage key, key or not.
        let (plain, _d2) = broker();
        let out = output(&invoke(&plain, with_key(save_req("I drive a red car"), "k1")).await);
        assert!(out.get("usage").is_none());
    }

    #[tokio::test]
    async fn the_http_embedder_runs_on_the_broker_blocking_thread() {
        // The real request path, against a local stub: `invoke` runs it on a blocking thread.
        let body = json!({
            "data": [{"index": 0, "embedding": vec![0.5f64; 64]}],
            "usage": {"prompt_tokens": 9}
        })
        .to_string();
        let (url, seen) = stub(200, Some(body));
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = test_store(dir.path());
        let embedder: Arc<dyn crate::embed::Embedder> =
            Arc::new(OpenAiEmbedder::new(&url, "text-embedding-3-small", TIMEOUT).unwrap());
        let b = MemoryBroker::with_embedding(store, Rules::default(), Some((config(64), embedder)));
        let out = output(&invoke(&b, with_key(save_req("I drive a red car"), "sk-live-xyz")).await);
        assert_eq!(out["usage"], json!([{"input_tokens": 9.0}]));
        let seen = seen.join().unwrap();
        let auth = seen
            .headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .unwrap();
        assert_eq!(auth.1, "Bearer sk-live-xyz");
        assert_eq!(seen.body["input"], json!(["I drive a red car"]));
    }

    #[tokio::test]
    async fn ingest_embeds_the_episode_like_a_save() {
        let fake = Arc::new(Fake::new(64));
        let (b, _d) = embedding_broker(fake.clone());
        let mut req = request(
            "ingest",
            json!({"text": "My sister Mia paints watercolours", "said_at": "2025-12-30T10:00:00Z"}),
            "",
        );
        req.idempotency_key = "ingest:run1".into();
        let out = output(&invoke(&b, with_key(req.clone(), "k1")).await);
        assert!(out["result"].as_str().unwrap().starts_with("Ingested f_"));
        assert_eq!(out["usage"].as_array().unwrap().len(), 1);
        // A retry answers the stored result and sends nothing.
        let again = output(&invoke(&b, with_key(req, "k1")).await);
        assert_eq!(again["result"], out["result"]);
        assert!(again.get("usage").is_none());
        assert_eq!(fake.request_count(), 1);
        // Found by meaning: nothing of the query is in the episode.
        let found = output(
            &invoke(
                &b,
                with_key(
                    request(
                        "recall",
                        json!({"scope": "personal", "query": "sibling painting"}),
                        "",
                    ),
                    "k1",
                ),
            )
            .await,
        );
        assert_eq!(
            found["facts"].as_array().unwrap().len(),
            0,
            "no shared concept: no hit"
        );
    }
}
