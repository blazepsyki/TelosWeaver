# H1 수직 경로 판정 기록

> 판정: 통합 담당(OD-26). 실행하지 않은 시험을 통과로 적지 않습니다.

| 항목 | 값 |
|---|---|
| 관문 | H1: 마스터 → Worker → Workspace → Artifact → 저장 → 재시작 (실제 Provider) |
| 시험 | `crates/core/tests/phase1_h1.rs` `h1_vertical_path_with_a_real_worker` (`--ignored`) |
| Commit | `f7a7d81` (`ph1/host`) |
| Provider | Claude Code 2.1.358 (VS Code 확장 내장 CLI), 모델 `haiku`, 마스터·Worker 모두 (OD-32) |
| 판정 | 통과 (Windows·Linux) |

## 1. 시험 경로

1. 임시 Git 저장소를 프로젝트로, `Phase1Core`를 실제 Claude Adapter로 엽니다.
2. 마스터 Turn 1(Fresh): 목표 "report.md에 woven 한 단어"를 주면 마스터가 `create_tasks`로 Worker Task(`git-worktree`, `ws-h1`, 출력 `report.md`)를 만듭니다.
3. 마스터 Turn 2(Resume): 마스터가 `request_run`으로 Worker 실행을 요청합니다.
4. Worker가 Worktree에 `report.md`를 씁니다. HOST가 Freeze·Diff 뒤 `workspace-diff`·`report` Artifact를 등록하고 Task가 `Executed`가 됩니다.
5. 재시작 A: 저장소를 닫고 다시 엽니다. 복구 대상이 없고 Plan 상태(Revision 2, Task 출력 2개, Run `Succeeded`)가 그대로입니다.
6. 재시작 B: 끝나지 않는 Run(`ws-h1-hold`, Core가 `Actor::User`로 시작)을 둔 채 실행기를 버리고 다시 엽니다. 그 Run은 `NeedsReconciliation`, 잠금 유지, 재실행 없음입니다.

## 2. 결과

| 확인 | Windows 11 x64 / Psyki-HOME | Linux x64 / psyki-nas |
|---|---|---|
| 마스터 Turn 1 → `TaskCreated` | 통과 | 통과 |
| 마스터 Turn 2(Resume) → `RunRequested` | 통과 | 통과 |
| Worker `Executed`·Run `Succeeded`, `report.md` = `woven` | 통과 | 통과 |
| Freeze 뒤 HEAD ≠ 기준, Diff·report Artifact | 통과 | 통과 |
| 사용량 기록 | 3건 | 3건 |
| 재시작 A: 복구 대상 없음, 상태 유지 | 통과 | 통과 |
| 재시작 B: `NeedsReconciliation`, 잠금 유지 | 통과 | 통과 |
| 소요 | 31.15초 | 45.81초 |
| 종료 상태 | 0 | 0 |

## 3. 고친 문제

- 마스터 Resume 실패: Run마다 임시 폴더를 바꿔 Claude가 Session을 찾지 못했습니다 → Task별 임시 폴더.
- Claude `--resume`에 Core Session ID가 넘어감 → Scheduler가 Native ID로 바꿔 전달(REQ1-006).

## 4. 범위 밖

- Codex·Antigravity로 마스터·Worker를 돌리는 H1, 검증·승인·UI·RN은 H2입니다.
- 재시작 뒤 살아 있는 프로세스 재연결(`ProcessEvidence`)은 하지 않습니다. 미완 Run은 사용자 조정 대상으로 남깁니다.

## 5. 정리

시험이 만든 Claude Session(Windows `836319f3-…`·`91f26ace-…`, Linux `7ab9413a-…`·`7bd845c1-…`)과 임시 상태 폴더는 병합 때 지웁니다.
