//! Task MCP 구현 (PH1-MCP, Spec §9.2·§9.3, H0 D4). Run마다 자격 파일을 만들고, 그 자격으로 Local API에
//! `task-mcp` 범위로 연결한 `telos-weaver task-mcp` 하위 명령의 `tasks.tool`을 처리합니다.
//!
//! - 자격 원문은 현재 사용자만 읽을 수 있는 파일에만 둡니다. Core는 Run별 범위([`TaskMcpScope`])와 자격을 메모리에 두며,
//!   Core가 다시 시작하면 이전 자격은 모두 무효입니다(재시작 뒤 이전 Run은 재조정 대상, §14.3).
//! - 호출자는 자격이 가리키는 Run·Task로 고정됩니다. 다른 Task를 대신해 보고하지 못합니다(SAFE-08).
//! - 변경 도구(`delegate_task`·`cancel_task`·`report_task_result`)는 멱등 키를 받고, 같은 키·같은 입력은 처음 결과,
//!   다른 입력은 `idempotency_conflict`입니다(§4.2).
//! - `report_task_result`의 출력은 바로 불변 Artifact로 등록하고, 요약·미해결 사항은 `task-report` Artifact로 남깁니다.
//!   Run이 성공하면 HOST가 같은 Run의 보고 출력을 결과에 포함합니다.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use telos_schema::{
    AgentStatus, ArtifactHolder, ArtifactKind, ArtifactVersionRef, CancelTaskInput,
    CancelTaskOutput, DelegateTaskInput, DelegateTaskOutput, ExecutionOutcome, GetAgentStatusInput,
    GetAgentStatusOutput, GetTaskResultInput, GetTaskResultOutput, IdempotencyRecord,
    ListTasksInput, ListTasksOutput, ReportTaskResultInput, ReportTaskResultOutput, RunStatus,
    TaskListItem, TaskMcpBinding, TaskMcpScope, TaskRecord, TaskResult, TaskTool, TaskToolError,
    TaskToolErrorCode, ValidationSummary, args_digest,
};

use super::TaskMcpService;
use crate::{
    artifact::{ArtifactStore, NewArtifact, OutputOrigin, register_reported_outputs},
    persistence::{StateWrite, Store, StoreError, WriteBatch},
    scheduler::{Actor, Scheduler, SchedulerError},
};

/// Provider 설정에 쓰는 고정 서버 이름입니다.
pub const TASK_MCP_SERVER_NAME: &str = "telos";
/// `telos-weaver`의 stdio 하위 명령 이름입니다.
pub const TASK_MCP_SUBCOMMAND: &str = "task-mcp";
/// 보고 요약·미해결 사항을 담는 Artifact 출력 이름입니다. 출력 계약 검사에서 셈하지 않습니다.
pub const REPORT_OUTPUT_NAME: &str = "task-report";
const IDEMPOTENCY_SCOPE: &str = "task-mcp";

/// 자격 파일 내용입니다. 같은 실행 파일의 Daemon과 하위 명령만 읽습니다.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskMcpCredential {
    pub endpoint: String,
    pub protocol_version: String,
    pub run_id: String,
    pub token: String,
}

#[derive(Debug, Clone)]
pub struct CoreTaskMcpConfig {
    /// 자격 파일 디렉터리. 프로젝트 밖의 사용자 상태 디렉터리여야 합니다.
    pub credential_dir: PathBuf,
    /// MCP 서버로 띄울 실행 파일(보통 현재 `telos-weaver`)
    pub command: String,
}

/// `get_agent_status`가 쓰는 감지 결과입니다. HOST의 `AdapterCatalog`가 구현합니다.
pub trait AgentDirectory: Send + Sync {
    fn agents(&self) -> Vec<AgentStatus>;
}

impl AgentDirectory for crate::execution::AdapterCatalog {
    fn agents(&self) -> Vec<AgentStatus> {
        crate::execution::AdapterCatalog::agents(self)
    }
}

struct Grant {
    scope: TaskMcpScope,
    token: String,
    file: PathBuf,
}

pub struct CoreTaskMcp {
    config: CoreTaskMcpConfig,
    store: Arc<dyn Store>,
    artifacts: Arc<dyn ArtifactStore>,
    agents: Arc<dyn AgentDirectory>,
    scheduler: OnceLock<Weak<dyn Scheduler>>,
    endpoint: OnceLock<(String, String)>,
    grants: Mutex<HashMap<String, Grant>>,
}

fn tool_error(code: TaskToolErrorCode, message: impl Into<String>) -> TaskToolError {
    TaskToolError {
        code,
        message: message.into(),
        capability: None,
    }
}

fn storage(e: StoreError) -> TaskToolError {
    tool_error(
        TaskToolErrorCode::Unavailable,
        format!("state could not be read: {e:?}"),
    )
}

fn from_scheduler(e: SchedulerError) -> TaskToolError {
    let code = match &e {
        SchedulerError::NotFound { .. } => TaskToolErrorCode::NotFound,
        SchedulerError::Forbidden { .. } => TaskToolErrorCode::OutOfScope,
        SchedulerError::LimitExceeded { .. } => TaskToolErrorCode::LimitExceeded,
        SchedulerError::IdempotencyConflict { .. } => TaskToolErrorCode::IdempotencyConflict,
        SchedulerError::InvalidTransition { .. } | SchedulerError::DependencyCycle { .. } => {
            TaskToolErrorCode::InvalidInput
        }
        _ => TaskToolErrorCode::Unavailable,
    };
    tool_error(code, e.to_string())
}

fn parse<T: serde::de::DeserializeOwned>(input: Value) -> Result<T, TaskToolError> {
    serde_json::from_value(input)
        .map_err(|e| tool_error(TaskToolErrorCode::InvalidInput, e.to_string()))
}

fn output<T: Serialize>(value: T) -> Result<Value, TaskToolError> {
    serde_json::to_value(value).map_err(|e| {
        tool_error(
            TaskToolErrorCode::Unavailable,
            format!("result could not be encoded: {e}"),
        )
    })
}

/// 같은 길이의 입력은 모든 바이트를 비교합니다.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0_u8, |difference, (x, y)| difference | (x ^ y))
            == 0
}

fn outcome(status: RunStatus) -> ExecutionOutcome {
    match status {
        RunStatus::Succeeded => ExecutionOutcome::Succeeded,
        RunStatus::Failed | RunStatus::Interrupted => ExecutionOutcome::Failed,
        RunStatus::Cancelled => ExecutionOutcome::Cancelled,
        _ => ExecutionOutcome::Unknown,
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ReportBody {
    summary: String,
    unresolved: Vec<String>,
}

impl CoreTaskMcp {
    pub fn new(
        config: CoreTaskMcpConfig,
        store: Arc<dyn Store>,
        artifacts: Arc<dyn ArtifactStore>,
        agents: Arc<dyn AgentDirectory>,
    ) -> Self {
        Self {
            config,
            store,
            artifacts,
            agents,
            scheduler: OnceLock::new(),
            endpoint: OnceLock::new(),
            grants: Mutex::new(HashMap::new()),
        }
    }

    /// Scheduler를 연결합니다. Scheduler가 이 서비스를 갖고 있으므로 약한 참조로 둡니다.
    pub fn attach(&self, scheduler: &Arc<dyn Scheduler>) {
        let _ = self.scheduler.set(Arc::downgrade(scheduler));
    }

    /// Local API가 열린 뒤 그 주소와 `protocolVersion`을 알려 줍니다. 그 전에는 자격을 발급하지 않습니다.
    pub fn set_endpoint(&self, endpoint: &str, protocol_version: &str) {
        let _ = self
            .endpoint
            .set((endpoint.to_owned(), protocol_version.to_owned()));
    }

    /// 살아 있는 Run 자격의 토큰입니다. 실행 감독이 이벤트를 저장하기 전에 가립니다(SAFE-04).
    pub fn live_tokens(&self) -> Vec<String> {
        self.grants
            .lock()
            .unwrap()
            .values()
            .map(|g| g.token.clone())
            .collect()
    }

    /// `core.hello`의 토큰이 살아 있는 Run 자격이면 그 Run ID를 돌려줍니다.
    pub fn authenticate(&self, token: &str) -> Option<String> {
        let now = crate::integration::timestamp();
        self.grants
            .lock()
            .unwrap()
            .iter()
            .find(|(_, g)| same_secret(&g.token, token) && g.scope.expires_at > now)
            .map(|(run, _)| run.clone())
    }

    fn scheduler(&self) -> Result<Arc<dyn Scheduler>, TaskToolError> {
        self.scheduler
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| tool_error(TaskToolErrorCode::Unavailable, "scheduler is not running"))
    }

    fn scope(&self, run_id: &str) -> Result<TaskMcpScope, TaskToolError> {
        let grants = self.grants.lock().unwrap();
        let grant = grants.get(run_id).ok_or_else(|| {
            tool_error(TaskToolErrorCode::Unauthenticated, "credential is revoked")
        })?;
        if grant.scope.expires_at <= crate::integration::timestamp() {
            return Err(tool_error(
                TaskToolErrorCode::Unauthenticated,
                "credential has expired",
            ));
        }
        Ok(grant.scope.clone())
    }

    fn task(&self, task_id: &str) -> Result<TaskRecord, TaskToolError> {
        self.store
            .task(task_id)
            .map_err(storage)?
            .ok_or_else(|| tool_error(TaskToolErrorCode::NotFound, format!("task {task_id}")))
    }

    /// 같은 Plan의 Task만 봅니다 (§9.2 조회 범위).
    fn visible_task(
        &self,
        scope: &TaskMcpScope,
        task_id: &str,
    ) -> Result<TaskRecord, TaskToolError> {
        let task = self.task(task_id)?;
        if task.spec.plan_id != scope.plan_id || task.spec.project_id != scope.project_id {
            return Err(tool_error(
                TaskToolErrorCode::NotFound,
                format!("task {task_id}"),
            ));
        }
        Ok(task)
    }

    /// 멱등 기록을 확인합니다. 같은 입력이면 처음 결과를 돌려줍니다.
    fn replay(
        &self,
        run_id: &str,
        key: &str,
        digest: &str,
    ) -> Result<Option<Value>, TaskToolError> {
        if key.is_empty() || key.len() > 256 {
            return Err(tool_error(
                TaskToolErrorCode::InvalidInput,
                "invalid idempotency key",
            ));
        }
        match self
            .store
            .idempotency(IDEMPOTENCY_SCOPE, &format!("{run_id}:{key}"))
            .map_err(storage)?
        {
            None => Ok(None),
            Some(record) if record.payload_digest == digest => {
                Ok(Some(Value::Object(record.result)))
            }
            Some(_) => Err(tool_error(
                TaskToolErrorCode::IdempotencyConflict,
                "the idempotency key was used with different input",
            )),
        }
    }

    fn remember(&self, run_id: &str, key: &str, digest: &str, result: &Value) {
        let Value::Object(result) = result.clone() else {
            return;
        };
        // 기록에 실패해도 처리 결과는 그대로 돌려줍니다. 같은 키의 재요청은 Scheduler·저장소의 멱등 검사가 막습니다.
        let _ = self
            .store
            .apply(WriteBatch::new(vec![StateWrite::Idempotency {
                record: IdempotencyRecord {
                    scope: IDEMPOTENCY_SCOPE.into(),
                    key: format!("{run_id}:{key}"),
                    payload_digest: digest.to_owned(),
                    result,
                    created_at: crate::integration::timestamp(),
                },
            }]));
    }

    fn report_body(&self, target: &ArtifactVersionRef) -> ReportBody {
        self.artifacts
            .read(target, 0, 64 * 1024)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    async fn get_task_result(
        &self,
        scope: &TaskMcpScope,
        input: GetTaskResultInput,
    ) -> Result<GetTaskResultOutput, TaskToolError> {
        let task = self.visible_task(scope, &input.task_id)?;
        let runs = self.store.task_runs(&task.spec.id).map_err(storage)?;
        let result = runs
            .iter()
            .rev()
            .find(|r| r.task_revision == task.spec.revision && r.status.is_terminal())
            .map(|run| -> Result<TaskResult, TaskToolError> {
                let versions: Vec<_> = self
                    .store
                    .task_artifacts(&task.spec.id)
                    .map_err(storage)?
                    .into_iter()
                    .filter(|v| v.run_id == run.run_id)
                    .collect();
                let mut artifacts = Vec::new();
                let mut body = ReportBody::default();
                for version in &versions {
                    let target = ArtifactVersionRef {
                        artifact_id: version.artifact_id.clone(),
                        version_id: version.version_id.clone(),
                    };
                    let held = self
                        .store
                        .artifact_references(&target)
                        .map_err(storage)?
                        .iter()
                        .any(|r| {
                            matches!(&r.holder, ArtifactHolder::TaskResult { run_id, .. } if run_id == &run.run_id)
                        });
                    if version.output_name == REPORT_OUTPUT_NAME {
                        body = self.report_body(&target);
                    } else if held {
                        artifacts.push(target);
                    }
                }
                Ok(TaskResult {
                    task_id: task.spec.id.clone(),
                    task_revision: task.spec.revision,
                    run_id: run.run_id.clone(),
                    execution_outcome: outcome(run.status),
                    artifacts,
                    summary: body.summary,
                    unresolved: body.unresolved,
                    evidence_ids: Vec::new(),
                })
            })
            .transpose()?;
        let validations = self
            .store
            .task_validations(&task.spec.id)
            .map_err(storage)?
            .into_iter()
            .filter_map(|v| {
                Some(ValidationSummary {
                    validation_id: v.validation_id.clone(),
                    contract_revision: v.contract.revision,
                    verdict: v.verdict?,
                    target: v.targets.first()?.clone(),
                })
            })
            .collect();
        let unresolved = result
            .as_ref()
            .map(|r| r.unresolved.clone())
            .unwrap_or_default();
        Ok(GetTaskResultOutput {
            task_id: task.spec.id.clone(),
            task_revision: task.spec.revision,
            status: task.status,
            result,
            validations,
            unresolved,
        })
    }

    fn list_tasks(
        &self,
        scope: &TaskMcpScope,
        input: ListTasksInput,
    ) -> Result<ListTasksOutput, TaskToolError> {
        let tasks = self
            .store
            .plan_tasks(&scope.plan_id)
            .map_err(storage)?
            .into_iter()
            .filter(|t| t.spec.project_id == scope.project_id)
            .filter(|t| {
                input
                    .parent_task_id
                    .as_ref()
                    .is_none_or(|p| t.spec.parent_task_id.as_ref() == Some(p))
            })
            .filter(|t| input.statuses.is_empty() || input.statuses.contains(&t.status))
            .map(|t| TaskListItem {
                task_id: t.spec.id.clone(),
                task_revision: t.spec.revision,
                parent_task_id: t.spec.parent_task_id.clone(),
                r#type: t.spec.r#type,
                objective: t.spec.objective.clone(),
                provider: t.spec.agent.provider.clone(),
                status: t.status,
            })
            .collect();
        Ok(ListTasksOutput { tasks })
    }

    async fn report(
        &self,
        scope: &TaskMcpScope,
        input: ReportTaskResultInput,
    ) -> Result<ReportTaskResultOutput, TaskToolError> {
        let task = self.task(&scope.task_id)?;
        let run = self
            .store
            .run(&scope.run_id)
            .map_err(storage)?
            .ok_or_else(|| tool_error(TaskToolErrorCode::NotFound, "run"))?;
        if run.status.is_terminal() {
            return Err(tool_error(
                TaskToolErrorCode::OutOfScope,
                "the run has already finished",
            ));
        }
        let root = match &task.spec.workspace.workspace_id {
            Some(id) => self
                .store
                .workspace(id)
                .map_err(storage)?
                .and_then(|w| w.root_path)
                .map(PathBuf::from),
            None => None,
        };
        let artifacts = self.artifacts.clone();
        let spec = task.spec.clone();
        let run_id = scope.run_id.clone();
        let outputs = input.outputs.clone();
        let body = serde_json::to_vec(&ReportBody {
            summary: input.summary.clone(),
            unresolved: input.unresolved.clone(),
        })
        .unwrap_or_default();
        let versions = tokio::task::spawn_blocking(move || {
            let mut versions = register_reported_outputs(
                artifacts.as_ref(),
                OutputOrigin {
                    task: &spec,
                    run_id: &run_id,
                    workspace_root: root.as_deref(),
                    source_revision: None,
                },
                &outputs,
            )
            .map_err(|e| tool_error(TaskToolErrorCode::InvalidInput, format!("{e:?}")))?;
            let report = artifacts
                .put_bytes(
                    NewArtifact {
                        artifact_id: None,
                        task_id: spec.id.clone(),
                        task_revision: spec.revision,
                        run_id: run_id.clone(),
                        output_name: REPORT_OUTPUT_NAME.into(),
                        kind: ArtifactKind::Structured,
                        content_type: "application/json".into(),
                        source_revision: None,
                    },
                    &body,
                )
                .map_err(|e| tool_error(TaskToolErrorCode::Unavailable, e.to_string()))?;
            versions.push(report);
            Ok::<_, TaskToolError>(versions)
        })
        .await
        .map_err(|_| tool_error(TaskToolErrorCode::Unavailable, "registration stopped"))??;
        Ok(ReportTaskResultOutput {
            artifacts: versions
                .into_iter()
                .map(|v| ArtifactVersionRef {
                    artifact_id: v.artifact_id,
                    version_id: v.version_id,
                })
                .collect(),
        })
    }
}

/// 자격 파일을 현재 사용자만 읽게 만들어 씁니다.
fn write_credential(
    dir: &Path,
    run_id: &str,
    credential: &TaskMcpCredential,
) -> std::io::Result<PathBuf> {
    let bytes = serde_json::to_vec(credential).map_err(std::io::Error::other)?;
    let name: String = run_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    crate::api::write_private_file(dir, &format!("{name}.json"), &bytes)
}

#[async_trait]
impl TaskMcpService for CoreTaskMcp {
    async fn issue_binding(&self, scope: TaskMcpScope) -> Result<TaskMcpBinding, TaskToolError> {
        let (endpoint, protocol_version) = self.endpoint.get().cloned().ok_or_else(|| {
            tool_error(TaskToolErrorCode::Unavailable, "local API is not running")
        })?;
        let mut random = [0_u8; 32];
        getrandom::fill(&mut random)
            .map_err(|_| tool_error(TaskToolErrorCode::Unavailable, "token generation failed"))?;
        let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let credential = TaskMcpCredential {
            endpoint,
            protocol_version,
            run_id: scope.run_id.clone(),
            token: token.clone(),
        };
        let dir = self.config.credential_dir.clone();
        let run = scope.run_id.clone();
        let file = tokio::task::spawn_blocking(move || write_credential(&dir, &run, &credential))
            .await
            .map_err(|_| tool_error(TaskToolErrorCode::Unavailable, "credential write stopped"))?
            .map_err(|e| {
                tool_error(
                    TaskToolErrorCode::Unavailable,
                    format!("credential file could not be written: {e}"),
                )
            })?;
        let binding = TaskMcpBinding {
            server_name: TASK_MCP_SERVER_NAME.into(),
            command: self.config.command.clone(),
            args: vec![TASK_MCP_SUBCOMMAND.into()],
            credential_file: file.to_string_lossy().into_owned(),
        };
        let previous = self.grants.lock().unwrap().insert(
            scope.run_id.clone(),
            Grant {
                scope,
                token,
                file: file.clone(),
            },
        );
        if let Some(previous) = previous
            && previous.file != file
        {
            let _ = std::fs::remove_file(previous.file);
        }
        Ok(binding)
    }

    async fn revoke(&self, run_id: &str) -> Result<(), TaskToolError> {
        let grant = self.grants.lock().unwrap().remove(run_id);
        if let Some(grant) = grant {
            let _ = std::fs::remove_file(&grant.file);
        }
        Ok(())
    }

    async fn handle(
        &self,
        run_id: &str,
        tool: TaskTool,
        input: Value,
    ) -> Result<Value, TaskToolError> {
        let scope = self.scope(run_id)?;
        if !scope.allowed_tools.contains(&tool) {
            return Err(tool_error(
                TaskToolErrorCode::OutOfScope,
                "the tool is not allowed for this run",
            ));
        }
        let actor = Actor::Worker {
            task_id: scope.task_id.clone(),
            run_id: scope.run_id.clone(),
        };
        let digest = args_digest(&serde_json::json!({"tool": tool, "input": input}));
        match tool {
            TaskTool::DelegateTask => {
                let request: DelegateTaskInput = parse(input)?;
                if let Some(previous) = self.replay(run_id, &request.idempotency_key, &digest)? {
                    return Ok(previous);
                }
                let key = request.idempotency_key.clone();
                let child = self
                    .scheduler()?
                    .delegate_task(actor, request)
                    .await
                    .map_err(from_scheduler)?;
                let result = output(DelegateTaskOutput {
                    task_id: child.spec.id.clone(),
                    task_revision: child.spec.revision,
                    status: child.status,
                })?;
                self.remember(run_id, &key, &digest, &result);
                Ok(result)
            }
            TaskTool::GetTaskResult => {
                let request: GetTaskResultInput = parse(input)?;
                output(self.get_task_result(&scope, request).await?)
            }
            TaskTool::ListTasks => {
                let request: ListTasksInput = parse(input)?;
                output(self.list_tasks(&scope, request)?)
            }
            TaskTool::CancelTask => {
                let request: CancelTaskInput = parse(input)?;
                if let Some(previous) = self.replay(run_id, &request.idempotency_key, &digest)? {
                    return Ok(previous);
                }
                let target = self.visible_task(&scope, &request.task_id)?;
                // Worker는 자기가 만든 자식(후손 포함)만 취소합니다 (§9.2).
                let mut cursor = target.spec.parent_task_id.clone();
                let mut owned = false;
                while let Some(parent) = cursor {
                    if parent == scope.task_id {
                        owned = true;
                        break;
                    }
                    cursor = self.task(&parent)?.spec.parent_task_id;
                }
                if !owned {
                    return Err(tool_error(
                        TaskToolErrorCode::OutOfScope,
                        "only delegated child tasks can be cancelled",
                    ));
                }
                let accepted = self
                    .scheduler()?
                    .cancel_task(
                        actor,
                        &request.task_id,
                        &request.reason,
                        &format!("{run_id}:{}", request.idempotency_key),
                    )
                    .await
                    .map_err(from_scheduler)?;
                let result = output(CancelTaskOutput {
                    request_id: accepted.request_id,
                    accepted: accepted.accepted,
                })?;
                self.remember(run_id, &request.idempotency_key, &digest, &result);
                Ok(result)
            }
            TaskTool::GetAgentStatus => {
                let request: GetAgentStatusInput = parse(input)?;
                let agents = self
                    .agents
                    .agents()
                    .into_iter()
                    .filter(|a| request.provider.as_ref().is_none_or(|p| &a.provider == p))
                    .collect();
                output(GetAgentStatusOutput { agents })
            }
            TaskTool::ReportTaskResult => {
                let request: ReportTaskResultInput = parse(input)?;
                if let Some(previous) = self.replay(run_id, &request.idempotency_key, &digest)? {
                    return Ok(previous);
                }
                let key = request.idempotency_key.clone();
                let result = output(self.report(&scope, request).await?)?;
                self.remember(run_id, &key, &digest, &result);
                Ok(result)
            }
        }
    }
}

impl crate::execution::SecretSource for CoreTaskMcp {
    fn secrets(&self) -> Vec<String> {
        self.live_tokens()
    }
}
