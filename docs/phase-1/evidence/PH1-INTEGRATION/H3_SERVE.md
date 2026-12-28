# 실제 `serve` 경로 확인 (SB-29~32)

- 작성: `claude-opus-5.6/session-c9336d2c`(PH1-INTEGRATION), 2026-12-28
- 대상: `ph1/serve` `ecdf63d`, `6a6f98e`(`8db5930` 기준)
- 배경: Phase 1 E2E는 Core를 시험 코드에서 조립했습니다. 실제 `telos-weaver serve`에서는 마스터가 만든 Task가 거부되고, Turn이 한 번으로 끝나 Plan이 진행되지 않았습니다.

## 1. 고친 것

| 문제 | 수정 |
|---|---|
| SB-29 Task 틀의 `planId`가 `template` | `PlanController`가 실제 Plan·프로젝트 ID를 넣음 |
| SB-30 권한이 없을 때 이유 없이 멈춤 | `plans.create`가 마스터·Worker 틀을 권한과 먼저 대조. 거부하면 Plan을 만들지 않고 `forbidden`과 `details`(`kind: permission`, `role`, `setting`, `value`)를 돌려줌. 확장은 정해진 항목만 확인해 안내 문장으로 표시(SAFE-04 유지) |
| SB-31 Worktree 쓰기 허용 | `git-worktree`는 `workspaceModes` 허용으로 충분(OD-46) |
| SB-32 자동 진행 없음 | 집행 결과와 Worker·검증 종료를 다음 Turn에 이음, 멈추는 조건과 Plan 종료(OD-47) |
| 실행·대기 기한을 Daemon이 확인하지 않음 | 자동 진행과 함께 5초마다 `enforce_deadlines` 호출 |
| 재작업 사유가 Worker에게 전달되지 않음 | 반려된 Run에 묶어 저장하고 다음 Run의 Context Snapshot(`rework`)과 입력에 넣음 |

## 2. 자동 시험

`crates/core/tests/phase1_api.rs`: Daemon과 같은 방식(`plan_settings`로 만든 틀, `start_auto_progress`)으로 구성하고 실제 Local API에 연결합니다. Provider는 가짜이며, 마스터는 프롬프트에 보이는 Task 틀을 그대로 복사합니다.

- `one_goal_runs_to_completion_in_a_git_project`: 잘못된 답 → 이유 전달 → 생성 → 실행 → 재작업(사유 전달) → 재실행 → 완료 → 질문 → "계획 완료" → `Completed`. 결과 Branch 확인, 원본 폴더 변경 없음, 메시지로 재개, 취소 시 `Cancelled`
- `plan_creation_names_the_missing_permission`: 마스터·Worker 권한이 각각 없을 때 Plan을 만들지 않고 항목을 알림
- `a_stuck_master_stops_and_asks_the_user`: 진전 없는 Turn 3회 뒤 질문, 답하면 재개
- `a_worker_over_its_time_limit_does_not_hold_the_plan`: 실행 시간 상한을 넘긴 Worker를 멈추고 다음 Turn으로 진행

| Host | 결과(`6a6f98e`) |
|---|---|
| Windows | Workspace 458개 통과, 실패 0, 무시 71. RN Fork 211개 통과. 확장 48개 통과. clippy·fmt 통과 |
| Linux(Psyki-NAS) | Workspace 458개 통과, 실패 0, 무시 73 |

## 3. 실제 Provider

확장의 연결 코드(`extension/dist/core`)로 빌드한 `telos-weaver`의 `serve`를 띄우고, 임시 Git 저장소에서 Plan을 만들었습니다. 마스터·Worker는 Claude `haiku`, 권한은 `providers`·`hostIds`·`workspaceModes = ["none", "git-worktree"]`만 줬습니다.

| Host | Core | 목표 | 결과 |
|---|---|---|---|
| Windows | `ecdf63d` 직전 | 파일 두 개를 Task 두 개로 | 41초에 두 Task `Completed`, "계획 완료"로 Plan `Completed`. 결과 Branch 두 개의 내용 확인 |
| Windows | `ecdf63d` | 한국어 목표(인사말 + 할 일 두 줄) | 31초에 할 일 내용을 묻는 질문. 답하지 않고 끝냄 |
| Windows | `6a6f98e` | 같은 한국어 목표, 할 일은 물어보도록 | 38초에 Task `Completed`와 질문. "계획 완료"로 Plan `Completed` |
| Windows | `6a6f98e` | 한국어 목표, 질문에 할 일 내용으로 답함 | 답을 반영한 새 Task가 60초에 `Completed`, Plan `Completed`. 결과 Branch의 내용 확인 |
| Linux(Psyki-NAS) | `6a6f98e` | 파일 두 개를 Task 두 개로 | 26초에 두 Task `Completed`, Plan `Completed`. 결과 Branch 확인 |
| Windows | `ecdf63d` 직전 | `[permissions]` 없음 | Plan을 만들지 않고 `permissions.providers`에 `"claude"`를 추가하라는 확장 문장 표시 |

시험 세션과 임시 폴더는 두 Host에서 지웠습니다.

## 4. 확인하지 않은 것

- Codex·Antigravity를 마스터나 Worker로 쓴 `serve` 실행. 조립한 Core의 E2E만 있습니다([H3_E2E.md](H3_E2E.md)).
- 실제 Provider의 `request_rework`. 실제 실행에서 마스터는 재작업 대신 새 Task를 만들었고, 사유 전달은 가짜 Provider로 확인했습니다.
- VS Code 화면([점검표](H3_SCREEN_CHECKLIST.md)), Remote SSH.
- 결과 Branch를 원본에 반영하는 경로는 없습니다(SB-33).
