//! H2 실환경: 실제 Provider가 Run에 주입된 Task MCP(`telos-weaver task-mcp`)로 Core 도구를 부릅니다
//! (Spec §9.2, H0 D4·D5, DELEG-01·03, SAFE-08, SB-22·24).
//!
//! Worker 하나를 직접 등록해 실행합니다. Worker는 `get_agent_status`와 `report_task_result`를 부르고, 보고한 출력이 Task의
//! 출력 계약을 채웁니다. Local API 서버·Task MCP 자격·stdio 하위 명령은 모두 실제 것입니다.
//!
//! 기본 Provider는 Claude(`haiku`)입니다. `TELOS_H1_PROVIDER`·`TELOS_H1_MODEL`로 바꿀 수 있습니다.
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
    scheduler::{Actor, RunAdmission, Scheduler},
};
use telos_schema::*;

const PLAN_ID: &str = "plan-mcp-live";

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

fn worker() -> TaskSpec {
    let mut task = fixtures::task_spec();
    task.id = "w-mcp".into();
    task.plan_id = PLAN_ID.into();
    task.agent = AgentSelection {
        provider: provider(),
        model: Some(model()),
        role: "worker".into(),
    };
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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the real provider CLI with the Task MCP subcommand (H2)"]
async fn real_worker_reports_through_task_mcp() {
    let dir = TempDir::new("mcp-live");
    let project = dir.root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    write(&project.join("README.md"), "Task MCP live project\n");
    write(&user_config_path(&dir.root.join("host")), &settings_toml());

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
    let (adapters, notes) = phase1_adapters(
        HOST,
        &board,
        &LaunchDefaults::default(),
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

    core.store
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
    core.scheduler
        .register_tasks(Actor::User, vec![worker()], "register-w-mcp")
        .await
        .unwrap();
    let mut reports = core.host.subscribe();
    let started = std::time::Instant::now();
    let RunAdmission::Started { run_id } = core
        .scheduler
        .request_run(
            Actor::User,
            "w-mcp",
            SessionRequest {
                mode: SessionMode::Fresh,
                source_session_id: None,
                source_turn_id: None,
                capsule_version_id: None,
            },
            "run-w-mcp",
        )
        .await
        .unwrap()
    else {
        panic!("the run was queued")
    };
    let credential = state_dir.join("task-mcp").join(format!("{run_id}.json"));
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

    // 도구 호출을 이벤트에서 확인합니다.
    let events = core.store.run_events(&run_id, 1, 10_000).unwrap();
    let tools: Vec<String> = events
        .iter()
        .filter_map(|e| match ProviderEventPayload::parse(e.kind, &e.payload) {
            Ok(ProviderEventPayload::ToolStarted(t)) => Some(t.name),
            _ => None,
        })
        .collect();
    println!("tools: {tools:?}");
    for e in &events {
        if let Ok(ProviderEventPayload::Error(error)) =
            ProviderEventPayload::parse(e.kind, &e.payload)
        {
            println!("error event: {}", serde_json::to_string(&error).unwrap());
        }
    }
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
    server.shutdown().await.unwrap();
}
