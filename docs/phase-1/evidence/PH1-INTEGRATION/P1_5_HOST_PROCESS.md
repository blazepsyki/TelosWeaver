# 이월 P1-5·P1-4(HOST): Windows 정상 종료와 Linux Local API 접근

> 2026-12-27 · `claude-opus-5.5/session-c9336d2c` · 기준 `dd383da`

## 1. SB-12 Windows 정상 종료 (P1-5)

판정: **지원 불가, 제한 유지**(OD-41). 코드 변경 없음.

| 확인 | 내용 |
| --- | --- |
| 현재 동작 | 취소·Timeout 때 stdin을 닫고(EOF) 유예 시간을 기다린 뒤 Job Object를 종료합니다(`runtime/native.rs` `terminate`, `runtime/windows.rs` `request_stop`·`kill_tree`). |
| 결과 구분 | 유예 안에 끝나면 `TerminatedOnRequest`, Job 종료면 `Killed`, 두 경우 모두 Job 회계로 자식 회수(`ChildrenReaped::All`)를 확인합니다. 회수를 확인하지 못하면 `TerminationUnconfirmed` 오류입니다. |
| 시험 | `runtime_native::windows_eof_exit_and_job_kill_report_actual_child_termination`(EOF 종료와 Job 종료, 손자 프로세스 종료를 원래 Handle로 확인), `host_execution::accepted_cancel_does_not_mask_unconfirmed_process_or_children`. 이번 회귀에서 Windows 통과. |
| 검토한 수단 | `GenerateConsoleCtrlEvent(CTRL_BREAK)`: 호출한 프로세스와 같은 콘솔을 쓰는 프로세스 그룹에만 보낼 수 있습니다. Provider는 `CREATE_NO_WINDOW`로 각자 숨은 콘솔을 받고, Core는 확장이 띄울 때 콘솔이 없을 수 있습니다. `AttachConsole`로 대상 콘솔에 붙는 방법은 프로세스 전체 상태를 바꿔 여러 Run을 동시에 감독하는 Core에서 경합합니다. 창 메시지(`WM_CLOSE`)는 창이 없는 CLI에 쓸 수 없습니다. |
| 남는 제한 | stdin EOF에 반응하지 않는 Provider는 유예 뒤 강제 종료됩니다. 결과에는 `Killed`로 남아 정상 종료로 보이지 않습니다. |

이 판단은 Windows API의 문서화된 동작에 근거한 설계 검토입니다. `CTRL_BREAK` 경로를 구현해 시험한 것은 아닙니다.

## 2. SB-13 Linux Local API 대체 경로·다른 사용자 거부 (P1-4)

판정: **확인**. `psyki-nas`(Ubuntu, uid 1000)에서 실제 `telos-weaver serve`(Phase 1 Daemon, 모델 호출 없음)로 실행했습니다. 스크립트 `_logs/nas-sb13.sh`, 로그 `_logs/ph1-sb13.linux.log`(저장소 밖 작업 폴더).

| 확인 | 결과 |
| --- | --- |
| `XDG_RUNTIME_DIR` 없음 | Socket이 `/tmp/telos-weaver-1000/<projectKey>.sock`에 생김. 디렉터리 0700·소유 1000, Socket 0600, 토큰 0600 |
| 소유 사용자 연결 | 같은 uid에서 토큰으로 `core.hello` 성공 |
| 다른 사용자(uid 65534) | 네트워크 없는 Container에서 같은 경로를 읽기 전용으로 붙여 시도. 디렉터리 열기·Socket `stat`·토큰 읽기 모두 `Permission denied` |
| 종료 | SIGTERM에 종료 코드 0, Socket 제거 |

다른 사용자는 Container의 uid 65534로 대신했습니다(NAS에 비밀번호 없는 `sudo`가 없음). 커널의 파일 권한 검사는 같으므로 접근 거부 판정에는 충분하다고 봅니다. 미리 다른 사용자가 만든 `/tmp/telos-weaver-<uid>` 디렉터리는 소유자 검사로 거부하는 코드 경로가 있습니다(`api/security.rs` `protect`). 이번에는 그 경우를 실행하지 않았습니다.

관찰: 상태 디렉터리의 상위 `telos-weaver/`는 다른 사용자도 목록을 볼 수 있었습니다(projectKey 이름만 보임, 토큰은 거부). projectKey는 프로젝트 경로의 Digest라 비밀은 아니지만, 사용자 홈의 기본 권한을 따릅니다.
