# SB-27 — Provider 승인 요청의 기록·기한·재확인·마스터 알림

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-HOST(H2), PH1-MASTER(H2), PH1-INTEGRATION |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) |
| Branch / Worktree | `ph1/sb27` / `D:\worktree\TelosWeaver\ph1-sb27` |
| 기준 Commit | `1170ef7` (`master`) |
| 계약 변경 | Wire 없음. Core 공개 API: `HostExecutor::answer_approval`에 결정 주체 인자 추가, `attach_approvals`·`subscribe_approvals`, `PendingProviderApproval.approval_id`·`expires_at`, `HostConfig.approval_timeout`, `Phase1Options.approval_timeout`, `Phase1Api::watch_provider_approvals`. 진행 결정 OD-35, Spec v1.5.21 §4.3 |

## 1. 수정 파일

- `crates/core/src/execution/host.rs`: 요청 기록(`track_request`), 기한 감시, 답의 `decide`·`consume`, 재확인 실패 때 철회와 거부 전달, Run 종료 때 남은 기록 철회, 새 요청 알림
- `crates/core/src/integration/phase1.rs`: 승인 서비스 연결, 기한 설정, `recover`에서 남은 Provider 승인 기록 철회
- `crates/core/src/integration/daemon.rs`: 승인 요청 감시 시작
- `crates/core/src/master/plan.rs`: `answer_action`의 결정 주체 `master`(현재 마스터 Run)
- `crates/core/src/api/phase1.rs`: 개입 목록에서 같은 요청을 한 번만 보임(승인 기록 ID·기한 포함), 승인 기록 ID로 답하기, `watch_provider_approvals`
- `crates/core/src/validation/mod.rs`: `time` 모듈을 Crate 안에 공개
- `crates/core/tests/phase1_h2.rs`(시험 4개 추가, 1개 보강), `tests/fixtures/host/phase1.rs`(기한 설정, 가짜 마스터 답의 `$REQUEST` 치환), `tests/phase1_h1.rs`·`tests/phase1_mcp_live.rs`(새 설정 필드)

## 2. 동작

1. 응답 가능한 `approval_required`가 오면 `kind: action` 승인 기록을 만듭니다. 행위·대상·인자 Digest·Plan·Task·Run·기한을 고정하고, 정책의 `masterApprovableActions`에 없는 행위는 `userOnly`입니다. 기록을 만들지 못하면 바로 거부를 보냅니다.
2. 답은 `decide`로 기록합니다. 마스터가 결정할 수 없는 기록에 마스터가 답하면 `Forbidden`이고 요청은 대기 목록에 남습니다.
3. 허용 답은 전달 직전 `consume`으로 기한·행위·현재 Policy Revision·마스터 권한 상한을 다시 확인합니다. 실패하면 기록을 철회하고 Provider에는 거부를 보내며, 답한 쪽에는 오류(`conflict`)를 돌려줍니다.
4. 대기 목록에서 먼저 꺼낸 쪽만 Provider에 답합니다. 기한 감시와 사용자·마스터 답이 겹쳐도 한 번만 보냅니다.
5. 기한(기본 30분, OD-35)이 지나면 기록을 `expired`로 바꾸고 거부를 보낸 뒤 Journal `Control`에 `provider-approval-expired`를 남깁니다.
6. Run이 끝나면 남은 기록을 철회합니다. Core가 다시 시작하면 `recover`가 `pending`·`granted`로 남은 Provider 승인 기록(`kind: action`, Run 있음)을 철회합니다.
7. Daemon은 새 요청이 마스터가 결정할 수 있는 행위면 그 Plan의 마스터 Turn을 시작해 요청 ID·행위·대상·기한을 알립니다.

## 3. Stub·미지원·미검증

- 모든 시험은 가짜 Provider로 했습니다. 실제 Provider의 승인 요청은 기본 실행 설정(OD-30)에서 드물며 실환경 E2E에서 확인합니다(SB-27 상태 `미검증`).
- 기한 감시는 프로세스 안의 타이머입니다. Core가 멈춘 동안 지난 기한은 재시작 때의 철회로 처리합니다.
- 마스터 Turn 자동 시작은 Daemon(`Phase1Daemon`)에서만 켭니다. 시험의 `Phase1Api`는 직접 `watch_provider_approvals`를 불러야 합니다.

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --test phase1_h2` (5회 반복) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 실패 0개 | 매회 8개 통과 | 0 | 통합, 실제 저장소·승인·Scheduler, 가짜 Provider |
| `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all` | 2026-12-27 | 동일 | 회귀·경고 없음 | 436개 통과, 실패 0개, 무시 61개. clippy 통과 | 0 | 워크스페이스 회귀 |
| `cargo test --offline --workspace`, `host_linux -- --ignored`, `phase1_h2`(3회 반복), `cargo clippy --offline --workspace --all-targets -- -D warnings`, `cargo fmt --all --check` | 2026-12-27 | Linux x64 / Psyki-NAS | 회귀·경고 없음 | 436개 통과, 실패 0개, 무시 63개. `host_linux` 1개 통과, `phase1_h2` 매회 8개 통과, clippy 통과, fmt 차이 없음 | 0 | 워크스페이스 회귀(`50e0c41`) |

| 시험 | 확인 |
|---|---|
| `provider_approval_requests_go_to_the_master_or_the_user` (보강) | 요청의 승인 기록(`action`, `userOnly`, Run·행위·대상), 목록에 한 번만 보임·승인 기록 ID·기한, 사용자 거부 뒤 기록 `denied`·주체 `user`, 마스터 허용 뒤 기록 `consumed`·주체 `master` |
| `provider_approval_expires_into_a_denial` | 기한 1초 뒤 Provider에 거부 전달, 기록 `expired`, Journal `provider-approval-expired`, 늦은 답 `not_found` |
| `provider_approval_is_rechecked_against_the_policy_before_delivery` | 요청 뒤 정책이 바뀌면 사용자 허용도 거부로 전달, 답한 쪽 `conflict`, 기록 `revoked`, 승인 기록 ID로 답하기 |
| `restart_revokes_provider_approval_records_left_pending` | 재시작 뒤 `recover`가 남은 Provider 승인 기록을 `revoked`로 바꿈 |
| `provider_approval_starts_a_master_turn_when_the_master_may_answer` | 마스터가 결정할 수 있는 요청이 오면 마스터 Turn이 저절로 시작, 마스터의 `answer_action` 허용이 전달, 기록 `consumed` |
