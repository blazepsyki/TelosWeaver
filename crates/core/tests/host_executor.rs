//! PH1-HOST: Scheduler 실행 감독의 영속 연결 (Spec §7.2·§7.3·§9.1·§14, SESS-02·03, FORK-04, OPS-03).
//!
//! 실제 저장소·Artifact·Workspace·설정·문맥·정책·Scheduler를 `Phase1Core`로 묶고 Provider만 가짜로 둡니다.

#[path = "fixtures/host/phase1.rs"]
mod phase1;
#[path = "fixtures/workspace/mod.rs"]
mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use phase1::*;
use support::{TempDir, git, write};
use telos_core::{
    config::{FileConfigService, user_config_path},
    persistence::{StateWrite, Store, WriteBatch},
    scheduler::{Actor, RunExecutor, Scheduler},
    workspace::DIFF_OUTPUT_NAME,
};
use telos_schema::*;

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
    assert!(plan.cwd.ends_with("r1") && plan.cwd.is_dir(), "{run_id}");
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
async fn event_count_and_size_limits_fail_the_run_as_resource_limit() {
    // 이벤트 수 상한(OPS-02, E2E-08): 상한까지만 저장하고 나머지는 버립니다.
    let c = Core::new("flood", false).await;
    let (run_id, report) = c.run(spec("r3", "flood", WorkspaceMode::None, None)).await;
    assert_eq!(report.status, RunStatus::Failed);
    assert_eq!(report.failure, Some(FailureKind::ResourceLimit));
    assert_eq!(
        report.message.as_deref(),
        Some("provider events exceeded the run limit")
    );
    let stored = c
        .core
        .store
        .run_events(&run_id, 0, telos_core::execution::MAX_RUN_EVENTS + 10)
        .unwrap();
    assert_eq!(stored.len(), telos_core::execution::MAX_RUN_EVENTS);

    // 이벤트 총량 상한: 저장한 이벤트의 합이 상한을 넘지 않습니다.
    let c = Core::new("bulk", false).await;
    let (run_id, report) = c.run(spec("r5", "bulk", WorkspaceMode::None, None)).await;
    assert_eq!(report.failure, Some(FailureKind::ResourceLimit));
    let stored = c
        .core
        .store
        .run_events(&run_id, 0, telos_core::execution::MAX_RUN_EVENTS + 10)
        .unwrap();
    assert!(stored.len() < telos_core::execution::MAX_RUN_EVENTS);
    let bytes: usize = stored
        .iter()
        .map(|e| serde_json::to_vec(e).unwrap().len())
        .sum();
    assert!(
        bytes <= telos_core::execution::MAX_RUN_EVENT_BYTES,
        "{bytes}"
    );

    // 이벤트 하나의 크기 상한: 큰 이벤트는 저장하지 않습니다.
    let c = Core::new("huge", false).await;
    let (run_id, report) = c.run(spec("r4", "huge", WorkspaceMode::None, None)).await;
    assert_eq!(report.status, RunStatus::Failed);
    assert_eq!(report.failure, Some(FailureKind::ResourceLimit));
    assert_eq!(c.core.store.run_events(&run_id, 0, 100).unwrap().len(), 1);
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
