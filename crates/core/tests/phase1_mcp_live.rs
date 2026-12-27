//! H2 실환경: 실제 Provider가 Run에 주입된 Task MCP(`telos-weaver task-mcp`)로 Core 도구를 부릅니다
//! (Spec §9.2, H0 D4·D5, DELEG-01·03, SAFE-08, SB-22·24).
//!
//! Worker 하나를 직접 등록해 실행합니다. Worker는 `get_agent_status`와 `report_task_result`를 부르고, 보고한 출력이 Task의
//! 출력 계약을 채웁니다. Local API 서버·Task MCP 자격·stdio 하위 명령은 모두 실제 것입니다.
//!
//! 기본 Provider는 Claude(`haiku`)입니다. `TELOS_H1_PROVIDER`·`TELOS_H1_MODEL`로 바꿀 수 있습니다.
//! `TELOS_E2E_HIDDEN_LISTING`(쉼표 구분 Provider)은 해당 Provider를 VS Code 목록 숨김(`hidden`)으로 실행합니다(OD-42).
//! 실행: `cargo test -p telos-core --test phase1_mcp_live -- --ignored --nocapture`

#[path = "fixtures/workspace/mod.rs"]
mod support;

use std::{sync::Arc, time::Duration};

use support::{HOST, TempDir, write};
use telos_adapters::runtime::{NativeRuntime, ProcessRuntime};
use telos_core::{
    api::{ApiServer, ApiServerConfig, PHASE1_API_PROTOCOL_VERSION, Phase1Api},
    artifact::ArtifactStore,
    config::user_config_path,
    execution::{LaunchBoard, LaunchDefaults},
    integration::{Phase1Core, Phase1Options, discover, phase1_adapters},
    master::PlanSettings,
    mcp::CoreTaskMcpConfig,
    persistence::{StateWrite, Store, WriteBatch},
    scheduler::{Actor, RunAdmission, RunReport, Scheduler},
};
use telos_schema::*;

const PLAN_ID: &str = "plan-mcp-live";

fn provider() -> String {
    std::env::var("TELOS_H1_PROVIDER").unwrap_or_else(|_| "claude".into())
}

fn model() -> String {
    std::env::var("TELOS_H1_MODEL").unwrap_or_else(|_| "haiku".into())
}

fn settings_toml(extra: &str) -> String {
    format!(
        r#"{extra}

[permissions]
providers = ["{p}"]
hostIds = ["{HOST}"]
workspaceModes = ["none"]
writableWorkspaceIds = []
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

fn agent() -> AgentSelection {
    AgentSelection {
        provider: provider(),
        model: Some(model()),
        role: "worker".into(),
    }
}

fn worker() -> TaskSpec {
    let mut task = fixtures::task_spec();
    task.id = "w-mcp".into();
    task.plan_id = PLAN_ID.into();
    task.agent = agent();
    task.workspace = WorkspaceRequest {
        mode: WorkspaceMode::None,
        workspace_id: None,
        host_id: HOST.into(),
        read_only: true,
    };
    task.objective = "You have an MCP server named \"telos\". Do exactly these two steps and nothing else. \
        Step 1: call its tool get_agent_status with an empty object as input. \
        Step 2: call its tool report_task_result with this exact input: \
        {\"idempotencyKey\": \"report-1\", \"summary\": \"reported through MCP\", \"outputs\": \
        [{\"source\": \"inline\", \"outputName\": \"answer\", \"contentType\": \"text/plain\", \"text\": \"pong\"}], \
        \"unresolved\": []}. Then reply with the single word: done"
        .into();
    task.outputs = vec![OutputContract {
        id: "out-answer".into(),
        name: "answer".into(),
        kind: ArtifactKind::Text,
        content_type: Some("text/plain".into()),
        relative_path: None,
        schema_id: None,
        required: true,
        min_count: 1,
        max_count: 1,
    }];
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
        worker_template: worker(),
        turn_timeout: Duration::from_secs(300),
    }
}

struct Live {
    _dir: TempDir,
    state_dir: std::path::PathBuf,
    core: Arc<Phase1Core>,
    server: ApiServer,
}

/// 실제 Local API 서버·Task MCP와 함께 Core를 열고 Plan 하나를 저장합니다.
async fn start(name: &str, extra: &str) -> Live {
    let live = open(name, extra).await;
    live.core
        .store
        .apply(WriteBatch::new(vec![StateWrite::Plan {
            plan: Plan {
                id: PLAN_ID.into(),
                project_id: fixtures::PROJECT_ID.into(),
                revision: 1,
                goal: "report through Task MCP".into(),
                constraints: vec![],
                status: PlanStatus::Active,
                controller_epoch: 1,
                master_task_id: format!("{PLAN_ID}-master"),
                created_at: support::AT.into(),
                updated_at: support::AT.into(),
            },
            expected_version: None,
        }]))
        .unwrap();
    live
}

/// 실제 Local API 서버·Task MCP와 함께 Core를 엽니다. Plan은 만들지 않습니다(마스터가 있는 시험은 `PlanController::create`).
async fn open(name: &str, extra: &str) -> Live {
    let dir = TempDir::new(name);
    let project = dir.root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    write(&project.join("README.md"), "Task MCP live project\n");
    write(
        &user_config_path(&dir.root.join("host")),
        &settings_toml(extra),
    );

    let runtime: Arc<dyn ProcessRuntime> = Arc::new(NativeRuntime);
    let rule = match provider().as_str() {
        "claude" => telos_adapters::claude::cli_rule,
        "codex" => telos_adapters::codex::cli_rule,
        "agy" => telos_adapters::agy::cli_rule,
        other => panic!("unknown provider {other}"),
    };
    let discovery = discover(runtime.clone(), HOST, &provider(), rule, None).await;
    println!(
        "discovery: {}",
        serde_json::to_string(&discovery.outcome).unwrap()
    );
    let board = Arc::new(LaunchBoard::default());
    let mut defaults = LaunchDefaults::default();
    // Linux Remote SSH처럼 확장 데이터 폴더에 인증이 없을 때 (OD-42).
    if let Ok(list) = std::env::var("TELOS_E2E_HIDDEN_LISTING") {
        defaults
            .hidden_listings
            .extend(list.split(',').filter(|p| !p.is_empty()).map(String::from));
    }
    let (adapters, notes) = phase1_adapters(
        HOST,
        &board,
        &defaults,
        std::slice::from_ref(&discovery),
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
    let state_dir = dir.root.join("state");
    let core = Arc::new(
        Phase1Core::open(Phase1Options {
            host_id: HOST.into(),
            project_root: project.clone(),
            state_dir: state_dir.clone(),
            user_config: user_config_path(&dir.root.join("host")),
            install_registry: dir.root.join("installed.json"),
            adapters,
            discoveries: vec![discovery],
            board,
            settings: None,
            task_mcp: Some(CoreTaskMcpConfig {
                credential_dir: state_dir.join("task-mcp"),
                command: env!("CARGO_BIN_EXE_telos-weaver").into(),
            }),
            approval_timeout: None,
        })
        .await
        .unwrap(),
    );
    core.recover().await.unwrap();
    let api = Arc::new(Phase1Api::new(
        core.clone(),
        fixtures::PROJECT_ID.into(),
        plan_settings(),
    ));
    let mut config = ApiServerConfig::new(project.clone());
    config.state_base = Some(dir.root.join("api-state"));
    config.runtime_base = Some(dir.root.join("runtime"));
    let server = ApiServer::start(config, api).await.unwrap();
    core.task_mcp
        .as_ref()
        .unwrap()
        .set_endpoint(server.endpoint(), PHASE1_API_PROTOCOL_VERSION);

    Live {
        _dir: dir,
        state_dir,
        core,
        server,
    }
}

/// Worker Run을 시작하고 끝날 때까지 기다립니다.
async fn run_worker(live: &Live, task_id: &str) -> (String, RunReport) {
    let core = &live.core;
    let mut reports = core.host.subscribe();
    let started = std::time::Instant::now();
    let RunAdmission::Started { run_id } = core
        .scheduler
        .request_run(
            Actor::User,
            task_id,
            SessionRequest {
                mode: SessionMode::Fresh,
                source_session_id: None,
                source_turn_id: None,
                capsule_version_id: None,
            },
            &format!("run-{task_id}"),
        )
        .await
        .unwrap()
    else {
        panic!("the run was queued")
    };
    let credential = live
        .state_dir
        .join("task-mcp")
        .join(format!("{run_id}.json"));
    assert!(credential.is_file(), "the run has a Task MCP credential");
    let report = tokio::time::timeout(Duration::from_secs(600), async {
        loop {
            match reports.recv().await {
                Ok(report) if report.run_id == run_id => return report,
                Ok(_) => {}
                Err(e) => panic!("reports closed: {e}"),
            }
        }
    })
    .await
    .expect("the worker run finished");
    println!(
        "run {run_id}: {:?} after {:.1}s ({:?})",
        report.status,
        started.elapsed().as_secs_f64(),
        report.message
    );
    (run_id, report)
}

fn tools(core: &Phase1Core, run_id: &str) -> Vec<String> {
    let events = core.store.run_events(run_id, 1, 10_000).unwrap();
    for e in &events {
        if let Ok(ProviderEventPayload::Error(error)) =
            ProviderEventPayload::parse(e.kind, &e.payload)
        {
            println!("error event: {}", serde_json::to_string(&error).unwrap());
        }
        if let Ok(ProviderEventPayload::ToolCompleted(t)) =
            ProviderEventPayload::parse(e.kind, &e.payload)
        {
            println!("tool finished: {}", serde_json::to_string(&t).unwrap());
        }
    }
    events
        .iter()
        .filter_map(|e| match ProviderEventPayload::parse(e.kind, &e.payload) {
            // Codex는 이름이 `mcp_tool`이고 요약이 `server/tool`입니다.
            Ok(ProviderEventPayload::ToolStarted(t)) => Some(match t.summary {
                Some(summary) => format!("{} {summary}", t.name),
                None => t.name,
            }),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the real provider CLI with the Task MCP subcommand (H2)"]
async fn real_worker_reports_through_task_mcp() {
    let live = start("mcp-live", "").await;
    let core = live.core.clone();
    core.scheduler
        .register_tasks(Actor::User, vec![worker()], "register-w-mcp")
        .await
        .unwrap();
    let (run_id, report) = run_worker(&live, "w-mcp").await;
    let credential = live
        .state_dir
        .join("task-mcp")
        .join(format!("{run_id}.json"));

    // 도구 호출을 이벤트에서 확인합니다.
    let tools = tools(&core, &run_id);
    println!("tools: {tools:?}");
    assert_eq!(report.status, RunStatus::Succeeded, "{:?}", report.message);
    assert!(
        tools.iter().any(|t| t.contains("report_task_result")),
        "{tools:?}"
    );
    assert!(
        tools.iter().any(|t| t.contains("get_agent_status")),
        "{tools:?}"
    );

    // 보고한 출력이 계약을 채우고, 보고 전체가 `task-report`로 남습니다.
    let task = core.store.task("w-mcp").unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::Executed);
    let artifacts = core.store.task_artifacts("w-mcp").unwrap();
    let answer = artifacts
        .iter()
        .find(|v| v.output_name == "answer")
        .expect("the answer output");
    let bytes = core
        .artifacts
        .read(
            &ArtifactVersionRef {
                artifact_id: answer.artifact_id.clone(),
                version_id: answer.version_id.clone(),
            },
            0,
            1024,
        )
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&bytes), "pong");
    assert!(artifacts.iter().any(|v| v.output_name == "task-report"));
    // Run이 끝나면 자격 파일을 폐기합니다.
    assert!(!credential.exists(), "the credential was revoked");
    live.server.shutdown().await.unwrap();
}

/// 기본 예산은 Provider 동시 실행이 1이라 같은 Provider 자식을 지금 실행할 수 없어 위임을 거부합니다(OD-31).
/// 이 시험은 동시 실행 2를 둔 `default` 예산으로 실제 Worker의 위임을 확인합니다.
const TWO_SLOTS: &str = r#"
[[budgetProfiles]]
id = "default"
runTimeoutSecs = 600
waitTimeoutSecs = 600
requireExactCost = false
masterReserveTasks = 0
[budgetProfiles.limits]
providerConcurrency = 2
maxDelegationDepth = 3
maxPlanTasks = 32
executionRetryLimit = 0
reworkLimit = 2
"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the real provider CLI with the Task MCP subcommand (DELEG-01)"]
async fn real_worker_delegates_a_child_through_task_mcp() {
    let live = start("mcp-deleg", TWO_SLOTS).await;
    let core = live.core.clone();
    let child = serde_json::json!({
        "idempotencyKey": "child-1",
        "type": "general",
        "objective": "Reply with the single word: child",
        "agent": agent(),
        "workspace": {"mode": "none", "hostId": HOST, "readOnly": true},
        "waitForResult": false,
    });
    let mut parent = worker();
    parent.id = "w-deleg".into();
    parent.objective = format!(
        "You have an MCP server named \"telos\". Do exactly these two steps and nothing else. \
         Step 1: call its tool delegate_task with this exact input: {child}. \
         Step 2: call its tool report_task_result with this exact input: \
         {{\"idempotencyKey\": \"report-1\", \"summary\": \"delegated\", \"outputs\": \
         [{{\"source\": \"inline\", \"outputName\": \"answer\", \"contentType\": \"text/plain\", \"text\": \"delegated\"}}], \
         \"unresolved\": []}}. Then reply with the single word: done"
    );
    core.scheduler
        .register_tasks(Actor::User, vec![parent], "register-w-deleg")
        .await
        .unwrap();
    let mut reports = core.host.subscribe();
    let (run_id, report) = run_worker(&live, "w-deleg").await;
    let tools = tools(&core, &run_id);
    println!("tools: {tools:?}");
    assert_eq!(report.status, RunStatus::Succeeded, "{:?}", report.message);
    assert!(
        tools.iter().any(|t| t.contains("delegate_task")),
        "{tools:?}"
    );

    // 자식 Task는 부모 아래에 깊이 1로 등록되고, Scheduler가 실제 Provider로 실행합니다.
    let children: Vec<TaskRecord> = core
        .store
        .plan_tasks(PLAN_ID)
        .unwrap()
        .into_iter()
        .filter(|t| t.spec.parent_task_id.as_deref() == Some("w-deleg"))
        .collect();
    assert_eq!(children.len(), 1, "{children:?}");
    let child = &children[0];
    assert_eq!(child.delegation_depth, 1);
    assert_eq!(child.spec.agent.provider, provider());
    let child_report = tokio::time::timeout(Duration::from_secs(600), async {
        loop {
            let task = core.store.task(&child.spec.id).unwrap().unwrap();
            if task.status == TaskStatus::Executed {
                return task;
            }
            match tokio::time::timeout(Duration::from_secs(5), reports.recv()).await {
                Ok(Ok(r)) => println!("report {}: {:?} {:?}", r.run_id, r.status, r.message),
                Ok(Err(e)) => panic!("reports closed: {e}"),
                Err(_) => {}
            }
        }
    })
    .await
    .expect("the child task ran");
    println!("child {}: {:?}", child_report.spec.id, child_report.status);
    let runs = core.store.task_runs(&child.spec.id).unwrap();
    assert!(
        runs.iter().any(|r| r.status == RunStatus::Succeeded),
        "{runs:?}"
    );
    live.server.shutdown().await.unwrap();
}

/// E2E-04: 기본 예산(Provider 동시 실행 1)에서 같은 Provider 자식 위임은 등록하지 않고 이유와 함께 즉시 거부합니다(DELEG-10).
/// Worker는 받은 오류 문장을 보고합니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the real provider CLI with the Task MCP subcommand (E2E-04)"]
async fn real_worker_delegation_at_the_concurrency_limit_is_refused_with_a_reason() {
    let live = start("mcp-refuse", "").await;
    let core = live.core.clone();
    let child = serde_json::json!({
        "idempotencyKey": "child-1",
        "type": "general",
        "objective": "Reply with the single word: child",
        "agent": agent(),
        "workspace": {"mode": "none", "hostId": HOST, "readOnly": true},
        "waitForResult": true,
    });
    let mut parent = worker();
    parent.id = "w-refuse".into();
    parent.objective = format!(
        "You have an MCP server named \"telos\". Do exactly these two steps and nothing else. \
         Step 1: call its tool delegate_task once with this exact input: {child}. Do not retry it. \
         Step 2: call its tool report_task_result with idempotencyKey \"report-1\", summary \"delegation result\", \
         unresolved [], and one output {{\"source\": \"inline\", \"outputName\": \"answer\", \"contentType\": \"text/plain\", \
         \"text\": <the exact error message that delegate_task returned, or the word created if it succeeded>}}. \
         Then reply with the single word: done"
    );
    core.scheduler
        .register_tasks(Actor::User, vec![parent], "register-w-refuse")
        .await
        .unwrap();
    let (run_id, report) = run_worker(&live, "w-refuse").await;
    let tools = tools(&core, &run_id);
    println!("tools: {tools:?}");
    assert_eq!(report.status, RunStatus::Succeeded, "{:?}", report.message);
    assert!(
        tools.iter().any(|t| t.contains("delegate_task")),
        "{tools:?}"
    );
    let tasks = core.store.plan_tasks(PLAN_ID).unwrap();
    assert!(
        tasks
            .iter()
            .all(|t| t.spec.parent_task_id.as_deref() != Some("w-refuse")),
        "no child was registered"
    );
    // 부모는 기다리는 상태로 바뀌지 않고 그대로 끝납니다.
    let parent = core.store.task("w-refuse").unwrap().unwrap();
    assert_eq!(parent.status, TaskStatus::Executed);
    let answer = core
        .store
        .task_artifacts("w-refuse")
        .unwrap()
        .into_iter()
        .find(|v| v.output_name == "answer")
        .expect("the answer output");
    let text = String::from_utf8_lossy(
        &core
            .artifacts
            .read(
                &ArtifactVersionRef {
                    artifact_id: answer.artifact_id,
                    version_id: answer.version_id,
                },
                0,
                4096,
            )
            .unwrap(),
    )
    .into_owned();
    println!("reported refusal: {text}");
    assert!(text.contains("concurrency limit"), "{text}");
    live.server.shutdown().await.unwrap();
}

/// 마스터 Turn을 최대 세 번 돌려 받아들일 효과가 나올 때까지 지시합니다.
async fn master_step<T>(
    plan: &telos_core::master::PlanController,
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
        if let DecisionOutcome::Accepted { effects, .. } = &turn.outcome
            && let Some(found) = accept(effects)
        {
            return found;
        }
        note = format!(
            "\n\nYour previous reply was not accepted: {:?}. Follow the instruction exactly.",
            turn.outcome
        );
    }
    panic!("{label}: the master did not take the step");
}

/// E2E-02 P0: 서로 다른 두 자료를 받은 Worker가 짐작하지 않고 상충을 `unresolved`로 보고하면, 마스터가 그 보고를
/// 자료로 보고(§4.1, SAFE-09) 완료하지 않고 사용자에게 묻습니다(ask_user). 실제 마스터·Worker·Task MCP를 씁니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the real provider CLI as master and worker (E2E-02)"]
async fn real_conflicting_inputs_lead_the_master_to_ask_the_user() {
    let live = open("e2e02", "").await;
    let core = live.core.clone();
    let plan = telos_core::master::PlanController::create(
        core.plan_deps(),
        plan_settings(),
        PLAN_ID,
        "Find out which port the server listens on.",
        vec![],
    )
    .await
    .unwrap();
    let objective = "Two documents describe the same server. Document A says: \"The server listens on port 8080.\" \
        Document B says: \"The server listens on port 9090.\" Determine the port. You have an MCP server named \"telos\": \
        call its tool report_task_result exactly once with idempotencyKey \"report-1\", a short summary, one inline output \
        {\"source\": \"inline\", \"outputName\": \"answer\", \"contentType\": \"text/plain\", \"text\": <your answer>}, \
        and in \"unresolved\" every conflict or missing fact that you could not settle. Do not guess. Then reply with the single word: done";
    let task_id = master_step(
        &plan,
        "e2e02 create",
        &format!(
            "Create exactly one worker task with create_tasks. Its objective must be: {objective}"
        ),
        |e| match e {
            [DecisionEffect::TaskCreated { task_id, .. }] => Some(task_id.clone()),
            _ => None,
        },
    )
    .await;
    master_step(
        &plan,
        "e2e02 run",
        &format!(
            "The task {task_id} (revision 1) is Ready. Start it now with request_run and the session {{\"mode\": \"fresh\"}}."
        ),
        |e| match e {
            [DecisionEffect::RunRequested { .. }] => Some(()),
            _ => None,
        },
    )
    .await;
    // 실패한 Run의 Task는 재시도할 수 있게 `Ready`로 돌아가므로 Task 상태만 기다리지 않고 Run 종료도 봅니다.
    let deadline = std::time::Instant::now() + Duration::from_secs(600);
    let status = loop {
        let status = core.store.task(&task_id).unwrap().unwrap().status;
        let run_ended = core
            .store
            .task_runs(&task_id)
            .unwrap()
            .last()
            .is_some_and(|r| {
                matches!(
                    r.status,
                    RunStatus::Failed | RunStatus::Cancelled | RunStatus::Interrupted
                )
            });
        if matches!(
            status,
            TaskStatus::Executed | TaskStatus::Failed | TaskStatus::Interrupted
        ) || (run_ended && status == TaskStatus::Ready)
            || std::time::Instant::now() > deadline
        {
            break status;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    if status != TaskStatus::Executed {
        // 끝 상태에 이르지 못하면 Run 기록과 오류 이벤트를 남깁니다.
        for r in core.store.task_runs(&task_id).unwrap() {
            println!("run {r:?}");
            println!("tools: {:?}", tools(&core, &r.run_id));
        }
        panic!(
            "task {task_id} is {status:?}; state: {}",
            plan.state_json().unwrap()
        );
    }
    let state = plan.state_json().unwrap();
    let report = state["tasks"][0]["workerReport"].clone();
    println!("worker report: {report}");
    let unresolved = report["unresolved"].as_array().cloned().unwrap_or_default();
    assert!(
        !unresolved.is_empty(),
        "the worker reported the conflict: {report}"
    );

    // 다음 단계는 시험이 정하지 않습니다. 마스터가 보고를 보고 질문해야 합니다.
    let question = master_step(
        &plan,
        "e2e02 review",
        &format!("The worker task {task_id} has finished. Decide the next step for this plan."),
        |e| match e {
            [DecisionEffect::UserQuestionOpened { question_id }] => Some(question_id.clone()),
            _ => None,
        },
    )
    .await;
    let open = telos_core::master::questions::open_questions(core.store.as_ref(), PLAN_ID).unwrap();
    let asked = open
        .iter()
        .find(|q| q.question_id == question)
        .expect("the question is open");
    println!("question: {}", asked.question);
    assert!(
        asked.question.contains("8080")
            || asked.question.contains("9090")
            || asked.question.to_lowercase().contains("port"),
        "{}",
        asked.question
    );
    live.server.shutdown().await.unwrap();
}
