//! Local API 서버가 부르는 기능 경계입니다 (Spec §17). 서버는 연결·인증·구독 전달을 맡고,
//! 메서드 처리는 Phase 0 실행 감독기 또는 Phase 1 Core([`super::Phase1Api`])가 맡습니다.
use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use serde_json::{Value, json};
use telos_schema::{
    JournalEntry, ProviderEvent,
    api::{
        ApiError, ApiErrorCode, ApiMethod, ConnectionScope, JournalSubscribeParams, RunRef,
        RunsCancelParams, RunsStartParams,
    },
};

use crate::execution::{ExecutionSupervisor, api_error};

pub type EventStream = BoxStream<'static, Result<ProviderEvent, ApiError>>;
pub type JournalStream = BoxStream<'static, Result<JournalEntry, ApiError>>;

#[async_trait]
pub trait ApiBackend: Send + Sync + 'static {
    /// 이 연결이 쓰는 `protocolVersion`입니다.
    fn protocol_version(&self) -> &'static str;
    fn project_id(&self) -> &str;
    fn host_id(&self) -> &str;
    /// 프로젝트 토큰이 아닌 자격을 확인합니다. Run 범위 Task MCP 자격이면 그 Run ID를 돌려줍니다 (§9.2).
    fn task_mcp_run(&self, _token: &str) -> Option<String> {
        None
    }
    /// 구독을 뺀 메서드를 처리합니다. 범위 검사는 서버가 먼저 합니다.
    async fn call(
        &self,
        scope: &ConnectionScope,
        method: ApiMethod,
        params: Value,
    ) -> Result<Value, ApiError>;
    fn subscribe_run(&self, run_id: &str, after_sequence: u64) -> Result<EventStream, ApiError>;
    fn subscribe_journal(
        &self,
        _params: JournalSubscribeParams,
    ) -> Result<JournalStream, ApiError> {
        Err(unsupported())
    }
}

pub(crate) fn unsupported() -> ApiError {
    api_error(
        ApiErrorCode::UnsupportedMethod,
        "method is not implemented yet",
    )
}

pub(crate) fn invalid_params() -> ApiError {
    api_error(ApiErrorCode::InvalidRequest, "invalid method parameters")
}

pub(crate) fn serialized<T: serde::Serialize>(value: T) -> Result<Value, ApiError> {
    serde_json::to_value(value)
        .map_err(|_| api_error(ApiErrorCode::Internal, "response serialization failed"))
}

pub(crate) fn params<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ApiError> {
    serde_json::from_value(value).map_err(|_| invalid_params())
}

/// 서버에 넘길 수 있는 처리기입니다. Phase 0 실행 감독기는 [`Phase0Api`]로 감쌉니다.
pub trait IntoApiBackend {
    fn into_backend(self) -> Arc<dyn ApiBackend>;
}

impl<T: ApiBackend> IntoApiBackend for Arc<T> {
    fn into_backend(self) -> Arc<dyn ApiBackend> {
        self
    }
}

impl IntoApiBackend for Arc<ExecutionSupervisor> {
    fn into_backend(self) -> Arc<dyn ApiBackend> {
        Arc::new(Phase0Api(self))
    }
}

/// Phase 0 실행 감독기(API `0.2`). Phase 0 운영자 정책(`serve --policy`)과 그 시험이 씁니다.
pub struct Phase0Api(pub Arc<ExecutionSupervisor>);

#[async_trait]
impl ApiBackend for Phase0Api {
    fn protocol_version(&self) -> &'static str {
        telos_schema::api::API_PROTOCOL_VERSION
    }
    fn project_id(&self) -> &str {
        self.0.project_id()
    }
    fn host_id(&self) -> &str {
        self.0.host_id()
    }
    async fn call(
        &self,
        _scope: &ConnectionScope,
        method: ApiMethod,
        value: Value,
    ) -> Result<Value, ApiError> {
        match method {
            ApiMethod::Health if value == json!({}) => serialized(self.0.health()),
            ApiMethod::Health => Err(invalid_params()),
            ApiMethod::RunsStart => {
                let p: RunsStartParams = params(value)?;
                self.0.start(p).await.and_then(serialized)
            }
            ApiMethod::RunsInspect => {
                let p: RunRef = params(value)?;
                self.0.inspect(&p.run_id).and_then(serialized)
            }
            ApiMethod::RunsCancel => {
                let p: RunsCancelParams = params(value)?;
                self.0.cancel(&p.run_id).await.and_then(serialized)
            }
            _ => Err(unsupported()),
        }
    }
    fn subscribe_run(&self, run_id: &str, after_sequence: u64) -> Result<EventStream, ApiError> {
        self.0.subscribe(run_id, after_sequence)
    }
}
