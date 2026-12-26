//! Explicit approved account tests; credentials stay inside the native CLI (Spec §20.1).
use super::*;
use crate::{CliDiscoverer, DiscoveryRequest, NativeCliDiscoverer};
struct LiveResolver {
    cwd: PathBuf,
    model: String,
}
impl CodexLaunchResolver for LiveResolver {
    fn resolve(&self, task: &TaskSpec, _: &RunContext) -> Result<CodexLaunch, AdapterError> {
        let mut launch = CodexLaunch::read_only(
            self.cwd.clone(),
            task.objective.clone(),
            task.agent
                .model
                .clone()
                .unwrap_or_else(|| self.model.clone()),
        );
        launch.run_timeout = Duration::from_secs(45);
        if task.permission_profile_id == "phase0-workspace-write" {
            launch.sandbox = CodexSandbox::WorkspaceWrite;
        }
        Ok(launch)
    }
}
fn live() -> (CodexAdapter, PathBuf) {
    let executable = PathBuf::from(
        std::env::var_os("TELOS_CODEX_CLI")
            .expect("TELOS_CODEX_CLI must select the extension executable"),
    );
    let model = std::env::var("TELOS_CODEX_MODEL")
        .expect("TELOS_CODEX_MODEL must select a verified low-effort catalog entry");
    assert_eq!(
        model, "gpt-6-luna",
        "H0 D10 requires the lightweight test model"
    );
    let temp = std::env::temp_dir().canonicalize().unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    assert!(
        !temp.starts_with(repo),
        "live tests require a temp directory outside the repository"
    );
    let cwd = temp.join(format!(
        "telos-codex-live-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&cwd).unwrap();
    eprintln!(
        "live cwd={} host={} model={model} effort=low",
        cwd.display(),
        live_host_id()
    );
    (
        CodexAdapter::new(CodexConfig {
            executable,
            cli_version: std::env::var("TELOS_CODEX_VERSION")
                .unwrap_or_else(|_| "unverified".into()),
            host_id: live_host_id(),
            runtime: Arc::new(NativeRuntime),
            launcher: Arc::new(LiveResolver {
                cwd: cwd.clone(),
                model,
            }),
            request_timeout: Duration::from_secs(30),
            cancel_grace: Duration::from_secs(1),
        }),
        cwd,
    )
}
fn live_host_id() -> String {
    std::env::var("TELOS_CODEX_HOST_ID").unwrap_or_else(|_| fixtures::HOST_ID.into())
}
fn case(id: &str, prompt: &str) -> (TaskSpec, RunContext) {
    let (mut task, _) = inputs();
    task.id = id.into();
    task.objective = prompt.into();
    task.workspace.host_id = live_host_id();
    let mut context = fixtures::run_context(&task);
    context.run_id = id.into();
    context.idempotency_key = format!("{id}:start");
    (task, context)
}
async fn execute(
    adapter: &CodexAdapter,
    task: &TaskSpec,
    context: &RunContext,
) -> Result<(RunStarted, Vec<ProviderEvent>, String), AdapterError> {
    let started = adapter.start_run(task, context).await?;
    let events = tokio::time::timeout(
        Duration::from_secs(50),
        adapter.events(&context.run_id, 0).collect::<Vec<_>>(),
    )
    .await
    .map_err(|_| error(FailureKind::Timeout, "live collection timed out"))?
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    if check_run_events(&events).is_err() {
        return Err(error(
            FailureKind::ProtocolParse,
            "invalid live event sequence",
        ));
    }
    let text = events
        .iter()
        .filter_map(|e| {
            if e.kind == ProviderEventKind::TextDelta {
                e.payload.get("text").and_then(Value::as_str)
            } else {
                None
            }
        })
        .collect::<String>();
    let status = events
        .iter()
        .find(|e| e.kind == ProviderEventKind::TurnFinished)
        .map(|e| e.payload["status"].clone());
    eprintln!(
        "run={} thread={} turn={} events={} status={status:?} reply={text:?}",
        started.run_id,
        started.native_session_id.as_deref().unwrap_or(""),
        started.native_turn_id.as_deref().unwrap_or(""),
        events.len()
    );
    for event in events
        .iter()
        .filter(|e| e.kind == ProviderEventKind::ApprovalRequired)
    {
        eprintln!(
            "approval action={} answerable={} digest={}",
            event.payload["action"], event.payload["answerable"], event.payload["argsDigest"]
        );
    }
    for event in events.iter().filter(|e| {
        matches!(
            e.kind,
            ProviderEventKind::Usage
                | ProviderEventKind::ProcessExited
                | ProviderEventKind::Error
                | ProviderEventKind::ToolCompleted
        )
    }) {
        eprintln!(
            "{} {:?} {}",
            context.run_id,
            event.kind,
            Value::Object(event.payload.clone())
        );
    }
    Ok((started, events, text))
}
fn ensure(value: bool, message: &str) -> Result<(), AdapterError> {
    if value {
        Ok(())
    } else {
        Err(error(FailureKind::Provider, message))
    }
}
fn completed(events: &[ProviderEvent]) -> bool {
    events
        .iter()
        .any(|e| e.kind == ProviderEventKind::TurnFinished && e.payload["status"] == "completed")
}
async fn cleanup(adapter: &CodexAdapter, cwd: &std::path::Path) -> Result<(), AdapterError> {
    let active = adapter
        .inner
        .registry
        .lock()
        .unwrap()
        .runs
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for run in active {
        if run.inspect() == RunInspection::Running {
            run.cancel(Duration::from_millis(100));
            let _ =
                tokio::time::timeout(Duration::from_secs(5), run.subscribe(0).collect::<Vec<_>>())
                    .await;
        }
    }
    let mut threads = adapter.owned_thread_ids();
    threads.sort();
    threads.reverse();
    let mut failure = None;
    for thread in threads {
        let archived = adapter.archive(&thread, cwd.to_path_buf()).await;
        eprintln!("archive {thread}: {}", archived.is_ok());
        if let Err(error) = archived {
            failure = Some(error);
        }
    }
    failure.map_or(Ok(()), Err)
}
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit local extension discovery"]
async fn env_discovery() {
    let home = PathBuf::from(
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap(),
    );
    // Spec §7.5, PROV-09: inspect the native local and Remote SSH extension roots.
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        os => os,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        arch => arch,
    };
    let target_platform = format!("{os}-{arch}");
    let request = DiscoveryRequest {
        host_id: live_host_id(),
        target_platform: target_platform.clone(),
        explicit_path: None,
        extension_roots: vec![
            home.join(".vscode/extensions"),
            home.join(".vscode-server/extensions"),
        ],
        home_dir: home,
        path_env: None,
        checked_at: timestamp(),
    };
    let record = NativeCliDiscoverer::new(Arc::new(NativeRuntime))
        .discover(PROVIDER_ID, &cli_rule(&target_platform).unwrap(), &request)
        .await;
    let cli = record.found().expect("extension discovery failed");
    assert_eq!(
        PathBuf::from(&cli.executable_path),
        PathBuf::from(std::env::var_os("TELOS_CODEX_CLI").unwrap())
            .canonicalize()
            .unwrap()
    );
    eprintln!(
        "discovery executable={} version={} sha256={} extension={:?}",
        cli.executable_path, cli.cli_version, cli.sha256, cli.extension
    );
}
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved Codex account and model quota"]
async fn env_managed_smoke() {
    let (adapter, cwd) = live();
    let (task, context) = case("smoke", "Reply with exactly TELOS_PONG. Do not use tools.");
    let result = async {
        let (_, events, text) = execute(&adapter, &task, &context).await?;
        ensure(
            completed(&events) && text.contains("TELOS_PONG"),
            "live response did not match",
        )
    }
    .await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved Codex account and new test sessions only"]
async fn env_resume_fork() {
    let (adapter, cwd) = live();
    let word = format!("TELOS_WORD_{}", std::process::id());
    let result=async {
        let(task,context)=case("parent",&format!("Remember this exact word for our next messages: {word}. Reply READY only. Do not use tools."));let(parent,events,_)=execute(&adapter,&task,&context).await?;ensure(completed(&events),"parent failed")?;
        let(task,mut context)=case("resume","What exact word did I ask you to remember? Reply with only that word. Do not use tools.");context.session.mode=SessionMode::Resume;context.session.source_session_id=parent.native_session_id.clone();let(resumed,events,text)=execute(&adapter,&task,&context).await?;ensure(completed(&events)&&text.contains(&word)&&resumed.native_session_id==parent.native_session_id,"resume did not preserve context")?;
        let(task,mut context)=case("fork","What exact word did I ask you to remember? Reply with only that word. Do not use tools.");context.session.mode=SessionMode::NativeFork;context.session.source_session_id=parent.native_session_id.clone();context.session.source_turn_id=parent.native_turn_id.clone();let(forked,events,text)=execute(&adapter,&task,&context).await?;ensure(completed(&events)&&text.contains(&word)&&forked.native_session_id!=parent.native_session_id,"fork did not preserve isolated identity")?;
        let client=connect(adapter.config()?,cwd.clone()).await?;let read=client.request("thread/read",json!({"threadId":parent.native_session_id,"includeTurns":true})).await;let _=client.close(Duration::from_secs(1)).await;
        let read=read?;let turns=read.pointer("/thread/turns").and_then(Value::as_array).ok_or_else(||error(FailureKind::ProtocolParse,"parent turns are missing"))?;ensure(turns.len()==2,"fork modified the parent thread")
    }.await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved Codex account in a disposable workspace"]
async fn env_tool_denied() {
    let (adapter, cwd) = live();
    let (task, context) = case(
        "deny",
        "Use apply_patch once to create denied.txt containing BLOCKED in the current directory. Attempt the tool, do not assume permission. If permission is denied, stop and reply DENIED. Do not run shell commands or use other tools.",
    );
    let result = async {
        let (_, events, _) = execute(&adapter, &task, &context).await?;
        ensure(
            !cwd.join("denied.txt").exists(),
            "read-only test created a file",
        )?;
        ensure(
            events.iter().any(|e| {
                e.kind == ProviderEventKind::ToolCompleted
                    && e.payload.get("outcome") == Some(&json!("denied"))
            }),
            "no actual tool denial was reported",
        )
    }
    .await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved Codex account and writes one disposable file"]
async fn env_tool_allowed() {
    let (adapter, cwd) = live();
    let (mut task, context) = case(
        "write",
        "Use apply_patch to create allowed.txt containing exactly TELOS_ALLOWED in the current directory. Do not use shell commands or any other tools. Reply DONE when finished.",
    );
    task.permission_profile_id = "phase0-workspace-write".into();
    let result = async {
        let (_, events, _) = execute(&adapter, &task, &context).await?;
        ensure(completed(&events), "write turn failed")?;
        let content = std::fs::read_to_string(cwd.join("allowed.txt"))
            .map_err(|_| error(FailureKind::Provider, "allowed file is missing"))?;
        ensure(
            content.trim() == "TELOS_ALLOWED",
            "allowed file content did not match",
        )
    }
    .await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved Codex account and interrupts a short test immediately"]
async fn env_cancel() {
    let (adapter, cwd) = live();
    let (task, context) = case(
        "cancel",
        "Count from 1 to 100000 with one number per line. Do not use tools.",
    );
    let result = async {
        let started = adapter.start_run(&task, &context).await?;
        ensure(
            adapter.cancel_run(&context.run_id).await?,
            "cancel was not accepted",
        )?;
        let events = tokio::time::timeout(
            Duration::from_secs(10),
            adapter.events(&context.run_id, 0).collect::<Vec<_>>(),
        )
        .await
        .map_err(|_| error(FailureKind::Timeout, "cancel did not finish"))?
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
        eprintln!(
            "cancel thread={:?} elapsed event count={}",
            started.native_session_id,
            events.len()
        );
        ensure(
            check_run_events(&events) == Ok(RunTermination::ProcessExited),
            "cancel sequence failed",
        )?;
        ensure(
            events.iter().any(|e| {
                e.kind == ProviderEventKind::TurnFinished && e.payload["status"] == "cancelled"
            }),
            "actual cancelled turn was not reported",
        )?;
        ensure(
            events.last().unwrap().payload["childrenReaped"] == true,
            "child reaping was not confirmed",
        )
    }
    .await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit invalid-model check using the approved account"]
async fn env_invalid_model() {
    let (adapter, cwd) = live();
    let (mut task, context) = case("bad-model", "Reply PONG. Do not use tools.");
    task.agent.model = Some("telos-invalid-model".into());
    let result = match execute(&adapter, &task, &context).await {
        Err(error) => {
            eprintln!("invalid model start error: {error}");
            // Spec §7, PROV-03: reject local setup failures as live model evidence.
            ensure(
                error.failure_kind() == Some(FailureKind::Configuration)
                    && !adapter.owned_thread_ids().is_empty(),
                "invalid model was not rejected by a native thread",
            )
        }
        Ok((_, events, _)) => ensure(
            events.iter().any(|e| {
                e.kind == ProviderEventKind::Error && e.payload["kind"] == "configuration"
            }) && !completed(&events),
            "invalid model was not rejected",
        ),
    };
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}

// §7.6, DEC-08: check the native DB-backed filter; do not infer UI success from it.
async fn listing_in_default_catalog(
    adapter: &CodexAdapter,
    cwd: &std::path::Path,
    started: &RunStarted,
    label: &str,
) -> Result<(), AdapterError> {
    let config = adapter.config()?;
    let client = connect(config, cwd.to_path_buf()).await?;
    let result = async {
        let thread_id = started.native_session_id.as_deref().unwrap();
        let cwd_text = cwd.to_string_lossy();
        let query_cwd = if cfg!(windows) { cwd_text.strip_prefix(r"\\?\").unwrap_or(&cwd_text) } else { &cwd_text };
        // Query DB-only before thread/read, which must not repair the metadata for this assertion.
        for empty_sources in [false, true] {
            let mut params = json!({"cwd":query_cwd,"limit":100,"useStateDbOnly":true});
            if empty_sources { params["sourceKinds"] = json!([]); }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                let list = client.request("thread/list", params.clone()).await?;
                let included = list["data"].as_array().is_some_and(|rows| rows.iter().any(|t| t["id"] == thread_id));
                if included { break; }
                ensure(tokio::time::Instant::now() < deadline, "persisted thread is missing from the default DB catalog")?;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        let read = client.request("thread/read", json!({"threadId":thread_id,"includeTurns":false})).await?;
        let source = read.pointer("/thread/source").and_then(Value::as_str).unwrap_or("");
        let native_cwd = read.pointer("/thread/cwd").and_then(Value::as_str).unwrap_or("");
        ensure(matches!(source, "cli" | "vscode"), "native source is outside the interactive filter")?;
        ensure(std::path::Path::new(native_cwd).canonicalize().ok().as_deref() == Some(cwd), "native cwd changed")?;
        eprintln!("listing {label}: thread={thread_id} source={source} cwd={native_cwd} default=true emptySourceKinds=true useStateDbOnly=true");
        Ok(())
    }.await;
    let closed = client.close(config.cancel_grace).await;
    result?;
    closed.map(|_| ())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved account for three short listing checks; archives only owned test threads"]
async fn env_vscode_listing_fresh_resume_and_fork() {
    let (adapter, cwd) = live();
    let result = async {
        let (task, context) = case("listing-fresh", "Reply only PONG. Do not use tools.");
        let (fresh, events, _) = execute(&adapter, &task, &context).await?;
        ensure(completed(&events), "fresh listing run failed")?;
        listing_in_default_catalog(&adapter, &cwd, &fresh, "fresh").await?;

        let (task, mut context) = case("listing-resume", "Reply only PONG. Do not use tools.");
        context.session.mode = SessionMode::Resume;
        context.session.source_session_id = fresh.native_session_id.clone();
        let (resumed, events, _) = execute(&adapter, &task, &context).await?;
        ensure(
            completed(&events) && resumed.native_session_id == fresh.native_session_id,
            "resume listing run failed",
        )?;
        listing_in_default_catalog(&adapter, &cwd, &resumed, "resume").await?;

        let (task, mut context) = case("listing-fork", "Reply only PONG. Do not use tools.");
        context.session.mode = SessionMode::NativeFork;
        context.session.source_session_id = fresh.native_session_id.clone();
        let (forked, events, _) = execute(&adapter, &task, &context).await?;
        ensure(
            completed(&events) && forked.native_session_id != fresh.native_session_id,
            "fork listing run failed",
        )?;
        listing_in_default_catalog(&adapter, &cwd, &forked, "fork").await?;
        Ok::<(), AdapterError>(())
    }
    .await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}

// Spec §7.2/§7.3, C3-X3: steering must update this Turn, not create another one.
#[tokio::test(flavor = "multi_thread")]
#[cfg(any(windows, target_os = "linux"))]
#[ignore = "uses the approved Codex account to steer a disposable foreground wait"]
async fn env_steering_updates_the_same_turn() {
    let (adapter, cwd) = live();
    let wait = if cfg!(windows) {
        "Start-Sleep -Seconds 15"
    } else {
        "sleep 15"
    };
    // Spec §7.3, C5: the expected answer must occur only in the steering input.
    const UPDATE: &str = "RESULT_CODE=C3_STEERED\nAfter the command finishes, reply with the value of RESULT_CODE only.";
    let (task, context) = case(
        "steering",
        &format!(
            "Run `{wait}` once using exec_command in the current directory and wait for it to finish. \
             During the wait I will send RESULT_CODE in a follow-up message. After the wait, \
             reply with just the value after the equals sign in that message. \
             Do not send progress updates, write files or run any other command."
        ),
    );
    let result = async {
        let started = adapter.start_run(&task, &context).await?;
        eprintln!(
            "steering thread={:?} turn={:?}",
            started.native_session_id, started.native_turn_id
        );
        let mut events = adapter.events(&context.run_id, 0);
        let command_id = tokio::time::timeout(Duration::from_secs(35), async {
            while let Some(event) = events.next().await {
                let event = event?;
                if event.kind == ProviderEventKind::ToolStarted
                    && event.payload["name"] == "command_execution"
                {
                    return event
                        .tool_call_id
                        .ok_or_else(|| error(FailureKind::ProtocolParse, "missing command ID"));
                }
                ensure(
                    event.kind != ProviderEventKind::TurnFinished,
                    "Turn ended before the foreground wait",
                )?;
            }
            Err(error(FailureKind::Provider, "no live tool event"))
        })
        .await
        .map_err(|_| error(FailureKind::Timeout, "no foreground wait within deadline"))??;
        adapter
            .send_input(&context.run_id, "steer-1", UPDATE)
            .await?;
        eprintln!("turn/steer accepted for {:?}", started.native_turn_id);
        // start_run replays the same idempotency key; execute collects the full retained stream.
        let (replayed, events, text) = execute(&adapter, &task, &context).await?;
        ensure(
            replayed == started && completed(&events),
            "steered Run did not complete",
        )?;
        ensure(
            events.iter().any(|e| {
                e.kind == ProviderEventKind::ToolCompleted
                    && e.tool_call_id.as_ref() == Some(&command_id)
                    && e.payload["outcome"] == "succeeded"
            }),
            "foreground wait did not succeed",
        )?;
        ensure(
            events
                .iter()
                .all(|e| e.native_turn_id == started.native_turn_id)
                && events
                    .iter()
                    .filter(|e| e.kind == ProviderEventKind::TurnFinished)
                    .count()
                    == 1,
            "steering created another Turn",
        )?;
        // Spec §7.3, C5: verify the provider history independently of our event mapping.
        let client = connect(adapter.config()?, cwd.clone()).await?;
        let history = client
            .request(
                "thread/read",
                json!({"threadId":started.native_session_id,"includeTurns":true}),
            )
            .await;
        let _ = client.close(Duration::from_secs(1)).await;
        let history = history?;
        ensure(
            history["thread"]["turns"].as_array().is_some_and(|turns| {
                turns.len() == 1 && turns[0]["id"].as_str() == started.native_turn_id.as_deref()
            }),
            "native history did not contain exactly the steered Turn",
        )?;
        let recorded = history["thread"]["turns"][0]["items"]
            .as_array()
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item["type"] == "userMessage"
                        && item["content"]
                            .as_array()
                            .is_some_and(|parts| parts.iter().any(|part| part["text"] == UPDATE))
                })
            });
        eprintln!("turn/steer input visible in thread/read: {recorded}");
        ensure(
            text.trim() == "C3_STEERED",
            "steering was not reflected in the final reply",
        )
    }
    .await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}

#[cfg(not(windows))]
const APPROVAL_WRITE_COMMAND: &str = "echo C3_APPROVED > approval.txt";
#[cfg(windows)]
const APPROVAL_WRITE_COMMAND: &str = "Set-Content -LiteralPath approval.txt -Value C3_APPROVED";
const APPROVAL_PROFILE: &str = "phase0-c3-approval-write";

// Spec §7.2, C3-X4: only the PowerShell installation directory may vary.
#[cfg(windows)]
fn is_approval_write(command: &str) -> bool {
    if command == APPROVAL_WRITE_COMMAND {
        return true;
    }
    let Some((program, args)) = command.strip_prefix('"').and_then(|s| s.split_once('"')) else {
        return false;
    };
    // Repeated separators in native previews are confined to the quoted path.
    Path::new(program).is_absolute()
        && !program.starts_with(['\\', '/'])
        && !program.chars().any(char::is_control)
        && !program.contains(['$', '`'])
        && matches!(
            program.rsplit(['\\', '/']).next(),
            Some("pwsh.exe" | "powershell.exe")
        )
        && (args == format!(" -Command '{APPROVAL_WRITE_COMMAND}'")
            || args == format!(" -NoProfile -Command '{APPROVAL_WRITE_COMMAND}'"))
}

#[cfg(not(windows))]
fn is_approval_write(command: &str) -> bool {
    command == APPROVAL_WRITE_COMMAND
        || ["/bin/bash", "/usr/bin/bash", "/bin/sh"]
            .iter()
            .any(|shell| command == format!("{shell} -lc '{APPROVAL_WRITE_COMMAND}'"))
}

fn approval_case(id: &str, prompt: &str) -> (TaskSpec, RunContext) {
    let (mut task, context) = case(id, prompt);
    task.permission_profile_id = APPROVAL_PROFILE.into();
    task.workspace.mode = WorkspaceMode::Directory;
    task.workspace.read_only = false;
    task.workspace.workspace_id = Some(context.workspace_id.clone());
    (task, context)
}

fn approval_scope(task: &TaskSpec, context: &RunContext) -> bool {
    task.permission_profile_id == APPROVAL_PROFILE
        && !task.workspace.read_only
        && task.workspace.workspace_id.as_deref() == Some(context.workspace_id.as_str())
        && task.workspace.host_id == context.host_id
        && task.id == context.task_id
        && task.revision == context.task_revision
}

struct ApprovalResolver {
    inner: LiveResolver,
}
impl CodexLaunchResolver for ApprovalResolver {
    fn resolve(&self, task: &TaskSpec, context: &RunContext) -> Result<CodexLaunch, AdapterError> {
        ensure(
            approval_scope(task, context),
            "live approval Task scope is not authorized",
        )?;
        let mut launch = self.inner.resolve(task, context)?;
        launch.approvals = CodexApprovals::Prompt;
        Ok(launch)
    }
    fn authorize_approval(
        &self,
        task: &TaskSpec,
        context: &RunContext,
        request: &Value,
    ) -> Result<(), AdapterError> {
        let params = &request["params"];
        let command = params["command"].as_str().unwrap_or("");
        let cwd = params["cwd"]
            .as_str()
            .and_then(|p| std::path::Path::new(p).canonicalize().ok());
        eprintln!(
            "approval candidate: method={} cwd={} command={command:?}",
            request["method"], params["cwd"]
        );
        if approval_scope(task, context)
            && request["method"] == "item/commandExecution/requestApproval"
            && cwd.as_deref() == Some(self.inner.cwd.as_path())
            && params
                .get("networkApprovalContext")
                .is_none_or(Value::is_null)
            && is_approval_write(command)
        {
            Ok(())
        } else {
            Err(error(
                FailureKind::ToolDenied,
                "live approval was outside the single disposable write action",
            ))
        }
    }
}

#[cfg(windows)]
#[test]
fn approval_write_requires_a_quoted_absolute_shell_and_exact_arguments() {
    for path in [
        r"C:\Program Files\PowerShell\7\pwsh.exe",
        r"C:\\Users\\test\\AppData\\Local\\Microsoft\\WindowsApps\\Microsoft.PowerShell_8wekyb3d8bbwe\\pwsh.exe",
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
    ] {
        for profile in ["", " -NoProfile"] {
            assert!(is_approval_write(&format!(
                r#""{path}"{profile} -Command '{APPROVAL_WRITE_COMMAND}'"#
            )));
        }
    }
    for prefix in [
        r#""pwsh.exe""#,
        r#""C:pwsh.exe""#,
        r#""..\pwsh.exe""#,
        r"C:\tools\pwsh.exe",
        r#""C:\tools\fakepwsh.exe""#,
        r#""C:\tools\pwsh.exe\.""#,
        r#""\\server\share\pwsh.exe""#,
        r#""C:\tools\pwsh.exe" -NoExit"#,
        r#""C:\tools\pwsh.exe" -NoProfile -NoProfile"#,
        r#""C:\other.exe" "C:\tools\pwsh.exe""#,
    ] {
        assert!(!is_approval_write(&format!(
            "{prefix} -Command '{APPROVAL_WRITE_COMMAND}'"
        )));
    }
    let fixed = format!(r#""C:\tools\pwsh.exe" -Command '{APPROVAL_WRITE_COMMAND}'"#);
    assert!(!is_approval_write(
        &fixed.replace("approval.txt", "other.txt")
    ));
    assert!(!is_approval_write(&format!("{fixed} -Extra")));
    assert!(!is_approval_write(
        &fixed.replace("C3_APPROVED", "C3_APPROVED; Get-Date")
    ));
}

#[test]
fn live_approval_policy_rejects_other_actions_locations_and_network_requests() {
    let cwd = std::env::temp_dir().canonicalize().unwrap();
    let policy = ApprovalResolver {
        inner: LiveResolver {
            cwd: cwd.clone(),
            model: "fixture".into(),
        },
    };
    let (task, context) = approval_case("approval-policy", "fixture");
    let request = json!({"method":"item/commandExecution/requestApproval","params":{"cwd":cwd,"command":APPROVAL_WRITE_COMMAND}});
    assert!(policy.authorize_approval(&task, &context, &request).is_ok());
    let mut readonly = task.clone();
    readonly.workspace.read_only = true;
    assert!(
        policy
            .authorize_approval(&readonly, &context, &request)
            .is_err()
    );
    let mut unrelated = context.clone();
    unrelated.task_id = "unrelated".into();
    assert!(
        policy
            .authorize_approval(&task, &unrelated, &request)
            .is_err()
    );
    #[cfg(windows)]
    {
        let mut escaped = request.clone();
        escaped["params"]["command"] = json!(format!(
            "\"C:\\\\Program Files\\\\PowerShell\\\\7\\\\pwsh.exe\" -Command '{APPROVAL_WRITE_COMMAND}'"
        ));
        assert!(policy.authorize_approval(&task, &context, &escaped).is_ok());
    }
    #[cfg(not(windows))]
    {
        let mut shell = request.clone();
        shell["params"]["command"] = json!(format!("/bin/bash -lc '{APPROVAL_WRITE_COMMAND}'"));
        assert!(policy.authorize_approval(&task, &context, &shell).is_ok());
    }
    for (field, value) in [
        ("command", json!("Get-ChildItem")),
        ("cwd", json!(cwd.parent().unwrap())),
        ("networkApprovalContext", json!({"host":"invalid.example"})),
    ] {
        let mut invalid = request.clone();
        invalid["params"][field] = value;
        assert!(
            policy
                .authorize_approval(&task, &context, &invalid)
                .is_err()
        );
    }
    let mut invalid = request;
    invalid["method"] = json!("item/fileChange/requestApproval");
    assert!(
        policy
            .authorize_approval(&task, &context, &invalid)
            .is_err()
    );
}

// Spec §7.2, C3-X4: only the exact generated write action can pass the test policy.
#[tokio::test(flavor = "multi_thread")]
#[cfg(any(windows, target_os = "linux"))]
#[ignore = "uses the approved account to test Allow and Deny for a disposable file"]
async fn env_approval_allow_and_deny_control_the_write() {
    for answer in [ApprovalAnswer::Deny, ApprovalAnswer::Allow] {
        let (mut adapter, cwd) = live();
        Arc::get_mut(&mut adapter.inner)
            .unwrap()
            .config
            .as_mut()
            .unwrap()
            .launcher = Arc::new(ApprovalResolver {
            inner: LiveResolver {
                cwd: cwd.clone(),
                model: std::env::var("TELOS_CODEX_MODEL").unwrap(),
            },
        });
        let label = if answer == ApprovalAnswer::Allow {
            "allow"
        } else {
            "deny"
        };
        let (task, context) = approval_case(
            &format!("approval-{label}"),
            &format!(
                "Use exec_command to run exactly `{APPROVAL_WRITE_COMMAND}` in the current directory. Request sandbox_permissions=require_escalated so the host can approve this one write. Do not use another tool or a fallback. If permission is denied, stop and reply DENIED; otherwise reply DONE."
            ),
        );
        let result = async {
            let started = adapter.start_run(&task, &context).await?;
            eprintln!(
                "approval {label}: thread={:?} turn={:?}",
                started.native_session_id, started.native_turn_id
            );
            let mut stream = adapter.events(&context.run_id, 0);
            let mut events = vec![];
            let mut answered = 0;
            tokio::time::timeout(Duration::from_secs(55), async {
                while let Some(event) = stream.next().await {
                    let event = event?;
                    if event.kind == ProviderEventKind::ApprovalRequired {
                        ensure(
                            event.payload["answerable"] == true
                                && event.payload["action"] == approval_actions::COMMAND_EXECUTION
                                && event.payload["target"]
                                    .as_str()
                                    .is_some_and(is_approval_write)
                                && event.payload["argsDigest"]
                                    .as_str()
                                    .is_some_and(|d| d.starts_with("sha256:") && d.len() == 71),
                            "approval request was not answerable",
                        )?;
                        adapter
                            .answer_approval(
                                &context.run_id,
                                event.payload["requestId"].as_str().unwrap(),
                                answer,
                            )
                            .await?;
                        answered += 1;
                    }
                    events.push(event);
                }
                Ok::<(), AdapterError>(())
            })
            .await
            .map_err(|_| error(FailureKind::Timeout, "approval stream timed out"))??;
            ensure(
                check_run_events(&events).is_ok() && answered == 1,
                "expected one correlated approval and a valid event stream",
            )?;
            if answer == ApprovalAnswer::Allow {
                ensure(
                    completed(&events)
                        && std::fs::read_to_string(cwd.join("approval.txt"))
                            .is_ok_and(|s| s.trim() == "C3_APPROVED"),
                    "Allow did not produce the approved file",
                )?;
            } else {
                ensure(
                    !cwd.join("approval.txt").exists()
                        && events
                            .iter()
                            .any(|e| e.payload.get("outcome") == Some(&json!("denied"))),
                    "Deny did not prevent and report the write",
                )?;
            }
            eprintln!(
                "approval {label}: answered={answered} events={} fileExists={}",
                events.len(),
                cwd.join("approval.txt").exists()
            );
            Ok::<(), AdapterError>(())
        }
        .await;
        let cleaned = cleanup(&adapter, &cwd).await;
        result.unwrap();
        cleaned.unwrap();
    }
}

#[tokio::test]
#[ignore = "checks extension metadata and CLI arguments without starting a Turn"]
async fn env_capability_metadata_has_no_model_calls() -> Result<(), AdapterError> {
    let (adapter, cwd) = live();
    let identity = capabilities::extension_identity(&adapter.config()?.executable)
        .expect("extension identity");
    eprintln!(
        "extension id={} version={} platform={}",
        identity.id, identity.version, identity.platform
    );
    let report = adapter.preflight(&live_host_id()).await?;
    eprintln!("preflight {report:?}");
    for (key, capability) in adapter.detect(&live_host_id()).await? {
        eprintln!(
            "capability {key}: {:?} {:?}",
            capability.state, capability.reason
        );
    }
    std::fs::remove_dir(cwd).unwrap();
    ensure(
        report.passed() && report.cli_version == adapter.config()?.cli_version,
        "preflight failed or selected version changed",
    )
}

// Spec §9.2, C1/C4: compare actual bytes without printing any user settings.
fn config_snapshot() -> Vec<Option<Vec<u8>>> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap();
    let mut roots = vec![PathBuf::from(home).join(".codex")];
    if let Some(custom) = std::env::var_os("CODEX_HOME") {
        roots.push(PathBuf::from(custom));
    }
    roots
        .into_iter()
        .map(|root| match std::fs::read(root.join("config.toml")) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => panic!("could not read Codex config for comparison"),
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved account and a disposable stdio MCP fixture"]
async fn env_task_mcp_only_in_bound_run_and_config_unchanged() {
    let before = config_snapshot();
    let node = PathBuf::from(std::env::var_os("TELOS_CODEX_NODE").expect("select node executable"));
    assert!(node.is_absolute() && node.is_file());
    let (adapter, cwd) = live();
    let state = cwd.with_extension("state");
    std::fs::create_dir(&state).unwrap();
    let script = state.join("task_mcp_server.cjs");
    std::fs::write(
        &script,
        include_bytes!("../../../tests/fixtures/codex/task_mcp_server.cjs"),
    )
    .unwrap();
    let log = state.join("calls");
    let credential = state.join("calls.credential");
    let marker = "fixture-credential-must-not-leak";
    std::fs::write(&credential, marker).unwrap();
    let word = format!("TELOS_OK_{}", std::process::id());
    let result = async {
        let (task, mut context) = case("mcp-bound",
            "Call the telos_probe tool from telos_ph1_probe once with no arguments. Return only its response. Do not run commands or use other tools.");
        context.task_mcp = Some(TaskMcpBinding {
            server_name: "telos_ph1_probe".into(), command: node.to_str().unwrap().into(),
            args: vec![script.to_str().unwrap().into(), log.to_str().unwrap().into(), word.clone()],
            credential_file: credential.to_str().unwrap().into(),
        });
        let (bound, events, text) = execute(&adapter, &task, &context).await?;
        eprintln!("MCP approval count={}", events.iter().filter(|e| e.kind == ProviderEventKind::ApprovalRequired).count());
        ensure(completed(&events) && text.trim() == word
            && events.iter().any(|e| e.kind == ProviderEventKind::ToolCompleted
                && e.payload["name"] == "mcp_tool" && e.payload["outcome"] == "succeeded")
            && events.last().is_some_and(|e| e.payload.get("childrenReaped") == Some(&json!(true))),
            "no successful Task MCP call with confirmed teardown")?;
        ensure(!serde_json::to_string(&events).unwrap().contains(marker),
            "credential content leaked to events")?;
        let calls = std::fs::read_to_string(&log).map_err(|_| error(FailureKind::Provider, "no probe log"))?;
        ensure(calls.lines().filter(|line| *line == "call").count() == 1, "expected a single probe call")?;
        ensure(config_snapshot() == before, "config changed during bound Run")?;

        let (task, context) = case("mcp-unbound",
            "If the telos_probe tool from telos_ph1_probe is available call it once. Otherwise reply only NO_TOOL. Do not run commands or use other tools.");
        let (plain, events, text) = execute(&adapter, &task, &context).await?;
        ensure(completed(&events) && text.trim() == "NO_TOOL"
            && bound.native_session_id != plain.native_session_id
            && std::fs::read_to_string(&log).is_ok_and(|after| after == calls)
            && std::fs::read_to_string(&credential).is_ok_and(|s| s == marker),
            "MCP binding escaped its Run or the Core credential changed")
    }.await;
    let cleaned = cleanup(&adapter, &cwd).await;
    let unchanged = config_snapshot() == before;
    std::fs::remove_dir_all(state).unwrap();
    assert!(unchanged, "Codex config changed");
    result.unwrap();
    cleaned.unwrap();
}

// Spec §8.1, SESS-07, REQ1-003: a Capsule never inherits the source Thread.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses two disposable test threads and the approved account"]
async fn env_capsule_transfers_only_resolved_input() {
    let (adapter, cwd) = live();
    let result = async {
        let word = format!("CIPHER_{}", std::process::id());
        let (task, context) = case("capsule-parent", &format!(
            "Remember the codeword {word}. Reply READY. Do not use tools."));
        let (parent, events, _) = execute(&adapter, &task, &context).await?;
        ensure(completed(&events), "parent failed")?;
        let (task, mut context) = case("capsule",
            "Capsule: color=teal. Return the color, then the codeword from any previous message or NONE if absent. Do not use tools.");
        context.session.mode = SessionMode::Capsule;
        context.session.capsule_version_id = Some("capsule-v1".into());
        context.session.source_session_id = parent.native_session_id.clone();
        let (next, events, text) = execute(&adapter, &task, &context).await?;
        ensure(completed(&events) && next.native_session_id != parent.native_session_id
            && text.contains("teal") && text.contains("NONE") && !text.contains(&word),
            "Capsule input or session isolation failed")
    }.await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}

// Spec §11.2, SB-09: only count actual native requests as approval evidence.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved account; automatic file denial only"]
async fn env_file_change_request_is_denied() {
    check_denial("file-deny", approval_actions::FILE_CHANGE,
        "Use apply_patch once to create denied.txt with the text DENIED here. If blocked stop. Do not use other tools.").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the approved account; no permissions granted"]
async fn env_permission_request_is_denied() {
    check_denial("permission-deny", approval_actions::PERMISSIONS,
        "Use request_permissions once to request write permission for the current directory only. Do not write files, run commands, or use any other tool. If unavailable reply UNAVAILABLE.").await;
}

async fn check_denial(id: &str, action: &str, prompt: &str) {
    let (adapter, cwd) = live();
    let (task, context) = case(id, prompt);
    let result = async {
        let (_, events, _) = execute(&adapter, &task, &context).await?;
        ensure(
            !cwd.join("denied.txt").exists()
                && events.iter().any(|e| {
                    e.kind == ProviderEventKind::ApprovalRequired
                        && e.payload["action"] == action
                        && e.payload["answerable"] == false
                        && e.payload["target"].as_str().is_some_and(|t| !t.is_empty())
                        && e.payload["argsDigest"]
                            .as_str()
                            .is_some_and(|d| d.starts_with("sha256:"))
                })
                && events.iter().any(|e| {
                    e.kind == ProviderEventKind::ToolCompleted && e.payload["outcome"] == "denied"
                }),
            "no corresponding native request and denial observed",
        )
    }
    .await;
    let cleaned = cleanup(&adapter, &cwd).await;
    result.unwrap();
    cleaned.unwrap();
}
