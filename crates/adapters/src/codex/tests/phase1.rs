//! Spec §7.1, §7.3, §9.2, §11.2. PH1-CODEX P2–P6 and C1–C5.
use super::*;
use telos_schema::capability_keys as keys;

#[tokio::test]
async fn detect_uses_current_version_and_scoped_passing_evidence() {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "win32-x64",
        ("linux", "x86_64") => "linux-x64",
        ("macos", "x86_64") => "darwin-x64",
        ("windows", "aarch64") => "win32-arm64",
        ("linux", "aarch64") => "linux-arm64",
        ("macos", "aarch64") => "darwin-arm64",
        _ => return,
    };
    let evidence = CapabilityEvidence {
        host_id: fixtures::HOST_ID.into(),
        platform: platform.into(),
        key: keys::NATIVE_FORK.into(),
        ..builtin_evidence().remove(0)
    };
    for (mode, supported) in [
        (Mode::Good, true),
        (Mode::MissingFlag, false),
        (Mode::RejectedFlag, false),
        (Mode::InvalidVersion, false),
        (Mode::ChangedMinor, false),
    ] {
        let (mut adapter, runtime) = configured(mode, CodexApprovals::Deny);
        Arc::get_mut(&mut adapter.inner)
            .unwrap()
            .config
            .as_mut()
            .unwrap()
            .cli_version = evidence.cli_version.clone();
        let adapter = adapter.with_evidence([
            evidence.clone(),
            CapabilityEvidence {
                key: keys::NATIVE_RESUME.into(),
                passed: false,
                ..evidence.clone()
            },
            CapabilityEvidence {
                key: keys::SEND_INPUT.into(),
                provider: "other".into(),
                ..evidence.clone()
            },
            CapabilityEvidence {
                key: keys::CANCEL.into(),
                platform: "other".into(),
                ..evidence.clone()
            },
        ]);
        let caps = adapter.detect(fixtures::HOST_ID).await.unwrap();
        for (key, cap) in caps {
            assert_eq!(
                cap.state.permits_use(),
                supported && key == keys::NATIVE_FORK,
                "{key}"
            );
        }
        assert_eq!(runtime.spawns.load(Ordering::SeqCst), 3);
        assert!(runtime.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn capsule_requires_a_version_before_spawn_and_uses_only_the_resolved_prompt() {
    let (adapter, runtime) = configured(Mode::Good, CodexApprovals::Deny);
    let (task, mut context) = inputs();
    context.session.mode = SessionMode::Capsule;
    context.session.source_session_id = Some("old-thread".into());
    context.session.source_turn_id = Some("old-turn".into());
    for version in [None, Some(" ".into())] {
        context.session.capsule_version_id = version;
        assert_eq!(
            adapter
                .start_run(&task, &context)
                .await
                .unwrap_err()
                .failure_kind(),
            Some(FailureKind::Configuration)
        );
        context.idempotency_key.push('x');
        context.run_id.push('x');
    }
    assert_eq!(runtime.spawns.load(Ordering::SeqCst), 0);
    context.session.capsule_version_id = Some("version-1".into());
    adapter.start_run(&task, &context).await.unwrap();
    collect(&adapter, &context.run_id).await;
    let requests = runtime.requests.lock().unwrap();
    assert!(requests.iter().any(|r| r["method"] == "thread/start"));
    assert!(!serde_json::to_string(&*requests).unwrap().contains("old-"));
    let turn = requests
        .iter()
        .find(|r| r["method"] == "turn/start")
        .unwrap();
    assert_eq!(turn["params"]["input"][0]["text"], "fixture prompt");
}

fn binding(name: &str) -> TaskMcpBinding {
    TaskMcpBinding {
        server_name: name.into(),
        command: "telos-weaver".into(),
        args: vec!["mcp".into()],
        credential_file: std::env::current_exe().unwrap().to_str().unwrap().into(),
    }
}

#[tokio::test]
async fn task_mcp_is_scoped_to_one_thread_override_in_all_modes() {
    for mode in [
        SessionMode::Fresh,
        SessionMode::Capsule,
        SessionMode::Resume,
        SessionMode::NativeFork,
    ] {
        let (adapter, runtime) = configured(Mode::Good, CodexApprovals::Deny);
        let (task, mut context) = inputs();
        let binding = binding("telos-task");
        context.task_mcp = Some(binding.clone());
        context.session.mode = mode;
        context.session.source_session_id = Some("parent".into());
        context.session.capsule_version_id = Some("v1".into());
        adapter.start_run(&task, &context).await.unwrap();
        collect(&adapter, &context.run_id).await;
        let (_, mut next) = inputs();
        next.run_id.push('2');
        next.idempotency_key.push('2');
        adapter.start_run(&task, &next).await.unwrap();
        collect(&adapter, &next.run_id).await;
        let requests = runtime.requests.lock().unwrap();
        let threads: Vec<_> = requests
            .iter()
            .filter(|r| {
                matches!(
                    r["method"].as_str(),
                    Some("thread/start" | "thread/resume" | "thread/fork")
                )
            })
            .collect();
        assert_eq!(threads.len(), 2);
        let config = &threads[0]["params"]["config"];
        assert_eq!(config["mcp_servers.fixture.enabled"], false);
        assert_eq!(
            config["mcp_servers.telos-task"],
            json!({
                "command":"telos-weaver", "args":["mcp"], "enabled":true, "required":true,
                "default_tools_approval_mode":"approve",
                "env":{TASK_MCP_CREDENTIAL_FILE_ENV: binding.credential_file}
            })
        );
        assert!(!threads[1].to_string().contains("telos-task"));
        let wire = serde_json::to_string(&*requests).unwrap();
        assert_eq!(wire.matches(TASK_MCP_CREDENTIAL_FILE_ENV).count(), 1);
        assert!(!wire.contains("fixture-secret"));
        assert!(!wire.contains("config/write"));
    }
}

#[tokio::test]
async fn invalid_and_colliding_mcp_bindings_never_start_threads() {
    for binding in [
        binding("fixture"),
        binding("x.enabled"),
        TaskMcpBinding {
            credential_file: "relative".into(),
            ..binding("telos")
        },
    ] {
        let (adapter, runtime) = configured(Mode::Good, CodexApprovals::Deny);
        let (task, mut context) = inputs();
        context.task_mcp = Some(binding);
        assert_eq!(
            adapter
                .start_run(&task, &context)
                .await
                .unwrap_err()
                .failure_kind(),
            Some(FailureKind::Configuration)
        );
        assert!(
            !runtime
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|r| r["method"] == "thread/start")
        );
    }
}

#[tokio::test]
async fn approval_binds_command_patch_and_permission_scope_without_a_grant() {
    for (mode, action, target, args) in [
        (
            Mode::Command,
            approval_actions::COMMAND_EXECUTION,
            "cargo test",
            command_params(),
        ),
        (
            Mode::Approval,
            approval_actions::FILE_CHANGE,
            "src/main.rs",
            patch(),
        ),
        (
            Mode::Permissions,
            approval_actions::PERMISSIONS,
            "/work",
            json!({
                "threadId":"thread-fixture","turnId":"turn-fixture","itemId":"tool-fixture",
                "cwd":"/work","permissions":{"network":{"enabled":true}}
            }),
        ),
    ] {
        let (adapter, runtime) = configured(mode, CodexApprovals::Deny);
        let (task, context) = inputs();
        adapter.start_run(&task, &context).await.unwrap();
        let events = collect(&adapter, &context.run_id).await;
        let approval = events
            .iter()
            .find(|e| e.kind == ProviderEventKind::ApprovalRequired)
            .unwrap();
        assert_eq!(approval.payload["answerable"], false);
        assert_eq!(approval.payload["action"], action);
        assert_eq!(approval.payload["target"], target);
        assert_eq!(approval.payload["argsDigest"], args_digest(&args));
        assert!(
            !serde_json::to_string(&approval)
                .unwrap()
                .contains("fn main")
        );
        let requests = runtime.requests.lock().unwrap();
        let response = requests.iter().find(|r| r["id"] == 900).unwrap();
        if matches!(mode, Mode::Permissions) {
            assert_eq!(response["result"], json!({"permissions":{},"scope":"turn"}));
        } else {
            assert_eq!(response["result"]["decision"], "decline");
        }
    }
}

#[tokio::test]
async fn steer_rejects_another_turn_and_unsolicited_continuation_fails_the_run() {
    for mode in [Mode::Steer, Mode::WrongSteer, Mode::Continued] {
        let (adapter, runtime) = configured(mode, CodexApprovals::Deny);
        let (task, context) = inputs();
        let started = adapter.start_run(&task, &context).await.unwrap();
        if !matches!(mode, Mode::Continued) {
            let result = adapter.send_input(&context.run_id, "input", "change").await;
            assert_eq!(result.is_ok(), matches!(mode, Mode::Steer));
            let requests = runtime.requests.lock().unwrap();
            let steer = requests
                .iter()
                .find(|r| r["method"] == "turn/steer")
                .unwrap();
            assert_eq!(steer["params"]["expectedTurnId"], "turn-fixture");
            assert_eq!(steer["params"]["threadId"], "thread-fixture");
        }
        let events = collect(&adapter, &context.run_id).await;
        assert!(
            events
                .iter()
                .all(|e| e.native_turn_id == started.native_turn_id)
        );
        let turns: Vec<_> = events
            .iter()
            .filter(|e| e.kind == ProviderEventKind::TurnFinished)
            .collect();
        assert_eq!(turns.len(), 1);
        if matches!(mode, Mode::Continued) {
            assert_eq!(turns[0].payload["status"], "failed");
            assert!(
                !events
                    .iter()
                    .any(|e| e.kind == ProviderEventKind::TextDelta)
            );
        }
        assert!(
            adapter
                .send_input(&context.run_id, "late", "stop")
                .await
                .is_err()
        );
        assert_eq!(
            runtime
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r["method"] == "turn/start")
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn cancellation_closes_the_pending_approval_and_steering_window() {
    let (adapter, runtime) = configured(Mode::Command, CodexApprovals::Prompt);
    let (task, context) = inputs();
    adapter.start_run(&task, &context).await.unwrap();
    let mut stream = adapter.events(&context.run_id, 0);
    let request = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event = stream.next().await.unwrap().unwrap();
            if event.kind == ProviderEventKind::ApprovalRequired {
                assert_eq!(event.payload["answerable"], true);
                return event.payload["requestId"].as_str().unwrap().to_owned();
            }
        }
    })
    .await
    .unwrap();
    assert!(adapter.cancel_run(&context.run_id).await.unwrap());
    assert!(
        adapter
            .answer_approval(&context.run_id, &request, ApprovalAnswer::Deny)
            .await
            .is_err()
    );
    assert!(
        adapter
            .send_input(&context.run_id, "late", "change")
            .await
            .is_err()
    );
    let events = collect(&adapter, &context.run_id).await;
    assert!(
        events.iter().any(
            |e| e.kind == ProviderEventKind::TurnFinished && e.payload["status"] == "cancelled"
        )
    );
    assert!(
        !runtime
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|r| r["id"] == 900 || r["method"] == "turn/steer")
    );
}
