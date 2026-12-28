//! 완료된 쓰기 Task의 결과를 사용자의 원본 Branch에 반영합니다 (§10·§11.2, H0 D9, GIT-05, SB-33, OD-48).
//!
//! 1. `git-worktree` 쓰기 Task가 완료되고 바뀐 파일이 있으면 행위 승인(`git-merge`)을 엽니다. 대상은 그 Task의 Diff
//!    Artifact이고, Workspace·Revision·원본 Branch를 인자 Digest로 고정합니다.
//! 2. 허용하면 승인을 소비하고 로컬 원본 Branch에 Merge Commit을 만듭니다. push하지 않습니다.
//! 3. 결과(`merged`·`denied`·`conflict`·`failed`)를 승인마다 한 번 기록하고 Journal과 다음 마스터 Turn으로 알립니다.
//!
//! 커밋하지 않은 변경처럼 사용자가 풀 수 있는 이유로 실패하면 이유를 적어 새 승인을 엽니다. 새 승인은 사용자만 결정합니다.
//! 승인한 뒤 Core가 멈추면 다음 [`SourceMerges::advance`]가 이어서 처리합니다. 이미 들어 있는 Revision은 다시 합치지 않습니다.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use telos_schema::{
    ApprovalAction, ApprovalActor, ApprovalAnswer, ApprovalDecision, ApprovalKind, ApprovalState,
    ArtifactVersionRef, FileChange, IdempotencyRecord, JournalKind, JournalScope, JsonObject,
    SourceMergeRequest, TaskRecord, TaskStatus, WorkspaceMode, args_digest,
};

use super::PlanError;
use crate::{
    persistence::{StateWrite, Store, WriteBatch},
    validation::{ApprovalRequest, ApprovalService, ValidationError},
    workspace::{DIFF_OUTPUT_NAME, LocalWorkspaceManager, WorkspaceError, WorkspaceManager},
};

/// 원본 Branch 반영의 행위 이름입니다. `masterApprovableActions`에 넣으면 마스터가 결정할 수 있습니다.
pub const MERGE_ACTION: &str = "git-merge";
const OFFER_SCOPE: &str = "source-merge-offer";
const OUTCOME_SCOPE: &str = "source-merge-outcome";
/// 승인 안내에 이름을 적는 파일 수입니다. 전체는 Diff Artifact에 있습니다.
const LISTED_FILES: usize = 5;

/// 승인 하나가 묻는 내용입니다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeOffer {
    pub approval_id: String,
    pub task_id: String,
    pub workspace_id: String,
    pub branch: String,
    pub revision: String,
    pub files: Vec<String>,
    /// 앞서 허용했지만 반영하지 못한 이유
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_failure: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MergeStatus {
    Merged,
    Denied,
    /// 원본 Branch와 충돌. 원본은 그대로이고 결과는 Task Branch에 남습니다.
    Conflict,
    /// 사용자가 원인을 풀면 다시 할 수 있음. 새 승인을 엽니다.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeOutcome {
    pub approval_id: String,
    pub task_id: String,
    pub status: MergeStatus,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 충돌한 파일
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

/// 반영할 수 있는 Task 결과입니다.
struct Candidate {
    workspace_id: String,
    branch: String,
    revision: String,
    target: ArtifactVersionRef,
}

impl MergeOffer {
    pub fn summary(&self) -> String {
        format!(
            "작업 {}의 결과를 {} Branch에 반영할까요?",
            self.task_id, self.branch
        )
    }

    pub fn reason(&self) -> String {
        let mut names = self
            .files
            .iter()
            .take(LISTED_FILES)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if self.files.len() > LISTED_FILES {
            names.push_str(" 등");
        }
        let changed = format!("바뀐 파일 {}개: {names}", self.files.len());
        match &self.previous_failure {
            Some(failure) => format!("{failure} {changed}"),
            None => changed,
        }
    }

    fn action(&self) -> ApprovalAction {
        merge_action(&self.workspace_id, &self.branch, &self.revision)
    }
}

fn merge_action(workspace_id: &str, branch: &str, revision: &str) -> ApprovalAction {
    ApprovalAction {
        action: MERGE_ACTION.into(),
        target: branch.to_owned(),
        args_digest: args_digest(&json!({
            "workspaceId": workspace_id,
            "sourceBranch": branch,
            "approvedRevision": revision,
        })),
    }
}

impl MergeOutcome {
    /// 다음 마스터 Turn에 넣는 문장입니다.
    fn message(&self) -> String {
        let (task, branch) = (&self.task_id, &self.branch);
        match self.status {
            MergeStatus::Merged => format!(
                "The result of task {task} was merged into {branch}. Tasks that start from now on see its files."
            ),
            MergeStatus::Denied => format!(
                "Merging the result of task {task} into {branch} was declined. {branch} was not changed, and other tasks do not see its files. This plan cannot merge it any more: do not offer that. The user can still merge the result branch with git."
            ),
            MergeStatus::Conflict => format!(
                "The result of task {task} conflicts with {branch} in {} and was not merged. {branch} was not changed. If the work is still needed, create a new task that redoes it on the current files.",
                self.files.join(", ")
            ),
            MergeStatus::Failed => format!(
                "The result of task {task} could not be merged into {branch} yet. The user was asked again."
            ),
        }
    }
}

fn is_merge(approval: &ApprovalDecision) -> bool {
    approval.kind == ApprovalKind::Action
        && approval
            .action
            .as_ref()
            .is_some_and(|a| a.action == MERGE_ACTION)
}

fn changed_path(change: &FileChange) -> String {
    match change {
        FileChange::Added { path }
        | FileChange::Modified { path }
        | FileChange::Deleted { path }
        | FileChange::Renamed { path, .. } => path.clone(),
    }
}

fn store_error<E: std::fmt::Debug>(e: E) -> PlanError {
    PlanError::Store(format!("{e:?}"))
}

fn object<T: Serialize>(value: &T) -> JsonObject {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => map,
        _ => unreachable!("merge records serialize to objects"),
    }
}

pub struct SourceMerges {
    store: Arc<dyn Store>,
    workspace: Arc<LocalWorkspaceManager>,
    approvals: Arc<dyn ApprovalService>,
    /// 승인을 열고 처리하는 일은 한 번에 하나입니다.
    gate: tokio::sync::Mutex<()>,
}

impl SourceMerges {
    pub fn new(
        store: Arc<dyn Store>,
        workspace: Arc<LocalWorkspaceManager>,
        approvals: Arc<dyn ApprovalService>,
    ) -> Self {
        Self {
            store,
            workspace,
            approvals,
            gate: tokio::sync::Mutex::new(()),
        }
    }

    /// 결정된 승인을 처리하고, `open_new`면 새로 완료된 Task의 승인을 엽니다. 마스터에게 알릴 문장을 돌려줍니다.
    pub async fn advance(&self, plan_id: &str, open_new: bool) -> Result<Vec<String>, PlanError> {
        let _guard = self.gate.lock().await;
        let mut news = Vec::new();
        for task in self.store.plan_tasks(plan_id).map_err(store_error)? {
            if task.status != TaskStatus::Completed {
                continue;
            }
            let latest = self.latest(plan_id, &task.spec.id)?;
            let Some(approval) = latest else {
                if open_new && let Some(candidate) = self.candidate(&task)? {
                    self.open(&task, candidate, None).await?;
                }
                continue;
            };
            let outcome = match self.outcome(&approval.approval_id)? {
                Some(outcome) => outcome,
                None => {
                    let Some(offer) = self.offer(&approval.approval_id)? else {
                        // 이전 버전은 승인과 내용을 따로 저장했습니다. 내용이 없으면 물을 수 없으므로 새로 엽니다.
                        self.discard(&approval, "the merge request was incomplete")
                            .await?;
                        if let Some(candidate) = self.candidate(&task)? {
                            self.open(&task, candidate, None).await?;
                        }
                        continue;
                    };
                    if approval.state == ApprovalState::Pending {
                        continue;
                    }
                    let outcome = self.settle(&approval, &offer).await?;
                    self.record_outcome(plan_id, &outcome)?;
                    news.push(outcome.message());
                    outcome
                }
            };
            // 기록만 남기고 멈췄을 때도 여기서 다시 엽니다.
            if outcome.status == MergeStatus::Failed
                && let Some(candidate) = self.candidate(&task)?
            {
                self.open(&task, candidate, outcome.reason).await?;
            }
        }
        Ok(news)
    }

    /// 사용자나 마스터의 결정을 저장합니다. 반영은 다음 [`Self::advance`]가 합니다.
    pub async fn decide(
        &self,
        approval_id: &str,
        actor: ApprovalActor,
        answer: ApprovalAnswer,
    ) -> Result<ApprovalDecision, ValidationError> {
        self.approvals.decide(approval_id, actor, answer).await
    }

    /// 아직 답하지 않은 반영 승인입니다.
    pub fn pending(&self, plan_id: &str) -> Result<Vec<(ApprovalDecision, MergeOffer)>, PlanError> {
        let mut pending = Vec::new();
        for approval in self.store.plan_approvals(plan_id).map_err(store_error)? {
            if is_merge(&approval)
                && approval.state == ApprovalState::Pending
                && let Some(offer) = self.offer(&approval.approval_id)?
            {
                pending.push((approval, offer));
            }
        }
        Ok(pending)
    }

    /// 답은 했지만 다음 [`Self::advance`]가 아직 처리하지 않은 승인이 있는지 봅니다.
    pub fn settling(&self, plan_id: &str) -> Result<bool, PlanError> {
        for task in self.store.plan_tasks(plan_id).map_err(store_error)? {
            if task.status == TaskStatus::Completed
                && let Some(approval) = self.latest(plan_id, &task.spec.id)?
                && approval.state != ApprovalState::Pending
                && self.offer(&approval.approval_id)?.is_some()
                && self.outcome(&approval.approval_id)?.is_none()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 마스터에게 보여 주는 그 Task의 반영 상태입니다. 반영할 것이 없으면 `None`입니다.
    pub fn state(&self, plan_id: &str, task_id: &str) -> Result<Option<Value>, PlanError> {
        let Some(approval) = self.latest(plan_id, task_id)? else {
            return Ok(None);
        };
        if let Some(outcome) = self.outcome(&approval.approval_id)? {
            let mut state = json!({"status": outcome.status, "branch": outcome.branch});
            if !outcome.files.is_empty() {
                state["conflictingFiles"] = json!(outcome.files);
            }
            return Ok(Some(state));
        }
        Ok(Some(json!({
            "status": "pending",
            "branch": approval.action.as_ref().map(|a| a.target.as_str()),
        })))
    }

    fn latest(&self, plan_id: &str, task_id: &str) -> Result<Option<ApprovalDecision>, PlanError> {
        Ok(self
            .store
            .plan_approvals(plan_id)
            .map_err(store_error)?
            .into_iter()
            .rfind(|a| is_merge(a) && a.task_id.as_deref() == Some(task_id)))
    }

    /// 쓰기 Worktree에 기준과 다른 고정 Revision이 있고, 시작할 때 원본이 Branch에 있었을 때만 반영할 수 있습니다.
    fn candidate(&self, task: &TaskRecord) -> Result<Option<Candidate>, PlanError> {
        let Some(workspace) = self
            .store
            .task_workspaces(&task.spec.id)
            .map_err(store_error)?
            .into_iter()
            .rfind(|w| w.mode == WorkspaceMode::GitWorktree && !w.read_only)
        else {
            return Ok(None);
        };
        let Some(baseline) = workspace.baseline else {
            return Ok(None);
        };
        let diff = self
            .store
            .task_artifacts(&task.spec.id)
            .map_err(store_error)?
            .into_iter()
            .rfind(|v| v.output_name == DIFF_OUTPUT_NAME && v.task_revision == task.spec.revision);
        let (Some(branch), Some(diff)) = (baseline.branch, diff) else {
            return Ok(None);
        };
        Ok(diff
            .source_revision
            .filter(|revision| *revision != baseline.base_commit)
            .map(|revision| Candidate {
                workspace_id: workspace.workspace_id,
                branch,
                revision,
                target: ArtifactVersionRef {
                    artifact_id: diff.artifact_id,
                    version_id: diff.version_id,
                },
            }))
    }

    async fn open(
        &self,
        task: &TaskRecord,
        candidate: Candidate,
        previous_failure: Option<String>,
    ) -> Result<(), PlanError> {
        let files: Vec<String> = self
            .workspace
            .changed_files(&candidate.workspace_id, &candidate.revision)
            .await
            .map_err(store_error)?
            .iter()
            .map(changed_path)
            .collect();
        if files.is_empty() {
            return Ok(());
        }
        let action = merge_action(
            &candidate.workspace_id,
            &candidate.branch,
            &candidate.revision,
        );
        let user_only = previous_failure.is_some();
        let request = ApprovalRequest {
            kind: ApprovalKind::Action,
            plan_id: task.spec.plan_id.clone(),
            task_id: Some(task.spec.id.clone()),
            // Run에 묶인 행위 승인은 재시작 때 철회합니다. 이 승인은 끝난 Task의 것이라 그대로 남아야 합니다.
            run_id: None,
            contract_revision: Some(task.spec.revision),
            targets: vec![candidate.target],
            action: Some(action),
            user_only,
            expires_at: None,
        };
        let (plan_id, task_id) = (task.spec.plan_id.clone(), task.spec.id.clone());
        // 승인과 묻는 내용을 한 번에 저장합니다. 나누면 그 사이에 내용 없는 승인이 보이고, 답이 일반 승인으로 처리됩니다.
        let linked = move |approval: &ApprovalDecision| {
            let offer = MergeOffer {
                approval_id: approval.approval_id.clone(),
                task_id,
                workspace_id: candidate.workspace_id,
                branch: candidate.branch,
                revision: candidate.revision,
                files,
                previous_failure,
            };
            records(
                &plan_id,
                OFFER_SCOPE,
                &offer.approval_id,
                &offer.task_id,
                object(&offer),
                json!({
                    "event": "source-merge-requested",
                    "approvalId": offer.approval_id,
                    "taskId": offer.task_id,
                    "summary": offer.summary(),
                    "reason": offer.reason(),
                    "userOnly": approval.user_only,
                }),
            )
        };
        self.approvals
            .request_with(request, Box::new(linked))
            .await
            .map(|_| ())
            .map_err(store_error)
    }

    /// 결정된 승인 하나를 처리합니다. 저장소 오류만 `Err`입니다.
    async fn settle(
        &self,
        approval: &ApprovalDecision,
        offer: &MergeOffer,
    ) -> Result<MergeOutcome, PlanError> {
        let outcome = |status| MergeOutcome {
            approval_id: offer.approval_id.clone(),
            task_id: offer.task_id.clone(),
            status,
            branch: offer.branch.clone(),
            merge_commit: None,
            reason: None,
            files: Vec::new(),
        };
        let failed = |reason: String| MergeOutcome {
            reason: Some(reason),
            ..outcome(MergeStatus::Failed)
        };
        match approval.state {
            ApprovalState::Granted => {}
            // 소비한 뒤 결과를 남기기 전에 Core가 멈췄습니다. 이미 들어 있는지 봅니다.
            ApprovalState::Consumed => {
                let merged = self
                    .workspace
                    .contains(&offer.branch, &offer.revision)
                    .await
                    .unwrap_or(false);
                return Ok(if merged {
                    outcome(MergeStatus::Merged)
                } else {
                    failed("앞서 허용한 반영이 끝나기 전에 Core가 멈췄습니다.".into())
                });
            }
            _ => return Ok(outcome(MergeStatus::Denied)),
        }
        let allowed = self
            .approvals
            .consume(
                &approval.approval_id,
                &approval.targets,
                Some(&offer.action()),
            )
            .await
            .map_err(store_error)?;
        if !allowed {
            self.discard(approval, "the policy changed after the approval")
                .await?;
            return Ok(failed(
                "승인을 요청한 뒤 설정이 바뀌어 다시 확인이 필요합니다.".into(),
            ));
        }
        let merged = self
            .workspace
            .merge(SourceMergeRequest {
                workspace_id: offer.workspace_id.clone(),
                source_branch: offer.branch.clone(),
                approved_revision: offer.revision.clone(),
                approval_id: offer.approval_id.clone(),
            })
            .await;
        Ok(match merged {
            Ok(result) => {
                // 결과가 원본에 들어갔으므로 작업용 폴더와 Branch를 정리합니다. 못 지우면 남겨 둡니다.
                let _ = self.workspace.release(&offer.workspace_id).await;
                MergeOutcome {
                    merge_commit: Some(result.merge_commit),
                    ..outcome(MergeStatus::Merged)
                }
            }
            Err(WorkspaceError::MergeConflict { files }) => MergeOutcome {
                files,
                ..outcome(MergeStatus::Conflict)
            },
            Err(WorkspaceError::LockConflict { .. }) => failed(
                "원본을 읽는 작업이 실행 중이라 반영하지 못했습니다. 끝난 뒤 다시 허용해 주세요."
                    .into(),
            ),
            Err(WorkspaceError::SourceChanged { reason }) => failed(format!(
                "커밋하지 않은 변경이 있거나 원본이 바뀌어 반영하지 못했습니다. 정리한 뒤 다시 허용해 주세요 ({reason})."
            )),
            Err(
                WorkspaceError::MergeRejected { reason: detail }
                | WorkspaceError::Git { message: detail }
                | WorkspaceError::Storage { message: detail },
            ) => failed(format!("반영하지 못했습니다 ({detail}).")),
        })
    }

    async fn discard(&self, approval: &ApprovalDecision, reason: &str) -> Result<(), PlanError> {
        match self.approvals.revoke(&approval.approval_id, reason).await {
            Ok(()) | Err(ValidationError::VersionConflict { .. }) => Ok(()),
            Err(e) => Err(store_error(e)),
        }
    }

    /// 승인이 묻는 내용입니다. 원본 반영 승인이 아니면 `None`입니다.
    pub fn offer(&self, approval_id: &str) -> Result<Option<MergeOffer>, PlanError> {
        self.read(OFFER_SCOPE, approval_id)
    }

    pub fn outcome(&self, approval_id: &str) -> Result<Option<MergeOutcome>, PlanError> {
        self.read(OUTCOME_SCOPE, approval_id)
    }

    fn read<T: for<'de> Deserialize<'de>>(
        &self,
        scope: &str,
        key: &str,
    ) -> Result<Option<T>, PlanError> {
        self.store
            .idempotency(scope, key)
            .map_err(store_error)?
            .map(|r| serde_json::from_value(Value::Object(r.result)).map_err(store_error))
            .transpose()
    }

    fn record_outcome(&self, plan_id: &str, outcome: &MergeOutcome) -> Result<(), PlanError> {
        let mut event = json!(outcome);
        event["event"] = json!("source-merge-finished");
        self.store
            .apply(WriteBatch::new(records(
                plan_id,
                OUTCOME_SCOPE,
                &outcome.approval_id,
                &outcome.task_id,
                object(outcome),
                event,
            )))
            .map(|_| ())
            .map_err(store_error)
    }
}

/// 승인마다 한 번 남기는 기록과 그 Journal 항목입니다.
fn records(
    plan_id: &str,
    scope: &str,
    key: &str,
    task_id: &str,
    result: JsonObject,
    event: Value,
) -> Vec<StateWrite> {
    vec![
        StateWrite::Idempotency {
            record: IdempotencyRecord {
                scope: scope.into(),
                key: key.to_owned(),
                payload_digest: args_digest(&Value::Object(result.clone())),
                result,
                created_at: crate::integration::timestamp(),
            },
        },
        StateWrite::Journal {
            scope: JournalScope {
                plan_id: Some(plan_id.to_owned()),
                task_id: Some(task_id.to_owned()),
                run_id: None,
            },
            kind: JournalKind::Control,
            payload: object(&event),
        },
    ]
}
