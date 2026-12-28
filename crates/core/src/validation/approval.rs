//! 저장소 기반 승인 서비스 (Spec §11.2·§11.3, VERIFY-03·07, GIT-05·08, SAFE-05, PH1-VALIDATION).
//!
//! - 승인 요청은 대상 Artifact Version, 행위(대상·인자 Digest), 계약 Revision, 현재 Policy Revision(설정 Digest)을 고정합니다.
//! - `user_only` 승인이나 현재 정책의 `masterApprovableActions`에 없는 행위는 마스터가 결정할 수 없고 `Forbidden`으로 거부합니다 (§11.2, §13.1).
//! - 실행 직전 `consume`은 기한 만료, 현재 Policy Revision, `ApprovalDecision::permits`를 모두 다시 확인한 뒤
//!   한 번만 `Consumed`로 바꿉니다. 중복 소비·대상 불일치·정책 변경은 거짓을 돌려줍니다.
//! - 모든 상태 변경은 [`Store::apply`]를 통해 `approvals` 테이블과 `Journal`에 같은 Transaction으로 남습니다.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use telos_schema::{
    ApprovalAction, ApprovalActor, ApprovalAnswer, ApprovalDecision, ApprovalKind, ApprovalState,
    ArtifactHolder, ArtifactReference, ArtifactVersionRef, JournalKind, JournalScope, JsonObject,
    PermissionSet, ResolvedConfig,
};

use super::time::{self, Clock};
use super::{ApprovalRequest, ApprovalService, LinkedWrites, ValidationError};
use crate::config::{ConfigService, effective_permissions};
use crate::persistence::{StateWrite, Store, StoreError, WriteBatch};

/// [`StoreApprovalService`]의 설정입니다.
#[derive(Debug, Clone)]
pub struct ApprovalServiceConfig {
    /// 현재 Policy Revision(설정 Digest)과 권한 상한을 해석할 프로젝트 루트입니다.
    pub project_root: PathBuf,
}

impl ApprovalServiceConfig {
    pub fn new(project_root: impl Into<PathBuf>) -> Self {
        Self {
            project_root: project_root.into(),
        }
    }
}

/// [`Store`]에 영속하는 [`ApprovalService`] 구현입니다.
pub struct StoreApprovalService {
    config: ApprovalServiceConfig,
    store: Arc<dyn Store>,
    settings: Arc<dyn ConfigService>,
    clock: Clock,
    /// 같은 승인 ID의 동시 `decide`·`consume`·`revoke`를 직렬화합니다.
    gate: tokio::sync::Mutex<()>,
}

impl StoreApprovalService {
    pub fn new(
        config: ApprovalServiceConfig,
        store: Arc<dyn Store>,
        settings: Arc<dyn ConfigService>,
        clock: Option<Clock>,
    ) -> Self {
        Self {
            config,
            store,
            settings,
            clock: clock.unwrap_or_else(time::system_clock),
            gate: tokio::sync::Mutex::new(()),
        }
    }

    /// 저장된 승인 기록을 조회합니다.
    pub fn get(&self, approval_id: &str) -> Result<Option<ApprovalDecision>, ValidationError> {
        self.store.approval(approval_id).map_err(store_error)
    }

    /// Plan 안의 기한이 지난 `Pending`·`Granted` 승인을 `Expired`로 기록합니다.
    pub async fn expire_stale(&self, plan_id: &str) -> Result<Vec<String>, ValidationError> {
        let _guard = self.gate.lock().await;
        let now = (self.clock)();
        let approvals = self.store.plan_approvals(plan_id).map_err(store_error)?;
        let mut expired_ids = Vec::new();
        let mut writes = Vec::new();
        for mut decision in approvals {
            if matches!(
                decision.state,
                ApprovalState::Pending | ApprovalState::Granted
            ) && is_expired(&decision, now)
            {
                let expected = decision.state_version;
                decision.state = ApprovalState::Expired;
                expired_ids.push(decision.approval_id.clone());
                writes.push(StateWrite::Approval {
                    decision,
                    expected_version: Some(expected),
                });
            }
        }
        if !writes.is_empty() {
            self.store
                .apply(WriteBatch::new(writes))
                .map_err(store_error)?;
        }
        Ok(expired_ids)
    }

    fn resolve_policy(&self) -> Result<(ResolvedConfig, PermissionSet), ValidationError> {
        let (config, _) = self
            .settings
            .resolve(&self.config.project_root)
            .map_err(|e| ValidationError::NotAllowed {
                reason: format!("configuration could not be resolved: {e:?}"),
            })?;
        let permissions =
            effective_permissions(&config, &[]).map_err(|e| ValidationError::NotAllowed {
                reason: format!("permissions could not be resolved: {e:?}"),
            })?;
        Ok((config, permissions))
    }

    fn mark_expired(&self, mut decision: ApprovalDecision) -> Result<(), ValidationError> {
        let expected = decision.state_version;
        decision.state = ApprovalState::Expired;
        self.store
            .apply(WriteBatch::new(vec![StateWrite::Approval {
                decision,
                expected_version: Some(expected),
            }]))
            .map_err(store_error)?;
        Ok(())
    }
}

#[async_trait]
impl ApprovalService for StoreApprovalService {
    async fn request_with(
        &self,
        request: ApprovalRequest,
        linked: LinkedWrites,
    ) -> Result<ApprovalDecision, ValidationError> {
        let _guard = self.gate.lock().await;
        if request.plan_id.trim().is_empty() {
            return Err(ValidationError::NotAllowed {
                reason: "approval request requires a non-empty planId".into(),
            });
        }
        if request.kind == ApprovalKind::Action && request.action.is_none() {
            return Err(ValidationError::NotAllowed {
                reason: "action approval requires an ApprovalAction".into(),
            });
        }
        if let Some(expires_at) = &request.expires_at
            && time::parse(expires_at).is_none()
        {
            return Err(ValidationError::NotAllowed {
                reason: format!("invalid expiresAt timestamp: {expires_at}"),
            });
        }

        // 대상 Artifact Version이 실제로 저장되어 있는지 확인합니다 (§11.2, VERIFY-03).
        for target in &request.targets {
            if self
                .store
                .artifact_version(target)
                .map_err(store_error)?
                .is_none()
            {
                return Err(ValidationError::NotFound {
                    entity: format!("artifact:{}/{}", target.artifact_id, target.version_id),
                });
            }
        }

        let (config, permissions) = self.resolve_policy()?;
        // §13.1: 마스터 승인 가능 목록에 없는 행위는 사용자 전용입니다 (SAFE-05).
        let action_requires_user = request
            .action
            .as_ref()
            .is_some_and(|act| !permissions.is_master_approvable(&act.action));
        let user_only = request.user_only || action_requires_user;

        let approval_id = new_id("approval")?;
        let now_text = time::format((self.clock)());
        let decision = ApprovalDecision {
            approval_id: approval_id.clone(),
            kind: request.kind,
            plan_id: request.plan_id,
            task_id: request.task_id,
            run_id: request.run_id,
            contract_revision: request.contract_revision,
            targets: request.targets,
            action: request.action,
            decided_by: None,
            answer: None,
            user_only,
            policy_revision: config.digest,
            expires_at: request.expires_at,
            state: ApprovalState::Pending,
            state_version: 0,
            created_at: now_text.clone(),
            decided_at: None,
        };

        // 승인 기록과 대상 Artifact 참조를 같은 Transaction으로 저장합니다 (ART-03, §14.1).
        let mut writes = Vec::with_capacity(1 + decision.targets.len());
        writes.push(StateWrite::Approval {
            decision: decision.clone(),
            expected_version: None,
        });
        let mut seen = HashSet::new();
        for target in &decision.targets {
            if seen.insert(target.clone()) {
                writes.push(StateWrite::ArtifactReference {
                    reference: ArtifactReference {
                        target: target.clone(),
                        holder: ArtifactHolder::Approval {
                            approval_id: approval_id.clone(),
                        },
                        created_at: now_text.clone(),
                    },
                });
            }
        }
        writes.extend(linked(&decision));
        self.store
            .apply(WriteBatch::new(writes))
            .map_err(store_error)?;

        let mut stored = decision;
        stored.state_version = 1;
        Ok(stored)
    }

    async fn decide(
        &self,
        approval_id: &str,
        actor: ApprovalActor,
        answer: ApprovalAnswer,
    ) -> Result<ApprovalDecision, ValidationError> {
        let _guard = self.gate.lock().await;
        let mut decision = self
            .store
            .approval(approval_id)
            .map_err(store_error)?
            .ok_or_else(|| not_found(approval_id))?;

        // §11.2, SAFE-05: 사용자 전용 승인에 마스터가 결정하려 하면 즉시 Forbidden으로 거부합니다.
        if matches!(actor, ApprovalActor::Master { .. }) {
            if decision.user_only {
                return Err(ValidationError::Forbidden {
                    reason: format!(
                        "approval {approval_id} is user-only and cannot be decided by master"
                    ),
                });
            }
            if let Some(action) = &decision.action {
                let (_, permissions) = self.resolve_policy()?;
                if !permissions.is_master_approvable(&action.action) {
                    return Err(ValidationError::Forbidden {
                        reason: format!(
                            "action '{}' is not in masterApprovableActions",
                            action.action
                        ),
                    });
                }
            }
        }

        if decision.state != ApprovalState::Pending {
            return Err(ValidationError::VersionConflict {
                entity: format!("approval:{approval_id} is already {:?}", decision.state),
            });
        }

        let now = (self.clock)();
        if is_expired(&decision, now) {
            self.mark_expired(decision)?;
            return Err(ValidationError::NotAllowed {
                reason: format!("approval {approval_id} has expired"),
            });
        }

        let expected = decision.state_version;
        decision.decided_by = Some(actor);
        decision.answer = Some(answer);
        decision.decided_at = Some(time::format(now));
        decision.state = match answer {
            ApprovalAnswer::Allow => ApprovalState::Granted,
            ApprovalAnswer::Deny => ApprovalState::Denied,
        };

        self.store
            .apply(WriteBatch::new(vec![StateWrite::Approval {
                decision: decision.clone(),
                expected_version: Some(expected),
            }]))
            .map_err(store_error)?;

        decision.state_version = expected + 1;
        Ok(decision)
    }

    async fn consume(
        &self,
        approval_id: &str,
        targets: &[ArtifactVersionRef],
        action: Option<&ApprovalAction>,
    ) -> Result<bool, ValidationError> {
        let _guard = self.gate.lock().await;
        let mut decision = self
            .store
            .approval(approval_id)
            .map_err(store_error)?
            .ok_or_else(|| not_found(approval_id))?;

        let now = (self.clock)();
        if matches!(
            decision.state,
            ApprovalState::Pending | ApprovalState::Granted
        ) && is_expired(&decision, now)
        {
            self.mark_expired(decision)?;
            return Ok(false);
        }

        // 실행 직전 현재 Policy Revision과 권한 상한을 다시 확인합니다 (§11.2, VERIFY-03·07).
        let (config, permissions) = self.resolve_policy()?;
        if !decision.permits(targets, action, &config.digest) {
            return Ok(false);
        }
        if matches!(decision.decided_by, Some(ApprovalActor::Master { .. }))
            && let Some(act) = action
            && !permissions.is_master_approvable(&act.action)
        {
            return Ok(false);
        }

        let expected = decision.state_version;
        decision.state = ApprovalState::Consumed;
        self.store
            .apply(WriteBatch::new(vec![StateWrite::Approval {
                decision,
                expected_version: Some(expected),
            }]))
            .map_err(store_error)?;
        Ok(true)
    }

    async fn revoke(&self, approval_id: &str, reason: &str) -> Result<(), ValidationError> {
        let _guard = self.gate.lock().await;
        let mut decision = self
            .store
            .approval(approval_id)
            .map_err(store_error)?
            .ok_or_else(|| not_found(approval_id))?;

        match decision.state {
            ApprovalState::Revoked => return Ok(()),
            ApprovalState::Consumed => {
                return Err(ValidationError::VersionConflict {
                    entity: format!("approval:{approval_id} was already consumed"),
                });
            }
            ApprovalState::Pending
            | ApprovalState::Granted
            | ApprovalState::Denied
            | ApprovalState::Expired => {}
        }

        let expected = decision.state_version;
        decision.state = ApprovalState::Revoked;
        let scope = JournalScope {
            plan_id: Some(decision.plan_id.clone()),
            task_id: decision.task_id.clone(),
            run_id: decision.run_id.clone(),
        };
        let mut payload = JsonObject::new();
        payload.insert("event".into(), json!("approval_revoked"));
        payload.insert("approvalId".into(), json!(approval_id));
        payload.insert("reason".into(), json!(reason));

        // 승인 철회 상태와 철회 사유 Control Journal을 같은 Transaction으로 남깁니다 (§11.2, §14.1).
        self.store
            .apply(WriteBatch::new(vec![
                StateWrite::Approval {
                    decision,
                    expected_version: Some(expected),
                },
                StateWrite::Journal {
                    scope,
                    kind: JournalKind::Control,
                    payload,
                },
            ]))
            .map_err(store_error)?;
        Ok(())
    }
}

fn is_expired(decision: &ApprovalDecision, now_secs: u64) -> bool {
    let Some(expires_at) = decision.expires_at.as_deref() else {
        return false;
    };
    match time::parse(expires_at) {
        Some(deadline) => now_secs >= deadline,
        // 기한 형식을 해석할 수 없으면 통과시키지 않습니다.
        None => true,
    }
}

fn not_found(approval_id: &str) -> ValidationError {
    ValidationError::NotFound {
        entity: format!("approval:{approval_id}"),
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
