//! H1 수직 경로 (Spec §19.6.4-3·§19.6.5): 마스터 → Worker 위임 → Workspace → Artifact 수집 → 영속 기록 → Core 재시작을
//! 실제 Provider로 재현합니다. 재시작 시험은 확정 결과의 보존·재조회(A)와 미완 의도/Run/잠금의 안전 보류(B)를 따로 확인합니다.
//!
//! 기본 Provider는 Claude(`haiku`)입니다. `TELOS_H1_PROVIDER`·`TELOS_H1_MODEL`로 바꿀 수 있습니다(마스터와 Worker 같은 Provider).
//! 실행: `cargo test -p telos-core --test phase1_h1 -- --ignored --nocapture`

#[path = "fixtures/workspace/mod.rs"]
mod support;

use std::{path::PathBuf, sync::Arc, time::Duration};

use support::{HOST, TempDir, git, write};
use telos_adapters::runtime::{NativeRuntime, ProcessRuntime};
use telos_core::{
    artifact::ArtifactStore,
    config::user_config_path,
    execution::{LaunchBoard, LaunchDefaults},
    integration::{Phase1Core, Phase1Options, discover, phase1_adapters},
    master::{PlanController, PlanDeps, PlanSettings},
    persistence::Store,
    scheduler::{Actor, RunAdmission, Scheduler},
    workspace::DIFF_OUTPUT_NAME,
};
use telos_schema::*;

fn deps(core: &telos_core::integration::Phase1Core) -> PlanDeps {
    PlanDeps {
        store: core.store.clone(),
        scheduler: core.scheduler.clone(),
        host: core.host.clone(),
        policy: core.policy.clone(),
    }
}

const PLAN_ID: &str = "plan-h1";

fn provider() -> String {
    std::env::var("TELOS_H1_PROVIDER").unwrap_or_else(|_| "claude".into())
}

fn model() -> String {
    std::env::var("TELOS_H1_MODEL").unwrap_or_else(|_| "haiku".into())
}

fn settings_toml() -> String {
    format!(
        r#"
[permissions]
providers = ["{p}"]
hostIds = ["{HOST}"]
workspaceModes = ["none", "git-worktree"]
writableWorkspaceIds = ["ws-h1", "ws-h1-hold"]
commands = []
network = false
masterApprovableActions = []

[master]
provider = "{p}"
model = "{m}"
role = "master"

[providers.{p}]
models = ["{m}"]
"#,
        p = provider(),
        m = model()
    )
}

fn report_output() -> OutputContract {
    OutputContract {
        id: "out-report".into(),
        name: "report".into(),
        kind: ArtifactKind::File,
        content_type: Some("text/markdown".into()),
        relative_path: Some("report.md".into()),
        schema_id: None,
        required: true,
        min_count: 1,
        max_count: 1,
    }
}

fn worker_template(workspace_id: &str) -> TaskSpec {
    let mut task = fixtures::task_spec();
    task.id = "template".into();
    task.plan_id = PLAN_ID.into();
    task.agent = AgentSelection {
        provider: provider(),
        model: Some(model()),
        role: "worker".into(),
    };
    task.workspace = WorkspaceRequest {
        mode: WorkspaceMode::GitWorktree,
        workspace_id: Some(workspace_id.into()),
        host_id: HOST.into(),
        read_only: false,
    };
    task.outputs = vec![report_output()];
    task
}

fn plan_settings() -> PlanSettings {
    PlanSettings {
        project_id: fixtures::PROJECT_ID.into(),
        host_id: HOST.into(),
        master: AgentSelection {
            provider: provider(),
            model: Some(model()),
            role: "master".into(),
        },
        master_budget_profile_id: "default".into(),
        master_permission_profile_id: "read-only".into(),
        worker_template: worker_template("ws-h1"),
        turn_timeout: Duration::from_secs(300),
    }
}

struct Live {
    dir: TempDir,
    project: PathBuf,
    discoveries: Vec<CliDiscovery>,
    core: Phase1Core,
}

impl Live {
    async fn open(dir: TempDir, project: PathBuf, discoveries: Vec<CliDiscovery>) -> Self {
        let runtime: Arc<dyn ProcessRuntime> = Arc::new(NativeRuntime);
        let board = Arc::new(LaunchBoard::default());
        let (adapters, notes) = phase1_adapters(
            HOST,
            &board,
            &LaunchDefaults::default(),
            &discoveries,
            runtime,
        )
        .await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            adapters.len(),
            1,
            "the {} CLI must be discovered",
            provider()
        );
        let core = Phase1Core::open(Phase1Options {
            host_id: HOST.into(),
            project_root: project.clone(),
            state_dir: dir.root.join("state"),
            user_config: user_config_path(&dir.root.join("host")),
            install_registry: dir.root.join("installed.json"),
            adapters,
            discoveries: discoveries.clone(),
            board,
            settings: None,
            task_mcp: None,
        })
        .await
        .unwrap();
        Self {
            dir,
            project,
            discoveries,
            core,
        }
    }

    /// 감시 중인 Run을 보고 없이 버리고 Core를 닫은 뒤 같은 상태 디렉터리로 다시 엽니다.
    async fn restart(self) -> Self {
        let Self {
            dir,
            project,
            discoveries,
            core,
        } = self;
        core.host.abandon().await;
        drop(core);
        let live = Self::open(dir, project, discoveries).await;
        let recovery = live.core.recover().await.unwrap();
        println!("recovery: {recovery:?}");
        live
    }

    fn controller(&self) -> PlanController {
        PlanController::open(deps(&self.core), plan_settings(), PLAN_ID).unwrap()
    }

    fn task(&self, id: &str) -> TaskRecord {
        self.core.store.task(id).unwrap().unwrap()
    }

    fn read(&self, v: &ArtifactVersion) -> String {
        let bytes = self
            .core
            .artifacts
            .read(
                &ArtifactVersionRef {
                    artifact_id: v.artifact_id.clone(),
                    version_id: v.version_id.clone(),
                },
                0,
                64 * 1024,
            )
            .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn sessions(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for task in self.core.store.plan_tasks(PLAN_ID).unwrap() {
            for s in self.core.store.task_sessions(&task.spec.id).unwrap() {
                ids.push(s.native_session_id);
            }
        }
        ids
    }
}

fn effects(outcome: &DecisionOutcome) -> Vec<DecisionEffect> {
    match outcome {
        DecisionOutcome::Accepted { effects, .. } => effects.clone(),
        DecisionOutcome::Rejected { .. } => vec![],
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the real provider CLI (H1)"]
async fn h1_vertical_path_with_a_real_worker() {
    let dir = TempDir::new("h1");
    let project = dir.root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q", "-b", "master"]);
    git(&project, &["config", "user.name", "Tester"]);
    git(
        &project,
        &["config", "user.email", "tester@example.invalid"],
    );
    git(&project, &["config", "core.autocrlf", "false"]);
    write(&project.join("README.md"), "H1 project\n");
    git(&project, &["add", "-A"]);
    git(&project, &["commit", "-q", "-m", "initial"]);
    write(&user_config_path(&dir.root.join("host")), &settings_toml());

    let runtime: Arc<dyn ProcessRuntime> = Arc::new(NativeRuntime);
    let rule = match provider().as_str() {
        "claude" => telos_adapters::claude::cli_rule,
        "codex" => telos_adapters::codex::cli_rule,
        "agy" => telos_adapters::agy::cli_rule,
        other => panic!("unknown provider {other}"),
    };
    let discovery = discover(runtime, HOST, &provider(), rule, None).await;
    println!(
        "discovery: {}",
        serde_json::to_string(&discovery.outcome).unwrap()
    );
    let live = Live::open(dir, project, vec![discovery]).await;
    live.core.recover().await.unwrap();

    // 1. 마스터: Plan을 만들고 Worker Task를 만들게 한 뒤 실행을 요청하게 합니다.
    let plan = PlanController::create(
        deps(&live.core),
        plan_settings(),
        PLAN_ID,
        "Create the file report.md whose whole content is the single word: woven",
        vec![],
    )
    .await
    .unwrap();
    let mut worker = None;
    for attempt in 1..=3 {
        let turn = plan
            .turn("Create exactly one worker task that achieves the goal. Use create_tasks.")
            .await
            .unwrap();
        println!("master turn {attempt}: {:?}\n{}", turn.outcome, turn.text);
        if let Some(DecisionEffect::TaskCreated { task_id, .. }) = effects(&turn.outcome).first() {
            worker = Some(task_id.clone());
            break;
        }
    }
    let worker = worker.expect("the master created a worker task");
    let mut run_id = None;
    for attempt in 1..=3 {
        let turn = plan
            .turn(&format!(
                "The task {worker} is Ready. Start it now with request_run and session mode fresh."
            ))
            .await
            .unwrap();
        println!(
            "master run turn {attempt}: run {:?}, {:?}\n{}",
            turn.run_status, turn.outcome, turn.text
        );
        if turn.run_status != RunStatus::Succeeded {
            for e in live.core.store.run_events(&turn.run_id, 0, 50).unwrap() {
                println!(
                    "  event {:?}: {}",
                    e.kind,
                    serde_json::Value::Object(e.payload)
                );
            }
            let run = live.core.store.run(&turn.run_id).unwrap().unwrap();
            println!("  run: {:?} session {:?}", run.status, run.session_mode);
        }
        if let Some(DecisionEffect::RunRequested { run_id: id, .. }) =
            effects(&turn.outcome).first()
        {
            run_id = Some(id.clone());
            break;
        }
    }
    let run_id = run_id.expect("the master requested a worker run");
    let status = plan
        .wait_for(
            &worker,
            &[
                TaskStatus::Executed,
                TaskStatus::Failed,
                TaskStatus::Interrupted,
                TaskStatus::Ready,
            ],
            Duration::from_secs(600),
        )
        .await
        .unwrap();
    let run = live.core.store.run(&run_id).unwrap().unwrap();
    println!("worker {worker}: task {status:?}, run {:?}", run.status);
    assert_eq!(status, TaskStatus::Executed);
    assert_eq!(run.status, RunStatus::Succeeded);

    // 2. Workspace와 Artifact: Worktree를 고정했고, 파일 출력과 Diff가 결과로 등록됐습니다.
    let ws = live.core.store.workspace("ws-h1").unwrap().unwrap();
    let root = PathBuf::from(ws.root_path.clone().unwrap());
    let head = git(&root, &["rev-parse", "HEAD"]).trim().to_string();
    assert_ne!(
        Some(head.as_str()),
        ws.baseline.as_ref().map(|b| b.base_commit.as_str())
    );
    assert!(
        !live.project.join("report.md").exists(),
        "the source tree is untouched"
    );
    let versions = live.core.store.task_artifacts(&worker).unwrap();
    let report = versions
        .iter()
        .find(|v| v.output_name == "report")
        .expect("report");
    assert!(versions.iter().any(|v| v.output_name == DIFF_OUTPUT_NAME));
    assert_eq!(report.source_revision.as_deref(), Some(head.as_str()));
    let content = live.read(report);
    println!("report.md: {content:?}");
    assert!(content.to_lowercase().contains("woven"));
    let usage = live.core.store.plan_usage(PLAN_ID).unwrap();
    println!("usage records: {}", usage.len());
    let worker_events = live
        .core
        .store
        .run_events(&run_id, 0, 10_000)
        .unwrap()
        .len();
    let plan_revision = live
        .core
        .store
        .plan(PLAN_ID)
        .unwrap()
        .unwrap()
        .value
        .revision;
    drop(plan);

    // 3. 재시작 A: 확정 결과는 그대로 다시 읽힙니다.
    let live = live.restart().await;
    assert_eq!(live.task(&worker).status, TaskStatus::Executed);
    assert_eq!(
        live.core.store.run(&run_id).unwrap().unwrap().status,
        RunStatus::Succeeded
    );
    assert_eq!(
        live.core
            .store
            .run_events(&run_id, 0, 10_000)
            .unwrap()
            .len(),
        worker_events
    );
    assert_eq!(
        live.core
            .store
            .plan(PLAN_ID)
            .unwrap()
            .unwrap()
            .value
            .revision,
        plan_revision
    );
    let again = live
        .core
        .store
        .task_artifacts(&worker)
        .unwrap()
        .into_iter()
        .find(|v| v.output_name == "report")
        .unwrap();
    assert_eq!(live.read(&again), content);
    assert_eq!(
        live.core.store.plan_usage(PLAN_ID).unwrap().len(),
        usage.len()
    );
    let plan = live.controller();
    let state = plan.state_json().unwrap();
    println!("plan state after restart: {state}");
    drop(plan);

    // 4. 재시작 B: 실행 중인 Run을 둔 채 Core가 멈추면, 다시 시작한 Core는 그 Run을 다시 실행하지 않고 대조를 기다립니다.
    let mut hold = worker_template("ws-h1-hold");
    hold.id = "hold".into();
    hold.objective =
        "Write the numbers 1 to 400 in report.md, one per line, then reply done.".into();
    live.core
        .scheduler
        .register_tasks(Actor::User, vec![hold], "reg-hold")
        .await
        .unwrap();
    let RunAdmission::Started { run_id: held } = live
        .core
        .scheduler
        .request_run(
            Actor::User,
            "hold",
            SessionRequest {
                mode: SessionMode::Fresh,
                source_session_id: None,
                source_turn_id: None,
                capsule_version_id: None,
            },
            "run-hold",
        )
        .await
        .unwrap()
    else {
        panic!("hold run was queued")
    };
    // Provider가 실제로 시작했음을 확인한 뒤 멈춥니다.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while live.core.store.run_events(&held, 0, 1).unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the provider did not start"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let sessions_before = live.sessions();
    let live = live.restart().await;
    let task = live.task("hold");
    println!("hold after restart: {:?}", task.status);
    assert_eq!(task.status, TaskStatus::NeedsReconciliation);
    assert!(
        live.core
            .store
            .locks()
            .unwrap()
            .iter()
            .any(|l| l.holder_run_id == held),
        "the writer lock stays until reconciliation"
    );
    assert_eq!(
        live.core.store.task_runs("hold").unwrap().len(),
        1,
        "no automatic rerun"
    );
    assert!(live.core.host.active_runs().is_empty());
    // 앞 결과는 여전히 그대로입니다.
    assert_eq!(live.task(&worker).status, TaskStatus::Executed);

    let mut sessions = sessions_before;
    sessions.extend(live.sessions());
    sessions.sort();
    sessions.dedup();
    println!("native sessions to clean up: {sessions:?}");
    println!("state dir: {}", live.dir.root.display());
}
