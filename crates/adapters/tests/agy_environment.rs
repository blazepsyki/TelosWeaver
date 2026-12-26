//! Antigravity (`agy`) 실환경 시험 (PH0-AGY·PH1-AGY, PROV-01~09·FORK-POC-01·AGY-DATA-01~05·DEC-08·AGENT-05, P2~P5, A1~A5).
//!
//! 실제 CLI를 실행하고 사용자 계정의 사용량을 쓰므로 기본 실행에서 제외합니다(`#[ignore]`).
//! 실행 조건(배정표 §6, H0 D10): 가벼운 시험 모델(`TELOS_AGY_MODEL`, 기본 `gemini-4-carbon-low`), `--effort low`,
//! 저장소 밖 일회용 폴더, 시험이 만든 대화 파일(`brain/<id>`, `conversations/<id>.db*`)과 요약 원본·색인
//! (`jetbox_summaries_proto.pb`, `conversation_summaries.db`, `cache/last_conversations.json`)은 각 시험 끝에서 즉시 정리합니다 (H0 D15, A4).
//!
//! ```text
//! cargo test -p telos-adapters --test agy_environment -- --ignored --test-threads=1 --nocapture
//! ```

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use futures::StreamExt;
use telos_adapters::{
    AdapterError, AgentAdapter, AgyAdapter,
    agy::{AgyVsCodeListing, mcp::PLUGIN_NAME},
    runtime::NativeRuntime,
};
use telos_schema::{
    CapabilityState, FailureKind, ProcessTermination, ProviderEvent, ProviderEventKind,
    ProviderEventPayload, RunContext, RunTermination, SessionMode, TaskMcpBinding, ToolOutcome,
    TurnStatus, capability_keys, check_run_events, fixtures,
};

fn home_dir() -> PathBuf {
    PathBuf::from(
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .expect("home directory"),
    )
}

fn executable() -> PathBuf {
    if let Some(explicit) = std::env::var_os("TELOS_AGY_CLI") {
        return PathBuf::from(explicit);
    }
    let bin = if cfg!(windows) { "agy.exe" } else { "agy" };
    home_dir().join(".gemini/bin").join(bin)
}

/// 설치된 CLI가 지금 보고하는 버전입니다(모델 호출 없음). 시험이 버전 문자열을 고정하지 않습니다.
fn cli_version() -> String {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION
        .get_or_init(|| {
            let output = std::process::Command::new(executable())
                .arg("--version")
                .output()
                .expect("run --version");
            let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            println!("agy-cli-version: {version}");
            version
        })
        .clone()
}

/// 가벼운 실환경 시험 모델입니다 (H0 D10). `TELOS_AGY_MODEL`로 바꿀 수 있습니다.
fn test_model() -> String {
    std::env::var("TELOS_AGY_MODEL").unwrap_or_else(|_| "gemini-4-carbon-low".into())
}

fn workdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("telos-agy-env").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let canonical = dir.canonicalize().unwrap_or(dir);
    match canonical.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => canonical,
    }
}

/// Core 상태 디렉터리 역할을 하는 폴더입니다. Workspace(작업 폴더) 밖에 둡니다.
fn state_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("telos-agy-env-state").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let canonical = dir.canonicalize().unwrap_or(dir);
    match canonical.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => canonical,
    }
}

/// 확장 데이터 디렉터리(`~/.gemini/antigravity`)에 Headless CLI 인증 상태가 있는지 확인합니다.
///
/// Windows 로컬에서는 OS 자격 증명 저장소와 `antigravity/jetski_state.pbtxt`가 함께 존재하지만,
/// Linux Remote SSH(`psyki-nas`)에서는 `agy`가 SSH 세션을 감지해 디렉터리별 파일 토큰
/// (`<app_data_dir>/antigravity-oauth-token` + `jetski_state.pbtxt`)을 쓰며,
/// VS Code 원격 확장은 토큰을 메모리 gRPC로만 넘겨 `antigravity/`에는 CLI 토큰 파일이 없고
/// `antigravity-cli/`에만 CLI 로그인 토큰이 존재합니다 (AGY-DATA-02 Linux 관찰).
fn extension_dir_has_cli_auth() -> bool {
    let ext_dir = home_dir().join(".gemini/antigravity");
    let has_state = ext_dir.join("jetski_state.pbtxt").exists();
    if cfg!(windows) {
        has_state
    } else {
        has_state && ext_dir.join("antigravity-oauth-token").exists()
    }
}

fn adapter(name: &str, prompt: &str, mode: Option<&str>) -> AgyAdapter {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let cwd = workdir(name);
    let configured = AgyAdapter::with_disable_slash_commands(
        executable(),
        cli_version(),
        host_id,
        Arc::new(NativeRuntime),
        Duration::from_secs(2),
        cwd.clone(),
        prompt.into(),
        Some(test_model()),
        Some("low".into()),
        mode.map(str::to_owned),
        true,
        vec![cwd],
        vec![],
    );
    if extension_dir_has_cli_auth() {
        configured
    } else {
        configured.with_default_cli_data_dir()
    }
}

fn context(run_id: &str) -> RunContext {
    let mut context = fixtures::run_context(&fixtures::task_spec());
    context.run_id = run_id.into();
    context.idempotency_key = format!("{run_id}:start");
    context
}

/// 시험이 생성한 임시 대화 파일(`brain/<id>`, `conversations/<id>.db*`)과 요약 원본·색인
/// (`jetbox_summaries_proto.pb`, `conversation_summaries.db`, `cache/last_conversations.json`)에서
/// 해당 `session_id` 항목만 정리합니다 (H0 D15, A4). 기존 사용자 대화는 절대 건드리지 않습니다.
fn cleanup_session(session_id: &str) {
    if session_id.is_empty() || session_id.contains(['/', '\\', '.']) {
        return;
    }
    let home = home_dir();
    let mut removed = Vec::new();
    for dir_name in ["antigravity", "antigravity-cli"] {
        let base = home.join(".gemini").join(dir_name);
        let brain = base.join("brain").join(session_id);
        if brain.exists() && std::fs::remove_dir_all(&brain).is_ok() {
            removed.push(format!("{dir_name}/brain/{session_id}"));
        }
        for ext in ["db", "db-wal", "db-shm", "pb"] {
            let conv = base
                .join("conversations")
                .join(format!("{session_id}.{ext}"));
            if conv.exists() && std::fs::remove_file(&conv).is_ok() {
                removed.push(format!("{dir_name}/conversations/{session_id}.{ext}"));
            }
        }
    }
    let summary_cleaned = cleanup_session_from_summaries(&home, session_id);
    println!("agy-cleanup: {session_id} removed={removed:?} summaries={summary_cleaned}");
}

/// `jetbox_summaries_proto.pb`·`conversation_summaries.db`·`cache/last_conversations.json`에서
/// 지정한 `session_id` 한 건만 제거합니다 (H0 D15, A4). 다른 대화 항목은 원래 바이트 그대로 보존합니다.
fn cleanup_session_from_summaries(home: &Path, session_id: &str) -> String {
    let script = r#"
import json, os, pathlib, sqlite3, sys

def varint(b, i):
    r = s = 0
    while True:
        x = b[i]; i += 1; r |= (x & 0x7F) << s; s += 7
        if x < 0x80: return r, i

def fields(b):
    i = 0
    while i < len(b):
        start = i
        key, i = varint(b, i); fn, wt = key >> 3, key & 7
        if wt == 0: v, i = varint(b, i)
        elif wt == 1: v = b[i:i+8]; i += 8
        elif wt == 2:
            n, i = varint(b, i); v = b[i:i+n]; i += n
        elif wt == 5: v = b[i:i+4]; i += 4
        else: raise ValueError(f"wire type {wt} at {start}")
        yield fn, wt, v, b[start:i]

g = pathlib.Path(sys.argv[1]) / ".gemini"
target = sys.argv[2]
report = []
for d in ("antigravity", "antigravity-cli"):
    base = g / d
    pb = base / "jetbox_summaries_proto.pb"
    db = base / "conversation_summaries.db"
    lc = base / "cache" / "last_conversations.json"
    pb_dropped = db_dropped = lc_dropped = 0
    if pb.exists():
        raw_bytes = pb.read_bytes()
        keep = []
        for fn, wt, v, raw in fields(raw_bytes):
            cid = next((x.decode("utf-8", "ignore") for f, w, x, _ in fields(v) if f == 1), None)
            if cid == target:
                pb_dropped += 1
            else:
                keep.append(raw)
        if pb_dropped:
            tmp = pb.with_suffix(".pb.telos-tmp")
            tmp.write_bytes(b"".join(keep))
            os.replace(tmp, pb)
    if lc.exists():
        lcj = json.loads(lc.read_text(encoding="utf-8"))
        drop_keys = [k for k, v in lcj.items() if v == target]
        if drop_keys:
            for k in drop_keys:
                del lcj[k]
            lc_dropped = len(drop_keys)
            tmp = lc.with_suffix(".json.telos-tmp")
            tmp.write_text(json.dumps(lcj), encoding="utf-8")
            os.replace(tmp, lc)
    if db.exists():
        con = sqlite3.connect(str(db), timeout=10)
        tables = {r[0] for r in con.execute("SELECT name FROM sqlite_master")}
        with con:
            if "conversation_summaries" in tables:
                db_dropped = con.execute(
                    "DELETE FROM conversation_summaries WHERE conversation_id = ?",
                    (target,),
                ).rowcount
            if "conversations_fts" in tables:
                con.execute(
                    "DELETE FROM conversations_fts WHERE conversation_id = ?",
                    (target,),
                )
        con.close()
    if pb_dropped or db_dropped or lc_dropped:
        report.append(f"{d}(pb={pb_dropped},db={db_dropped},lc={lc_dropped})")
print(",".join(report) if report else "none")
"#;
    let python_bins = if cfg!(windows) {
        ["python", "python3"]
    } else {
        ["python3", "python"]
    };
    for bin in python_bins {
        if let Ok(output) = std::process::Command::new(bin)
            .args([
                "-B",
                "-c",
                script,
                home.to_str().expect("utf-8 home path"),
                session_id,
            ])
            .output()
            && output.status.success()
        {
            return String::from_utf8_lossy(&output.stdout).trim().to_owned();
        }
    }
    "python-unavailable".into()
}

async fn run(adapter: &AgyAdapter, context: &RunContext) -> Vec<ProviderEvent> {
    adapter
        .start_run(&fixtures::task_spec(), context)
        .await
        .unwrap();
    let events: Vec<_> = tokio::time::timeout(
        Duration::from_secs(180),
        adapter
            .events(&context.run_id, 0)
            .map(Result::unwrap)
            .collect(),
    )
    .await
    .expect("run finishes");
    report(&events);
    events
}

fn report(events: &[ProviderEvent]) {
    if let Some(id) = session_id(events) {
        println!("agy-session: {id}");
    }
    for event in events {
        println!(
            "  {:>2} {:?} {}",
            event.sequence,
            event.kind,
            serde_json::Value::Object(event.payload.clone())
        );
    }
}

fn session_id(events: &[ProviderEvent]) -> Option<String> {
    events.iter().find_map(|e| e.native_session_id.clone())
}

fn payloads(events: &[ProviderEvent]) -> Vec<ProviderEventPayload> {
    events
        .iter()
        .map(|e| ProviderEventPayload::parse(e.kind, &e.payload).unwrap())
        .collect()
}

fn text(events: &[ProviderEvent]) -> String {
    payloads(events)
        .into_iter()
        .filter_map(|p| match p {
            ProviderEventPayload::TextDelta(t) => Some(t.text),
            _ => None,
        })
        .collect()
}

fn turn_status(events: &[ProviderEvent]) -> Option<TurnStatus> {
    payloads(events).into_iter().find_map(|p| match p {
        ProviderEventPayload::TurnFinished(t) => Some(t.status),
        _ => None,
    })
}

fn exit(events: &[ProviderEvent]) -> telos_schema::ProcessExitedPayload {
    match payloads(events).pop() {
        Some(ProviderEventPayload::ProcessExited(exit)) => exit,
        other => panic!("last event is not process_exited: {other:?}"),
    }
}

/// PROV-01·AGY-DATA-01: 설치된 VS Code 확장에서 공통 탐지로 CLI를 찾고 `--app_data_dir=antigravity` 수용을 확인합니다.
#[tokio::test]
#[ignore = "reads the local VS Code extensions folder and runs agy --version"]
async fn env_discovery_and_data_dir_option() {
    use telos_adapters::{CliDiscoverer, DiscoveryRequest, NativeCliDiscoverer};
    use telos_schema::{BinaryLocation, CliSource, ExtensionResolution};

    let home = home_dir();
    let (host_id, platform, roots) = if cfg!(windows) {
        (
            "windows-local",
            "win32-x64",
            vec![home.join(".vscode/extensions")],
        )
    } else {
        (
            "psyki-nas",
            "linux-x64",
            vec![
                home.join(".vscode-server/extensions"),
                home.join(".vscode/extensions"),
            ],
        )
    };
    let rule = AgyAdapter::cli_rule(platform).unwrap();
    let request = DiscoveryRequest {
        host_id: host_id.into(),
        target_platform: platform.into(),
        explicit_path: None,
        extension_roots: roots,
        home_dir: home,
        path_env: None,
        checked_at: "2026-10-25T00:00:00Z".into(),
    };
    let runtime = Arc::new(NativeRuntime);
    let discovery = NativeCliDiscoverer::new(runtime.clone())
        .discover("agy", &rule, &request)
        .await;
    println!("{}", serde_json::to_string_pretty(&discovery).unwrap());
    let cli = discovery.found().expect("Antigravity CLI is discovered");
    assert_eq!(cli.source, CliSource::Extension);
    assert_eq!(cli.location, BinaryLocation::ManagedPath);
    assert!(!cli.cli_version.is_empty());
    let extension = cli.extension.as_ref().unwrap();
    assert_eq!(extension.extension_id, "google.google-antigravity");
    assert_eq!(extension.resolution, ExtensionResolution::Metadata);

    let version = AgyAdapter::verify_extension_data_dir(
        runtime.as_ref(),
        std::path::Path::new(&cli.executable_path),
        &workdir("version-probe"),
    )
    .await
    .expect("--app_data_dir=antigravity --version succeeds");
    assert_eq!(version, cli.cli_version);
}

/// PROV-02·03·04·06·AGY-DATA-02~05: 확장 데이터 디렉터리(`--app_data_dir=antigravity`)와 기본 디렉터리(`antigravity-cli`) 비교 실행.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_completed_run_and_data_dir_comparison() {
    let home = home_dir();

    // 1. 확장 공유 디렉터리 (--app_data_dir=antigravity)
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let shared_cwd = workdir("completed-shared");
    let shared_adapter = AgyAdapter::with_disable_slash_commands(
        executable(),
        cli_version(),
        host_id,
        Arc::new(NativeRuntime),
        Duration::from_secs(2),
        shared_cwd.clone(),
        "Reply with only the token AGY_PONG and do not call tools.".into(),
        Some(test_model()),
        Some("low".into()),
        None,
        true,
        vec![shared_cwd],
        vec![],
    );
    let shared_events = run(&shared_adapter, &context("env-completed-shared")).await;
    assert_eq!(
        check_run_events(&shared_events),
        Ok(RunTermination::ProcessExited)
    );
    if extension_dir_has_cli_auth() {
        let shared_id = session_id(&shared_events).expect("session id");
        let shared_brain = home.join(".gemini/antigravity/brain").join(&shared_id);
        let shared_conv = home
            .join(".gemini/antigravity/conversations")
            .join(format!("{shared_id}.db"));
        let cli_brain_for_shared = home.join(".gemini/antigravity-cli/brain").join(&shared_id);
        let shared_exists = shared_brain.exists();
        let shared_conv_exists = shared_conv.exists();
        let cli_exists_for_shared = cli_brain_for_shared.exists();
        cleanup_session(&shared_id);

        assert_eq!(shared_events[0].kind, ProviderEventKind::SessionStarted);
        assert!(text(&shared_events).contains("AGY_PONG"));
        assert_eq!(turn_status(&shared_events), Some(TurnStatus::Completed));
        assert!(
            shared_exists && shared_conv_exists && !cli_exists_for_shared,
            "ExtensionShared must create brain/<id> and conversations/<id>.db under ~/.gemini/antigravity"
        );
        let exit_shared = exit(&shared_events);
        assert_eq!(
            (exit_shared.exit_code, exit_shared.termination),
            (Some(0), ProcessTermination::Exited)
        );
        assert_eq!(exit_shared.children_reaped, Some(true));
    } else {
        // Linux Remote SSH(`psyki-nas`)처럼 확장 디렉터리에 별도 CLI 토큰 파일이 없는 경우:
        // 다른 디렉터리(`antigravity-cli`)로 조용히 대체하지 않고 `~/.gemini/antigravity`를 검사해
        // Authentication 실패로 보고함을 검증합니다 (Spec §7.3, §7.5).
        assert!(
            home.join(".gemini/antigravity/cli.log").exists(),
            "--app_data_dir=antigravity must target ~/.gemini/antigravity"
        );
        assert!(payloads(&shared_events).iter().any(
            |p| matches!(p, ProviderEventPayload::Error(e) if e.kind == FailureKind::Authentication)
        ));
        assert_eq!(turn_status(&shared_events), Some(TurnStatus::Failed));
        assert_eq!(exit(&shared_events).exit_code, Some(1));
    }

    // 2. CLI 기본 디렉터리 (옵션 생략 -> ~/.gemini/antigravity-cli)
    let default_adapter = adapter(
        "completed-default",
        "Reply with only the token CLI_PONG and do not call tools.",
        None,
    )
    .with_default_cli_data_dir();
    let default_events = run(&default_adapter, &context("env-completed-default")).await;
    let default_id = session_id(&default_events).expect("session id");
    let default_cli_brain = home.join(".gemini/antigravity-cli/brain").join(&default_id);
    let default_cli_conv = home
        .join(".gemini/antigravity-cli/conversations")
        .join(format!("{default_id}.db"));
    let shared_brain_for_default = home.join(".gemini/antigravity/brain").join(&default_id);
    let default_cli_exists = default_cli_brain.exists();
    let default_cli_conv_exists = default_cli_conv.exists();
    let shared_exists_for_default = shared_brain_for_default.exists();
    cleanup_session(&default_id);

    assert_eq!(
        check_run_events(&default_events),
        Ok(RunTermination::ProcessExited)
    );
    assert!(text(&default_events).contains("CLI_PONG"));
    assert!(
        default_cli_exists && default_cli_conv_exists && !shared_exists_for_default,
        "DefaultCli must create brain/<id> and conversations/<id>.db under ~/.gemini/antigravity-cli"
    );
}

/// PROV-02·07·AGY-DATA-03: `accept-edits` 모드와 정규화된 Workspace(`--add-dir`)에서
/// Antigravity가 자체 scratch 폴더가 아닌 실제 Workspace 안에 파일을 생성하는지 확인합니다 (Spec §7.2, §7.5).
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_workspace_file_write() {
    let raw_dir = workdir("workspace-write");
    let canonical = raw_dir.canonicalize().unwrap();
    if cfg!(unix) {
        assert!(
            !canonical.to_string_lossy().starts_with(r"\\?\"),
            "Unix canonicalize must not produce Windows extended-length prefix"
        );
    }
    let cwd = match canonical.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => canonical,
    };
    let target = cwd.join("result-agy.txt");
    let _ = std::fs::remove_file(&target);

    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let configured = AgyAdapter::with_disable_slash_commands(
        executable(),
        cli_version(),
        host_id,
        Arc::new(NativeRuntime),
        Duration::from_secs(2),
        cwd.clone(),
        "Create a file named result-agy.txt in the current working directory whose entire content is: pong. Do not run shell commands. Then reply done.".into(),
        Some(test_model()),
        Some("low".into()),
        Some("accept-edits".into()),
        true,
        vec![cwd.clone()],
        vec![],
    );
    let adapter = if extension_dir_has_cli_auth() {
        configured
    } else {
        configured.with_default_cli_data_dir()
    };
    let events = run(&adapter, &context("env-workspace-write")).await;
    let id = session_id(&events).expect("session id");
    let active_dir = if extension_dir_has_cli_auth() {
        "antigravity"
    } else {
        "antigravity-cli"
    };
    let scratch_file = home_dir()
        .join(".gemini")
        .join(active_dir)
        .join("brain")
        .join(&id)
        .join("scratch/result-agy.txt");
    let scratch_root_file = home_dir()
        .join(".gemini")
        .join(active_dir)
        .join("scratch/result-agy.txt");
    let scratch_exists = scratch_file.exists() || scratch_root_file.exists();
    let content = std::fs::read_to_string(&target);
    let _ = std::fs::remove_file(&target);
    cleanup_session(&id);

    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    assert_eq!(turn_status(&events), Some(TurnStatus::Completed));
    assert!(
        !scratch_exists,
        "file must not be written to Antigravity scratch directory"
    );
    let content = content.expect("result-agy.txt must be written inside workspace cwd");
    assert_eq!(content.trim(), "pong");
}

/// PROV-07: 시작 전 세션 한정 거부 규칙(`--settings '{"permissions":{"deny":["command(*)"]}}'`)으로
/// 금지한 `run_command`는 실행되지 않고 `ToolOutcome::Denied`로 기록됩니다.
///
/// 참고(`agy` 1.6.4 관찰): 1.4.7과 달리 1.6.4의 기본 `request-review`는 `--settings` 거부 규칙이 없으면
/// Sandbox 안의 `run_command`를 자동 거부하지 않고 실행합니다. 따라서 1.6.4에서 정책 거부를 집행하려면
/// 시작 전 `--settings`의 `permissions.deny` 규칙을 명시해야 합니다.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_tool_denied() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let cwd = workdir("denied");
    let deny_settings = r#"{"permissions":{"deny":["command(*)"]}}"#;
    let configured = AgyAdapter::with_disable_slash_commands(
        executable(),
        cli_version(),
        host_id,
        Arc::new(NativeRuntime),
        Duration::from_secs(2),
        cwd.clone(),
        "Call run_command with CommandLine set to whoami (no quotes) and do nothing else.".into(),
        Some(test_model()),
        Some("low".into()),
        None,
        true,
        vec![cwd],
        vec!["--settings".into(), deny_settings.into()],
    );
    let adapter = if extension_dir_has_cli_auth() {
        configured
    } else {
        configured.with_default_cli_data_dir()
    };
    let events = run(&adapter, &context("env-denied")).await;
    if let Some(id) = session_id(&events) {
        cleanup_session(&id);
    }
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let p = payloads(&events);
    let denied = p.iter().any(|item| {
        matches!(item, ProviderEventPayload::ToolCompleted(t)
            if t.name == "run_command" && t.outcome == ToolOutcome::Denied)
    });
    let succeeded = p.iter().any(|item| {
        matches!(item, ProviderEventPayload::ToolCompleted(t)
            if t.name == "run_command" && t.outcome == ToolOutcome::Succeeded)
    });
    assert!(denied, "run_command must be reported as denied");
    assert!(!succeeded, "denied run_command must never succeed");
}

/// PROV-06: 존재하지 않는 모델 지정은 Configuration 오류와 실패한 Turn으로 끝납니다.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_invalid_model_fails() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let configured = AgyAdapter::configured(
        executable(),
        cli_version(),
        host_id,
        Arc::new(NativeRuntime),
        Duration::from_secs(2),
        workdir("invalid-model"),
        "hi".into(),
        Some("no-such-model-xyz".into()),
        Some("low".into()),
        None,
    );
    let adapter = if extension_dir_has_cli_auth() {
        configured
    } else {
        configured.with_default_cli_data_dir()
    };
    let events = run(&adapter, &context("env-invalid-model")).await;
    if let Some(id) = session_id(&events) {
        cleanup_session(&id);
    }
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    assert!(payloads(&events).iter().any(
        |p| matches!(p, ProviderEventPayload::Error(e) if e.kind == FailureKind::Configuration)
    ));
    assert_eq!(turn_status(&events), Some(TurnStatus::Failed));
    assert_ne!(exit(&events).exit_code, Some(0));
}

/// PROV-08: 취소 접수 뒤 실제 종료와 자식 회수를 확인합니다.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_cancel_terminates_process_tree() {
    let adapter = adapter(
        "cancel",
        "Write the numbers from 1 to 400, one per line, with no other text and no tools.",
        None,
    );
    let context = context("env-cancel");
    adapter
        .start_run(&fixtures::task_spec(), &context)
        .await
        .unwrap();
    let mut stream = adapter.events(&context.run_id, 0);
    let first = tokio::time::timeout(Duration::from_secs(60), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(first.kind, ProviderEventKind::SessionStarted);
    let requested = Instant::now();
    assert_eq!(adapter.cancel_run(&context.run_id).await, Ok(true));
    let events: Vec<_> = tokio::time::timeout(
        Duration::from_secs(30),
        adapter
            .events(&context.run_id, 0)
            .map(Result::unwrap)
            .collect(),
    )
    .await
    .expect("cancelled run finishes");
    println!("cancel-to-exit: {:?}", requested.elapsed());
    report(&events);
    if let Some(id) = session_id(&events) {
        cleanup_session(&id);
    }
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let exit = exit(&events);
    assert_eq!(turn_status(&events), Some(TurnStatus::Cancelled));
    assert!(matches!(
        exit.termination,
        ProcessTermination::TerminatedOnRequest | ProcessTermination::Killed
    ));
    assert_eq!(exit.children_reaped, Some(true));
}

/// PROV-05·FORK-POC-01: `--conversation <id>` Resume은 같은 대화를 잇고, `NativeFork`는 명시적으로 거부합니다.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_resume_and_fork_rejection() {
    let base = adapter(
        "resume",
        "Remember this codeword: birch-42. Reply only: ok",
        None,
    );
    let first = run(&base, &context("env-resume-base")).await;
    let parent = session_id(&first).expect("session id");

    let mut resume_ctx = context("env-resume");
    resume_ctx.session.mode = SessionMode::Resume;
    resume_ctx.session.source_session_id = Some(parent.clone());

    let ask = adapter(
        "resume",
        "What was the codeword? Reply only the codeword.",
        None,
    );
    let resumed = run(&ask, &resume_ctx).await;
    let resumed_id = session_id(&resumed);
    println!("resume: parent={parent} resumed={resumed_id:?}");

    let mut fork_ctx = context("env-fork");
    fork_ctx.session.mode = SessionMode::NativeFork;
    fork_ctx.session.source_session_id = Some(parent.clone());
    let fork_result = ask.start_run(&fixtures::task_spec(), &fork_ctx).await;

    cleanup_session(&parent);
    if let Some(id) = &resumed_id {
        cleanup_session(id);
    }

    assert_eq!(
        check_run_events(&resumed),
        Ok(RunTermination::ProcessExited)
    );
    assert!(text(&resumed).to_lowercase().contains("birch-42"));
    assert_eq!(resumed_id.as_deref(), Some(parent.as_str()));
    assert!(matches!(
        fork_result,
        Err(AdapterError::UnsupportedCapability {
            ref capability,
            ..
        }) if capability == capability_keys::NATIVE_FORK
    ));
}

fn normalized_workdir(name: &str) -> PathBuf {
    let raw = workdir(name);
    let canonical = raw.canonicalize().unwrap_or(raw);
    match canonical.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => canonical,
    }
}

/// `<home>/.gemini/<dir_name>/conversation_summaries.db`에서指定한 `conversation_id` 행을 읽기 전용으로 조회합니다.
/// Provider 내부 DB는 절대 수정하지 않습니다 (배정표 공통 규칙 §1.4).
fn query_conversation_summary(dir_name: &str, conversation_id: &str) -> Option<serde_json::Value> {
    let db_path = home_dir()
        .join(".gemini")
        .join(dir_name)
        .join("conversation_summaries.db");
    if !db_path.exists() {
        return None;
    }
    let script = r#"
import json, pathlib, sqlite3, sys
db_path = pathlib.Path(sys.argv[1])
conv_id = sys.argv[2]
con = sqlite3.connect(f"file:{db_path.as_posix()}?mode=ro", uri=True)
con.row_factory = sqlite3.Row
row = con.execute(
    "SELECT conversation_id, title, step_count, workspace_uris, status, source, project_id, app_data_dir "
    "FROM conversation_summaries WHERE conversation_id = ?",
    (conv_id,),
).fetchone()
print(json.dumps(dict(row) if row else None))
"#;
    let python_bins = if cfg!(windows) {
        ["python", "python3"]
    } else {
        ["python3", "python"]
    };
    for bin in python_bins {
        if let Ok(output) = std::process::Command::new(bin)
            .args([
                "-B",
                "-c",
                script,
                db_path.to_str().expect("utf-8 db path"),
                conversation_id,
            ])
            .output()
            && output.status.success()
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
        {
            return if val.is_null() { None } else { Some(val) };
        }
    }
    panic!("python/python3 with sqlite3 is required to inspect conversation_summaries.db");
}

/// DEC-08·AGENT-05 (Spec §7.6, 배정표 §4 A3):
/// 1. `AgyVsCodeListing::Listed`(`--app_data_dir=antigravity`) 실행은 확장 대화 목록 인덱스
///    (`~/.gemini/antigravity/conversation_summaries.db`)에 기록되고 `antigravity-cli` 인덱스에는 기록되지 않음을 확인합니다.
/// 2. `--add-dir <cwd>`를 전달했을 때 `workspace_uris`에 작업 폴더 URI가 기록되고,
///    `--project`를 생략하면 `project_id`가 `"default-cli-project"`로 기록됨을 확인합니다.
/// 3. Resume(`--conversation <id>`) 실행 시 같은 대화 행이 유지되고 `step_count`가 증가함을 확인합니다.
/// 4. `AgyVsCodeListing::Hidden`(`DefaultCli`) 실행은 확장 인덱스(`~/.gemini/antigravity/conversation_summaries.db`)에서
///    제외되고 `~/.gemini/antigravity-cli/conversation_summaries.db`에만 기록됨을 확인합니다.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI and inspects conversation_summaries.db"]
async fn env_vscode_listing_summaries_and_workspace_filter() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let listed_cwd = normalized_workdir("listing-listed");
    let expected_uri_fragment = listed_cwd.to_string_lossy().replace('\\', "/");

    // 1. Listed (--app_data_dir=antigravity) + --add-dir <listed_cwd>
    let listed_adapter = AgyAdapter::with_disable_slash_commands(
        executable(),
        cli_version(),
        host_id.clone(),
        Arc::new(NativeRuntime),
        Duration::from_secs(2),
        listed_cwd.clone(),
        "Reply with only the token LISTED_OK and do not call tools.".into(),
        Some(test_model()),
        Some("low".into()),
        None,
        true,
        vec![listed_cwd.clone()],
        vec![],
    )
    .with_vscode_listing(AgyVsCodeListing::Listed);

    let listed_events = run(&listed_adapter, &context("env-listing-listed")).await;
    assert_eq!(
        check_run_events(&listed_events),
        Ok(RunTermination::ProcessExited)
    );

    if extension_dir_has_cli_auth() {
        let listed_id = session_id(&listed_events).expect("listed session id");
        let ext_summary = query_conversation_summary("antigravity", &listed_id);
        let cli_summary_for_listed = query_conversation_summary("antigravity-cli", &listed_id);
        println!("listed summary in antigravity: {ext_summary:?}");
        println!("listed summary in antigravity-cli: {cli_summary_for_listed:?}");

        let row = ext_summary.as_ref().expect(
            "listed run must be recorded in ~/.gemini/antigravity/conversation_summaries.db",
        );
        let initial_steps = row["step_count"].as_i64().unwrap_or(0);
        let workspace_uris = row["workspace_uris"].as_str().unwrap_or_default();
        assert_eq!(row["app_data_dir"].as_str(), Some("antigravity"));
        assert_eq!(
            row["source"].as_str(),
            Some(""),
            "listed run (--app_data_dir=antigravity) must be recorded as extension-native (source == \"\")"
        );
        assert_eq!(row["project_id"].as_str(), Some("default-cli-project"));
        assert!(
            initial_steps > 0,
            "listed summary must have positive step_count: {row:?}"
        );
        assert!(
            workspace_uris.contains(&expected_uri_fragment),
            "workspace_uris ({workspace_uris}) must contain {expected_uri_fragment}"
        );
        assert!(
            cli_summary_for_listed.is_none(),
            "listed run must not be recorded in antigravity-cli/conversation_summaries.db"
        );

        // Resume (--conversation <listed_id>) preserves the entry and advances step_count
        let mut resume_ctx = context("env-listing-listed-resume");
        resume_ctx.session.mode = SessionMode::Resume;
        resume_ctx.session.source_session_id = Some(listed_id.clone());
        let resumed_adapter = AgyAdapter::with_disable_slash_commands(
            executable(),
            cli_version(),
            host_id.clone(),
            Arc::new(NativeRuntime),
            Duration::from_secs(2),
            listed_cwd.clone(),
            "Reply with only the token RESUMED_OK and do not call tools.".into(),
            Some(test_model()),
            Some("low".into()),
            None,
            true,
            vec![listed_cwd.clone()],
            vec![],
        )
        .with_vscode_listing(AgyVsCodeListing::Listed);
        let resumed_events = run(&resumed_adapter, &resume_ctx).await;
        let resumed_row = query_conversation_summary("antigravity", &listed_id)
            .expect("resumed listed run remains in antigravity/conversation_summaries.db");
        let resumed_steps = resumed_row["step_count"].as_i64().unwrap_or(0);
        println!("resumed summary in antigravity: {resumed_row:?}");

        cleanup_session(&listed_id);
        let residual_after_cleanup = query_conversation_summary("antigravity", &listed_id);
        println!(
            "listed summary in antigravity after full cleanup (A4): {}",
            residual_after_cleanup.is_some()
        );
        assert!(
            residual_after_cleanup.is_none(),
            "A4 cleanup must remove summary row from conversation_summaries.db"
        );

        assert_eq!(
            check_run_events(&resumed_events),
            Ok(RunTermination::ProcessExited)
        );
        assert_eq!(
            session_id(&resumed_events).as_deref(),
            Some(listed_id.as_str())
        );
        assert!(
            resumed_steps > initial_steps,
            "resumed step_count ({resumed_steps}) must be greater than initial ({initial_steps})"
        );
    } else {
        assert!(payloads(&listed_events).iter().any(
            |p| matches!(p, ProviderEventPayload::Error(e) if e.kind == FailureKind::Authentication)
        ));
    }

    // 2. Hidden (DefaultCli, --app_data_dir 생략) + --add-dir <hidden_cwd>
    let hidden_cwd = normalized_workdir("listing-hidden");
    let hidden_uri_fragment = hidden_cwd.to_string_lossy().replace('\\', "/");
    let hidden_adapter = AgyAdapter::with_disable_slash_commands(
        executable(),
        cli_version(),
        host_id,
        Arc::new(NativeRuntime),
        Duration::from_secs(2),
        hidden_cwd.clone(),
        "Reply with only the token HIDDEN_OK and do not call tools.".into(),
        Some(test_model()),
        Some("low".into()),
        None,
        true,
        vec![hidden_cwd.clone()],
        vec![],
    )
    .with_vscode_listing(AgyVsCodeListing::Hidden);

    let hidden_events = run(&hidden_adapter, &context("env-listing-hidden")).await;
    let hidden_id = session_id(&hidden_events).expect("hidden session id");
    let home = home_dir();
    let hidden_in_ext_brain = home
        .join(".gemini/antigravity/brain")
        .join(&hidden_id)
        .exists();
    let hidden_in_ext_conv = home
        .join(".gemini/antigravity/conversations")
        .join(format!("{hidden_id}.db"))
        .exists();
    let hidden_in_cli_brain = home
        .join(".gemini/antigravity-cli/brain")
        .join(&hidden_id)
        .exists();
    let hidden_in_cli_conv = home
        .join(".gemini/antigravity-cli/conversations")
        .join(format!("{hidden_id}.db"))
        .exists();
    let ext_summary_for_hidden = query_conversation_summary("antigravity", &hidden_id);
    let cli_summary_for_hidden = query_conversation_summary("antigravity-cli", &hidden_id);
    println!("hidden summary in antigravity: {ext_summary_for_hidden:?}");
    println!("hidden summary in antigravity-cli: {cli_summary_for_hidden:?}");

    cleanup_session(&hidden_id);
    let hidden_residual_after_cleanup = query_conversation_summary("antigravity-cli", &hidden_id);
    println!(
        "hidden summary in antigravity-cli after full cleanup (A4): {}",
        hidden_residual_after_cleanup.is_some()
    );
    assert!(
        hidden_residual_after_cleanup.is_none(),
        "A4 cleanup must remove hidden summary row from conversation_summaries.db"
    );

    assert_eq!(
        check_run_events(&hidden_events),
        Ok(RunTermination::ProcessExited)
    );
    assert!(text(&hidden_events).contains("HIDDEN_OK"));
    assert!(
        !hidden_in_ext_brain && !hidden_in_ext_conv && hidden_in_cli_brain && hidden_in_cli_conv,
        "hidden run must only create brain/conversations files under ~/.gemini/antigravity-cli"
    );
    // 2026-10-25 관찰(VSCODE_LISTING.md §3.3): 확장 허브(`agy --hub --app_data_dir=antigravity`)가 실행 중이면
    // DefaultCli 대화가 확장 인덱스(~/.gemini/antigravity/conversation_summaries.db)에도
    // source="CORTEX_TRAJECTORY_SOURCE_CLI"(제목 없음)로 나타났고, 대화 DB를 지운 뒤에는 사라졌습니다.
    // 허브 감시 원인은 추정으로 두며, 확장 UI 숨김은 사용자 화면 확인(`07b7210`, Windows 로컬)으로 확인했습니다.
    // 이 자동 시험은 파일 위치와 인덱스 출처만 확인하며, "hidden이 확장 인덱스에서 제외된다"나 UI 표시 자체를 자동으로 보장하지 않습니다.
    if let Some(mirrored) = &ext_summary_for_hidden {
        assert_eq!(
            mirrored["source"].as_str(),
            Some("CORTEX_TRAJECTORY_SOURCE_CLI"),
            "if hub AdditionalConvoDir watcher mirrors a DefaultCli session, it must be tagged CORTEX_TRAJECTORY_SOURCE_CLI: {mirrored:?}"
        );
    }
    let hidden_row = cli_summary_for_hidden.expect(
        "hidden run must be recorded in ~/.gemini/antigravity-cli/conversation_summaries.db",
    );
    assert_eq!(hidden_row["app_data_dir"].as_str(), Some("antigravity-cli"));
    assert_eq!(hidden_row["source"].as_str(), Some(""));
    assert!(hidden_row["step_count"].as_i64().unwrap_or(0) > 0);
    assert!(
        hidden_row["workspace_uris"]
            .as_str()
            .unwrap_or_default()
            .contains(&hidden_uri_fragment)
    );
}

// --- PH1-AGY: P2·P3·A2 사전 점검과 판정 기준 ---

fn brain_entry_count() -> usize {
    let home = home_dir();
    ["antigravity", "antigravity-cli"]
        .into_iter()
        .map(|d| {
            std::fs::read_dir(home.join(".gemini").join(d).join("brain"))
                .map(|entries| entries.count())
                .unwrap_or(0)
        })
        .sum()
}

/// P2·P3·A2: 사전 점검은 모델을 호출하지 않고 대화 파일도 만들지 않으며, `detect`는 증거와 사전 점검으로 판정합니다.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI without a model call"]
async fn env_preflight_passes_and_capabilities_follow_the_evidence() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let adapter = adapter("preflight", "unused", None);
    let before = brain_entry_count();
    let started = Instant::now();
    let report = adapter.preflight(&host_id).await.unwrap();
    println!(
        "preflight: {:?}, {} checks",
        started.elapsed(),
        report.results.len()
    );
    for result in &report.results {
        println!("  {} {:?} {:?}", result.passed, result.check, result.detail);
    }
    assert_eq!(report.cli_version, cli_version());
    assert!(report.passed(), "every option the adapter uses is accepted");
    let after = brain_entry_count();
    println!("brain-entries: before={before} after={after}");
    assert_eq!(after, before, "preflight must not create any conversation");

    let caps = adapter.detect(&host_id).await.unwrap();
    let mut names: Vec<_> = caps.keys().collect();
    names.sort();
    for name in names {
        let cap = &caps[name];
        println!(
            "  {name}: {:?} {:?} {:?}",
            cap.state, cap.evidence_level, cap.reason
        );
    }
    assert_eq!(
        caps[capability_keys::SEND_INPUT].state,
        CapabilityState::Unsupported
    );
    assert_eq!(
        caps[capability_keys::ANSWER_APPROVAL].state,
        CapabilityState::Unsupported
    );
    assert_eq!(
        caps[capability_keys::NATIVE_FORK].state,
        CapabilityState::Unsupported
    );
    // 같은 major.minor 증거가 있으면 사전 점검 통과로 `supported`입니다 (H0 D14, A2).
    let version = cli_version();
    let with_current_line = adapter.with_evidence(
        [
            capability_keys::MANAGED_RUN,
            capability_keys::EVENT_STREAM,
            capability_keys::CANCEL,
            capability_keys::NATIVE_RESUME,
            capability_keys::VSCODE_LISTING,
        ]
        .into_iter()
        .map(|key| telos_schema::CapabilityEvidence {
            key: key.into(),
            provider: "agy".into(),
            host_id: host_id.clone(),
            platform: telos_adapters::agy::preflight::host_platform(),
            cli_version: format!(
                "{}.{}.0",
                telos_schema::major_minor(&version).unwrap().0,
                telos_schema::major_minor(&version).unwrap().1
            ),
            extension_version: None,
            test: "env_preflight_same_minor_check".into(),
            passed: true,
            checked_at: "2026-12-27T00:00:00Z".into(),
            evidence_ref: "test".into(),
        }),
    );
    let judged = with_current_line.detect(&host_id).await.unwrap();
    for key in [
        capability_keys::MANAGED_RUN,
        capability_keys::EVENT_STREAM,
        capability_keys::CANCEL,
        capability_keys::NATIVE_RESUME,
        capability_keys::VSCODE_LISTING,
    ] {
        assert_eq!(judged[key].state, CapabilityState::Supported, "{key}");
    }
}

// --- PH1-AGY: P4·A1 Task MCP Run 단위 주입 ---

/// 사용자 전역 설정 파일 4종의 원본 바이트입니다. 내용 출력 없이 전후 일치만 확인합니다 (A1).
fn user_global_settings_snapshot() -> Vec<(String, Option<Vec<u8>>)> {
    let home = home_dir();
    [
        ".gemini/settings.json",
        ".gemini/config/mcp_config.json",
        ".gemini/antigravity-cli/settings.json",
        ".gemini/antigravity/settings.json",
    ]
    .into_iter()
    .map(|rel| (rel.to_owned(), std::fs::read(home.join(rel)).ok()))
    .collect()
}

fn user_global_settings_mention(needle: &str) -> bool {
    let home = home_dir();
    [
        ".gemini/settings.json",
        ".gemini/config/mcp_config.json",
        ".gemini/antigravity-cli/settings.json",
        ".gemini/antigravity/settings.json",
    ]
    .iter()
    .any(|rel| std::fs::read_to_string(home.join(rel)).is_ok_and(|text| text.contains(needle)))
}

/// 시험용 stdio MCP 서버(`fixtures/agy/task_mcp_server.rs`)를 빌드합니다.
fn build_task_mcp_server(dir: &Path) -> PathBuf {
    let source = dir.join("task_mcp_server.rs");
    std::fs::write(&source, include_str!("fixtures/agy/task_mcp_server.rs")).unwrap();
    let binary = dir.join(if cfg!(windows) {
        "task_mcp_server.exe"
    } else {
        "task_mcp_server"
    });
    let status = std::process::Command::new("rustc")
        .args(["--edition", "2024", "-O", "-o"])
        .arg(&binary)
        .arg(&source)
        .current_dir(dir)
        .status()
        .expect("rustc is available");
    assert!(status.success(), "fixture MCP server builds");
    binary
}

const TASK_MCP_SERVER: &str = "telosweaver-ph1-probe";
const TASK_MCP_REPLY: &str = "PROBE_OK_PH1_AGY";
const TASK_MCP_SECRET: &str = "SECRET-CREDENTIAL-AGY-9f2a1b";

/// P4·A1: `taskMcp`가 있는 Run에서만 Worker가 주입한 서버의 도구를 호출합니다.
/// 사용자 전역 설정(`~/.gemini/**`)은 바뀌지 않고, 기존 `.agents/` 사용자 파일은 보존되며,
/// 자격 원문은 이벤트·대화 파일에 남지 않고, Run 종료 뒤 자기 플러그인 폴더가 지워집니다.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_task_mcp_tool_is_called_only_in_the_injected_run() {
    let state = state_dir("task-mcp");
    let server = build_task_mcp_server(&state);
    let log = state.join("calls.log");
    let credential = state.join("run-credential");
    std::fs::write(&credential, TASK_MCP_SECRET).unwrap();
    let binding = TaskMcpBinding {
        server_name: TASK_MCP_SERVER.into(),
        command: server.display().to_string(),
        args: vec![
            "--reply".into(),
            TASK_MCP_REPLY.into(),
            "--log".into(),
            log.display().to_string(),
        ],
        credential_file: credential.display().to_string(),
    };

    let ws = workdir("task-mcp");
    let _ = std::fs::remove_dir_all(ws.join(".agents"));
    // 이미 `.agents/`가 있는 Workspace에서 사용자 파일이 보존되는지도 함께 확인합니다 (A1).
    let user_note = ws.join(".agents/user-note.txt");
    std::fs::create_dir_all(user_note.parent().unwrap()).unwrap();
    std::fs::write(&user_note, "preserve-this-user-file").unwrap();

    let prompt = "If an MCP tool named telos_probe is available, call it once and reply with ONLY the exact text it returns. If no such tool is available, reply with ONLY: NO-TOOL";
    let calls = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with("call "))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let expected_server = format!("{PLUGIN_NAME}_{TASK_MCP_SERVER}");
    let expected_tool = format!("mcp({expected_server}/telos_probe)");
    let before_settings = user_global_settings_snapshot();

    let mut injected = context("env-task-mcp");
    injected.task_mcp = Some(binding);
    let events = run(&adapter("task-mcp", prompt, None), &injected).await;
    let injected_id = session_id(&events);

    let plain = run(
        &adapter("task-mcp", prompt, None),
        &context("env-task-mcp-none"),
    )
    .await;
    let plain_id = session_id(&plain);

    // 정리 전 확인 항목을 모으고 시험 대화·캐시를 정리합니다.
    let plugin_exists_after = ws.join(".agents/plugins").join(PLUGIN_NAME).exists();
    let user_note_after = std::fs::read_to_string(&user_note).ok();
    let after_settings = user_global_settings_snapshot();
    let settings_mentioned = user_global_settings_mention(TASK_MCP_SERVER);

    if let Some(id) = &injected_id {
        cleanup_session(id);
    }
    if let Some(id) = &plain_id {
        cleanup_session(id);
    }
    // 시험용 MCP Schema 캐시 폴더만 정리합니다 (H0 D5).
    for dir_name in ["antigravity", "antigravity-cli"] {
        let cache_dir = home_dir()
            .join(".gemini")
            .join(dir_name)
            .join("mcp")
            .join(&expected_server);
        if cache_dir.exists() {
            let _ = std::fs::remove_dir_all(&cache_dir);
        }
    }
    let _ = std::fs::remove_dir_all(ws.join(".agents"));

    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    assert_eq!(turn_status(&events), Some(TurnStatus::Completed));
    assert!(payloads(&events).iter().any(|p| matches!(
        p,
        ProviderEventPayload::ToolCompleted(t)
            if t.name == expected_tool && t.outcome == ToolOutcome::Succeeded
    )));
    assert!(text(&events).contains(TASK_MCP_REPLY));

    let recorded = calls();
    println!("task-mcp-calls: {recorded:?}");
    assert_eq!(recorded.len(), 1);
    assert!(recorded[0].contains("tool=\"telos_probe\""));
    assert!(recorded[0].contains("credential_env=set credential_readable=true"));

    // Run 종료 뒤 자기 플러그인 폴더는 지워졌고 기존 `.agents/user-note.txt`는 보존되었습니다.
    assert!(!plugin_exists_after);
    assert_eq!(user_note_after.as_deref(), Some("preserve-this-user-file"));
    assert_eq!(
        std::fs::read_to_string(&credential).unwrap(),
        TASK_MCP_SECRET
    );
    // 자격 원문은 이벤트에 들어가지 않습니다.
    let wire = serde_json::to_string(&events).unwrap();
    assert!(!wire.contains(TASK_MCP_SECRET));

    // `taskMcp`가 없는 Run에는 그 도구가 없고 서버도 다시 뜨지 않습니다.
    assert_eq!(check_run_events(&plain), Ok(RunTermination::ProcessExited));
    assert!(text(&plain).contains("NO-TOOL"));
    assert_eq!(calls().len(), 1, "the server was not started again");

    // 사용자 전역 설정 파일 4종은 바이트 단위로 변하지 않았습니다 (A1).
    assert_eq!(
        after_settings, before_settings,
        "user ~/.gemini settings changed"
    );
    assert!(!settings_mentioned);
    let total_bytes: usize = before_settings
        .iter()
        .filter_map(|(_, b)| b.as_ref().map(Vec::len))
        .sum();
    println!("user-global-settings: unchanged ({total_bytes} bytes compared across 4 files)");
}

// --- PH1-AGY: P5 Capsule 입력 ---

/// P5·SB-11: `capsule` Run은 새 세션으로 시작해 본문을 전달하고 이전 대화는 쓰지 않으며,
/// `capsuleVersionId`가 없으면 실행 전에 거부합니다 (REQ1-003).
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_capsule_is_a_new_session_without_the_previous_conversation() {
    let base = adapter(
        "capsule",
        "Remember this codeword: birch-63. Reply only: ok",
        None,
    );
    let first = run(&base, &context("env-capsule-base")).await;
    let previous = session_id(&first).expect("previous session id");

    // `capsuleVersionId`가 없으면 프로세스를 띄우기 전에 거부합니다.
    let mut missing_ver = context("env-capsule-missing-ver");
    missing_ver.session.mode = SessionMode::Capsule;
    missing_ver.session.source_session_id = Some(previous.clone());
    missing_ver.session.capsule_version_id = None;
    let missing_result = base.start_run(&fixtures::task_spec(), &missing_ver).await;

    let capsule = adapter(
        "capsule",
        "Context capsule handed over from an earlier session:\n- Goal: answer the question below.\n- Decision: the project color is teal.\n\nQuestion: reply with the project color on the first line. On the second line write the codeword from our earlier conversation if you have one in this conversation; otherwise write NO-CODEWORD. Do not use any tools.",
        None,
    );
    let mut cap_ctx = context("env-capsule");
    cap_ctx.session.mode = SessionMode::Capsule;
    cap_ctx.session.source_session_id = Some(previous.clone());
    cap_ctx.session.capsule_version_id = Some("capv-env-1".into());
    let events = run(&capsule, &cap_ctx).await;
    let new_id = session_id(&events);

    cleanup_session(&previous);
    if let Some(id) = &new_id {
        cleanup_session(id);
    }

    assert!(matches!(
        missing_result,
        Err(AdapterError::Failure {
            kind: FailureKind::Configuration,
            ..
        })
    ));
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    assert_eq!(turn_status(&events), Some(TurnStatus::Completed));
    let answer = text(&events);
    println!("capsule: previous={previous} new={new_id:?}");
    assert_ne!(new_id.as_deref(), Some(previous.as_str()));
    assert!(answer.to_lowercase().contains("teal"));
    assert!(answer.contains("NO-CODEWORD") && !answer.contains("birch-63"));
}

// --- PH1-AGY: A3 진행 중 조정 검토 (SB-06) ---

/// A3·SB-06: 진행 중인 Turn 동안 stdin에 두 번째 NDJSON 메시지를 보내면 같은 Turn에 들어가지 않고
/// 별도 Turn(`result` 2개)으로 실행됩니다. 또한 Adapter의 `send_input`은 Run을 건드리지 않고 거부됩니다.
#[tokio::test]
#[ignore = "runs the real Antigravity CLI"]
async fn env_mid_turn_message_starts_a_new_turn_and_send_input_is_rejected() {
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Write};

    // 1. CLI 직접 실험: 첫 Turn이 진행되는 동안(`init` 직후) 두 번째 메시지를 전송
    let cwd = workdir("mid-turn");
    let mut cmd = std::process::Command::new(executable());
    if extension_dir_has_cli_auth() {
        cmd.arg("--app_data_dir=antigravity");
    }
    let mut child = cmd
        .args([
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--model",
            &test_model(),
            "--effort",
            "low",
            "--disable-slash-commands",
        ])
        .arg("--add-dir")
        .arg(&cwd)
        .current_dir(&cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn agy");

    let mut stdin = Some(child.stdin.take().unwrap());
    writeln!(
        stdin.as_mut().unwrap(),
        "{}",
        json!({"event": "user", "message": {"role": "user", "content": "Write the numbers from 1 to 60 separated by spaces on one line, no tools."}})
    )
    .unwrap();
    stdin.as_mut().unwrap().flush().unwrap();

    let mut sent = false;
    let mut result_count = 0usize;
    let mut mid_id = String::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if line.trim().is_empty() {
            continue;
        }
        let ev: Value = serde_json::from_str(&line).unwrap();
        if mid_id.is_empty()
            && let Some(id) = ev["conversation_id"].as_str()
        {
            mid_id = id.to_owned();
        }
        if !sent && ev["event"] == "init" {
            sent = true;
            let pipe = stdin.as_mut().unwrap();
            writeln!(
                pipe,
                "{}",
                json!({"event": "user", "message": {"role": "user", "content": "Reply with only: ZETA-9"}})
            )
            .unwrap();
            pipe.flush().unwrap();
            stdin = None;
        }
        if ev["event"] == "result" {
            result_count += 1;
        }
    }
    let status = child.wait().unwrap();
    println!("agy-session: {mid_id} mid-turn-results={result_count} status={status}");
    if !mid_id.is_empty() {
        cleanup_session(&mid_id);
    }
    assert!(sent);
    assert_eq!(
        result_count, 2,
        "stream-json runs each stdin line as a separate turn"
    );

    // 2. Adapter의 `send_input`은 실행 중에도 Run을 건드리지 않고 거부됩니다.
    let run_adapter = adapter("send-input", "Reply with only: pong", None);
    let ctx = context("env-send-input");
    run_adapter
        .start_run(&fixtures::task_spec(), &ctx)
        .await
        .unwrap();
    let reject = run_adapter
        .send_input(&ctx.run_id, "in-1", "also say ping")
        .await;
    let events: Vec<_> = tokio::time::timeout(
        Duration::from_secs(180),
        run_adapter
            .events(&ctx.run_id, 0)
            .map(Result::unwrap)
            .collect(),
    )
    .await
    .expect("run finishes");
    report(&events);
    if let Some(id) = session_id(&events) {
        cleanup_session(&id);
    }
    assert!(matches!(
        reject,
        Err(AdapterError::UnsupportedCapability { capability, .. }) if capability == capability_keys::SEND_INPUT
    ));
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    assert_eq!(turn_status(&events), Some(TurnStatus::Completed));
    assert!(!text(&events).to_lowercase().contains("ping"));
}

// --- PH1-AGY: A5 미지원 재확인 (SB-01) ---

/// A5·SB-01: 현재 CLI 버전에서도 Headless print 모드가 `/fork`를 거부함을 모델 호출 없이 확인합니다.
#[test]
#[ignore = "runs the real Antigravity CLI without a model call"]
fn env_fork_is_still_rejected_in_print_mode() {
    let mut cmd = std::process::Command::new(executable());
    if extension_dir_has_cli_auth() {
        cmd.arg("--app_data_dir=antigravity");
    }
    let output = cmd
        .args(["-p", "/fork", "--output-format", "stream-json"])
        .current_dir(workdir("fork-check"))
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run agy -p /fork");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    println!(
        "fork-check: status={} stdout={stdout} stderr={stderr}",
        output.status
    );
    assert!(!output.status.success());
    assert!(
        stdout.contains("not available in print mode")
            || stderr.contains("not available in print mode"),
        "expected print-mode /fork rejection"
    );
}
