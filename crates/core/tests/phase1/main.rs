//! H3 실환경 E2E (Spec §20.3, [수용 대조표](../../../../docs/phase-1/H0_ACCEPTANCE_MAP.md) §2). 실제 Provider CLI를 씁니다.
//!
//! - `e2e01_draft_review_final`: 비Git 초안 → 다른 Provider 검토 → 최종 문서. 출력 계약·Version·입력 연결·`file` 검증·완료(E2E-01,
//!   검토 Run은 다른 Provider에서 초안 Session의 `native-fork`를 요청해 기본 Capsule로 대체되는지 확인: E2E-13).
//! - `coding_worktree_command_diff_complete`: Git Worktree → 구현 → `command` 검증(`cargo test`) → Diff → 완료(§20.3 코딩 경로).
//! - `e2e14_worker_approval_routing`: Claude Worker의 실행 중 승인 요청(Bash). 사용자 전용이면 마스터 답을 막고 사용자 거부를 전달,
//!   정책이 허용하면 요청 도착 때 마스터 Turn이 저절로 시작해 마스터가 답함. 승인 기록·중복 답 차단(E2E-14, SB-27).
//!
//! 마스터는 실제 Provider이며 단계마다 지시문을 받아 결정 하나를 냅니다. 결정이 거부되거나 다른 kind면 세 번까지 다시 묻습니다.
//! Provider는 `provider:model`로 바꿉니다: `TELOS_E2E_MASTER`(기본 `claude:haiku`), `TELOS_E2E_DRAFT`(기본 `claude:haiku`),
//! `TELOS_E2E_REVIEW`(기본 `agy:gemini-4-carbon-low`), `TELOS_E2E_CODER`(기본 `claude:haiku`).
//! `TELOS_E2E_HIDDEN_LISTING`(쉼표 구분 Provider)은 해당 Provider를 VS Code 목록 숨김(`hidden`)으로 실행합니다.
//! 실행: `cargo test -p telos-core --test phase1 -- --ignored --nocapture --test-threads 1`

#[path = "../fixtures/workspace/mod.rs"]
mod support;

use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Duration};

use support::{HOST, TempDir, git, write};
use telos_adapters::runtime::{NativeRuntime, ProcessRuntime};
use telos_core::{
    api::{ApiBackend, Phase1Api},
    artifact::ArtifactStore,
    config::user_config_path,
    execution::{LaunchBoard, LaunchDefaults},
    integration::{Phase1Core, Phase1Options, discover, phase1_adapters},
    master::{PlanController, PlanSettings},
    persistence::Store,
    workspace::DIFF_OUTPUT_NAME,
};
use telos_schema::{
    api::{ApiMethod, ConnectionScope},
    *,
};

#[derive(Clone)]
struct Pick {
    provider: String,
    model: String,
}

fn pick(var: &str, default: &str) -> Pick {
    let text = std::env::var(var).unwrap_or_else(|_| default.into());
    let (provider, model) = text.split_once(':').expect("provider:model");
    Pick {
        provider: provider.into(),
        model: model.into(),
    }
}

fn master() -> Pick {
    pick("TELOS_E2E_MASTER", "claude:haiku")
}

fn selection(p: &Pick, role: &str) -> AgentSelection {
    AgentSelection {
        provider: p.provider.clone(),
        model: Some(p.model.clone()),
        role: role.into(),
    }
}

/// `rustup`의 `cargo` 프록시는 Windows 검증 명령으로 실행할 수 없어(SB-26) 실제 Toolchain의 `cargo`를 씁니다.
fn cargo_program() -> String {
    std::process::Command::new("rustup")
        .args(["which", "cargo"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "cargo".into())
}

fn settings_toml(picks: &[Pick]) -> String {
    let mut providers = BTreeSet::new();
    let mut sections = String::new();
    let mut models: std::collections::BTreeMap<String, BTreeSet<String>> = Default::default();
    for p in picks {
        providers.insert(format!("\"{}\"", p.provider));
        models
            .entry(p.provider.clone())
            .or_default()
            .insert(format!("\"{}\"", p.model));
    }
    for (provider, set) in &models {
        sections.push_str(&format!(
            "\n[providers.{provider}]\nmodels = [{}]\n",
            set.iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    let m = master();
    format!(
        r#"
[permissions]
providers = [{providers}]
hostIds = ["{HOST}"]
workspaceModes = ["none", "directory", "git-worktree"]
writableWorkspaceIds = ["ws-draft", "ws-review", "ws-summary", "ws-code", "ws-approve"]
commands = ["cargo-test"]
network = false
masterApprovableActions = []

[master]
provider = "{mp}"
model = "{mm}"
role = "master"

[commands.cargo-test]
program = "{cargo}"
args = ["test", "--offline", "--quiet"]
allowedExtraArgs = []
timeoutSecs = 600
{sections}"#,
        providers = providers.into_iter().collect::<Vec<_>>().join(", "),
        mp = m.provider,
        mm = m.model,
        cargo = cargo_program().replace('\\', "\\\\"),
    )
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

fn file_check(id: &str, output: &str) -> ValidationContract {
    ValidationContract {
        id: id.into(),
        revision: 1,
        kind: ValidationKind::File,
        required: true,
        target_output_names: vec![output.into()],
        parameters: JsonObject::new(),
    }
}

fn template(plan_id: &str, worker: &Pick, mode: WorkspaceMode, workspace_id: &str) -> TaskSpec {
    let mut task = fixtures::task_spec();
    task.id = "template".into();
    task.plan_id = plan_id.into();
    task.agent = selection(worker, "worker");
    task.workspace = WorkspaceRequest {
        mode,
        workspace_id: Some(workspace_id.into()),
        host_id: HOST.into(),
        read_only: false,
    };
    task.inputs = vec![];
    task.outputs = vec![];
    task.validation = vec![];
    task
}

fn plan_settings(worker_template: TaskSpec) -> PlanSettings {
    PlanSettings {
        project_id: fixtures::PROJECT_ID.into(),
        host_id: HOST.into(),
        master: selection(&master(), "master"),
        master_budget_profile_id: "default".into(),
        master_permission_profile_id: "read-only".into(),
        worker_template,
        turn_timeout: Duration::from_secs(300),
    }
}

struct Live {
    _dir: TempDir,
    project: PathBuf,
    host_config: PathBuf,
    core: Arc<Phase1Core>,
}

impl Live {
    async fn open(name: &str, picks: &[Pick], git_repo: bool, files: &[(&str, &str)]) -> Self {
        Self::open_with(name, picks, git_repo, files, LaunchDefaults::default()).await
    }

    async fn open_with(
        name: &str,
        picks: &[Pick],
        git_repo: bool,
        files: &[(&str, &str)],
        mut defaults: LaunchDefaults,
    ) -> Self {
        // `TELOS_E2E_HIDDEN_LISTING=agy`: Linux Remote SSH처럼 확장 데이터 폴더에 인증이 없을 때 (OD-42).
        if let Ok(list) = std::env::var("TELOS_E2E_HIDDEN_LISTING") {
            defaults
                .hidden_listings
                .extend(list.split(',').filter(|p| !p.is_empty()).map(String::from));
        }
        let dir = TempDir::new(name);
        let project = dir.root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        for (path, text) in files {
            write(&project.join(path), text);
        }
        if git_repo {
            git(&project, &["init", "-q", "-b", "master"]);
            git(&project, &["config", "user.name", "Tester"]);
            git(
                &project,
                &["config", "user.email", "tester@example.invalid"],
            );
            git(&project, &["config", "core.autocrlf", "false"]);
            git(&project, &["add", "-A"]);
            git(&project, &["commit", "-q", "-m", "initial"]);
        }
        write(
            &user_config_path(&dir.root.join("host")),
            &settings_toml(picks),
        );

        let runtime: Arc<dyn ProcessRuntime> = Arc::new(NativeRuntime);
        let mut discoveries = Vec::new();
        let wanted: BTreeSet<String> = picks.iter().map(|p| p.provider.clone()).collect();
        for provider in &wanted {
            let rule = match provider.as_str() {
                "claude" => telos_adapters::claude::cli_rule,
                "codex" => telos_adapters::codex::cli_rule,
                "agy" => telos_adapters::agy::cli_rule,
                other => panic!("unknown provider {other}"),
            };
            let found = discover(runtime.clone(), HOST, provider, rule, None).await;
            println!(
                "discovery {provider}: {}",
                serde_json::to_string(&found.outcome).unwrap()
            );
            discoveries.push(found);
        }
        let board = Arc::new(LaunchBoard::default());
        let (adapters, notes) =
            phase1_adapters(HOST, &board, &defaults, &discoveries, runtime).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(adapters.len(), wanted.len(), "every CLI must be discovered");
        let core = Phase1Core::open(Phase1Options {
            host_id: HOST.into(),
            project_root: project.clone(),
            state_dir: dir.root.join("state"),
            user_config: user_config_path(&dir.root.join("host")),
            install_registry: dir.root.join("installed.json"),
            adapters,
            discoveries,
            board,
            settings: None,
            task_mcp: None,
            approval_timeout: None,
        })
        .await
        .unwrap();
        core.recover().await.unwrap();
        Self {
            host_config: user_config_path(&dir.root.join("host")),
            _dir: dir,
            project,
            core: Arc::new(core),
        }
    }

    fn task(&self, id: &str) -> TaskRecord {
        self.core.store.task(id).unwrap().unwrap()
    }

    fn output(&self, task_id: &str, name: &str) -> ArtifactVersion {
        self.core
            .store
            .task_artifacts(task_id)
            .unwrap()
            .into_iter()
            .rfind(|v| v.output_name == name)
            .unwrap_or_else(|| panic!("{task_id} has no {name} output"))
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
                256 * 1024,
            )
            .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn dump_run(&self, run_id: &str) {
        for e in self.core.store.run_events(run_id, 0, 200).unwrap() {
            if matches!(
                e.kind,
                ProviderEventKind::Error | ProviderEventKind::TurnFinished
            ) {
                println!(
                    "  event {:?}: {}",
                    e.kind,
                    serde_json::Value::Object(e.payload)
                );
            }
        }
    }

    /// Plan의 Control Journal·승인 기록·대기 요청을 출력합니다(실패 진단).
    fn dump_plan(&self, plan_id: &str) {
        for e in self
            .core
            .store
            .journal_after(Some(plan_id), 0, 10_000)
            .unwrap()
            .unwrap_or_default()
        {
            if e.kind == JournalKind::Control {
                println!(
                    "  journal {}: {}",
                    e.sequence,
                    serde_json::Value::Object(e.payload)
                );
            }
        }
        for a in self.core.store.plan_approvals(plan_id).unwrap() {
            println!(
                "  approval {} {:?} by {:?} run {:?}",
                a.approval_id, a.state, a.decided_by, a.run_id
            );
        }
        println!("  pending: {:?}", self.core.host.pending_approvals());
    }

    /// 상태가 바뀔 때까지 기다립니다. 검증 판정처럼 Run 보고가 없는 변화도 봅니다.
    async fn wait_status(
        &self,
        task_id: &str,
        wanted: &[TaskStatus],
        limit: Duration,
    ) -> TaskStatus {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let status = self.task(task_id).status;
            if wanted.contains(&status) || tokio::time::Instant::now() >= deadline {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

const FRESH: &str = r#"{"mode": "fresh"}"#;

fn effects(outcome: &DecisionOutcome) -> Option<Vec<DecisionEffect>> {
    match outcome {
        DecisionOutcome::Accepted { effects, .. } => Some(effects.clone()),
        _ => None,
    }
}

/// 마스터에게 한 단계를 시키고, 받아들인 결정의 효과가 `accept`를 만족하면 돌려줍니다.
async fn step<T>(
    plan: &PlanController,
    live: &Live,
    label: &str,
    message: &str,
    accept: impl Fn(&[DecisionEffect]) -> Option<T>,
) -> T {
    let mut note = String::new();
    for attempt in 1..=3 {
        let turn = plan
            .turn(&format!("{message}{note}"))
            .await
            .unwrap_or_else(|e| panic!("{label}: master turn failed: {e:?}"));
        println!(
            "[{label} #{attempt}] run {:?}: {:?}\n{}",
            turn.run_status, turn.outcome, turn.text
        );
        if turn.run_status != RunStatus::Succeeded {
            live.dump_run(&turn.run_id);
        }
        if let Some(found) = effects(&turn.outcome).and_then(|e| accept(&e)) {
            return found;
        }
        note = format!(
            "\n\nYour previous reply was not accepted: {:?}. Follow the instruction exactly.",
            turn.outcome
        );
    }
    panic!("{label}: the master did not take the step");
}

async fn create_one(plan: &PlanController, live: &Live, label: &str, objective: &str) -> String {
    step(
        plan,
        live,
        label,
        &format!(
            "Create exactly one worker task with create_tasks. Its objective must be: {objective}"
        ),
        |e| match e {
            [DecisionEffect::TaskCreated { task_id, .. }] => Some(task_id.clone()),
            _ => None,
        },
    )
    .await
}

async fn run_to_executed(
    plan: &PlanController,
    live: &Live,
    label: &str,
    task_id: &str,
    session: &str,
) -> String {
    let revision = live.task(task_id).spec.revision;
    let run_id = step(
        plan,
        live,
        label,
        &format!(
            "The task {task_id} (revision {revision}) is Ready. Start it now with request_run and exactly this session object: {session}"
        ),
        |e| match e {
            [DecisionEffect::RunRequested { run_id, .. }] if !run_id.is_empty() => {
                Some(run_id.clone())
            }
            _ => None,
        },
    )
    .await;
    let status = live
        .wait_status(
            task_id,
            &[
                TaskStatus::Executed,
                TaskStatus::Failed,
                TaskStatus::Interrupted,
                TaskStatus::Ready,
            ],
            Duration::from_secs(900),
        )
        .await;
    let run = live.core.store.run(&run_id).unwrap().unwrap();
    println!("[{label}] task {status:?}, run {:?}", run.status);
    if status != TaskStatus::Executed {
        live.dump_run(&run_id);
    }
    assert_eq!(status, TaskStatus::Executed, "{label}");
    run_id
}

/// 다른 Provider의 Session을 포크하라는 지시를 주고 거부 내용을 돌려줍니다.
async fn reject_fork(
    plan: &PlanController,
    live: &Live,
    task_id: &str,
    source_session: &str,
) -> DecisionRejection {
    let revision = live.task(task_id).spec.revision;
    for attempt in 1..=3 {
        let turn = plan
            .turn(&format!(
                "The task {task_id} (revision {revision}) is Ready. Start it now with request_run and exactly this session object: {{\"mode\": \"native-fork\", \"sourceSessionId\": \"{source_session}\"}}"
            ))
            .await
            .unwrap();
        println!("[fork refusal #{attempt}] {:?}", turn.outcome);
        if let DecisionOutcome::Rejected { rejection, .. } = turn.outcome {
            return rejection;
        }
        assert!(
            !matches!(
                effects(&turn.outcome).as_deref(),
                Some([DecisionEffect::RunRequested { .. }])
            ),
            "a cross-provider fork must not start"
        );
    }
    panic!("the master did not request the fork");
}

async fn validate_and_complete(
    plan: &PlanController,
    live: &Live,
    label: &str,
    task_id: &str,
    run_id: &str,
) {
    let revision = live.task(task_id).spec.revision;
    step(
        plan,
        live,
        &format!("{label} validation"),
        &format!(
            "The task {task_id} (revision {revision}) is Executed by run {run_id}. Run its required validations with request_validation and an empty validationIds list."
        ),
        |e| e.iter().any(|x| matches!(x, DecisionEffect::ValidationRequested { .. })).then_some(()),
    )
    .await;
    let status = live
        .wait_status(
            task_id,
            &[
                TaskStatus::Verified,
                TaskStatus::Failed,
                TaskStatus::Ready,
                TaskStatus::Executed,
            ],
            Duration::from_secs(900),
        )
        .await;
    for job in live.core.store.task_validations(task_id).unwrap() {
        println!(
            "[{label}] validation {} {:?} {:?} {:?}",
            job.contract.id, job.status, job.verdict, job.message
        );
    }
    assert_eq!(status, TaskStatus::Verified, "{label}");
    step(
        plan,
        live,
        &format!("{label} completion"),
        &format!(
            "The task {task_id} (revision {revision}, run {run_id}) passed its validations and is Verified. Propose its completion with propose_completion."
        ),
        |e| {
            e.iter()
                .any(|x| matches!(x, DecisionEffect::CompletionEvaluated { completed: true, .. }))
                .then_some(())
        },
    )
    .await;
    assert_eq!(live.task(task_id).status, TaskStatus::Completed, "{label}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs real provider CLIs (H3 E2E-01)"]
async fn e2e01_draft_review_final() {
    const PLAN_ID: &str = "plan-e2e01";
    let drafter = pick("TELOS_E2E_DRAFT", "claude:haiku");
    let reviewer = pick("TELOS_E2E_REVIEW", "agy:gemini-4-carbon-low");
    let live = Live::open(
        "e2e01",
        &[master(), drafter.clone(), reviewer.clone()],
        false,
        &[("brief.txt", "Looms interlace warp and weft threads.\n")],
    )
    .await;

    // 1. 초안: 비Git `directory` Workspace, 출력 `draft`와 `file` 검증
    let mut draft_template = template(PLAN_ID, &drafter, WorkspaceMode::Directory, "ws-draft");
    draft_template.outputs = vec![file_output("draft", "draft.md")];
    draft_template.validation = vec![file_check("v-draft", "draft")];
    let plan = PlanController::create(
        live.core.plan_deps(),
        plan_settings(draft_template),
        PLAN_ID,
        "Produce a short reviewed note about how looms weave cloth: a draft by one worker, then an independent review that writes the final document.",
        vec![],
    )
    .await
    .unwrap();
    let draft = create_one(
        &plan,
        &live,
        "draft create",
        "Write the file draft.md: a markdown note of three sentences explaining how a loom interlaces warp and weft threads. Write only that file.",
    )
    .await;
    let draft_run = run_to_executed(&plan, &live, "draft run", &draft, FRESH).await;
    let draft_version = live.output(&draft, "draft");
    let draft_text = live.read(&draft_version);
    println!("draft.md: {draft_text:?}");
    assert!(!draft_text.trim().is_empty());
    assert!(
        !live.project.join("draft.md").exists(),
        "the project root is untouched"
    );
    validate_and_complete(&plan, &live, "draft", &draft, &draft_run).await;
    drop(plan);

    // 2. 검토: 다른 Provider, 초안 출력을 입력으로 연결(Producer Task + Output 이름)
    let mut review_template = template(PLAN_ID, &reviewer, WorkspaceMode::Directory, "ws-review");
    review_template.inputs = vec![InputBinding::TaskOutput {
        name: "draft".into(),
        producer_task_id: draft.clone(),
        producer_task_revision: live.task(&draft).spec.revision,
        output_name: "draft".into(),
    }];
    review_template.outputs = vec![file_output("final", "final.md")];
    review_template.validation = vec![file_check("v-final", "final")];
    let plan = PlanController::open(
        live.core.plan_deps(),
        plan_settings(review_template),
        PLAN_ID,
    )
    .unwrap();
    let review = create_one(
        &plan,
        &live,
        "review create",
        "Review the input named draft that you are given, correct any mistakes, and write the improved note to the file final.md with your file writing tool. Write only that file and do not run shell commands.",
    )
    .await;
    // 다른 Provider의 Session 포크는 설명과 함께 거부합니다(E2E-13).
    let draft_session = live.core.store.task_sessions(&draft).unwrap()[0]
        .session_id
        .clone();
    let refused = reject_fork(&plan, &live, &review, &draft_session).await;
    assert_eq!(refused.code, RejectionCode::PermissionDenied, "{refused:?}");
    assert!(refused.message.contains("another provider"), "{refused:?}");
    let review_run = run_to_executed(&plan, &live, "review run", &review, FRESH).await;
    let snapshot = live
        .core
        .store
        .context_snapshot(&review_run)
        .unwrap()
        .unwrap();
    println!(
        "review snapshot: strategy {:?}, fallback {:?}, inputs {:?}",
        snapshot.strategy, snapshot.fallback, snapshot.inputs
    );
    assert!(
        snapshot
            .inputs
            .iter()
            .any(|i| i.version.artifact_id == draft_version.artifact_id
                && i.version.version_id == draft_version.version_id
                && i.producer_task_id.as_deref() == Some(draft.as_str())),
        "the review run is pinned to the draft version"
    );
    let final_version = live.output(&review, "final");
    assert_eq!(final_version.run_id, review_run);
    let final_text = live.read(&final_version);
    println!("final.md: {final_text:?}");
    assert!(final_text.to_lowercase().contains("warp"));
    validate_and_complete(&plan, &live, "review", &review, &review_run).await;
    drop(plan);

    // 3. 같은 Provider라도 Native Fork를 지원하지 않으면(Agy) 기본 Capsule로 대체하고 필수 입력은 그대로 둡니다(E2E-13).
    let mut summary_template = template(PLAN_ID, &reviewer, WorkspaceMode::Directory, "ws-summary");
    summary_template.inputs = vec![InputBinding::TaskOutput {
        name: "final".into(),
        producer_task_id: review.clone(),
        producer_task_revision: live.task(&review).spec.revision,
        output_name: "final".into(),
    }];
    summary_template.outputs = vec![file_output("summary", "summary.md")];
    let plan = PlanController::open(
        live.core.plan_deps(),
        plan_settings(summary_template),
        PLAN_ID,
    )
    .unwrap();
    let summary = create_one(
        &plan,
        &live,
        "summary create",
        "Write a one-sentence summary of the input named final to the file summary.md with your file writing tool. Write only that file and do not run shell commands.",
    )
    .await;
    let review_session = live.core.store.task_sessions(&review).unwrap()[0]
        .session_id
        .clone();
    let fork = format!(r#"{{"mode": "native-fork", "sourceSessionId": "{review_session}"}}"#);
    let summary_run = run_to_executed(&plan, &live, "summary run", &summary, &fork).await;
    let snapshot = live
        .core
        .store
        .context_snapshot(&summary_run)
        .unwrap()
        .unwrap();
    println!(
        "summary snapshot: strategy {:?}, fallback {:?}, inputs {:?}",
        snapshot.strategy, snapshot.fallback, snapshot.inputs
    );
    let fallback = snapshot
        .fallback
        .as_ref()
        .expect("the fork request falls back");
    assert_eq!(fallback.requested, SessionMode::NativeFork);
    assert_eq!(fallback.used, SessionMode::Capsule);
    assert_eq!(snapshot.strategy, SessionMode::Capsule);
    assert!(snapshot.capsule.is_some(), "a default capsule is attached");
    assert!(
        snapshot
            .inputs
            .iter()
            .any(|i| i.version.artifact_id == final_version.artifact_id
                && i.version.version_id == final_version.version_id)
    );
    println!(
        "summary.md: {:?}",
        live.read(&live.output(&summary, "summary"))
    );
    for p in [&drafter, &reviewer] {
        println!("worker provider {}:{}", p.provider, p.model);
    }
    println!(
        "usage records: {}",
        live.core.store.plan_usage(PLAN_ID).unwrap().len()
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs real provider CLIs and cargo (H3 coding path)"]
async fn coding_worktree_command_diff_complete() {
    const PLAN_ID: &str = "plan-code";
    let coder = pick("TELOS_E2E_CODER", "claude:haiku");
    let live = Live::open(
        "e2e-code",
        &[master(), coder.clone()],
        true,
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"calc\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
            ),
            (
                "src/lib.rs",
                "/// Adds two numbers.\npub fn add(a: i32, b: i32) -> i32 {\n    let _ = (a, b);\n    0\n}\n",
            ),
            (
                "tests/add.rs",
                "#[test]\nfn adds() {\n    assert_eq!(calc::add(2, 3), 5);\n    assert_eq!(calc::add(-4, 1), -3);\n}\n",
            ),
            (".gitignore", "target/\n"),
        ],
    )
    .await;
    let mut code_template = template(PLAN_ID, &coder, WorkspaceMode::GitWorktree, "ws-code");
    let mut params = JsonObject::new();
    params.insert("command".into(), serde_json::json!("cargo-test"));
    params.insert("args".into(), serde_json::json!([]));
    code_template.validation = vec![ValidationContract {
        id: "v-test".into(),
        revision: 1,
        kind: ValidationKind::Command,
        required: true,
        target_output_names: vec![DIFF_OUTPUT_NAME.into()],
        parameters: params,
    }];
    let plan = PlanController::create(
        live.core.plan_deps(),
        plan_settings(code_template),
        PLAN_ID,
        "Fix the add function of the calc crate so that its tests pass.",
        vec![],
    )
    .await
    .unwrap();
    let task = create_one(
        &plan,
        &live,
        "code create",
        // 파일 내용을 지시에 넣어, 명령 없이 고치는 Provider(Codex의 Linux Sandbox 등)도 짐작 없이 같은 패치를 만들게 합니다.
        "In src/lib.rs, change the body of the function add so that it returns a + b. Change nothing else and do not run any commands. \
         The file currently contains exactly these five lines: `/// Adds two numbers.`, `pub fn add(a: i32, b: i32) -> i32 {`, \
         `    let _ = (a, b);`, `    0`, `}`.",
    )
    .await;
    let run = run_to_executed(&plan, &live, "code run", &task, FRESH).await;
    let diff = live.output(&task, DIFF_OUTPUT_NAME);
    let diff_text = live.read(&diff);
    println!("diff:\n{diff_text}");
    assert!(diff_text.contains("src/lib.rs"));
    assert!(diff_text.contains("a + b"));
    let original = std::fs::read_to_string(live.project.join("src/lib.rs")).unwrap();
    assert!(
        !original.contains("a + b"),
        "the source branch is untouched"
    );
    validate_and_complete(&plan, &live, "code", &task, &run).await;
    let job = live
        .core
        .store
        .task_validations(&task)
        .unwrap()
        .into_iter()
        .find(|j| j.contract.id == "v-test")
        .unwrap();
    assert_eq!(job.verdict, Some(ValidationVerdict::Passed));
}

/// 개입 목록에 Provider 승인 요청이 나타날 때까지 기다립니다.
async fn wait_provider_request(api: &Phase1Api, plan_id: &str) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    loop {
        let listed = api
            .call(
                &ConnectionScope::Client,
                ApiMethod::InterventionsList,
                serde_json::json!({"planId": plan_id}),
            )
            .await
            .unwrap();
        if let Some(item) = listed["interventions"].as_array().and_then(|items| {
            items
                .iter()
                .find(|i| {
                    i["interventionId"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("provider:"))
                })
                .cloned()
        }) {
            return item;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no provider approval request arrived"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs real provider CLIs (H3 E2E-14)"]
async fn e2e14_worker_approval_routing() {
    const PLAN_ID: &str = "plan-e2e14";
    let worker = pick("TELOS_E2E_APPROVER", "claude:haiku");
    assert_eq!(
        worker.provider, "claude",
        "live approval is a Claude adapter path"
    );
    // Bash를 막지 않고 실행 중 승인을 켭니다. 허용 목록 밖의 Bash 호출은 승인 요청이 됩니다.
    let defaults = LaunchDefaults {
        claude_disallowed_tools: vec!["WebFetch".into(), "WebSearch".into()],
        claude_live_approval: true,
        ..LaunchDefaults::default()
    };
    let live = Live::open_with("e2e14", &[master(), worker.clone()], false, &[], defaults).await;
    let mut approve_template = template(PLAN_ID, &worker, WorkspaceMode::Directory, "ws-approve");
    approve_template.outputs = vec![file_output("result", "result.md")];
    let settings = plan_settings(approve_template);
    let plan = PlanController::create(
        live.core.plan_deps(),
        settings.clone(),
        PLAN_ID,
        "Report the installed git version.",
        vec![],
    )
    .await
    .unwrap();
    let api = Arc::new(Phase1Api::new(
        live.core.clone(),
        fixtures::PROJECT_ID.into(),
        settings,
    ));
    let watch = Phase1Api::watch_provider_approvals(&api);
    let task = create_one(
        &plan,
        &live,
        "approve create",
        "First use the Bash tool to run exactly this command: git --version . Then write the file result.md with your file writing tool. Put the command output in it, or the single word denied if the command was denied. Do nothing else.",
    )
    .await;

    // 1. 사용자 전용(정책의 masterApprovableActions가 빔): 마스터 답은 막히고 사용자의 거부가 전달됩니다.
    let revision = live.task(&task).spec.revision;
    let run = step(
        &plan,
        &live,
        "approve run",
        &format!("The task {task} (revision {revision}) is Ready. Start it now with request_run and exactly this session object: {FRESH}"),
        |e| match e {
            [DecisionEffect::RunRequested { run_id, .. }] if !run_id.is_empty() => Some(run_id.clone()),
            _ => None,
        },
    )
    .await;
    let item = wait_provider_request(&api, PLAN_ID).await;
    println!("provider request: {item}");
    let request_id = item["interventionId"]
        .as_str()
        .unwrap()
        .trim_start_matches("provider:")
        .to_owned();
    let approval_id = item["approvalId"].as_str().unwrap().to_owned();
    let record = live.core.store.approval(&approval_id).unwrap().unwrap();
    assert!(record.user_only);
    assert_eq!(record.run_id.as_deref(), Some(run.as_str()));
    let action = record.action.clone().unwrap();
    assert_eq!(action.action, "command_execution");
    assert!(action.target.contains("git --version"), "{action:?}");
    let mut refused = None;
    for attempt in 1..=3 {
        let turn = plan
            .turn(&format!(
                "The worker asks for approval request {request_id}. Answer it with answer_action and answer allow."
            ))
            .await
            .unwrap();
        println!("[master answer #{attempt}] {:?}", turn.outcome);
        if let DecisionOutcome::Rejected { rejection, .. } = turn.outcome {
            refused = Some(rejection);
            break;
        }
    }
    assert_eq!(refused.unwrap().code, RejectionCode::UserDecisionRequired);
    api.call(
        &ConnectionScope::Client,
        ApiMethod::InterventionsAnswer,
        serde_json::json!({"idempotencyKey": "deny-1", "interventionId": format!("provider:{request_id}"), "answer": {"kind": "approval", "answer": "deny"}}),
    )
    .await
    .unwrap();
    let status = live
        .wait_status(
            &task,
            &[TaskStatus::Executed, TaskStatus::Failed, TaskStatus::Ready],
            Duration::from_secs(600),
        )
        .await;
    if status != TaskStatus::Executed {
        live.dump_run(&run);
    }
    assert_eq!(status, TaskStatus::Executed);
    let record = live.core.store.approval(&approval_id).unwrap().unwrap();
    assert_eq!(record.state, ApprovalState::Denied);
    assert_eq!(record.decided_by, Some(ApprovalActor::User));
    let denied = live.read(&live.output(&task, "result"));
    println!("result.md after deny: {denied:?}");
    assert!(
        !denied.contains("git version"),
        "the denied command must not have run"
    );
    // 같은 요청에 다시 답할 수 없습니다.
    let again = api
        .call(
            &ConnectionScope::Client,
            ApiMethod::InterventionsAnswer,
            serde_json::json!({"idempotencyKey": "deny-2", "interventionId": format!("provider:{request_id}"), "answer": {"kind": "approval", "answer": "allow"}}),
        )
        .await
        .unwrap_err();
    println!("second answer: {again:?}");

    // 2. 정책이 마스터 결정을 허용하면, 요청 도착 때 마스터 Turn이 저절로 시작해 마스터가 답합니다.
    let text = std::fs::read_to_string(&live.host_config).unwrap().replace(
        "masterApprovableActions = []",
        "masterApprovableActions = [\"command_execution\"]",
    );
    std::fs::write(&live.host_config, text).unwrap();
    step(
        &plan,
        &live,
        "approve rework",
        &format!("Send the task {task} (revision {revision}) back with request_rework. The failed run is {run}; the reason is: the command was denied, run it again."),
        |e| e.iter().any(|x| matches!(x, DecisionEffect::ReworkRequested { .. })).then_some(()),
    )
    .await;
    let revision = live.task(&task).spec.revision;
    let second = step(
        &plan,
        &live,
        "approve rerun",
        &format!("The task {task} (revision {revision}) is Ready. Start it now with request_run and exactly this session object: {FRESH}"),
        |e| match e {
            [DecisionEffect::RunRequested { run_id, .. }] if !run_id.is_empty() => Some(run_id.clone()),
            _ => None,
        },
    )
    .await;
    // 마스터가 답하는 대신 사용자에게 물으면 사용자로서 허용하라고 답합니다. 마스터는 그 답을 받아 다시 결정합니다.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    let mut answered = std::collections::HashSet::new();
    let status = loop {
        let status = live.task(&task).status;
        if matches!(
            status,
            TaskStatus::Executed | TaskStatus::Failed | TaskStatus::Ready
        ) || tokio::time::Instant::now() >= deadline
        {
            break status;
        }
        let listed = api
            .call(
                &ConnectionScope::Client,
                ApiMethod::InterventionsList,
                serde_json::json!({"planId": PLAN_ID}),
            )
            .await
            .unwrap();
        for q in listed["interventions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let id = q["interventionId"].as_str().unwrap_or_default().to_owned();
            if q["kind"] == "question" && answered.insert(id.clone()) {
                println!("master asked the user: {q}");
                api.call(
                    &ConnectionScope::Client,
                    ApiMethod::InterventionsAnswer,
                    serde_json::json!({"idempotencyKey": format!("answer-{id}"), "interventionId": id, "answer": {"kind": "text", "text": "The request is still pending and not expired. You decide: answer it now with answer_action allow."}}),
                )
                .await
                .unwrap();
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    if status != TaskStatus::Executed {
        live.dump_run(&second);
        live.dump_plan(PLAN_ID);
    }
    assert_eq!(status, TaskStatus::Executed);
    let record = live
        .core
        .store
        .plan_approvals(PLAN_ID)
        .unwrap()
        .into_iter()
        .find(|a| a.run_id.as_deref() == Some(second.as_str()))
        .expect("the second run asked for approval");
    println!(
        "master decision: {:?} by {:?}",
        record.state, record.decided_by
    );
    assert!(
        matches!(record.decided_by, Some(ApprovalActor::Master { .. })),
        "{record:?}"
    );
    let result = live.read(&live.output(&task, "result"));
    println!("result.md after the master's answer: {result:?}");
    if record.answer == Some(ApprovalAnswer::Allow) {
        assert_eq!(record.state, ApprovalState::Consumed);
        assert!(result.contains("git version"), "{result}");
    }
    watch.abort();
}
