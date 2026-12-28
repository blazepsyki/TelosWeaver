//! Phase 1 Core Daemon 구성 (PH1-HOST, Spec §14.1·§17, H0 D1·D7·D13). `telos-weaver serve`가 `--policy` 없이
//! 시작하면 이 구성을 씁니다.
//!
//! - 상태(DB·Artifact·Worktree·API 토큰·Task MCP 자격)는 프로젝트별 사용자 상태 디렉터리에 둡니다(H0 D1).
//! - 설정은 사용자/Host 설정(`APPDATA` 또는 `XDG_CONFIG_HOME`의 `telos-weaver/config.toml`)과 프로젝트 설정을 합칩니다(H0 D7).
//! - 확장에 딸린 세 Provider CLI를 찾아 Adapter를 만들고, 시작 대조 뒤 Local API `1.0`을 엽니다.
//! - Worker Task 틀은 설정의 마스터 Provider와 그 첫 모델을 쓰고, Git 저장소면 Task별 Git Worktree에서 씁니다(OD-33).
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use telos_adapters::runtime::{NativeRuntime, ProcessRuntime};
use telos_schema::{
    AgentSelection, ArtifactKind, CliDiscovery, OutputContract, TaskSpec, TaskType, WorkspaceMode,
    WorkspaceRequest,
    api::{normalize_project_root, project_key},
};

use super::{Phase1Core, Phase1Options, RnLaunch, RnService, discover, phase1_adapters};
use crate::{
    api::{ApiServer, ApiServerConfig, PHASE1_API_PROTOCOL_VERSION, Phase1Api},
    config::{ConfigService, user_config_path},
    execution::{LaunchBoard, LaunchDefaults},
    master::PlanSettings,
    mcp::CoreTaskMcpConfig,
};

pub struct DaemonOptions {
    pub project_root: PathBuf,
    pub project_id: String,
    pub host_id: String,
    /// 사용자 상태 기준 디렉터리. 없으면 `LOCALAPPDATA`/`XDG_STATE_HOME`
    pub state_base: Option<PathBuf>,
    /// 사용자 설정 기준 디렉터리. 없으면 `APPDATA`/`XDG_CONFIG_HOME`
    pub config_home: Option<PathBuf>,
    /// Task MCP 하위 명령으로 띄울 실행 파일. 없으면 현재 실행 파일
    pub command: Option<String>,
}

pub struct Phase1Daemon {
    pub api: Arc<Phase1Api>,
    pub server: ApiServer,
    pub discoveries: Vec<CliDiscovery>,
    pub notes: Vec<String>,
    pub state_dir: PathBuf,
    pub rn: Arc<RnService>,
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn default_state_base() -> Result<PathBuf, String> {
    if cfg!(windows) {
        env_dir("LOCALAPPDATA").map(|p| p.join("telos-weaver"))
    } else {
        env_dir("XDG_STATE_HOME")
            .map(|p| p.join("telos-weaver"))
            .or_else(|| env_dir("HOME").map(|p| p.join(".local/state/telos-weaver")))
    }
    .ok_or_else(|| "user state directory is unavailable".into())
}

fn default_config_home() -> Result<PathBuf, String> {
    if cfg!(windows) {
        env_dir("APPDATA")
    } else {
        env_dir("XDG_CONFIG_HOME").or_else(|| env_dir("HOME").map(|p| p.join(".config")))
    }
    .ok_or_else(|| "user config directory is unavailable".into())
}

fn setting(settings: &dyn ConfigService, root: &Path, key: &str) -> Option<serde_json::Value> {
    let (config, _) = settings.resolve(root).ok()?;
    config
        .settings
        .into_iter()
        .find(|s| s.key == key)
        .map(|s| s.value)
}

/// 설정에서 마스터와 Worker 틀을 만듭니다 (§4.1, OD-33).
pub fn plan_settings(
    settings: &dyn ConfigService,
    project_root: &Path,
    project_id: &str,
    host_id: &str,
) -> PlanSettings {
    let text = |key: &str| {
        setting(settings, project_root, key).and_then(|v| v.as_str().map(str::to_owned))
    };
    let provider = text("master.provider").unwrap_or_else(|| "claude".into());
    let master_model = text("master.model");
    let worker_model = setting(
        settings,
        project_root,
        &format!("providers.{provider}.models"),
    )
    .and_then(|v| v.as_array()?.first()?.as_str().map(str::to_owned))
    .or_else(|| master_model.clone());
    let git = project_root.join(".git").exists();
    let worker_template = TaskSpec {
        id: "template".into(),
        revision: 1,
        project_id: project_id.to_owned(),
        plan_id: "template".into(),
        parent_task_id: None,
        r#type: TaskType::General,
        objective: String::new(),
        constraints: vec![],
        dependencies: vec![],
        agent: AgentSelection {
            provider: provider.clone(),
            model: worker_model,
            role: "worker".into(),
        },
        workspace: WorkspaceRequest {
            mode: if git {
                WorkspaceMode::GitWorktree
            } else {
                WorkspaceMode::None
            },
            workspace_id: None,
            host_id: host_id.to_owned(),
            read_only: !git,
        },
        inputs: vec![],
        outputs: vec![OutputContract {
            id: "out-answer".into(),
            name: "answer".into(),
            kind: ArtifactKind::Text,
            content_type: Some("text/markdown".into()),
            relative_path: None,
            schema_id: None,
            required: true,
            min_count: 1,
            max_count: 1,
        }],
        validation: vec![],
        permission_profile_id: if git { "workspace-write" } else { "read-only" }.into(),
        budget_profile_id: crate::policy::DEFAULT_BUDGET_PROFILE.into(),
        completion_policy_id: "default".into(),
    };
    PlanSettings {
        project_id: project_id.to_owned(),
        host_id: host_id.to_owned(),
        master: AgentSelection {
            provider,
            model: master_model,
            role: "master".into(),
        },
        master_budget_profile_id: crate::policy::DEFAULT_BUDGET_PROFILE.into(),
        master_permission_profile_id: "read-only".into(),
        worker_template,
        turn_timeout: Duration::from_secs(1800),
    }
}

impl Phase1Daemon {
    pub async fn start(options: DaemonOptions) -> Result<Self, String> {
        let root = options
            .project_root
            .canonicalize()
            .map_err(|e| format!("project root is unavailable: {e}"))?;
        let canonical = root.to_str().ok_or("project path is not UTF-8")?;
        let key = project_key(&normalize_project_root(canonical, cfg!(windows)));
        let state_base = match options.state_base {
            Some(base) => base,
            None => default_state_base()?,
        };
        let state_dir = state_base.join(&key);
        let config_home = match options.config_home {
            Some(home) => home,
            None => default_config_home()?,
        };
        let command = match options.command {
            Some(command) => command,
            None => std::env::current_exe()
                .map_err(|e| format!("current executable is unknown: {e}"))?
                .to_string_lossy()
                .into_owned(),
        };

        let runtime: Arc<dyn ProcessRuntime> = Arc::new(NativeRuntime);
        // Discovery hashes each CLI binary and probes its version; run the three providers concurrently.
        let mut probes = Vec::new();
        for (provider, rule) in [
            (
                telos_adapters::claude::PROVIDER_ID,
                telos_adapters::claude::cli_rule as fn(&str) -> _,
            ),
            (
                telos_adapters::codex::PROVIDER_ID,
                telos_adapters::codex::cli_rule,
            ),
            (
                telos_adapters::agy::PROVIDER_ID,
                telos_adapters::agy::cli_rule,
            ),
        ] {
            let runtime = runtime.clone();
            let host_id = options.host_id.clone();
            probes.push(tokio::spawn(async move {
                discover(runtime, &host_id, provider, rule, None).await
            }));
        }
        let mut discoveries = Vec::new();
        for probe in probes {
            discoveries.push(
                probe
                    .await
                    .map_err(|e| format!("CLI discovery failed: {e}"))?,
            );
        }
        let board = Arc::new(LaunchBoard::default());
        // VS Code 목록 표시는 Adapter를 만들 때 정해지므로 Core를 열기 전에 설정을 읽습니다 (§7.6).
        let listing_settings = crate::config::FileConfigService::new(
            user_config_path(&config_home),
            config_home.join("telos-weaver").join("installed.json"),
        )
        .resolve(&root)
        .map(|(config, _)| config.settings)
        .map_err(|e| format!("settings are invalid: {e:?}"))?;
        let defaults = LaunchDefaults::default().with_listings(&listing_settings)?;
        let (adapters, notes) = phase1_adapters(
            &options.host_id,
            &board,
            &defaults,
            &discoveries,
            runtime.clone(),
        )
        .await;
        let core = Phase1Core::open(Phase1Options {
            host_id: options.host_id.clone(),
            project_root: root.clone(),
            state_dir: state_dir.clone(),
            user_config: user_config_path(&config_home),
            install_registry: config_home.join("telos-weaver").join("installed.json"),
            adapters,
            discoveries: discoveries.clone(),
            board,
            settings: None,
            task_mcp: Some(CoreTaskMcpConfig {
                credential_dir: state_dir.join("task-mcp"),
                command,
            }),
            approval_timeout: None,
        })
        .await?;
        core.recover().await?;
        let settings = plan_settings(
            core.settings.as_ref(),
            &root,
            &options.project_id,
            &options.host_id,
        );
        let api = Arc::new(Phase1Api::new(
            Arc::new(core),
            options.project_id.clone(),
            settings,
        ));
        Phase1Api::watch_provider_approvals(&api);
        Phase1Api::start_auto_progress(&api)
            .map_err(|e| format!("automatic plan progress could not start: {}", e.message))?;
        // RN은 Host 설정 `rnExecutable`이 있을 때만 띄웁니다. 상태 폴더는 프로젝트별 상태 폴더 아래 `rn`입니다(§12.3·§12.5).
        // RN 장애는 실행 감독과 무관합니다(SAFE-12): Managed Run의 추적·취소·결과 보존은 그대로입니다.
        let rn_executable = api
            .core()
            .settings
            .resolve(&root)
            .ok()
            .and_then(|(config, _)| {
                config
                    .settings
                    .into_iter()
                    .find(|s| s.key == "rnExecutable")
                    .and_then(|s| s.value.as_str().map(PathBuf::from))
            });
        let rn = match rn_executable {
            Some(executable) => {
                let codex_bin = discoveries
                    .iter()
                    .find(|d| d.provider_id == telos_adapters::codex::PROVIDER_ID)
                    .and_then(CliDiscovery::found)
                    .map(|cli| PathBuf::from(&cli.executable_path));
                RnService::start(
                    RnLaunch {
                        executable,
                        home: state_dir.join("rn"),
                        host_id: options.host_id.clone(),
                        codex_bin,
                    },
                    runtime,
                )
                .await
            }
            None => RnService::not_configured(runtime),
        };
        api.attach_rn(rn.clone());
        let mut config = ApiServerConfig::new(root);
        config.state_base = Some(state_base);
        let server = ApiServer::start(config, api.clone())
            .await
            .map_err(|e| format!("Local API startup failed: {e}"))?;
        if let Some(mcp) = &api.core().task_mcp {
            mcp.set_endpoint(server.endpoint(), PHASE1_API_PROTOCOL_VERSION);
        }
        Ok(Self {
            api,
            server,
            discoveries,
            notes,
            state_dir,
            rn,
        })
    }

    /// 연결부터 닫아 새 요청을 받지 않은 뒤, 진행 중인 Run을 취소하고 종료를 기다립니다.
    /// 돌려주는 값은 시간 안에 종료를 확인하지 못한 Run입니다.
    pub async fn shutdown(self, timeout: Duration) -> Result<Vec<String>, String> {
        self.api.stop_auto_progress();
        let closed = self.server.shutdown().await;
        let unconfirmed = self.api.core().host.shutdown(timeout).await;
        self.rn.shutdown().await;
        closed.map_err(|e| format!("Local API shutdown failed: {e}"))?;
        Ok(unconfirmed)
    }
}
