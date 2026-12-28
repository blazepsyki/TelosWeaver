//! 정식 정책 서비스의 설정 기반 구현 (PH1-MASTER, §9.1·§13.1). Scheduler의 [`SchedulerPolicy`]와
//! 마스터 결정 검사의 [`TrustedLookup`]을 같은 판단으로 제공합니다.
//!
//! - 권한 상한은 설정의 `permissions`(사용자/Host 계층이 준 범위의 누적 교집합, CFG-02)입니다. 주지 않은 권한은 없습니다.
//! - Run 승인: Provider·Host·Workspace 모드가 상한 안이어야 합니다. `directory` 쓰기 Task는 Workspace ID가 쓰기 허용 목록에
//!   있어야 하고, `git-worktree`는 Core가 만든 격리 폴더에만 쓰므로 모드 허용으로 충분합니다(OD-46).
//!   모델 목록을 설정했으면 그 안의 모델만 씁니다. Resume은 같은 Task의 Session만, Native Fork·Capsule은 같은 Plan의
//!   Session만 씁니다(SB-11). 승인 Revision은 설정 Digest입니다.
//! - 예산 Profile은 설정의 `budgetProfiles.<ID>`이며, 없으면 `default` 하나를 제품 기본값([`default_budget_profile`])으로 씁니다.
//! - 설정을 읽지 못하면 허용하지 않습니다.
use std::{path::PathBuf, sync::Arc};

use telos_schema::{
    BudgetProfile, ControlLimits, DelegateTaskInput, PermissionSet, ResolvedConfig, SessionMode,
    SessionRecord, SessionRequest, TaskSpec, WorkspaceMode,
};

use super::{LookupDenial, TrustedLookup};
use crate::{
    config::ConfigService,
    persistence::Store,
    scheduler::{ChildProfiles, CompletionRule, RunAuthorization, SchedulerPolicy},
};

pub const DEFAULT_BUDGET_PROFILE: &str = "default";

/// 설정에 예산 Profile이 없을 때의 `default` Profile입니다 (OD-31).
pub fn default_budget_profile() -> BudgetProfile {
    BudgetProfile {
        id: DEFAULT_BUDGET_PROFILE.into(),
        limits: ControlLimits::default(),
        run_timeout_secs: 1800,
        wait_timeout_secs: 3600,
        plan_timeout_secs: None,
        max_tokens: None,
        max_cost_usd: None,
        require_exact_cost: false,
        master_reserve_tasks: 0,
        master_reserve_tokens: None,
    }
}

/// 권한 상한에 걸린 설정 항목입니다. 사용자가 고칠 곳을 알 수 있게 항목과 값을 따로 둡니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyDenial {
    /// 고쳐야 할 설정 키(예: `permissions.providers`)
    pub setting: String,
    /// 그 키에 없는 값
    pub value: String,
    pub message: String,
}

impl PolicyDenial {
    fn new(setting: impl Into<String>, value: impl Into<String>, message: String) -> Self {
        Self {
            setting: setting.into(),
            value: value.into(),
            message,
        }
    }
}

pub struct ConfigPolicy {
    settings: Arc<dyn ConfigService>,
    store: Arc<dyn Store>,
    project_root: PathBuf,
    host_id: String,
}

impl ConfigPolicy {
    pub fn new(
        settings: Arc<dyn ConfigService>,
        store: Arc<dyn Store>,
        project_root: PathBuf,
        host_id: String,
    ) -> Self {
        Self {
            settings,
            store,
            project_root,
            host_id,
        }
    }

    fn config(&self) -> Result<ResolvedConfig, String> {
        self.settings
            .resolve(&self.project_root)
            .map(|(config, _)| config)
            .map_err(|e| format!("configuration could not be resolved: {e:?}"))
    }

    /// 지금 정책 Revision(설정 Digest)입니다. Run 승인과 마스터 결정 검사가 같은 값을 씁니다.
    pub fn revision(&self) -> Result<String, String> {
        self.config().map(|config| config.digest)
    }

    /// 지금 설정의 권한 상한입니다.
    pub fn permissions(&self) -> Result<PermissionSet, String> {
        let config = self.config()?;
        setting(&config, "permissions")
            .map(|v| {
                serde_json::from_value(v.clone()).map_err(|_| "invalid permissions".to_string())
            })
            .unwrap_or_else(|| Ok(PermissionSet::default()))
    }

    /// Task를 만들기 전에 이 틀로 실행할 수 있는지 봅니다(`plans.create`의 사전 검사). 설정을 읽지 못하면 거부입니다.
    pub fn preflight(&self, task: &TaskSpec) -> Result<(), PolicyDenial> {
        let config = self
            .config()
            .map_err(|message| PolicyDenial::new("config", "", message))?;
        self.check(&config, task)
    }

    /// Task가 권한 상한 안인지 확인합니다. Run 시작과 마스터 결정 검사가 같이 씁니다.
    fn check(&self, config: &ResolvedConfig, task: &TaskSpec) -> Result<(), PolicyDenial> {
        let permissions: PermissionSet = setting(config, "permissions")
            .map(|v| {
                serde_json::from_value(v.clone())
                    .map_err(|_| PolicyDenial::new("permissions", "", "invalid permissions".into()))
            })
            .unwrap_or_else(|| Ok(PermissionSet::default()))?;
        let provider = &task.agent.provider;
        if !permissions.providers.contains(provider) {
            return Err(PolicyDenial::new(
                "permissions.providers",
                provider,
                format!("provider {provider} is not permitted"),
            ));
        }
        let host = &task.workspace.host_id;
        if host != &self.host_id || !permissions.host_ids.contains(host) {
            return Err(PolicyDenial::new(
                "permissions.hostIds",
                host,
                format!("host {host} is not permitted"),
            ));
        }
        let mode = task.workspace.mode;
        if !permissions.workspace_modes.contains(&mode) {
            let name = serde_json::to_value(mode)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            return Err(PolicyDenial::new(
                "permissions.workspaceModes",
                &name,
                format!("workspace mode {name} is not permitted"),
            ));
        }
        // `git-worktree`는 Core가 상태 디렉터리에 만든 Worktree에만 쓰고 원본은 바꾸지 않습니다 (§10, OD-46).
        if !task.workspace.read_only && mode != WorkspaceMode::GitWorktree {
            let id = task
                .workspace
                .workspace_id
                .clone()
                .unwrap_or_else(|| format!("ws-{}", task.id));
            if !permissions.writable_workspace_ids.contains(&id) {
                return Err(PolicyDenial::new(
                    "permissions.writableWorkspaceIds",
                    &id,
                    format!("workspace {id} is not writable"),
                ));
            }
        }
        if let (Some(model), Some(models)) = (
            &task.agent.model,
            setting(config, &format!("providers.{provider}.models")).and_then(|v| v.as_array()),
        ) && !models.is_empty()
            && !models.iter().any(|m| m.as_str() == Some(model.as_str()))
        {
            return Err(PolicyDenial::new(
                format!("providers.{provider}.models"),
                model,
                format!("model {model} is not permitted for {provider}"),
            ));
        }
        if self.budget(config, &task.budget_profile_id).is_none() {
            return Err(PolicyDenial::new(
                "budgetProfiles",
                &task.budget_profile_id,
                format!("budget profile {} is not defined", task.budget_profile_id),
            ));
        }
        Ok(())
    }

    fn budget(&self, config: &ResolvedConfig, id: &str) -> Option<BudgetProfile> {
        match setting(config, &format!("budgetProfiles.{id}")) {
            Some(value) => serde_json::from_value(value.clone()).ok(),
            None if id == DEFAULT_BUDGET_PROFILE => Some(default_budget_profile()),
            None => None,
        }
    }
}

fn setting<'a>(config: &'a ResolvedConfig, key: &str) -> Option<&'a serde_json::Value> {
    config
        .settings
        .iter()
        .find(|s| s.key == key)
        .map(|s| &s.value)
}

impl SchedulerPolicy for ConfigPolicy {
    fn budget_profile(&self, profile_id: &str) -> Option<BudgetProfile> {
        let config = self.config().ok()?;
        self.budget(&config, profile_id)
    }

    fn child_profiles(
        &self,
        parent: &TaskSpec,
        _input: &DelegateTaskInput,
    ) -> Result<ChildProfiles, String> {
        // 자식은 부모의 Profile을 넘지 않도록 같은 Profile을 이어받습니다 (§9.3).
        Ok(ChildProfiles {
            permission_profile_id: parent.permission_profile_id.clone(),
            budget_profile_id: parent.budget_profile_id.clone(),
            completion_policy_id: parent.completion_policy_id.clone(),
        })
    }

    fn authorize_run(
        &self,
        task: &TaskSpec,
        session: &SessionRequest,
        source: Option<&SessionRecord>,
    ) -> Result<RunAuthorization, String> {
        let config = self.config()?;
        self.check(&config, task).map_err(|denial| denial.message)?;
        if let Some(source) = source {
            if source.provider != task.agent.provider && session.mode != SessionMode::Capsule {
                return Err("the source session belongs to another provider".into());
            }
            match session.mode {
                SessionMode::Resume if source.owner_task_id != task.id => {
                    return Err("the source session belongs to another task".into());
                }
                SessionMode::NativeFork | SessionMode::Capsule => {
                    let owner = self
                        .store
                        .task(&source.owner_task_id)
                        .map_err(|e| format!("source session owner could not be read: {e:?}"))?;
                    if owner.is_none_or(|owner| owner.spec.plan_id != task.plan_id) {
                        return Err("the source session belongs to another plan".into());
                    }
                }
                _ => {}
            }
        }
        Ok(RunAuthorization {
            policy_revision: config.digest,
        })
    }

    fn completion_rule(&self, _task: &TaskSpec) -> CompletionRule {
        CompletionRule::default()
    }
}

impl TrustedLookup for ConfigPolicy {
    fn check_task(&self, task: &TaskSpec) -> Result<(), LookupDenial> {
        let config = self.config().map_err(LookupDenial::Unavailable)?;
        self.check(&config, task)
            .map_err(|denial| LookupDenial::Denied(denial.message))
    }
}
