//! Antigravity (`agy`) Adapter의 Mock·Contract 시험 (PH0-AGY·PH1-AGY, PROV-01·03·05·06·07·08·09, FORK-POC-01, AGY-DATA-01~05, DEC-08, AGENT-05).
//!
//! 실제 CLI 출력(`fixtures/agy/*.jsonl`, `agy` 1.4.7·1.6.4)을 가짜 프로세스 런타임으로 재생합니다.
//! 사전 점검(`--version`·`--help`·옵션 수용)은 가짜 CLI가 실제 CLI의 응답 형식으로 답합니다.
//! 실제 CLI·프로세스 시험은 `agy_environment.rs`에 있습니다.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use telos_adapters::{
    AdapterError, AgentAdapter, AgyAdapter, CliBinaryRule,
    agy::{
        AgyConfig, AgyDataDirMode, AgyLaunch, AgyVsCodeListing,
        mcp::{PLUGIN_NAME, TASK_MCP_CREDENTIAL_FILE_ENV},
        preflight::host_platform,
    },
    runtime::*,
};
use telos_schema::{
    ApprovalAnswer, CapabilityEvidence, CapabilityState, EvidenceLevel, FailureKind,
    PreflightCheck, ProviderEvent, ProviderEventKind, ProviderEventPayload, RunInspection,
    RunTermination, SessionMode, TaskMcpBinding, ToolOutcome, TurnStatus, capability_keys,
    check_run_events, fixtures,
};
use tokio::sync::watch;

// --- 가짜 런타임 ---

#[derive(Clone, Default)]
struct Script {
    lines: Vec<Vec<u8>>,
    stderr_lines: Vec<Vec<u8>>,
    /// 종료 신호(`terminate`) 수신 직후 닫히기 전에 내보낼 stdout 줄(Linux SIGTERM 직전 `result(ERROR)` 재현용).
    lines_on_exit: Vec<Vec<u8>>,
    exit_code: Option<i32>,
    /// 출력 뒤 종료 요청까지 멈춥니다(취소 시험).
    hang: bool,
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/agy")
        .join(name)
}

impl Script {
    fn fixture(name: &str, exit_code: i32) -> Self {
        let text = std::fs::read_to_string(fixture_path(name)).unwrap();
        Self {
            lines: text.lines().map(|l| l.as_bytes().to_vec()).collect(),
            stderr_lines: Vec::new(),
            lines_on_exit: Vec::new(),
            exit_code: Some(exit_code),
            hang: false,
        }
    }
}

/// 사전 점검(`StdinMode::Null`)에 답하는 가짜 CLI입니다. 응답 형식은 `agy` 1.6.4에서 관찰한 것입니다.
#[derive(Clone)]
struct FakeCli {
    version: String,
    /// 이 CLI가 더는 모르는 옵션 이름(예: `--conversation`, `--app_data_dir`, `--settings`)
    removed: Vec<&'static str>,
    /// 값 검증에서 거부할 옵션(예: `Some("--mode")` 또는 `Some("--input-format")`)
    reject_value: Option<&'static str>,
}

impl Default for FakeCli {
    fn default() -> Self {
        Self {
            version: "1.4.7".into(),
            removed: Vec::new(),
            reject_value: None,
        }
    }
}

impl FakeCli {
    fn respond(&self, args: &[String]) -> Script {
        let to_bytes = |lines: Vec<String>| lines.into_iter().map(String::into_bytes).collect();
        if args == ["--version"] {
            return Script {
                lines: to_bytes(vec![self.version.clone()]),
                exit_code: Some(0),
                ..Script::default()
            };
        }
        if args == ["--help"] {
            let help = std::fs::read_to_string(fixture_path("help-1.6.4.txt")).unwrap();
            let kept = help.lines().filter(|line| {
                !(line.starts_with("  -")
                    && line
                        .split_whitespace()
                        .any(|t| self.removed.contains(&t.trim_end_matches(','))))
            });
            return Script {
                // 실제 `agy --help`는 stderr로 출력합니다.
                stderr_lines: to_bytes(kept.map(str::to_owned).collect()),
                exit_code: Some(0),
                ..Script::default()
            };
        }
        // 플래그 이름 검사 (`--app_data_dir=...`처럼 `=`이 붙은 형태도 포함)
        for arg in args {
            let flag = arg.split('=').next().unwrap_or(arg);
            if self.removed.contains(&flag) {
                let single = format!("-{}", flag.trim_start_matches('-'));
                return Script {
                    stderr_lines: to_bytes(vec![format!(
                        "flags provided but not defined: {single}"
                    )]),
                    exit_code: Some(2),
                    ..Script::default()
                };
            }
        }
        if args.iter().any(|a| a == "--version") {
            return Script {
                lines: to_bytes(vec![self.version.clone()]),
                exit_code: Some(0),
                ..Script::default()
            };
        }
        // 값 검증 실행(빈 stdin + `--conversation <0 UUID>`)
        if let Some(bad) = self.reject_value
            && args.iter().any(|a| a.split('=').next() == Some(bad))
        {
            let msg = match bad {
                "--input-format" => {
                    r#"Error: unknown --input-format "stream-json" (want text)"#.to_owned()
                }
                "--output-format" => {
                    "Error: --input-format stream-json requires --output-format text".to_owned()
                }
                "--mode" => {
                    r#"warning: unrecognized --mode value "plan" (valid: accept-edits, auto)"#
                        .to_owned()
                }
                "--settings" => r#"Error: --settings: unknown setting "permissions""#.to_owned(),
                other => format!("Error: invalid {other}"),
            };
            return Script {
                stderr_lines: to_bytes(vec![msg]),
                exit_code: Some(2),
                ..Script::default()
            };
        }
        if args.iter().any(|a| a == "--conversation") {
            return Script {
                lines: to_bytes(vec![
                    r#"{"event":"result","result":{"conversation_id":"00000000-0000-4000-8000-000000000000","status":"ERROR","response":"","error":"conversation \"00000000-0000-4000-8000-000000000000\" not found","duration_seconds":0,"num_turns":0,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0}}}"#.into(),
                ]),
                stderr_lines: to_bytes(vec![
                    r#"error: conversation "00000000-0000-4000-8000-000000000000" not found"#.into(),
                ]),
                exit_code: Some(1),
                ..Script::default()
            };
        }
        Script {
            exit_code: Some(0),
            ..Script::default()
        }
    }
}

/// Run 시작 시점에 Workspace 안의 `.agents/plugins/telos-task/` 스냅샷을 관찰하기 위한 훅입니다.
type SpawnObserver = Arc<dyn Fn(&CommandSpec) + Send + Sync>;

#[derive(Default)]
struct FakeRuntime {
    script: Mutex<Script>,
    cli: Mutex<FakeCli>,
    /// Managed Run 실행 (`StdinMode::Piped`)
    spawned: Mutex<Vec<CommandSpec>>,
    /// 사전 점검·버전 확인 실행 (`StdinMode::Null`)
    checks: Mutex<Vec<CommandSpec>>,
    stdin: Arc<Mutex<Vec<u8>>>,
    fail_spawn: AtomicBool,
    on_spawn: Mutex<Option<SpawnObserver>>,
}

impl FakeRuntime {
    fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script),
            ..Self::default()
        })
    }
}

fn strings(args: &[std::ffi::OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

struct FakeHandle {
    identity: ProcessIdentity,
    output: Mutex<Option<BoxStream<'static, OutputEvent>>>,
    exit: watch::Sender<Option<ExitStatus>>,
    stdin: Arc<Mutex<Vec<u8>>>,
}

#[async_trait]
impl ProcessRuntime for FakeRuntime {
    async fn spawn(&self, spec: CommandSpec) -> Result<Arc<dyn ProcessHandle>, RuntimeError> {
        let script = if spec.stdin == StdinMode::Null {
            let script = self.cli.lock().unwrap().respond(&strings(&spec.args));
            self.checks.lock().unwrap().push(spec);
            script
        } else {
            if let Some(observer) = self.on_spawn.lock().unwrap().clone() {
                observer(&spec);
            }
            if self.fail_spawn.load(Ordering::SeqCst) {
                return Err(RuntimeError::SpawnFailed {
                    program: spec.program,
                    message: "simulated".into(),
                });
            }
            self.spawned.lock().unwrap().push(spec);
            self.stdin.lock().unwrap().clear();
            self.script.lock().unwrap().clone()
        };
        let natural = (!script.hang).then_some(ExitStatus {
            code: script.exit_code,
            cause: TerminationCause::Exited,
        });
        let (exit, mut exited) = watch::channel(natural);
        let stdout_events =
            script
                .lines
                .into_iter()
                .enumerate()
                .map(|(i, data)| OutputEvent::Line {
                    stream: OutputStream::Stdout,
                    sequence: i as u64 + 1,
                    data,
                });
        let stderr_events = script
            .stderr_lines
            .into_iter()
            .enumerate()
            .map(|(i, data)| OutputEvent::Line {
                stream: OutputStream::Stderr,
                sequence: i as u64 + 500,
                data,
            });
        let exit_lines = script.lines_on_exit;
        let tail = futures::stream::once(async move {
            let _ = exited.wait_for(Option::is_some).await;
            exit_lines
        })
        .flat_map(|exit_lines| {
            let trailing = exit_lines
                .into_iter()
                .enumerate()
                .map(|(i, data)| OutputEvent::Line {
                    stream: OutputStream::Stdout,
                    sequence: i as u64 + 800,
                    data,
                });
            futures::stream::iter(trailing.chain([
                OutputEvent::Closed {
                    stream: OutputStream::Stdout,
                    sequence: 1000,
                },
                OutputEvent::Closed {
                    stream: OutputStream::Stderr,
                    sequence: 1001,
                },
            ]))
        });
        Ok(Arc::new(FakeHandle {
            identity: ProcessIdentity {
                pid: 1,
                started_at: "2026-10-24T00:00:00Z".into(),
            },
            output: Mutex::new(Some(
                futures::stream::iter(stdout_events.chain(stderr_events))
                    .chain(tail)
                    .boxed(),
            )),
            exit,
            stdin: self.stdin.clone(),
        }))
    }
}

#[async_trait]
impl ProcessHandle for FakeHandle {
    fn identity(&self) -> &ProcessIdentity {
        &self.identity
    }
    fn take_output(&self) -> Result<BoxStream<'static, OutputEvent>, RuntimeError> {
        self.output
            .lock()
            .unwrap()
            .take()
            .ok_or(RuntimeError::OutputAlreadyTaken)
    }
    async fn write_stdin(&self, data: &[u8]) -> Result<(), RuntimeError> {
        self.stdin.lock().unwrap().extend_from_slice(data);
        Ok(())
    }
    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        Ok(())
    }
    async fn wait(&self) -> Result<ExitStatus, RuntimeError> {
        let mut rx = self.exit.subscribe();
        let status = rx.wait_for(Option::is_some).await.unwrap();
        Ok((*status).unwrap())
    }
    async fn terminate(&self, _grace: Duration) -> Result<TerminationReport, RuntimeError> {
        self.exit.send_if_modified(|exit| {
            if exit.is_none() {
                *exit = Some(ExitStatus {
                    code: None,
                    cause: TerminationCause::TerminatedOnRequest,
                });
                true
            } else {
                false
            }
        });
        Ok(TerminationReport {
            status: self.exit.borrow().unwrap(),
            children: ChildrenReaped::All,
        })
    }
}

// --- 대상 구성 ---

fn adapter_with_version(runtime: Arc<FakeRuntime>, version: &str) -> AgyAdapter {
    runtime.cli.lock().unwrap().version = version.into();
    let context = fixtures::run_context(&fixtures::task_spec());
    AgyAdapter::configured(
        PathBuf::from("C:/Users/user/.gemini/bin/agy.exe"),
        version.into(),
        context.host_id,
        runtime,
        Duration::from_millis(10),
        PathBuf::from("C:/work"),
        "Reply with exactly: pong".into(),
        Some("gemini-3.8-flash-low".into()),
        Some("low".into()),
        Some("plan".into()),
    )
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("telos-agy-mock-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn adapter_in(runtime: Arc<FakeRuntime>, cwd: PathBuf, prompt: &str) -> AgyAdapter {
    runtime.cli.lock().unwrap().version = "1.5.3".into();
    let context = fixtures::run_context(&fixtures::task_spec());
    AgyAdapter::new(AgyConfig {
        executable: PathBuf::from("C:/Users/user/.gemini/bin/agy.exe"),
        cli_version: "1.5.3".into(),
        host_id: context.host_id,
        runtime,
        launcher: Arc::new(AgyLaunch {
            cwd,
            prompt: prompt.into(),
            model: Some("gemini-4-carbon-low".into()),
            effort: Some("low".into()),
            mode: None,
            add_dirs: Vec::new(),
            disable_slash_commands: true,
            extra_args: Vec::new(),
        }),
        cancel_grace: Duration::from_millis(10),
        data_dir_mode: AgyDataDirMode::ExtensionShared,
        data_dir_option_supported: true,
    })
}

fn adapter(runtime: Arc<FakeRuntime>) -> AgyAdapter {
    adapter_with_version(runtime, "1.4.7")
}

async fn run_to_end(adapter: &AgyAdapter) -> Vec<ProviderEvent> {
    let task = fixtures::task_spec();
    let context = fixtures::run_context(&task);
    adapter.start_run(&task, &context).await.unwrap();
    collect(adapter, &context.run_id, 0).await
}

async fn collect(adapter: &AgyAdapter, run_id: &str, after: u64) -> Vec<ProviderEvent> {
    tokio::time::timeout(
        Duration::from_secs(5),
        adapter.events(run_id, after).map(Result::unwrap).collect(),
    )
    .await
    .expect("event stream ends")
}

fn payloads(events: &[ProviderEvent]) -> Vec<ProviderEventPayload> {
    events
        .iter()
        .map(|e| ProviderEventPayload::parse(e.kind, &e.payload).unwrap())
        .collect()
}

fn kinds(events: &[ProviderEvent]) -> Vec<ProviderEventKind> {
    events.iter().map(|e| e.kind).collect()
}

// --- 시험 ---

#[tokio::test]
async fn completed_run_maps_stream_and_ends_with_process_exit() {
    let runtime = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let adapter = adapter(runtime.clone());
    let events = run_to_end(&adapter).await;

    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    use ProviderEventKind::*;
    assert_eq!(
        kinds(&events),
        [
            SessionStarted,
            TextDelta,
            TextDelta,
            Usage,
            TurnFinished,
            ProcessExited
        ]
    );
    let p = payloads(&events);
    let ProviderEventPayload::SessionStarted(started) = &p[0] else {
        panic!()
    };
    assert_eq!(started.provider_version.as_deref(), Some("1.4.7"));
    assert_eq!(started.model.as_deref(), Some("gemini-3.8-flash-low"));
    let ProviderEventPayload::TextDelta(text) = &p[1] else {
        panic!()
    };
    assert_eq!(text.text, "pong");
    let ProviderEventPayload::Usage(usage) = &p[3] else {
        panic!()
    };
    assert_eq!(usage.input_tokens, Some(8102));
    assert_eq!(usage.output_tokens, Some(3));
    assert_eq!(usage.cache_included_in_input, Some(false));
    assert_eq!(usage.cost_usd, None);
    let ProviderEventPayload::TurnFinished(turn) = &p[4] else {
        panic!()
    };
    assert_eq!(turn.status, TurnStatus::Completed);
    let ProviderEventPayload::ProcessExited(exit) = &p[5] else {
        panic!()
    };
    assert_eq!(exit.exit_code, Some(0));
    assert_eq!(exit.children_reaped, Some(true));
    assert_eq!(
        events[0].native_session_id.as_deref(),
        Some("72037980-2e05-44b8-bfd5-17d21149859e")
    );
    assert_eq!(
        adapter.inspect_run("run-1").await,
        Ok(RunInspection::Finished)
    );

    let spec = &runtime.spawned.lock().unwrap()[0];
    let args: Vec<_> = spec.args.iter().map(|a| a.to_str().unwrap()).collect();
    for expected in [
        "--app_data_dir=antigravity",
        "--input-format",
        "stream-json",
        "--output-format",
        "gemini-3.8-flash-low",
        "low",
        "plan",
    ] {
        assert!(args.contains(&expected), "missing {expected}: {args:?}");
    }
    assert!(!args.iter().any(|a| a.contains("dangerously")));
    assert_eq!(spec.stdin, StdinMode::Piped);
    let stdin = String::from_utf8(runtime.stdin.lock().unwrap().clone()).unwrap();
    let message: serde_json::Value = serde_json::from_str(stdin.trim_end()).unwrap();
    assert_eq!(message["event"], "user");
    assert_eq!(message["message"]["content"], "Reply with exactly: pong");
}

#[tokio::test]
async fn permission_denial_and_soft_denied_actions_are_reported() {
    let adapter = adapter(FakeRuntime::new(Script::fixture(
        "permission-denied.jsonl",
        0,
    )));
    let events = run_to_end(&adapter).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let p = payloads(&events);

    let completed: Vec<_> = p
        .iter()
        .filter_map(|item| match item {
            ProviderEventPayload::ToolCompleted(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(completed.len(), 2);
    assert_eq!(completed[0].name, "read_file");
    assert_eq!(completed[0].outcome, ToolOutcome::Succeeded);
    assert_eq!(completed[1].name, "run_command");
    assert_eq!(completed[1].outcome, ToolOutcome::Denied);

    // Spec §7.3·§7.4: 종료 코드 0, status "SUCCESS"여도 denied_actions로 응답 없이 끝났으면 ToolDenied 실패입니다.
    assert!(p.iter().any(
        |item| matches!(item, ProviderEventPayload::Error(e) if e.kind == FailureKind::ToolDenied)
    ));
    assert!(p.iter().any(|item| {
        matches!(item, ProviderEventPayload::TurnFinished(t)
            if t.status == TurnStatus::Failed && t.reason.as_deref() == Some("tool_denied"))
    }));
}

#[tokio::test]
async fn provider_error_is_classified_and_turn_fails() {
    let model_adapter = adapter(FakeRuntime::new(Script::fixture(
        "model-not-found.jsonl",
        1,
    )));
    let events = run_to_end(&model_adapter).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let p = payloads(&events);
    let error = p.iter().find_map(|item| match item {
        ProviderEventPayload::Error(e) => Some(e),
        _ => None,
    });
    assert_eq!(error.unwrap().kind, FailureKind::Configuration);
    assert!(
        !p.iter()
            .any(|item| matches!(item, ProviderEventPayload::Usage(_)))
    );
    assert!(p.iter().any(
        |item| matches!(item, ProviderEventPayload::TurnFinished(t) if t.status == TurnStatus::Failed)
    ));
    let ProviderEventPayload::ProcessExited(exit) = p.last().unwrap() else {
        panic!()
    };
    assert_eq!(exit.exit_code, Some(1));

    // Linux/SSH Headless 미로그인 시 반환되는 "authentication failed or timed out"은
    // Timeout이 아니라 Authentication으로 분류되어야 합니다 (Spec §7.3).
    let auth_script = Script {
        lines: vec![
            br#"{"event":"result","result":{"conversation_id":"","status":"ERROR","response":"","error":"authentication failed or timed out","duration_seconds":0,"num_turns":0,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0}}}"#.to_vec(),
        ],
        stderr_lines: vec![b"Error: authentication required. Run 'agy' to log in, then retry.".to_vec()],
        lines_on_exit: vec![],
        exit_code: Some(1),
        hang: false,
    };
    let auth_adapter = adapter(FakeRuntime::new(auth_script));
    let auth_events = run_to_end(&auth_adapter).await;
    assert_eq!(
        check_run_events(&auth_events),
        Ok(RunTermination::ProcessExited)
    );
    let auth_payloads = payloads(&auth_events);
    assert!(auth_payloads.iter().any(
        |item| matches!(item, ProviderEventPayload::Error(e) if e.kind == FailureKind::Authentication)
    ));
}

#[tokio::test]
async fn invalid_stream_line_is_a_protocol_error_not_a_message() {
    let mut script = Script::fixture("success.jsonl", 0);
    script.lines.insert(1, b"{not json".to_vec());
    let adapter = adapter(FakeRuntime::new(script));
    let events = run_to_end(&adapter).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let p = payloads(&events);
    assert!(
        matches!(&p[1], ProviderEventPayload::Error(e) if e.kind == FailureKind::ProtocolParse)
    );
    assert!(
        !p.iter()
            .any(|item| matches!(item, ProviderEventPayload::TextDelta(_)))
    );
    assert!(p.iter().any(
        |item| matches!(item, ProviderEventPayload::TurnFinished(t) if t.status == TurnStatus::Failed)
    ));
}

#[tokio::test]
async fn exit_without_result_is_a_failed_turn_and_uses_stderr_hint() {
    let mut script = Script::fixture("success.jsonl", 3);
    script.lines.truncate(1);
    script
        .stderr_lines
        .push(b"Authentication required. Please visit the URL to log in:".to_vec());
    let adapter = adapter(FakeRuntime::new(script));
    let events = run_to_end(&adapter).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let p = payloads(&events);
    assert!(
        matches!(&p[1], ProviderEventPayload::Error(e) if e.kind == FailureKind::Authentication)
    );
    assert!(
        matches!(&p[2], ProviderEventPayload::TurnFinished(t) if t.status == TurnStatus::Failed)
    );
}

#[tokio::test]
async fn cancel_terminates_the_process_and_reports_the_actual_exit() {
    let mut script = Script::fixture("success.jsonl", 0);
    script.lines.truncate(1);
    script.hang = true;
    let adapter = adapter(FakeRuntime::new(script));
    let task = fixtures::task_spec();
    let context = fixtures::run_context(&task);
    adapter.start_run(&task, &context).await.unwrap();

    let mut stream = adapter.events("run-1", 0);
    assert_eq!(
        stream.next().await.unwrap().unwrap().kind,
        ProviderEventKind::SessionStarted
    );
    assert_eq!(
        adapter.inspect_run("run-1").await,
        Ok(RunInspection::Running)
    );
    assert_eq!(adapter.cancel_run("run-1").await, Ok(true));

    let events = collect(&adapter, "run-1", 0).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let p = payloads(&events);
    assert!(
        matches!(&p[1], ProviderEventPayload::TurnFinished(t) if t.status == TurnStatus::Cancelled)
    );
    assert!(matches!(&p[2], ProviderEventPayload::ProcessExited(e)
        if e.termination == telos_schema::ProcessTermination::TerminatedOnRequest));
    assert_eq!(adapter.cancel_run("run-1").await, Ok(false));
}

/// PROV-08 (INTEGRATION §9.3 후속): Linux에서 SIGTERM 수신 시 내부 서버가 먼저 닫히며 종료 직전
/// `result(status: "ERROR")` 줄을 출력하더라도, 이미 취소가 요청된 Run이면 `Error` 이벤트를 억제하고
/// `TurnFinished(Cancelled)`로 정규화하며 종료 경로에서 중복 `TurnFinished`를 내지 않습니다.
#[tokio::test]
async fn cancel_normalizes_trailing_error_result_to_cancelled() {
    let mut script = Script::fixture("success.jsonl", 0);
    script.lines.truncate(1);
    script.lines_on_exit = vec![
        br#"{"event":"result","result":{"conversation_id":"72037980-2e05-44b8-bfd5-17d21149859e","status":"ERROR","response":"","error":"failed to send message: trajectory not found","duration_seconds":0.2,"num_turns":1,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0}}}"#.to_vec(),
    ];
    script.hang = true;
    let adapter = adapter(FakeRuntime::new(script));
    let task = fixtures::task_spec();
    let context = fixtures::run_context(&task);
    adapter.start_run(&task, &context).await.unwrap();

    let mut stream = adapter.events("run-1", 0);
    assert_eq!(
        stream.next().await.unwrap().unwrap().kind,
        ProviderEventKind::SessionStarted
    );
    assert_eq!(adapter.cancel_run("run-1").await, Ok(true));

    let events = collect(&adapter, "run-1", 0).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    assert_eq!(
        kinds(&events),
        [
            ProviderEventKind::SessionStarted,
            ProviderEventKind::Usage,
            ProviderEventKind::TurnFinished,
            ProviderEventKind::ProcessExited,
        ]
    );
    let p = payloads(&events);
    assert!(
        !p.iter()
            .any(|item| matches!(item, ProviderEventPayload::Error(_))),
        "trailing result(ERROR) after cancel must not emit Error event"
    );
    assert!(matches!(
        &p[2],
        ProviderEventPayload::TurnFinished(t)
            if t.status == TurnStatus::Cancelled && t.reason.as_deref() == Some("cancelled")
    ));
    assert!(matches!(
        &p[3],
        ProviderEventPayload::ProcessExited(e)
            if e.termination == telos_schema::ProcessTermination::TerminatedOnRequest
    ));
}

#[tokio::test]
async fn idempotent_start_reuses_the_run_and_rejects_key_reuse() {
    let runtime = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let adapter = adapter(runtime.clone());
    let task = fixtures::task_spec();
    let context = fixtures::run_context(&task);
    let first = adapter.start_run(&task, &context).await.unwrap();
    let again = adapter.start_run(&task, &context).await.unwrap();
    assert_eq!(first, again);
    assert_eq!(runtime.spawned.lock().unwrap().len(), 1);

    let mut other = context.clone();
    other.run_id = "run-2".into();
    assert!(matches!(
        adapter.start_run(&task, &other).await,
        Err(AdapterError::IdempotencyConflict { .. })
    ));
}

#[tokio::test]
async fn replay_after_sequence_returns_only_later_events() {
    let adapter = adapter(FakeRuntime::new(Script::fixture("success.jsonl", 0)));
    let all = run_to_end(&adapter).await;
    let tail = collect(&adapter, "run-1", 3).await;
    assert_eq!(tail, all[3..]);
}

#[tokio::test]
async fn unsupported_controls_and_unknown_runs_are_explicit() {
    let adapter = adapter(FakeRuntime::new(Script::fixture("success.jsonl", 0)));
    assert!(matches!(
        adapter.send_input("run-1", "in-1", "more").await,
        Err(AdapterError::UnsupportedCapability { ref capability, .. }) if capability == capability_keys::SEND_INPUT
    ));
    assert!(matches!(
        adapter
            .answer_approval("run-1", "req-1", ApprovalAnswer::Allow)
            .await,
        Err(AdapterError::UnsupportedCapability { ref capability, .. }) if capability == capability_keys::ANSWER_APPROVAL
    ));
    let first = adapter.events("missing", 0).next().await.unwrap();
    assert!(matches!(first, Err(AdapterError::UnknownRun { .. })));

    let undiscovered = AgyAdapter::default();
    let task = fixtures::task_spec();
    assert!(matches!(
        undiscovered
            .start_run(&task, &fixtures::run_context(&task))
            .await,
        Err(AdapterError::UnsupportedCapability { ref capability, .. }) if capability == capability_keys::MANAGED_RUN
    ));
    assert!(
        undiscovered
            .detect("windows-local")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn dangerous_permission_flags_and_invalid_modes_are_rejected() {
    let runtime = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let task = fixtures::task_spec();
    let context = fixtures::run_context(&task);

    for bad_mode in [
        "dangerously-skip-permissions",
        "bypassPermissions",
        "unknown-mode",
    ] {
        let bad_adapter = AgyAdapter::configured(
            PathBuf::from("C:/Users/user/.gemini/bin/agy.exe"),
            "1.4.7".into(),
            context.host_id.clone(),
            runtime.clone(),
            Duration::from_millis(10),
            PathBuf::from("C:/work"),
            "hi".into(),
            None,
            None,
            Some(bad_mode.into()),
        );
        assert!(matches!(
            bad_adapter.start_run(&task, &context).await,
            Err(AdapterError::Failure {
                kind: FailureKind::Configuration,
                ..
            })
        ));
    }

    for bad_extra in ["--dangerously-skip-permissions", "--hub", "-i"] {
        let bad_adapter = AgyAdapter::with_disable_slash_commands(
            PathBuf::from("C:/Users/user/.gemini/bin/agy.exe"),
            "1.4.7".into(),
            context.host_id.clone(),
            runtime.clone(),
            Duration::from_millis(10),
            PathBuf::from("C:/work"),
            "hi".into(),
            None,
            None,
            None,
            true,
            vec![],
            vec![bad_extra.into()],
        );
        assert!(matches!(
            bad_adapter.start_run(&task, &context).await,
            Err(AdapterError::Failure {
                kind: FailureKind::Configuration,
                ..
            })
        ));
    }
    assert!(runtime.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn resume_builds_conversation_flag_and_native_fork_is_unsupported() {
    let runtime = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let adapter = adapter(runtime.clone());
    let task = fixtures::task_spec();

    let mut resume = fixtures::run_context(&task);
    resume.session.mode = SessionMode::Resume;
    resume.session.source_session_id = Some("session-parent".into());
    adapter.start_run(&task, &resume).await.unwrap();
    let _ = collect(&adapter, &resume.run_id, 0).await;

    let mut fork = fixtures::run_context(&task);
    fork.run_id = "run-fork".into();
    fork.idempotency_key = "run-fork:start".into();
    fork.session.mode = SessionMode::NativeFork;
    fork.session.source_session_id = Some("session-parent".into());
    assert!(matches!(
        adapter.start_run(&task, &fork).await,
        Err(AdapterError::UnsupportedCapability {
            ref capability,
            ..
        }) if capability == capability_keys::NATIVE_FORK
    ));

    let mut missing = fixtures::run_context(&task);
    missing.run_id = "run-missing".into();
    missing.idempotency_key = "run-missing:start".into();
    missing.session.mode = SessionMode::Resume;
    missing.session.source_session_id = None;
    assert!(matches!(
        adapter.start_run(&task, &missing).await,
        Err(AdapterError::Failure {
            kind: FailureKind::Configuration,
            ..
        })
    ));

    // 특정 Turn 기준 재개는 CLI 수단이 없어 프로세스를 띄우기 전에 거부합니다 (Spec §2.1·§7.1).
    let mut at_turn = fixtures::run_context(&task);
    at_turn.run_id = "run-turn-resume".into();
    at_turn.idempotency_key = "run-turn-resume:start".into();
    at_turn.session.mode = SessionMode::Resume;
    at_turn.session.source_session_id = Some("session-parent".into());
    at_turn.session.source_turn_id = Some("turn-1".into());
    assert!(matches!(
        adapter.start_run(&task, &at_turn).await,
        Err(AdapterError::UnsupportedCapability {
            ref capability,
            ..
        }) if capability == capability_keys::NATIVE_RESUME
    ));

    let spawned = runtime.spawned.lock().unwrap();
    assert_eq!(spawned.len(), 1);
    let resume_args: Vec<_> = spawned[0]
        .args
        .iter()
        .map(|a| a.to_str().unwrap())
        .collect();
    assert!(
        resume_args
            .windows(2)
            .any(|w| w == ["--conversation", "session-parent"])
    );
}

#[tokio::test]
async fn data_dir_modes_and_option_rejection_follow_spec_7_5() {
    let task = fixtures::task_spec();
    let context = fixtures::run_context(&task);

    // 1. DefaultCli 모드는 --app_data_dir 인자를 붙이지 않습니다.
    let runtime_cli = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let cli_adapter = adapter(runtime_cli.clone()).with_default_cli_data_dir();
    let _ = run_to_end(&cli_adapter).await;
    let cli_args: Vec<_> = runtime_cli.spawned.lock().unwrap()[0]
        .args
        .iter()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    assert!(!cli_args.iter().any(|a| a.starts_with("--app_data_dir")));

    // 2. --app_data_dir 옵션이 CLI에서 거부된 경우 조용히 다른 디렉터리로 바꾸지 않고 unsupported로 거부합니다 (§7.5 규칙 5).
    let runtime_unsupported = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let rejected_adapter =
        adapter(runtime_unsupported.clone()).with_data_dir_option_supported(false);
    let caps = rejected_adapter.detect(&context.host_id).await.unwrap();
    assert_eq!(
        caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Unsupported
    );
    assert_eq!(
        caps[capability_keys::VSCODE_LISTING].state,
        CapabilityState::Unsupported
    );
    assert!(matches!(
        rejected_adapter.start_run(&task, &context).await,
        Err(AdapterError::UnsupportedCapability {
            ref capability,
            ..
        }) if capability == capability_keys::MANAGED_RUN
    ));
    assert!(runtime_unsupported.spawned.lock().unwrap().is_empty());

    // 3. verify_extension_data_dir는 --app_data_dir=antigravity --version을 호출해 확인합니다.
    let version_runtime = FakeRuntime::new(Script::default());
    version_runtime.cli.lock().unwrap().version = "1.4.7".into();
    let verified = AgyAdapter::verify_extension_data_dir(
        version_runtime.as_ref(),
        std::path::Path::new("C:/Users/user/.gemini/bin/agy.exe"),
        std::path::Path::new("C:/work"),
    )
    .await
    .unwrap();
    assert_eq!(verified, "1.4.7");
    let probe_args: Vec<_> = version_runtime.checks.lock().unwrap()[0]
        .args
        .iter()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    assert_eq!(probe_args, ["--app_data_dir=antigravity", "--version"]);
}

/// Spec §7.6 (DEC-08, AGENT-05): VS Code 확장 대화 목록 표시 모드(`listed` 기본 / `hidden`) 대응과
/// `vscode_listing` Capability 보고를 검증합니다.
#[tokio::test]
async fn vscode_listing_modes_and_capability_follow_spec_7_6() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;

    // 1. 기본값은 Listed이며 ExtensionShared(--app_data_dir=antigravity)와 대응합니다.
    assert_eq!(AgyVsCodeListing::default(), AgyVsCodeListing::Listed);
    assert_eq!(
        AgyDataDirMode::from(AgyVsCodeListing::Listed),
        AgyDataDirMode::ExtensionShared
    );
    assert_eq!(
        AgyDataDirMode::from_vscode_listing(AgyVsCodeListing::Hidden),
        AgyDataDirMode::DefaultCli
    );
    assert_eq!(
        AgyDataDirMode::ExtensionShared.vscode_listing(),
        Some(AgyVsCodeListing::Listed)
    );
    assert_eq!(
        AgyDataDirMode::DefaultCli.vscode_listing(),
        Some(AgyVsCodeListing::Hidden)
    );
    assert_eq!(
        AgyDataDirMode::Custom("custom-dir".into()).vscode_listing(),
        None
    );

    // 2. Adapter 기본 설정은 Listed이고, Hidden으로 바꾸면 --app_data_dir 인자가 생략됩니다.
    let runtime_listed = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let listed_adapter = adapter(runtime_listed.clone());
    assert_eq!(
        listed_adapter.vscode_listing(),
        Some(AgyVsCodeListing::Listed)
    );
    let _ = run_to_end(&listed_adapter).await;
    let listed_args: Vec<_> = runtime_listed.spawned.lock().unwrap()[0]
        .args
        .iter()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    assert!(
        listed_args
            .iter()
            .any(|a| a == "--app_data_dir=antigravity")
    );

    let runtime_hidden = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let hidden_adapter =
        adapter(runtime_hidden.clone()).with_vscode_listing(AgyVsCodeListing::Hidden);
    assert_eq!(
        hidden_adapter.vscode_listing(),
        Some(AgyVsCodeListing::Hidden)
    );
    let _ = run_to_end(&hidden_adapter).await;
    let hidden_args: Vec<_> = runtime_hidden.spawned.lock().unwrap()[0]
        .args
        .iter()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    assert!(!hidden_args.iter().any(|a| a.starts_with("--app_data_dir")));

    // 3. 운영자 설정이 Hidden이어도 Capability는 수단의 지원 여부를 나타내므로 Windows에서는 Supported입니다 (§7.6).
    let hidden_caps = hidden_adapter.detect(&host_id).await.unwrap();
    if cfg!(windows) {
        assert_eq!(
            hidden_caps[capability_keys::VSCODE_LISTING].state,
            CapabilityState::Supported
        );
        assert_eq!(
            hidden_caps[capability_keys::VSCODE_LISTING].evidence_level,
            EvidenceLevel::EnvironmentTested
        );
    } else {
        // Linux에서는 SB-17에 따라 `vscode_listing` 실환경 증거가 없어 `unverified`입니다.
        assert_eq!(
            hidden_caps[capability_keys::VSCODE_LISTING].state,
            CapabilityState::Unverified
        );
    }
    let reason = hidden_caps[capability_keys::VSCODE_LISTING]
        .reason
        .as_deref()
        .expect("vscode_listing reason");
    assert!(reason.contains("--app_data_dir=antigravity"));
    assert!(reason.contains("AGY-DATA-02"));

    // 4. Hidden 모드여도 --app_data_dir 옵션 자체가 CLI에서 거부된 경우 vscode_listing은 Unsupported입니다.
    let hidden_unsupported = hidden_adapter.with_data_dir_option_supported(false);
    let hidden_unsupported_caps = hidden_unsupported.detect(&host_id).await.unwrap();
    assert_eq!(
        hidden_unsupported_caps[capability_keys::VSCODE_LISTING].state,
        CapabilityState::Unsupported
    );
}

#[tokio::test]
async fn detect_reports_only_verified_capabilities_and_host_mismatch() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let runtime = FakeRuntime::new(Script::default());
    let verified = adapter(runtime.clone());
    let caps = verified.detect(&host_id).await.unwrap();
    // H0 D11 (P2·SB-10): 실환경에서 통과한 `native_resume`은 `supported`이고 세부 제한은 `reason`에 적습니다.
    for name in [
        capability_keys::MANAGED_RUN,
        capability_keys::EVENT_STREAM,
        capability_keys::CANCEL,
        capability_keys::NATIVE_RESUME,
    ] {
        assert_eq!(caps[name].state, CapabilityState::Supported, "{name}");
        assert_eq!(
            caps[name].evidence_level,
            EvidenceLevel::EnvironmentTested,
            "{name}"
        );
    }
    if cfg!(windows) {
        assert_eq!(
            caps[capability_keys::VSCODE_LISTING].state,
            CapabilityState::Supported
        );
        assert_eq!(
            caps[capability_keys::VSCODE_LISTING].evidence_level,
            EvidenceLevel::EnvironmentTested
        );
    }
    assert!(
        caps[capability_keys::NATIVE_RESUME]
            .reason
            .as_deref()
            .unwrap()
            .contains("resuming at a specific turn is unsupported")
    );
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

    let unverified = adapter_with_version(runtime, "9.9.9");
    let caps = unverified.detect(&host_id).await.unwrap();
    assert_eq!(
        caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Unverified
    );
    assert_eq!(
        caps[capability_keys::VSCODE_LISTING].state,
        CapabilityState::Unverified
    );
    assert_eq!(
        caps[capability_keys::VSCODE_LISTING].evidence_level,
        EvidenceLevel::ContractTested
    );
    assert_eq!(
        caps[capability_keys::NATIVE_RESUME].state,
        CapabilityState::Unverified
    );
    assert_eq!(
        caps[capability_keys::NATIVE_FORK].state,
        CapabilityState::Unsupported
    );

    let other_host = verified.detect("ssh-linux").await.unwrap();
    assert_eq!(
        other_host[capability_keys::MANAGED_RUN].state,
        CapabilityState::Unsupported
    );
}

// --- PH1-AGY: P2·P3·A2 판정 기준과 사전 점검 ---

#[tokio::test]
async fn preflight_report_lists_every_check_without_calling_the_model() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let runtime = FakeRuntime::new(Script::default());
    let adapter = adapter_with_version(runtime.clone(), "1.5.4");
    let report = adapter.preflight(&host_id).await.unwrap();
    assert!(report.passed(), "{report:?}");
    assert_eq!(report.provider, "agy");
    assert_eq!(report.cli_version, "1.5.4");
    assert!(
        report
            .results
            .iter()
            .any(|r| r.check == PreflightCheck::VersionOutput && r.passed)
    );
    assert!(report.results.iter().any(|r| {
        r.check
            == PreflightCheck::OptionAccepted {
                option: "--app_data_dir=antigravity".into(),
            }
            && r.passed
    }));
    assert!(report.results.iter().any(|r| {
        r.check
            == PreflightCheck::HelpContains {
                flag: "--settings".into(),
            }
            && r.passed
    }));
    // 모든 사전 점검은 StdinMode::Null로 실행되며 Managed Run(`spawned`)을 만들지 않습니다.
    assert!(runtime.spawned.lock().unwrap().is_empty());
    assert!(!runtime.checks.lock().unwrap().is_empty());
    assert!(
        runtime
            .checks
            .lock()
            .unwrap()
            .iter()
            .all(|spec| spec.stdin == StdinMode::Null)
    );
}

#[tokio::test]
async fn detect_accepts_same_minor_line_only_with_passing_preflight_and_uses_live_version() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let platform = host_platform();

    // 1. 같은 major.minor(1.5.4, 내장 1.5.3 증거 또는 추가 증거 기준) + 사전 점검 통과 → supported (A2, H0 D14)
    let runtime = FakeRuntime::new(Script::default());
    let mut adapter = adapter_with_version(runtime.clone(), "1.5.4");
    if !cfg!(windows) {
        adapter = adapter.with_evidence([
            CapabilityEvidence {
                key: capability_keys::MANAGED_RUN.into(),
                provider: "agy".into(),
                host_id: host_id.clone(),
                platform: platform.clone(),
                cli_version: "1.5.3".into(),
                extension_version: None,
                test: "env_completed_run".into(),
                passed: true,
                checked_at: "2026-11-07T00:00:00Z".into(),
                evidence_ref: "test".into(),
            },
            CapabilityEvidence {
                key: capability_keys::NATIVE_RESUME.into(),
                provider: "agy".into(),
                host_id: host_id.clone(),
                platform: platform.clone(),
                cli_version: "1.5.3".into(),
                extension_version: None,
                test: "env_resume".into(),
                passed: true,
                checked_at: "2026-11-07T00:00:00Z".into(),
                evidence_ref: "test".into(),
            },
        ]);
    }
    let caps = adapter.detect(&host_id).await.unwrap();
    assert_eq!(
        caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Supported
    );
    assert_eq!(
        caps[capability_keys::NATIVE_RESUME].state,
        CapabilityState::Supported
    );
    assert!(
        caps[capability_keys::MANAGED_RUN]
            .reason
            .as_deref()
            .unwrap()
            .contains("passed the preflight checks")
    );

    // 2. 탐지 때 버전(1.5.3)과 달리 실행 시점 `--version`이 다른 major.minor(2.0.0)를 보고하면 `unverified`입니다.
    runtime.cli.lock().unwrap().version = "2.0.0".into();
    let caps = adapter.detect(&host_id).await.unwrap();
    assert_eq!(caps[capability_keys::MANAGED_RUN].provider_version, "2.0.0");
    assert_eq!(
        caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Unverified
    );

    // 3. `--version` 출력 형식이 깨지면 버전을 읽지 못해 `unverified`입니다.
    runtime.cli.lock().unwrap().version = "unexpected garbage".into();
    let caps = adapter.detect(&host_id).await.unwrap();
    assert_eq!(
        caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Unverified
    );
    assert!(
        caps[capability_keys::MANAGED_RUN]
            .reason
            .as_deref()
            .unwrap()
            .contains("could not be read")
    );
}

#[tokio::test]
async fn removed_option_makes_dependent_capabilities_unverified() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let platform = host_platform();
    let extra_evidence = |version: &str| {
        [
            capability_keys::MANAGED_RUN,
            capability_keys::EVENT_STREAM,
            capability_keys::CANCEL,
            capability_keys::NATIVE_RESUME,
            capability_keys::VSCODE_LISTING,
        ]
        .into_iter()
        .map(|key| CapabilityEvidence {
            key: key.into(),
            provider: "agy".into(),
            host_id: host_id.clone(),
            platform: platform.clone(),
            cli_version: version.into(),
            extension_version: None,
            test: "env_test".into(),
            passed: true,
            checked_at: "2026-12-27T00:00:00Z".into(),
            evidence_ref: "test".into(),
        })
        .collect::<Vec<_>>()
    };

    // 1. `--conversation`이 없어진 CLI(1.5.4) → `native_resume`만 `unverified`, 나머지는 `supported`
    let runtime = FakeRuntime::new(Script::default());
    runtime.cli.lock().unwrap().removed = vec!["--conversation"];
    let adapter =
        adapter_with_version(runtime.clone(), "1.5.4").with_evidence(extra_evidence("1.5.3"));
    let caps = adapter.detect(&host_id).await.unwrap();
    assert_eq!(
        caps[capability_keys::NATIVE_RESUME].state,
        CapabilityState::Unverified
    );
    assert!(
        caps[capability_keys::NATIVE_RESUME]
            .reason
            .as_deref()
            .unwrap()
            .contains("--conversation")
    );
    assert_eq!(
        caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Supported
    );
    assert_eq!(
        caps[capability_keys::VSCODE_LISTING].state,
        CapabilityState::Supported
    );

    // 2. `--app_data_dir`가 없어진 CLI(1.5.4):
    //    - Listed(ExtensionShared)이면 모든 기능이 `unverified`
    //    - Hidden(DefaultCli)이면 `vscode_listing`만 `unverified`이고 나머지는 `supported`
    let runtime = FakeRuntime::new(Script::default());
    runtime.cli.lock().unwrap().removed = vec!["--app_data_dir"];
    let listed =
        adapter_with_version(runtime.clone(), "1.5.4").with_evidence(extra_evidence("1.5.3"));
    let listed_caps = listed.detect(&host_id).await.unwrap();
    for key in [
        capability_keys::MANAGED_RUN,
        capability_keys::EVENT_STREAM,
        capability_keys::CANCEL,
        capability_keys::NATIVE_RESUME,
        capability_keys::VSCODE_LISTING,
    ] {
        assert_eq!(listed_caps[key].state, CapabilityState::Unverified, "{key}");
    }

    let hidden = adapter_with_version(runtime, "1.5.4")
        .with_evidence(extra_evidence("1.5.3"))
        .with_vscode_listing(AgyVsCodeListing::Hidden);
    let hidden_caps = hidden.detect(&host_id).await.unwrap();
    assert_eq!(
        hidden_caps[capability_keys::VSCODE_LISTING].state,
        CapabilityState::Unverified
    );
    assert_eq!(
        hidden_caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Supported
    );

    // 3. `--settings`가 거부되는 CLI(1.5.4) → 모든 기능이 `unverified`
    let runtime = FakeRuntime::new(Script::default());
    runtime.cli.lock().unwrap().reject_value = Some("--settings");
    let adapter = adapter_with_version(runtime, "1.5.4").with_evidence(extra_evidence("1.5.3"));
    let caps = adapter.detect(&host_id).await.unwrap();
    assert_eq!(
        caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Unverified
    );
    assert!(
        caps[capability_keys::MANAGED_RUN]
            .reason
            .as_deref()
            .unwrap()
            .contains("--settings not accepted")
    );
}

#[tokio::test]
async fn recorded_evidence_ignores_failed_or_other_platform_records() {
    let host_id = fixtures::run_context(&fixtures::task_spec()).host_id;
    let platform = host_platform();
    let other_platform = if platform == "win32-x64" {
        "linux-x64"
    } else {
        "win32-x64"
    };
    let runtime = FakeRuntime::new(Script::default());
    let adapter = adapter_with_version(runtime, "3.2.1").with_evidence([
        // 실패 기록과 다른 플랫폼 기록은 인정하지 않습니다.
        CapabilityEvidence {
            key: capability_keys::MANAGED_RUN.into(),
            provider: "agy".into(),
            host_id: host_id.clone(),
            platform: platform.clone(),
            cli_version: "3.2.1".into(),
            extension_version: None,
            test: "failed".into(),
            passed: false,
            checked_at: "2026-12-27T00:00:00Z".into(),
            evidence_ref: "test".into(),
        },
        CapabilityEvidence {
            key: capability_keys::MANAGED_RUN.into(),
            provider: "agy".into(),
            host_id: host_id.clone(),
            platform: other_platform.into(),
            cli_version: "3.2.1".into(),
            extension_version: None,
            test: "other-os".into(),
            passed: true,
            checked_at: "2026-12-27T00:00:00Z".into(),
            evidence_ref: "test".into(),
        },
        // 같은 플랫폼의 통과 기록은 인정합니다.
        CapabilityEvidence {
            key: capability_keys::CANCEL.into(),
            provider: "agy".into(),
            host_id: host_id.clone(),
            platform,
            cli_version: "3.2.0".into(),
            extension_version: None,
            test: "passed".into(),
            passed: true,
            checked_at: "2026-12-27T00:00:00Z".into(),
            evidence_ref: "test".into(),
        },
    ]);
    let caps = adapter.detect(&host_id).await.unwrap();
    assert_eq!(
        caps[capability_keys::MANAGED_RUN].state,
        CapabilityState::Unverified
    );
    assert_eq!(
        caps[capability_keys::CANCEL].state,
        CapabilityState::Supported
    );
}

// --- PH1-AGY: P4·A1 Task MCP Run 단위 주입 ---

#[tokio::test]
async fn task_mcp_is_injected_into_workspace_plugin_and_cleaned_up() {
    let ws = temp_dir("task-mcp-ws");
    let state = temp_dir("task-mcp-state");
    let cred = state.join("cred.token");
    const SECRET: &str = "SECRET-DO-NOT-LEAK-99";
    std::fs::write(&cred, SECRET).unwrap();

    let runtime = FakeRuntime::new(Script::fixture("task-mcp-call.jsonl", 0));
    let observed_files = Arc::new(Mutex::new(None::<(String, String)>));
    {
        let observed = observed_files.clone();
        let ws_clone = ws.clone();
        *runtime.on_spawn.lock().unwrap() = Some(Arc::new(move |_spec| {
            let plugin_dir = ws_clone.join(".agents/plugins").join(PLUGIN_NAME);
            let plugin_json = std::fs::read_to_string(plugin_dir.join("plugin.json")).unwrap();
            let mcp_json = std::fs::read_to_string(plugin_dir.join("mcp_config.json")).unwrap();
            *observed.lock().unwrap() = Some((plugin_json, mcp_json));
        }));
    }

    let adapter = adapter_in(runtime.clone(), ws.clone(), "Call telos_probe");
    let task = fixtures::task_spec();
    let mut ctx = fixtures::run_context(&task);
    ctx.task_mcp = Some(TaskMcpBinding {
        server_name: "telosweaver".into(),
        command: "C:/bin/telos-weaver.exe".into(),
        args: vec!["mcp".into(), "--stdio".into()],
        credential_file: cred.display().to_string(),
    });
    adapter.start_run(&task, &ctx).await.unwrap();
    let events = collect(&adapter, &ctx.run_id, 0).await;

    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let p = payloads(&events);
    // `call_mcp_tool`이 `mcp(<server>/<tool>)` 이름으로 정규화됩니다.
    assert!(p.iter().any(|item| matches!(
        item,
        ProviderEventPayload::ToolCompleted(t)
            if t.name == "mcp(telos-task_telosweaver/telos_probe)"
                && t.outcome == ToolOutcome::Succeeded
    )));

    // 실행 시점 플러그인 파일 내용 확인: 자격 원문이 없고 환경 변수 경로만 있습니다.
    let (plugin_json, mcp_json) = observed_files
        .lock()
        .unwrap()
        .clone()
        .expect("plugin files existed at spawn time");
    let plugin_val: serde_json::Value = serde_json::from_str(&plugin_json).unwrap();
    assert_eq!(plugin_val["name"], PLUGIN_NAME);
    let mcp_val: serde_json::Value = serde_json::from_str(&mcp_json).unwrap();
    assert_eq!(
        mcp_val["mcpServers"]["telosweaver"]["command"],
        "C:/bin/telos-weaver.exe"
    );
    assert_eq!(
        mcp_val["mcpServers"]["telosweaver"]["env"][TASK_MCP_CREDENTIAL_FILE_ENV],
        cred.display().to_string()
    );
    assert!(!mcp_json.contains(SECRET));

    // `--settings` 인자 확인
    let args = strings(&runtime.spawned.lock().unwrap()[0].args);
    let settings_idx = args.iter().position(|a| a == "--settings").unwrap();
    let settings: serde_json::Value = serde_json::from_str(&args[settings_idx + 1]).unwrap();
    assert_eq!(
        settings["permissions"]["allow"],
        serde_json::json!(["mcp(telos-task_telosweaver/*)"])
    );
    assert!(!args.iter().any(|a| a.contains(SECRET)));

    // Run 종료 후 `.agents/`가 정리되었고 자격 파일은 그대로입니다(폐기는 Core 몫).
    assert!(!ws.join(".agents").exists());
    assert_eq!(std::fs::read_to_string(&cred).unwrap(), SECRET);

    // `taskMcp`가 없는 Run은 `.agents/`와 `--settings`를 쓰지 않습니다.
    let mut plain_ctx = fixtures::run_context(&task);
    plain_ctx.run_id = "run-plain".into();
    plain_ctx.idempotency_key = "run-plain:start".into();
    plain_ctx.task_mcp = None;
    *runtime.on_spawn.lock().unwrap() = None;
    adapter.start_run(&task, &plain_ctx).await.unwrap();
    let _ = collect(&adapter, &plain_ctx.run_id, 0).await;
    let plain_args = strings(&runtime.spawned.lock().unwrap()[1].args);
    assert!(!plain_args.iter().any(|a| a == "--settings"));
    assert!(!ws.join(".agents").exists());

    let _ = std::fs::remove_dir_all(&ws);
    let _ = std::fs::remove_dir_all(&state);
}

#[tokio::test]
async fn task_mcp_preserves_existing_agents_directory_and_user_files() {
    let ws = temp_dir("existing-agents");
    let state = temp_dir("existing-agents-state");
    let cred = state.join("cred.token");
    std::fs::write(&cred, "secret").unwrap();

    // Workspace에 이미 사용자의 `.agents/`와 다른 플러그인이 있습니다 (A1).
    let user_note = ws.join(".agents/user-note.txt");
    let user_plugin = ws.join(".agents/plugins/user-plugin/plugin.json");
    std::fs::create_dir_all(user_plugin.parent().unwrap()).unwrap();
    std::fs::write(&user_note, "keep me").unwrap();
    std::fs::write(&user_plugin, r#"{"name":"user-plugin"}"#).unwrap();

    let runtime = FakeRuntime::new(Script::fixture("task-mcp-call.jsonl", 0));
    let adapter = adapter_in(runtime, ws.clone(), "hi");
    let task = fixtures::task_spec();
    let mut ctx = fixtures::run_context(&task);
    ctx.task_mcp = Some(TaskMcpBinding {
        server_name: "telosweaver".into(),
        command: "telos-weaver".into(),
        args: vec!["mcp".into()],
        credential_file: cred.display().to_string(),
    });
    adapter.start_run(&task, &ctx).await.unwrap();
    let _ = collect(&adapter, &ctx.run_id, 0).await;

    // 우리 플러그인 폴더만 사라지고 사용자 파일과 폴더는 그대로 남습니다.
    assert!(!ws.join(".agents/plugins").join(PLUGIN_NAME).exists());
    assert_eq!(std::fs::read_to_string(&user_note).unwrap(), "keep me");
    assert_eq!(
        std::fs::read_to_string(&user_plugin).unwrap(),
        r#"{"name":"user-plugin"}"#
    );

    // 같은 이름의 플러그인 폴더가 이미 존재하면 덮어쓰지 않고 거부합니다.
    let pre_existing = ws.join(".agents/plugins").join(PLUGIN_NAME);
    std::fs::create_dir_all(&pre_existing).unwrap();
    let sentinel = pre_existing.join("keep.txt");
    std::fs::write(&sentinel, "do not touch").unwrap();
    let mut ctx2 = fixtures::run_context(&task);
    ctx2.run_id = "run-conflict".into();
    ctx2.idempotency_key = "run-conflict:start".into();
    ctx2.task_mcp = ctx.task_mcp.clone();
    assert!(matches!(
        adapter.start_run(&task, &ctx2).await,
        Err(AdapterError::Failure {
            kind: FailureKind::Configuration,
            ..
        })
    ));
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "do not touch");

    let _ = std::fs::remove_dir_all(&ws);
    let _ = std::fs::remove_dir_all(&state);
}

#[tokio::test]
async fn task_mcp_invalid_bindings_and_spawn_failure_leave_no_files() {
    let ws = temp_dir("task-mcp-bad");
    let state = temp_dir("task-mcp-bad-state");
    let cred = state.join("cred.token");
    std::fs::write(&cred, "secret").unwrap();
    let runtime = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let adapter = adapter_in(runtime.clone(), ws.clone(), "hi");
    let task = fixtures::task_spec();

    let bad_cases = [
        TaskMcpBinding {
            server_name: "bad/name".into(),
            command: "telos-weaver".into(),
            args: vec![],
            credential_file: cred.display().to_string(),
        },
        TaskMcpBinding {
            server_name: "telosweaver".into(),
            command: "".into(),
            args: vec![],
            credential_file: cred.display().to_string(),
        },
        TaskMcpBinding {
            server_name: "telosweaver".into(),
            command: "telos-weaver".into(),
            args: vec![],
            credential_file: "relative/cred.token".into(),
        },
        TaskMcpBinding {
            server_name: "telosweaver".into(),
            command: "telos-weaver".into(),
            args: vec![],
            credential_file: state.join("missing.token").display().to_string(),
        },
    ];
    for (idx, binding) in bad_cases.into_iter().enumerate() {
        let mut ctx = fixtures::run_context(&task);
        ctx.run_id = format!("run-bad-{idx}");
        ctx.idempotency_key = format!("run-bad-{idx}:start");
        ctx.task_mcp = Some(binding);
        assert!(matches!(
            adapter.start_run(&task, &ctx).await,
            Err(AdapterError::Failure {
                kind: FailureKind::Configuration,
                ..
            })
        ));
        assert!(!ws.join(".agents").exists());
    }

    // 프로세스 시작에 실패해도 주입 폴더를 즉시 정리합니다.
    runtime.fail_spawn.store(true, Ordering::SeqCst);
    let mut ctx = fixtures::run_context(&task);
    ctx.run_id = "run-spawn-fail".into();
    ctx.idempotency_key = "run-spawn-fail:start".into();
    ctx.task_mcp = Some(TaskMcpBinding {
        server_name: "telosweaver".into(),
        command: "telos-weaver".into(),
        args: vec![],
        credential_file: cred.display().to_string(),
    });
    assert!(matches!(
        adapter.start_run(&task, &ctx).await,
        Err(AdapterError::Failure {
            kind: FailureKind::StartFailed,
            ..
        })
    ));
    assert!(!ws.join(".agents").exists());

    let _ = std::fs::remove_dir_all(&ws);
    let _ = std::fs::remove_dir_all(&state);
}

// --- PH1-AGY: P5 Capsule 입력 ---

#[tokio::test]
async fn capsule_starts_a_new_session_with_body_and_requires_capsule_version() {
    let runtime = FakeRuntime::new(Script::fixture("success.jsonl", 0));
    let adapter = adapter_in(
        runtime.clone(),
        PathBuf::from("C:/work"),
        "CAPSULE_BODY: project color is teal",
    );
    let task = fixtures::task_spec();

    // `capsuleVersionId`가 없으면 실행 전에 거부합니다 (REQ1-003, P5).
    let mut missing = fixtures::run_context(&task);
    missing.run_id = "run-cap-missing".into();
    missing.idempotency_key = "run-cap-missing:start".into();
    missing.session.mode = SessionMode::Capsule;
    missing.session.capsule_version_id = None;
    assert!(matches!(
        adapter.start_run(&task, &missing).await,
        Err(AdapterError::Failure {
            kind: FailureKind::Configuration,
            ..
        })
    ));
    assert!(runtime.spawned.lock().unwrap().is_empty());

    // `sourceSessionId`가 함께 들어 있어도 `--conversation`을 붙이지 않고 새 세션으로 시작합니다.
    let mut capsule = fixtures::run_context(&task);
    capsule.run_id = "run-cap-ok".into();
    capsule.idempotency_key = "run-cap-ok:start".into();
    capsule.session.mode = SessionMode::Capsule;
    capsule.session.source_session_id = Some("previous-session-id".into());
    capsule.session.capsule_version_id = Some("capv-1".into());
    adapter.start_run(&task, &capsule).await.unwrap();
    let events = collect(&adapter, &capsule.run_id, 0).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));

    let args = strings(&runtime.spawned.lock().unwrap()[0].args);
    assert!(!args.iter().any(|a| a == "--conversation"));
    let stdin = String::from_utf8(runtime.stdin.lock().unwrap().clone()).unwrap();
    let msg: serde_json::Value = serde_json::from_str(stdin.trim_end()).unwrap();
    assert_eq!(
        msg["message"]["content"],
        "CAPSULE_BODY: project color is teal"
    );
}

// --- Spec §7.3: 첫 Turn 완료 뒤 Provider가 이어가는 출력 차단 ---

#[tokio::test]
async fn continuation_after_result_is_not_recorded_and_stops_the_process() {
    let mut script = Script::fixture("success.jsonl", 0);
    script.lines.push(
        br#"{"event":"step_update","step_update":{"conversation_id":"72037980-2e05-44b8-bfd5-17d21149859e","step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"SECOND_TURN"}}"#.to_vec(),
    );
    script.lines.push(
        br#"{"event":"result","result":{"conversation_id":"72037980-2e05-44b8-bfd5-17d21149859e","status":"SUCCESS","response":"SECOND_TURN","duration_seconds":1.0,"num_turns":2,"usage":{"input_tokens":10,"output_tokens":2,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":12}}}"#.to_vec(),
    );
    script.hang = true;
    let adapter = adapter(FakeRuntime::new(script));
    let events = run_to_end(&adapter).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let p = payloads(&events);
    assert!(!p.iter().any(
        |item| matches!(item, ProviderEventPayload::TextDelta(t) if t.text.contains("SECOND_TURN"))
    ));
    let turns = p
        .iter()
        .filter(|item| matches!(item, ProviderEventPayload::TurnFinished(_)))
        .count();
    assert_eq!(turns, 1);
    let _ = Path::new(".");
}

/// Spec §7.3 (PH1-AGY 1.6.4 관찰): `step_update`가 `state: "DONE"`으로 오더라도
/// `run_command`가 실행되지 못했거나(`Command failed to run`) 0이 아닌 종료 코드로 끝난 경우,
/// 또는 구조화 `error`/`is_error`/`exit_code` 필드가 실패를 가리키는 경우 `Succeeded`로 보고하지 않습니다.
#[tokio::test]
async fn done_tool_step_with_command_failure_is_not_reported_as_succeeded() {
    let script = Script {
        lines: vec![
            br#"{"event":"init","conversation_id":"9de9cc64-e6a5-4baf-af77-c93a21be650a","init":{"model":"gemini-4-carbon-low","cwd":"C:\\work","tools":["run_command","read_file"],"permission_mode":"request-review"}}"#.to_vec(),
            // 1. agy 1.6.4 실제 실패 출력: state == "DONE"이지만 명령 실행 자체가 실패함
            br#"{"event":"step_update","step_update":{"conversation_id":"9de9cc64-e6a5-4baf-af77-c93a21be650a","step_index":1,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"'whoami'"}}}}"#.to_vec(),
            br#"{"event":"step_update","step_update":{"conversation_id":"9de9cc64-e6a5-4baf-af77-c93a21be650a","step_index":1,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"'whoami'"},"output":"Command failed to run: failed to build host shell injection: failed to format agentapi script: Shell Injection Detected.\n\nNo output from the command."}}}"#.to_vec(),
            // 2. 0이 아닌 종료 코드로 끝난 run_command → Failed
            br#"{"event":"step_update","step_update":{"conversation_id":"9de9cc64-e6a5-4baf-af77-c93a21be650a","step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"false"},"output":"Command exited with code 1.\n\nNo output from the command."}}}"#.to_vec(),
            // 3. 종료 코드 0으로 끝난 run_command → Succeeded
            br#"{"event":"step_update","step_update":{"conversation_id":"9de9cc64-e6a5-4baf-af77-c93a21be650a","step_index":3,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"whoami"},"output":"Command exited with code 0.\n\nCommand output:\nuser\n"}}}"#.to_vec(),
            // 4. 구조화 error 필드가 있는 DONE 도구(권한 거부) → Denied
            br#"{"event":"step_update","step_update":{"conversation_id":"9de9cc64-e6a5-4baf-af77-c93a21be650a","step_index":4,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","error":{"type":"TOOL_ERROR","message":"permission check failed for command \"whoami\": Permission denied for command(whoami). Matches user-configured deny rule."}}}}"#.to_vec(),
            // 5. read_file 출력에 같은 문구가 들어 있어도 run_command가 아니므로 Succeeded
            br#"{"event":"step_update","step_update":{"conversation_id":"9de9cc64-e6a5-4baf-af77-c93a21be650a","step_index":5,"state":"DONE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","output":"Command failed to run: literal log file text"}}}"#.to_vec(),
            br#"{"event":"result","result":{"conversation_id":"9de9cc64-e6a5-4baf-af77-c93a21be650a","status":"SUCCESS","response":"done\n","duration_seconds":1.0,"num_turns":1,"usage":{"input_tokens":100,"output_tokens":5,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":105}}}"#.to_vec(),
        ],
        stderr_lines: vec![],
        lines_on_exit: vec![],
        exit_code: Some(0),
        hang: false,
    };
    let adapter = adapter(FakeRuntime::new(script));
    let events = run_to_end(&adapter).await;
    assert_eq!(check_run_events(&events), Ok(RunTermination::ProcessExited));
    let completed: Vec<_> = payloads(&events)
        .into_iter()
        .filter_map(|p| match p {
            ProviderEventPayload::ToolCompleted(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(completed.len(), 5);
    assert_eq!(
        (completed[0].name.as_str(), completed[0].outcome),
        ("run_command", ToolOutcome::Failed)
    );
    assert_eq!(
        (completed[1].name.as_str(), completed[1].outcome),
        ("run_command", ToolOutcome::Failed)
    );
    assert_eq!(
        (completed[2].name.as_str(), completed[2].outcome),
        ("run_command", ToolOutcome::Succeeded)
    );
    assert_eq!(
        (completed[3].name.as_str(), completed[3].outcome),
        ("run_command", ToolOutcome::Denied)
    );
    assert_eq!(
        (completed[4].name.as_str(), completed[4].outcome),
        ("read_file", ToolOutcome::Succeeded)
    );
}

#[test]
fn cli_rule_matches_supported_platforms() {
    let win = AgyAdapter::cli_rule("win32-x64").unwrap();
    assert_eq!(win.extension_id, "google.google-antigravity");
    assert_eq!(win.binary_name, "agy.exe");
    assert_eq!(
        win.binary,
        CliBinaryRule::Managed {
            home_relative_path: PathBuf::from(".gemini/bin/agy.exe"),
        }
    );

    let linux = AgyAdapter::cli_rule("linux-x64").unwrap();
    assert_eq!(linux.binary_name, "agy");
    assert_eq!(
        linux.binary,
        CliBinaryRule::Managed {
            home_relative_path: PathBuf::from(".gemini/bin/agy"),
        }
    );

    assert!(AgyAdapter::cli_rule("freebsd-x64").is_none());
}
