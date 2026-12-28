//! Phase 1 Local API (PH1-HOST, Spec §17, H0 D13). 프로토콜 `1.0`이며 Phase 0(`0.2`)과 호환하지 않습니다.
//!
//! - 변경 요청(`plans.create`·`plans.message`·`plans.cancel`·`tasks.cancel`)은 멱등 키를 받습니다. 같은 키·같은 내용은
//!   처음 결과, 다른 내용은 `conflict`입니다. 기록은 저장소의 멱등 범위 `api`에 둡니다.
//! - 마스터 Turn은 오래 걸리므로 `plans.message`는 접수만 하고 뒤에서 실행합니다. Plan마다 한 번에 한 Turn입니다.
//!   결과는 Journal(`DecisionApplied`, 실패는 `Control`)로 알립니다.
//! - Daemon은 [`Phase1Api::start_auto_progress`]로 결정 집행 결과와 Worker 종료를 다음 Turn에 이어 줍니다(§4.2, OD-47).
//!   켜지 않으면 메시지 하나에 Turn 하나입니다.
//! - `plans.inspect`·`tasks.inspect`의 `cursor`는 상태를 읽기 전의 마지막 Journal 순서입니다. 그 커서부터 구독하면
//!   빠짐없이 이어집니다(이미 반영된 항목이 다시 올 수 있음).
//! - `tasks.tool`은 Task MCP 자격 연결에서만 받습니다. 도구 오류는 `ApiError.details`에 `TaskToolError`로 넣습니다.
//! - 개입(§17, UI-03): 마스터 질문(`ask_user`), 사용자가 결정할 승인 기록(§11.2), 응답 가능한 Provider 승인 요청(§4.3)을
//!   `interventions.list`로 보여 줍니다. Provider 요청의 ID는 `provider:<요청 ID>`입니다. 질문의 답과 승인 결정은 마스터 Turn으로
//!   알리고, 완료된 Task의 원본 Branch 반영 승인(`git-merge`)은 허용하면 반영한 뒤 그 결과를 알립니다. `human` 검증에 걸린 승인은 검증 판정까지 확정합니다.
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{Value, json};
use telos_schema::{
    AgentSelection, ApprovalActor, ApprovalAnswer, ApprovalKind, ApprovalState, ArtifactVersionRef,
    IdempotencyRecord, JournalKind, JournalScope, PlanStatus, TaskToolError, TaskToolErrorCode,
    ValidationJobStatus, ValidationKind,
    api::{
        AcceptedResult, ApiError, ApiErrorCode, ApiMethod, ArtifactsReadParams,
        ArtifactsReadResult, ComponentHealth, ConnectionScope, HealthResult, HealthStatus,
        Intervention, InterventionAnswer, InterventionKind, InterventionsAnswerParams,
        InterventionsListResult, JournalSubscribeParams, MAX_ARTIFACT_READ_BYTES, PlanRef,
        PlansCancelParams, PlansCreateParams, PlansCreateResult, PlansInspectResult,
        PlansMessageParams, PlansMessageResult, RnSendParams, RnSendResult, RnStatusResult, RunRef,
        RunsCancelParams, RunsCancelResult, RunsInspectResult, TaskRef, TasksCancelParams,
        TasksInspectResult, TasksToolParams,
    },
    args_digest,
};

use super::backend::{
    ApiBackend, EventStream, JournalStream, invalid_params, params, serialized, unsupported,
};
use crate::{
    artifact::ArtifactStore,
    execution::{api_error, new_id},
    integration::{Phase1Core, RnService},
    master::{
        AutoProgress, NextStep, PlanController, PlanDeps, PlanError, PlanSettings, PlanTurn,
        questions,
    },
    mcp::TaskMcpService,
    persistence::{StateWrite, Store, WriteBatch},
    scheduler::{Actor, Scheduler, SchedulerError},
    validation::ApprovalService,
};

/// Phase 1 API 프로토콜 버전입니다 (H0 D13).
pub const PHASE1_API_PROTOCOL_VERSION: &str = telos_schema::api::PHASE1_API_PROTOCOL_VERSION;
const IDEMPOTENCY_SCOPE: &str = "api";
const JOURNAL_PAGE: usize = 256;
const JOURNAL_POLL: Duration = Duration::from_millis(200);
const PROVIDER_PREFIX: &str = "provider:";
/// 자동 진행을 켠 Core가 실행·대기 기한을 확인하는 간격입니다 (§13.2).
const DEADLINE_CHECK: Duration = Duration::from_secs(5);
/// Core가 자동 진행을 멈추며 연 질문의 `decisionKey`
const AUTO_PROGRESS_KEY: &str = "core:auto-progress";

struct TurnMessage {
    controller: PlanController,
    message_id: String,
    text: String,
}

/// Plan 하나의 Turn 순서와 자동 진행 상태입니다. `running`인 동안 작업 하나만 이 Plan의 Turn을 실행합니다.
#[derive(Default)]
struct PlanTurns {
    messages: VecDeque<TurnMessage>,
    running: bool,
    /// 판단하는 사이에 Plan 상태가 바뀌었음
    dirty: bool,
    progress: AutoProgress,
}

pub struct Phase1Api {
    core: Arc<Phase1Core>,
    project_id: String,
    host_id: String,
    plan_settings: PlanSettings,
    /// Plan별 마스터 Turn 순서
    turns: Arc<Mutex<HashMap<String, PlanTurns>>>,
    /// 자동 진행을 켰을 때의 자기 참조. 없으면 메시지 하나에 Turn 하나입니다.
    auto: OnceLock<Weak<Self>>,
    stopping: AtomicBool,
    /// Daemon이 띄운 RN 연결 (§12.3). 없으면 `rn.status`는 연결 안 됨, `rn.send`는 `unavailable`입니다.
    rn: OnceLock<Arc<RnService>>,
}

fn from_rn(e: telos_rn_client::ClientError) -> ApiError {
    use telos_rn_client::ClientError as E;
    use telos_schema::rn::RnErrorCode as R;
    let code = match &e {
        E::Rejected(r) => match r.code {
            R::IdempotencyConflict => ApiErrorCode::Conflict,
            R::InvalidParams | R::Expired => ApiErrorCode::InvalidRequest,
            R::IdentityMismatch | R::Refused | R::Unauthenticated => ApiErrorCode::Forbidden,
            R::NotFound => ApiErrorCode::NotFound,
            _ => ApiErrorCode::Unavailable,
        },
        _ => ApiErrorCode::Unavailable,
    };
    api_error(code, &e.to_string())
}

fn store_error<E: std::fmt::Debug>(e: E) -> ApiError {
    api_error(
        ApiErrorCode::Internal,
        &format!("state access failed: {e:?}"),
    )
}

fn from_scheduler(e: SchedulerError) -> ApiError {
    let code = match &e {
        SchedulerError::NotFound { .. } => ApiErrorCode::NotFound,
        SchedulerError::Forbidden { .. } => ApiErrorCode::Forbidden,
        SchedulerError::IdempotencyConflict { .. } | SchedulerError::Conflict { .. } => {
            ApiErrorCode::Conflict
        }
        SchedulerError::InvalidTransition { .. } | SchedulerError::DependencyCycle { .. } => {
            ApiErrorCode::InvalidRequest
        }
        SchedulerError::LimitExceeded { .. } | SchedulerError::Unavailable { .. } => {
            ApiErrorCode::Unavailable
        }
        _ => ApiErrorCode::Internal,
    };
    api_error(code, &e.to_string())
}

fn from_tool(e: TaskToolError) -> ApiError {
    let code = match e.code {
        TaskToolErrorCode::Unauthenticated => ApiErrorCode::Unauthenticated,
        TaskToolErrorCode::OutOfScope => ApiErrorCode::Forbidden,
        TaskToolErrorCode::NotFound => ApiErrorCode::NotFound,
        TaskToolErrorCode::InvalidInput => ApiErrorCode::InvalidRequest,
        TaskToolErrorCode::IdempotencyConflict => ApiErrorCode::Conflict,
        TaskToolErrorCode::LimitExceeded
        | TaskToolErrorCode::Unsupported
        | TaskToolErrorCode::Unavailable => ApiErrorCode::Unavailable,
    };
    ApiError {
        code,
        message: e.message.clone(),
        details: serde_json::to_value(&e).ok(),
    }
}

/// Turn 하나를 실행해 결과를 Journal과 자동 진행 기억에 남깁니다.
async fn run_turn(
    turns: &Mutex<HashMap<String, PlanTurns>>,
    store: &dyn Store,
    message: TurnMessage,
) {
    let TurnMessage {
        controller,
        message_id,
        text,
    } = message;
    let plan_id = controller.plan_id().to_owned();
    let digest = || controller.state_json().map(|state| args_digest(&state));
    let result = async {
        let before = digest()?;
        let turn = controller.turn(&text).await?;
        Ok::<(PlanTurn, String, String), PlanError>((turn, before, digest()?))
    }
    .await;
    let payload = match &result {
        Ok((turn, ..)) => json!({
            "event": "master-turn-finished",
            "messageId": message_id,
            "runId": turn.run_id,
            "runStatus": turn.run_status,
        }),
        Err(error) => json!({
            "event": "master-turn-failed",
            "messageId": message_id,
            "error": format!("{error:?}"),
        }),
    };
    if let Some(plan) = turns.lock().unwrap().get_mut(&plan_id) {
        match &result {
            Ok((turn, before, after)) => plan.progress.turn_finished(before, after, turn),
            Err(error) => plan.progress.turn_failed(&format!("{error:?}")),
        }
    }
    let Value::Object(payload) = payload else {
        return;
    };
    let _ = store.apply(WriteBatch::new(vec![StateWrite::Journal {
        scope: JournalScope {
            plan_id: Some(plan_id),
            task_id: None,
            run_id: None,
        },
        kind: JournalKind::Control,
        payload,
    }]));
}

fn check_key(key: &str) -> Result<(), ApiError> {
    if key.is_empty() || key.len() > 256 {
        return Err(api_error(
            ApiErrorCode::InvalidRequest,
            "invalid idempotency key",
        ));
    }
    Ok(())
}

/// 표준 Base64(패딩 포함)입니다. `artifacts.read` 조각에 씁니다.
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

impl Phase1Api {
    pub fn new(core: Arc<Phase1Core>, project_id: String, plan_settings: PlanSettings) -> Self {
        let host_id = plan_settings.host_id.clone();
        Self {
            core,
            project_id,
            host_id,
            plan_settings,
            turns: Arc::default(),
            auto: OnceLock::new(),
            stopping: AtomicBool::new(false),
            rn: OnceLock::new(),
        }
    }

    /// Daemon이 띄운 RN을 붙입니다. 한 번만 붙일 수 있습니다.
    pub fn attach_rn(&self, rn: Arc<RnService>) {
        let _ = self.rn.set(rn);
    }

    /// `rn.status` (§12.1·§12.3, RN-02, COMM-01·08). 요청마다 지금 연결을 조회합니다(재시작 뒤 새 연결).
    async fn rn_status(&self) -> RnStatusResult {
        let Some(rn) = self.rn.get() else {
            return RnStatusResult {
                available: false,
                health: None,
                message: Some("RN is not configured for this core".into()),
            };
        };
        match rn.client() {
            Some(client) => client.rn_status().await,
            None => RnStatusResult {
                available: false,
                health: None,
                message: rn.component().detail,
            },
        }
    }

    /// `rn.send` (§12.2, RN-03, COMM-03·07, SAFE-11·14). 최초 접수 시각을 보내기 전에 저장하고, 같은 키의 재시도는
    /// 그 시각을 다시 써서 같은 기한·같은 Envelope가 되게 합니다. 접수는 실행 권한이나 Task 결과가 아닙니다.
    async fn rn_send(&self, p: RnSendParams) -> Result<Value, ApiError> {
        // 참조가 없을 때는 기존 Digest를 그대로 씁니다. 참조는 같은 키의 충돌 판정에 들어갑니다.
        let mut request = json!({"endpoint": p.endpoint, "text": p.text, "ttlSecs": p.ttl_secs});
        if !p.artifacts.is_empty() {
            request["artifacts"] = json!(p.artifacts);
        }
        let digest = args_digest(&request);
        if let Some(previous) = self.replay("rn.send", &p.idempotency_key, &digest)? {
            // 전달 상태는 바뀔 수 있으니 RN에 최신 Receipt를 묻고, 묻지 못하면 저장한 결과를 돌려줍니다.
            if let (Some(client), Ok(mut stored)) = (
                self.rn.get().and_then(|rn| rn.client()),
                serde_json::from_value::<RnSendResult>(previous.clone()),
            ) && let Ok(receipt) = client.status(&stored.message.message_id).await
            {
                stored.receipt = Some(receipt);
                return serialized(stored);
            }
            return Ok(previous);
        }
        if p.endpoint.host_id != self.host_id {
            return Err(api_error(
                ApiErrorCode::Forbidden,
                "rn.send only reaches endpoints on this host",
            ));
        }
        self.check_message_artifacts(&p.artifacts)?;
        let client = self
            .rn
            .get()
            .and_then(|rn| rn.client())
            .ok_or_else(|| api_error(ApiErrorCode::Unavailable, "RN is not connected"))?;
        let admitted_ms = match self.replay("rn.send.admitted", &p.idempotency_key, &digest)? {
            Some(record) => record
                .get("admittedAtMs")
                .and_then(Value::as_u64)
                .ok_or_else(|| store_error("admission record has no admittedAtMs"))?,
            None => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(store_error)?
                    .as_millis() as u64;
                self.remember(
                    "rn.send.admitted",
                    &p.idempotency_key,
                    &digest,
                    &json!({"admittedAtMs": now}),
                )?;
                now
            }
        };
        let admitted_at = UNIX_EPOCH + Duration::from_millis(admitted_ms);
        let result = client.rn_send(&p, admitted_at).await.map_err(from_rn)?;
        let value = serialized(result)?;
        self.remember("rn.send", &p.idempotency_key, &digest, &value)?;
        Ok(value)
    }

    /// 메시지는 Artifact 내용이 아니라 이 프로젝트에 있는 Version의 참조만 싣습니다 (COMM-10, §10·§12.2).
    fn check_message_artifacts(&self, refs: &[ArtifactVersionRef]) -> Result<(), ApiError> {
        if refs.len() > telos_schema::api::MAX_RN_ARTIFACT_REFS {
            return Err(api_error(
                ApiErrorCode::InvalidRequest,
                "too many Artifact references in one message",
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for target in refs {
            if !seen.insert((&target.artifact_id, &target.version_id)) {
                return Err(api_error(
                    ApiErrorCode::InvalidRequest,
                    "duplicate Artifact reference",
                ));
            }
            if self
                .core
                .store
                .artifact_version(target)
                .map_err(store_error)?
                .is_none()
            {
                return Err(api_error(
                    ApiErrorCode::NotFound,
                    "unknown Artifact Version",
                ));
            }
        }
        Ok(())
    }

    pub fn core(&self) -> &Arc<Phase1Core> {
        &self.core
    }

    /// Provider 승인 요청이 들어오면, 마스터가 결정할 수 있는 행위일 때 그 Plan의 마스터 Turn을 시작합니다 (§4.3, SB-27).
    /// 사용자 전용 요청은 `interventions.list`로만 알립니다. API가 사라지면 감시도 끝납니다.
    pub fn watch_provider_approvals(api: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let mut requests = api.core.host.subscribe_approvals();
        let weak = Arc::downgrade(api);
        tokio::spawn(async move {
            loop {
                let pending = match requests.recv().await {
                    Ok(pending) => pending,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                };
                let Some(api) = weak.upgrade() else {
                    return;
                };
                let approvable = api
                    .core
                    .policy
                    .permissions()
                    .is_ok_and(|p| p.is_master_approvable(&pending.request.action));
                if !approvable {
                    continue;
                }
                let (Ok(controller), Ok(message_id)) =
                    (api.controller(&pending.plan_id), new_id("message"))
                else {
                    continue;
                };
                let target = pending.request.target.as_deref().unwrap_or("-");
                // 절대 시각만 주면 마스터가 현지 날짜와 비교해 지난 기한으로 오해한 사례가 있어 남은 시간을 함께 적습니다.
                let minutes = crate::validation::time::parse(&pending.expires_at)
                    .map(|deadline| {
                        deadline.saturating_sub(crate::validation::time::now_secs()) / 60
                    })
                    .unwrap_or_default();
                let text = format!(
                    "Provider approval request {} from task {} asks for {} on {target}: {}. \
                     It is pending now and expires in about {minutes} minutes ({} UTC). \
                     Answer it with answer_action, or use ask_user if the user should decide.",
                    pending.request.request_id,
                    pending.task_id,
                    pending.request.action,
                    pending.request.summary,
                    pending.expires_at,
                );
                api.spawn_turn(controller, message_id, text, false);
            }
        })
    }

    /// 결정 집행 결과와 Worker·검증 종료를 다음 마스터 Turn으로 이어 줍니다 (§4.2, OD-47). 실행·대기 기한도 함께 확인합니다.
    /// 이 호출 뒤에 메시지를 받은 Plan만 이어 갑니다. Core가 다시 시작한 뒤의 기존 Plan은 사용자가 메시지를 보내면 이어집니다.
    pub fn start_auto_progress(api: &Arc<Self>) -> Result<tokio::task::JoinHandle<()>, ApiError> {
        let mut cursor = api.core.store.last_sequence().map_err(store_error)?;
        let weak = Arc::downgrade(api);
        let _ = api.auto.set(weak.clone());
        Ok(tokio::spawn(async move {
            let mut checked = tokio::time::Instant::now();
            loop {
                tokio::time::sleep(JOURNAL_POLL).await;
                let Some(api) = weak.upgrade() else {
                    return;
                };
                if api.stopping.load(Ordering::SeqCst) {
                    return;
                }
                if checked.elapsed() >= DEADLINE_CHECK {
                    let _ = api.core.scheduler.enforce_deadlines().await;
                    checked = tokio::time::Instant::now();
                }
                match api.core.store.journal_after(None, cursor, JOURNAL_PAGE) {
                    Ok(Some(entries)) => {
                        let mut changed: Vec<String> = Vec::new();
                        for entry in entries {
                            cursor = entry.sequence;
                            if let Some(plan_id) = entry.scope.plan_id
                                && !changed.contains(&plan_id)
                            {
                                changed.push(plan_id);
                            }
                        }
                        for plan_id in changed {
                            api.wake(&plan_id);
                        }
                    }
                    // 읽지 않은 항목이 정리됐으면 지금부터 보고, 아는 Plan을 모두 다시 판단합니다.
                    Ok(None) => {
                        cursor = api.core.store.last_sequence().unwrap_or(cursor);
                        let known: Vec<String> =
                            api.turns.lock().unwrap().keys().cloned().collect();
                        for plan_id in known {
                            api.wake(&plan_id);
                        }
                    }
                    Err(_) => {}
                }
            }
        }))
    }

    /// 새 마스터 Turn을 더 시작하지 않습니다. Daemon이 Run을 취소하기 전에 부릅니다.
    pub fn stop_auto_progress(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    /// 이 Core가 진행 중인 Plan의 상태가 바뀌었으니 다시 판단합니다.
    fn wake(&self, plan_id: &str) {
        let mut turns = self.turns.lock().unwrap();
        let Some(plan) = turns.get_mut(plan_id) else {
            return;
        };
        if plan.running {
            plan.dirty = true;
        } else {
            plan.running = true;
            self.spawn_worker(plan_id.to_owned());
        }
    }

    /// 사용자가 결정했으니 이 Plan을 이어서 진행합니다. Core가 다시 시작해 잊은 Plan도 다시 맡습니다.
    fn resume(&self, plan_id: &str) {
        self.turns
            .lock()
            .unwrap()
            .entry(plan_id.to_owned())
            .or_default()
            .progress
            .user_input();
        self.wake(plan_id);
    }

    fn deps(&self) -> PlanDeps {
        self.core.plan_deps()
    }

    fn settings_for(&self, master: Option<AgentSelection>) -> PlanSettings {
        let mut settings = self.plan_settings.clone();
        if let Some(master) = master {
            settings.master = master;
        }
        settings
    }

    /// 멱등 기록을 봅니다. 같은 Digest면 처음 결과를 돌려줍니다.
    fn replay(&self, method: &str, key: &str, digest: &str) -> Result<Option<Value>, ApiError> {
        check_key(key)?;
        match self
            .core
            .store
            .idempotency(IDEMPOTENCY_SCOPE, &format!("{method}:{key}"))
            .map_err(store_error)?
        {
            None => Ok(None),
            Some(r) if r.payload_digest == digest => Ok(Some(Value::Object(r.result))),
            Some(_) => Err(api_error(
                ApiErrorCode::Conflict,
                "the idempotency key was used with different parameters",
            )),
        }
    }

    fn remember(
        &self,
        method: &str,
        key: &str,
        digest: &str,
        result: &Value,
    ) -> Result<(), ApiError> {
        let Value::Object(result) = result.clone() else {
            return Ok(());
        };
        self.core
            .store
            .apply(WriteBatch::new(vec![StateWrite::Idempotency {
                record: IdempotencyRecord {
                    scope: IDEMPOTENCY_SCOPE.into(),
                    key: format!("{method}:{key}"),
                    payload_digest: digest.to_owned(),
                    result,
                    created_at: crate::integration::timestamp(),
                },
            }]))
            .map(|_| ())
            .map_err(store_error)
    }

    /// 마스터 Turn을 뒤에서 실행합니다. 실패는 Journal `Control`로 남깁니다. `from_user`는 사용자가 보낸 입력인지입니다.
    fn spawn_turn(
        &self,
        controller: PlanController,
        message_id: String,
        text: String,
        from_user: bool,
    ) {
        let plan_id = controller.plan_id().to_owned();
        let mut turns = self.turns.lock().unwrap();
        let plan = turns.entry(plan_id.clone()).or_default();
        if from_user {
            plan.progress.user_input();
        }
        plan.messages.push_back(TurnMessage {
            controller,
            message_id,
            text,
        });
        if !plan.running {
            plan.running = true;
            self.spawn_worker(plan_id);
        }
    }

    /// `running`을 켠 쪽만 부릅니다.
    fn spawn_worker(&self, plan_id: String) {
        let turns = self.turns.clone();
        let store = self.core.store.clone();
        let auto = self.auto.get().cloned();
        tokio::spawn(async move {
            loop {
                let message = {
                    let mut turns = turns.lock().unwrap();
                    let Some(plan) = turns.get_mut(&plan_id) else {
                        return;
                    };
                    plan.dirty = false;
                    let message = plan.messages.pop_front();
                    if message.is_none() && auto.is_none() {
                        plan.running = false;
                        return;
                    }
                    message
                };
                if let Some(message) = message {
                    run_turn(&turns, store.as_ref(), message).await;
                    continue;
                }
                let next = match auto.as_ref().and_then(Weak::upgrade) {
                    Some(api) if !api.stopping.load(Ordering::SeqCst) => {
                        api.next_turn(&plan_id).await
                    }
                    _ => Ok(None),
                };
                let mut turns = turns.lock().unwrap();
                let Some(plan) = turns.get_mut(&plan_id) else {
                    return;
                };
                match next {
                    Ok(Some(message)) => plan.messages.push_back(message),
                    Ok(None) if plan.dirty || !plan.messages.is_empty() => {}
                    // 상태를 읽지 못하면 멈춥니다. 다음 변경이나 메시지 때 다시 판단합니다.
                    Ok(None) | Err(_) if plan.messages.is_empty() => {
                        plan.running = false;
                        return;
                    }
                    _ => {}
                }
            }
        });
    }

    /// 다음 자동 Turn입니다. 기다릴 일만 있거나 사용자에게 물었으면 `None`입니다.
    async fn next_turn(&self, plan_id: &str) -> Result<Option<TurnMessage>, ApiError> {
        let controller = self.controller(plan_id)?;
        // 완료된 Task의 원본 반영을 먼저 처리합니다 (§10, OD-48). 닫힌 Plan에는 새로 묻지 않습니다.
        let active = controller.status().map_err(store_error)? == PlanStatus::Active;
        let news = self
            .core
            .merges
            .advance(plan_id, active)
            .await
            .map_err(store_error)?;
        if let Some(plan) = self.turns.lock().unwrap().get_mut(plan_id) {
            plan.progress.note(news);
        }
        let view = controller.view().await.map_err(store_error)?;
        let step = self
            .turns
            .lock()
            .unwrap()
            .get_mut(plan_id)
            .map(|plan| plan.progress.next(&view));
        match step {
            Some(NextStep::Turn(text)) => Ok(Some(TurnMessage {
                controller,
                message_id: new_id("message")?,
                text,
            })),
            Some(NextStep::Ask(payload)) => {
                questions::open(
                    self.core.store.as_ref(),
                    plan_id,
                    &payload,
                    AUTO_PROGRESS_KEY,
                )
                .map_err(store_error)?;
                Ok(None)
            }
            Some(NextStep::Wait) | None => Ok(None),
        }
    }

    fn controller(&self, plan_id: &str) -> Result<PlanController, ApiError> {
        PlanController::open(self.deps(), self.plan_settings.clone(), plan_id).map_err(
            |e| match e {
                crate::master::PlanError::NotFound(_) => {
                    api_error(ApiErrorCode::NotFound, "unknown Plan")
                }
                other => store_error(other),
            },
        )
    }

    fn health(&self) -> HealthResult {
        let mut components = vec![
            ComponentHealth {
                name: "persistence".into(),
                status: HealthStatus::Ok,
                detail: None,
            },
            ComponentHealth {
                name: "scheduler".into(),
                status: HealthStatus::Ok,
                detail: None,
            },
            ComponentHealth {
                name: "task-mcp".into(),
                status: if self.core.task_mcp.is_some() {
                    HealthStatus::Ok
                } else {
                    HealthStatus::Unavailable
                },
                detail: None,
            },
        ];
        if let Some(rn) = self.rn.get() {
            components.push(rn.component());
        }
        let agents = self.core.catalog.agents();
        for agent in &agents {
            components.push(ComponentHealth {
                name: format!("provider:{}", agent.provider),
                status: HealthStatus::Ok,
                detail: Some(agent.cli_version.clone()),
            });
        }
        HealthResult {
            status: if agents.is_empty() {
                HealthStatus::Degraded
            } else {
                HealthStatus::Ok
            },
            server_version: env!("CARGO_PKG_VERSION").into(),
            components,
        }
    }

    async fn plans_create(&self, p: PlansCreateParams) -> Result<Value, ApiError> {
        let digest =
            args_digest(&json!({"goal": p.goal, "constraints": p.constraints, "master": p.master}));
        if let Some(previous) = self.replay("plans.create", &p.idempotency_key, &digest)? {
            return Ok(previous);
        }
        if p.goal.trim().is_empty() {
            return Err(invalid_params());
        }
        let plan_id = format!(
            "plan-{}",
            &args_digest(&json!({"key": p.idempotency_key}))["sha256:".len()..][..16]
        );
        let controller = PlanController::create(
            self.deps(),
            self.settings_for(p.master.clone()),
            &plan_id,
            &p.goal,
            p.constraints.clone(),
        )
        .await
        .map_err(|e| match e {
            PlanError::NotPermitted { role, denial } => ApiError {
                code: ApiErrorCode::Forbidden,
                message: format!("the {role} cannot run: {}", denial.message),
                details: Some(json!({
                    "kind": "permission",
                    "role": role,
                    "setting": denial.setting,
                    "value": denial.value,
                })),
            },
            other => store_error(other),
        })?;
        let result = serialized(PlansCreateResult {
            plan_id: plan_id.clone(),
            master_task_id: PlanController::master_task_id(&plan_id),
        })?;
        self.remember("plans.create", &p.idempotency_key, &digest, &result)?;
        // 첫 Turn: 마스터가 목표를 보고 Task를 계획합니다 (§4.1).
        let message_id = new_id("message")?;
        self.spawn_turn(
            controller,
            message_id,
            "Plan the work for the goal and create the first tasks.".into(),
            true,
        );
        Ok(result)
    }

    async fn plans_message(&self, p: PlansMessageParams) -> Result<Value, ApiError> {
        let digest = args_digest(&json!({"planId": p.plan_id, "text": p.text}));
        if let Some(previous) = self.replay("plans.message", &p.idempotency_key, &digest)? {
            return Ok(previous);
        }
        let controller = self.controller(&p.plan_id)?;
        let message_id = new_id("message")?;
        let result = serialized(PlansMessageResult {
            message_id: message_id.clone(),
        })?;
        self.remember("plans.message", &p.idempotency_key, &digest, &result)?;
        // 끝낸 Plan에 메시지를 보내면 다시 이어 갑니다.
        if controller.status().map_err(store_error)? == PlanStatus::Completed {
            controller
                .set_status(PlanStatus::Active)
                .map_err(store_error)?;
        }
        self.spawn_turn(controller, message_id, p.text, true);
        Ok(result)
    }

    fn plans_inspect(&self, p: PlanRef) -> Result<Value, ApiError> {
        let store = &self.core.store;
        let cursor = store.last_sequence().map_err(store_error)?;
        let plan = store
            .plan(&p.plan_id)
            .map_err(store_error)?
            .ok_or_else(|| api_error(ApiErrorCode::NotFound, "unknown Plan"))?
            .value;
        let tasks = store.plan_tasks(&p.plan_id).map_err(store_error)?;
        let mut runs = Vec::new();
        for task in &tasks {
            runs.extend(store.task_runs(&task.spec.id).map_err(store_error)?);
        }
        let pending = store
            .plan_approvals(&p.plan_id)
            .map_err(store_error)?
            .iter()
            .filter(|a| a.state == telos_schema::ApprovalState::Pending)
            .count() as u32
            + questions::open_questions(store.as_ref(), &p.plan_id)
                .map_err(store_error)?
                .len() as u32;
        serialized(PlansInspectResult {
            plan,
            tasks,
            runs,
            pending_interventions: pending,
            cursor,
        })
    }

    fn interventions_list(&self, p: PlanRef) -> Result<Value, ApiError> {
        let store = &self.core.store;
        if store.plan(&p.plan_id).map_err(store_error)?.is_none() {
            return Err(api_error(ApiErrorCode::NotFound, "unknown Plan"));
        }
        let mut interventions: Vec<Intervention> =
            questions::open_questions(store.as_ref(), &p.plan_id)
                .map_err(store_error)?
                .into_iter()
                .map(|q| Intervention {
                    intervention_id: q.question_id,
                    plan_id: q.plan_id,
                    kind: InterventionKind::Question,
                    task_id: q.related_task_ids.first().cloned(),
                    summary: q.question,
                    reason: q.reason,
                    options: q.options,
                    targets: vec![],
                    approval_id: None,
                    expires_at: None,
                    created_at: q.created_at,
                })
                .collect();
        let provider_pending = self.core.host.pending_approvals();
        for approval in store.plan_approvals(&p.plan_id).map_err(store_error)? {
            // Run에 묶인 행위 승인은 Provider 승인 요청의 기록입니다. 아래 `provider:` 항목으로만 보여 줍니다.
            // 대기 목록에 아직 없는 기록에 답하면 Provider에 전달되지 않습니다.
            if approval.state != ApprovalState::Pending
                || (approval.kind == ApprovalKind::Action && approval.run_id.is_some())
            {
                continue;
            }
            let merge = self
                .core
                .merges
                .offer(&approval.approval_id)
                .map_err(store_error)?;
            let summary = match &approval.action {
                _ if merge.is_some() => merge.as_ref().map(|m| m.summary()).unwrap_or_default(),
                Some(action) => format!("{:?} approval: {}", approval.kind, action.action),
                None => format!("{:?} approval", approval.kind),
            };
            interventions.push(Intervention {
                intervention_id: approval.approval_id.clone(),
                plan_id: approval.plan_id.clone(),
                kind: InterventionKind::Approval,
                task_id: approval.task_id.clone(),
                summary,
                reason: if let Some(merge) = &merge {
                    merge.reason()
                } else if approval.user_only {
                    "only the user can decide this approval".into()
                } else {
                    "approval requested".into()
                },
                options: vec!["allow".into(), "deny".into()],
                targets: approval.targets,
                approval_id: Some(approval.approval_id),
                expires_at: approval.expires_at,
                created_at: approval.created_at,
            });
        }
        for pending in provider_pending {
            if pending.plan_id != p.plan_id {
                continue;
            }
            let reason = match &pending.request.target {
                Some(target) => format!("{} on {target}", pending.request.action),
                None => pending.request.action.clone(),
            };
            interventions.push(Intervention {
                intervention_id: format!("{PROVIDER_PREFIX}{}", pending.request.request_id),
                plan_id: pending.plan_id,
                kind: InterventionKind::Approval,
                task_id: Some(pending.task_id),
                summary: pending.request.summary,
                reason,
                options: vec!["allow".into(), "deny".into()],
                targets: vec![],
                approval_id: pending.approval_id,
                expires_at: Some(pending.expires_at),
                created_at: pending.requested_at,
            });
        }
        serialized(InterventionsListResult { interventions })
    }

    async fn interventions_answer(&self, p: InterventionsAnswerParams) -> Result<Value, ApiError> {
        let digest = args_digest(&json!({"interventionId": p.intervention_id, "answer": p.answer}));
        if let Some(previous) = self.replay("interventions.answer", &p.idempotency_key, &digest)? {
            return Ok(previous);
        }
        let store = &self.core.store;
        let wrong_answer = || {
            api_error(
                ApiErrorCode::InvalidRequest,
                "the answer does not fit this intervention",
            )
        };
        // 마스터에게 알릴 Plan과 문장입니다. Provider 요청은 실행 중인 Run이 바로 이어 가므로 알리지 않습니다.
        let notify: Option<(String, String)>;
        // Provider 요청은 `provider:<요청 ID>`나 그 승인 기록 ID로 답할 수 있습니다.
        let provider_request = match p.intervention_id.strip_prefix(PROVIDER_PREFIX) {
            Some(request_id) => Some(request_id.to_owned()),
            None => self
                .core
                .host
                .pending_approvals()
                .into_iter()
                .find(|r| r.approval_id.as_deref() == Some(p.intervention_id.as_str()))
                .map(|r| r.request.request_id),
        };
        if let Some(request_id) = provider_request {
            let InterventionAnswer::Approval { answer } = &p.answer else {
                return Err(wrong_answer());
            };
            let known = self
                .core
                .host
                .pending_approvals()
                .iter()
                .any(|r| r.request.request_id == request_id);
            self.core
                .host
                .answer_approval(&request_id, ApprovalActor::User, *answer)
                .await
                .map_err(|message| {
                    let code = if known {
                        ApiErrorCode::Conflict
                    } else {
                        ApiErrorCode::NotFound
                    };
                    api_error(code, &message)
                })?;
            notify = None;
        } else if let Some(question) =
            questions::get(store.as_ref(), &p.intervention_id).map_err(store_error)?
        {
            let text = match &p.answer {
                InterventionAnswer::Choice { option }
                    if question.options.is_empty() || question.options.contains(option) =>
                {
                    option.clone()
                }
                InterventionAnswer::Text { text } if !text.trim().is_empty() => text.clone(),
                _ => return Err(wrong_answer()),
            };
            questions::answer(store.as_ref(), &question.question_id, &text).map_err(
                |e| match e {
                    questions::QuestionError::AlreadyAnswered(_) => {
                        api_error(ApiErrorCode::Conflict, "the question is already answered")
                    }
                    other => store_error(other),
                },
            )?;
            let finished = text == questions::FINISH_PLAN_OPTION
                && question.options.contains(&text)
                && self
                    .controller(&question.plan_id)?
                    .finish()
                    .map_err(store_error)?;
            notify = (!finished).then(|| {
                (
                    question.plan_id,
                    format!(
                        "The user answered your question {} (\"{}\"): {text}",
                        question.question_id, question.question
                    ),
                )
            });
        } else if let Some(approval) = store.approval(&p.intervention_id).map_err(store_error)? {
            let InterventionAnswer::Approval { answer } = &p.answer else {
                return Err(wrong_answer());
            };
            let decided = self
                .core
                .approvals
                .decide(&approval.approval_id, ApprovalActor::User, *answer)
                .await
                .map_err(|e| api_error(ApiErrorCode::Conflict, &format!("{e:?}")))?;
            // `human` 검증의 승인이면 검증 판정을 확정합니다 (§11.1, VAL-01).
            if let Some(task_id) = &decided.task_id {
                let human = store
                    .task_validations(task_id)
                    .map_err(store_error)?
                    .into_iter()
                    .find(|job| {
                        job.contract.kind == ValidationKind::Human
                            && job.status == ValidationJobStatus::Running
                            && job
                                .message
                                .as_deref()
                                .is_some_and(|m| m.contains(&decided.approval_id))
                    });
                if let Some(job) = human {
                    self.core
                        .validator
                        .finish_human(&job.validation_id, &decided.approval_id)
                        .await
                        .map_err(|e| api_error(ApiErrorCode::Internal, &format!("{e:?}")))?;
                }
            }
            let merge = self
                .core
                .merges
                .offer(&decided.approval_id)
                .map_err(store_error)?;
            if merge.is_some() {
                // 반영은 뒤에서 하고 결과를 다음 Turn에 알립니다 (§10). 큰 저장소에서도 응답이 늦지 않습니다.
                self.resume(&decided.plan_id);
                notify = None;
            } else {
                let verdict = match answer {
                    ApprovalAnswer::Allow => "allowed",
                    ApprovalAnswer::Deny => "denied",
                };
                notify = Some((
                    decided.plan_id,
                    format!(
                        "The user {verdict} approval {} for task {}.",
                        decided.approval_id,
                        decided.task_id.as_deref().unwrap_or("-")
                    ),
                ));
            }
        } else {
            return Err(api_error(ApiErrorCode::NotFound, "unknown intervention"));
        }
        let request_id = new_id("intervention-answer")?;
        let result = serialized(AcceptedResult {
            request_id,
            accepted: true,
        })?;
        self.remember("interventions.answer", &p.idempotency_key, &digest, &result)?;
        if let Some((plan_id, text)) = notify {
            let controller = self.controller(&plan_id)?;
            let message_id = new_id("message")?;
            self.spawn_turn(controller, message_id, text, true);
        }
        Ok(result)
    }

    async fn cancel_tasks(
        &self,
        task_ids: Vec<String>,
        reason: &str,
        key: &str,
    ) -> Result<bool, ApiError> {
        let mut accepted = false;
        for task_id in task_ids {
            match self
                .core
                .scheduler
                .cancel_task(Actor::User, &task_id, reason, &format!("{key}:{task_id}"))
                .await
            {
                Ok(result) => accepted |= result.accepted,
                Err(SchedulerError::InvalidTransition { .. }) => {}
                Err(e) => return Err(from_scheduler(e)),
            }
        }
        Ok(accepted)
    }

    async fn plans_cancel(&self, p: PlansCancelParams) -> Result<Value, ApiError> {
        let digest = args_digest(&json!({"planId": p.plan_id, "reason": p.reason}));
        if let Some(previous) = self.replay("plans.cancel", &p.idempotency_key, &digest)? {
            return Ok(previous);
        }
        let tasks = self
            .core
            .store
            .plan_tasks(&p.plan_id)
            .map_err(store_error)?;
        if tasks.is_empty()
            && self
                .core
                .store
                .plan(&p.plan_id)
                .map_err(store_error)?
                .is_none()
        {
            return Err(api_error(ApiErrorCode::NotFound, "unknown Plan"));
        }
        // 진행 중인 마스터 Turn이 취소 뒤에 새 Task를 만들거나 실행하지 못하게 Plan부터 닫습니다.
        if tasks.iter().any(|t| !t.status.is_terminal()) {
            self.controller(&p.plan_id)?
                .set_status(PlanStatus::Cancelled)
                .map_err(store_error)?;
        }
        // 부모가 없는 Task부터 취소하면 자식은 취소 전파 규칙을 따릅니다 (§9.4).
        let roots = tasks
            .iter()
            .filter(|t| !t.status.is_terminal())
            .map(|t| t.spec.id.clone())
            .collect();
        let accepted = self
            .cancel_tasks(
                roots,
                &p.reason,
                &format!("plans.cancel:{}", p.idempotency_key),
            )
            .await?;
        let result = serialized(AcceptedResult {
            request_id: new_id("request")?,
            accepted,
        })?;
        self.remember("plans.cancel", &p.idempotency_key, &digest, &result)?;
        Ok(result)
    }

    fn tasks_inspect(&self, p: TaskRef) -> Result<Value, ApiError> {
        let store = &self.core.store;
        let cursor = store.last_sequence().map_err(store_error)?;
        let task = store
            .task(&p.task_id)
            .map_err(store_error)?
            .ok_or_else(|| api_error(ApiErrorCode::NotFound, "unknown Task"))?;
        let runs = store.task_runs(&p.task_id).map_err(store_error)?;
        let artifacts = store.task_artifacts(&p.task_id).map_err(store_error)?;
        let validations = store.task_validations(&p.task_id).map_err(store_error)?;
        let approvals = store
            .plan_approvals(&task.spec.plan_id)
            .map_err(store_error)?
            .into_iter()
            .filter(|a| a.task_id.as_deref() == Some(p.task_id.as_str()))
            .collect();
        let mut snapshots = Vec::new();
        for run in &runs {
            if let Some(snapshot) = store.context_snapshot(&run.run_id).map_err(store_error)? {
                snapshots.push(snapshot);
            }
        }
        serialized(TasksInspectResult {
            task,
            runs,
            // 결과 묶음은 Task MCP `get_task_result`가 만듭니다. 여기서는 Artifact 목록으로 대신합니다.
            results: Vec::new(),
            artifacts,
            validations,
            approvals,
            snapshots,
            diffs: Vec::new(),
            cursor,
        })
    }

    async fn tasks_cancel(&self, p: TasksCancelParams) -> Result<Value, ApiError> {
        let digest = args_digest(&json!({"taskId": p.task_id, "reason": p.reason}));
        if let Some(previous) = self.replay("tasks.cancel", &p.idempotency_key, &digest)? {
            return Ok(previous);
        }
        let result = self
            .core
            .scheduler
            .cancel_task(
                Actor::User,
                &p.task_id,
                &p.reason,
                &format!("tasks.cancel:{}", p.idempotency_key),
            )
            .await
            .map_err(from_scheduler)?;
        let result = serialized(result)?;
        self.remember("tasks.cancel", &p.idempotency_key, &digest, &result)?;
        Ok(result)
    }

    fn artifacts_read(&self, p: ArtifactsReadParams) -> Result<Value, ApiError> {
        if p.limit == 0 || p.limit > MAX_ARTIFACT_READ_BYTES {
            return Err(invalid_params());
        }
        let version = self
            .core
            .store
            .artifact_version(&p.artifact)
            .map_err(store_error)?
            .ok_or_else(|| api_error(ApiErrorCode::NotFound, "unknown Artifact Version"))?;
        let target = ArtifactVersionRef {
            artifact_id: version.artifact_id.clone(),
            version_id: version.version_id.clone(),
        };
        let bytes = if p.offset >= version.size_bytes {
            Vec::new()
        } else {
            self.core
                .artifacts
                .read(&target, p.offset, p.limit)
                .map_err(|e| api_error(ApiErrorCode::Unavailable, &e.to_string()))?
        };
        let end = p.offset.saturating_add(bytes.len() as u64);
        serialized(ArtifactsReadResult {
            content_type: version.content_type.clone(),
            total_bytes: version.size_bytes,
            offset: p.offset,
            data_base64: base64(&bytes),
            eof: end >= version.size_bytes,
        })
    }

    fn runs_inspect(&self, p: RunRef) -> Result<Value, ApiError> {
        let run = self
            .core
            .store
            .run(&p.run_id)
            .map_err(store_error)?
            .ok_or_else(|| api_error(ApiErrorCode::NotFound, "unknown Run"))?;
        let last = self
            .core
            .store
            .run_events(&p.run_id, 0, usize::MAX)
            .map_err(store_error)?
            .last()
            .map_or(0, |e| e.sequence);
        serialized(RunsInspectResult {
            run_id: run.run_id,
            status: run.status,
            last_sequence: last,
        })
    }

    async fn runs_cancel(&self, p: RunsCancelParams) -> Result<Value, ApiError> {
        let run = self
            .core
            .store
            .run(&p.run_id)
            .map_err(store_error)?
            .ok_or_else(|| api_error(ApiErrorCode::NotFound, "unknown Run"))?;
        // Run 취소는 그 Task 취소로 처리합니다. Scheduler가 실행 감독에 취소를 전달합니다 (§9.4).
        let result = self
            .core
            .scheduler
            .cancel_task(
                Actor::User,
                &run.task_id,
                p.reason.as_deref().unwrap_or("run cancelled by the user"),
                &format!("runs.cancel:{}", p.run_id),
            )
            .await
            .map_err(from_scheduler)?;
        serialized(RunsCancelResult {
            accepted: result.accepted,
        })
    }
}

#[async_trait]
impl ApiBackend for Phase1Api {
    fn protocol_version(&self) -> &'static str {
        PHASE1_API_PROTOCOL_VERSION
    }
    fn project_id(&self) -> &str {
        &self.project_id
    }
    fn host_id(&self) -> &str {
        &self.host_id
    }
    fn task_mcp_run(&self, token: &str) -> Option<String> {
        self.core.task_mcp.as_ref()?.authenticate(token)
    }

    async fn call(
        &self,
        scope: &ConnectionScope,
        method: ApiMethod,
        value: Value,
    ) -> Result<Value, ApiError> {
        match method {
            ApiMethod::Health if value == json!({}) => serialized(self.health()),
            ApiMethod::Health => Err(invalid_params()),
            ApiMethod::PlansCreate => self.plans_create(params(value)?).await,
            ApiMethod::PlansInspect => self.plans_inspect(params(value)?),
            ApiMethod::PlansCancel => self.plans_cancel(params(value)?).await,
            ApiMethod::PlansMessage => self.plans_message(params(value)?).await,
            ApiMethod::TasksInspect => self.tasks_inspect(params(value)?),
            ApiMethod::TasksCancel => self.tasks_cancel(params(value)?).await,
            ApiMethod::TasksTool => {
                let ConnectionScope::TaskMcp { run_id } = scope else {
                    return Err(api_error(
                        ApiErrorCode::Forbidden,
                        "tasks.tool needs a task MCP credential",
                    ));
                };
                let p: TasksToolParams = params(value)?;
                let mcp = self.core.task_mcp.as_ref().ok_or_else(|| {
                    api_error(ApiErrorCode::Unavailable, "task MCP is not configured")
                })?;
                mcp.handle(run_id, p.tool, Value::Object(p.input))
                    .await
                    .map_err(from_tool)
            }
            ApiMethod::ArtifactsRead => self.artifacts_read(params(value)?),
            ApiMethod::RunsInspect => self.runs_inspect(params(value)?),
            ApiMethod::RunsCancel => self.runs_cancel(params(value)?).await,
            ApiMethod::InterventionsList => self.interventions_list(params(value)?),
            ApiMethod::InterventionsAnswer => self.interventions_answer(params(value)?).await,
            ApiMethod::RnStatus if value == json!({}) => serialized(self.rn_status().await),
            ApiMethod::RnStatus => Err(invalid_params()),
            ApiMethod::RnSend => self.rn_send(params(value)?).await,
            // `runs.start`는 Phase 0 직접 실행입니다. Phase 1은 Plan·Task로 실행합니다.
            _ => Err(unsupported()),
        }
    }

    fn subscribe_run(&self, run_id: &str, after_sequence: u64) -> Result<EventStream, ApiError> {
        let store = self.core.store.clone();
        let run = store
            .run(run_id)
            .map_err(store_error)?
            .ok_or_else(|| api_error(ApiErrorCode::NotFound, "unknown Run"))?;
        let run_id = run.run_id;
        // 저장된 원본 이벤트를 순서대로 읽고, Run이 끝나고 남은 이벤트를 다 보내면 닫습니다.
        Ok(futures::stream::unfold(
            (
                store,
                run_id,
                after_sequence,
                Vec::<telos_schema::ProviderEvent>::new().into_iter(),
                false,
            ),
            |(store, run_id, mut cursor, mut buffer, mut finished)| async move {
                loop {
                    if let Some(event) = buffer.next() {
                        cursor = event.sequence;
                        return Some((Ok(event), (store, run_id, cursor, buffer, finished)));
                    }
                    if finished {
                        return None;
                    }
                    let done = match store.run(&run_id) {
                        Ok(Some(run)) => run.status.is_terminal(),
                        Ok(None) => true,
                        Err(e) => {
                            return Some((
                                Err(store_error(e)),
                                (store, run_id, cursor, buffer, true),
                            ));
                        }
                    };
                    match store.run_events(&run_id, cursor + 1, JOURNAL_PAGE) {
                        Ok(events) if !events.is_empty() => buffer = events.into_iter(),
                        Ok(_) if done => finished = true,
                        Ok(_) => tokio::time::sleep(JOURNAL_POLL).await,
                        Err(e) => {
                            return Some((
                                Err(store_error(e)),
                                (store, run_id, cursor, buffer, true),
                            ));
                        }
                    }
                }
            },
        )
        .boxed())
    }

    fn subscribe_journal(&self, p: JournalSubscribeParams) -> Result<JournalStream, ApiError> {
        let store = self.core.store.clone();
        // 첫 조회에서 보존 범위를 확인합니다. 지워진 범위면 `cursor_expired`입니다.
        if store
            .journal_after(p.plan_id.as_deref(), p.after_sequence, 1)
            .map_err(store_error)?
            .is_none()
        {
            return Err(api_error(
                ApiErrorCode::CursorExpired,
                "the cursor is outside the retained journal",
            ));
        }
        Ok(futures::stream::unfold(
            (
                store,
                p.plan_id,
                p.after_sequence,
                Vec::<telos_schema::JournalEntry>::new().into_iter(),
            ),
            |(store, plan, mut cursor, mut buffer)| async move {
                loop {
                    if let Some(entry) = buffer.next() {
                        cursor = entry.sequence;
                        return Some((Ok(entry), (store, plan, cursor, buffer)));
                    }
                    match store.journal_after(plan.as_deref(), cursor, JOURNAL_PAGE) {
                        Ok(Some(entries)) if !entries.is_empty() => buffer = entries.into_iter(),
                        Ok(Some(_)) => tokio::time::sleep(JOURNAL_POLL).await,
                        Ok(None) => {
                            return Some((
                                Err(api_error(ApiErrorCode::CursorExpired, "journal was pruned")),
                                (store, plan, u64::MAX, Vec::new().into_iter()),
                            ));
                        }
                        Err(e) => {
                            return Some((
                                Err(store_error(e)),
                                (store, plan, u64::MAX, Vec::new().into_iter()),
                            ));
                        }
                    }
                }
            },
        )
        .boxed())
    }
}

impl Phase1Api {
    /// Run이 아직 진행 중인지 봅니다(종료 확인용).
    pub fn active_runs(&self) -> usize {
        self.core.host.active_runs().len()
    }
}
