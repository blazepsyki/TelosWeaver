//! PH1-VALIDATION: LocalValidator 통합 시험 (Spec §11.1·§11.3, §13.1, §9.4·§9.5, H0 D8, VAL-01, VERIFY-01·02·06·07, GIT-08).

#[path = "fixtures/validation/mod.rs"]
mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::{self, BoxStream};
use serde_json::{Value, json};
use support::*;
use telos_adapters::runtime::{
    ChildrenReaped, CommandSpec, ExitStatus, OutputEvent, OutputStream, ProcessHandle,
    ProcessIdentity, ProcessRuntime, RuntimeError, TerminationCause, TerminationReport,
};
use telos_core::artifact::ArtifactStore;
use telos_core::persistence::Store;
use telos_core::scheduler::{Actor, Scheduler, SchedulerError};
use telos_core::validation::{ApprovalService, ValidationError, Validator};
use telos_core::workspace::WorkspaceManager;
use telos_schema::*;

// VERIFY-01·02, VAL-01, H0 D8: 허용된 명령 통과 시 근거 Artifact·상태 전이·Journal을 저장하고
// Scheduler에 통지해 Executed → Validating → Verified로 옮깁니다. 완료는 complete_task 전까지 되지 않습니다.
#[tokio::test]
async fn allowed_command_passes_stores_evidence_and_notifies_scheduler() {
    let env = ValidationEnv::plain("val-pass");
    env.write_default_user_config("", &["pass-cmd", "git-ver", "echo-args"]);

    let c1 = command_contract(
        "check-helper",
        "pass-cmd",
        &["--extra-ok"],
        &["report"],
        true,
    );
    let c2 = command_contract("check-git", "git-ver", &[], &[], true);
    let spec = task_spec(
        "t1",
        WorkspaceMode::None,
        false,
        vec![c1.clone(), c2.clone()],
    );
    let (_task, run_id) = env.register_and_execute(spec).await;

    let target = env.put_artifact(
        "t1",
        1,
        &run_id,
        "report",
        ArtifactKind::Text,
        "text/plain",
        None,
        b"draft output",
    );

    // 필수 검증을 통과하기 전에는 완료할 수 없습니다 (VERIFY-02).
    assert!(matches!(
        env.scheduler.complete_task(Actor::User, "t1").await,
        Err(SchedulerError::InvalidTransition { .. })
    ));

    // 첫 번째 필수 검증 시작: Queued 반환 후 백그라운드 완료 → 아직 두 번째 검증 전이라 Validating 유지
    let queued1 = env
        .validator
        .start("t1", 1, c1, vec![target.clone()])
        .await
        .unwrap();
    assert_eq!(queued1.status, ValidationJobStatus::Queued);
    assert_eq!(queued1.state_version, 1);

    let finished1 = env.validator.wait(&queued1.validation_id).await.unwrap();
    assert_eq!(finished1.status, ValidationJobStatus::Finished);
    assert_eq!(finished1.verdict, Some(ValidationVerdict::Passed));
    assert!(finished1.finished_at.is_some());
    assert!(finished1.state_version >= 3, "Queued → Running → Finished");
    assert_eq!(finished1.targets, vec![target.clone()]);
    assert_eq!(finished1.evidence.len(), 2, "log + structured report");

    // 근거 로그와 구조화 보고서 Artifact 내용·참조 확인 (VERIFY-01)
    let log_ver = env
        .db
        .artifact_version(&finished1.evidence[0])
        .unwrap()
        .unwrap();
    let log_bytes = env
        .artifacts
        .read(&finished1.evidence[0], 0, log_ver.size_bytes as u32)
        .unwrap();
    let log_text = String::from_utf8(log_bytes).unwrap();
    assert!(log_text.contains("all good"), "{log_text}");

    let rep_ver = env
        .db
        .artifact_version(&finished1.evidence[1])
        .unwrap()
        .unwrap();
    let rep_bytes = env
        .artifacts
        .read(&finished1.evidence[1], 0, rep_ver.size_bytes as u32)
        .unwrap();
    let report: Value = serde_json::from_slice(&rep_bytes).unwrap();
    assert_eq!(report["commandName"], "pass-cmd");
    assert_eq!(report["exitCode"], 0);
    assert_eq!(report["verdict"], "passed");
    assert_eq!(report["args"], json!(["--pass", "all good", "--extra-ok"]));
    assert!(report["startedAt"].is_string());
    assert!(report["finishedAt"].is_string());

    // 대상 Artifact와 근거 Artifact에 Validation 참조가 붙었습니다 (ART-03).
    assert!(
        env.db
            .artifact_references(&target)
            .unwrap()
            .iter()
            .any(|r| r.holder
                == ArtifactHolder::Validation {
                    validation_id: queued1.validation_id.clone()
                })
    );
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::Validating
    );

    // 두 번째 필수 검증(`git --version`, PATH 탐색) 통과 → 모든 필수 검증 충족 → Verified
    let queued2 = env.validator.start("t1", 1, c2, vec![]).await.unwrap();
    let finished2 = env.validator.wait(&queued2.validation_id).await.unwrap();
    assert_eq!(finished2.verdict, Some(ValidationVerdict::Passed));
    let git_log_ver = env
        .db
        .artifact_version(&finished2.evidence[0])
        .unwrap()
        .unwrap();
    let git_log = String::from_utf8(
        env.artifacts
            .read(&finished2.evidence[0], 0, git_log_ver.size_bytes as u32)
            .unwrap(),
    )
    .unwrap();
    assert!(git_log.contains("git version"), "{git_log}");

    // Scheduler가 Verified로 전이했지만 아직 Completed는 아닙니다 (VERIFY-02).
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::Verified
    );

    // Journal에 ValidationRecorded 상태 전이가 기록되었습니다.
    let journal = env
        .db
        .journal_after(Some(PLAN_ID), 0, 200)
        .unwrap()
        .unwrap();
    let val_entries: Vec<_> = journal
        .iter()
        .filter(|e| e.kind == JournalKind::ValidationRecorded)
        .collect();
    assert!(
        val_entries.len() >= 6,
        "2 jobs x 3 states: {}",
        val_entries.len()
    );

    // 명시적 complete_task로만 Completed가 됩니다.
    let done = env
        .scheduler
        .complete_task(Actor::User, "t1")
        .await
        .unwrap();
    assert_eq!(done.status, TaskStatus::Completed);
}

// §11.1, §9.5: 명령이 정상 실행되어 0이 아닌 종료 코드를 반환하면 Failed(재작업 Ready)로 구분합니다.
#[tokio::test]
async fn allowed_command_failure_is_failed_and_triggers_rework() {
    let env = ValidationEnv::plain("val-fail");
    env.write_default_user_config("", &["fail-cmd"]);

    let contract = command_contract("check-fail", "fail-cmd", &[], &[], true);
    let spec = task_spec("t1", WorkspaceMode::None, false, vec![contract.clone()]);
    env.register_and_execute(spec).await;

    let started = env
        .validator
        .start("t1", 1, contract, vec![])
        .await
        .unwrap();
    let finished = env.validator.wait(&started.validation_id).await.unwrap();

    assert_eq!(finished.status, ValidationJobStatus::Finished);
    assert_eq!(finished.verdict, Some(ValidationVerdict::Failed));
    assert!(
        finished
            .message
            .as_deref()
            .unwrap_or("")
            .contains("exit code 2")
    );

    // stderr 로그와 종료 코드가 근거 Artifact에 저장됩니다.
    let log_ver = env
        .db
        .artifact_version(&finished.evidence[0])
        .unwrap()
        .unwrap();
    let log_text = String::from_utf8(
        env.artifacts
            .read(&finished.evidence[0], 0, log_ver.size_bytes as u32)
            .unwrap(),
    )
    .unwrap();
    assert!(log_text.contains("assertion broke"), "{log_text}");

    let rep_ver = env
        .db
        .artifact_version(&finished.evidence[1])
        .unwrap()
        .unwrap();
    let report: Value = serde_json::from_slice(
        &env.artifacts
            .read(&finished.evidence[1], 0, rep_ver.size_bytes as u32)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(report["exitCode"], 2);
    assert_eq!(report["verdict"], "failed");

    // Scheduler가 Failed를 받아 재작업 상한(기본 2) 안이므로 Ready로 되돌립니다(WaitingMaster 아님).
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::Ready
    );
}

// H0 D8, CFG-02, VERIFY-06: 미등록 명령, 임의 Shell 필드, 미허용 추가 인자, 권한 상한 밖 프로젝트 명령,
// Task에 고정된 계약의 완화는 모두 NotAllowed로 거부합니다.
#[tokio::test]
async fn unknown_command_shell_string_disallowed_args_and_weakened_contract_are_rejected() {
    let env = ValidationEnv::plain("val-reject");
    env.write_default_user_config("", &["echo-args"]);
    // 프로젝트 설정이 새 명령을 정의해도 사용자 권한 상한(`permissions.commands`)에 없으면 거부합니다 (CFG-02).
    let helper = toml_escape_path(&helper_binary());
    env.write_project_config(&format!(
        r#"
[commands.project-sneak]
program = "{helper}"
args = ["--pass", "sneak"]
allowedExtraArgs = []
timeoutSecs = 10
"#
    ));

    let pinned = command_contract("pinned-check", "echo-args", &["--flag-a"], &[], true);
    let spec = task_spec("t1", WorkspaceMode::None, false, vec![pinned.clone()]);
    env.register_and_execute(spec).await;

    // 1) 설정에 없는 명령 이름
    let unknown = command_contract("ad-hoc-1", "no-such-command", &[], &[], false);
    assert!(matches!(
        env.validator.start("t1", 1, unknown, vec![]).await,
        Err(ValidationError::NotAllowed { .. })
    ));

    // 2) Task 입력의 임의 Shell 문자열 필드 (deny_unknown_fields)
    let mut shell_params = JsonObject::new();
    shell_params.insert("command".into(), json!("echo-args"));
    shell_params.insert("shell".into(), json!("echo pwned"));
    let shell_contract = ValidationContract {
        id: "ad-hoc-shell".into(),
        revision: 1,
        kind: ValidationKind::Command,
        target_output_names: vec![],
        parameters: shell_params,
        required: false,
    };
    assert!(matches!(
        env.validator.start("t1", 1, shell_contract, vec![]).await,
        Err(ValidationError::NotAllowed { .. })
    ));

    // 3) 허용 목록 밖의 추가 인자
    let bad_arg = command_contract("ad-hoc-arg", "echo-args", &["--forbidden"], &[], false);
    assert!(matches!(
        env.validator.start("t1", 1, bad_arg, vec![]).await,
        Err(ValidationError::NotAllowed { .. })
    ));

    // 4) 프로젝트 설정에만 정의되고 permissions.commands에 없는 명령
    let sneaky = command_contract("ad-hoc-proj", "project-sneak", &[], &[], false);
    assert!(matches!(
        env.validator.start("t1", 1, sneaky, vec![]).await,
        Err(ValidationError::NotAllowed { .. })
    ));

    // 5) Task에 고정된 계약을 완화(required=false 또는 인자 변경)하려는 시도 (VERIFY-06)
    let mut weakened = pinned.clone();
    weakened.required = false;
    assert!(matches!(
        env.validator.start("t1", 1, weakened, vec![]).await,
        Err(ValidationError::NotAllowed { .. })
    ));

    // 거부가 Task 상태를 바꾸거나 헛된 ValidationJob을 만들지 않았습니다.
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::Executed
    );
    assert!(env.db.task_validations("t1").unwrap().is_empty());

    // 6) 고정된 계약 그대로 허용 추가 인자(`--flag-a`)로 실행하면 통과합니다.
    let started = env.validator.start("t1", 1, pinned, vec![]).await.unwrap();
    let finished = env.validator.wait(&started.validation_id).await.unwrap();
    assert_eq!(finished.verdict, Some(ValidationVerdict::Passed));
    let log_ver = env
        .db
        .artifact_version(&finished.evidence[0])
        .unwrap()
        .unwrap();
    let log_text = String::from_utf8(
        env.artifacts
            .read(&finished.evidence[0], 0, log_ver.size_bytes as u32)
            .unwrap(),
    )
    .unwrap();
    assert!(log_text.contains("arg=--flag-a"), "{log_text}");
}

// §11.1: Timeout은 판정 불가(Inconclusive), 실행 불가·줄 상한 초과는 Validator 오류(Error)이며
// 절대 Passed로 기록하지 않습니다. Scheduler는 WaitingMaster(복귀 Validating)로 둡니다.
#[tokio::test]
async fn timeout_spawn_failure_and_unreadable_output_are_cannot_judge_never_passed() {
    // 1) Timeout → Inconclusive
    {
        let env = ValidationEnv::plain("val-timeout");
        env.write_default_user_config("", &["sleep-cmd"]);
        let contract = command_contract("c-timeout", "sleep-cmd", &[], &[], true);
        let spec = task_spec("t1", WorkspaceMode::None, false, vec![contract.clone()]);
        env.register_and_execute(spec).await;

        let started = env
            .validator
            .start("t1", 1, contract, vec![])
            .await
            .unwrap();
        let finished = env.validator.wait(&started.validation_id).await.unwrap();
        assert_eq!(finished.status, ValidationJobStatus::Finished);
        assert_eq!(finished.verdict, Some(ValidationVerdict::Inconclusive));
        assert!(!finished.verdict.unwrap().passes_required_check());
        assert!(
            finished
                .message
                .as_deref()
                .unwrap_or("")
                .contains("timed out")
        );

        let task = env.db.task("t1").unwrap().unwrap();
        assert_eq!(task.status, TaskStatus::WaitingMaster);
        assert_eq!(task.wait.unwrap().resume_status, TaskStatus::Validating);
    }

    // 2) 실행 파일 없음 → Error
    {
        let env = ValidationEnv::plain("val-spawn-err");
        env.write_default_user_config("", &["missing-bin"]);
        let contract = command_contract("c-missing", "missing-bin", &[], &[], true);
        let spec = task_spec("t1", WorkspaceMode::None, false, vec![contract.clone()]);
        env.register_and_execute(spec).await;

        let started = env
            .validator
            .start("t1", 1, contract, vec![])
            .await
            .unwrap();
        let finished = env.validator.wait(&started.validation_id).await.unwrap();
        assert_eq!(finished.status, ValidationJobStatus::Finished);
        assert_eq!(finished.verdict, Some(ValidationVerdict::Error));
        assert_eq!(
            env.db.task("t1").unwrap().unwrap().status,
            TaskStatus::WaitingMaster
        );
    }

    // 3) 줄 길이 상한 초과(LineTooLong): 종료 코드가 0이어도 출력 판독 불가 → Error (Passed 금지)
    {
        let env = ValidationEnv::with_max_line_bytes("val-long-line", 256);
        env.write_default_user_config("", &["long-line"]);
        let contract = command_contract("c-long", "long-line", &[], &[], true);
        let spec = task_spec("t1", WorkspaceMode::None, false, vec![contract.clone()]);
        env.register_and_execute(spec).await;

        let started = env
            .validator
            .start("t1", 1, contract, vec![])
            .await
            .unwrap();
        let finished = env.validator.wait(&started.validation_id).await.unwrap();
        assert_eq!(finished.status, ValidationJobStatus::Finished);
        assert_eq!(finished.verdict, Some(ValidationVerdict::Error));
        assert!(
            finished
                .message
                .as_deref()
                .unwrap_or("")
                .contains("unreadable")
        );
        assert_eq!(
            env.db.task("t1").unwrap().unwrap().status,
            TaskStatus::WaitingMaster
        );
    }

    // 4) 스트림 ReadError: 종료 코드가 0이어도 Error (Passed 금지)
    {
        struct ReadErrorHandle {
            id: ProcessIdentity,
        }
        #[async_trait]
        impl ProcessHandle for ReadErrorHandle {
            fn identity(&self) -> &ProcessIdentity {
                &self.id
            }
            fn take_output(&self) -> Result<BoxStream<'static, OutputEvent>, RuntimeError> {
                Ok(Box::pin(stream::iter(vec![OutputEvent::ReadError {
                    stream: OutputStream::Stdout,
                    sequence: 1,
                    message: "simulated broken pipe".into(),
                }])))
            }
            async fn write_stdin(&self, _data: &[u8]) -> Result<(), RuntimeError> {
                Err(RuntimeError::StdinUnavailable)
            }
            async fn close_stdin(&self) -> Result<(), RuntimeError> {
                Err(RuntimeError::StdinUnavailable)
            }
            async fn wait(&self) -> Result<ExitStatus, RuntimeError> {
                Ok(ExitStatus {
                    code: Some(0),
                    cause: TerminationCause::Exited,
                })
            }
            async fn terminate(&self, _grace: Duration) -> Result<TerminationReport, RuntimeError> {
                Ok(TerminationReport {
                    status: ExitStatus {
                        code: Some(0),
                        cause: TerminationCause::Exited,
                    },
                    children: ChildrenReaped::All,
                })
            }
        }
        struct ReadErrorRuntime;
        #[async_trait]
        impl ProcessRuntime for ReadErrorRuntime {
            async fn spawn(
                &self,
                _spec: CommandSpec,
            ) -> Result<Arc<dyn ProcessHandle>, RuntimeError> {
                Ok(Arc::new(ReadErrorHandle {
                    id: ProcessIdentity {
                        pid: 99999,
                        started_at: "2026-12-27T00:00:00Z".into(),
                    },
                }))
            }
        }

        let env = ValidationEnv::with_runtime("val-read-err", Arc::new(ReadErrorRuntime));
        env.write_default_user_config("", &["pass-cmd"]);
        let contract = command_contract("c-readerr", "pass-cmd", &[], &[], true);
        let spec = task_spec("t1", WorkspaceMode::None, false, vec![contract.clone()]);
        env.register_and_execute(spec).await;

        let started = env
            .validator
            .start("t1", 1, contract, vec![])
            .await
            .unwrap();
        let finished = env.validator.wait(&started.validation_id).await.unwrap();
        assert_eq!(finished.status, ValidationJobStatus::Finished);
        assert_eq!(finished.verdict, Some(ValidationVerdict::Error));
        assert!(
            finished
                .message
                .as_deref()
                .unwrap_or("")
                .contains("simulated broken pipe")
        );
    }
}

// §11.1, SAFE-03: 실행 중인 검증 명령을 취소하면 프로세스를 종료하고 Cancelled로 기록하며
// Scheduler에 통지합니다. 이미 끝난 Job의 재취소는 Ok(false), 모르는 ID는 NotFound입니다.
#[tokio::test]
async fn cancel_stops_running_validation_and_records_cancelled() {
    let env = ValidationEnv::plain("val-cancel");
    env.write_default_user_config("", &["long-sleep"]);

    let contract = command_contract("c-cancel", "long-sleep", &[], &[], true);
    let spec = task_spec("t1", WorkspaceMode::None, false, vec![contract.clone()]);
    env.register_and_execute(spec).await;

    let started = env
        .validator
        .start("t1", 1, contract, vec![])
        .await
        .unwrap();
    // Running 상태가 될 때까지 잠깐 기다립니다.
    for _ in 0..40 {
        if let Some(j) = env.db.validation(&started.validation_id).unwrap()
            && j.status == ValidationJobStatus::Running
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert!(env.validator.cancel(&started.validation_id).await.unwrap());
    let done = env.validator.wait(&started.validation_id).await.unwrap();
    assert_eq!(done.status, ValidationJobStatus::Cancelled);
    assert_eq!(done.verdict, None);
    assert!(done.finished_at.is_some());

    // 이미 취소 완료된 Job은 false, 없는 ID는 NotFound입니다.
    assert!(!env.validator.cancel(&started.validation_id).await.unwrap());
    assert!(matches!(
        env.validator.cancel("val-unknown").await,
        Err(ValidationError::NotFound { .. })
    ));

    // Scheduler가 취소된 필수 검증을 통과로 보지 않고 WaitingMaster로 둡니다.
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::WaitingMaster
    );
}

// §11.1, §11.3, GIT-08, VERIFY-07: 대상 Artifact가 고정한 Git Revision으로 임시 detached worktree를 열어 실행합니다.
// 고정 뒤 작업 트리가 바뀌어도 옛 대상 v1 검증은 commit A에서 실행돼 통과하고, 새 대상 v2 검증은 commit B에서 실행돼 실패합니다.
#[tokio::test]
async fn command_validation_pins_targets_and_runs_in_frozen_git_revision() {
    let env = ValidationEnv::git_repo("val-frozen-git");
    env.write_default_user_config("", &["check-v1"]);

    let contract = command_contract("check-frozen", "check-v1", &[], &["workspace-diff"], true);
    let mut spec = task_spec(
        "t1",
        WorkspaceMode::GitWorktree,
        false,
        vec![contract.clone()],
    );
    spec.workspace.workspace_id = Some("ws-git".into());
    let (_task, run_id) = env.register_and_execute(spec).await;

    let ws = env.db.workspace("ws-git").unwrap().unwrap();
    let wt_root = PathBuf::from(ws.root_path.as_deref().unwrap());

    // 1) result.txt = "v1-good" 작성 후 freeze → commit A, Diff Artifact v1 생성
    write_file(&wt_root.join("result.txt"), "v1-good\n");
    let commit_a = env.workspace.freeze("ws-git", "freeze v1").await.unwrap();
    let diff_a = env.workspace.diff("ws-git").await.unwrap();
    assert_eq!(diff_a.target_revision, commit_a);

    // 2) 작업 트리를 commit B로 바꾸고, 추가로 미커밋 파일까지 오염시킵니다.
    write_file(&wt_root.join("result.txt"), "v2-broken\n");
    let commit_b = env.workspace.freeze("ws-git", "freeze v2").await.unwrap();
    let diff_b = env.workspace.diff("ws-git").await.unwrap();
    assert_ne!(commit_a, commit_b);
    write_file(&wt_root.join("result.txt"), "dirty-unfrozen\n");

    // 3) 잘못된 task_revision 거부 (VersionConflict)
    assert!(matches!(
        env.validator
            .start("t1", 2, contract.clone(), vec![diff_a.diff.clone()])
            .await,
        Err(ValidationError::VersionConflict { .. })
    ));

    // 4) 서로 다른 두 Git Revision이 섞인 targets 거부 (NotAllowed)
    assert!(matches!(
        env.validator
            .start(
                "t1",
                1,
                contract.clone(),
                vec![diff_a.diff.clone(), diff_b.diff.clone()]
            )
            .await,
        Err(ValidationError::NotAllowed { .. })
    ));

    // 5) 쓰기 Git Worktree에서 고정 Commit 없는 대상 거부 (NotAllowed)
    let unpinned_text = env.put_artifact(
        "t1",
        1,
        &run_id,
        "workspace-diff",
        ArtifactKind::Text,
        "text/plain",
        None,
        b"no commit",
    );
    assert!(matches!(
        env.validator
            .start("t1", 1, contract.clone(), vec![unpinned_text])
            .await,
        Err(ValidationError::NotAllowed { .. })
    ));

    // 6) 대상 v1(commit A)으로 검증 실행 → 오염된 현재 worktree가 아니라 commit A에서 실행돼 Passed!
    let j1 = env
        .validator
        .start("t1", 1, contract.clone(), vec![diff_a.diff.clone()])
        .await
        .unwrap();
    let r1 = env.validator.wait(&j1.validation_id).await.unwrap();
    assert_eq!(
        r1.verdict,
        Some(ValidationVerdict::Passed),
        "{:?}",
        r1.message
    );

    // 임시 detached worktree는 종료 후 정리됩니다.
    let temp_wt = env
        .state
        .join("validation-worktrees")
        .join(&j1.validation_id);
    assert!(!temp_wt.exists(), "temp worktree should be cleaned up");

    // 근거 보고서에 고정 Revision(commit A)이 기록됩니다.
    let rep1_ver = env.db.artifact_version(&r1.evidence[1]).unwrap().unwrap();
    let rep1: Value = serde_json::from_slice(
        &env.artifacts
            .read(&r1.evidence[1], 0, rep1_ver.size_bytes as u32)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rep1["frozenRevision"], commit_a);

    // 7) 같은 Task를 재작업해 대상 v2(commit B)로 검증 실행 → commit B의 "v2-broken"을 읽어 Failed!
    env.scheduler
        .request_rework(Actor::User, "t1", "new candidate")
        .await
        .unwrap();
    let adm = env
        .scheduler
        .request_run(
            Actor::User,
            "t1",
            SessionRequest {
                mode: SessionMode::Fresh,
                source_session_id: None,
                source_turn_id: None,
                capsule_version_id: None,
            },
            "run-t1-2",
        )
        .await
        .unwrap();
    let telos_core::scheduler::RunAdmission::Started { run_id: run2 } = adm else {
        panic!("expected Started");
    };
    env.scheduler
        .on_run_finished(telos_core::scheduler::RunReport {
            run_id: run2,
            status: RunStatus::Succeeded,
            failure: None,
            message: None,
            native_session_id: None,
            native_turn_ids: vec![],
        })
        .await
        .unwrap();

    let j2 = env
        .validator
        .start("t1", 1, contract, vec![diff_b.diff.clone()])
        .await
        .unwrap();
    let r2 = env.validator.wait(&j2.validation_id).await.unwrap();
    assert_eq!(
        r2.verdict,
        Some(ValidationVerdict::Failed),
        "{:?}",
        r2.message
    );
}

// VAL-01: File·Checksum·Schema·Human 기본 검증과 P1 미지원 종류 거부를 확인합니다.
#[tokio::test]
async fn file_checksum_schema_human_and_unsupported_kinds() {
    let env = ValidationEnv::plain("val-kinds");
    env.write_default_user_config("", &[]);

    let mut file_params = JsonObject::new();
    file_params.insert("minBytes".into(), json!(5));
    let c_file = ValidationContract {
        id: "c-file".into(),
        revision: 1,
        kind: ValidationKind::File,
        target_output_names: vec!["doc".into()],
        parameters: file_params,
        required: true,
    };

    let mut schema_params = JsonObject::new();
    schema_params.insert("expectedType".into(), json!("object"));
    schema_params.insert("requiredKeys".into(), json!(["summary", "score"]));
    let c_schema = ValidationContract {
        id: "c-schema".into(),
        revision: 1,
        kind: ValidationKind::Schema,
        target_output_names: vec!["data".into()],
        parameters: schema_params,
        required: true,
    };

    let c_checksum = ValidationContract {
        id: "c-checksum".into(),
        revision: 1,
        kind: ValidationKind::Checksum,
        target_output_names: vec!["doc".into()],
        parameters: JsonObject::new(),
        required: true,
    };

    let c_human = ValidationContract {
        id: "c-human".into(),
        revision: 1,
        kind: ValidationKind::Human,
        target_output_names: vec!["doc".into()],
        parameters: JsonObject::new(),
        required: true,
    };

    let spec = task_spec(
        "t1",
        WorkspaceMode::None,
        false,
        vec![
            c_file.clone(),
            c_schema.clone(),
            c_checksum.clone(),
            c_human.clone(),
        ],
    );
    let (_task, run_id) = env.register_and_execute(spec).await;

    let doc = env.put_artifact(
        "t1",
        1,
        &run_id,
        "doc",
        ArtifactKind::Document,
        "text/markdown",
        Some("docs/out.md".into()),
        b"# hello world",
    );
    let good_json = env.put_artifact(
        "t1",
        1,
        &run_id,
        "data",
        ArtifactKind::Structured,
        "application/json",
        None,
        br#"{"summary":"ok","score":95}"#,
    );
    let bad_json = env.put_artifact(
        "t1",
        1,
        &run_id,
        "data",
        ArtifactKind::Structured,
        "application/json",
        None,
        br#"{"summary":"missing score"}"#,
    );

    // P1 미지원 종류는 NotAllowed로 거부합니다.
    for kind in [
        ValidationKind::Visual,
        ValidationKind::AiReview,
        ValidationKind::Assertion,
        ValidationKind::Custom,
    ] {
        let unsupported = ValidationContract {
            id: format!("p1-{kind:?}"),
            revision: 1,
            kind,
            target_output_names: vec![],
            parameters: JsonObject::new(),
            required: false,
        };
        assert!(matches!(
            env.validator.start("t1", 1, unsupported, vec![]).await,
            Err(ValidationError::NotAllowed { .. })
        ));
    }

    // File 통과
    let jf = env
        .validator
        .start("t1", 1, c_file, vec![doc.clone()])
        .await
        .unwrap();
    assert_eq!(
        env.validator.wait(&jf.validation_id).await.unwrap().verdict,
        Some(ValidationVerdict::Passed)
    );

    // Schema 실패 후 올바른 대상으로 재검증 통과
    let js_bad = env
        .validator
        .start("t1", 1, c_schema.clone(), vec![bad_json])
        .await
        .unwrap();
    assert_eq!(
        env.validator
            .wait(&js_bad.validation_id)
            .await
            .unwrap()
            .verdict,
        Some(ValidationVerdict::Failed)
    );
    let js_good = env
        .validator
        .start("t1", 1, c_schema, vec![good_json])
        .await
        .unwrap();
    assert_eq!(
        env.validator
            .wait(&js_good.validation_id)
            .await
            .unwrap()
            .verdict,
        Some(ValidationVerdict::Passed)
    );

    // Checksum 통과 + 기대 Checksum 불일치 실패
    let jc = env
        .validator
        .start("t1", 1, c_checksum, vec![doc.clone()])
        .await
        .unwrap();
    assert_eq!(
        env.validator.wait(&jc.validation_id).await.unwrap().verdict,
        Some(ValidationVerdict::Passed)
    );
    let mut bad_checksum_params = JsonObject::new();
    bad_checksum_params.insert("expected".into(), json!("sha256:0000"));
    let c_checksum_bad = ValidationContract {
        id: "c-checksum-bad".into(),
        revision: 1,
        kind: ValidationKind::Checksum,
        target_output_names: vec!["doc".into()],
        parameters: bad_checksum_params,
        required: false,
    };
    let jcb = env
        .validator
        .start("t1", 1, c_checksum_bad, vec![doc.clone()])
        .await
        .unwrap();
    assert_eq!(
        env.validator
            .wait(&jcb.validation_id)
            .await
            .unwrap()
            .verdict,
        Some(ValidationVerdict::Failed)
    );

    // Human 검증 취소 경로 확인 (ad-hoc optional human check)
    let c_human_cancel = ValidationContract {
        id: "c-human-cancel".into(),
        revision: 1,
        kind: ValidationKind::Human,
        target_output_names: vec!["doc".into()],
        parameters: JsonObject::new(),
        required: false,
    };
    let jhc = env
        .validator
        .start("t1", 1, c_human_cancel, vec![doc.clone()])
        .await
        .unwrap();
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::WaitingUser
    );
    assert!(env.validator.cancel(&jhc.validation_id).await.unwrap());
    let jhc_done = env.db.validation(&jhc.validation_id).unwrap().unwrap();
    assert_eq!(jhc_done.status, ValidationJobStatus::Cancelled);
    assert_eq!(jhc_done.verdict, None);
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::Validating
    );

    // Human 검증: WaitingUser로 진입하고 user_only 승인 요청이 생성됩니다 (§11.2).
    let jh = env
        .validator
        .start("t1", 1, c_human, vec![doc.clone()])
        .await
        .unwrap();
    assert_eq!(jh.status, ValidationJobStatus::Running);
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::WaitingUser
    );

    let approvals = env.db.plan_approvals(PLAN_ID).unwrap();
    let approval = approvals.last().unwrap();
    let approval_id = approval.approval_id.clone();
    assert!(approval.user_only);

    // 마스터는 human 검증용 user_only 승인을 결정할 수 없습니다.
    assert!(matches!(
        env.approvals
            .decide(
                &approval_id,
                ApprovalActor::Master {
                    master_run_id: "run-m".into()
                },
                ApprovalAnswer::Allow
            )
            .await,
        Err(ValidationError::Forbidden { .. })
    ));

    // 사용자가 허용하고 finish_human을 부르면 Passed → 모든 필수 검증 통과 → Verified!
    env.approvals
        .decide(&approval_id, ApprovalActor::User, ApprovalAnswer::Allow)
        .await
        .unwrap();
    let jh_done = env
        .validator
        .finish_human(&jh.validation_id, &approval_id)
        .await
        .unwrap();
    assert_eq!(jh_done.verdict, Some(ValidationVerdict::Passed));
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::Verified
    );
}

// §14.1, OPS-03: Store를 닫고 다시 열어도 ValidationJob·근거 Artifact·Journal이 그대로 남습니다.
#[tokio::test]
async fn restart_reopen_store_preserves_validation_jobs_and_evidence() {
    let env = ValidationEnv::plain("val-restart");
    env.write_default_user_config("", &["pass-cmd"]);

    let contract = command_contract("c-persist", "pass-cmd", &[], &["out"], true);
    let spec = task_spec("t1", WorkspaceMode::None, false, vec![contract.clone()]);
    let (_task, run_id) = env.register_and_execute(spec).await;

    let target = env.put_artifact(
        "t1",
        1,
        &run_id,
        "out",
        ArtifactKind::Text,
        "text/plain",
        None,
        b"artifact body",
    );

    let started = env
        .validator
        .start("t1", 1, contract, vec![target.clone()])
        .await
        .unwrap();
    let before = env.validator.wait(&started.validation_id).await.unwrap();
    assert_eq!(before.verdict, Some(ValidationVerdict::Passed));

    // Core 재시작 재현: DB와 ArtifactStore를 닫고 다시 엽니다.
    let env = env.reopen();
    let after = env.db.validation(&started.validation_id).unwrap().unwrap();
    assert_eq!(after, before);

    let task_vals = env.db.task_validations("t1").unwrap();
    assert_eq!(task_vals.len(), 1);
    assert_eq!(task_vals[0].validation_id, before.validation_id);

    // 근거 Artifact도 재시작 후 Checksum 검증과 함께 정상 읽힙니다.
    for ev in &after.evidence {
        let ver = env.db.artifact_version(ev).unwrap().unwrap();
        let bytes = env.artifacts.read(ev, 0, ver.size_bytes as u32).unwrap();
        assert!(!bytes.is_empty());
    }
    assert_eq!(
        env.db.task("t1").unwrap().unwrap().status,
        TaskStatus::Verified
    );
}

/// 명령 출력의 비밀정보는 가린 뒤 근거 로그로 저장합니다 (Spec §15.1, SAFE-04).
#[tokio::test(flavor = "multi_thread")]
async fn command_logs_are_masked_before_they_are_stored() {
    let env = ValidationEnv::plain("val-mask");
    let helper = toml_escape_path(&helper_binary());
    env.write_default_user_config(
        &format!(
            "\n[commands.leak-cmd]\nprogram = \"{helper}\"\nargs = [\"--pass\", \"API_KEY=abcdefgh12345678 sk-proj-ABCDEFGHIJKLMNOPQRSTUV\"]\nallowedExtraArgs = []\ntimeoutSecs = 30\n"
        ),
        &["leak-cmd"],
    );
    let contract = command_contract("check-leak", "leak-cmd", &[], &[], true);
    let spec = task_spec("t1", WorkspaceMode::None, false, vec![contract.clone()]);
    let (_task, _run_id) = env.register_and_execute(spec).await;
    let queued = env
        .validator
        .start("t1", 1, contract, vec![])
        .await
        .unwrap();
    let finished = env.validator.wait(&queued.validation_id).await.unwrap();
    assert_eq!(finished.verdict, Some(ValidationVerdict::Passed));
    let log = env
        .db
        .artifact_version(&finished.evidence[0])
        .unwrap()
        .unwrap();
    let text = String::from_utf8(
        env.artifacts
            .read(&finished.evidence[0], 0, log.size_bytes as u32)
            .unwrap(),
    )
    .unwrap();
    assert!(!text.contains("abcdefgh12345678"), "{text}");
    assert!(!text.contains("sk-proj-ABCDEF"), "{text}");
    assert!(text.contains("API_KEY=[masked:secret-value]"), "{text}");
    assert!(text.contains("[masked:api-key]"), "{text}");
}
