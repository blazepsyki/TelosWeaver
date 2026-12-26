# PH1-VALIDATION 검증 기록

> Spec §19.5.8 형식입니다. 실행하지 않은 시험을 통과로 적지 않습니다.

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-VALIDATION |
| 담당 | Antigravity CLI (`ph1/validation` 위임 실행, 진행 결정 OD-13·OD-14) |
| Branch / Worktree | `ph1/validation` / `D:\worktree\TelosWeaver\ph1-validation` |
| 기준 Commit | `6cc5707` (`master`, PH1-HOST·PH1-MASTER H1 통합 뒤) |
| 결과 Commit | 통합 담당 검수·커밋 예정(OD-14, 작업 트리 미커밋) |
| 계약 변경 | 없음 (H0 Trait·`ValidationError`·`telos-schema` 미변경. §5에 후속 검토용 변경 요청 초안 기록) |

## 1. 수정 파일

- `crates/core/src/validation/mod.rs`: 하위 모듈 등록(`mod approval; mod local; mod time;`)과 공개 타입 재내보내기(`LocalValidator`, `LocalValidatorConfig`, `LocalValidatorDeps`, `StoreApprovalService`, `ApprovalServiceConfig`, `Clock`, 출력 상한 상수) 추가. 기존 `Validator`·`ApprovalService` Trait 서명과 `ApprovalRequest`·`ValidationError` 정의는 바꾸지 않았습니다.
- `crates/core/src/validation/local.rs`: `Validator` 구현 `LocalValidator`
- `crates/core/src/validation/approval.rs`: `ApprovalService` 구현 `StoreApprovalService`
- `crates/core/src/validation/time.rs`: RFC 3339 UTC 초 단위 시각 변환·해석과 주입 가능한 `Clock`
- `crates/core/tests/fixtures/validation/helper.rs`: 교차 플랫폼(Windows·Linux) 검증 명령 시험용 `std` 전용 도우미 실행 파일 원본
- `crates/core/tests/fixtures/validation/mod.rs`: `ValidationEnv`(실제 `SqliteStore`·`FsArtifactStore`·`LocalWorkspaceManager`·`FileConfigService`·`ConfigPolicy`·`TaskScheduler`·`LocalValidator`·`StoreApprovalService`) 시험 지원 모듈
- `crates/core/tests/validation_validator.rs`: `LocalValidator` 통합 시험 8개
- `crates/core/tests/validation_approvals.rs`: `StoreApprovalService` 통합 시험 6개
- `docs/phase-1/evidence/PH1-VALIDATION/README.md`: 이 문서

새 Crate 의존성을 추가하지 않았습니다. `crates/schema/**`, `crates/core/src/lib.rs`, 다른 모듈, Spec, 배정표는 수정하지 않았습니다.

## 2. 구현한 기능

Core 모듈 사이는 모두 공개 Trait(`Arc<dyn Store>`, `Arc<dyn ArtifactStore>`, `Arc<dyn ConfigService>`, `Arc<dyn Scheduler>`, `Arc<dyn ProcessRuntime>`, `Option<Arc<dyn ApprovalService>>`)으로 연결했습니다(§19.6.2).

### 2.1 `LocalValidator` (`Validator` 구현 — Spec §11.1·§11.3, H0 D8, VAL-01, VERIFY-01·02·06·07, GIT-08)

- **이름 붙인 명령만 허용 (H0 D8, CFG-02, VERIFY-06):** `ValidationKind::Command`는 `CommandValidationParameters`(`deny_unknown_fields`)로만 해석해 Task 입력의 임의 Shell 문자열 필드를 거부합니다. `ConfigService::resolve` 결과에 `commands.<이름>`이 등록되어 있고, 동시에 `effective_permissions`의 `permissions.commands`에 허용된 명령만 실행합니다. 추가 인자(`args`)도 `ValidationCommand.allowed_extra_args`에 있는 항목만 허용합니다. 조건을 어기거나 Task에 고정된 계약을 완화하려 하면 `ValidationError::NotAllowed`로 즉시 거부하며 Task 상태를 바꾸지 않습니다.
- **대상 Version·계약 Revision·고정 Workspace Revision 고정 (§11.1, §11.3, GIT-08, VERIFY-07):** `task_revision`이 현재 `TaskRecord.spec.revision`과 다르면 `VersionConflict`로 거부합니다. 모든 대상 Artifact가 존재하고 해당 `(task_id, task_revision)` 소속이며 `contract.target_output_names`를 빠짐없이 덮는지 확인하고, `ArtifactHolder::Validation` 참조를 붙여 정리 대상에서 보호합니다. 대상 Artifact에 고정된 Git Commit Revision이 있으면 상태 디렉터리 아래 `<state_dir>/validation-worktrees/<validation_id>`에 임시 detached worktree를 체크아웃해 그 Revision에서 명령을 실행한 뒤 종료 후 정리합니다. 서로 다른 Git Revision이 섞이거나 쓰기 `git-worktree` 대상에 고정 Commit이 없으면 `NotAllowed`로 거부합니다.
- **상태 전이·근거 Artifact·Timeout·취소 (§11.1, VERIFY-01):** `start`는 사전 검사를 통과한 뒤 Task가 `Executed`면 `Scheduler::begin_validation(Actor::Core, task_id)`을 호출하고 `Queued` Job을 저장해 반환합니다. 백그라운드 실행 중 `Queued → Running → Finished` 또는 `Cancelling → Cancelled` 전이를 `Store`에 조건부 쓰기(`StateWrite::Validation` → `JournalKind::ValidationRecorded`)로 남깁니다. 명령 출력 로그(`text/plain`)와 실행 보고서(`application/json`, 명령 이름·프로그램·인자·고정 Revision·대상·종료 코드·판정·시작/종료 시각·소요 ms)를 Artifact로 저장해 `job.evidence`에 연결합니다. `ValidationCommand.timeout_secs` 초과나 `cancel` 호출 시 `ProcessHandle::terminate(cancel_grace)`로 자식 프로세스까지 종료합니다.
- **실패와 Validator 오류·판정 불가의 분리 (§11.1):**
  - `Passed`: 명령이 정상 종료(`Exited`, 종료 코드 0)했고 출력 스트림과 근거 저장에 오류가 없을 때만 기록합니다.
  - `Failed`: 명령이 정상 실행되었고 0이 아닌 종료 코드를 반환한 경우입니다.
  - `Inconclusive`: Timeout으로 판정할 수 없는 경우입니다.
  - `Error`: 실행 파일 미발견·시작 실패, 임시 worktree 준비 실패, 출력 `ReadError` 또는 `LineTooLong`, 근거 Artifact 저장 실패, 비정상/외부 종료입니다. 알 수 없는 결과를 `Passed`로 기록하지 않습니다.
- **Scheduler 통지 (§9.4·§9.5, VERIFY-02):** 최종 상태 저장 뒤 `Scheduler::on_validation_finished(task_id, validation_id)`를 호출합니다.
- **기본 비명령 검증 (VAL-01):**
  - `File`: 대상 Artifact 읽기 가능성·Checksum과 선택 조건(`minBytes`, `maxBytes`, `contentType`, `expectedPath`)을 검사합니다.
  - `Checksum`: 저장 내용 Checksum 무결성과 선택 조건(`expected`, `expectedChecksums`)을 검사합니다.
  - `Schema`: UTF-8 JSON 해석과 선택 조건(`expectedType`, `requiredKeys`)을 검사합니다.
  - `Human`: `Running` Job을 만들고 `ApprovalService`가 연결되어 있으면 `user_only: true` 결과 검토 승인 요청을 생성하며 `Scheduler::begin_wait(WaitKind::User)`로 진입합니다. `LocalValidator::finish_human`은 `ApprovalActor::User`의 결정과 대상·계약 일치를 확인한 뒤 판정을 저장하고 `end_wait`·`on_validation_finished`를 호출합니다. 마스터 결정은 `Forbidden`으로 거부합니다.
- **경로 해석 보조:** Windows `CreateProcessW`가 `lpApplicationName`에서 `PATH`를 자동 탐색하지 않으므로, 설정의 `program`이 단순 명령 이름이면 현재 환경의 `PATH`에서 실행 파일을 찾아 `ProcessRuntime::spawn`에 전달합니다.

### 2.2 `StoreApprovalService` (`ApprovalService` 구현 — Spec §11.2·§11.3, §13.1, VERIFY-03·07, GIT-05·08, SAFE-05)

- **요청 고정 (`request`):** 대상 Artifact 존재를 확인하고 현재 `ConfigService::resolve`의 Digest를 `policy_revision`으로 고정합니다. `Action` 승인에 `action`이 없거나 `expires_at` 형식이 잘못되면 `NotAllowed`로 거부합니다. `action`이 현재 정책의 `masterApprovableActions`에 없으면 `user_only = true`로 강제합니다(§13.1). `StateWrite::Approval`과 대상별 `StateWrite::ArtifactReference`(`ArtifactHolder::Approval`)를 한 Transaction으로 저장합니다.
- **결정 (`decide`):** `user_only` 승인이거나 `masterApprovableActions`에 없는 행위에 `ApprovalActor::Master`가 결정하려 하면 `ValidationError::Forbidden`으로 거부합니다. 이미 결정·철회·소비·만료된 승인의 중복 결정은 `VersionConflict`로 거부합니다. 기한이 지났으면 `ApprovalState::Expired`를 저장하고 `NotAllowed`를 반환합니다.
- **실행 직전 1회 소비 (`consume`):** 만료 여부를 먼저 확인해 만료 시 `Expired`를 저장하고 `Ok(false)`를 돌려줍니다. 현재 설정의 `policy_revision`을 다시 계산해 `ApprovalDecision::permits(targets, action, &current_policy_revision)`을 검사합니다. 대상 Version 집합·행위·인자 Digest·Policy Revision·결정 주체가 모두 맞을 때만 `Consumed`로 조건부 갱신하고 `Ok(true)`를 반환합니다. 동시 호출도 내부 직렬화 잠금과 `Store` 버전 검사로 정확히 한 번만 성공합니다.
- **철회 (`revoke`):** 이미 `Consumed`된 승인은 `VersionConflict`로 거부하고, 이미 `Revoked`면 멱등하게 성공합니다. 그 외 상태는 같은 `WriteBatch`에 `StateWrite::Approval`(`Revoked` → `JournalKind::ApprovalRecorded`)과 철회 사유를 담은 `StateWrite::Journal`(`JournalKind::Control`, `event: "approval_revoked"`)을 함께 기록합니다.
- **보조 메서드:** 단건 조회 `get`, Plan 내 기한 경과 항목 정리 `expire_stale`을 제공합니다.

## 3. Stub·미지원·미검증

- **P1 검증 종류 미지원 (`Assertion`, `AiReview`, `Visual`, `Custom`):** Spec §11.1·수용 대조표의 P1 범위이므로 구현하지 않았고, `start` 호출 시 `ValidationError::NotAllowed`로 명시 거부합니다.
- **`Schema` 검증 범위:** 새 Crate 의존성을 추가할 수 없으므로 전체 JSON Schema Draft-2020-12 평가기는 포함하지 않았습니다. 현재는 유효 JSON 파싱과 `expectedType`·`requiredKeys` 기본 계약만 검사합니다.
- **`Phase1Core`·Daemon·Local API 연결:** `crates/core/src/integration/**`는 수정 범위 밖이므로 `Phase1Core` 연결은 하지 않았습니다(§6 인계 참고).
- **Linux (`Psyki-NAS`) 미실행:** 이 세션에서는 Windows 로컬만 실행했습니다. Linux 시험은 통합 담당이 `Psyki-NAS`에서 아래 §4의 명령으로 실행합니다.
- **Windows `NativeRuntime`의 다중 호출 프록시(symlink) 참고:** `crates/adapters/src/runtime/windows.rs`가 `spec.program.canonicalize()` 결과를 `argv[0]`으로 넘기므로, Windows에서 `~/.cargo/bin/cargo.exe`처럼 `rustup.exe`를 가리키는 프록시는 `cargo --version` 실행 시 `rustup`으로 동작할 수 있습니다. 본 모듈은 `crates/adapters/**`를 수정할 수 없으므로 시험에서는 `git --version`과 자체 컴파일한 도우미 바이너리를 사용했고, 해당 관찰을 §6 인계에 남겼습니다.

## 4. 시험

환경: Windows 11 x64 (`Psyki-HOME`), `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `cargo 1.100.0`, `git 2.56.0.windows.4`.

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --test validation_validator --test validation_approvals` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 실패 0개 | 14개 통과(`validation_validator` 8개, `validation_approvals` 6개), 실패 0개 | 0 | 통합(실제 SQLite·ArtifactStore·Git Worktree·FileConfigService·TaskScheduler·네이티브 프로세스, 1건은 `ReadError` 대역) |
| `cargo test --workspace` | 2026-12-27 | 동일 | 회귀 실패 없음 | 425개 통과, 실패 0개, 무시 60개 | 0 | 워크스페이스 회귀 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 2026-12-27 | 동일 | 경고 없음 | 통과(경고 0개) | 0 | 정적 검사 |
| `cargo fmt --all --check` | 2026-12-27 | 동일 | 포맷 차이 없음 | 통과 | 0 | 포맷 검사 |
| `cargo test --offline -p telos-core --test validation_validator --test validation_approvals` / `cargo test --offline --workspace` / `cargo clippy --offline --workspace --all-targets -- -D warnings` / `cargo fmt --all --check` | 미실행 (통합 담당 실행 예정) | Linux x64 / `Psyki-NAS` | 실패·경고 없음 | 미실행 | — | Linux 회귀(통합 담당이 `~/tw-ph1-validation`에서 실행) |

시험별 확인 내용 (`validation_validator.rs` 8개, `validation_approvals.rs` 6개):

| 시험 | 확인 내용 |
|---|---|
| `allowed_command_passes_stores_evidence_and_notifies_scheduler` | 허용 명령(`helper --pass` + `allowedExtraArgs`, `git --version` PATH 탐색) 통과, `Queued → Running → Finished` 전이와 `JournalKind::ValidationRecorded`, 로그·JSON 보고서 근거 Artifact 저장과 참조, `Executed → Validating → Verified` 전이 및 `complete_task` 전 완료 차단(VAL-01, VERIFY-01·02) |
| `allowed_command_failure_is_failed_and_triggers_rework` | 0이 아닌 종료 코드의 `Failed` 분류(오류와 구분), stderr 로그·종료 코드 저장, Scheduler 재작업(`Ready`) 전이(§11.1, §9.5) |
| `unknown_command_shell_string_disallowed_args_and_weakened_contract_are_rejected` | 미등록 명령 이름, 임의 `shell` 필드, 허용 목록 밖 추가 인자, 사용자 권한 상한 밖 프로젝트 명령, Task 고정 계약 완화(`required` 변경)의 `NotAllowed` 거부 및 Task 상태·Job 무변경(H0 D8, CFG-02, VERIFY-06) |
| `timeout_spawn_failure_and_unreadable_output_are_cannot_judge_never_passed` | Timeout → `Inconclusive`, 없는 실행 파일 → `Error`, `max_line_bytes` 초과(`LineTooLong`, 종료 코드 0) → `Error`, 스트림 `ReadError`(종료 코드 0) → `Error`, 모두 `Passed` 금지 및 Scheduler `WaitingMaster`(복귀 `Validating`) 전이(§11.1) |
| `cancel_stops_running_validation_and_records_cancelled` | 실행 중 장기 명령 취소(`Ok(true)`), 프로세스 정지 후 `Cancelled`(`verdict: None`) 저장, 완료 후 재취소 `Ok(false)`, 없는 ID `NotFound`, Scheduler `WaitingMaster` 전이(§11.1, SAFE-03) |
| `command_validation_pins_targets_and_runs_in_frozen_git_revision` | Git Worktree `freeze` 후 작업 트리 오염·후속 Commit B가 있어도 Commit A 대상 검증은 임시 detached worktree에서 Commit A를 읽어 통과하고 Worktree 정리, Commit B 대상 검증은 실패, Revision 불일치(`VersionConflict`)·충돌 Revision·미고정 쓰기 Git 대상 거부(§11.1·§11.3, GIT-08, VERIFY-07) |
| `file_checksum_schema_human_and_unsupported_kinds` | `File`·`Checksum`(일치/불일치)·`Schema`(실패 후 재검증 통과)·`Human`(취소 및 `user_only` 승인 연계, 마스터 거부, 사용자 허용 → `Verified`)과 P1 미지원 4종 `NotAllowed` 거부(VAL-01, §11.2) |
| `restart_reopen_store_preserves_validation_jobs_and_evidence` | `SqliteStore`·`FsArtifactStore` 재오픈 뒤 `ValidationJob`·근거 Artifact(Checksum 검증 포함)·Task `Verified` 상태 보존(§14.1, OPS-03) |
| `approval_user_only_rejects_master_and_enforces_master_approvable_actions` | `user_only` 승인에 대한 마스터 결정 `Forbidden` 거부·중복 결정 `VersionConflict`·사용자 허용/반려(`Denied`), `masterApprovableActions` 밖 행위의 사용자 전용 강제, 허용 행위의 마스터 승인·소비(§11.2, §13.1, SAFE-05, VERIFY-03) |
| `approval_expiry_blocks_decide_and_consume_and_records_expired` | 시계 진행으로 만료된 승인의 `decide` 거부(`NotAllowed`)·`consume` 거부(`Ok(false)`) 및 Store `Expired` 기록(§11.2) |
| `approval_consume_succeeds_exactly_once` | `Pending` 소비 불가, 동시 `consume` 호출 중 정확히 1회만 `Ok(true)`→`Consumed`, 이후 재소비 `Ok(false)`(§11.2) |
| `approval_rejects_target_action_and_policy_mismatch` | 출력 Version 변경·일부 누락·행위/인자 Digest 변경·설정(`config.toml`) 변경 시 `consume`이 `Ok(false)` 반환, 대상 순서 변경(`[v2, v1]`)은 일치로 소비 성공(§11.2·§11.3, VERIFY-07, GIT-05·08, E2E-05) |
| `approval_revoke_invalidates_and_writes_journal` | `revoke`의 `Revoked` 전이·소비 차단·반복 철회 멱등성·`Consumed` 철회 시 `VersionConflict`, `ApprovalRecorded` + 철회 사유 `Control` Journal 기록(§11.2, §14.1) |
| `restart_reopen_store_preserves_approvals_and_journal` | `SqliteStore` 재오픈 뒤 `Granted`·`Consumed` 승인, 대상 `ArtifactReference`, `ApprovalRecorded` Journal 보존 및 재시작 후 재소비 차단(§14.1, SAFE-06) |

## 5. 변경 요청 초안

PH1-VALIDATION 구현 자체를 막는 계약 결함은 없었으며 계약 코드는 변경하지 않았습니다. H2 통합(`PH1-MASTER`·`PH1-HOST`·`PH1-SCHED` 연계) 때 통합 담당이 검토할 수 있도록 두 가지 개선 초안을 남깁니다.

### 초안 1: `Validator` Trait의 `human` 검증 종결 메서드 추가 여부

- **대상:** `crates/core/src/validation/mod.rs`의 `Validator` Trait
- **필요한 메서드:** `async fn finish_human(&self, validation_id: &str, approval_id: &str) -> Result<ValidationJob, ValidationError>` (현재는 `LocalValidator` 구체 메서드로 구현함)
- **이유:** `Validator` Trait은 `start`·`cancel`만 정의하고 있어, `Arc<dyn Validator>`만 주입받은 호출자(예: Local API·MASTER)가 사용자 승인 완료 뒤 `Human` 검증 Job을 판정 확정하려면 구체 타입 참조가 필요합니다.
- **영향 작업:** PH1-VALIDATION, PH1-HOST, PH1-MASTER
- **시험 계획:** `phase1_h0_interfaces.rs`의 object-safety 확인, `validation_validator.rs`의 `Human` 검증 경로를 `dyn Validator` 경유로 재확인.

### 초안 2: `Scheduler::complete_task`의 결과 검토 승인 재검사 강화

- **대상:** `crates/core/src/scheduler/service.rs`의 `complete_task`
- **내용:** 현재 `complete_task`는 `store.plan_approvals`에서 `state == Granted && answer == Allow`만 확인하며, `user_only` 결정 주체·`expires_at`·현재 `policy_revision`·대상 Artifact Version 집합 일치 여부(`ApprovalDecision::permits`)나 `ApprovalService::consume` 호출을 수행하지 않습니다.
- **이유:** Spec §11.2·VERIFY-03·VERIFY-07에 따라 결과 검토 승인도 기한 만료·정책 변경·출력 후보 변경 뒤에 재사용되지 않아야 합니다.
- **영향 작업:** PH1-SCHED, PH1-VALIDATION, PH1-MASTER
- **시험 계획:** 만료·정책 변경·대상 변경된 `ResultReview` 승인으로 `complete_task`가 거부되는 통합 시험 추가.

## 6. 통합 담당 인계

### 6.1 `Phase1Core` 연결 방법 (`crates/core/src/integration/phase1.rs`)

`Phase1Core::open`에서 `scheduler`를 만든 직후 아래와 같이 조립해 `Phase1Core` 필드로 노출하면 됩니다(순환 참조 없음).

```rust
let approvals = Arc::new(StoreApprovalService::new(
    ApprovalServiceConfig::new(options.project_root.clone()),
    store.clone(),
    settings.clone(),
    None,
));
let validator = Arc::new(LocalValidator::new(LocalValidatorDeps {
    config: LocalValidatorConfig::new(
        options.project_root.clone(),
        options.state_dir.clone(),
    ),
    store: store.clone(),
    artifacts: artifacts.clone(),
    settings: settings.clone(),
    scheduler: scheduler.clone() as Arc<dyn Scheduler>,
    runtime: Some(Arc::new(telos_adapters::runtime::NativeRuntime)),
    approvals: Some(approvals.clone() as Arc<dyn ApprovalService>),
    clock: None,
}));
```

### 6.2 `WorkspaceManager::merge` 연계 (GIT-05·08, E2E-05)

원본 Branch 반영 직전에 호출자(HOST/MASTER)가 `approvals.consume(&approval_id, &targets, Some(&merge_action)).await?`가 `true`일 때만 `workspace.merge(request)`를 호출합니다. 대상 Artifact Version·`args_digest`·현재 설정 Digest 중 하나라도 달라졌거나 이미 소비·철회·만료되었으면 `consume`이 `false`를 돌려주어 반영을 막습니다.

### 6.3 Linux (`Psyki-NAS`) 검증 명령

Worktree(예: `~/tw-ph1-validation`)에서 아래 명령으로 Linux 시험을 확인해 주세요.

```bash
cargo test --offline -p telos-core --test validation_validator --test validation_approvals
cargo test --offline --workspace
cargo clippy --offline --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

### 6.4 추가 참고

- `crates/adapters/src/runtime/windows.rs`의 `spec.program.canonicalize()`는 Windows `rustup` 프록시(`~/.cargo/bin/cargo.exe` 등)를 `rustup.exe`로 풀어 `argv[0]`을 바꿉니다. 실제 프로젝트에서 `[commands.*]`에 `program = "cargo"`를 Windows에서도 쓰려면 `windows.rs`가 `argv[0]`에 원본 파일명을 유지하거나 `canonicalize()` 전 경로를 보존하는 개선을 PH1-HOST에서 검토할 수 있습니다.
- `docs/SUPPORT_BACKLOG.md` 반영 참고: P1 검증 종류(`Assertion`·`AiReview`·`Visual`·`Custom`) 미지원 및 `Schema` 전체 JSON Schema 평가기 미포함은 P1 범위입니다.
