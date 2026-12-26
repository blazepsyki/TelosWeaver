//! Phase 1 실행 감독 (PH1-HOST, §7.2·§7.3·§9.1·§14). Scheduler의 [`RunExecutor`]를 구현합니다.
//!
//! - 시작: 저장된 `ContextSnapshot`의 설정 Digest가 지금 설정과 같을 때만 실행합니다(REQ1-005). 실행 폴더와 Prompt는
//!   Snapshot에서 만들어 [`LaunchBoard`]에 적고 Adapter를 부릅니다. Adapter가 오류를 돌려주면 시작하지 않은 것입니다.
//! - 감시: 이벤트를 순서·크기 검사 뒤 저장소에 남기고(`append_run_events`), `usage` 이벤트는 사용량 기록으로 남깁니다.
//!   검사·저장에 실패하면 Run을 취소하고 결과 불명(`Interrupted`)으로 보고합니다.
//! - 종료: 성공한 Run은 Git Worktree를 고정·Diff하고 계약 출력을 등록한 뒤 결과 참조(`task-result`)를 붙입니다.
//!   출력 계약을 채우지 못하면 실패로 보고합니다. 끝으로 [`Scheduler::on_run_finished`]를 부릅니다.
//! - Adapter가 프로세스 ID를 주지 않으므로 [`ProcessEvidence`]는 남기지 않습니다. Core가 다시 시작하면 Scheduler가
//!   전달된 Run을 확인 불가로 보고 대조를 기다립니다 (§14.3).
//! - Provider 승인 요청(`approval_required`, 응답 가능한 것)은 Run이 끝나거나 답할 때까지 [`HostExecutor::pending_approvals`]에
//!   둡니다. 승인 서비스가 연결되어 있으면 요청마다 `Action` 승인 기록(`ApprovalDecision`)을 만들고, 답은 `decide`로 기록한 뒤
//!   허용이면 `consume`으로 대상·Digest·정책을 다시 확인하고 나서 Adapter로 보냅니다. 재확인에 실패하면 거부를 보냅니다.
//!   기록을 만들지 못하면 바로 거부합니다. 기한(`HostConfig::approval_timeout`)이 지나면 기록을 `Expired`로 바꾸고 거부를
//!   보냅니다. Run이 끝나면 남은 기록을 철회합니다 (§4.3, SB-27).
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

use async_trait::async_trait;
use futures::StreamExt;
use telos_adapters::{AdapterError, AgentAdapter};
use telos_schema::{
    ApprovalAction, ApprovalActor, ApprovalAnswer, ApprovalKind, ApprovalRequiredPayload,
    ArtifactHolder, ArtifactKind, ArtifactVersionRef, ContextSnapshot, FailureKind, JournalKind,
    JournalScope, JsonObject, PROVIDER_EVENT_SCHEMA_VERSION, ProcessEvidence, ProviderEvent,
    ProviderEventPayload, ReportedOutput, RunContext, RunEventViolation, RunStarted, RunStatus,
    TaskSpec, WorkspaceMode, check_run_events,
};
use tokio::{sync::broadcast, task::JoinHandle};

use super::{LaunchBoard, LaunchPlan, assistant_text, run_outcome};
use crate::{
    artifact::{ArtifactStore, OutputOrigin, check_output_contract, register_reported_outputs},
    config::ConfigService,
    context::{CAPSULE_OUTPUT_NAME, ContextBuilder, usage_record},
    persistence::{StateWrite, Store, WriteBatch},
    scheduler::{ExecutorError, RunExecutor, RunReport, Scheduler},
    validation::{
        ApprovalRequest, ApprovalService, StoreApprovalService, ValidationError, time as clock,
    },
    workspace::{DIFF_OUTPUT_NAME, WorkspaceManager},
};

/// Run 하나가 남길 수 있는 이벤트 수와 크기입니다. 넘으면 취소하고 `resource_limit` 실패로 보고합니다 (§15).
pub const MAX_RUN_EVENTS: usize = 50_000;
pub const MAX_RUN_EVENT_BYTES: usize = 16 * 1024 * 1024;
/// 이벤트 하나의 최대 크기입니다.
pub const MAX_EVENT_BYTES: usize = 1024 * 1024 - 1024;
/// 취소 뒤 종료 이벤트를 기다리는 시간입니다.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(20);
/// Provider 승인 요청을 기다리는 기본 시간입니다. 지나면 거부합니다 (§4.3, OD-35).
pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub project_root: PathBuf,
    /// `none` Workspace Run의 실행 폴더를 둘 곳(Task별 하위 폴더)입니다.
    pub scratch_dir: PathBuf,
    /// Provider 승인 요청의 응답 기한입니다. 1초보다 짧으면 1초로 봅니다.
    pub approval_timeout: Duration,
}

pub struct HostDeps {
    pub store: Arc<dyn Store>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub workspace: Arc<dyn WorkspaceManager>,
    pub context: Arc<dyn ContextBuilder>,
    pub settings: Arc<dyn ConfigService>,
    pub adapters: Vec<Arc<dyn AgentAdapter>>,
    pub board: Arc<LaunchBoard>,
    pub config: HostConfig,
}

/// 답을 기다리는 Provider 승인 요청입니다 (§4.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingProviderApproval {
    pub run_id: String,
    pub task_id: String,
    pub plan_id: String,
    pub request: ApprovalRequiredPayload,
    pub requested_at: String,
    /// 이 요청의 승인 기록 ID. 승인 서비스가 없으면 `None`입니다.
    pub approval_id: Option<String>,
    pub expires_at: String,
}

struct ActiveRun {
    adapter: Arc<dyn AgentAdapter>,
    monitor: Option<JoinHandle<()>>,
}

struct Inner {
    store: Arc<dyn Store>,
    artifacts: Arc<dyn ArtifactStore>,
    workspace: Arc<dyn WorkspaceManager>,
    context: Arc<dyn ContextBuilder>,
    settings: Arc<dyn ConfigService>,
    adapters: HashMap<String, Arc<dyn AgentAdapter>>,
    board: Arc<LaunchBoard>,
    config: HostConfig,
    scheduler: OnceLock<Weak<dyn Scheduler>>,
    active: Mutex<HashMap<String, ActiveRun>>,
    /// 요청 ID → 승인 요청
    approvals: Mutex<HashMap<String, PendingProviderApproval>>,
    approval_service: OnceLock<Arc<StoreApprovalService>>,
    secrets: OnceLock<Arc<dyn super::SecretSource>>,
    reports: broadcast::Sender<RunReport>,
    requests: broadcast::Sender<PendingProviderApproval>,
}

/// Scheduler가 쓰는 실행 감독입니다. 복제해도 같은 감독을 가리킵니다.
#[derive(Clone)]
pub struct HostExecutor {
    inner: Arc<Inner>,
}

impl HostExecutor {
    pub fn new(deps: HostDeps) -> Self {
        Self {
            inner: Arc::new(Inner {
                store: deps.store,
                artifacts: deps.artifacts,
                workspace: deps.workspace,
                context: deps.context,
                settings: deps.settings,
                adapters: deps
                    .adapters
                    .into_iter()
                    .map(|a| (a.id().to_owned(), a))
                    .collect(),
                board: deps.board,
                config: deps.config,
                scheduler: OnceLock::new(),
                active: Mutex::new(HashMap::new()),
                approvals: Mutex::new(HashMap::new()),
                approval_service: OnceLock::new(),
                secrets: OnceLock::new(),
                reports: broadcast::channel(256).0,
                requests: broadcast::channel(64).0,
            }),
        }
    }

    /// 종료 보고를 받을 Scheduler를 연결합니다. 순환 참조를 만들지 않도록 약한 참조로 둡니다. 두 번째 호출은 무시합니다.
    pub fn attach(&self, scheduler: &Arc<dyn Scheduler>) {
        let _ = self.inner.scheduler.set(Arc::downgrade(scheduler));
    }

    /// Scheduler에 전달한 종료 보고입니다.
    pub fn subscribe(&self) -> broadcast::Receiver<RunReport> {
        self.inner.reports.subscribe()
    }

    /// Provider 승인 요청을 기록할 승인 서비스를 연결합니다. 두 번째 호출은 무시합니다.
    pub fn attach_approvals(&self, service: Arc<StoreApprovalService>) {
        let _ = self.inner.approval_service.set(service);
    }

    /// 이벤트를 저장하기 전에 가릴 비밀 값의 출처를 연결합니다(Task MCP 토큰 등). 두 번째 호출은 무시합니다.
    pub fn attach_secrets(&self, source: Arc<dyn super::SecretSource>) {
        let _ = self.inner.secrets.set(source);
    }

    /// 새로 들어온 Provider 승인 요청입니다(기록을 만든 뒤). 마스터 Turn 자동 시작에 씁니다.
    pub fn subscribe_approvals(&self) -> broadcast::Receiver<PendingProviderApproval> {
        self.inner.requests.subscribe()
    }

    /// 답을 기다리는 Provider 승인 요청입니다. 요청 시각 순서입니다.
    pub fn pending_approvals(&self) -> Vec<PendingProviderApproval> {
        let mut pending: Vec<_> = self
            .inner
            .approvals
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect();
        pending.sort_by(|a, b| {
            (a.requested_at.as_str(), a.request.request_id.as_str())
                .cmp(&(b.requested_at.as_str(), b.request.request_id.as_str()))
        });
        pending
    }

    /// Provider 승인 요청에 답합니다. 모르는 요청이면 `Err`입니다.
    ///
    /// 승인 기록이 있으면 `actor`의 결정으로 기록하고, 허용이면 전달 직전에 다시 확인합니다. 마스터가 결정할 수 없는
    /// 요청이면 목록에 남기고 `Err`입니다. 기록·재확인에 실패하면 Provider에 거부를 보내고 `Err`입니다.
    pub async fn answer_approval(
        &self,
        request_id: &str,
        actor: ApprovalActor,
        answer: ApprovalAnswer,
    ) -> Result<PendingProviderApproval, String> {
        // 목록에서 꺼낸 쪽만 답합니다. 기한 감시와 겹쳐도 한 번만 보냅니다.
        let pending = self
            .inner
            .approvals
            .lock()
            .unwrap()
            .remove(request_id)
            .ok_or_else(|| format!("approval request {request_id} is not pending"))?;
        let adapter = self
            .inner
            .active
            .lock()
            .unwrap()
            .get(&pending.run_id)
            .map(|run| run.adapter.clone())
            .ok_or_else(|| format!("run {} is not active", pending.run_id))?;
        let mut refusal = None;
        if let (Some(service), Some(approval_id)) =
            (self.inner.approval_service.get(), &pending.approval_id)
        {
            match service.decide(approval_id, actor, answer).await {
                Ok(_) => {}
                Err(ValidationError::Forbidden { reason }) => {
                    // 사용자가 답할 수 있게 남깁니다.
                    self.inner
                        .approvals
                        .lock()
                        .unwrap()
                        .insert(request_id.to_owned(), pending);
                    return Err(reason);
                }
                Err(e) => refusal = Some(format!("approval could not be recorded: {e:?}")),
            }
            if refusal.is_none() && answer == ApprovalAnswer::Allow {
                let action = provider_action(&pending.request);
                match service.consume(approval_id, &[], Some(&action)).await {
                    Ok(true) => {}
                    Ok(false) => {
                        refusal = Some(
                            "approval is no longer permitted (expired, or the policy changed)"
                                .into(),
                        )
                    }
                    Err(e) => refusal = Some(format!("approval could not be checked: {e:?}")),
                }
            }
        }
        if let (Some(message), Some(service), Some(approval_id)) = (
            &refusal,
            self.inner.approval_service.get(),
            &pending.approval_id,
        ) {
            // 쓰지 못한 허용이 남지 않게 철회합니다. 이미 만료·거부된 기록이면 그대로 둡니다.
            let _ = service.revoke(approval_id, message).await;
        }
        let deliver = if refusal.is_some() {
            ApprovalAnswer::Deny
        } else {
            answer
        };
        adapter
            .answer_approval(&pending.run_id, request_id, deliver)
            .await
            .map_err(|e| describe(&e))?;
        match refusal {
            Some(message) => Err(message),
            None => Ok(pending),
        }
    }

    pub fn active_runs(&self) -> Vec<String> {
        let mut runs: Vec<_> = self.inner.active.lock().unwrap().keys().cloned().collect();
        runs.sort();
        runs
    }

    /// 활성 Run을 모두 취소하고 종료 보고까지 기다립니다. 기한 안에 끝나지 않은 Run ID를 돌려줍니다.
    pub async fn shutdown(&self, timeout: Duration) -> Vec<String> {
        let runs: Vec<(String, Arc<dyn AgentAdapter>)> = self
            .inner
            .active
            .lock()
            .unwrap()
            .iter()
            .map(|(id, run)| (id.clone(), run.adapter.clone()))
            .collect();
        for (id, adapter) in &runs {
            let _ = adapter.cancel_run(id).await;
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let left = self.active_runs();
            if left.is_empty() || tokio::time::Instant::now() >= deadline {
                return left;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// 감시를 멈추고 프로세스만 정리합니다. 저장소와 Scheduler에는 아무것도 보고하지 않습니다.
    /// Core가 비정상 종료한 상황을 재현하는 시험용입니다.
    pub async fn abandon(&self) {
        let runs: Vec<(String, ActiveRun)> = self.inner.active.lock().unwrap().drain().collect();
        for (id, run) in runs {
            if let Some(monitor) = run.monitor {
                monitor.abort();
            }
            let _ = run.adapter.cancel_run(&id).await;
            let mut events = run.adapter.events(&id, 0);
            let _ = tokio::time::timeout(DRAIN_TIMEOUT, async {
                while events.next().await.is_some() {}
            })
            .await;
            self.inner.board.remove(&id);
        }
    }
}

fn describe(error: &AdapterError) -> String {
    match error {
        AdapterError::UnsupportedCapability { capability, reason } => {
            format!("unsupported capability {capability}: {reason}")
        }
        AdapterError::Failure { kind, message } => format!("{kind:?}: {message}"),
        AdapterError::UnknownRun { run_id } => format!("unknown run {run_id}"),
        AdapterError::IdempotencyConflict { idempotency_key } => {
            format!("idempotency conflict {idempotency_key}")
        }
        AdapterError::EventsUnavailable { run_id, .. } => format!("events unavailable {run_id}"),
        other => format!("{other:?}"),
    }
}

/// Task ID를 폴더 이름으로 씁니다. 영문·숫자·`-`·`_` 밖의 글자는 `_`로 바꿉니다.
fn scratch_name(task_id: &str) -> String {
    task_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// 목표·제약·기대 출력입니다. 문맥 본문(`render_prompt`)은 뒤에 붙입니다.
pub fn task_prompt(task: &TaskSpec) -> String {
    let mut text = task.objective.clone();
    if !task.constraints.is_empty() {
        text.push_str("\n\nConstraints:");
        for constraint in &task.constraints {
            text.push_str("\n- ");
            text.push_str(constraint);
        }
    }
    let files: Vec<_> = task
        .outputs
        .iter()
        .filter_map(|o| {
            o.relative_path
                .as_ref()
                .map(|p| format!("{} ({p})", o.name))
        })
        .collect();
    if !files.is_empty() {
        text.push_str("\n\nWrite these outputs in the working directory:");
        for output in files {
            text.push_str("\n- ");
            text.push_str(&output);
        }
    }
    let replies: Vec<_> = task
        .outputs
        .iter()
        .filter(|o| o.relative_path.is_none() && o.kind == ArtifactKind::Text)
        .map(|o| o.name.clone())
        .collect();
    if replies.len() == 1 {
        text.push_str(&format!(
            "\n\nYour final reply is recorded as the output `{}`.",
            replies[0]
        ));
    }
    text
}

/// Task가 모델을 정하지 않았으면 Snapshot 설정의 Provider 모델 목록 첫 항목(마스터는 `master.model`)을 씁니다.
fn default_model(task: &TaskSpec, snapshot: &ContextSnapshot) -> Option<String> {
    if let Some(model) = &task.agent.model {
        return Some(model.clone());
    }
    let config = snapshot.resolved_config.as_ref()?;
    let value = |key: &str| {
        config
            .settings
            .iter()
            .find(|s| s.key == key)
            .map(|s| &s.value)
    };
    if task.agent.role == "master"
        && value("master.provider").and_then(|v| v.as_str()) == Some(task.agent.provider.as_str())
        && let Some(model) = value("master.model").and_then(|v| v.as_str())
    {
        return Some(model.to_owned());
    }
    value(&format!("providers.{}.models", task.agent.provider))
        .and_then(|v| v.as_array())
        .and_then(|models| models.first())
        .and_then(|m| m.as_str())
        .map(str::to_owned)
}

#[async_trait]
impl RunExecutor for HostExecutor {
    async fn start(
        &self,
        task: &TaskSpec,
        context: &RunContext,
        snapshot: &ContextSnapshot,
    ) -> Result<(RunStarted, Option<ProcessEvidence>), ExecutorError> {
        let inner = &self.inner;
        let rejected = |reason: String| ExecutorError::Rejected { reason };
        let adapter = inner
            .adapters
            .get(&task.agent.provider)
            .cloned()
            .ok_or_else(|| {
                rejected(format!(
                    "provider {} is not registered",
                    task.agent.provider
                ))
            })?;
        if snapshot.run_id != context.run_id || snapshot.task_id != task.id {
            return Err(rejected(
                "the context snapshot belongs to another run".into(),
            ));
        }

        // REQ1-005: Snapshot 뒤 설정이 바뀌었으면 고정한 계약과 다른 조건으로 실행하지 않습니다.
        if let Some(pinned) = &snapshot.resolved_config {
            let settings = inner.settings.clone();
            let root = inner.config.project_root.clone();
            let current = tokio::task::spawn_blocking(move || settings.resolve(&root)).await;
            match current {
                Ok(Ok((config, _))) if config.digest == pinned.digest => {}
                Ok(Ok(_)) => {
                    return Err(rejected(
                        "configuration changed after the context snapshot".into(),
                    ));
                }
                _ => return Err(rejected("configuration could not be resolved".into())),
            }
        }

        let cwd = match snapshot
            .environment
            .cwd
            .as_deref()
            .filter(|c| !c.is_empty())
        {
            Some(cwd) => PathBuf::from(cwd),
            None => {
                // Task별로 같은 폴더를 씁니다. Provider가 Session을 실행 폴더 기준으로 찾으므로(Claude 등)
                // Run마다 바꾸면 같은 Task의 Resume이 실패합니다.
                let scratch = inner.config.scratch_dir.join(scratch_name(&task.id));
                std::fs::create_dir_all(&scratch)
                    .map_err(|e| rejected(format!("scratch folder could not be created: {e}")))?;
                scratch
            }
        };
        let mut prompt = task_prompt(task);
        let material = inner.context.render_prompt(snapshot);
        if !material.trim().is_empty() {
            prompt.push_str("\n\n");
            prompt.push_str(&material);
        }
        inner.board.put(
            &context.run_id,
            LaunchPlan {
                provider: task.agent.provider.clone(),
                task_id: task.id.clone(),
                cwd,
                prompt,
                model: default_model(task, snapshot),
                read_only: task.workspace.read_only,
                master: task.agent.role == "master",
            },
        );

        let started = match adapter.start_run(task, context).await {
            Ok(started) => started,
            Err(error) => {
                // Adapter 계약: 오류를 돌려준 Run은 시작하지 않았고 이벤트도 없습니다.
                inner.board.remove(&context.run_id);
                return Err(rejected(describe(&error)));
            }
        };
        let run_id = context.run_id.clone();
        let mut active = inner.active.lock().unwrap();
        active.insert(
            run_id.clone(),
            ActiveRun {
                adapter: adapter.clone(),
                monitor: None,
            },
        );
        let monitor = tokio::spawn(monitor(
            self.inner.clone(),
            adapter,
            task.clone(),
            context.workspace_id.clone(),
            run_id.clone(),
        ));
        if let Some(run) = active.get_mut(&run_id) {
            run.monitor = Some(monitor);
        }
        Ok((started, None))
    }

    async fn cancel(&self, run_id: &str) -> Result<bool, ExecutorError> {
        let adapter = self
            .inner
            .active
            .lock()
            .unwrap()
            .get(run_id)
            .map(|run| run.adapter.clone());
        let Some(adapter) = adapter else {
            return Err(ExecutorError::UnknownRun {
                run_id: run_id.into(),
            });
        };
        adapter
            .cancel_run(run_id)
            .await
            .map_err(|error| ExecutorError::Unknown {
                message: describe(&error),
            })
    }

    async fn probe(&self, _evidence: &ProcessEvidence) -> Option<bool> {
        // 프로세스 증거를 남기지 않으므로 확인할 수 없습니다.
        None
    }
}

/// 감시 중 생긴 문제입니다. `limit`이면 실패, 아니면 결과 불명입니다.
struct Fault {
    limit: bool,
    message: &'static str,
}

async fn monitor(
    inner: Arc<Inner>,
    adapter: Arc<dyn AgentAdapter>,
    task: TaskSpec,
    workspace_id: String,
    run_id: String,
) {
    let mut events: Vec<ProviderEvent> = Vec::new();
    let mut bytes = 0_usize;
    let mut fault: Option<Fault> = None;
    let mut stream = adapter.events(&run_id, 0).ready_chunks(64);
    'collect: while let Some(chunk) = stream.next().await {
        let mut batch = Vec::with_capacity(chunk.len());
        // 저장 전에 비밀정보를 가립니다(§15.1, SAFE-04). Task MCP 토큰처럼 Core가 아는 값은 그대로 찾습니다.
        let known = inner
            .secrets
            .get()
            .map(|source| source.secrets())
            .unwrap_or_default();
        for item in chunk {
            let Ok(mut event) = item else {
                fault = Some(Fault {
                    limit: false,
                    message: "provider event collection failed",
                });
                break;
            };
            let mut payload = serde_json::Value::Object(std::mem::take(&mut event.payload));
            super::mask_value(&mut payload, &known);
            if let serde_json::Value::Object(map) = payload {
                event.payload = map;
            }
            let size = serde_json::to_vec(&event).map_or(usize::MAX, |v| v.len());
            if event.run_id != run_id
                || event.sequence != events.len() as u64 + 1
                || event.schema_version != PROVIDER_EVENT_SCHEMA_VERSION
            {
                fault = Some(Fault {
                    limit: false,
                    message: "invalid provider event sequence",
                });
                break;
            }
            if size > MAX_EVENT_BYTES
                || bytes.saturating_add(size) > MAX_RUN_EVENT_BYTES
                || events.len() >= MAX_RUN_EVENTS
            {
                fault = Some(Fault {
                    limit: true,
                    message: "provider events exceeded the run limit",
                });
                break;
            }
            events.push(event.clone());
            match check_run_events(&events) {
                Ok(_) | Err(RunEventViolation::MissingTermination) => {}
                Err(_) => {
                    events.pop();
                    fault = Some(Fault {
                        limit: false,
                        message: "invalid provider event sequence",
                    });
                    break;
                }
            }
            bytes += size;
            if let Ok(ProviderEventPayload::ApprovalRequired(request)) =
                ProviderEventPayload::parse(event.kind, &event.payload)
                && request.answerable
            {
                track_request(
                    &inner,
                    &adapter,
                    &task,
                    &run_id,
                    request,
                    &event.occurred_at,
                )
                .await;
            }
            batch.push(event);
        }
        if !batch.is_empty() && !persist(&inner, &task, &batch) {
            fault = Some(Fault {
                limit: false,
                message: "provider events could not be stored",
            });
        }
        if fault.is_some() {
            break 'collect;
        }
    }
    drop(stream);
    if fault.is_some() {
        // 프로세스를 멈추고 실제 종료까지 기다립니다. 남은 이벤트는 검사하지 않으므로 저장하지 않습니다.
        let _ = adapter.cancel_run(&run_id).await;
        let mut rest = adapter.events(&run_id, events.len() as u64);
        let _ = tokio::time::timeout(DRAIN_TIMEOUT, async {
            while rest.next().await.is_some() {}
        })
        .await;
    }

    let mut outcome = run_outcome(&events);
    if let Some(fault) = &fault {
        outcome.status = if fault.limit {
            RunStatus::Failed
        } else {
            RunStatus::Interrupted
        };
        outcome.failure = fault.limit.then_some(FailureKind::ResourceLimit);
        outcome.message = Some(fault.message.into());
    }
    if outcome.status == RunStatus::Succeeded
        && let Err(message) = collect_outputs(&inner, &task, &workspace_id, &run_id, &events).await
    {
        outcome.status = RunStatus::Failed;
        outcome.failure = Some(FailureKind::Provider);
        outcome.message = Some(message);
    }
    let native_session_id = events.iter().find_map(|e| e.native_session_id.clone());
    let mut native_turn_ids: Vec<String> = Vec::new();
    for turn in events.iter().filter_map(|e| e.native_turn_id.as_ref()) {
        if !native_turn_ids.contains(turn) {
            native_turn_ids.push(turn.clone());
        }
    }
    let report = RunReport {
        run_id: run_id.clone(),
        status: outcome.status,
        failure: outcome.failure,
        message: outcome.message,
        native_session_id,
        native_turn_ids,
    };
    if let Some(scheduler) = inner.scheduler.get().and_then(Weak::upgrade) {
        // 보고를 저장하지 못하면 Run은 대조 대상으로 남습니다(재시작 때 `recover`).
        let _ = scheduler.on_run_finished(report.clone()).await;
    }
    inner.active.lock().unwrap().remove(&run_id);
    let mut left = Vec::new();
    inner.approvals.lock().unwrap().retain(|_, pending| {
        if pending.run_id == run_id {
            left.extend(pending.approval_id.clone());
            false
        } else {
            true
        }
    });
    if let Some(service) = inner.approval_service.get() {
        for approval_id in left {
            let _ = service.revoke(&approval_id, "the run ended").await;
        }
    }
    inner.board.remove(&run_id);
    let _ = inner.reports.send(report);
}

/// Provider 승인 요청의 행위입니다. 승인 기록과 전달 직전 재확인에 같은 값을 씁니다.
fn provider_action(request: &ApprovalRequiredPayload) -> ApprovalAction {
    ApprovalAction {
        action: request.action.clone(),
        target: request.target.clone().unwrap_or_default(),
        args_digest: request.args_digest.clone().unwrap_or_default(),
    }
}

/// 응답 가능한 승인 요청을 기록하고 목록에 넣은 뒤 기한 감시를 겁니다. 기록하지 못하면 바로 거부합니다.
async fn track_request(
    inner: &Arc<Inner>,
    adapter: &Arc<dyn AgentAdapter>,
    task: &TaskSpec,
    run_id: &str,
    request: ApprovalRequiredPayload,
    requested_at: &str,
) {
    let wait = inner.config.approval_timeout.max(Duration::from_secs(1));
    let deadline = clock::now_secs() + wait.as_secs();
    let expires_at = clock::format(deadline);
    let mut approval_id = None;
    if let Some(service) = inner.approval_service.get() {
        let recorded = service
            .request(ApprovalRequest {
                kind: ApprovalKind::Action,
                plan_id: task.plan_id.clone(),
                task_id: Some(task.id.clone()),
                run_id: Some(run_id.to_owned()),
                contract_revision: None,
                targets: vec![],
                action: Some(provider_action(&request)),
                user_only: false,
                expires_at: Some(expires_at.clone()),
            })
            .await;
        match recorded {
            Ok(decision) => approval_id = Some(decision.approval_id),
            Err(_) => {
                let _ = adapter
                    .answer_approval(run_id, &request.request_id, ApprovalAnswer::Deny)
                    .await;
                return;
            }
        }
    }
    let pending = PendingProviderApproval {
        run_id: run_id.to_owned(),
        task_id: task.id.clone(),
        plan_id: task.plan_id.clone(),
        request,
        requested_at: requested_at.to_owned(),
        approval_id,
        expires_at,
    };
    let request_id = pending.request.request_id.clone();
    inner
        .approvals
        .lock()
        .unwrap()
        .insert(request_id.clone(), pending.clone());
    let _ = inner.requests.send(pending);

    let weak = Arc::downgrade(inner);
    let adapter = adapter.clone();
    tokio::spawn(async move {
        // 초 단위 기한을 넘긴 뒤 깨어나도록 남은 초를 기다립니다.
        let left = deadline.saturating_sub(clock::now_secs());
        tokio::time::sleep(Duration::from_secs(left) + Duration::from_millis(100)).await;
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let Some(pending) = inner.approvals.lock().unwrap().remove(&request_id) else {
            return;
        };
        if let Some(service) = inner.approval_service.get() {
            let _ = service.expire_stale(&pending.plan_id).await;
        }
        let _ = adapter
            .answer_approval(&pending.run_id, &request_id, ApprovalAnswer::Deny)
            .await;
        let mut payload = JsonObject::new();
        payload.insert("event".into(), "provider-approval-expired".into());
        payload.insert("requestId".into(), request_id.clone().into());
        if let Some(approval_id) = &pending.approval_id {
            payload.insert("approvalId".into(), approval_id.clone().into());
        }
        let _ = inner.store.apply(WriteBatch::new(vec![StateWrite::Journal {
            scope: JournalScope {
                plan_id: Some(pending.plan_id),
                task_id: Some(pending.task_id),
                run_id: Some(pending.run_id),
            },
            kind: JournalKind::Control,
            payload,
        }]));
    });
}

/// 이벤트와 사용량을 남깁니다. 실패하면 `false`입니다.
fn persist(inner: &Inner, task: &TaskSpec, batch: &[ProviderEvent]) -> bool {
    if inner.store.append_run_events(batch).is_err() {
        return false;
    }
    let usage: Vec<StateWrite> = batch
        .iter()
        .filter_map(
            |event| match ProviderEventPayload::parse(event.kind, &event.payload) {
                Ok(ProviderEventPayload::Usage(usage)) => Some(StateWrite::Usage {
                    record: usage_record(task, &task.agent.provider, event, usage),
                }),
                _ => None,
            },
        )
        .collect();
    usage.is_empty() || inner.store.apply(WriteBatch::new(usage)).is_ok()
}

/// 성공한 Run의 출력을 등록하고 결과 참조를 붙입니다. 계약을 채우지 못하면 이유를 돌려줍니다.
async fn collect_outputs(
    inner: &Arc<Inner>,
    task: &TaskSpec,
    workspace_id: &str,
    run_id: &str,
    events: &[ProviderEvent],
) -> Result<(), String> {
    let record = inner
        .store
        .workspace(workspace_id)
        .map_err(|e| format!("workspace record could not be read: {e:?}"))?;
    let root = record
        .as_ref()
        .and_then(|w| w.root_path.clone())
        .map(PathBuf::from);
    let mut extra: Vec<ArtifactVersionRef> = Vec::new();
    let mut revision = None;
    if let Some(w) = &record
        && w.mode == WorkspaceMode::GitWorktree
        && !w.read_only
    {
        let rev = inner
            .workspace
            .freeze(workspace_id, &format!("telos: {} run {run_id}", task.id))
            .await
            .map_err(|e| format!("workspace could not be frozen: {e:?}"))?;
        let diff = inner
            .workspace
            .diff(workspace_id)
            .await
            .map_err(|e| format!("workspace diff failed: {e:?}"))?;
        extra.push(diff.diff);
        revision = Some(rev);
    }

    let mut reported = Vec::new();
    if let Some(root) = &root {
        for output in &task.outputs {
            if let Some(path) = &output.relative_path
                && root.join(path).is_file()
            {
                reported.push(ReportedOutput::WorkspaceFile {
                    output_name: output.name.clone(),
                    relative_path: path.clone(),
                });
            }
        }
    }
    let replies: Vec<_> = task
        .outputs
        .iter()
        .filter(|o| o.relative_path.is_none() && o.kind == ArtifactKind::Text)
        .collect();
    let text = assistant_text(events);
    if let [reply] = replies.as_slice()
        && !text.trim().is_empty()
    {
        reported.push(ReportedOutput::Inline {
            output_name: reply.name.clone(),
            content_type: reply
                .content_type
                .clone()
                .unwrap_or_else(|| "text/plain".into()),
            text,
        });
    }

    // Task MCP `report_task_result`로 이 Run이 이미 보고한 출력은 다시 모으지 않고 그대로 씁니다 (§9.2).
    let prior: Vec<_> = inner
        .store
        .task_artifacts(&task.id)
        .map_err(|e| format!("reported outputs could not be read: {e:?}"))?
        .into_iter()
        .filter(|v| v.run_id == run_id && v.task_revision == task.revision)
        .collect();
    reported.retain(|r| {
        let name = match r {
            ReportedOutput::WorkspaceFile { output_name, .. }
            | ReportedOutput::Inline { output_name, .. } => output_name,
        };
        !prior.iter().any(|v| &v.output_name == name)
    });
    let artifacts = inner.artifacts.clone();
    let spec = task.clone();
    let run = run_id.to_owned();
    let mut versions = tokio::task::spawn_blocking(move || {
        register_reported_outputs(
            artifacts.as_ref(),
            OutputOrigin {
                task: &spec,
                run_id: &run,
                workspace_root: root.as_deref(),
                source_revision: revision.as_deref(),
            },
            &reported,
        )
    })
    .await
    .map_err(|_| "output registration stopped".to_string())?
    .map_err(|e| format!("outputs could not be registered: {e:?}"))?;
    versions.extend(prior);
    let counted: Vec<_> = versions
        .iter()
        .filter(|v| {
            v.output_name != DIFF_OUTPUT_NAME
                && v.output_name != CAPSULE_OUTPUT_NAME
                && v.output_name != crate::mcp::REPORT_OUTPUT_NAME
        })
        .cloned()
        .collect();
    let issues = check_output_contract(&task.outputs, &counted);
    if !issues.is_empty() {
        return Err(format!("output contract not met: {issues:?}"));
    }
    let holder = ArtifactHolder::TaskResult {
        task_id: task.id.clone(),
        task_revision: task.revision,
        run_id: run_id.to_owned(),
    };
    for target in versions
        .iter()
        .map(|v| ArtifactVersionRef {
            artifact_id: v.artifact_id.clone(),
            version_id: v.version_id.clone(),
        })
        .chain(extra)
    {
        inner
            .artifacts
            .add_reference(&target, holder.clone())
            .map_err(|e| format!("result reference could not be added: {e:?}"))?;
    }
    Ok(())
}
