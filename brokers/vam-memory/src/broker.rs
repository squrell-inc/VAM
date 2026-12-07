//! The `HostedBroker` stub: accepts `Register`, lists both tools and refuses every `Invoke`.

use vam_spec::v1::hosted_broker_server::HostedBroker;
use vam_spec::v1::{
    ErrorStatus, HookDisposition, InvokeRequest, InvokeResponse, ListToolsRequest,
    ListToolsResponse, OnCompleteRequest, OnCompleteResponse, OnPausedRequest, OnPausedResponse,
    OnRequestRequest, OnRequestResponse, OnResponseRequest, OnResponseResponse, RegisterRequest,
    RegisterResponse, ToolResult, VamErrorCode,
};

use crate::tools;

/// What every Invoke answers until the tools are built.
pub const NOT_BUILT: &str = "memory_unavailable: not built";

#[derive(Clone, Default)]
pub struct MemoryBroker;

impl MemoryBroker {
    pub fn new() -> Self {
        Self
    }
}

fn refusal() -> InvokeResponse {
    InvokeResponse {
        result: Some(ToolResult {
            output: None,
            error: Some(ErrorStatus {
                code: VamErrorCode::Unimplemented as i32,
                message: NOT_BUILT.to_string(),
                retryable: false,
                details: vec![],
            }),
        }),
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
            tools: tools::tool_specs(),
        }))
    }

    async fn invoke(
        &self,
        _request: tonic::Request<InvokeRequest>,
    ) -> Result<tonic::Response<InvokeResponse>, tonic::Status> {
        Ok(tonic::Response::new(refusal()))
    }

    async fn on_request(
        &self,
        _request: tonic::Request<OnRequestRequest>,
    ) -> Result<tonic::Response<OnRequestResponse>, tonic::Status> {
        Ok(tonic::Response::new(OnRequestResponse {
            error: None,
            injected_context: vec![],
            disposition: HookDisposition::Ok as i32,
        }))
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

    #[tokio::test]
    async fn list_tools_answers_both() {
        let r = MemoryBroker::new()
            .list_tools(tonic::Request::new(ListToolsRequest::default()))
            .await
            .unwrap()
            .into_inner();
        let names: Vec<_> = r.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["remember", "recall"]);
    }

    #[tokio::test]
    async fn every_invoke_is_refused() {
        let r = MemoryBroker::new()
            .invoke(tonic::Request::new(InvokeRequest::default()))
            .await
            .unwrap()
            .into_inner();
        let e = r.result.unwrap().error.unwrap();
        assert_eq!(e.message, NOT_BUILT);
    }
}
