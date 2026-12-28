# 지원 백로그 — 미지원·미구현·미검증 기능

> **관리:** PH0-INTEGRATION(이후 통합 담당). 각 담당은 자기 범위 항목의 변경을 제안하고, 통합 담당이 반영합니다.
> **시작:** 2026-10-26, [G3 대조표](phase-0/evidence/PH0-INTEGRATION/G3_ACCEPTANCE.md) §2·§2.1·§3에서 옮김
> **목적:** 지금 지원하지 않는 기능을 잊지 않고, 지원 조건이 생기면 다시 판정하기 위한 단일 목록입니다. Spec §2.1 원칙 7에 따라 여기 있는 기능은 지원하는 것처럼 표시하지 않습니다.

## 1. 상태 정의

| 상태 | 뜻 | 다시 판정하는 계기 |
|---|---|---|
| **미지원** | Provider CLI·플랫폼에 수단이 없어 Adapter가 거부 | CLI·확장 업데이트(`--help`·Protocol Schema 변화) |
| **설계상 미지원** | CLI 수단은 있지만 현재 공통 계약·설계와 맞지 않아 거부 | 계약(Spec·`telos-schema`) 변경 결정 |
| **미구현** | 수단이 확인됐지만 Adapter·Core에 구현하지 않음 | 해당 Phase의 구현 계획 |
| **미검증** | 구현 또는 수단은 있지만 해당 환경 실환경 시험이 없음(`unverified`) | 시험 실행 |

## 2. 운영 규칙

1. Capability를 `unsupported`·`unverified`로 판정하거나, 기능을 미구현으로 남기면 이 표에 행을 추가합니다. 근거 Commit·증거 문서를 함께 적습니다.
2. Provider CLI·확장 버전이 바뀌면(§7.5 탐지 결과의 버전 변화) "미지원" 행의 재확인 방법을 실행합니다.
3. 항목이 해소되면 행을 지우지 않고 §4로 옮겨 해소 Commit과 날짜를 남깁니다.
4. 상태를 바꾸는 근거는 실제 실행 결과입니다. 문서·추정만으로 "지원"으로 옮기지 않습니다.

## 3. 현재 항목

기준(2026-12-28): `master` `3daf2a6`, Spec v1.5.30, Claude Code Windows 2.1.325·Linux 2.1.358, Codex CLI 0.180.0-alpha.5.1, Antigravity `agy` 1.6.4. 행마다 적힌 버전이 다르면 그 버전에서 확인한 내용입니다.

### 3.1 Provider 기능

| ID | 대상 | 키·기능 | 상태 | 이유·근거 | 지원하려면 | 재확인 방법 |
|---|---|---|---|---|---|---|
| SB-01 | Antigravity | `native_fork` | 미지원 | Headless print 모드가 `/fork`를 거부하고 `--fork` 옵션이 없음(FORK-POC-01, [AGY](phase-0/evidence/PH0-AGY/README.md)) | CLI가 Headless Fork 수단을 제공 | `agy --help`의 Fork 옵션, `-p`에서 `/fork` 실행 |
| SB-02 | Antigravity | `answer_approval` | 미지원 | 권한 수단이 시작 전 `--mode`와 `--dangerously-skip-permissions`뿐, 실행 중 승인 응답 Protocol 없음 | CLI가 실행 중 승인 요청·응답 경로를 제공 | `agy --help`, stream-json 출력의 승인 요청 이벤트 |
| SB-03 | Codex | `vscode_listing` = `hidden` | 미지원 | App Server가 출처 지정과 무관하게 Thread를 `vscode`로 저장(REQ-021). 운영자 정책에서 거부 | App Server가 자동화 출처로 저장하는 수단을 제공 | `thread/start`의 출처 관련 필드와 저장된 `source` 확인 |
| SB-04 | Claude·Antigravity | 특정 Turn 기준 재개·분기(`source_turn_id`) | 미지원 | CLI에 수단 없음. 실행 전 `native_resume`·`native_fork`로 거부(Claude `ffdc70a`, Antigravity `423b2a3`). Claude 2.1.325 `--help`에서도 변화 없음(2026-11-17, [PH1-CLAUDE 증거](phase-1/evidence/PH1-CLAUDE/README.md)) | CLI가 메시지·Turn 기준 재개·분기 옵션을 제공 | `claude --help`·`agy --help` |
| SB-05 | Codex | 특정 Turn 기준 Resume(`source_turn_id` + `resume`) | 미구현 | Adapter가 "not implemented"로 거부. App Server 수단은 확인하지 않음. Fork는 `lastTurnId`로 지원 | App Server `thread/resume`의 Turn 지정 수단 확인 뒤 구현·시험 | 설치 CLI의 생성 Schema |
| SB-06 | Claude·Antigravity | `send_input`(진행 중 Turn 조정) | 설계상 미지원 | "Run당 Turn 1개"(Spec §7.3, REQ-006)와 맞지 않아 후속 입력은 Resume Run. Claude 2.1.325: 실행 중 메시지는 뒤에 도구 호출 경계가 남아 있을 때만 같은 Turn에 들어가고 아니면 새 Turn이 되어 보내는 쪽이 정할 수 없음(2026-11-17, [PH1-CLAUDE 증거](phase-1/evidence/PH1-CLAUDE/README.md)). Antigravity 1.6.4: stream-json의 stdin 한 줄마다 별도 Turn(`result` 2개)으로 실행됨(2026-12-27 Windows·Linux 실환경, [PH1-AGY 증거](phase-1/evidence/PH1-AGY/README.md)) | 같은 Turn에 반영하는 수단 확인, 또는 다중 Turn Run을 계약에 도입 | Claude `env_mid_turn_message_joins_the_turn_only_at_a_tool_boundary`, Antigravity `env_mid_turn_message_starts_a_new_turn_and_send_input_is_rejected` |
| SB-09 | Codex | 명령 실행 외 승인(`fileChange`·권한 확장·MCP) | 미검증 | C3는 명령 실행 승인만 시험. PH1-CODEX(2026-12-27, 0.180): `fileChange` 자동 거부는 Windows·Linux 통과, Allow 미시험. 권한 확장 요청은 두 Host에서 생기지 않음. 시험 MCP 도구는 승인 요청 없이 호출됨 | 권한 확장 요청을 만드는 조건 확인, `fileChange` Allow 시험 | `env_permission_request_is_denied`, `env_file_change_request_is_denied` |
| SB-23 | Antigravity·Core | 시작 전 권한 집행(`request-review` 기본값 변화) | 미구현 | 1.6.4의 기본 `request-review`는 `--settings` 거부 규칙이 없으면 `run_command`와 Workspace 안 `write_file`을 거부하지 않고 실행함(1.4.7과 다름, PROV-07·SAFE-01). 세션 한정 `--settings '{"permissions":{"deny":[...]}}'`를 주면 `ToolDenied`로 거부됨(2026-12-27 Windows·Linux 실환경, [PH1-AGY 증거](phase-1/evidence/PH1-AGY/README.md) §4.2·§8) | Core 정책(MASTER·HOST)이 Run의 도구 상한을 Antigravity `--settings` 거부 규칙으로 넘기고 Task MCP 허용 규칙과 병합 | `env_tool_denied`, 정책 연결 뒤 H2 시험 |

### 3.2 Core·플랫폼

| ID | 대상 | 기능 | 상태 | 이유·근거 | 지원하려면 |
|---|---|---|---|---|---|
| SB-12 | Core(Windows) | 정상 종료 신호 | 설계상 미지원 | 취소 시 stdin을 닫고 유예 뒤 Job 강제 종료, 결과를 `TerminatedOnRequest`·`Killed`·자식 회수로 구분. `CTRL_BREAK`는 Provider가 각자 숨은 콘솔을 받아 닿지 않고 `AttachConsole`은 Core 전체 상태를 바꿈(OD-41, [P1-5 증거](phase-1/evidence/PH1-INTEGRATION/P1_5_HOST_PROCESS.md)) | Provider 실행 방식(콘솔 공유)을 바꾸는 결정, 또는 Provider CLI가 별도 종료 요청 수단을 제공할 때 |
| SB-14 | Core(Linux) | Core와 감시 프로세스 동시 유실, 종료할 수 없는 프로세스, PID Namespace | 범위 밖 | REQ-023 한계(통합 증거 §9.9) | 필요 시 cgroup 등 별도 설계 |
| SB-15 | 전체 | macOS | 범위 밖 | Phase 0 대상 아님 | 대상 플랫폼 추가 결정 |
| SB-25 | Core | 검증 종류 `assertion`·`ai-review`·`visual`·`custom`, `schema`의 전체 JSON Schema 평가 | 미구현(P1) | Spec §11.1 P1 범위. `schema`는 JSON 해석·`expectedType`·`requiredKeys`만 검사([PH1-VALIDATION 증거](phase-1/evidence/PH1-VALIDATION/README.md) §3) | Phase 2 검증 확장 |
| SB-26 | Core(Windows) | 다중 호출 프록시 실행 파일(`rustup`의 `cargo.exe` 등)을 검증 명령으로 실행 | 미지원 | `runtime/windows.rs`가 실행 경로를 정규화해 `argv[0]`이 대상 파일 이름으로 바뀌어 프록시가 `rustup`으로 동작(PH1-VALIDATION 증거 §6) | 정규화 전 이름을 `argv[0]`에 유지 |
| SB-28 | Core | 비밀정보 마스킹의 형식 목록 밖 비밀, Local API 토큰, 실제 Provider 출력 확인 | 미검증 | SAFE-04는 Provider 이벤트·검증 로그에 대해 알려진 값과 흔한 형식으로 구현(OD-37, [증거](phase-1/evidence/PH1-INTEGRATION/SAFE04_MASKING.md)). 모양 기반이라 목록 밖 형식은 지나갈 수 있음 | 실환경 출력 확인, 형식 추가 |
| SB-34 | Core | 검증 실패 사유의 Worker 전달 | 미구현(P1) | 필수 검증이 실패하면 Task가 바로 `Ready`가 되고, 다음 Worker Run의 입력에는 실패 내용이 없음. 마스터의 `request_rework` 사유는 전달됨(v1.5.31) | Phase 2 VERIFY-05(실패 근거 기반 재작업) |
| SB-35 | Core(Windows) | Worker 실행은 정상 종료했는데 결과 정리에서 Run이 실패한 사례의 원인 | 원인 미확인(1회) | 2026-12-28 실제 `serve` 시험 11회 중 1회. `workspace-diff`가 등록되지 않아 고정(Commit) 또는 Diff 단계로 보이며, 자동 재시도는 성공함. 당시에는 실패 이유를 저장하지 않아 원인을 알 수 없고 다시 나타나지 않음. 지금은 `RunRecord.failureReason`에 남음([증거](phase-1/evidence/PH1-INTEGRATION/H3_SERVE.md) §5) | 다시 나타나면 기록된 이유로 원인 확인 |

### 3.3 확장·환경

| ID | 대상 | 기능 | 상태 | 이유·근거 | 지원하려면 |
|---|---|---|---|---|---|
| SB-16 | 세 Provider | DEC-08 Linux·Remote SSH 화면 확인, 실시간 화면 반영 | 미검증 | 자동 목록 판정만 있음(§7.6) | 사용자 VS Code 화면 확인 |
| SB-17 | Linux Antigravity | `vscode_listing` = `listed` | 미검증(운영 제한) | Remote SSH의 `agy`는 확장 디렉터리에 CLI 토큰이 없어 `hidden` 운영(Spec v1.5.5 §7.5) | 확장 디렉터리 토큰으로 로그인한 상태에서 시험 |
| SB-18 | 서버 확장 | 다중 버전 설치 중 활성 버전 선택 | 미검증(현재 환경) | 2026-10-25 두 벌 설치 때 통과, 지금은 한 벌 | 두 벌 설치 환경에서 `discovery_environment` 재실행 |
| SB-19 | RN Fork | 팀 가입·중계 사용 중 외부 통신 관찰, Linux 바이너리 문자열 검사 | 범위 밖 | RN-08 검증 한계(통합 증거 §9.7) | 필요 시 별도 관찰 |

## 4. 해소된 항목

| 이전 내용 | 해소 | 근거 |
|---|---|---|
| Codex `send_input`·승인 Allow 미검증(Windows) | 2026-10-26 `supported`(Windows) | C3 `9db02ff` |
| Codex Linux 기본 기능·목록 표시가 `unverified`로 보고됨 | 2026-10-26 `supported` | C3 `9db02ff` |
| Claude·Antigravity가 Turn 지정 재개를 무시하고 최신 지점에서 실행 | 2026-10-26 실행 전 거부(SB-04로 정리) | `ffdc70a`, `423b2a3` |
| Linux에서 Core 강제 종료 뒤 Provider 잔존 | 2026-10-26 감시 프로세스로 회수 | REQ-023 `33c2995` |
| Claude `answer_approval` 미구현(SB-07의 Adapter 부분) | 2026-11-17 Adapter 구현, Windows 2.1.325 실환경 통과(Allow·Deny·응답 전 취소) | `c9df89e`, [PH1-CLAUDE 증거](phase-1/evidence/PH1-CLAUDE/README.md) |
| Claude `native_resume`·`native_fork`가 Phase 1 조건 때문에 `unverified`(SB-10의 Claude 부분) | 2026-11-17 H0 판정 기준(`judge`·사전 점검)으로 판정, 증거가 있으면 `supported` | `c9df89e`, [PH1-CLAUDE 증거](phase-1/evidence/PH1-CLAUDE/README.md) |
| SB-08 Codex `send_input`·`answer_approval`(Linux) 미검증 | 2026-12-27 `psyki-nas` `codex-cli 0.180.0-alpha.5.1`에서 두 시험 통과, 내장 증거 추가 | [PH1-CODEX 증거](phase-1/evidence/PH1-CODEX/README.md) §4.3 |
| SB-10 Antigravity `native_resume`·`native_fork`가 Phase 0 기준으로 `unverified` | 2026-12-27 H0 판정 기준(`judge`·사전 점검) 적용, 1.6.4 Windows·Linux 실환경 통과와 내장 증거 추가. `native_fork`는 SB-01로 미지원 유지 | [PH1-AGY 증거](phase-1/evidence/PH1-AGY/README.md) §4.4 |
| SB-13 Linux Local API 다른 사용자 접근 거부·`XDG_RUNTIME_DIR` 없는 대체 경로 미검증 | 2026-12-27 `psyki-nas`에서 실제 Daemon으로 `/tmp/telos-weaver-<uid>`(0700)·Socket 0600 확인, 다른 uid(65534)의 Socket·토큰 접근 거부 | [P1-5 증거](phase-1/evidence/PH1-INTEGRATION/P1_5_HOST_PROCESS.md) |
| SB-07 실시간 승인의 Core 측(이월 P1-2) 미구현 | 2026-12-27 승인 기록·마스터 판단·사용자 경로·기한을 구현하고 실제 Claude로 E2E-14 통과(Windows·Linux). 기본값은 꺼짐(OD-36) | [H3 E2E](phase-1/evidence/PH1-INTEGRATION/H3_E2E.md), [SB-27 증거](phase-1/evidence/PH1-INTEGRATION/SB27_APPROVALS.md) |
| SB-11 Core의 `capsule` 세션 모드 미구현 | 2026-12-27 정책 허용·Capsule 조립·Launcher 연결. Antigravity Fork 미지원 때 Capsule 대체가 E2E-01에서 통과(Windows·Linux) | [H3 E2E](phase-1/evidence/PH1-INTEGRATION/H3_E2E.md), [PH1-CONTEXT 증거](phase-1/evidence/PH1-CONTEXT/README.md) |
| SB-20 Claude Linux `answer_approval` 미검증 | 2026-12-27 `psyki-nas` Claude 2.1.358에서 통과, 내장 증거 추가 | `edce791`, [PH1-CLAUDE 증거](phase-1/evidence/PH1-CLAUDE/README.md) §4.4 |
| SB-21 Claude Linux Task MCP 주입·Capsule·사전 점검 미검증 | 2026-12-27 `psyki-nas` 실환경 17개 통과 | [PH1-CLAUDE 증거](phase-1/evidence/PH1-CLAUDE/README.md) §4.4 |
| SB-22 Claude의 실제 Task MCP 서버 연결 미검증 | 2026-12-27 보고·위임 통과(Windows·Linux) | [H3 E2E](phase-1/evidence/PH1-INTEGRATION/H3_E2E.md) |
| SB-24 Antigravity의 실제 Task MCP 서버 연결 미검증 | 2026-12-27 보고 통과(Windows `957016f`), 보고·위임·동시 실행 거부 통과(Linux). 상충 자료 시험은 모델이 셸을 쓰려다 거부되어 실패(필수 아님) | [H3 E2E](phase-1/evidence/PH1-INTEGRATION/H3_E2E.md) |
| SB-27 Provider 승인 요청 경로를 가짜 Provider로만 확인 | 2026-12-27 실제 Claude로 사용자 거부, 마스터 자동 Turn과 허용 통과(Windows·Linux) | [H3 E2E](phase-1/evidence/PH1-INTEGRATION/H3_E2E.md) |
| SB-29 마스터가 만든 Worker Task가 `planId` 불일치로 모두 거부됨(`serve`) | 2026-12-28 Task 틀에 실제 Plan·프로젝트 ID를 넣음. 실제 `serve`(Windows·Linux, Claude `haiku`)에서 생성·실행·완료 확인 | [serve E2E](phase-1/evidence/PH1-INTEGRATION/H3_SERVE.md) |
| SB-30 권한 설정이 없을 때 이유 없이 멈춤 | 2026-12-28 `plans.create`가 마스터·Worker 권한을 먼저 검사해 `forbidden`과 고칠 설정 항목을 돌려주고, 확장이 안내 문장으로 보여 줌. 기본 권한은 두지 않음 | [serve E2E](phase-1/evidence/PH1-INTEGRATION/H3_SERVE.md) |
| SB-31 실행 중 정해지는 Worktree의 쓰기를 허용할 수 없음 | 2026-12-28 `git-worktree` 쓰기는 `workspaceModes` 허용으로 충분하게 함(OD-46, 사용자 결정) | [serve E2E](phase-1/evidence/PH1-INTEGRATION/H3_SERVE.md) |
| SB-32 마스터가 메시지 하나에 Turn 하나만 실행해 Plan이 스스로 진행되지 않음. 실행·대기 기한도 Daemon에서 적용되지 않음 | 2026-12-28 자동 진행과 기한 확인을 Daemon에 연결(OD-47) | [serve E2E](phase-1/evidence/PH1-INTEGRATION/H3_SERVE.md) |
| SB-33 Worktree 결과를 원본 Branch에 반영하는 경로가 없고, 다음 Task가 앞 Task의 변경을 보지 못함 | 2026-12-28 완료된 Task마다 `git-merge` 승인을 열고, 허용하면 로컬 원본 Branch에 Merge Commit을 만듦(OD-48). 실제 `serve`(Windows·Linux, Claude `haiku`)에서 뒤 Task가 앞 Task의 반영된 파일을 읽는 것까지 확인 | [serve E2E](phase-1/evidence/PH1-INTEGRATION/H3_SERVE.md) §5 |
