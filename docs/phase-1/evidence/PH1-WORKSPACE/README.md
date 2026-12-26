# PH1-WORKSPACE 검증 기록

> Spec §19.5.8 형식입니다. 실행하지 않은 시험을 통과로 적지 않습니다.

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-WORKSPACE |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04, 통합 담당이 직접) |
| Branch / Worktree | `ph1/workspace` / `D:\worktree\TelosWeaver\ph1-workspace` |
| 기준 Commit | `dd13ac4` (`ph1/artifact`. Diff를 Artifact로 저장하기 위해 ARTIFACT 위에서 시작) |
| 결과 Commit | 배정표의 PH1-WORKSPACE 행에 기록 |
| 계약 기준 | `33e8292` (H0 + REQ1-001~003). 계약 변경 없음 |

## 1. 수정 파일

- `crates/core/src/workspace/mod.rs`: 구현 등록과 공개 이름(`LocalWorkspaceManager`, `LocalWorkspaceConfig`, `SOURCE_LOCK`, `DIFF_OUTPUT_NAME`)
- `crates/core/src/workspace/local.rs`: `WorkspaceManager` 구현
- `crates/core/src/workspace/git.rs`: Git 실행과 출력 해석(단위 시험 3개)
- `crates/core/tests/workspace_modes.rs`, `workspace_git.rs`, `workspace_locks.rs`, `fixtures/workspace/mod.rs`
- 이 문서
- Spec 반영(§10 "Workspace 구현(PH1-WORKSPACE)")과 `crates/core/README.md`는 병합 때 `master`에서 함께 고칩니다.

`telos-schema`와 `WorkspaceManager` Trait은 바꾸지 않았습니다.

## 2. 구현한 기능

### 2.1 준비 `prepare(task, run_id)`

- 요청 Host가 이 Core의 Host가 아니면 거부합니다(`SourceChanged`). Workspace ID를 지정하지 않으면 `ws-<Task ID>`입니다.
- **모드**(WS-01)
  - `none`: 경로·잠금 없이 기록만 남깁니다.
  - `directory`: 쓰기 Task는 상태 디렉터리의 `workspaces/<ID>`를 받습니다. 읽기 Task는 프로젝트 폴더를 그대로 씁니다.
  - `git-worktree`: 원본 저장소의 기준(Base Commit, Branch, staged·unstaged·untracked 목록)을 기록합니다(GIT-03). 쓰기 Task는 상태 디렉터리의 `worktrees/<ID>`에 Branch `telos/<ID>`로 Worktree를 만듭니다(GIT-01, H0 D9). 읽기 Task는 원본 작업 트리를 씁니다.
  - `sandbox`·`remote`: P1이므로 거부합니다.
- **잠금**(WS-02, GIT-02): 쓰기는 Workspace Writer, 읽기는 Reader를 잡습니다. 원본을 직접 읽는 Task는 Named `workspace-source` Reader도 잡습니다. 잠금은 Run에 묶이며(`holder_run_id`) Scheduler가 Run 종료 때 풉니다.
- **다시 쓰기**: 정리되지 않은 기록이 있으면 같은 Task만 쓸 수 있습니다. 폴더가 있고 Worktree가 기록한 Branch에 있는지 확인합니다. `Retained`였으면 `Active`로 돌립니다. 정리(`Cleaned`)된 기록은 새로 만듭니다.
- 잠금을 먼저 잡고 파일을 만든 뒤 기록합니다. 중간에 실패하면 잡은 잠금을 풉니다.
- 경로는 실제 경로로 기록합니다. Windows의 `\\?\` 접두사는 뗍니다(§7.5).

### 2.2 고정 `freeze`와 Diff `diff`

- `freeze`는 주입 경로 `.agents/`(`INJECTED_WORKSPACE_PATHS`)를 뺀 변경을 Commit하고 HEAD를 돌려줍니다. 바뀐 것이 없으면 같은 HEAD입니다. Commit 작성자는 `TelosWeaver`이며 사용자 Hook과 서명 설정을 쓰지 않습니다(`--no-verify`, `core.hooksPath=`, `commit.gpgsign=false`).
- `diff`는 고정하지 않은 변경이 있으면 거부합니다(GIT-08). 기준 Commit과 HEAD 사이의 이름·상태(추가·수정·삭제·이름 변경)와 `--binary` Patch를 만들고, Patch를 `Diff` Artifact(출력 이름 `workspace-diff`, `source_revision` = 대상 Revision)로 저장합니다(GIT-04).

### 2.3 반영 `merge`

- 승인한 Revision이 Worktree HEAD의 전체 Hash와 같고 Worktree가 깨끗할 때만 반영합니다. 오래된 Revision, 줄인 Hash, 모르는 Revision, 승인 뒤 변경은 `MergeRejected`입니다(GIT-05·08).
- Named `workspace-source` Writer를 잡습니다. 원본을 읽는 Run이 있으면 `LockConflict`로 반영하지 않습니다.
- 대상 Branch가 원본 작업 트리에 꺼내져 있으면 추적 파일 변경이 없을 때만 `merge --no-ff`를 실행합니다. 변경이 있으면 `SourceChanged`, 충돌이면 `merge --abort` 뒤 `MergeRejected`입니다. 추적하지 않는 사용자 파일은 그대로 둡니다(GIT-03).
- 꺼내지 않은 Branch는 `merge-tree --write-tree`로 Tree를 만들고 `commit-tree`와 비교 후 교체(`update-ref <new> <old>`)로 반영합니다. 충돌이면 Ref를 바꾸지 않습니다.
- Merge Commit 본문에 `Telos-Workspace`, `Telos-Approval`, `Telos-Revision`을 남깁니다. push하지 않습니다(H0 D9).

### 2.4 정리 `release`

- Workspace 잠금이 남아 있거나 고정하지 않은 변경이 있으면 지우지 않고 `Retained`로 둡니다(§10).
- 쓰기 Worktree는 `worktree remove`와 `prune` 뒤, Branch가 기준 Branch에 반영됐거나 기준 Commit 그대로일 때만 지웁니다. 반영하지 않은 고정 Commit이 있으면 Branch를 남기고, 다음 `prepare`가 그 Branch를 다시 꺼냅니다.
- `directory`는 상태 디렉터리 아래 Core가 만든 폴더만 지웁니다. 읽기 Workspace는 원본을 지우지 않습니다.

### 2.5 일반 잠금 `acquire`·`release_lock`

- 저장소의 잠금(§14.3)을 그대로 씁니다. Writer는 모두와, Reader는 Writer와 겹치지 않습니다. 세대(`owner_epoch`)가 다른 해제는 거부합니다. 기한이 지난 잠금도 넘겨받지 않습니다(대조 전까지 보존).

## 3. Stub·미지원·미검증

- `sandbox`·`remote` 모드는 거부합니다(P1).
- 잠금 넘겨받기(소유자 생존 확인 뒤)는 구현하지 않았습니다. 기한이 지나도 잠금은 남고, Core 시작 대조(§14.3)가 처리합니다.
- 반영 때 승인 기록(`ApprovalDecision`)의 존재·대상 일치는 확인하지 않습니다. `approval_id`는 Commit 본문에만 남깁니다. 승인 확인은 VALIDATION·MASTER가 반영 요청 전에 합니다(GIT-05).
- 원본 작업 트리가 Branch 전환 중이거나 다른 Git 작업(rebase 등) 중인 경우는 시험하지 않았습니다.
- Remote SSH Host에서의 실행은 시험하지 않았습니다(H3).

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --test workspace_modes --test workspace_git --test workspace_locks` | 2026-12-27 | Windows 11 x64 / Psyki-HOME, Git 2.56 | 실패 0개 | 20개 통과(7·9·4) | 0 | 통합, 실제 Git·임시 폴더 |
| `cargo test --workspace` | 2026-12-27 | 동일 | 회귀 실패 없음 | 353개 통과, 실패 0개, 무시 50개 | 0 | 워크스페이스 회귀 |
| `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all` | 2026-12-27 | 동일 | 경고·차이 없음 | 통과 | 0 | 정적 검사 |
| 위 세 시험 | 2026-12-27 | Linux x64 / psyki-nas (Worktree `~/tw-ph1-workspace`, `10f4f47`), Git 2.53 | 실패 0개 | 20개 통과 | 0 | 통합, 실제 Git·임시 폴더 |
| `cargo test --offline --workspace`, `cargo clippy --offline --workspace --all-targets -- -D warnings` | 2026-12-27 | 동일 | 실패·경고 없음 | 355개 통과, 실패 0개, 무시 50개. clippy 통과 | 0 | 워크스페이스 회귀 |

시험별 확인 내용:

| 시험 | 확인 |
|---|---|
| `none_mode_has_no_root_and_no_lock` | 경로·잠금 없음, 기록 저장 |
| `directory_writer_owns_its_folder_exclusively` | 상태 디렉터리 전용 폴더, Writer 1개, 같은 Task 다음 Run과 다른 Task의 쓰기 거부, Run 종료 뒤 이어 쓰기 |
| `read_only_directory_uses_the_project_and_readers_share` | 원본 폴더 사용, Reader 공유 |
| `other_hosts_and_p1_modes_are_rejected` | 다른 Host·`sandbox`·`remote`·Git이 아닌 폴더의 `git-worktree` 거부, 잠금·기록 남지 않음 |
| `release_keeps_locked_workspaces_and_cleans_finished_ones`, `releasing_a_read_only_workspace_never_deletes_the_project` | 사용 중 `Retained`, 끝난 뒤 `Cleaned`와 폴더 삭제, 다시 정리는 무시, 정리 뒤 새 폴더, 원본 보존 |
| `records_and_locks_survive_restart` | 저장소를 다시 열어도 기록·잠금 유지, 앞 Run 잠금을 넘겨받지 않음 |
| `prepare_records_the_baseline_and_isolates_the_source` | staged·unstaged·untracked 기록, Worktree는 기준 Commit에서 시작, 원본의 Branch·파일 불변, 동시 Writer 차단 |
| `freeze_and_diff_cover_every_change_kind` | 고정 전 Diff 거부, `.agents/` 제외, 고정 반복 시 같은 Revision, 추가·수정·삭제·이름 변경 4건, Patch Artifact 읽기, Artifact 메타데이터 |
| `merge_requires_the_exact_approved_head` | 오래된·줄인·모르는 Revision, 승인 뒤 변경, 없는 Branch 거부, 원본 HEAD 불변, 반영 잠금 미잔존 |
| `merge_into_the_checked_out_branch` | 원본 추적 파일 변경 시 거부, 두 부모 Merge Commit, 본문 Trailer, 추적하지 않는 사용자 파일 보존 |
| `merge_into_other_branches_and_conflicts` | 꺼내지 않은 Branch 충돌 시 Ref 불변, 정상 반영의 두 번째 부모·내용, 원본 작업 트리 불변, 꺼낸 Branch 충돌 시 되돌림 |
| `merge_waits_for_source_readers` | 원본 Reader가 있으면 `LockConflict`, Reader 종료 뒤 반영 |
| `release_retains_or_cleans_by_state`, `release_of_an_untouched_worktree_removes_the_branch`, `reuse_checks_the_worktree_branch` | 잠금·미고정 변경 시 보존, 미반영 Branch 보존과 다시 꺼내기, 반영 뒤 Branch 삭제, 변경 없는 Worktree의 Branch 삭제, 다른 Branch로 바뀐 Worktree 재사용 거부 |
| `writer_excludes_everyone_and_readers_share`, `release_with_a_stale_epoch_is_rejected`, `an_expired_lock_is_not_taken_over`, `locks_survive_restart` | Named 잠금의 Writer·Reader 규칙, 세대 불일치 해제 거부, 기한 지난 잠금 보존, 재시작 뒤 유지 |

## 5. 변경 요청

없습니다. 계약·Trait을 바꾸지 않았습니다.

## 6. 통합 담당 인계

- Daemon 연결: `LocalWorkspaceManager::new(LocalWorkspaceConfig::new(host_id, project_root, state_dir), store, artifacts)`를 `Arc<dyn WorkspaceManager>`로 Scheduler에 넘깁니다.
- MASTER·VALIDATION: `diff` 결과의 `target_revision`을 검증·승인 대상으로 쓰고, 같은 값을 `SourceMergeRequest.approved_revision`으로 넘깁니다. 승인 기록 확인은 반영 요청 전에 합니다.
- `release`는 Run 종료 잠금 해제 뒤 호출해야 `Cleaned`가 됩니다. 잠금이 남아 있으면 `Retained`입니다.
