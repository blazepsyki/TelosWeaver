# PH1-HOST 검증 기록

> Spec §19.5.8 형식입니다. 실행하지 않은 시험을 통과로 적지 않습니다.

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-HOST (H1 범위) |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04, 통합 담당이 직접) |
| Branch / Worktree | `ph1/host` / `D:\worktree\TelosWeaver\ph1-host` (PH1-MASTER와 같은 Branch) |
| 기준 Commit | `cabb9d6` (`master`, PH1-CONTEXT 병합 뒤) |
| 결과 Commit | `7c7ff9a`, `f7a7d81`, `c7ebda1` |
| 계약 변경 | REQ1-006(Scheduler가 Native Session ID로 바꿔 전달, 마스터 제어 Turn 준비) |

## 1. 수정 파일

- `crates/core/src/execution/outcome.rs`(새 파일): 종료 판정 `run_outcome`(감독기에서 옮김), 답변 글 `assistant_text`
- `crates/core/src/execution/launch.rs`(새 파일): `LaunchPlan`·`LaunchBoard`, 실행 기본값 `LaunchDefaults`(OD-30), Provider별 Launcher(`BoardClaudeLauncher`·`BoardCodexLauncher`·`BoardAgyLauncher`), `ProviderCatalog` 구현 `AdapterCatalog`
- `crates/core/src/execution/host.rs`(새 파일): `Executor` 구현 `HostExecutor`
- `crates/core/src/execution/supervisor.rs`: 판정 함수를 `outcome`에서 가져옴. 이벤트 검사 실패 때 실패 원인 기록
- `crates/core/src/context/usage.rs`(새 파일): 이벤트의 사용량을 `UsageRecord`로 바꿈
- `crates/core/src/policy/config.rs`(새 파일): 설정 기반 `SchedulerPolicy`·`TrustedLookup` 구현 `ConfigPolicy`, 기본 예산 Profile(OD-31)
- `crates/core/src/integration/phase1.rs`(새 파일): Phase 1 조립 `Phase1Core`, Adapter 구성 `phase1_adapters`
- `crates/core/tests/host_executor.rs`(시험 9개), `crates/core/tests/fixtures/host/phase1.rs`(공용 Fake Adapter·조립 하네스)

## 2. 구현한 기능

### 2.1 실행 시작 (`HostExecutor::start`)

1. Task의 Provider로 Adapter를 찾습니다. 없으면 거부합니다.
2. 현재 설정 Digest를 Snapshot의 `resolved_config` Digest와 비교합니다. 다르면 실행하지 않습니다(REQ1-005).
3. 실행 폴더는 Snapshot의 `environment.cwd`입니다. Workspace가 없는 읽기 전용 Run은 `scratch_dir/<Task ID>`를 씁니다. Task마다 한 폴더라 같은 Task의 Resume이 같은 폴더를 봅니다(Claude는 실행 폴더별로 Session을 찾음).
4. Prompt는 Task 목표·제약·출력 계약 설명과 `render_prompt`(지침·자료) 결과를 이어 붙입니다.
5. `LaunchBoard`에 실행 계획을 두고 `adapter.start_run`을 부릅니다. Provider별 Launcher가 계획을 읽어 CLI 인자를 만듭니다. 마스터·읽기 전용 Run은 쓰기 도구를 막거나 읽기 모드로 둡니다(OD-30).
6. Adapter 오류는 시작 거부(`Rejected`)로 바뀝니다. `ProcessEvidence`는 아직 없으므로 `None`입니다.

### 2.2 감시 (`monitor`)

- 이벤트를 64개씩 모아 순번·Schema Version·이벤트 크기(`MAX_EVENT_BYTES`)·누적 한도(16 MiB, 50,000개)를 검사하고 저장합니다. 사용량 이벤트는 `StateWrite::Usage`로 함께 남깁니다.
- 검사 실패는 취소·정리 뒤 `Interrupted`로, 한도 초과는 `Failed`(`ResourceLimit`)로 보고합니다.

### 2.3 결과 수집 (`collect_outputs`)

- 쓰기 Run이 Git Worktree면 Freeze하고 Diff를 만듭니다.
- 출력 계약의 파일을 `WorkspaceFile` 출력으로, 답변 글을 Text 출력 하나로 등록합니다(`register_reported_outputs`).
- `check_output_contract`로 필수 출력을 확인합니다(`workspace-diff`·`context-capsule` 제외). 미충족은 `Failed`(`Provider`, "output contract not met")입니다.
- 성공한 Run의 출력 참조를 TaskResult에 더합니다. 그다음 `scheduler.on_run_finished`를 부르고 `RunReport`를 알립니다.

### 2.4 그 밖

- `cancel`은 Adapter로 보내고, 모르는 Run은 `UnknownRun`입니다. `probe`는 `None`입니다(프로세스 증거 미구현).
- `shutdown(timeout)`은 진행 중 Run을 취소하고 기다립니다. `abandon()`은 보고 없이 끊습니다(재시작 시험용).
- `ConfigPolicy`: 설정의 `permissions` 상한(Provider·Host·Workspace 방식·쓰기 가능 Workspace ID, 기본 `ws-<Task>`), `providers.<id>.models`의 모델, 예산 Profile 존재를 검사합니다. Resume은 같은 Task, Fork·Capsule은 같은 Plan만 허용합니다.
- `Phase1Core::open`이 저장소·Artifact·Workspace·설정·문맥·정책·HOST·Scheduler를 연결하고, `recover()`가 재시작 복구를 합니다.

## 3. Stub·미지원·미검증

- `ProcessEvidence`가 없어 재시작 뒤 실행 중이던 Run은 모두 `NeedsReconciliation`입니다. 살아 있는 프로세스 재연결은 하지 않습니다.
- 권한 Profile ID(`permissionProfileId`)는 이름만 전달합니다. 실제 범위는 설정의 `permissions` 상한과 Workspace `readOnly`로 정합니다. Profile 내용 해석은 H2입니다.
- 실행 중 승인 요청은 Adapter 기본(거부)입니다. 승인 라우팅은 H2(MASTER·EXT)입니다.
- Daemon(`main.rs`)과 Local API 연결은 아직 없습니다. 시험은 `Phase1Core`를 직접 씁니다.
- Codex·Antigravity로 실행한 H1은 하지 않았습니다(Launcher 단위 시험과 각 Adapter 실환경 시험만 있음). H2에서 확인합니다.

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --test host_executor` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 실패 0개 | 9개 통과 | 0 | 통합, Fake Adapter·실제 Git·저장소 |
| `cargo test --workspace` (`f7a7d81`) | 2026-12-27 | 동일 | 회귀 실패 없음 | 411개 통과, 실패 0개, 무시 60개 | 0 | 워크스페이스 회귀 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 2026-12-27 | 동일 | 경고 없음 | 통과 | 0 | 정적 검사 |
| 위 두 시험(`--offline`, `f7a7d81`) | 2026-12-27 | Linux x64 / psyki-nas (`~/tw-ph1-host`) | 실패·경고 없음 | 411개 통과, 실패 0개, 무시 62개. clippy 통과 | 0 | 통합·회귀 |
| H1 실환경 | 2026-12-27 | Windows·Linux | [H1 기록](../PH1-INTEGRATION/H1_VERTICAL.md) | 통과 | 0 | 실환경(Claude) |

| 시험 | 확인 |
|---|---|
| `worker_run_records_events_usage_and_outputs` | 이벤트 저장, 사용량 기록, 파일·답변 출력 등록, TaskResult 참조, 보고 알림 |
| `read_only_none_runs_use_a_scratch_folder` | Workspace 없는 Run의 Task별 임시 폴더 |
| `git_worktree_runs_are_frozen_and_diffed` | Freeze 뒤 HEAD가 기준과 다르고 Diff Artifact 생성 |
| `missing_required_outputs_fail_the_run` | 필수 출력 누락은 `Failed` |
| `invalid_event_sequences_are_interrupted` | 순번 오류는 취소 뒤 `Interrupted` |
| `configuration_drift_after_the_snapshot_blocks_the_start` | Snapshot 뒤 설정이 바뀌면 시작 거부 |
| `policy_rejects_runs_outside_the_configured_ceiling` | 상한 밖 Provider·모델·Workspace 거부 |
| `cancel_reaches_the_provider_and_unknown_runs_are_reported` | 취소 전달, 모르는 Run 오류 |
| `restart_keeps_results_and_holds_unfinished_runs` | 확정 결과 유지, 미완 Run은 `NeedsReconciliation`과 잠금 유지 |

## 5. 변경 요청

REQ1-006: 저장된 Session 기록의 Core Session ID를 `executor.start` 직전에 Native Session ID로 바꿔 넘깁니다(H1에서 Claude `--resume`이 Core ID를 받아 실패한 것을 고침). 마스터 제어 Turn을 위한 `Scheduler::prepare_control_turn`을 더했습니다. 내용은 [PH1-MASTER](../PH1-MASTER/README.md)에 있습니다.
