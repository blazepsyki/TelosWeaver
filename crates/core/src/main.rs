//! TelosWeaver Core Daemon 진입점 (REQ-011, G1, Phase 1 H0 D13).
//!
//! - `serve`: Phase 1 Core(저장소·Scheduler·마스터·Task MCP, Local API `1.0`)를 엽니다.
//! - `serve --policy <file>`: Phase 0 운영자 정책으로 직접 Run을 실행합니다(Local API `0.2`, Phase 0 기준선 시험용).
//! - `task-mcp`: Provider가 띄우는 stdio Task MCP 서버입니다. 자격 파일 경로를 환경 변수로 받습니다 (§9.2).
use std::{collections::HashMap, path::PathBuf, process::ExitCode, time::Duration};
use telos_core::{
    api::{ApiServer, ApiServerConfig},
    integration::Phase0Execution,
};
use telos_schema::CliDiscoveryOutcome;

const USAGE: &str = "usage: telos-weaver serve --project-root <path> --project-id <id> --host-id <id> [--policy <file>] | telos-weaver task-mcp";

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("telos-weaver: {message}");
            ExitCode::FAILURE
        }
    }
}
async fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("--version" | "-V") => {
            println!("{} {}", telos_core::SERVICE_ID, env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("serve") => {}
        Some(telos_core::mcp::TASK_MCP_SUBCOMMAND) => {
            return telos_core::mcp::stdio::run()
                .await
                .map_err(|e| format!("task MCP stopped: {e}"));
        }
        _ => return Err(USAGE.into()),
    }
    let mut options = HashMap::new();
    while let Some(flag) = args.next() {
        let flag = flag.to_str().ok_or("option name must be UTF-8")?;
        if !["--project-root", "--project-id", "--host-id", "--policy"].contains(&flag) {
            return Err("unknown option".into());
        }
        let value = args.next().ok_or("missing option value")?;
        if options.insert(flag.to_owned(), value).is_some() {
            return Err("duplicate option".into());
        }
    }
    let project_root = PathBuf::from(
        options
            .remove("--project-root")
            .ok_or("project root is required")?,
    );
    let project_id = options
        .remove("--project-id")
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.is_empty())
        .ok_or("project ID is required")?;
    let host_id = options
        .remove("--host-id")
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.is_empty())
        .ok_or("host ID is required")?;
    let Some(policy) = options.remove("--policy").map(PathBuf::from) else {
        return serve_phase1(project_root, project_id, host_id).await;
    };
    let policy = Some(policy);
    let execution = Phase0Execution::build(project_id, host_id, policy.as_deref()).await?;
    for discovery in &execution.discoveries {
        match &discovery.outcome {
            CliDiscoveryOutcome::Found { cli } => println!(
                "{}: {} {} ({:?})",
                telos_core::SERVICE_ID,
                discovery.provider_id,
                cli.cli_version,
                cli.source
            ),
            CliDiscoveryOutcome::Unavailable { failure, .. } => println!(
                "{}: {} unavailable ({failure:?})",
                telos_core::SERVICE_ID,
                discovery.provider_id
            ),
        }
    }
    for note in &execution.notes {
        println!("{}: {note}", telos_core::SERVICE_ID);
    }
    let server = ApiServer::start(
        ApiServerConfig::new(project_root),
        execution.supervisor.clone(),
    )
    .await
    .map_err(|_| "Local API startup failed")?;
    // RN Fork (Spec v1.5.1 §12.5): optional; Core runs either way and reports it as `rn` in core.health.
    let rn = execution.start_rn(server.token_path()).await;
    let rn_state = rn.component();
    println!(
        "{}: rn {:?} ({})",
        telos_core::SERVICE_ID,
        rn_state.status,
        rn_state.detail.unwrap_or_default()
    );
    match &execution.policy_revision {
        Some(revision) => println!(
            "{}: Local API ready (policy {revision})",
            telos_core::SERVICE_ID
        ),
        None => println!(
            "{}: Local API ready (execution unavailable)",
            telos_core::SERVICE_ID
        ),
    }
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .map_err(|_| "shutdown signal setup failed")?;
        tokio::select! {result=tokio::signal::ctrl_c()=>result.map_err(|_|"shutdown signal failed")?,_=terminate.recv()=>{}}
    }
    #[cfg(windows)]
    tokio::signal::ctrl_c()
        .await
        .map_err(|_| "shutdown signal failed")?;
    // 연결부터 닫아 새 Run을 받지 않은 뒤, 활성 Run의 취소와 실제 종료를 확인합니다.
    let closed = server.shutdown().await;
    let report = execution.shutdown(Duration::from_secs(15)).await;
    rn.shutdown().await;
    if !report.unconfirmed.is_empty() {
        return Err(format!(
            "{} run(s) did not confirm termination",
            report.unconfirmed.len()
        ));
    }
    closed.map_err(|_| "Local API shutdown failed".into())
}

async fn wait_for_shutdown() -> Result<(), String> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .map_err(|_| "shutdown signal setup failed")?;
        tokio::select! {result=tokio::signal::ctrl_c()=>result.map_err(|_|"shutdown signal failed")?,_=terminate.recv()=>{}}
    }
    #[cfg(windows)]
    tokio::signal::ctrl_c()
        .await
        .map_err(|_| "shutdown signal failed")?;
    Ok(())
}

async fn serve_phase1(
    project_root: PathBuf,
    project_id: String,
    host_id: String,
) -> Result<(), String> {
    let daemon =
        telos_core::integration::Phase1Daemon::start(telos_core::integration::DaemonOptions {
            project_root,
            project_id,
            host_id,
            state_base: None,
            config_home: None,
            command: None,
        })
        .await?;
    for discovery in &daemon.discoveries {
        match &discovery.outcome {
            CliDiscoveryOutcome::Found { cli } => println!(
                "{}: {} {} ({:?})",
                telos_core::SERVICE_ID,
                discovery.provider_id,
                cli.cli_version,
                cli.source
            ),
            CliDiscoveryOutcome::Unavailable { failure, .. } => println!(
                "{}: {} unavailable ({failure:?})",
                telos_core::SERVICE_ID,
                discovery.provider_id
            ),
        }
    }
    for note in &daemon.notes {
        println!("{}: {note}", telos_core::SERVICE_ID);
    }
    println!(
        "{}: Local API ready (phase 1, protocol {})",
        telos_core::SERVICE_ID,
        telos_core::api::PHASE1_API_PROTOCOL_VERSION
    );
    wait_for_shutdown().await?;
    let unconfirmed = daemon.shutdown(Duration::from_secs(15)).await?;
    if !unconfirmed.is_empty() {
        return Err(format!(
            "{} run(s) did not confirm termination",
            unconfirmed.len()
        ));
    }
    Ok(())
}
