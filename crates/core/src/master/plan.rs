//! Phase 1 마스터 제어 (PH1-MASTER, §4.1·§4.2·§14.3). Plan·결정 멱등·결정 기록을 저장소에 두고,
//! 결정은 Scheduler를 거쳐 집행합니다. Core가 다시 시작해도 같은 Plan을 [`PlanController::open`]으로 이어 갑니다.
//!
//! - 마스터 Turn은 제어용 Task(`<plan>-master`, `role: master`)의 새 Revision입니다(REQ1-006). 목표 문장에 Plan 상태와
//!   메시지를 넣고, 두 번째 Turn부터는 이전 마스터 Session을 Resume으로 요청합니다(지원하지 않으면 문맥 구성이 Capsule로 대체).
//! - 결정은 활성 마스터 Run(그 Turn의 Run)에서 회수한 것만 받습니다. Plan Revision·제어 Epoch·정책 Revision을 검사합니다.
//! - 같은 멱등 키·같은 내용은 처음 결과를 `replayed`로 돌려주고, 다른 내용은 거부합니다. 결과는 멱등 기록과 Journal
//!   (`DecisionApplied`)에 남습니다.
//! - Task를 만들면 Plan Revision을 올립니다. 이전 Revision을 근거로 한 결정은 거부됩니다.
//! - H2 kind: `request_validation`은 그 Run이 낸 대상 출력으로 검증 Job을 시작하고, `request_rework`·`propose_completion`은
//!   Scheduler에 넘깁니다(완료 조건을 채우지 못하면 `completed: false`). `ask_user`는 사용자 질문을 열고([`super::questions`]),
//!   `answer_action`은 마스터가 결정할 수 있는 행위일 때만 실행 감독으로 Provider에 답을 보냅니다(§4.3).
use std::{sync::Arc, time::Duration};

use serde_json::{Value, json};
use telos_schema::{
    AgentSelection, ArtifactVersionRef, ControlLimits, DecisionContext, DecisionEffect,
    DecisionOutcome, DecisionPayload, DecisionRejection, IdempotencyRecord, JournalKind,
    JournalScope, MasterDecision, Plan, PlanStatus, RejectionCode, RunStatus, SessionMode,
    SessionRequest, TaskSpec, TaskStatus, TaskSummary, TaskType, WorkspaceMode, args_digest,
};

use super::output::{master_prompt, parse_master_output};
use crate::{
    artifact::ArtifactStore,
    execution::{HostExecutor, assistant_text, new_id},
    persistence::{StateWrite, Store, WriteBatch},
    policy::{Caller, ConfigPolicy, PolicyDenial, TrustedLookup, validate_phase1},
    scheduler::{Actor, RunAdmission, RunReport, Scheduler, SchedulerError},
    validation::Validator,
};

const DECISION_SCOPE: &str = "master-decision";

/// 마스터와 Worker 틀입니다. 신뢰된 설정에서 만들어 넣습니다.
#[derive(Debug, Clone)]
pub struct PlanSettings {
    pub project_id: String,
    pub host_id: String,
    pub master: AgentSelection,
    pub master_budget_profile_id: String,
    pub master_permission_profile_id: String,
    /// 마스터가 새 Task를 만들 때 복사하는 Worker Task 틀
    pub worker_template: TaskSpec,
    /// 마스터 Turn 하나의 제한 시간
    pub turn_timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct PlanTurn {
    pub run_id: String,
    pub run_status: RunStatus,
    pub text: String,
    pub outcome: DecisionOutcome,
}

/// 마스터 제어가 쓰는 Core 구성 요소입니다.
#[derive(Clone)]
pub struct PlanDeps {
    pub store: Arc<dyn Store>,
    pub scheduler: Arc<dyn Scheduler>,
    pub host: HostExecutor,
    pub policy: Arc<ConfigPolicy>,
    /// 없으면 `request_validation`을 `check_unsupported`로 거부합니다.
    pub validator: Option<Arc<dyn Validator>>,
    /// Worker 보고(`task-report`)를 읽어 마스터 입력에 넣습니다. 없으면 보고를 넣지 않습니다.
    pub artifacts: Option<Arc<dyn ArtifactStore>>,
    /// 완료된 Task 결과의 원본 Branch 반영(§10). 없으면 결과는 Task Branch에만 남습니다.
    pub merges: Option<Arc<super::SourceMerges>>,
}

/// 마스터 입력에 넣는 Worker 보고의 크기 상한입니다(§4.1, E2E-02).
const REPORT_SUMMARY_CHARS: usize = 2000;
const REPORT_ITEM_CHARS: usize = 500;
const REPORT_ITEMS: usize = 10;

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

pub struct PlanController {
    plan_id: String,
    pub(super) store: Arc<dyn Store>,
    pub(super) scheduler: Arc<dyn Scheduler>,
    host: HostExecutor,
    policy: Arc<ConfigPolicy>,
    validator: Option<Arc<dyn Validator>>,
    artifacts: Option<Arc<dyn ArtifactStore>>,
    pub(super) merges: Option<Arc<super::SourceMerges>>,
    settings: PlanSettings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    NotFound(String),
    /// 지금 권한 설정으로는 마스터나 Worker를 실행할 수 없음
    NotPermitted {
        /// `master` 또는 `worker`
        role: &'static str,
        denial: PolicyDenial,
    },
    Store(String),
    Scheduler(String),
    Turn(String),
}

fn store_error<E: std::fmt::Debug>(e: E) -> PlanError {
    PlanError::Store(format!("{e:?}"))
}

fn sched_error(e: SchedulerError) -> PlanError {
    PlanError::Scheduler(format!("{e:?}"))
}

impl PlanController {
    pub fn master_task_id(plan_id: &str) -> String {
        format!("{plan_id}-master")
    }

    /// Plan과 제어용 Task를 만듭니다. 같은 Plan ID가 이미 있으면 그대로 엽니다.
    /// 마스터나 Worker 틀이 지금 권한 상한을 넘으면 아무것도 만들지 않고 `NotPermitted`입니다 (SB-30).
    pub async fn create(
        deps: PlanDeps,
        settings: PlanSettings,
        plan_id: &str,
        goal: &str,
        constraints: Vec<String>,
    ) -> Result<Self, PlanError> {
        let controller = Self::new(deps, settings, plan_id);
        if controller
            .store
            .plan(plan_id)
            .map_err(store_error)?
            .is_some()
        {
            return Ok(controller);
        }
        let master_id = Self::master_task_id(plan_id);
        controller.check_permissions(&master_id, goal)?;
        let now = crate::integration::timestamp();
        let plan = Plan {
            id: plan_id.to_owned(),
            project_id: controller.settings.project_id.clone(),
            revision: 1,
            goal: goal.to_owned(),
            constraints,
            status: PlanStatus::Active,
            controller_epoch: 1,
            master_task_id: master_id.clone(),
            created_at: now.clone(),
            updated_at: now,
        };
        controller
            .store
            .apply(WriteBatch::new(vec![StateWrite::Plan {
                plan,
                expected_version: None,
            }]))
            .map_err(store_error)?;
        controller
            .scheduler
            .register_tasks(
                Actor::User,
                vec![controller.master_spec(&master_id, goal)],
                &format!("{plan_id}:master"),
            )
            .await
            .map_err(sched_error)?;
        Ok(controller)
    }

    /// 저장된 Plan을 엽니다(Core 재시작 뒤).
    pub fn open(deps: PlanDeps, settings: PlanSettings, plan_id: &str) -> Result<Self, PlanError> {
        let controller = Self::new(deps, settings, plan_id);
        if controller
            .store
            .plan(plan_id)
            .map_err(store_error)?
            .is_none()
        {
            return Err(PlanError::NotFound(plan_id.to_owned()));
        }
        Ok(controller)
    }

    /// 이 Plan의 마스터와 Worker가 실행될 수 있는지 봅니다. Worker 틀은 실제 Task ID가 없으므로,
    /// Task ID로 정해지는 `directory` 쓰기 Workspace는 Task를 만들 때 검사합니다.
    fn check_permissions(&self, master_id: &str, goal: &str) -> Result<(), PlanError> {
        let denied = |role| move |denial| PlanError::NotPermitted { role, denial };
        self.policy
            .preflight(&self.master_spec(master_id, goal))
            .map_err(denied("master"))?;
        let mut worker = self.settings.worker_template.clone();
        if worker.workspace.mode == WorkspaceMode::Directory
            && worker.workspace.workspace_id.is_none()
        {
            worker.workspace.read_only = true;
        }
        self.policy.preflight(&worker).map_err(denied("worker"))
    }

    fn new(deps: PlanDeps, mut settings: PlanSettings, plan_id: &str) -> Self {
        // 마스터는 이 틀을 그대로 복사해 Task를 냅니다. 다른 Plan ID가 들어 있으면 결정이 모두 거부됩니다 (SB-29).
        settings.worker_template.plan_id = plan_id.to_owned();
        settings.worker_template.project_id = settings.project_id.clone();
        Self {
            plan_id: plan_id.to_owned(),
            store: deps.store,
            scheduler: deps.scheduler,
            host: deps.host,
            policy: deps.policy,
            validator: deps.validator,
            artifacts: deps.artifacts,
            merges: deps.merges,
            settings,
        }
    }

    pub fn plan_id(&self) -> &str {
        &self.plan_id
    }

    /// 제어용 Task입니다(§4.1: `type: general`, `role: master`). Workspace 없이 읽기 전용으로 실행합니다.
    fn master_spec(&self, id: &str, objective: &str) -> TaskSpec {
        let s = &self.settings;
        let mut task = s.worker_template.clone();
        task.id = id.to_owned();
        task.revision = 1;
        task.plan_id = self.plan_id.clone();
        task.project_id = s.project_id.clone();
        task.parent_task_id = None;
        task.r#type = TaskType::General;
        task.objective = objective.to_owned();
        task.constraints = vec![];
        task.dependencies = vec![];
        task.agent = AgentSelection {
            role: "master".into(),
            ..s.master.clone()
        };
        task.workspace.mode = WorkspaceMode::None;
        task.workspace.workspace_id = None;
        task.workspace.host_id = s.host_id.clone();
        task.workspace.read_only = true;
        task.inputs = vec![];
        task.outputs = vec![];
        task.validation = vec![];
        task.permission_profile_id = s.master_permission_profile_id.clone();
        task.budget_profile_id = s.master_budget_profile_id.clone();
        task
    }

    pub(super) fn plan(&self) -> Result<(Plan, u64), PlanError> {
        let plan = self
            .store
            .plan(&self.plan_id)
            .map_err(store_error)?
            .ok_or_else(|| PlanError::NotFound(self.plan_id.clone()))?;
        Ok((plan.value, plan.version))
    }

    /// 마스터를 뺀 Plan의 Task입니다.
    pub(super) fn worker_tasks(&self) -> Result<Vec<telos_schema::TaskRecord>, PlanError> {
        let master = Self::master_task_id(&self.plan_id);
        Ok(self
            .store
            .plan_tasks(&self.plan_id)
            .map_err(store_error)?
            .into_iter()
            .filter(|t| t.spec.id != master)
            .collect())
    }

    /// 마스터에게 보여 주는 Plan 상태입니다. 실행 결과는 상태·출력 이름·Version만 담습니다.
    pub fn state_json(&self) -> Result<Value, PlanError> {
        let (plan, _) = self.plan()?;
        let mut tasks = Vec::new();
        for t in self.worker_tasks()? {
            let run = self
                .store
                .task_runs(&t.spec.id)
                .map_err(store_error)?
                .pop()
                .map(|r| {
                    let mut run = json!({"runId": r.run_id, "runStatus": r.status});
                    if let Some(reason) = r.failure_reason {
                        run["failureReason"] = json!(reason);
                    }
                    run
                });
            let versions: Vec<_> = self
                .store
                .task_artifacts(&t.spec.id)
                .map_err(store_error)?
                .into_iter()
                .filter(|v| v.task_revision == t.spec.revision)
                .collect();
            let outputs: Vec<Value> = versions
                .iter()
                .map(|v| json!({"name": v.output_name, "artifactId": v.artifact_id, "versionId": v.version_id}))
                .collect();
            let mut entry = json!({
                "id": t.spec.id,
                "revision": t.spec.revision,
                "status": t.status,
                "objective": t.spec.objective,
                "run": run,
                "outputs": outputs,
            });
            let merge = match &self.merges {
                Some(merges) => merges.state(&self.plan_id, &t.spec.id)?,
                None => None,
            };
            let merged = merge.as_ref().is_some_and(|m| m["status"] == "merged");
            if let Some(merge) = merge {
                entry["sourceMerge"] = merge;
            }
            // 쓰기 결과는 반영하기 전까지 이 Branch에만 있습니다 (§10). 사용자에게 결과 위치를 알릴 때 씁니다.
            if !merged
                && let Some(branch) = self
                    .store
                    .task_workspaces(&t.spec.id)
                    .map_err(store_error)?
                    .into_iter()
                    .rev()
                    .find_map(|w| w.branch)
            {
                entry["resultBranch"] = json!(branch);
            }
            if let Some(report) = self.worker_report(&versions) {
                entry["workerReport"] = report;
            }
            tasks.push(entry);
        }
        // 마스터가 답할 Provider 승인 요청과 사용자가 아직 답하지 않은 질문입니다 (§4.3, §17).
        let mut approvals: Vec<Value> = self
            .host
            .pending_approvals()
            .into_iter()
            .filter(|a| a.plan_id == self.plan_id)
            .map(|a| {
                json!({
                    "requestId": a.request.request_id,
                    "taskId": a.task_id,
                    "action": a.request.action,
                    "target": a.request.target,
                    "summary": a.request.summary,
                })
            })
            .collect();
        // 정책이 마스터에게 맡긴 원본 반영입니다. 사용자 전용이면 Task의 `sourceMerge`로만 보입니다.
        for (approval, offer) in self.pending_merges()? {
            if !approval.user_only {
                approvals.push(json!({
                    "requestId": approval.approval_id,
                    "taskId": offer.task_id,
                    "action": super::MERGE_ACTION,
                    "target": offer.branch,
                    "summary": offer.reason(),
                }));
            }
        }
        let questions: Vec<Value> =
            super::questions::open_questions(self.store.as_ref(), &self.plan_id)
                .map_err(|e| PlanError::Store(format!("{e:?}")))?
                .into_iter()
                .map(|q| json!({"questionId": q.question_id, "question": q.question}))
                .collect();
        Ok(json!({
            "goal": plan.goal,
            "planRevision": plan.revision,
            "tasks": tasks,
            "pendingApprovals": approvals,
            "openQuestions": questions,
        }))
    }

    /// 아직 답하지 않은 원본 반영 승인입니다.
    pub(super) fn pending_merges(
        &self,
    ) -> Result<Vec<(telos_schema::ApprovalDecision, super::MergeOffer)>, PlanError> {
        match &self.merges {
            Some(merges) => merges.pending(&self.plan_id),
            None => Ok(Vec::new()),
        }
    }

    /// 답한 원본 반영을 아직 처리하지 않았는지 봅니다.
    pub(super) fn merges_settling(&self) -> Result<bool, PlanError> {
        match &self.merges {
            Some(merges) => merges.settling(&self.plan_id),
            None => Ok(false),
        }
    }

    /// 이 Revision의 마지막 `task-report`에서 요약과 미해결 항목을 꺼냅니다(§4.1, E2E-02). 길이를 자르고,
    /// 프롬프트는 이것을 Worker가 보고한 자료로 표시합니다(SAFE-09).
    fn worker_report(&self, versions: &[telos_schema::ArtifactVersion]) -> Option<Value> {
        let artifacts = self.artifacts.as_ref()?;
        let report = versions
            .iter()
            .rfind(|v| v.output_name == crate::mcp::REPORT_OUTPUT_NAME)?;
        let bytes = artifacts
            .read(
                &telos_schema::ArtifactVersionRef {
                    artifact_id: report.artifact_id.clone(),
                    version_id: report.version_id.clone(),
                },
                0,
                64 * 1024,
            )
            .ok()?;
        let body: Value = serde_json::from_slice(&bytes).ok()?;
        let summary = body.get("summary").and_then(Value::as_str).unwrap_or("");
        let unresolved: Vec<String> = body
            .get("unresolved")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .take(REPORT_ITEMS)
                    .map(|item| clip(item, REPORT_ITEM_CHARS))
                    .collect()
            })
            .unwrap_or_default();
        Some(json!({
            "summary": clip(summary, REPORT_SUMMARY_CHARS),
            "unresolved": unresolved,
        }))
    }

    fn limits(&self) -> ControlLimits {
        use crate::scheduler::SchedulerPolicy;
        self.policy
            .budget_profile(&self.settings.worker_template.budget_profile_id)
            .map(|p| p.limits)
            .unwrap_or_default()
    }

    /// 결정 검증 입력입니다.
    pub fn context(&self) -> Result<DecisionContext, PlanError> {
        let (plan, _) = self.plan()?;
        let permissions = self.policy.permissions().map_err(PlanError::Store)?;
        let policy_revision = self.policy.revision().map_err(PlanError::Store)?;
        let tasks = self
            .worker_tasks()?
            .into_iter()
            .map(|t| TaskSummary {
                id: t.spec.id.clone(),
                revision: t.spec.revision,
                status: t.status,
                parent_task_id: t.spec.parent_task_id.clone(),
                delegation_depth: t.delegation_depth,
            })
            .collect();
        let template = &self.settings.worker_template;
        Ok(DecisionContext {
            project_id: self.settings.project_id.clone(),
            plan_id: self.plan_id.clone(),
            plan_revision: plan.revision,
            controller_epoch: plan.controller_epoch,
            policy_revision,
            limits: self.limits(),
            tasks,
            allowed_providers: permissions.providers,
            allowed_host_ids: vec![self.settings.host_id.clone()],
            allowed_workspace_modes: permissions.workspace_modes,
            allowed_permission_profile_ids: vec![template.permission_profile_id.clone()],
            allowed_budget_profile_ids: vec![template.budget_profile_id.clone()],
        })
    }

    /// 지금 활성 마스터 Run: 제어용 Task 최신 Revision의 마지막 Run입니다.
    fn active_master_run(&self) -> Result<Option<String>, PlanError> {
        let master = Self::master_task_id(&self.plan_id);
        let task = self
            .store
            .task(&master)
            .map_err(store_error)?
            .ok_or_else(|| PlanError::NotFound(master.clone()))?;
        Ok(self
            .store
            .task_runs(&master)
            .map_err(store_error)?
            .into_iter()
            .rfind(|r| r.task_revision == task.spec.revision)
            .map(|r| r.run_id))
    }

    /// 마스터 Turn 하나를 실행하고 회수한 결정을 검증·집행합니다.
    pub async fn turn(&self, message: &str) -> Result<PlanTurn, PlanError> {
        let master = Self::master_task_id(&self.plan_id);
        let objective = master_prompt(message, &self.state_json()?, &self.settings.worker_template);
        let task = self
            .scheduler
            .prepare_control_turn(Actor::User, &master, &objective)
            .await
            .map_err(sched_error)?;
        let session = match self
            .store
            .task_sessions(&master)
            .map_err(store_error)?
            .pop()
        {
            Some(previous) => SessionRequest {
                mode: SessionMode::Resume,
                source_session_id: Some(previous.session_id),
                source_turn_id: None,
                capsule_version_id: None,
            },
            None => SessionRequest {
                mode: SessionMode::Fresh,
                source_session_id: None,
                source_turn_id: None,
                capsule_version_id: None,
            },
        };
        let mut reports = self.host.subscribe();
        let admission = self
            .scheduler
            .request_run(
                Actor::User,
                &master,
                session,
                &format!("{}:master:{}", self.plan_id, task.spec.revision),
            )
            .await
            .map_err(sched_error)?;
        let RunAdmission::Started { run_id } = admission else {
            return Err(PlanError::Turn("the master turn was queued".into()));
        };
        let report = wait_report(&mut reports, &run_id, self.settings.turn_timeout).await?;
        let text = self.run_text(&run_id)?;

        let (plan, _) = self.plan()?;
        let decision_id = new_id("decision").map_err(|e| PlanError::Turn(e.message))?;
        let idempotency_key = format!("{}:turn:{}", self.plan_id, task.spec.revision);
        let outcome = match parse_master_output(&text) {
            Ok(output) => {
                self.decide(MasterDecision {
                    decision_id,
                    plan_id: self.plan_id.clone(),
                    plan_revision: plan.revision,
                    master_run_id: run_id.clone(),
                    controller_epoch: plan.controller_epoch,
                    idempotency_key,
                    kind: output.kind,
                    payload: output.payload,
                    rationale: output.rationale,
                    policy_revision: self.policy.revision().map_err(PlanError::Store)?,
                })
                .await?
            }
            Err(message) => {
                let outcome = DecisionOutcome::Rejected {
                    decision_id,
                    idempotency_key: idempotency_key.clone(),
                    rejection: DecisionRejection {
                        code: RejectionCode::InvalidPayload,
                        message,
                        field: None,
                    },
                    replayed: false,
                    recorded_at: crate::integration::timestamp(),
                };
                self.record(&idempotency_key, &json!({"unparsed": text}), &outcome)?;
                outcome
            }
        };
        Ok(PlanTurn {
            run_id,
            run_status: report.status,
            text,
            outcome,
        })
    }

    fn run_text(&self, run_id: &str) -> Result<String, PlanError> {
        let mut events = Vec::new();
        loop {
            let from = events.len() as u64 + 1;
            let page = self
                .store
                .run_events(run_id, from, 1000)
                .map_err(store_error)?;
            if page.is_empty() {
                break;
            }
            events.extend(page);
        }
        Ok(assistant_text(&events))
    }

    /// 결정을 검증·집행하고 결과를 남깁니다 (§4.2 집행 순서).
    pub async fn decide(&self, decision: MasterDecision) -> Result<DecisionOutcome, PlanError> {
        let fingerprint = json!({
            "planId": decision.plan_id,
            "masterRunId": decision.master_run_id,
            "kind": decision.kind,
            "payload": decision.payload,
        });
        if let Some(seen) = self
            .store
            .idempotency(DECISION_SCOPE, &decision.idempotency_key)
            .map_err(store_error)?
        {
            if seen.payload_digest == args_digest(&fingerprint) {
                let first: DecisionOutcome = serde_json::from_value(Value::Object(seen.result))
                    .map_err(|e| PlanError::Store(format!("stored decision is unreadable: {e}")))?;
                return Ok(replayed(first));
            }
            return Ok(rejected(
                &decision,
                RejectionCode::IdempotencyConflict,
                "idempotency key was used with different content".into(),
            ));
        }
        let context = self.context()?;
        let active = self.active_master_run()?.unwrap_or_default();
        let validated = validate_phase1(
            &decision,
            &context,
            Caller {
                active_master_run_id: &active,
            },
            self.policy.as_ref() as &dyn TrustedLookup,
        );
        let outcome = match validated {
            Err(rejection) => DecisionOutcome::Rejected {
                decision_id: decision.decision_id.clone(),
                idempotency_key: decision.idempotency_key.clone(),
                rejection,
                replayed: false,
                recorded_at: crate::integration::timestamp(),
            },
            Ok(payload) => match self.execute(&decision, payload).await {
                Ok(effects) => DecisionOutcome::Accepted {
                    decision_id: decision.decision_id.clone(),
                    idempotency_key: decision.idempotency_key.clone(),
                    effects,
                    replayed: false,
                    recorded_at: crate::integration::timestamp(),
                },
                Err(rejection) => DecisionOutcome::Rejected {
                    decision_id: decision.decision_id.clone(),
                    idempotency_key: decision.idempotency_key.clone(),
                    rejection,
                    replayed: false,
                    recorded_at: crate::integration::timestamp(),
                },
            },
        };
        self.record(&decision.idempotency_key, &fingerprint, &outcome)?;
        Ok(outcome)
    }

    fn record(
        &self,
        key: &str,
        fingerprint: &Value,
        outcome: &DecisionOutcome,
    ) -> Result<(), PlanError> {
        let Value::Object(result) = serde_json::to_value(outcome).map_err(store_error)? else {
            return Err(PlanError::Store("decision outcome is not an object".into()));
        };
        self.store
            .apply(WriteBatch::new(vec![
                StateWrite::Idempotency {
                    record: IdempotencyRecord {
                        scope: DECISION_SCOPE.into(),
                        key: key.to_owned(),
                        payload_digest: args_digest(fingerprint),
                        result: result.clone(),
                        created_at: crate::integration::timestamp(),
                    },
                },
                StateWrite::Journal {
                    scope: JournalScope {
                        plan_id: Some(self.plan_id.clone()),
                        task_id: None,
                        run_id: None,
                    },
                    kind: JournalKind::DecisionApplied,
                    payload: result,
                },
            ]))
            .map(|_| ())
            .map_err(store_error)
    }

    async fn execute(
        &self,
        decision: &MasterDecision,
        payload: DecisionPayload,
    ) -> Result<Vec<DecisionEffect>, DecisionRejection> {
        let actor = Actor::Master {
            plan_id: self.plan_id.clone(),
            master_run_id: decision.master_run_id.clone(),
            controller_epoch: decision.controller_epoch,
        };
        let refuse = |e: SchedulerError| DecisionRejection {
            code: match e {
                SchedulerError::Forbidden { .. } => RejectionCode::PermissionDenied,
                SchedulerError::LimitExceeded { .. } => RejectionCode::LimitExceeded,
                _ => RejectionCode::CheckUnsupported,
            },
            message: format!("{e:?}"),
            field: None,
        };
        match payload {
            DecisionPayload::CreateTasks(p) => {
                let records = self
                    .scheduler
                    .register_tasks(actor, p.tasks, &decision.idempotency_key)
                    .await
                    .map_err(refuse)?;
                // Task 구성이 바뀌었으므로 Plan Revision을 올립니다.
                let (mut plan, version) = self.plan().map_err(|e| DecisionRejection {
                    code: RejectionCode::PolicyUnavailable,
                    message: format!("{e:?}"),
                    field: None,
                })?;
                plan.revision += 1;
                plan.updated_at = crate::integration::timestamp();
                self.store
                    .apply(WriteBatch::new(vec![StateWrite::Plan {
                        plan,
                        expected_version: Some(version),
                    }]))
                    .map_err(|e| DecisionRejection {
                        code: RejectionCode::PolicyUnavailable,
                        message: format!("plan revision could not be recorded: {e:?}"),
                        field: None,
                    })?;
                Ok(records
                    .into_iter()
                    .map(|r| DecisionEffect::TaskCreated {
                        task_id: r.spec.id,
                        task_revision: r.spec.revision,
                    })
                    .collect())
            }
            DecisionPayload::RequestRun(p) => {
                let admission = self
                    .scheduler
                    .request_run(
                        actor,
                        &p.task_id,
                        p.session,
                        &format!("{}:run", decision.idempotency_key),
                    )
                    .await
                    .map_err(refuse)?;
                match admission {
                    RunAdmission::Started { run_id } => Ok(vec![DecisionEffect::RunRequested {
                        task_id: p.task_id,
                        run_id,
                    }]),
                    RunAdmission::Queued { .. } => Ok(vec![DecisionEffect::RunRequested {
                        task_id: p.task_id,
                        run_id: String::new(),
                    }]),
                }
            }
            DecisionPayload::RequestCancel(p) => {
                self.scheduler
                    .cancel_task(
                        actor,
                        &p.task_id,
                        &p.reason,
                        &format!("{}:cancel", decision.idempotency_key),
                    )
                    .await
                    .map_err(refuse)?;
                Ok(vec![DecisionEffect::CancelRequested { task_id: p.task_id }])
            }
            DecisionPayload::RequestRework(p) => {
                self.scheduler
                    .request_rework(actor, &p.task_id, &p.reason)
                    .await
                    .map_err(refuse)?;
                Ok(vec![DecisionEffect::ReworkRequested { task_id: p.task_id }])
            }
            DecisionPayload::ProposeCompletion(p) => {
                let completed = match self.scheduler.complete_task(actor, &p.task_id).await {
                    Ok(_) => true,
                    // 상태·승인 조건을 아직 채우지 못함: 판정 결과로 돌려주고 마스터가 다음 Turn에서 봅니다.
                    Err(SchedulerError::InvalidTransition { .. }) => false,
                    Err(e) => return Err(refuse(e)),
                };
                Ok(vec![DecisionEffect::CompletionEvaluated {
                    task_id: p.task_id,
                    completed,
                }])
            }
            DecisionPayload::AskUser(p) => {
                let p = self.with_finish_option(p).map_err(|e| DecisionRejection {
                    code: RejectionCode::PolicyUnavailable,
                    message: format!("{e:?}"),
                    field: None,
                })?;
                let question = super::questions::open(
                    self.store.as_ref(),
                    &self.plan_id,
                    &p,
                    &decision.idempotency_key,
                )
                .map_err(|e| DecisionRejection {
                    code: RejectionCode::PolicyUnavailable,
                    message: format!("question could not be recorded: {e:?}"),
                    field: None,
                })?;
                Ok(vec![DecisionEffect::UserQuestionOpened {
                    question_id: question.question_id,
                }])
            }
            DecisionPayload::AnswerAction(p) => {
                self.answer_action(p, &decision.master_run_id).await
            }
            DecisionPayload::RequestValidation(p) => self.request_validation(p).await,
        }
    }

    /// 이 Plan의 원본 반영 승인이면 결정을 저장합니다. 사용자 전용이면 거부합니다. 반영은 Turn이 끝난 뒤 합니다.
    async fn answer_merge(
        &self,
        p: &telos_schema::AnswerActionPayload,
        master_run_id: &str,
    ) -> Result<Option<Vec<DecisionEffect>>, DecisionRejection> {
        let refuse = |code, message| DecisionRejection {
            code,
            message,
            field: Some("/requestId".into()),
        };
        let known = self
            .pending_merges()
            .map_err(|e| refuse(RejectionCode::PolicyUnavailable, format!("{e:?}")))?
            .iter()
            .any(|(approval, _)| approval.approval_id == p.request_id);
        let (true, Some(merges)) = (known, &self.merges) else {
            return Ok(None);
        };
        merges
            .decide(
                &p.request_id,
                telos_schema::ApprovalActor::Master {
                    master_run_id: master_run_id.to_owned(),
                },
                p.answer,
            )
            .await
            .map_err(|e| match e {
                crate::validation::ValidationError::Forbidden { reason } => {
                    refuse(RejectionCode::UserDecisionRequired, reason)
                }
                other => refuse(RejectionCode::PolicyUnavailable, format!("{other:?}")),
            })?;
        Ok(Some(vec![DecisionEffect::ActionAnswered {
            request_id: p.request_id.clone(),
        }]))
    }

    /// 마스터가 Provider 승인 요청에 답합니다. 행위가 정책의 `masterApprovableActions`에 없으면 사용자 결정이 필요합니다.
    async fn answer_action(
        &self,
        p: telos_schema::AnswerActionPayload,
        master_run_id: &str,
    ) -> Result<Vec<DecisionEffect>, DecisionRejection> {
        if let Some(effects) = self.answer_merge(&p, master_run_id).await? {
            return Ok(effects);
        }
        let pending = self
            .host
            .pending_approvals()
            .into_iter()
            .find(|a| a.request.request_id == p.request_id && a.plan_id == self.plan_id)
            .ok_or_else(|| DecisionRejection {
                code: RejectionCode::InvalidPayload,
                message: format!(
                    "approval request {} is not pending in this plan",
                    p.request_id
                ),
                field: Some("/requestId".into()),
            })?;
        let permissions = self
            .policy
            .permissions()
            .map_err(|message| DecisionRejection {
                code: RejectionCode::PolicyUnavailable,
                message,
                field: None,
            })?;
        if !permissions.is_master_approvable(&pending.request.action) {
            return Err(DecisionRejection {
                code: RejectionCode::UserDecisionRequired,
                message: format!(
                    "action '{}' is not in masterApprovableActions",
                    pending.request.action
                ),
                field: Some("/requestId".into()),
            });
        }
        self.host
            .answer_approval(
                &p.request_id,
                telos_schema::ApprovalActor::Master {
                    master_run_id: master_run_id.to_owned(),
                },
                p.answer,
            )
            .await
            .map_err(|message| DecisionRejection {
                code: RejectionCode::UnsupportedCapability,
                message,
                field: None,
            })?;
        Ok(vec![DecisionEffect::ActionAnswered {
            request_id: p.request_id,
        }])
    }

    /// 그 Run이 낸 대상 출력으로 검증 Job을 시작합니다. `validation_ids`가 비면 필수 검증 전부입니다 (§11.1).
    async fn request_validation(
        &self,
        p: telos_schema::RequestValidationPayload,
    ) -> Result<Vec<DecisionEffect>, DecisionRejection> {
        let invalid = |message: String, field: &str| DecisionRejection {
            code: RejectionCode::InvalidPayload,
            message,
            field: Some(field.into()),
        };
        let Some(validator) = &self.validator else {
            return Err(DecisionRejection {
                code: RejectionCode::CheckUnsupported,
                message: "validation is not available in this core".into(),
                field: None,
            });
        };
        let task = self
            .store
            .task(&p.task_id)
            .map_err(|e| DecisionRejection {
                code: RejectionCode::PolicyUnavailable,
                message: format!("{e:?}"),
                field: None,
            })?
            .ok_or_else(|| invalid("task does not exist".into(), "/taskId"))?;
        let contracts: Vec<_> = if p.validation_ids.is_empty() {
            task.spec
                .validation
                .iter()
                .filter(|c| c.required)
                .cloned()
                .collect()
        } else {
            let mut picked = Vec::new();
            for id in &p.validation_ids {
                let contract = task
                    .spec
                    .validation
                    .iter()
                    .find(|c| &c.id == id)
                    .ok_or_else(|| {
                        invalid(
                            format!("validation {id} is not in the task contract"),
                            "/validationIds",
                        )
                    })?;
                picked.push(contract.clone());
            }
            picked
        };
        if contracts.is_empty() {
            return Err(invalid(
                "the task has no validation to run".into(),
                "/validationIds",
            ));
        }
        let outputs = self
            .store
            .task_artifacts(&p.task_id)
            .map_err(|e| DecisionRejection {
                code: RejectionCode::PolicyUnavailable,
                message: format!("{e:?}"),
                field: None,
            })?;
        let mut effects = Vec::new();
        for contract in contracts {
            let targets: Vec<ArtifactVersionRef> = outputs
                .iter()
                .filter(|v| {
                    v.task_revision == p.task_revision
                        && v.run_id == p.run_id
                        && contract.target_output_names.contains(&v.output_name)
                })
                .map(|v| ArtifactVersionRef {
                    artifact_id: v.artifact_id.clone(),
                    version_id: v.version_id.clone(),
                })
                .collect();
            validator
                .start(&p.task_id, p.task_revision, contract, targets)
                .await
                .map_err(|e| DecisionRejection {
                    code: RejectionCode::PermissionDenied,
                    message: format!("{e:?}"),
                    field: None,
                })?;
            effects.push(DecisionEffect::ValidationRequested {
                task_id: p.task_id.clone(),
                run_id: p.run_id.clone(),
            });
        }
        Ok(effects)
    }

    /// Task가 바라는 상태 중 하나가 될 때까지 기다립니다(Run 종료 보고마다 확인).
    pub async fn wait_for(
        &self,
        task_id: &str,
        statuses: &[TaskStatus],
        timeout: Duration,
    ) -> Result<TaskStatus, PlanError> {
        let mut reports = self.host.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let status = self
                .store
                .task(task_id)
                .map_err(store_error)?
                .ok_or_else(|| PlanError::NotFound(task_id.to_owned()))?
                .status;
            if statuses.contains(&status) {
                return Ok(status);
            }
            if tokio::time::timeout_at(deadline, reports.recv())
                .await
                .is_err()
            {
                return Err(PlanError::Turn(format!(
                    "task {task_id} is still {status:?}"
                )));
            }
        }
    }
}

async fn wait_report(
    reports: &mut tokio::sync::broadcast::Receiver<RunReport>,
    run_id: &str,
    timeout: Duration,
) -> Result<RunReport, PlanError> {
    tokio::time::timeout(timeout, async {
        loop {
            match reports.recv().await {
                Ok(report) if report.run_id == run_id => return Ok(report),
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return Err(PlanError::Turn("run reports closed".into())),
            }
        }
    })
    .await
    .map_err(|_| PlanError::Turn("master turn timed out".into()))?
}

fn rejected(decision: &MasterDecision, code: RejectionCode, message: String) -> DecisionOutcome {
    DecisionOutcome::Rejected {
        decision_id: decision.decision_id.clone(),
        idempotency_key: decision.idempotency_key.clone(),
        rejection: DecisionRejection {
            code,
            message,
            field: None,
        },
        replayed: false,
        recorded_at: crate::integration::timestamp(),
    }
}

fn replayed(first: DecisionOutcome) -> DecisionOutcome {
    match first {
        DecisionOutcome::Accepted {
            decision_id,
            idempotency_key,
            effects,
            recorded_at,
            ..
        } => DecisionOutcome::Accepted {
            decision_id,
            idempotency_key,
            effects,
            replayed: true,
            recorded_at,
        },
        DecisionOutcome::Rejected {
            decision_id,
            idempotency_key,
            rejection,
            recorded_at,
            ..
        } => DecisionOutcome::Rejected {
            decision_id,
            idempotency_key,
            rejection,
            replayed: true,
            recorded_at,
        },
    }
}
