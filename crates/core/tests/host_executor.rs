//! PH1-HOST: Scheduler 실행 감독의 영속 연결 (Spec §7.2·§7.3·§9.1·§14, SESS-02·03, FORK-04, OPS-03).
//!
//! 실제 저장소·Artifact·Workspace·설정·문맥·정책·Scheduler를 `Phase1Core`로 묶고 Provider만 가짜로 둡니다.

#[path = "fixtures/workspace/mod.rs"]
mod support;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use futures::{FutureExt, StreamExt, stream::BoxStream};
use support::{HOST, TempDir, git, write};
use telos_adapters::{AdapterError, AgentAdapter};
use telos_core::{
    config::{ConfigError, ConfigService, FileConfigService, user_config_path},
    execution::{LaunchBoard, LaunchPlan},
    integration::{Phase1Core, Phase1Options},
    persistence::{StateWrite, Store, WriteBatch},
    scheduler::{Actor, RunAdmission, RunExecutor, RunReport, Scheduler},
    workspace::DIFF_OUTPUT_NAME,
};
use telos_schema::*;
use tokio::sync::watch;

const PLAN: &str = "plan-host";

/// 목표 문장으로 동작을 고르는 Provider입니다.
/// - `write <path> <text>`: 실행 폴더에 파일을 쓰고 정상 종료
/// - `quiet`: 파일 없이 정상 종료
/// - `hold`: 취소될 때까지 기다린 뒤 취소 종료
/// - `gap`: 순서 번호가 빠진 이벤트
struct Fake {
    board: Arc<LaunchBoard>,
    plans: Mutex<Vec<LaunchPlan>>,
    runs: Mutex<HashMap<String, (String, watch::Sender<bool>)>>,
    starts: AtomicUsize,
}

impl Fake {
    fn new(board: Arc<LaunchBoard>) -> Arc<Self> {
        Arc::new(Self {
            board,
            plans: Mutex::new(vec![]),
            runs: Mutex::new(HashMap::new()),
            starts: AtomicUsize::new(0),
        })
    }
    fn plan(&self, i: usize) -> LaunchPlan {
        self.plans.lock().unwrap()[i].clone()
    }
}

fn event(run_id: &str, sequence: u64, payload: ProviderEventPayload) -> ProviderEvent {
    let mut e = fixtures::provider_event(run_id, sequence, payload);
    e.native_session_id = Some(format!("native-{run_id}"));
    e.native_turn_id = Some(format!("turn-{run_id}"));
    e
}

fn finished(
    run_id: &str,
    status: TurnStatus,
    termination: ProcessTermination,
) -> Vec<ProviderEvent> {
    let payloads = vec![
        ProviderEventPayload::SessionStarted(SessionStartedPayload {
            provider_version: None,
            model: None,
        }),
        ProviderEventPayload::TextDelta(TextDeltaPayload {
            channel: TextChannel::Assistant,
            text: "final answer".into(),
        }),
        ProviderEventPayload::Usage(UsagePayload {
            scope: UsageScope::Delta,
            source: UsageSource::ProviderReported,
            input_tokens: Some(10),
            output_tokens: Some(5),
            cache_read_tokens: None,
            cache_write_tokens: None,
            cache_included_in_input: None,
            cost_usd: None,
        }),
        ProviderEventPayload::TurnFinished(TurnFinishedPayload {
            status,
            reason: None,
        }),
        ProviderEventPayload::ProcessExited(ProcessExitedPayload {
            exit_code: Some(if status == TurnStatus::Completed {
                0
            } else {
                1
            }),
            termination,
            children_reaped: Some(true),
        }),
    ];
    payloads
        .into_iter()
        .zip(1..)
        .map(|(p, seq)| event(run_id, seq, p))
        .collect()
}

#[async_trait]
impl AgentAdapter for Fake {
    fn id(&self) -> &str {
        "codex"
    }
    async fn detect(&self, _: &str) -> Result<HashMap<String, Capability>, AdapterError> {
        Ok(HashMap::new())
    }
    async fn start_run(
        &self,
        task: &TaskSpec,
        context: &RunContext,
    ) -> Result<RunStarted, AdapterError> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        let plan = self.board.get(&context.run_id).expect("launch plan");
        self.plans.lock().unwrap().push(plan.clone());
        let mode = task.objective.clone();
        if let Some(rest) = mode.strip_prefix("write ") {
            let (path, text) = rest.split_once(' ').unwrap();
            write(&plan.cwd.join(path), text);
        }
        self.runs
            .lock()
            .unwrap()
            .insert(context.run_id.clone(), (mode, watch::channel(false).0));
        Ok(RunStarted {
            run_id: context.run_id.clone(),
            native_session_id: Some(format!("native-{}", context.run_id)),
            native_turn_id: None,
        })
    }
    fn events(&self, id: &str, _: u64) -> BoxStream<'static, Result<ProviderEvent, AdapterError>> {
        let id = id.to_owned();
        let (mode, cancel) = self.runs.lock().unwrap().get(&id).unwrap().clone();
        async move {
            let events = if mode == "hold" {
                let mut cancelled = cancel.subscribe();
                let _ = cancelled.wait_for(|v| *v).await;
                finished(
                    &id,
                    TurnStatus::Cancelled,
                    ProcessTermination::TerminatedOnRequest,
                )
            } else if mode == "gap" {
                let mut e = finished(&id, TurnStatus::Completed, ProcessTermination::Exited);
                e[2].sequence = 9;
                e
            } else {
                finished(&id, TurnStatus::Completed, ProcessTermination::Exited)
            };
            futures::stream::iter(events.into_iter().map(Ok))
        }
        .into_stream()
        .flatten()
        .boxed()
    }
    async fn send_input(&self, _: &str, _: &str, _: &str) -> Result<(), AdapterError> {
        unreachable!()
    }
    async fn answer_approval(
        &self,
        _: &str,
        _: &str,
        _: ApprovalAnswer,
    ) -> Result<(), AdapterError> {
        unreachable!()
    }
    async fn cancel_run(&self, run_id: &str) -> Result<bool, AdapterError> {
        let runs = self.runs.lock().unwrap();
        let Some((_, cancel)) = runs.get(run_id) else {
            return Ok(false);
        };
        cancel.send_replace(true);
        Ok(true)
    }
    async fn inspect_run(&self, run_id: &str) -> Result<RunInspection, AdapterError> {
        Err(AdapterError::UnknownRun {
            run_id: run_id.into(),
        })
    }
}

/// 문맥 Snapshot 뒤 설정이 바뀐 상황을 만듭니다.
struct Drifting {
    inner: FileConfigService,
    calls: AtomicUsize,
}

impl ConfigService for Drifting {
    fn resolve(
        &self,
        root: &std::path::Path,
    ) -> Result<(ResolvedConfig, Vec<String>), ConfigError> {
        let (mut config, warnings) = self.inner.resolve(root)?;
        // 해석할 때마다 설정이 바뀐 것처럼 다른 Digest를 돌려줍니다.
        config.digest = format!("sha256:{}", self.calls.fetch_add(1, Ordering::SeqCst));
        Ok((config, warnings))
    }
    fn install(
        &self,
        owner: InstallOwner,
        target: &std::path::Path,
        key: &str,
        value: serde_json::Value,
    ) -> Result<InstalledSetting, ConfigError> {
        self.inner.install(owner, target, key, value)
    }
    fn uninstall(&self, setting: &InstalledSetting) -> Result<(), ConfigError> {
        self.inner.uninstall(setting)
    }
    fn installed(&self) -> Result<Vec<InstalledSetting>, ConfigError> {
        self.inner.installed()
    }
}

struct Core {
    dir: TempDir,
    project: std::path::PathBuf,
    fake: Arc<Fake>,
    core: Phase1Core,
}

const SETTINGS: &str = r#"
[permissions]
providers = ["codex"]
hostIds = ["host-a"]
workspaceModes = ["none", "directory", "git-worktree"]
writableWorkspaceIds = ["ws-w1", "ws-w2", "ws-g1"]
commands = []
network = false
masterApprovableActions = []

[providers.codex]
models = ["light"]
"#;

impl Core {
    async fn new(name: &str, git_repo: bool) -> Self {
        let dir = TempDir::new(&format!("host-{name}"));
        let project = dir.root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        if git_repo {
            git(&project, &["init", "-q", "-b", "master"]);
            git(&project, &["config", "user.name", "Tester"]);
            git(
                &project,
                &["config", "user.email", "tester@example.invalid"],
            );
            git(&project, &["config", "core.autocrlf", "false"]);
            write(&project.join("README.md"), "readme\n");
            git(&project, &["add", "-A"]);
            git(&project, &["commit", "-q", "-m", "initial"]);
        }
        write(&user_config_path(&dir.root.join("host")), SETTINGS);
        let core = Self::open(&dir, &project, None).await;
        let mut plan = Plan {
            id: PLAN.into(),
            project_id: fixtures::PROJECT_ID.into(),
            revision: 1,
            goal: "goal".into(),
            constraints: vec![],
            status: PlanStatus::Active,
            controller_epoch: 1,
            master_task_id: "master".into(),
            created_at: support::AT.into(),
            updated_at: support::AT.into(),
        };
        plan.project_id = fixtures::PROJECT_ID.into();
        core.1
            .store
            .apply(WriteBatch::new(vec![StateWrite::Plan {
                plan,
                expected_version: None,
            }]))
            .unwrap();
        Self {
            dir,
            project,
            fake: core.0,
            core: core.1,
        }
    }

    async fn open(
        dir: &TempDir,
        project: &std::path::Path,
        settings: Option<Arc<dyn ConfigService>>,
    ) -> (Arc<Fake>, Phase1Core) {
        let board = Arc::new(LaunchBoard::default());
        let fake = Fake::new(board.clone());
        let core = Phase1Core::open(Phase1Options {
            host_id: HOST.into(),
            project_root: project.to_path_buf(),
            state_dir: dir.root.join("state"),
            user_config: user_config_path(&dir.root.join("host")),
            install_registry: dir.root.join("installed.json"),
            adapters: vec![fake.clone()],
            discoveries: vec![],
            board,
            settings,
        })
        .await
        .unwrap();
        (fake, core)
    }

    /// Core를 닫고 같은 상태 디렉터리로 다시 엽니다. 감시 중인 Run은 보고 없이 버립니다(비정상 종료).
    async fn crash_and_reopen(self) -> Self {
        let Self {
            dir, project, core, ..
        } = self;
        core.host.abandon().await;
        drop(core);
        let (fake, core) = Self::open(&dir, &project, None).await;
        Self {
            dir,
            project,
            fake,
            core,
        }
    }

    async fn run(&self, spec: TaskSpec) -> (String, RunReport) {
        let mut reports = self.core.host.subscribe();
        let id = spec.id.clone();
        self.core
            .scheduler
            .register_tasks(Actor::User, vec![spec], &format!("reg-{id}"))
            .await
            .unwrap();
        let run_id = self.start(&id).await;
        let report = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let report = reports.recv().await.unwrap();
                if report.run_id == run_id {
                    return report;
                }
            }
        })
        .await
        .expect("run report");
        (run_id, report)
    }

    async fn start(&self, task_id: &str) -> String {
        match self
            .core
            .scheduler
            .request_run(Actor::User, task_id, fresh(), &format!("run-{task_id}"))
            .await
            .unwrap()
        {
            RunAdmission::Started { run_id } => run_id,
            other => panic!("expected a started run, got {other:?}"),
        }
    }

    fn task(&self, id: &str) -> TaskRecord {
        self.core.store.task(id).unwrap().unwrap()
    }
}

fn fresh() -> SessionRequest {
    SessionRequest {
        mode: SessionMode::Fresh,
        source_session_id: None,
        source_turn_id: None,
        capsule_version_id: None,
    }
}

fn spec(id: &str, objective: &str, mode: WorkspaceMode, workspace_id: Option<&str>) -> TaskSpec {
    let mut spec = fixtures::task_spec();
    spec.id = id.into();
    spec.plan_id = PLAN.into();
    spec.objective = objective.into();
    spec.agent.model = Some("light".into());
    spec.workspace = WorkspaceRequest {
        mode,
        workspace_id: workspace_id.map(Into::into),
        host_id: HOST.into(),
        read_only: workspace_id.is_none(),
    };
    spec
}

fn file_output(name: &str, path: &str) -> OutputContract {
    OutputContract {
        id: format!("out-{name}"),
        name: name.into(),
        kind: ArtifactKind::File,
        content_type: Some("text/markdown".into()),
        relative_path: Some(path.into()),
        schema_id: None,
        required: true,
        min_count: 1,
        max_count: 1,
    }
}

fn result_refs(core: &Phase1Core, version: &ArtifactVersion) -> Vec<ArtifactHolder> {
    core.store
        .artifact_references(&ArtifactVersionRef {
            artifact_id: version.artifact_id.clone(),
            version_id: version.version_id.clone(),
        })
        .unwrap()
        .into_iter()
        .map(|r| r.holder)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_run_records_events_usage_and_outputs() {
    let c = Core::new("worker", false).await;
    let mut task = spec(
        "w1",
        "write report.md # done",
        WorkspaceMode::Directory,
        Some("ws-w1"),
    );
    task.outputs.push(file_output("report", "report.md"));
    let (run_id, report) = c.run(task).await;

    assert_eq!(report.status, RunStatus::Succeeded, "{report:?}");
    assert_eq!(
        report.native_session_id.as_deref(),
        Some(format!("native-{run_id}").as_str())
    );
    assert_eq!(report.native_turn_ids, vec![format!("turn-{run_id}")]);
    assert_eq!(c.task("w1").status, TaskStatus::Executed);
    let run = c.core.store.run(&run_id).unwrap().unwrap();
    assert_eq!(run.status, RunStatus::Succeeded);

    // 실행 조건은 저장된 Snapshot에서 만듭니다.
    let plan = c.fake.plan(0);
    let ws = c.core.store.workspace("ws-w1").unwrap().unwrap();
    assert_eq!(plan.cwd, std::path::PathBuf::from(ws.root_path.unwrap()));
    assert_eq!(plan.model.as_deref(), Some("light"));
    assert!(!plan.read_only && !plan.master);
    assert!(plan.prompt.starts_with("write report.md # done"));
    assert!(plan.prompt.contains("report (report.md)"));
    assert!(plan.prompt.contains("recorded as the output `answer`"));

    // 이벤트와 사용량은 저장소에 남습니다(SESS-02·03, FORK-04).
    let events = c.core.store.run_events(&run_id, 0, 100).unwrap();
    assert_eq!(events.len(), 5);
    let usage = c.core.store.plan_usage(PLAN).unwrap();
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].run_id, run_id);
    assert_eq!(usage[0].usage.output_tokens, Some(5));
    assert_eq!(usage[0].role, UsageRole::Worker);

    // 계약 출력은 등록되고 결과 참조가 붙습니다.
    let versions = c.core.store.task_artifacts("w1").unwrap();
    let names: Vec<_> = versions.iter().map(|v| v.output_name.as_str()).collect();
    assert!(
        names.contains(&"report") && names.contains(&"answer"),
        "{names:?}"
    );
    let holder = ArtifactHolder::TaskResult {
        task_id: "w1".into(),
        task_revision: 1,
        run_id: run_id.clone(),
    };
    for v in versions.iter().filter(|v| v.output_name != CAPSULE_NAME) {
        assert!(
            result_refs(&c.core, v).contains(&holder),
            "{}",
            v.output_name
        );
    }
    assert!(c.core.host.active_runs().is_empty());
}

const CAPSULE_NAME: &str = telos_core::context::CAPSULE_OUTPUT_NAME;

#[tokio::test(flavor = "multi_thread")]
async fn read_only_none_runs_use_a_scratch_folder() {
    let c = Core::new("scratch", false).await;
    let (run_id, report) = c.run(spec("r1", "quiet", WorkspaceMode::None, None)).await;
    assert_eq!(report.status, RunStatus::Succeeded, "{report:?}");
    let plan = c.fake.plan(0);
    assert!(plan.read_only);
    assert!(plan.cwd.ends_with(&run_id) && plan.cwd.is_dir());
    assert!(!plan.cwd.starts_with(&c.project));
}

#[tokio::test(flavor = "multi_thread")]
async fn git_worktree_runs_are_frozen_and_diffed() {
    let c = Core::new("git", true).await;
    let mut task = spec(
        "g1",
        "write notes.md hello",
        WorkspaceMode::GitWorktree,
        Some("ws-g1"),
    );
    task.outputs.push(file_output("notes", "notes.md"));
    let (run_id, report) = c.run(task).await;
    assert_eq!(report.status, RunStatus::Succeeded, "{report:?}");

    let ws = c.core.store.workspace("ws-g1").unwrap().unwrap();
    let root = std::path::PathBuf::from(ws.root_path.unwrap());
    let head = git(&root, &["rev-parse", "HEAD"]).trim().to_string();
    assert_ne!(
        Some(head.as_str()),
        ws.baseline.as_ref().map(|b| b.base_commit.as_str())
    );
    assert_eq!(git(&root, &["status", "--porcelain"]).trim(), "");
    // 원본 작업 트리는 그대로입니다.
    assert!(!c.project.join("notes.md").exists());

    let versions = c.core.store.task_artifacts("g1").unwrap();
    let diff = versions
        .iter()
        .find(|v| v.output_name == DIFF_OUTPUT_NAME)
        .expect("diff");
    let notes = versions
        .iter()
        .find(|v| v.output_name == "notes")
        .expect("notes");
    assert_eq!(notes.source_revision.as_deref(), Some(head.as_str()));
    let holder = ArtifactHolder::TaskResult {
        task_id: "g1".into(),
        task_revision: 1,
        run_id,
    };
    assert!(result_refs(&c.core, diff).contains(&holder));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_required_outputs_fail_the_run() {
    let c = Core::new("missing", false).await;
    let mut task = spec("w2", "quiet", WorkspaceMode::Directory, Some("ws-w2"));
    task.outputs.push(file_output("report", "report.md"));
    let (run_id, report) = c.run(task).await;
    assert_eq!(report.status, RunStatus::Failed);
    assert_eq!(report.failure, Some(FailureKind::Provider));
    assert!(report.message.unwrap().contains("output contract"));
    assert_eq!(
        c.core.store.run(&run_id).unwrap().unwrap().status,
        RunStatus::Failed
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_event_sequences_are_interrupted() {
    let c = Core::new("gap", false).await;
    let (run_id, report) = c.run(spec("r2", "gap", WorkspaceMode::None, None)).await;
    assert_eq!(report.status, RunStatus::Interrupted);
    assert_eq!(
        report.message.as_deref(),
        Some("invalid provider event sequence")
    );
    // 검사를 통과한 앞 이벤트만 남습니다.
    assert_eq!(c.core.store.run_events(&run_id, 0, 100).unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_drift_after_the_snapshot_blocks_the_start() {
    let dir = TempDir::new("host-drift");
    let project = dir.root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    write(&user_config_path(&dir.root.join("host")), SETTINGS);
    let drifting = Arc::new(Drifting {
        inner: FileConfigService::new(
            user_config_path(&dir.root.join("host")),
            dir.root.join("installed.json"),
        ),
        calls: AtomicUsize::new(0),
    });
    let (fake, core) = Core::open(&dir, &project, Some(drifting)).await;
    let c = Core {
        dir,
        project,
        fake,
        core,
    };
    let mut plan = fixtures_plan();
    plan.project_id = fixtures::PROJECT_ID.into();
    c.core
        .store
        .apply(WriteBatch::new(vec![StateWrite::Plan {
            plan,
            expected_version: None,
        }]))
        .unwrap();
    c.core
        .scheduler
        .register_tasks(
            Actor::User,
            vec![spec("r3", "quiet", WorkspaceMode::None, None)],
            "reg",
        )
        .await
        .unwrap();
    let error = c
        .core
        .scheduler
        .request_run(Actor::User, "r3", fresh(), "run-r3")
        .await
        .unwrap_err();
    assert!(
        format!("{error:?}").contains("configuration changed"),
        "{error:?}"
    );
    assert_eq!(c.fake.starts.load(Ordering::SeqCst), 0);
}

fn fixtures_plan() -> Plan {
    Plan {
        id: PLAN.into(),
        project_id: fixtures::PROJECT_ID.into(),
        revision: 1,
        goal: "goal".into(),
        constraints: vec![],
        status: PlanStatus::Active,
        controller_epoch: 1,
        master_task_id: "master".into(),
        created_at: support::AT.into(),
        updated_at: support::AT.into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_rejects_runs_outside_the_configured_ceiling() {
    let c = Core::new("policy", false).await;
    let mut other = spec("p1", "quiet", WorkspaceMode::Directory, Some("ws-unlisted"));
    other.agent.model = Some("light".into());
    let mut heavy = spec("p2", "quiet", WorkspaceMode::None, None);
    heavy.agent.model = Some("heavy".into());
    for (task, reason) in [(other, "not writable"), (heavy, "model heavy")] {
        let id = task.id.clone();
        c.core
            .scheduler
            .register_tasks(Actor::User, vec![task], &format!("reg-{id}"))
            .await
            .unwrap();
        let error = c
            .core
            .scheduler
            .request_run(Actor::User, &id, fresh(), &format!("run-{id}"))
            .await
            .unwrap_err();
        assert!(format!("{error:?}").contains(reason), "{error:?}");
    }
    assert_eq!(c.fake.starts.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_reaches_the_provider_and_unknown_runs_are_reported() {
    let c = Core::new("cancel", false).await;
    let mut reports = c.core.host.subscribe();
    c.core
        .scheduler
        .register_tasks(
            Actor::User,
            vec![spec("h1", "hold", WorkspaceMode::None, None)],
            "reg",
        )
        .await
        .unwrap();
    let run_id = c.start("h1").await;
    assert_eq!(c.core.host.active_runs(), vec![run_id.clone()]);
    c.core
        .scheduler
        .cancel_task(Actor::User, "h1", "stop", "cancel-h1")
        .await
        .unwrap();
    let report = tokio::time::timeout(Duration::from_secs(20), reports.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(report.status, RunStatus::Cancelled);
    assert_eq!(c.task("h1").status, TaskStatus::Cancelled);
    assert!(matches!(
        c.core.host.cancel("run-missing").await,
        Err(telos_core::scheduler::ExecutorError::UnknownRun { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_keeps_results_and_holds_unfinished_runs() {
    let c = Core::new("restart", false).await;
    let mut done = spec(
        "w1",
        "write report.md # done",
        WorkspaceMode::Directory,
        Some("ws-w1"),
    );
    done.outputs.push(file_output("report", "report.md"));
    let (done_run, report) = c.run(done).await;
    assert_eq!(report.status, RunStatus::Succeeded);
    c.core
        .scheduler
        .register_tasks(
            Actor::User,
            vec![spec("h1", "hold", WorkspaceMode::Directory, Some("ws-w2"))],
            "reg-h1",
        )
        .await
        .unwrap();
    let held = c.start("h1").await;
    let locks_before = c.core.store.locks().unwrap();
    assert!(locks_before.iter().any(|l| l.holder_run_id == held));

    let c = c.crash_and_reopen().await;
    let recovery = c.core.recover().await.unwrap();
    // 전달했지만 결과를 확인할 수 없는 Run은 다시 실행하지 않고 대조를 기다립니다.
    assert_eq!(
        recovery.needs_reconciliation,
        vec!["h1".to_string()],
        "{recovery:?}"
    );
    assert_eq!(c.task("h1").status, TaskStatus::NeedsReconciliation);
    assert_eq!(c.fake.starts.load(Ordering::SeqCst), 0);
    // 쓰기 잠금은 대조 전까지 풀지 않습니다.
    assert!(
        c.core
            .store
            .locks()
            .unwrap()
            .iter()
            .any(|l| l.holder_run_id == held)
    );

    // 확정 결과는 그대로 다시 읽힙니다.
    assert_eq!(c.task("w1").status, TaskStatus::Executed);
    assert_eq!(
        c.core.store.run(&done_run).unwrap().unwrap().status,
        RunStatus::Succeeded
    );
    let report = c
        .core
        .store
        .task_artifacts("w1")
        .unwrap()
        .into_iter()
        .find(|v| v.output_name == "report")
        .unwrap();
    let bytes = telos_core::artifact::ArtifactStore::read(
        c.core.artifacts.as_ref(),
        &ArtifactVersionRef {
            artifact_id: report.artifact_id.clone(),
            version_id: report.version_id.clone(),
        },
        0,
        1024,
    )
    .unwrap();
    assert_eq!(String::from_utf8(bytes).unwrap(), "# done");
    assert_eq!(c.core.store.run_events(&done_run, 0, 100).unwrap().len(), 5);
}
