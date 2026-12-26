# PH1-MASTER 검증 기록

> Spec §19.5.8 형식입니다. 실행하지 않은 시험을 통과로 적지 않습니다.

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-MASTER (H1 범위) |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04, 통합 담당이 직접) |
| Branch / Worktree | `ph1/host` / `D:\worktree\TelosWeaver\ph1-host` (PH1-HOST와 같은 Branch) |
| 기준 Commit | `cabb9d6` |
| 결과 Commit | `f7a7d81` |
| 계약 변경 | REQ1-006 |

## 1. 수정 파일

- `crates/core/src/master/plan.rs`(새 파일), `crates/core/src/master/mod.rs`: `PlanController`
- `crates/core/src/scheduler/mod.rs`·`service.rs`: `prepare_control_turn`, Native Session ID 변환(REQ1-006)
- `crates/core/tests/master_plan.rs`(시험 3개), `crates/core/tests/scheduler_runs.rs`(Native ID 기대로 수정), `crates/core/tests/phase1_h1.rs`(실환경 H1, 기본 무시)

## 2. 구현한 기능

- **제어 Task**: 마스터는 Plan마다 `<plan>-master`(`role: master`) Task 하나로 실행합니다. 매 Turn은 그 Task의 새 Revision입니다. `prepare_control_turn(actor, task, objective)`은 `Actor::User`(Core)만 부를 수 있고 Ready·Executed·Failed에서만 Revision을 올려 목표를 바꾸고 Ready로 둡니다.
- **Turn** (`turn(message)`): Plan 상태·사용자 메시지·응답 형식을 담은 목표로 Turn을 준비합니다. 이전 마스터 Session이 있으면 Resume, 없으면 Fresh로 실행하고 보고를 기다립니다. 저장된 이벤트의 답변 글에서 결정 JSON을 읽습니다(코드 블록 감싸기 허용).
- **결정 집행** (`decide`): 범위 `master-decision`의 Idempotency Key와 인자 Digest로 같은 결정은 저장된 결과를 다시 돌려주고, 같은 Key에 다른 내용은 거부합니다. 결정은 현재 마스터 Run(최신 Revision의 마지막 Run)에서 나온 것만 받습니다. 지원 종류는 `create_tasks`(`Actor::Master`로 등록, Plan Revision 증가), `request_run`, `request_cancel`입니다. 결과는 Idempotency 기록과 Journal `DecisionApplied`로 남습니다.
- **복구**: `PlanController::open`이 저장소에서 Plan·마스터 Task를 다시 읽습니다. 마스터 상태는 메모리에 두지 않습니다.

## 3. Stub·미지원·미검증

- 결정 종류 중 `create_tasks`·`request_run`·`request_cancel`만 집행합니다. 검증 요청·재작업·질문·완료 선언 등 나머지는 H2입니다.
- 사용자 승인 대기(질문 결정)와 UI 연결은 H2(EXT)입니다.
- 마스터 Provider는 H1에서 Claude만 실환경으로 확인했습니다(OD-32).

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --test master_plan` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 실패 0개 | 3개 통과 | 0 | 통합, Fake 마스터 응답 |
| 전체 회귀·clippy | 2026-12-27 | Windows·Linux | [PH1-HOST](../PH1-HOST/README.md) §4 | 통과 | 0 | 회귀 |
| H1 실환경 | 2026-12-27 | Windows·Linux | [H1 기록](../PH1-INTEGRATION/H1_VERTICAL.md) | 통과 | 0 | 실환경(Claude) |

| 시험 | 확인 |
|---|---|
| `master_delegates_to_a_worker_and_survives_restart` | Task 생성, Resume Turn으로 실행 요청, Worker 결과, 재시작 뒤 같은 결정 재생(replayed)과 상태 유지 |
| `decisions_from_stale_runs_or_epochs_are_rejected` | 지난 Run·Revision의 결정 거부, 같은 Key 다른 내용 거부 |
| `only_the_core_prepares_master_turns` | 마스터·Worker는 제어 Turn을 준비할 수 없음, 실행 중에는 준비 불가 |

## 5. 변경 요청 REQ1-006

- `Scheduler::prepare_control_turn` 추가(Trait 변경).
- `request_run`이 `RunContext.session.source_session_id`를 저장된 Session 기록의 Native Session ID로 바꿔 `executor.start`에 넘깁니다. 저장 기록은 Core ID를 유지합니다.
