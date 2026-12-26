//! Phase 1 실행 조건: HOST가 Run 시작 직전에 [`LaunchBoard`]에 적은 계획을 Provider별 Launch로 바꿉니다.
//!
//! 계획은 저장된 `ContextSnapshot`(실행 폴더·Prompt)과 Task(모델·읽기 전용·역할)에서만 만듭니다.
//! Local API 클라이언트가 보낸 경로·권한을 쓰지 않습니다 (§7.2, §9.1). Provider별 기본값은 [`LaunchDefaults`]이며
//! 바꾸는 방법은 `docs/phase-1/OPERATING_DECISIONS.md`의 OD-30에 적었습니다.
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use telos_adapters::{
    AdapterError, AgentAdapter,
    agy::{AgyLaunch, AgyLaunchResolver},
    claude::{ClaudeLaunch, ClaudeLaunchResolver},
    codex::{CodexApprovals, CodexLaunch, CodexLaunchResolver, CodexSandbox},
};
use telos_schema::{
    AgentStatus, CapabilityState, CliDiscovery, FailureKind, RunContext, TaskSpec, capability_keys,
};

use crate::context::{ProviderCatalog, ProviderFacts};

/// 한 Run의 실행 계획입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub provider: String,
    pub task_id: String,
    pub cwd: PathBuf,
    pub prompt: String,
    pub model: Option<String>,
    pub read_only: bool,
    /// 마스터 Run에는 도구를 주지 않습니다. 결정 JSON만 출력합니다 (§4).
    pub master: bool,
}

/// Run ID별 실행 계획. HOST가 쓰고 Launcher가 읽습니다.
#[derive(Debug, Default)]
pub struct LaunchBoard {
    plans: Mutex<HashMap<String, LaunchPlan>>,
}

impl LaunchBoard {
    pub fn put(&self, run_id: &str, plan: LaunchPlan) {
        self.plans.lock().unwrap().insert(run_id.to_owned(), plan);
    }
    pub fn get(&self, run_id: &str) -> Option<LaunchPlan> {
        self.plans.lock().unwrap().get(run_id).cloned()
    }
    pub fn remove(&self, run_id: &str) {
        self.plans.lock().unwrap().remove(run_id);
    }
    fn plan(
        &self,
        provider: &str,
        task: &TaskSpec,
        context: &RunContext,
    ) -> Result<LaunchPlan, AdapterError> {
        let plan = self
            .get(&context.run_id)
            .ok_or_else(|| refuse("the run has no launch plan"))?;
        if plan.provider != provider || plan.task_id != task.id {
            return Err(refuse("the launch plan belongs to another run"));
        }
        Ok(plan)
    }
}

fn refuse(message: &str) -> AdapterError {
    AdapterError::Failure {
        kind: FailureKind::Configuration,
        message: message.into(),
    }
}

/// Provider별 실행 기본값 (OD-30). Phase 0 실환경 시험에서 쓴 값을 기준으로 합니다.
#[derive(Debug, Clone)]
pub struct LaunchDefaults {
    pub claude_permission_mode: String,
    pub claude_allowed_tools: Vec<String>,
    pub claude_disallowed_tools: Vec<String>,
    pub claude_setting_sources: Option<String>,
    /// Claude 쓰기 Run의 실행 중 승인(`--permission-prompt-tool stdio`). 켜면 허용·차단 목록 밖의 도구 요청이
    /// `approval_required`로 와서 마스터나 사용자가 답합니다(§4.3). 기본은 끔입니다(OD-36).
    pub claude_live_approval: bool,
    pub codex_effort: String,
    pub codex_run_timeout: Duration,
    pub agy_effort: Option<String>,
    pub agy_mode: Option<String>,
    /// 설정 `providers.<id>.vscodeListing = "hidden"`인 Provider (§7.6, DEC-08). 없으면 `listed`입니다.
    /// Antigravity의 `hidden`은 CLI 기본 데이터 폴더(`~/.gemini/antigravity-cli`)를 씁니다(Linux Remote SSH 인증, OD-42).
    pub hidden_listings: std::collections::BTreeSet<String>,
}

impl LaunchDefaults {
    /// 설정 항목에서 숨김 표시 Provider를 읽습니다. `listed`·`hidden` 밖의 값은 무시하지 않고 오류입니다.
    pub fn with_listings(
        mut self,
        settings: &[telos_schema::ResolvedSetting],
    ) -> Result<Self, String> {
        for s in settings {
            let Some(provider) = s
                .key
                .strip_prefix("providers.")
                .and_then(|rest| rest.strip_suffix(".vscodeListing"))
            else {
                continue;
            };
            match s.value.as_str() {
                Some("hidden") => {
                    self.hidden_listings.insert(provider.to_owned());
                }
                Some("listed") => {
                    self.hidden_listings.remove(provider);
                }
                _ => return Err(format!("{} must be \"listed\" or \"hidden\"", s.key)),
            }
        }
        Ok(self)
    }

    pub fn hidden(&self, provider: &str) -> bool {
        self.hidden_listings.contains(provider)
    }
}

impl Default for LaunchDefaults {
    fn default() -> Self {
        Self {
            claude_permission_mode: "acceptEdits".into(),
            claude_allowed_tools: ["Read", "Write", "Edit", "Glob", "Grep"]
                .map(String::from)
                .to_vec(),
            claude_disallowed_tools: ["Bash", "WebFetch", "WebSearch"].map(String::from).to_vec(),
            claude_setting_sources: Some("user".into()),
            claude_live_approval: false,
            codex_effort: "medium".into(),
            codex_run_timeout: Duration::from_secs(1800),
            agy_effort: None,
            agy_mode: Some("accept-edits".into()),
            hidden_listings: Default::default(),
        }
    }
}

const CLAUDE_WRITE_TOOLS: &[&str] = &["Write", "Edit", "NotebookEdit", "Bash"];

pub struct BoardClaudeLauncher {
    pub board: Arc<LaunchBoard>,
    pub defaults: LaunchDefaults,
}

impl ClaudeLaunchResolver for BoardClaudeLauncher {
    fn resolve(&self, task: &TaskSpec, context: &RunContext) -> Result<ClaudeLaunch, AdapterError> {
        let plan = self
            .board
            .plan(telos_adapters::claude::PROVIDER_ID, task, context)?;
        let d = &self.defaults;
        let (allowed, disallowed, tools) = if plan.master {
            (vec![], vec![], Some(vec![]))
        } else {
            let mut disallowed = d.claude_disallowed_tools.clone();
            let mut allowed = d.claude_allowed_tools.clone();
            if plan.read_only {
                for tool in CLAUDE_WRITE_TOOLS {
                    if !disallowed.iter().any(|t| t == tool) {
                        disallowed.push((*tool).into());
                    }
                }
                allowed.retain(|t| !CLAUDE_WRITE_TOOLS.contains(&t.as_str()));
            }
            (allowed, disallowed, None)
        };
        Ok(ClaudeLaunch {
            cwd: plan.cwd,
            prompt: plan.prompt,
            model: plan.model,
            permission_mode: if plan.read_only || plan.master {
                "default".into()
            } else {
                d.claude_permission_mode.clone()
            },
            allowed_tools: allowed,
            disallowed_tools: disallowed,
            tools,
            setting_sources: d.claude_setting_sources.clone(),
        })
    }
}

pub struct BoardCodexLauncher {
    pub board: Arc<LaunchBoard>,
    pub defaults: LaunchDefaults,
}

impl CodexLaunchResolver for BoardCodexLauncher {
    fn resolve(&self, task: &TaskSpec, context: &RunContext) -> Result<CodexLaunch, AdapterError> {
        let plan = self
            .board
            .plan(telos_adapters::codex::PROVIDER_ID, task, context)?;
        let model = plan
            .model
            .ok_or_else(|| refuse("codex runs need a model"))?;
        Ok(CodexLaunch {
            cwd: plan.cwd,
            prompt: plan.prompt,
            model,
            effort: self.defaults.codex_effort.clone(),
            sandbox: if plan.read_only || plan.master {
                CodexSandbox::ReadOnly
            } else {
                CodexSandbox::WorkspaceWrite
            },
            approvals: CodexApprovals::Deny,
            run_timeout: self.defaults.codex_run_timeout,
        })
    }
    // 실행 중 승인 요청은 기본 구현(거부)을 씁니다. 실시간 승인 연결은 MASTER·HOST 승인 라우팅에서 합니다.
}

pub struct BoardAgyLauncher {
    pub board: Arc<LaunchBoard>,
    pub defaults: LaunchDefaults,
}

impl AgyLaunchResolver for BoardAgyLauncher {
    fn resolve(&self, task: &TaskSpec, context: &RunContext) -> Result<AgyLaunch, AdapterError> {
        let plan = self
            .board
            .plan(telos_adapters::agy::PROVIDER_ID, task, context)?;
        Ok(AgyLaunch {
            cwd: plan.cwd.clone(),
            prompt: plan.prompt,
            model: plan.model,
            effort: self.defaults.agy_effort.clone(),
            // 읽기 전용·마스터 Run은 CLI 기본(검토 요청)으로 두어 Headless에서 쓰기 도구가 거부되게 합니다 (§7.4).
            mode: if plan.read_only || plan.master {
                None
            } else {
                self.defaults.agy_mode.clone()
            },
            // Antigravity는 cwd만으로 작업 영역을 정하지 않으므로 승인된 폴더를 명시합니다 (§7.2).
            add_dirs: vec![plan.cwd],
            disable_slash_commands: true,
            extra_args: vec![],
        })
    }
}

/// 시작 때 감지한 Provider 사실입니다. 문맥 Snapshot의 환경 항목에 씁니다 (CTX-01).
#[derive(Debug, Default)]
pub struct AdapterCatalog {
    facts: HashMap<(String, String), ProviderFacts>,
    /// Task MCP `get_agent_status`가 돌려주는 감지 결과 (§9.2)
    agents: Vec<AgentStatus>,
}

impl AdapterCatalog {
    /// Adapter의 `detect` 결과와 CLI 탐지 결과로 만듭니다. 감지에 실패한 Provider는 넣지 않습니다.
    pub async fn detect(
        host_id: &str,
        adapters: &[Arc<dyn AgentAdapter>],
        discoveries: &[CliDiscovery],
    ) -> Self {
        let mut facts = HashMap::new();
        let mut agents = Vec::new();
        for adapter in adapters {
            let Ok(capabilities) = adapter.detect(host_id).await else {
                continue;
            };
            let state = |key: &str| {
                capabilities
                    .get(key)
                    .map_or(CapabilityState::Unverified, |c| c.state)
            };
            let cli = discoveries
                .iter()
                .find(|d| d.provider_id == adapter.id())
                .and_then(CliDiscovery::found);
            let mut tools: Vec<String> = capabilities
                .iter()
                .filter(|(_, c)| c.state == CapabilityState::Supported)
                .map(|(k, _)| k.clone())
                .collect();
            tools.sort();
            agents.push(AgentStatus {
                provider: adapter.id().to_owned(),
                host_id: host_id.to_owned(),
                cli_version: cli.map(|c| c.cli_version.clone()).unwrap_or_default(),
                capabilities: capabilities.clone(),
            });
            facts.insert(
                (adapter.id().to_owned(), host_id.to_owned()),
                ProviderFacts {
                    executable_path: cli.map(|c| c.executable_path.clone()).unwrap_or_default(),
                    cli_version: cli.map(|c| c.cli_version.clone()).unwrap_or_default(),
                    tools,
                    native_resume: state(capability_keys::NATIVE_RESUME),
                    native_fork: state(capability_keys::NATIVE_FORK),
                },
            );
        }
        Self { facts, agents }
    }

    pub fn agents(&self) -> Vec<AgentStatus> {
        self.agents.clone()
    }

    pub fn insert(&mut self, provider: &str, host_id: &str, facts: ProviderFacts) {
        self.facts
            .insert((provider.to_owned(), host_id.to_owned()), facts);
    }
}

impl ProviderCatalog for AdapterCatalog {
    fn facts(&self, provider: &str, host_id: &str) -> Option<ProviderFacts> {
        self.facts
            .get(&(provider.to_owned(), host_id.to_owned()))
            .cloned()
    }
}

#[cfg(test)]
mod listing_tests {
    use super::LaunchDefaults;
    use telos_schema::{ConfigLayer, ResolvedSetting};

    fn setting(key: &str, value: &str) -> ResolvedSetting {
        ResolvedSetting {
            key: key.into(),
            value: serde_json::json!(value),
            layer: ConfigLayer::UserHost,
            source_path: None,
        }
    }

    #[test]
    fn provider_listing_settings_choose_hidden_providers() {
        let d = LaunchDefaults::default()
            .with_listings(&[
                setting("providers.agy.vscodeListing", "hidden"),
                setting("providers.codex.vscodeListing", "listed"),
                setting("providers.agy.models", "ignored"),
            ])
            .unwrap();
        assert!(d.hidden("agy") && !d.hidden("codex") && !d.hidden("claude"));
        assert!(
            LaunchDefaults::default()
                .with_listings(&[setting("providers.agy.vscodeListing", "secret")])
                .is_err()
        );
    }
}
