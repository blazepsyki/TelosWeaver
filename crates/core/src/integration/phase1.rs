//! Phase 1 Core 구성 (PH1-INTEGRATION). Daemon과 H1 시험이 같은 구성을 씁니다.
//!
//! 저장소(`core.db`) → Artifact 저장소 → Workspace → 설정 → 문맥 → 정책 → 실행 감독(HOST) → Scheduler 순서로 만들고,
//! HOST에 Scheduler를 연결합니다. 시작 대조(`recover`)는 호출자가 Adapter를 확인한 뒤 부릅니다(§14.2).
use std::{path::PathBuf, sync::Arc, time::Duration};

use telos_adapters::{
    AgentAdapter, AgyAdapter, ClaudeCodeAdapter, CodexAdapter,
    agy::{AgyConfig, AgyVsCodeListing},
    claude::{ClaudeCodeConfig, VsCodeListing},
    codex::{CodexConfig, CodexVscodeListing},
    runtime::ProcessRuntime,
};
use telos_schema::CliDiscovery;

use crate::{
    artifact::{ArtifactStore, FsArtifactOptions, FsArtifactStore, artifacts_dir},
    config::{ConfigService, FileConfigService},
    context::{ContextBuilder, LocalContextBuilder, LocalContextConfig},
    execution::{
        AdapterCatalog, BoardAgyLauncher, BoardClaudeLauncher, BoardCodexLauncher, HostConfig,
        HostDeps, HostExecutor, LaunchBoard, LaunchDefaults,
    },
    master::SourceMerges,
    mcp::{AgentDirectory, CoreTaskMcp, CoreTaskMcpConfig},
    persistence::{SqliteStore, Store, core_db_path},
    policy::ConfigPolicy,
    scheduler::{
        RecoveryReport, RunExecutor, Scheduler, SchedulerDeps, SchedulerPolicy, TaskScheduler,
    },
    validation::{
        ApprovalService, ApprovalServiceConfig, LocalValidator, LocalValidatorConfig,
        LocalValidatorDeps, StoreApprovalService,
    },
    workspace::{LocalWorkspaceConfig, LocalWorkspaceManager, WorkspaceManager},
};

const CANCEL_GRACE: Duration = Duration::from_secs(5);
const CODEX_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub struct Phase1Options {
    pub host_id: String,
    pub project_root: PathBuf,
    /// 프로젝트 상태 디렉터리(`<project>/.telos-weaver` 등). DB·Artifact·Workspace를 둡니다.
    pub state_dir: PathBuf,
    /// 사용자/Host 설정 파일(`config::user_config_path`)
    pub user_config: PathBuf,
    /// 설치 항목 기록 파일
    pub install_registry: PathBuf,
    pub adapters: Vec<Arc<dyn AgentAdapter>>,
    pub discoveries: Vec<CliDiscovery>,
    /// Adapter를 만들 때 Launcher에 준 것과 같은 계획 표
    pub board: Arc<LaunchBoard>,
    /// 시험용: 설정 서비스를 바꿉니다.
    pub settings: Option<Arc<dyn ConfigService>>,
    /// Task MCP 자격 발급 설정. 없으면 Run에 Task MCP를 주입하지 않습니다 (§9.2).
    pub task_mcp: Option<CoreTaskMcpConfig>,
    /// Provider 승인 요청의 응답 기한. 없으면 [`DEFAULT_APPROVAL_TIMEOUT`](crate::execution::DEFAULT_APPROVAL_TIMEOUT)입니다 (OD-35).
    pub approval_timeout: Option<std::time::Duration>,
}

pub struct Phase1Core {
    pub store: Arc<SqliteStore>,
    pub artifacts: Arc<FsArtifactStore>,
    pub workspace: Arc<LocalWorkspaceManager>,
    pub settings: Arc<dyn ConfigService>,
    pub context: Arc<LocalContextBuilder>,
    pub policy: Arc<ConfigPolicy>,
    pub host: HostExecutor,
    pub scheduler: Arc<TaskScheduler>,
    pub board: Arc<LaunchBoard>,
    pub catalog: Arc<AdapterCatalog>,
    pub task_mcp: Option<Arc<CoreTaskMcp>>,
    /// 승인 요청·결정·소비 (§11.2)
    pub approvals: Arc<StoreApprovalService>,
    /// 완료된 Task 결과의 원본 Branch 반영 (§10, GIT-05)
    pub merges: Arc<SourceMerges>,
    /// 검증 Job 실행 (§11.1). `human` 검증은 `approvals`로 사용자 승인을 요청합니다.
    pub validator: Arc<LocalValidator>,
}

impl Phase1Core {
    pub async fn open(options: Phase1Options) -> Result<Self, String> {
        let store = Arc::new(
            SqliteStore::open(&core_db_path(&options.state_dir))
                .map_err(|e| format!("core database could not be opened: {e:?}"))?,
        );
        let artifacts = Arc::new(
            FsArtifactStore::open(
                artifacts_dir(&options.state_dir),
                store.clone() as Arc<dyn Store>,
                FsArtifactOptions::default(),
            )
            .map_err(|e| format!("artifact store could not be opened: {e:?}"))?,
        );
        let workspace = Arc::new(LocalWorkspaceManager::new(
            LocalWorkspaceConfig::new(
                options.host_id.clone(),
                options.project_root.clone(),
                options.state_dir.clone(),
            ),
            store.clone(),
            artifacts.clone(),
        ));
        let settings: Arc<dyn ConfigService> = options.settings.unwrap_or_else(|| {
            Arc::new(FileConfigService::new(
                options.user_config.clone(),
                options.install_registry.clone(),
            ))
        });
        let catalog = Arc::new(
            AdapterCatalog::detect(&options.host_id, &options.adapters, &options.discoveries).await,
        );
        let context = Arc::new(LocalContextBuilder::new(
            LocalContextConfig::new(options.project_root.clone()),
            store.clone(),
            artifacts.clone(),
            settings.clone(),
            catalog.clone(),
        ));
        let policy = Arc::new(ConfigPolicy::new(
            settings.clone(),
            store.clone(),
            options.project_root.clone(),
            options.host_id.clone(),
        ));
        let task_mcp = options.task_mcp.map(|config| {
            Arc::new(CoreTaskMcp::new(
                config,
                store.clone() as Arc<dyn Store>,
                artifacts.clone() as Arc<dyn ArtifactStore>,
                catalog.clone() as Arc<dyn AgentDirectory>,
            ))
        });
        let host = HostExecutor::new(HostDeps {
            store: store.clone(),
            artifacts: artifacts.clone(),
            workspace: workspace.clone(),
            context: context.clone() as Arc<dyn ContextBuilder>,
            settings: settings.clone(),
            adapters: options.adapters,
            board: options.board.clone(),
            config: HostConfig {
                project_root: options.project_root.clone(),
                scratch_dir: options.state_dir.join("scratch"),
                approval_timeout: options
                    .approval_timeout
                    .unwrap_or(crate::execution::DEFAULT_APPROVAL_TIMEOUT),
            },
        });
        let scheduler = Arc::new(TaskScheduler::new(SchedulerDeps {
            store: store.clone(),
            executor: Arc::new(host.clone()) as Arc<dyn RunExecutor>,
            context: context.clone(),
            workspace: workspace.clone() as Arc<dyn WorkspaceManager>,
            policy: policy.clone() as Arc<dyn SchedulerPolicy>,
            task_mcp: task_mcp
                .clone()
                .map(|m| m as Arc<dyn crate::mcp::TaskMcpService>),
            clock: None,
        }));
        host.attach(&(scheduler.clone() as Arc<dyn Scheduler>));
        if let Some(mcp) = &task_mcp {
            mcp.attach(&(scheduler.clone() as Arc<dyn Scheduler>));
            host.attach_secrets(mcp.clone() as Arc<dyn crate::execution::SecretSource>);
        }
        let approvals = Arc::new(StoreApprovalService::new(
            ApprovalServiceConfig::new(options.project_root.clone()),
            store.clone() as Arc<dyn Store>,
            settings.clone(),
            None,
        ));
        host.attach_approvals(approvals.clone());
        let merges = Arc::new(SourceMerges::new(
            store.clone() as Arc<dyn Store>,
            workspace.clone(),
            approvals.clone() as Arc<dyn ApprovalService>,
        ));
        let validator = Arc::new(LocalValidator::new(LocalValidatorDeps {
            config: LocalValidatorConfig::new(
                options.project_root.clone(),
                options.state_dir.clone(),
            ),
            store: store.clone() as Arc<dyn Store>,
            artifacts: artifacts.clone() as Arc<dyn ArtifactStore>,
            settings: settings.clone(),
            scheduler: scheduler.clone() as Arc<dyn Scheduler>,
            runtime: None,
            approvals: Some(approvals.clone() as Arc<dyn ApprovalService>),
            clock: None,
        }));
        Ok(Self {
            store,
            artifacts,
            workspace,
            settings,
            context,
            policy,
            host,
            scheduler,
            board: options.board,
            catalog,
            task_mcp,
            approvals,
            merges,
            validator,
        })
    }

    /// 시작 대조: 미완 의도·Run·잠금을 확인합니다. 결과를 확정할 수 없는 Run은 다시 실행하지 않고 보류합니다.
    pub async fn recover(&self) -> Result<RecoveryReport, String> {
        // 대기 중이던 Provider 승인 요청은 메모리와 함께 사라졌으므로 기록을 철회합니다 (§4.3, SB-27).
        let plans = self
            .store
            .plans()
            .map_err(|e| format!("recovery failed: {e:?}"))?;
        for plan in &plans {
            let approvals = self
                .store
                .plan_approvals(&plan.value.id)
                .map_err(|e| format!("recovery failed: {e:?}"))?;
            for approval in approvals {
                if approval.kind == telos_schema::ApprovalKind::Action
                    && approval.run_id.is_some()
                    && matches!(
                        approval.state,
                        telos_schema::ApprovalState::Pending | telos_schema::ApprovalState::Granted
                    )
                {
                    self.approvals
                        .revoke(&approval.approval_id, "the core restarted")
                        .await
                        .map_err(|e| format!("recovery failed: {e:?}"))?;
                }
            }
        }
        let report = self
            .scheduler
            .recover()
            .await
            .map_err(|e| format!("recovery failed: {e:?}"))?;
        // 허용했지만 끝내지 못한 원본 반영을 이어서 처리합니다. 실패해도 시작은 막지 않습니다. 다음 진행 때 다시 봅니다.
        for plan in &plans {
            let _ = self.merges.advance(&plan.value.id, false).await;
        }
        Ok(report)
    }

    pub fn artifact_store(&self) -> Arc<dyn ArtifactStore> {
        self.artifacts.clone()
    }

    /// 마스터 제어(`PlanController`)에 넘길 구성 요소입니다.
    pub fn plan_deps(&self) -> crate::master::PlanDeps {
        crate::master::PlanDeps {
            store: self.store.clone() as Arc<dyn Store>,
            scheduler: self.scheduler.clone() as Arc<dyn Scheduler>,
            host: self.host.clone(),
            policy: self.policy.clone(),
            validator: Some(self.validator.clone() as Arc<dyn crate::validation::Validator>),
            artifacts: Some(self.artifacts.clone() as Arc<dyn crate::artifact::ArtifactStore>),
            merges: Some(self.merges.clone()),
        }
    }
}

/// 탐지한 CLI로 Phase 1 Launcher를 쓰는 Adapter를 만듭니다. 찾지 못한 Provider는 건너뜁니다.
/// Antigravity는 확장 목록 표시용 데이터 폴더 옵션을 실행 전에 확인하고, 거부되면 Run을 지원하지 않음으로 둡니다 (§7.5).
/// 돌려주는 두 번째 값은 운영자에게 보일 안내입니다.
pub async fn phase1_adapters(
    host_id: &str,
    board: &Arc<LaunchBoard>,
    defaults: &LaunchDefaults,
    discoveries: &[CliDiscovery],
    runtime: Arc<dyn ProcessRuntime>,
) -> (Vec<Arc<dyn AgentAdapter>>, Vec<String>) {
    let mut notes = Vec::new();
    let found = |provider: &str| {
        discoveries
            .iter()
            .find(|d| d.provider_id == provider)
            .and_then(CliDiscovery::found)
    };
    let mut adapters: Vec<Arc<dyn AgentAdapter>> = Vec::new();
    if let Some(cli) = found(telos_adapters::claude::PROVIDER_ID) {
        adapters.push(Arc::new(
            ClaudeCodeAdapter::new(ClaudeCodeConfig {
                executable: PathBuf::from(&cli.executable_path),
                cli_version: cli.cli_version.clone(),
                host_id: host_id.to_owned(),
                runtime: runtime.clone(),
                launcher: Arc::new(BoardClaudeLauncher {
                    board: board.clone(),
                    defaults: defaults.clone(),
                }),
                cancel_grace: CANCEL_GRACE,
            })
            .with_vscode_listing(if defaults.hidden(telos_adapters::claude::PROVIDER_ID) {
                VsCodeListing::Hidden
            } else {
                VsCodeListing::Listed
            })
            .with_approvals(if defaults.claude_live_approval {
                telos_adapters::claude::ClaudeApprovals::Prompt
            } else {
                telos_adapters::claude::ClaudeApprovals::PolicyOnly
            }),
        ));
    }
    if let Some(cli) = found(telos_adapters::codex::PROVIDER_ID) {
        adapters.push(Arc::new(CodexAdapter::with_vscode_listing(
            CodexConfig {
                executable: PathBuf::from(&cli.executable_path),
                cli_version: cli.cli_version.clone(),
                host_id: host_id.to_owned(),
                runtime: runtime.clone(),
                launcher: Arc::new(BoardCodexLauncher {
                    board: board.clone(),
                    defaults: defaults.clone(),
                }),
                request_timeout: CODEX_REQUEST_TIMEOUT,
                cancel_grace: CANCEL_GRACE,
            },
            if defaults.hidden(telos_adapters::codex::PROVIDER_ID) {
                CodexVscodeListing::Hidden
            } else {
                CodexVscodeListing::Listed
            },
        )));
    }
    if let Some(cli) = found(telos_adapters::agy::PROVIDER_ID) {
        let listing = if defaults.hidden(telos_adapters::agy::PROVIDER_ID) {
            AgyVsCodeListing::Hidden
        } else {
            AgyVsCodeListing::Listed
        };
        let executable = PathBuf::from(&cli.executable_path);
        let checked = AgyAdapter::verify_extension_data_dir(
            runtime.as_ref(),
            &executable,
            &std::env::temp_dir(),
        )
        .await;
        if let Err(error) = &checked {
            notes.push(format!(
                "agy: --app_data_dir is not accepted; runs are unsupported ({error})"
            ));
        }
        adapters.push(Arc::new(AgyAdapter::new(AgyConfig {
            executable,
            cli_version: cli.cli_version.clone(),
            host_id: host_id.to_owned(),
            runtime,
            launcher: Arc::new(BoardAgyLauncher {
                board: board.clone(),
                defaults: defaults.clone(),
            }),
            cancel_grace: CANCEL_GRACE,
            data_dir_mode: listing.data_dir_mode(),
            data_dir_option_supported: checked.is_ok(),
        })));
    }
    (adapters, notes)
}
