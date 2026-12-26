//! 로컬 검증 실행기 (Spec §11.1·§11.3, §13.1, H0 D8, VAL-01, VERIFY-01·02·06·07, GIT-08, PH1-VALIDATION).
//!
//! - `command` 검증은 해석된 설정의 `commands.<이름>`에 등록되고 `permissions.commands`가 허용한 명령만 실행합니다(H0 D8).
//!   등록되지 않은 이름, 허용 목록 밖 추가 인자, 임의 Shell 문자열 필드는 `NotAllowed`로 거부합니다.
//! - 계약 Revision과 대상 Artifact Version을 고정하고, Git 고정 Revision이 있으면 상태 디렉터리 아래 임시 detached worktree에서
//!   해당 Revision을 체크아웃해 실행한 뒤 정리합니다(§11.1, GIT-08).
//! - 실행 실패(`Failed`: 명령이 실행되어 0이 아닌 종료 코드 반환)와 Validator 오류·판정 불가(`Error`·`Inconclusive`:
//!   실행 불가, Timeout, 출력 읽기 오류·줄 상한 초과, 근거 저장 실패)를 분리합니다. 알 수 없는 결과를 `Passed`로 기록하지 않습니다.
//! - 모든 상태 전이(`Queued → Running → Finished` / `Cancelling → Cancelled`)를 `Store`에 남기고,
//!   명령 로그와 구조화 보고서를 Artifact로 저장해 `job.evidence`에 연결한 뒤 `Scheduler::on_validation_finished`로 알립니다.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{Value, json};
use telos_adapters::runtime::{
    ChildrenReaped, CommandSpec, NativeRuntime, OutputEvent, OutputLimits, OutputStream,
    ProcessRuntime, RuntimeError, StdinMode, TerminationCause,
};
use telos_schema::{
    ApprovalActor, ApprovalAnswer, ApprovalKind, ApprovalState, ArtifactHolder, ArtifactKind,
    ArtifactVersion, ArtifactVersionRef, CommandValidationParameters, TaskRecord, TaskStatus,
    ValidationCommand, ValidationContract, ValidationJob, ValidationJobStatus, ValidationKind,
    ValidationVerdict, WorkspaceMode,
};
use tokio::sync::watch;

use super::time::{self, Clock};
use super::{ApprovalRequest, ApprovalService, ValidationError, Validator};
use crate::artifact::{ArtifactError, ArtifactStore, NewArtifact};
use crate::config::{ConfigService, effective_permissions};
use crate::persistence::{StateWrite, Store, StoreError, WriteBatch};
use crate::scheduler::{Actor, Scheduler, SchedulerError, WaitKind};

/// 명령 출력 한 줄의 기본 최대 크기입니다(1 MiB). 넘으면 `LineTooLong`으로 판정 불가 오류 처리합니다.
pub const DEFAULT_MAX_LINE_BYTES: usize = 1024 * 1024;
/// 명령 출력 버퍼의 기본 상한입니다(4 MiB).
pub const DEFAULT_MAX_BUFFERED_BYTES: usize = 4 * 1024 * 1024;
/// 근거 로그 Artifact에 보관할 기본 최대 크기입니다(4 MiB).
pub const DEFAULT_MAX_LOG_BYTES: usize = 4 * 1024 * 1024;
/// 취소·Timeout 시 정상 종료를 기다리는 기본 유예 시간입니다.
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(3);

/// [`LocalValidator`]의 설정입니다.
#[derive(Debug, Clone)]
pub struct LocalValidatorConfig {
    /// 설정 해석과 Git 저장소 기준이 되는 프로젝트 루트입니다.
    pub project_root: PathBuf,
    /// Core 상태 디렉터리입니다. 고정 Revision 검증용 임시 detached worktree를 `<state_dir>/validation-worktrees/`에 둡니다.
    pub state_dir: PathBuf,
    /// Git 실행 파일입니다. 기본값은 `git`(PATH)입니다.
    pub git: PathBuf,
    pub max_line_bytes: usize,
    pub max_buffered_bytes: usize,
    pub max_log_bytes: usize,
    pub cancel_grace: Duration,
}

impl LocalValidatorConfig {
    pub fn new(project_root: impl Into<PathBuf>, state_dir: impl Into<PathBuf>) -> Self {
        Self {
            project_root: project_root.into(),
            state_dir: state_dir.into(),
            git: PathBuf::from("git"),
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
            max_buffered_bytes: DEFAULT_MAX_BUFFERED_BYTES,
            max_log_bytes: DEFAULT_MAX_LOG_BYTES,
            cancel_grace: DEFAULT_CANCEL_GRACE,
        }
    }
}

/// [`LocalValidator`]에 주입할 의존 모듈입니다. Core 모듈 사이는 `Arc<dyn Trait>`으로만 연결합니다(§19.6.2).
pub struct LocalValidatorDeps {
    pub config: LocalValidatorConfig,
    pub store: Arc<dyn Store>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub settings: Arc<dyn ConfigService>,
    pub scheduler: Arc<dyn Scheduler>,
    /// 프로세스 실행기. 생략하면 `NativeRuntime`을 씁니다.
    pub runtime: Option<Arc<dyn ProcessRuntime>>,
    /// 선택: `human` 검증 시작 시 사용자 전용 승인 요청을 생성할 승인 서비스입니다.
    pub approvals: Option<Arc<dyn ApprovalService>>,
    /// 현재 시각(Unix 초). 생략하면 시스템 시각입니다.
    pub clock: Option<Clock>,
}

struct ActiveJob {
    /// 상태 전이(`Queued → Running → Cancelling → Cancelled/Finished`)를 직렬화합니다.
    state_lock: Arc<tokio::sync::Mutex<()>>,
    cancel_tx: watch::Sender<bool>,
    done_tx: watch::Sender<bool>,
    done_rx: watch::Receiver<bool>,
}

struct Inner {
    config: LocalValidatorConfig,
    store: Arc<dyn Store>,
    artifacts: Arc<dyn ArtifactStore>,
    settings: Arc<dyn ConfigService>,
    scheduler: Arc<dyn Scheduler>,
    runtime: Arc<dyn ProcessRuntime>,
    approvals: Option<Arc<dyn ApprovalService>>,
    clock: Clock,
    active: Mutex<HashMap<String, Arc<ActiveJob>>>,
}

/// 로컬 Host에서 검증 Job을 실행하는 [`Validator`] 구현입니다.
#[derive(Clone)]
pub struct LocalValidator {
    inner: Arc<Inner>,
}

/// 실행할 검증 계획입니다. `start`의 사전 검사에서 모든 허용·대상·Revision 검사를 끝내고 만듭니다.
enum ExecutionPlan {
    Command {
        command_name: String,
        definition: ValidationCommand,
        extra_args: Vec<String>,
        workspace: CommandWorkspace,
    },
    File {
        targets: Vec<ArtifactVersion>,
    },
    Checksum {
        targets: Vec<ArtifactVersion>,
    },
    Schema {
        targets: Vec<ArtifactVersion>,
    },
    Human {
        plan_id: String,
        task_id: String,
    },
}

enum CommandWorkspace {
    /// 고정된 Git Commit Revision을 임시 detached worktree로 체크아웃해 실행합니다 (§11.1, GIT-08).
    FrozenGit { git_root: PathBuf, commit: String },
    /// Git이 아닌 Workspace(`directory`·`none`)의 실행 폴더입니다.
    Directory(PathBuf),
}

struct ValidationOutcome {
    verdict: ValidationVerdict,
    message: Option<String>,
    evidence: Vec<ArtifactVersionRef>,
}

impl LocalValidator {
    pub fn new(deps: LocalValidatorDeps) -> Self {
        Self {
            inner: Arc::new(Inner {
                config: deps.config,
                store: deps.store,
                artifacts: deps.artifacts,
                settings: deps.settings,
                scheduler: deps.scheduler,
                runtime: deps.runtime.unwrap_or_else(|| Arc::new(NativeRuntime)),
                approvals: deps.approvals,
                clock: deps.clock.unwrap_or_else(time::system_clock),
                active: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// 진행 중인 검증 Job이 끝날 때까지 기다린 뒤 최종 저장된 [`ValidationJob`]을 돌려줍니다.
    /// 이미 종료(`Finished`·`Cancelled`)된 Job이면 즉시 반환합니다.
    pub async fn wait(&self, validation_id: &str) -> Result<ValidationJob, ValidationError> {
        let maybe_rx = {
            let guard = self.inner.active.lock().unwrap_or_else(|e| e.into_inner());
            guard.get(validation_id).map(|job| job.done_rx.clone())
        };
        if let Some(mut rx) = maybe_rx {
            while !*rx.borrow() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        }
        self.inner
            .store
            .validation(validation_id)
            .map_err(store_error)?
            .ok_or_else(|| not_found("validation", validation_id))
    }

    /// `human` 검증에 연결된 사용자 전용 [`ApprovalDecision`] 결과를 반영해 검증을 마칩니다 (§11.2, VAL-01, SAFE-05).
    /// 마스터 결정은 거부(`Forbidden`)하며 대상·계약 Revision이 일치하는 사용자 결정만 수용합니다.
    pub async fn finish_human(
        &self,
        validation_id: &str,
        approval_id: &str,
    ) -> Result<ValidationJob, ValidationError> {
        let inner = &self.inner;
        let state_lock = {
            let guard = inner.active.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .get(validation_id)
                .map(|a| a.state_lock.clone())
                .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(())))
        };
        let _lock = state_lock.lock().await;

        let mut job = inner
            .store
            .validation(validation_id)
            .map_err(store_error)?
            .ok_or_else(|| not_found("validation", validation_id))?;
        if job.contract.kind != ValidationKind::Human {
            return Err(ValidationError::NotAllowed {
                reason: format!("validation {validation_id} is not a human validation"),
            });
        }
        if matches!(
            job.status,
            ValidationJobStatus::Finished | ValidationJobStatus::Cancelled
        ) {
            return Err(ValidationError::VersionConflict {
                entity: format!("validation:{validation_id} is already {:?}", job.status),
            });
        }

        let approval = inner
            .store
            .approval(approval_id)
            .map_err(store_error)?
            .ok_or_else(|| not_found("approval", approval_id))?;

        // §11.2: human 검증은 실제 사용자 판단을 요구하며 마스터가 대신 통과시키지 않습니다.
        if !approval.user_only || matches!(approval.decided_by, Some(ApprovalActor::Master { .. }))
        {
            return Err(ValidationError::Forbidden {
                reason: format!(
                    "human validation {validation_id} requires a user-only decision by User"
                ),
            });
        }
        if approval.task_id.as_deref() != Some(job.task_id.as_str())
            || approval.contract_revision != Some(job.task_revision)
        {
            return Err(ValidationError::NotAllowed {
                reason: format!(
                    "approval {approval_id} does not match task {} revision {}",
                    job.task_id, job.task_revision
                ),
            });
        }
        if target_set(&approval.targets) != target_set(&job.targets) {
            return Err(ValidationError::NotAllowed {
                reason: format!(
                    "approval {approval_id} targets do not match validation {validation_id}"
                ),
            });
        }

        let (verdict, message) = match approval.state {
            ApprovalState::Granted | ApprovalState::Consumed => {
                if approval.decided_by != Some(ApprovalActor::User)
                    || approval.answer != Some(ApprovalAnswer::Allow)
                {
                    return Err(ValidationError::Forbidden {
                        reason: format!(
                            "human validation {validation_id} requires User Allow decision"
                        ),
                    });
                }
                (
                    ValidationVerdict::Passed,
                    format!("approved by user via {approval_id}"),
                )
            }
            ApprovalState::Denied => (
                ValidationVerdict::Failed,
                format!("denied by user via {approval_id}"),
            ),
            ApprovalState::Expired => (
                ValidationVerdict::Inconclusive,
                format!("approval {approval_id} expired"),
            ),
            ApprovalState::Revoked => (
                ValidationVerdict::Inconclusive,
                format!("approval {approval_id} was revoked"),
            ),
            ApprovalState::Pending => {
                return Err(ValidationError::NotAllowed {
                    reason: format!("approval {approval_id} is still pending"),
                });
            }
        };

        let expected = job.state_version;
        job.status = ValidationJobStatus::Finished;
        job.verdict = Some(verdict);
        job.message = Some(message);
        job.finished_at = Some(time::format((inner.clock)()));
        inner
            .store
            .apply(WriteBatch::new(vec![StateWrite::Validation {
                job: job.clone(),
                expected_version: Some(expected),
            }]))
            .map_err(store_error)?;
        job.state_version = expected + 1;

        if let Some(active) = inner
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(validation_id)
        {
            let _ = active.done_tx.send(true);
        }

        // WaitingUser 상태였으면 Validating으로 복귀시킨 뒤 판정을 알립니다 (§9.4).
        if let Ok(Some(task)) = inner.store.task(&job.task_id)
            && task.status == TaskStatus::WaitingUser
        {
            let _ = inner.scheduler.end_wait(Actor::Core, &job.task_id).await;
        }
        let _ = inner
            .scheduler
            .on_validation_finished(&job.task_id, validation_id)
            .await;
        Ok(job)
    }
}

#[async_trait]
impl Validator for LocalValidator {
    async fn start(
        &self,
        task_id: &str,
        task_revision: u32,
        contract: ValidationContract,
        targets: Vec<ArtifactVersionRef>,
    ) -> Result<ValidationJob, ValidationError> {
        let inner = self.inner.clone();

        // 1) Task·Revision·계약 고정 검사 (VERIFY-06, §11.1)
        let task = inner
            .store
            .task(task_id)
            .map_err(store_error)?
            .ok_or_else(|| not_found("task", task_id))?;
        if task.spec.revision != task_revision {
            return Err(ValidationError::VersionConflict {
                entity: format!(
                    "task:{task_id} revision {} does not match requested {task_revision}",
                    task.spec.revision
                ),
            });
        }
        if let Some(pinned) = task.spec.validation.iter().find(|c| c.id == contract.id)
            && pinned != &contract
        {
            return Err(ValidationError::NotAllowed {
                reason: format!(
                    "validation contract '{}' differs from the pinned task contract",
                    contract.id
                ),
            });
        }
        if !matches!(task.status, TaskStatus::Executed | TaskStatus::Validating) {
            return Err(ValidationError::NotAllowed {
                reason: format!(
                    "task {task_id} cannot be validated from status {:?}",
                    task.status
                ),
            });
        }

        // 2) 대상 Artifact Version 존재·소유·Revision·출력 이름 검사 (§11.1, §11.3, VERIFY-07)
        let target_versions = inner.verify_targets(&task, task_revision, &contract, &targets)?;

        // 3) 검증 종류별 사전 검사 (H0 D8, VAL-01, GIT-08)
        let plan = inner.prepare_plan(&task, &contract, target_versions)?;

        // 4) Executed 상태면 Scheduler에 검증 진입을 알립니다 (§9.4, PH1-SCHED).
        if task.status == TaskStatus::Executed {
            match inner.scheduler.begin_validation(Actor::Core, task_id).await {
                Ok(_) => {}
                Err(SchedulerError::InvalidTransition { .. }) => {
                    // 동시 start()가 이미 Validating으로 옮겼으면 계속 진행합니다.
                    let latest = inner
                        .store
                        .task(task_id)
                        .map_err(store_error)?
                        .ok_or_else(|| not_found("task", task_id))?;
                    if latest.status != TaskStatus::Validating {
                        return Err(ValidationError::NotAllowed {
                            reason: format!(
                                "task {task_id} is in status {:?}, expected Validating",
                                latest.status
                            ),
                        });
                    }
                }
                Err(err) => return Err(scheduler_error(err)),
            }
        }

        // 5) ValidationJob 초기 상태(Queued)와 대상 Artifact 참조를 저장합니다 (§11.1, ART-03).
        let validation_id = new_id("val")?;
        let now_text = time::format((inner.clock)());
        let mut job = ValidationJob {
            validation_id: validation_id.clone(),
            task_id: task_id.to_string(),
            task_revision,
            contract,
            targets: targets.clone(),
            status: ValidationJobStatus::Queued,
            state_version: 0,
            verdict: None,
            evidence: Vec::new(),
            message: None,
            created_at: now_text,
            finished_at: None,
        };
        inner
            .store
            .apply(WriteBatch::new(vec![StateWrite::Validation {
                job: job.clone(),
                expected_version: None,
            }]))
            .map_err(store_error)?;
        job.state_version = 1;

        let holder = ArtifactHolder::Validation {
            validation_id: validation_id.clone(),
        };
        let mut seen = HashSet::new();
        for target in &targets {
            if seen.insert(target.clone()) {
                inner
                    .artifacts
                    .add_reference(target, holder.clone())
                    .map_err(artifact_error)?;
            }
        }

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (done_tx, done_rx) = watch::channel(false);
        let active = Arc::new(ActiveJob {
            state_lock: Arc::new(tokio::sync::Mutex::new(())),
            cancel_tx,
            done_tx,
            done_rx,
        });
        inner
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(validation_id.clone(), active.clone());

        // 6) Human 검증은 사용자 승인 대기로 두고, 자동 검증은 백그라운드 Task에서 실행합니다.
        match plan {
            ExecutionPlan::Human {
                plan_id,
                task_id: human_task_id,
            } => {
                let mut waiting_for = vec![validation_id.clone()];
                let mut approval_note = "awaiting user-only decision".to_string();
                if let Some(approvals) = &inner.approvals {
                    let decision = approvals
                        .request(ApprovalRequest {
                            kind: ApprovalKind::ResultReview,
                            plan_id,
                            task_id: Some(human_task_id),
                            run_id: None,
                            contract_revision: Some(task_revision),
                            targets: targets.clone(),
                            action: None,
                            user_only: true,
                            expires_at: None,
                        })
                        .await?;
                    waiting_for = vec![decision.approval_id.clone()];
                    approval_note = format!("awaiting user-only approval {}", decision.approval_id);
                }
                {
                    let _lock = active.state_lock.lock().await;
                    let expected = job.state_version;
                    job.status = ValidationJobStatus::Running;
                    job.message = Some(approval_note);
                    inner
                        .store
                        .apply(WriteBatch::new(vec![StateWrite::Validation {
                            job: job.clone(),
                            expected_version: Some(expected),
                        }]))
                        .map_err(store_error)?;
                    job.state_version = expected + 1;
                }
                let _ = inner
                    .scheduler
                    .begin_wait(Actor::Core, task_id, WaitKind::User, waiting_for, None)
                    .await;
                Ok(job)
            }
            auto_plan => {
                let job_for_task = job.clone();
                tokio::spawn(async move {
                    inner
                        .run_job(job_for_task, auto_plan, active, cancel_rx)
                        .await;
                });
                Ok(job)
            }
        }
    }

    async fn cancel(&self, validation_id: &str) -> Result<bool, ValidationError> {
        let inner = &self.inner;
        let active = {
            let guard = inner.active.lock().unwrap_or_else(|e| e.into_inner());
            guard.get(validation_id).cloned()
        };

        if let Some(active) = active {
            let _lock = active.state_lock.lock().await;
            let mut job = inner
                .store
                .validation(validation_id)
                .map_err(store_error)?
                .ok_or_else(|| not_found("validation", validation_id))?;
            match job.status {
                ValidationJobStatus::Finished | ValidationJobStatus::Cancelled => return Ok(false),
                ValidationJobStatus::Cancelling => {
                    let _ = active.cancel_tx.send(true);
                    return Ok(true);
                }
                ValidationJobStatus::Queued | ValidationJobStatus::Running => {
                    let expected = job.state_version;
                    if job.contract.kind == ValidationKind::Human {
                        // Human 검증은 별도 실행 프로세스가 없으므로 바로 Cancelled로 확정합니다.
                        job.status = ValidationJobStatus::Cancelled;
                        job.verdict = None;
                        job.message = Some("human validation cancelled".into());
                        job.finished_at = Some(time::format((inner.clock)()));
                        inner
                            .store
                            .apply(WriteBatch::new(vec![StateWrite::Validation {
                                job: job.clone(),
                                expected_version: Some(expected),
                            }]))
                            .map_err(store_error)?;
                        inner
                            .active
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(validation_id);
                        let _ = active.done_tx.send(true);
                        if let Ok(Some(task)) = inner.store.task(&job.task_id)
                            && task.status == TaskStatus::WaitingUser
                        {
                            let _ = inner.scheduler.end_wait(Actor::Core, &job.task_id).await;
                        }
                        let _ = inner
                            .scheduler
                            .on_validation_finished(&job.task_id, validation_id)
                            .await;
                        return Ok(true);
                    }
                    job.status = ValidationJobStatus::Cancelling;
                    job.message = Some("cancellation requested".into());
                    inner
                        .store
                        .apply(WriteBatch::new(vec![StateWrite::Validation {
                            job,
                            expected_version: Some(expected),
                        }]))
                        .map_err(store_error)?;
                    let _ = active.cancel_tx.send(true);
                    return Ok(true);
                }
            }
        }

        // 재시작 등으로 메모리에 활성 작업이 없는 미완 Job은 저장소에서 바로 Cancelled로 정리합니다.
        let mut job = inner
            .store
            .validation(validation_id)
            .map_err(store_error)?
            .ok_or_else(|| not_found("validation", validation_id))?;
        match job.status {
            ValidationJobStatus::Finished | ValidationJobStatus::Cancelled => Ok(false),
            ValidationJobStatus::Queued
            | ValidationJobStatus::Running
            | ValidationJobStatus::Cancelling => {
                let expected = job.state_version;
                job.status = ValidationJobStatus::Cancelled;
                job.verdict = None;
                job.message = Some("validation cancelled".into());
                job.finished_at = Some(time::format((inner.clock)()));
                inner
                    .store
                    .apply(WriteBatch::new(vec![StateWrite::Validation {
                        job: job.clone(),
                        expected_version: Some(expected),
                    }]))
                    .map_err(store_error)?;
                let _ = inner
                    .scheduler
                    .on_validation_finished(&job.task_id, validation_id)
                    .await;
                Ok(true)
            }
        }
    }
}

impl Inner {
    fn verify_targets(
        &self,
        task: &TaskRecord,
        task_revision: u32,
        contract: &ValidationContract,
        targets: &[ArtifactVersionRef],
    ) -> Result<Vec<ArtifactVersion>, ValidationError> {
        let mut versions = Vec::with_capacity(targets.len());
        let mut covered_outputs = HashSet::new();
        for target in targets {
            let ver = self
                .store
                .artifact_version(target)
                .map_err(store_error)?
                .ok_or_else(|| {
                    not_found(
                        "artifact",
                        &format!("{}/{}", target.artifact_id, target.version_id),
                    )
                })?;
            if ver.task_id != task.spec.id {
                return Err(ValidationError::NotAllowed {
                    reason: format!(
                        "target artifact {}/{} belongs to task {}, not {}",
                        target.artifact_id, target.version_id, ver.task_id, task.spec.id
                    ),
                });
            }
            if ver.task_revision != task_revision {
                return Err(ValidationError::VersionConflict {
                    entity: format!(
                        "artifact:{}/{} belongs to revision {}, expected {task_revision}",
                        target.artifact_id, target.version_id, ver.task_revision
                    ),
                });
            }
            covered_outputs.insert(ver.output_name.clone());
            versions.push(ver);
        }
        for required_output in &contract.target_output_names {
            if !covered_outputs.contains(required_output) {
                return Err(ValidationError::NotFound {
                    entity: format!("target-output:{required_output}"),
                });
            }
        }
        Ok(versions)
    }

    fn prepare_plan(
        &self,
        task: &TaskRecord,
        contract: &ValidationContract,
        targets: Vec<ArtifactVersion>,
    ) -> Result<ExecutionPlan, ValidationError> {
        match contract.kind {
            ValidationKind::Command => {
                // H0 D8: 설정에 이름 붙인 명령과 허용 추가 인자만 받습니다. 임의 Shell 문자열 필드는 거부합니다.
                let params: CommandValidationParameters = serde_json::from_value(Value::Object(
                    contract.parameters.clone(),
                ))
                .map_err(|e| ValidationError::NotAllowed {
                    reason: format!("invalid command validation parameters: {e}"),
                })?;
                let (resolved, _) =
                    self.settings
                        .resolve(&self.config.project_root)
                        .map_err(|e| ValidationError::NotAllowed {
                            reason: format!("configuration could not be resolved: {e:?}"),
                        })?;
                let key = format!("commands.{}", params.command);
                let setting = resolved
                    .settings
                    .iter()
                    .find(|s| s.key == key)
                    .ok_or_else(|| ValidationError::NotAllowed {
                        reason: format!(
                            "validation command '{}' is not registered in config",
                            params.command
                        ),
                    })?;
                let definition: ValidationCommand = serde_json::from_value(setting.value.clone())
                    .map_err(|e| ValidationError::NotAllowed {
                    reason: format!("invalid validation command '{}': {e}", params.command),
                })?;
                if definition.program.trim().is_empty() || definition.timeout_secs == 0 {
                    return Err(ValidationError::NotAllowed {
                        reason: format!(
                            "validation command '{}' has empty program or zero timeout",
                            params.command
                        ),
                    });
                }

                // CFG-02, SAFE-01, VERIFY-06: 권한 상한(`permissions.commands`)의 허용 목록도 함께 확인합니다.
                let permissions = effective_permissions(&resolved, &[]).map_err(|e| {
                    ValidationError::NotAllowed {
                        reason: format!("permissions could not be resolved: {e:?}"),
                    }
                })?;
                if !permissions.commands.iter().any(|c| c == &params.command) {
                    return Err(ValidationError::NotAllowed {
                        reason: format!(
                            "validation command '{}' is not permitted by effective permissions",
                            params.command
                        ),
                    });
                }

                for extra in &params.args {
                    if !definition.allowed_extra_args.iter().any(|a| a == extra) {
                        return Err(ValidationError::NotAllowed {
                            reason: format!(
                                "extra argument '{extra}' is not allowed for validation command '{}'",
                                params.command
                            ),
                        });
                    }
                }

                let workspace = self.resolve_command_workspace(task, &targets)?;
                Ok(ExecutionPlan::Command {
                    command_name: params.command,
                    definition,
                    extra_args: params.args,
                    workspace,
                })
            }
            ValidationKind::File => Ok(ExecutionPlan::File { targets }),
            ValidationKind::Checksum => Ok(ExecutionPlan::Checksum { targets }),
            ValidationKind::Schema => Ok(ExecutionPlan::Schema { targets }),
            ValidationKind::Human => Ok(ExecutionPlan::Human {
                plan_id: task.spec.plan_id.clone(),
                task_id: task.spec.id.clone(),
            }),
            // P1 범위 검증 종류는 미지원으로 명시 거부합니다 (Spec §11.1, AGENTS.md).
            ValidationKind::Assertion
            | ValidationKind::AiReview
            | ValidationKind::Visual
            | ValidationKind::Custom => Err(ValidationError::NotAllowed {
                reason: format!(
                    "validation kind {:?} is not supported in Phase 1 P0",
                    contract.kind
                ),
            }),
        }
    }

    /// 대상 Artifact가 고정한 Workspace Revision을 해석합니다 (§11.1, GIT-08).
    fn resolve_command_workspace(
        &self,
        task: &TaskRecord,
        targets: &[ArtifactVersion],
    ) -> Result<CommandWorkspace, ValidationError> {
        let mut commits: Vec<String> = Vec::new();
        for ver in targets {
            if let Some(rev) = &ver.source_revision
                && (ver.kind == ArtifactKind::Diff || is_git_commit_sha(rev))
                && !commits.contains(rev)
            {
                commits.push(rev.clone());
            }
        }
        if commits.len() > 1 {
            return Err(ValidationError::NotAllowed {
                reason: format!(
                    "target artifacts reference conflicting git revisions: {}",
                    commits.join(", ")
                ),
            });
        }

        if let Some(commit) = commits.into_iter().next() {
            let git_root = self.find_git_root(task)?;
            self.verify_git_commit(&git_root, &commit)?;
            return Ok(CommandWorkspace::FrozenGit { git_root, commit });
        }

        match task.spec.workspace.mode {
            WorkspaceMode::GitWorktree if !task.spec.workspace.read_only => {
                // 쓰기 Git Worktree 검증은 대상 Artifact에 고정된 Commit Revision이 있어야 합니다 (§11.1, GIT-08).
                Err(ValidationError::NotAllowed {
                    reason:
                        "writable git-worktree validation targets must pin a frozen commit revision"
                            .into(),
                })
            }
            WorkspaceMode::GitWorktree => {
                // 읽기 전용 Git Worktree: Workspace baseline Commit이 있으면 그 Revision으로 고정합니다.
                if let Some(ws) = self.task_workspace(task)?
                    && let Some(base) = ws.baseline
                {
                    let git_root = PathBuf::from(&base.git_root);
                    self.verify_git_commit(&git_root, &base.base_commit)?;
                    return Ok(CommandWorkspace::FrozenGit {
                        git_root,
                        commit: base.base_commit,
                    });
                }
                Ok(CommandWorkspace::Directory(
                    self.config.project_root.clone(),
                ))
            }
            WorkspaceMode::Directory => {
                let dir = self
                    .task_workspace(task)?
                    .and_then(|ws| ws.root_path)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.config.project_root.clone());
                Ok(CommandWorkspace::Directory(dir))
            }
            WorkspaceMode::None => Ok(CommandWorkspace::Directory(
                self.config.project_root.clone(),
            )),
            other => Err(ValidationError::NotAllowed {
                reason: format!("workspace mode {other:?} is not supported for validation"),
            }),
        }
    }

    fn task_workspace(
        &self,
        task: &TaskRecord,
    ) -> Result<Option<telos_schema::WorkspaceRecord>, ValidationError> {
        let workspace_id = task
            .spec
            .workspace
            .workspace_id
            .clone()
            .unwrap_or_else(|| format!("ws-{}", task.spec.id));
        if let Some(ws) = self.store.workspace(&workspace_id).map_err(store_error)? {
            return Ok(Some(ws));
        }
        let mut list = self
            .store
            .task_workspaces(&task.spec.id)
            .map_err(store_error)?;
        Ok(list.pop())
    }

    fn find_git_root(&self, task: &TaskRecord) -> Result<PathBuf, ValidationError> {
        if let Some(ws) = self.task_workspace(task)?
            && let Some(base) = ws.baseline
        {
            let root = PathBuf::from(base.git_root);
            if root.is_dir() {
                return Ok(root);
            }
        }
        let out = Command::new(&self.config.git)
            .arg("-C")
            .arg(&self.config.project_root)
            .args(["rev-parse", "--show-toplevel"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .map_err(|e| ValidationError::Storage {
                message: format!("failed to run git: {e}"),
            })?;
        if !out.status.success() {
            return Err(ValidationError::NotFound {
                entity: format!("git-root:{}", self.config.project_root.display()),
            });
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(PathBuf::from(text))
    }

    fn verify_git_commit(&self, git_root: &Path, commit: &str) -> Result<(), ValidationError> {
        let out = Command::new(&self.config.git)
            .arg("-C")
            .arg(git_root)
            .args(["rev-parse", "--verify", &format!("{commit}^{{commit}}")])
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .map_err(|e| ValidationError::Storage {
                message: format!("failed to verify git commit {commit}: {e}"),
            })?;
        if !out.status.success() {
            return Err(ValidationError::NotFound {
                entity: format!("git-revision:{commit}"),
            });
        }
        Ok(())
    }

    async fn run_job(
        self: Arc<Self>,
        job: ValidationJob,
        plan: ExecutionPlan,
        active: Arc<ActiveJob>,
        mut cancel_rx: watch::Receiver<bool>,
    ) {
        let validation_id = job.validation_id.clone();
        let task_id = job.task_id.clone();

        // Queued → Running 전이. 그사이 취소가 접수됐으면 실행하지 않고 바로 Cancelled로 마칩니다.
        let started = {
            let _lock = active.state_lock.lock().await;
            match self.store.validation(&validation_id) {
                Ok(Some(mut current)) => match current.status {
                    ValidationJobStatus::Cancelling | ValidationJobStatus::Cancelled => {
                        if current.status == ValidationJobStatus::Cancelling {
                            let expected = current.state_version;
                            current.status = ValidationJobStatus::Cancelled;
                            current.verdict = None;
                            current.message = Some("cancelled before execution started".into());
                            current.finished_at = Some(time::format((self.clock)()));
                            let _ =
                                self.store
                                    .apply(WriteBatch::new(vec![StateWrite::Validation {
                                        job: current,
                                        expected_version: Some(expected),
                                    }]));
                        }
                        false
                    }
                    ValidationJobStatus::Queued => {
                        let expected = current.state_version;
                        current.status = ValidationJobStatus::Running;
                        self.store
                            .apply(WriteBatch::new(vec![StateWrite::Validation {
                                job: current,
                                expected_version: Some(expected),
                            }]))
                            .is_ok()
                    }
                    _ => false,
                },
                _ => false,
            }
        };

        if !started {
            self.finish_active(&validation_id, &active);
            let _ = self
                .scheduler
                .on_validation_finished(&task_id, &validation_id)
                .await;
            return;
        }

        let outcome = match plan {
            ExecutionPlan::Command {
                command_name,
                definition,
                extra_args,
                workspace,
            } => {
                self.execute_command(
                    &job,
                    &command_name,
                    &definition,
                    &extra_args,
                    workspace,
                    &mut cancel_rx,
                )
                .await
            }
            ExecutionPlan::File { targets } => self.execute_file(&job, &targets),
            ExecutionPlan::Checksum { targets } => self.execute_checksum(&job, &targets),
            ExecutionPlan::Schema { targets } => self.execute_schema(&job, &targets),
            ExecutionPlan::Human { .. } => unreachable!("human validation does not run in worker"),
        };

        // 최종 상태를 저장합니다. 실행 중 취소 요청이 왔으면 Cancelled로 확정합니다 (§11.1).
        {
            let _lock = active.state_lock.lock().await;
            if let Ok(Some(mut current)) = self.store.validation(&validation_id)
                && !matches!(
                    current.status,
                    ValidationJobStatus::Finished | ValidationJobStatus::Cancelled
                )
            {
                let expected = current.state_version;
                let cancelled =
                    current.status == ValidationJobStatus::Cancelling || *cancel_rx.borrow();
                current.evidence = outcome.evidence;
                current.finished_at = Some(time::format((self.clock)()));
                if cancelled {
                    current.status = ValidationJobStatus::Cancelled;
                    current.verdict = None;
                    current.message = outcome
                        .message
                        .or_else(|| Some("validation cancelled".into()));
                } else {
                    current.status = ValidationJobStatus::Finished;
                    current.verdict = Some(outcome.verdict);
                    current.message = outcome.message;
                }
                let _ = self
                    .store
                    .apply(WriteBatch::new(vec![StateWrite::Validation {
                        job: current,
                        expected_version: Some(expected),
                    }]));
            }
        }

        self.finish_active(&validation_id, &active);
        let _ = self
            .scheduler
            .on_validation_finished(&task_id, &validation_id)
            .await;
    }

    fn finish_active(&self, validation_id: &str, active: &Arc<ActiveJob>) {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(validation_id);
        let _ = active.done_tx.send(true);
    }

    async fn execute_command(
        &self,
        job: &ValidationJob,
        command_name: &str,
        definition: &ValidationCommand,
        extra_args: &[String],
        workspace: CommandWorkspace,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> ValidationOutcome {
        let started_at = time::format((self.clock)());
        let timer = Instant::now();

        let mut argv: Vec<String> = definition.args.clone();
        argv.extend(extra_args.iter().cloned());

        // 고정 Git Revision이면 임시 detached worktree를 만들어 그 안에서 실행합니다.
        let (cwd, temp_worktree, frozen_revision) = match workspace {
            CommandWorkspace::FrozenGit { git_root, commit } => {
                let worktree_dir = self
                    .config
                    .state_dir
                    .join("validation-worktrees")
                    .join(&job.validation_id);
                let git = self.config.git.clone();
                let root_clone = git_root.clone();
                let dir_clone = worktree_dir.clone();
                let commit_clone = commit.clone();
                let checkout = tokio::task::spawn_blocking(move || {
                    create_detached_worktree(&git, &root_clone, &dir_clone, &commit_clone)
                })
                .await;
                match checkout {
                    Ok(Ok(())) => (
                        worktree_dir.clone(),
                        Some((git_root, worktree_dir)),
                        Some(commit),
                    ),
                    Ok(Err(reason)) => {
                        return self.record_command_error(
                            job,
                            command_name,
                            &definition.program,
                            &argv,
                            Some(commit),
                            &started_at,
                            timer.elapsed(),
                            format!("failed to prepare frozen workspace revision: {reason}"),
                        );
                    }
                    Err(e) => {
                        return self.record_command_error(
                            job,
                            command_name,
                            &definition.program,
                            &argv,
                            Some(commit),
                            &started_at,
                            timer.elapsed(),
                            format!("worktree preparation task failed: {e}"),
                        );
                    }
                }
            }
            CommandWorkspace::Directory(dir) => (dir, None, None),
        };

        let spec = CommandSpec {
            program: resolve_program_path(&definition.program),
            args: argv.iter().map(OsString::from).collect(),
            cwd,
            env: Vec::new(),
            stdin: StdinMode::Null,
            limits: OutputLimits {
                max_line_bytes: self.config.max_line_bytes,
                max_buffered_bytes: self.config.max_buffered_bytes,
            },
        };

        let spawned = self.runtime.spawn(spec).await;
        let handle = match spawned {
            Ok(h) => h,
            Err(err) => {
                self.cleanup_worktree(temp_worktree).await;
                return self.record_command_error(
                    job,
                    command_name,
                    &definition.program,
                    &argv,
                    frozen_revision,
                    &started_at,
                    timer.elapsed(),
                    format!("failed to start command '{command_name}': {err}"),
                );
            }
        };

        let output_stream = match handle.take_output() {
            Ok(s) => s,
            Err(err) => {
                let _ = handle.terminate(self.config.cancel_grace).await;
                self.cleanup_worktree(temp_worktree).await;
                return self.record_command_error(
                    job,
                    command_name,
                    &definition.program,
                    &argv,
                    frozen_revision,
                    &started_at,
                    timer.elapsed(),
                    format!("failed to capture command output: {err}"),
                );
            }
        };

        let max_log_bytes = self.config.max_log_bytes;
        let collector = tokio::spawn(collect_output(output_stream, max_log_bytes));

        let timeout = Duration::from_secs(definition.timeout_secs);
        let sleep = tokio::time::sleep(timeout);
        tokio::pin!(sleep);

        enum WaitResult {
            Exited(Result<telos_adapters::runtime::ExitStatus, RuntimeError>),
            TimedOut,
            Cancelled,
        }

        let wait_result = tokio::select! {
            res = handle.wait() => WaitResult::Exited(res),
            _ = &mut sleep => WaitResult::TimedOut,
            _ = wait_for_cancel(cancel_rx) => WaitResult::Cancelled,
        };

        let mut timed_out = false;
        let mut cancelled = false;
        let mut termination_note: Option<String> = None;

        let exit_status = match wait_result {
            WaitResult::Exited(Ok(status)) => Some(status),
            WaitResult::Exited(Err(err)) => {
                termination_note = Some(format!("process wait error: {err}"));
                None
            }
            WaitResult::TimedOut => {
                timed_out = true;
                match handle.terminate(self.config.cancel_grace).await {
                    Ok(report) => {
                        if report.children != ChildrenReaped::All {
                            termination_note = Some(format!(
                                "timed out after {}s (children: {:?})",
                                definition.timeout_secs, report.children
                            ));
                        }
                        Some(report.status)
                    }
                    Err(err) => {
                        termination_note = Some(format!(
                            "timed out after {}s and termination could not be confirmed: {err}",
                            definition.timeout_secs
                        ));
                        None
                    }
                }
            }
            WaitResult::Cancelled => {
                cancelled = true;
                match handle.terminate(self.config.cancel_grace).await {
                    Ok(report) => Some(report.status),
                    Err(err) => {
                        termination_note = Some(format!(
                            "cancelled, but termination could not be confirmed: {err}"
                        ));
                        None
                    }
                }
            }
        };

        // 프로세스 종료 뒤 남은 출력 스트림을 회수합니다.
        let collected = match tokio::time::timeout(
            self.config.cancel_grace + Duration::from_secs(2),
            collector,
        )
        .await
        {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => CollectedOutput::error(format!("output collector panicked: {e}")),
            Err(_) => {
                CollectedOutput::error("output stream did not close after process exit".into())
            }
        };

        // Windows에서 열린 디렉터리 핸들이 남지 않도록 프로세스·스트림이 끝난 뒤 Worktree를 지웁니다.
        self.cleanup_worktree(temp_worktree).await;

        let duration_ms = timer.elapsed().as_millis() as u64;
        let finished_at = time::format((self.clock)());

        // 판정 분류 (§11.1):
        // - 실패(Failed): 명령이 정상 실행돼 0이 아닌 종료 코드를 반환하고 출력이 정상 읽힘
        // - 판정 불가(Inconclusive): Timeout
        // - Validator 오류(Error): 출력 읽기 오류/줄 상한 초과, wait 실패, 외부/미확인 종료, 근거 저장 실패
        let (mut verdict, mut message) = if cancelled {
            (
                ValidationVerdict::Inconclusive,
                termination_note.unwrap_or_else(|| "validation cancelled".into()),
            )
        } else if timed_out {
            (
                ValidationVerdict::Inconclusive,
                termination_note.unwrap_or_else(|| {
                    format!(
                        "validation command '{command_name}' timed out after {}s",
                        definition.timeout_secs
                    )
                }),
            )
        } else if let Some(err_msg) = &collected.output_error {
            (
                ValidationVerdict::Error,
                format!("validation command '{command_name}' output was unreadable: {err_msg}"),
            )
        } else if let Some(status) = exit_status {
            match (status.cause, status.code) {
                (TerminationCause::Exited, Some(0)) => (
                    ValidationVerdict::Passed,
                    format!("command '{command_name}' exited with code 0"),
                ),
                (TerminationCause::Exited, Some(code)) => (
                    ValidationVerdict::Failed,
                    format!("command '{command_name}' failed with exit code {code}"),
                ),
                (cause, code) => (
                    ValidationVerdict::Error,
                    format!(
                        "command '{command_name}' ended abnormally (cause={cause:?}, code={code:?})"
                    ),
                ),
            }
        } else {
            (
                ValidationVerdict::Error,
                termination_note.unwrap_or_else(|| {
                    format!("command '{command_name}' exit status could not be determined")
                }),
            )
        };

        // 근거 Artifact 저장 (VERIFY-01: 명령·종료 코드·로그·시간·대상 Version 저장)
        let mut evidence = Vec::new();
        match self.store_evidence_artifact(
            job,
            &format!("validation-{}-log", job.contract.id),
            ArtifactKind::Text,
            "text/plain",
            frozen_revision.clone(),
            // 명령 출력의 비밀정보를 가린 뒤 저장합니다(§15.1, SAFE-04).
            crate::execution::mask_text(&String::from_utf8_lossy(&collected.log_bytes), &[])
                .0
                .as_bytes(),
        ) {
            Ok(vref) => evidence.push(vref),
            Err(err) => {
                // 로그 저장 실패 시 통과로 기록하지 않습니다 (§11.1).
                if verdict == ValidationVerdict::Passed {
                    verdict = ValidationVerdict::Error;
                }
                message = format!("{message}; failed to store log artifact: {err}");
            }
        }

        let report = json!({
            "validationId": job.validation_id,
            "taskId": job.task_id,
            "taskRevision": job.task_revision,
            "contractId": job.contract.id,
            "contractRevision": job.contract.revision,
            "commandName": command_name,
            "program": definition.program,
            "args": argv,
            "frozenRevision": frozen_revision,
            "targets": job.targets,
            "exitCode": exit_status.and_then(|s| s.code),
            "terminationCause": exit_status.map(|s| format!("{:?}", s.cause)),
            "timedOut": timed_out,
            "cancelled": cancelled,
            "verdict": verdict,
            "startedAt": started_at,
            "finishedAt": finished_at,
            "durationMs": duration_ms,
            "stdoutBytes": collected.stdout_bytes,
            "stderrBytes": collected.stderr_bytes,
            "logTruncated": collected.truncated,
            "outputError": collected.output_error,
        });
        let report_bytes = serde_json::to_vec_pretty(&report).unwrap_or_default();
        match self.store_evidence_artifact(
            job,
            &format!("validation-{}-report", job.contract.id),
            ArtifactKind::Structured,
            "application/json",
            frozen_revision,
            &report_bytes,
        ) {
            Ok(vref) => evidence.push(vref),
            Err(err) => {
                if verdict == ValidationVerdict::Passed {
                    verdict = ValidationVerdict::Error;
                }
                message = format!("{message}; failed to store report artifact: {err}");
            }
        }

        ValidationOutcome {
            verdict,
            message: Some(message),
            evidence,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_command_error(
        &self,
        job: &ValidationJob,
        command_name: &str,
        program: &str,
        argv: &[String],
        frozen_revision: Option<String>,
        started_at: &str,
        elapsed: Duration,
        error_message: String,
    ) -> ValidationOutcome {
        let finished_at = time::format((self.clock)());
        let report = json!({
            "validationId": job.validation_id,
            "taskId": job.task_id,
            "taskRevision": job.task_revision,
            "contractId": job.contract.id,
            "contractRevision": job.contract.revision,
            "commandName": command_name,
            "program": program,
            "args": argv,
            "frozenRevision": frozen_revision,
            "targets": job.targets,
            "verdict": ValidationVerdict::Error,
            "error": error_message,
            "startedAt": started_at,
            "finishedAt": finished_at,
            "durationMs": elapsed.as_millis() as u64,
        });
        let mut evidence = Vec::new();
        if let Ok(bytes) = serde_json::to_vec_pretty(&report)
            && let Ok(vref) = self.store_evidence_artifact(
                job,
                &format!("validation-{}-report", job.contract.id),
                ArtifactKind::Structured,
                "application/json",
                frozen_revision,
                &bytes,
            )
        {
            evidence.push(vref);
        }
        ValidationOutcome {
            verdict: ValidationVerdict::Error,
            message: Some(error_message),
            evidence,
        }
    }

    async fn cleanup_worktree(&self, worktree: Option<(PathBuf, PathBuf)>) {
        let Some((git_root, dir)) = worktree else {
            return;
        };
        let git = self.config.git.clone();
        let _ = tokio::task::spawn_blocking(move || {
            remove_detached_worktree(&git, &git_root, &dir);
        })
        .await;
    }

    /// `file` 기본 검증: 대상 Artifact 읽기 가능 여부, Checksum, 크기·Content-Type·경로 조건을 검사합니다 (VAL-01).
    fn execute_file(&self, job: &ValidationJob, targets: &[ArtifactVersion]) -> ValidationOutcome {
        let min_bytes = job
            .contract
            .parameters
            .get("minBytes")
            .and_then(Value::as_u64);
        let max_bytes = job
            .contract
            .parameters
            .get("maxBytes")
            .and_then(Value::as_u64);
        let expected_content_type = job
            .contract
            .parameters
            .get("contentType")
            .and_then(Value::as_str);
        let expected_path = job
            .contract
            .parameters
            .get("expectedPath")
            .and_then(Value::as_str);

        if targets.is_empty() {
            return self.finish_non_command(
                job,
                ValidationVerdict::Failed,
                "file validation requires at least one target artifact".into(),
                json!({ "checks": [], "failure": "no target artifacts" }),
            );
        }

        let mut failures = Vec::new();
        let mut checks = Vec::new();
        for ver in targets {
            let vref = version_ref(ver);
            let read_len = ver.size_bytes.min(1) as u32;
            match self.artifacts.read(&vref, 0, read_len) {
                Ok(_) => {}
                Err(ArtifactError::Corrupt { target }) => {
                    failures.push(format!("artifact {target} checksum mismatch"));
                    continue;
                }
                Err(ArtifactError::NotFound { target }) => {
                    failures.push(format!("artifact {target} content missing"));
                    continue;
                }
                Err(err) => {
                    return self.finish_non_command(
                        job,
                        ValidationVerdict::Error,
                        format!("file validation could not read artifact: {err}"),
                        json!({ "error": err.to_string() }),
                    );
                }
            }
            if let Some(min) = min_bytes
                && ver.size_bytes < min
            {
                failures.push(format!(
                    "{} is {} bytes, below minBytes {min}",
                    ver.output_name, ver.size_bytes
                ));
            }
            if let Some(max) = max_bytes
                && ver.size_bytes > max
            {
                failures.push(format!(
                    "{} is {} bytes, over maxBytes {max}",
                    ver.output_name, ver.size_bytes
                ));
            }
            if let Some(ct) = expected_content_type
                && ver.content_type != ct
            {
                failures.push(format!(
                    "{} contentType is '{}', expected '{ct}'",
                    ver.output_name, ver.content_type
                ));
            }
            if let Some(path) = expected_path
                && ver.source_revision.as_deref() != Some(path)
            {
                failures.push(format!(
                    "{} sourceRevision is {:?}, expected '{path}'",
                    ver.output_name, ver.source_revision
                ));
            }
            checks.push(json!({
                "artifactId": ver.artifact_id,
                "versionId": ver.version_id,
                "outputName": ver.output_name,
                "sizeBytes": ver.size_bytes,
                "checksum": ver.checksum,
            }));
        }

        if failures.is_empty() {
            self.finish_non_command(
                job,
                ValidationVerdict::Passed,
                format!("verified {} file target(s)", targets.len()),
                json!({ "checks": checks }),
            )
        } else {
            self.finish_non_command(
                job,
                ValidationVerdict::Failed,
                failures.join("; "),
                json!({ "checks": checks, "failures": failures }),
            )
        }
    }

    /// `checksum` 검증: 저장 내용의 SHA-256 무결성과 기대 Checksum 일치를 검사합니다 (VAL-01).
    fn execute_checksum(
        &self,
        job: &ValidationJob,
        targets: &[ArtifactVersion],
    ) -> ValidationOutcome {
        if targets.is_empty() {
            return self.finish_non_command(
                job,
                ValidationVerdict::Failed,
                "checksum validation requires at least one target artifact".into(),
                json!({ "failure": "no target artifacts" }),
            );
        }
        let expected_single = job
            .contract
            .parameters
            .get("expected")
            .and_then(Value::as_str);
        let expected_map = job
            .contract
            .parameters
            .get("expectedChecksums")
            .and_then(Value::as_object);

        let mut failures = Vec::new();
        for ver in targets {
            let vref = version_ref(ver);
            match self.artifacts.read(&vref, 0, ver.size_bytes.min(1) as u32) {
                Ok(_) => {}
                Err(ArtifactError::Corrupt { target }) => {
                    failures.push(format!("artifact {target} is corrupt"));
                    continue;
                }
                Err(err) => {
                    return self.finish_non_command(
                        job,
                        ValidationVerdict::Error,
                        format!("checksum validation I/O error: {err}"),
                        json!({ "error": err.to_string() }),
                    );
                }
            }
            if let Some(exp) = expected_single
                && ver.checksum != exp
            {
                failures.push(format!(
                    "{} checksum {} does not match expected {exp}",
                    ver.output_name, ver.checksum
                ));
            }
            if let Some(map) = expected_map
                && let Some(exp) = map.get(&ver.output_name).and_then(Value::as_str)
                && ver.checksum != exp
            {
                failures.push(format!(
                    "{} checksum {} does not match expected {exp}",
                    ver.output_name, ver.checksum
                ));
            }
        }

        if failures.is_empty() {
            self.finish_non_command(
                job,
                ValidationVerdict::Passed,
                format!("verified checksum of {} target(s)", targets.len()),
                json!({ "targets": job.targets }),
            )
        } else {
            self.finish_non_command(
                job,
                ValidationVerdict::Failed,
                failures.join("; "),
                json!({ "failures": failures }),
            )
        }
    }

    /// `schema` 기본 검증: 대상 Artifact가 JSON으로 해석되고 `expectedType`·`requiredKeys` 조건을 채우는지 검사합니다 (VAL-01).
    fn execute_schema(
        &self,
        job: &ValidationJob,
        targets: &[ArtifactVersion],
    ) -> ValidationOutcome {
        if targets.is_empty() {
            return self.finish_non_command(
                job,
                ValidationVerdict::Failed,
                "schema validation requires at least one target artifact".into(),
                json!({ "failure": "no target artifacts" }),
            );
        }
        let expected_type = job
            .contract
            .parameters
            .get("expectedType")
            .and_then(Value::as_str);
        let required_keys: Vec<&str> = job
            .contract
            .parameters
            .get("requiredKeys")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();

        let mut failures = Vec::new();
        for ver in targets {
            let vref = version_ref(ver);
            if ver.size_bytes > self.config.max_log_bytes as u64 {
                return self.finish_non_command(
                    job,
                    ValidationVerdict::Error,
                    format!(
                        "schema target {} ({} bytes) exceeds validation read limit",
                        ver.output_name, ver.size_bytes
                    ),
                    json!({ "error": "target too large" }),
                );
            }
            let bytes = match self.artifacts.read(&vref, 0, ver.size_bytes as u32) {
                Ok(b) => b,
                Err(ArtifactError::Corrupt { target }) => {
                    failures.push(format!("artifact {target} checksum mismatch"));
                    continue;
                }
                Err(err) => {
                    return self.finish_non_command(
                        job,
                        ValidationVerdict::Error,
                        format!("schema validation could not read artifact: {err}"),
                        json!({ "error": err.to_string() }),
                    );
                }
            };
            let parsed: Value = match serde_json::from_slice(&bytes) {
                Ok(v) => v,
                Err(err) => {
                    failures.push(format!("{} is not valid JSON: {err}", ver.output_name));
                    continue;
                }
            };
            if let Some(kind) = expected_type {
                let actual = json_type_name(&parsed);
                if actual != kind {
                    failures.push(format!(
                        "{} JSON type is '{actual}', expected '{kind}'",
                        ver.output_name
                    ));
                }
            }
            if !required_keys.is_empty() {
                match parsed.as_object() {
                    Some(obj) => {
                        for key in &required_keys {
                            if !obj.contains_key(*key) {
                                failures.push(format!(
                                    "{} is missing required key '{key}'",
                                    ver.output_name
                                ));
                            }
                        }
                    }
                    None => failures.push(format!(
                        "{} must be a JSON object to satisfy requiredKeys",
                        ver.output_name
                    )),
                }
            }
        }

        if failures.is_empty() {
            self.finish_non_command(
                job,
                ValidationVerdict::Passed,
                format!("schema check passed for {} target(s)", targets.len()),
                json!({ "targets": job.targets }),
            )
        } else {
            self.finish_non_command(
                job,
                ValidationVerdict::Failed,
                failures.join("; "),
                json!({ "failures": failures }),
            )
        }
    }

    fn finish_non_command(
        &self,
        job: &ValidationJob,
        mut verdict: ValidationVerdict,
        mut message: String,
        details: Value,
    ) -> ValidationOutcome {
        let report = json!({
            "validationId": job.validation_id,
            "taskId": job.task_id,
            "taskRevision": job.task_revision,
            "contractId": job.contract.id,
            "contractRevision": job.contract.revision,
            "kind": job.contract.kind,
            "targets": job.targets,
            "verdict": verdict,
            "details": details,
            "finishedAt": time::format((self.clock)()),
        });
        let mut evidence = Vec::new();
        if let Ok(bytes) = serde_json::to_vec_pretty(&report) {
            match self.store_evidence_artifact(
                job,
                &format!("validation-{}-report", job.contract.id),
                ArtifactKind::Structured,
                "application/json",
                None,
                &bytes,
            ) {
                Ok(vref) => evidence.push(vref),
                Err(err) => {
                    if verdict == ValidationVerdict::Passed {
                        verdict = ValidationVerdict::Error;
                    }
                    message = format!("{message}; failed to store report artifact: {err}");
                }
            }
        }
        ValidationOutcome {
            verdict,
            message: Some(message),
            evidence,
        }
    }

    fn store_evidence_artifact(
        &self,
        job: &ValidationJob,
        output_name: &str,
        kind: ArtifactKind,
        content_type: &str,
        source_revision: Option<String>,
        bytes: &[u8],
    ) -> Result<ArtifactVersionRef, ArtifactError> {
        let version = self.artifacts.put_bytes(
            NewArtifact {
                artifact_id: None,
                task_id: job.task_id.clone(),
                task_revision: job.task_revision,
                run_id: job.validation_id.clone(),
                output_name: output_name.to_string(),
                kind,
                content_type: content_type.to_string(),
                source_revision,
            },
            bytes,
        )?;
        let vref = version_ref(&version);
        self.artifacts.add_reference(
            &vref,
            ArtifactHolder::Validation {
                validation_id: job.validation_id.clone(),
            },
        )?;
        Ok(vref)
    }
}

struct CollectedOutput {
    log_bytes: Vec<u8>,
    stdout_bytes: u64,
    stderr_bytes: u64,
    truncated: bool,
    output_error: Option<String>,
}

impl CollectedOutput {
    fn error(message: String) -> Self {
        Self {
            log_bytes: Vec::new(),
            stdout_bytes: 0,
            stderr_bytes: 0,
            truncated: false,
            output_error: Some(message),
        }
    }
}

async fn collect_output(
    mut stream: futures::stream::BoxStream<'static, OutputEvent>,
    max_log_bytes: usize,
) -> CollectedOutput {
    let mut out = CollectedOutput {
        log_bytes: Vec::new(),
        stdout_bytes: 0,
        stderr_bytes: 0,
        truncated: false,
        output_error: None,
    };
    while let Some(event) = stream.next().await {
        match event {
            OutputEvent::Line { stream, data, .. } => {
                let prefix: &[u8] = match stream {
                    OutputStream::Stdout => {
                        out.stdout_bytes = out.stdout_bytes.saturating_add(data.len() as u64);
                        b"[stdout] "
                    }
                    OutputStream::Stderr => {
                        out.stderr_bytes = out.stderr_bytes.saturating_add(data.len() as u64);
                        b"[stderr] "
                    }
                };
                if out.log_bytes.len() < max_log_bytes {
                    let remaining = max_log_bytes - out.log_bytes.len();
                    let needed = prefix.len() + data.len() + 1;
                    if needed <= remaining {
                        out.log_bytes.extend_from_slice(prefix);
                        out.log_bytes.extend_from_slice(&data);
                        out.log_bytes.push(b'\n');
                    } else {
                        out.truncated = true;
                        let note = b"[truncated]\n";
                        if remaining >= note.len() {
                            out.log_bytes.extend_from_slice(note);
                        }
                    }
                } else {
                    out.truncated = true;
                }
            }
            OutputEvent::LineTooLong {
                stream,
                total_bytes,
                ..
            } => {
                if out.output_error.is_none() {
                    out.output_error = Some(format!(
                        "{stream:?} line exceeded max_line_bytes ({total_bytes} bytes)"
                    ));
                }
            }
            OutputEvent::ReadError {
                stream, message, ..
            } => {
                if out.output_error.is_none() {
                    out.output_error = Some(format!("{stream:?} read error: {message}"));
                }
            }
            OutputEvent::Closed { .. } => {}
        }
    }
    out
}

async fn wait_for_cancel(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

fn create_detached_worktree(
    git: &Path,
    git_root: &Path,
    dir: &Path,
    commit: &str,
) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let dir_text = dir.to_string_lossy().to_string();
    let out = Command::new(git)
        .arg("-C")
        .arg(git_root)
        .args(["worktree", "add", "--detach", &dir_text, commit])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

fn remove_detached_worktree(git: &Path, git_root: &Path, dir: &Path) {
    let dir_text = dir.to_string_lossy().to_string();
    let _ = Command::new(git)
        .arg("-C")
        .arg(git_root)
        .args(["worktree", "remove", "--force", &dir_text])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output();
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
    let _ = Command::new(git)
        .arg("-C")
        .arg(git_root)
        .args(["worktree", "prune"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output();
}

fn is_git_commit_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Windows `CreateProcessW`는 `lpApplicationName`에 경로 없는 이름(`cargo` 등)을 주면 PATH를 찾지 않습니다.
/// 설정의 `program`이 단순 이름이면 현재 환경의 PATH에서 실행 파일을 찾아 절대 경로로 넘깁니다.
fn resolve_program_path(program: &str) -> PathBuf {
    let raw = PathBuf::from(program);
    if raw.is_absolute() || raw.components().count() > 1 {
        return raw;
    }
    let Some(path_env) = std::env::var_os("PATH") else {
        return raw;
    };
    #[cfg(windows)]
    {
        let has_ext = raw.extension().is_some();
        for dir in std::env::split_paths(&path_env) {
            if has_ext {
                let candidate = dir.join(&raw);
                if candidate.is_file() {
                    return candidate;
                }
            } else {
                for ext in ["exe", "com"] {
                    let candidate = dir.join(format!("{program}.{ext}"));
                    if candidate.is_file() {
                        return candidate;
                    }
                }
                let exact = dir.join(&raw);
                if exact.is_file() {
                    return exact;
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        for dir in std::env::split_paths(&path_env) {
            let candidate = dir.join(&raw);
            if let Ok(meta) = std::fs::metadata(&candidate)
                && meta.is_file()
                && (meta.permissions().mode() & 0o111) != 0
            {
                return candidate;
            }
        }
    }
    raw
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn target_set(targets: &[ArtifactVersionRef]) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = targets
        .iter()
        .map(|r| (r.artifact_id.clone(), r.version_id.clone()))
        .collect();
    keys.sort();
    keys
}

fn version_ref(v: &ArtifactVersion) -> ArtifactVersionRef {
    ArtifactVersionRef {
        artifact_id: v.artifact_id.clone(),
        version_id: v.version_id.clone(),
    }
}

fn not_found(kind: &str, id: &str) -> ValidationError {
    ValidationError::NotFound {
        entity: format!("{kind}:{id}"),
    }
}

fn new_id(prefix: &str) -> Result<String, ValidationError> {
    crate::execution::new_id(prefix).map_err(|e| ValidationError::Storage { message: e.message })
}

fn store_error(error: StoreError) -> ValidationError {
    match error {
        StoreError::VersionConflict { entity } => ValidationError::VersionConflict { entity },
        other => ValidationError::Storage {
            message: other.to_string(),
        },
    }
}

fn artifact_error(error: ArtifactError) -> ValidationError {
    match error {
        ArtifactError::NotFound { target } => ValidationError::NotFound { entity: target },
        other => ValidationError::Storage {
            message: other.to_string(),
        },
    }
}

fn scheduler_error(error: SchedulerError) -> ValidationError {
    match error {
        SchedulerError::NotFound { entity } => ValidationError::NotFound { entity },
        SchedulerError::Forbidden { reason } => ValidationError::Forbidden { reason },
        SchedulerError::InvalidTransition { reason, .. } => ValidationError::NotAllowed { reason },
        SchedulerError::Conflict { entity } => ValidationError::VersionConflict { entity },
        other => ValidationError::Storage {
            message: other.to_string(),
        },
    }
}
