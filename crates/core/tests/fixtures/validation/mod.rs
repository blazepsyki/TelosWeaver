//! PH1-VALIDATION 통합 시험용 공통 환경(Store·Artifact·Workspace·Config·Scheduler·Validator·ApprovalService)입니다.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use telos_adapters::runtime::{NativeRuntime, ProcessRuntime};
use telos_core::artifact::{
    ArtifactStore, FsArtifactOptions, FsArtifactStore, NewArtifact, artifacts_dir,
};
use telos_core::config::{ConfigService, FileConfigService, project_config_path, user_config_path};
use telos_core::context::{
    ContextBuilder, LocalContextBuilder, LocalContextConfig, ProviderCatalog, ProviderFacts,
};
use telos_core::persistence::{SqliteStore, StateWrite, Store, WriteBatch, core_db_path};
use telos_core::policy::ConfigPolicy;
use telos_core::scheduler::{
    Actor, ExecutorError, RunExecutor, RunReport, Scheduler, SchedulerDeps, SchedulerPolicy,
    TaskScheduler,
};
use telos_core::validation::{
    ApprovalServiceConfig, Clock, LocalValidator, LocalValidatorConfig, LocalValidatorDeps,
    StoreApprovalService,
};
use telos_core::workspace::{LocalWorkspaceConfig, LocalWorkspaceManager, WorkspaceManager};
use telos_schema::*;

pub const HOST: &str = "host-val";
pub const PLAN_ID: &str = "plan-val";
pub const PROJECT_ID: &str = "proj-val";
/// 2026-12-27T00:00:00Z
pub const BASE_EPOCH_SECS: u64 = 1_798_329_600;

static HELPER_BIN: OnceLock<PathBuf> = OnceLock::new();
static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// 교차 플랫폼 시험 도우미 바이너리(`helper.rs`)를 한 번 컴파일해 경로를 돌려줍니다.
pub fn helper_binary() -> PathBuf {
    HELPER_BIN
        .get_or_init(|| {
            let src = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join("validation")
                .join("helper.rs");
            let out_dir = std::env::temp_dir()
                .join("telos-validation-helper")
                .join(format!("pid-{}", std::process::id()));
            std::fs::create_dir_all(&out_dir).unwrap();
            let exe_name = if cfg!(windows) {
                "val_helper.exe"
            } else {
                "val_helper"
            };
            let out_path = out_dir.join(exe_name);
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let status = Command::new(rustc)
                .arg(&src)
                .arg("-o")
                .arg(&out_path)
                .output()
                .expect("failed to invoke rustc for validation helper");
            assert!(
                status.status.success(),
                "rustc failed: {}",
                String::from_utf8_lossy(&status.stderr)
            );
            out_path
        })
        .clone()
}

/// TOML 기본 문자열 안에 Windows 경로를 안전하게 넣기 위해 이스케이프합니다.
pub fn toml_escape_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "\\\\")
}

pub struct TempDir {
    pub root: PathBuf,
}

impl TempDir {
    pub fn new(name: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir()
            .join("telos-validation-tests")
            .join(format!("{name}-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

pub fn write_file(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

/// 제어 가능한 시험용 시계입니다.
#[derive(Clone)]
pub struct TestClock {
    secs: Arc<AtomicU64>,
}

impl TestClock {
    pub fn new(initial: u64) -> Self {
        Self {
            secs: Arc::new(AtomicU64::new(initial)),
        }
    }

    pub fn advance(&self, delta_secs: u64) {
        self.secs.fetch_add(delta_secs, Ordering::SeqCst);
    }

    pub fn now(&self) -> u64 {
        self.secs.load(Ordering::SeqCst)
    }

    pub fn as_clock(&self) -> Clock {
        let secs = self.secs.clone();
        Arc::new(move || secs.load(Ordering::SeqCst))
    }
}

struct StubCatalog;

impl ProviderCatalog for StubCatalog {
    fn facts(&self, _provider: &str, _host_id: &str) -> Option<ProviderFacts> {
        Some(ProviderFacts {
            executable_path: "/opt/stub".into(),
            cli_version: "1.0.0".into(),
            tools: vec![],
            native_resume: CapabilityState::Supported,
            native_fork: CapabilityState::Supported,
        })
    }
}

struct StubExecutor;

#[async_trait]
impl RunExecutor for StubExecutor {
    async fn start(
        &self,
        _task: &TaskSpec,
        context: &RunContext,
        _snapshot: &ContextSnapshot,
    ) -> Result<(RunStarted, Option<ProcessEvidence>), ExecutorError> {
        Ok((
            RunStarted {
                run_id: context.run_id.clone(),
                native_session_id: Some(format!("native-{}", context.run_id)),
                native_turn_id: Some("turn-1".into()),
            },
            None,
        ))
    }

    async fn cancel(&self, _run_id: &str) -> Result<bool, ExecutorError> {
        Ok(true)
    }

    async fn probe(&self, _evidence: &ProcessEvidence) -> Option<bool> {
        Some(false)
    }
}

pub struct ValidationEnv {
    pub dir: TempDir,
    pub project: PathBuf,
    pub state: PathBuf,
    pub user_config: PathBuf,
    pub project_config: PathBuf,
    pub clock: TestClock,
    pub db: Arc<SqliteStore>,
    pub artifacts: Arc<FsArtifactStore>,
    pub workspace: Arc<LocalWorkspaceManager>,
    pub settings: Arc<FileConfigService>,
    pub scheduler: Arc<TaskScheduler>,
    pub approvals: Arc<StoreApprovalService>,
    pub validator: LocalValidator,
}

impl ValidationEnv {
    pub fn plain(name: &str) -> Self {
        Self::build(name, false, None, None)
    }

    pub fn git_repo(name: &str) -> Self {
        Self::build(name, true, None, None)
    }

    pub fn with_runtime(name: &str, runtime: Arc<dyn ProcessRuntime>) -> Self {
        Self::build(name, false, Some(runtime), None)
    }

    pub fn with_max_line_bytes(name: &str, max_line_bytes: usize) -> Self {
        Self::build(name, false, None, Some(max_line_bytes))
    }

    fn build(
        name: &str,
        init_git: bool,
        runtime: Option<Arc<dyn ProcessRuntime>>,
        max_line_bytes: Option<usize>,
    ) -> Self {
        let dir = TempDir::new(name);
        let project = dir.root.join("project");
        let state = dir.root.join("state");
        let host_cfg_dir = dir.root.join("host-config");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&host_cfg_dir).unwrap();

        if init_git {
            git(&project, &["init", "-q", "-b", "master"]);
            git(&project, &["config", "user.name", "Tester"]);
            git(
                &project,
                &["config", "user.email", "tester@example.invalid"],
            );
            git(&project, &["config", "core.autocrlf", "false"]);
            write_file(&project.join("README.md"), "initial\n");
            git(&project, &["add", "-A"]);
            git(&project, &["commit", "-q", "-m", "initial"]);
        }

        let user_config = user_config_path(&host_cfg_dir);
        let project_config = project_config_path(&project);
        let clock = TestClock::new(BASE_EPOCH_SECS);
        let services = open_services(
            &project,
            &state,
            &user_config,
            &dir.root.join("installed.json"),
            &clock,
            runtime,
            max_line_bytes,
        );

        let plan = Plan {
            id: PLAN_ID.into(),
            project_id: PROJECT_ID.into(),
            goal: "validation test plan".into(),
            constraints: vec![],
            revision: 1,
            controller_epoch: 1,
            status: PlanStatus::Active,
            master_task_id: "task-master".into(),
            created_at: "2026-12-27T00:00:00Z".into(),
            updated_at: "2026-12-27T00:00:00Z".into(),
        };
        services
            .db
            .apply(WriteBatch::new(vec![StateWrite::Plan {
                plan,
                expected_version: None,
            }]))
            .unwrap();

        Self {
            dir,
            project,
            state,
            user_config,
            project_config,
            clock,
            db: services.db,
            artifacts: services.artifacts,
            workspace: services.workspace,
            settings: services.settings,
            scheduler: services.scheduler,
            approvals: services.approvals,
            validator: services.validator,
        }
    }

    /// Store와 모든 서비스를 닫았다가 같은 `core.db`로 다시 엽니다(Core 재시작 재현).
    pub fn reopen(self) -> Self {
        let ValidationEnv {
            dir,
            project,
            state,
            user_config,
            project_config,
            clock,
            db,
            artifacts,
            workspace,
            settings,
            scheduler,
            approvals,
            validator,
        } = self;
        drop(validator);
        drop(approvals);
        drop(scheduler);
        drop(settings);
        drop(workspace);
        drop(artifacts);
        drop(db);

        let services = open_services(
            &project,
            &state,
            &user_config,
            &dir.root.join("installed.json"),
            &clock,
            None,
            None,
        );
        Self {
            dir,
            project,
            state,
            user_config,
            project_config,
            clock,
            db: services.db,
            artifacts: services.artifacts,
            workspace: services.workspace,
            settings: services.settings,
            scheduler: services.scheduler,
            approvals: services.approvals,
            validator: services.validator,
        }
    }

    pub fn write_user_config(&self, toml_text: &str) {
        write_file(&self.user_config, toml_text);
    }

    pub fn write_project_config(&self, toml_text: &str) {
        write_file(&self.project_config, toml_text);
    }

    /// 시험용 기본 사용자 설정(허용 명령 목록과 권한)을 씁니다.
    pub fn write_default_user_config(&self, extra_commands: &str, allowed_commands: &[&str]) {
        let helper = toml_escape_path(&helper_binary());
        let cmds_toml: Vec<String> = allowed_commands
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect();
        let text = format!(
            r#"
[permissions]
providers = ["claude", "codex"]
hostIds = ["{HOST}"]
workspaceModes = ["none", "directory", "git-worktree"]
writableWorkspaceIds = ["ws-t1", "ws-t2", "ws-git"]
commands = [{cmds}]
network = false
masterApprovableActions = ["git-merge"]

[commands.pass-cmd]
program = "{helper}"
args = ["--pass", "all good"]
allowedExtraArgs = ["--extra-ok"]
timeoutSecs = 30

[commands.fail-cmd]
program = "{helper}"
args = ["--fail", "2", "assertion broke"]
allowedExtraArgs = []
timeoutSecs = 30

[commands.sleep-cmd]
program = "{helper}"
args = ["--sleep", "15000"]
allowedExtraArgs = []
timeoutSecs = 1

[commands.long-sleep]
program = "{helper}"
args = ["--sleep", "30000"]
allowedExtraArgs = []
timeoutSecs = 60

[commands.long-line]
program = "{helper}"
args = ["--long-line", "1024"]
allowedExtraArgs = []
timeoutSecs = 30

[commands.echo-args]
program = "{helper}"
args = ["--echo-args"]
allowedExtraArgs = ["--flag-a", "--flag-b"]
timeoutSecs = 30

[commands.check-v1]
program = "{helper}"
args = ["--check-file", "result.txt", "v1-good"]
allowedExtraArgs = []
timeoutSecs = 30

[commands.git-ver]
program = "git"
args = ["--version"]
allowedExtraArgs = []
timeoutSecs = 30

[commands.missing-bin]
program = "/nonexistent/telos-validation-missing-binary-xyz"
args = []
allowedExtraArgs = []
timeoutSecs = 10

{extra_commands}
"#,
            cmds = cmds_toml.join(", "),
        );
        self.write_user_config(&text);
    }

    /// Task를 Scheduler에 등록하고 한 번 실행 완료(`Executed`) 상태까지 보냅니다.
    pub async fn register_and_execute(&self, spec: TaskSpec) -> (TaskRecord, String) {
        let task_id = spec.id.clone();
        self.scheduler
            .register_tasks(Actor::User, vec![spec], &format!("reg-{task_id}"))
            .await
            .unwrap();
        let admission = self
            .scheduler
            .request_run(
                Actor::User,
                &task_id,
                SessionRequest {
                    mode: SessionMode::Fresh,
                    source_session_id: None,
                    source_turn_id: None,
                    capsule_version_id: None,
                },
                &format!("run-{task_id}"),
            )
            .await
            .unwrap();
        let telos_core::scheduler::RunAdmission::Started { run_id } = admission else {
            panic!("expected Started admission");
        };
        self.scheduler
            .on_run_finished(RunReport {
                run_id: run_id.clone(),
                status: RunStatus::Succeeded,
                failure: None,
                message: None,
                native_session_id: Some(format!("native-{run_id}")),
                native_turn_ids: vec!["turn-1".into()],
            })
            .await
            .unwrap();
        let task = self.db.task(&task_id).unwrap().unwrap();
        assert_eq!(task.status, TaskStatus::Executed);
        (task, run_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put_artifact(
        &self,
        task_id: &str,
        task_revision: u32,
        run_id: &str,
        output_name: &str,
        kind: ArtifactKind,
        content_type: &str,
        source_revision: Option<String>,
        bytes: &[u8],
    ) -> ArtifactVersionRef {
        let ver = self
            .artifacts
            .put_bytes(
                NewArtifact {
                    artifact_id: None,
                    task_id: task_id.into(),
                    task_revision,
                    run_id: run_id.into(),
                    output_name: output_name.into(),
                    kind,
                    content_type: content_type.into(),
                    source_revision,
                },
                bytes,
            )
            .unwrap();
        ArtifactVersionRef {
            artifact_id: ver.artifact_id,
            version_id: ver.version_id,
        }
    }
}

struct OpenedServices {
    db: Arc<SqliteStore>,
    artifacts: Arc<FsArtifactStore>,
    workspace: Arc<LocalWorkspaceManager>,
    settings: Arc<FileConfigService>,
    scheduler: Arc<TaskScheduler>,
    approvals: Arc<StoreApprovalService>,
    validator: LocalValidator,
}

fn open_services(
    project: &Path,
    state: &Path,
    user_config: &Path,
    install_registry: &Path,
    clock: &TestClock,
    runtime: Option<Arc<dyn ProcessRuntime>>,
    max_line_bytes: Option<usize>,
) -> OpenedServices {
    let db = Arc::new(SqliteStore::open(&core_db_path(state)).unwrap());
    let artifacts = Arc::new(
        FsArtifactStore::open(
            artifacts_dir(state),
            db.clone() as Arc<dyn Store>,
            FsArtifactOptions::default(),
        )
        .unwrap(),
    );
    let workspace = Arc::new(LocalWorkspaceManager::new(
        LocalWorkspaceConfig::new(HOST, project, state),
        db.clone(),
        artifacts.clone(),
    ));
    let settings = Arc::new(FileConfigService::new(
        user_config.to_path_buf(),
        install_registry.to_path_buf(),
    ));
    let context = Arc::new(LocalContextBuilder::new(
        LocalContextConfig::new(project),
        db.clone(),
        artifacts.clone(),
        settings.clone() as Arc<dyn ConfigService>,
        Arc::new(StubCatalog),
    ));
    let policy = Arc::new(ConfigPolicy::new(
        settings.clone() as Arc<dyn ConfigService>,
        db.clone(),
        project.to_path_buf(),
        HOST.into(),
    ));
    let scheduler = Arc::new(TaskScheduler::new(SchedulerDeps {
        store: db.clone(),
        executor: Arc::new(StubExecutor),
        context: context as Arc<dyn ContextBuilder>,
        workspace: workspace.clone() as Arc<dyn WorkspaceManager>,
        policy: policy as Arc<dyn SchedulerPolicy>,
        task_mcp: None,
        clock: Some(clock.as_clock()),
    }));
    let approvals = Arc::new(StoreApprovalService::new(
        ApprovalServiceConfig::new(project),
        db.clone(),
        settings.clone() as Arc<dyn ConfigService>,
        Some(clock.as_clock()),
    ));
    let mut val_config = LocalValidatorConfig::new(project, state);
    if let Some(limit) = max_line_bytes {
        val_config.max_line_bytes = limit;
    }
    let validator = LocalValidator::new(LocalValidatorDeps {
        config: val_config,
        store: db.clone(),
        artifacts: artifacts.clone(),
        settings: settings.clone() as Arc<dyn ConfigService>,
        scheduler: scheduler.clone() as Arc<dyn Scheduler>,
        runtime: Some(runtime.unwrap_or_else(|| Arc::new(NativeRuntime))),
        approvals: Some(approvals.clone()),
        clock: Some(clock.as_clock()),
    });
    OpenedServices {
        db,
        artifacts,
        workspace,
        settings,
        scheduler,
        approvals,
        validator,
    }
}

pub fn task_spec(
    id: &str,
    mode: WorkspaceMode,
    read_only: bool,
    validation: Vec<ValidationContract>,
) -> TaskSpec {
    let mut spec = fixtures::task_spec();
    spec.id = id.into();
    spec.project_id = PROJECT_ID.into();
    spec.plan_id = PLAN_ID.into();
    spec.revision = 1;
    spec.agent = AgentSelection {
        provider: "claude".into(),
        model: None,
        role: "worker".into(),
    };
    spec.workspace = WorkspaceRequest {
        mode,
        workspace_id: None,
        host_id: HOST.into(),
        read_only,
    };
    spec.inputs = vec![];
    spec.outputs = vec![];
    spec.validation = validation;
    spec.budget_profile_id = "default".into();
    spec
}

pub fn command_contract(
    id: &str,
    command: &str,
    args: &[&str],
    target_outputs: &[&str],
    required: bool,
) -> ValidationContract {
    let mut params = JsonObject::new();
    params.insert("command".into(), serde_json::json!(command));
    params.insert("args".into(), serde_json::json!(args));
    ValidationContract {
        id: id.into(),
        revision: 1,
        kind: ValidationKind::Command,
        target_output_names: target_outputs.iter().map(|s| (*s).into()).collect(),
        parameters: params,
        required,
    }
}
