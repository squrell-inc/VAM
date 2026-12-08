//! The `HostedBroker`: accepts `Register`, lists both tools from the rules in force and runs
//! `remember` and `recall`. Scope ids come from the host-stamped `CallerContext` only.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use vam_spec::v1::hosted_broker_server::HostedBroker;
use vam_spec::v1::{
    ErrorStatus, HookDisposition, InvokeRequest, InvokeResponse, ListToolsRequest,
    ListToolsResponse, OnCompleteRequest, OnCompleteResponse, OnPausedRequest, OnPausedResponse,
    OnRequestRequest, OnRequestResponse, OnResponseRequest, OnResponseResponse, RegisterRequest,
    RegisterResponse, ToolResult, VamErrorCode,
};

use crate::brief::{self, Brief};
use crate::error::ToolError;
use crate::gate::Caller;
use crate::ingest::{self, IngestCall};
use crate::recall::{self, RecallCall};
use crate::remember::{self, RememberCall};
use crate::rules::Rules;
use crate::store::Store;
use crate::tools;

struct Inner {
    store: Store,
    rules: Rules,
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
        Self {
            inner: Arc::new(Inner {
                store,
                rules,
                serial: Mutex::new(()),
            }),
        }
    }

    pub fn rules(&self) -> &Rules {
        &self.inner.rules
    }

    /// Run one Invoke to its answer JSON. Blocking (SQLite): call from a blocking thread.
    pub fn run(&self, req: &InvokeRequest) -> Result<Value, ToolError> {
        let inner = &self.inner;
        let caller = Caller::from_context(req.caller_context.as_ref());
        let args = req
            .args
            .as_ref()
            .map(struct_to_json)
            .unwrap_or_else(|| json!({}));
        let _one_at_a_time = inner.serial.lock().unwrap_or_else(|p| p.into_inner());
        match req.tool_name.as_str() {
            tools::REMEMBER => remember::remember(
                &inner.store,
                &inner.rules,
                &RememberCall {
                    caller: &caller,
                    args: &args,
                    run_id: &req.run_id,
                    idempotency_key: &req.idempotency_key,
                },
            )
            .map(|answer| json!({ "result": answer })),
            tools::RECALL => recall::recall(
                &inner.store,
                &inner.rules,
                &RecallCall {
                    caller: &caller,
                    args: &args,
                },
            ),
            tools::INGEST => ingest::ingest(
                &inner.store,
                &inner.rules,
                &IngestCall {
                    caller: &caller,
                    args: &args,
                    run_id: &req.run_id,
                    idempotency_key: &req.idempotency_key,
                },
            )
            .map(|answer| json!({ "result": answer })),
            _ => Err(ToolError::bad_request("unknown tool")),
        }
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
            let _one_at_a_time = inner.serial.lock().unwrap_or_else(|p| p.into_inner());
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
    async fn list_tools_answers_all_three() {
        let (b, _d) = broker();
        let r = b
            .list_tools(tonic::Request::new(ListToolsRequest::default()))
            .await
            .unwrap()
            .into_inner();
        let names: Vec<_> = r.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["remember", "recall", "ingest"]);
        assert!(r.tools[0].description.contains("Allowed categories"));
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
}
