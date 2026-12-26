# PH1-CODEX 검증 기록

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-CODEX |
| 담당 | Codex, 세션 `01a2b340-1896-7a01-ad74-ed78a2044eba` |
| Branch / Worktree | `ph1/codex` / `D:\worktree\TelosWeaver\ph1-codex` |
| 기준 Commit | `master` `0230d85` |
| 결과 Commit | `47cc5a8`(Codex 작업, 통합 담당 커밋, OD-14)와 이 문서의 실환경 결과·증거 추가 Commit |
| 계약 기준 | [배정표](../../WORK_ALLOCATION.md) §1 `33e8292`, REQ1-003 |
| 검증 범위 | 2026-12-27 통합 담당이 실환경 시험 15개를 Windows x64 `windows-local`과 Linux x64 `psyki-nas`에서 실행했습니다. 후속 수정 뒤 두 Host 모두 14개 통과, `env_permission_request_is_denied` 1개 실패(권한 확장 요청이 생기지 않아 미검증)입니다. §4.1·§4.3 |

## 1. 수정 파일

| 경로 | 내용 |
|---|---|
| `crates/adapters/src/codex.rs` | 증거 추가·사전 점검, Capsule 검사, Thread별 Task MCP 설정 |
| `crates/adapters/src/codex/capabilities.rs` | Phase 0 실환경 증거와 `judge` 판정 |
| `crates/adapters/src/codex/preflight.rs` | 모델 호출 없는 CLI 점검을 추가했습니다. |
| `crates/adapters/src/codex/protocol.rs` | 파일 변경 대상·Digest 추출과 추가 Turn 감지 |
| `crates/adapters/src/codex/rpc.rs` | 비활성화한 사용자 MCP 서버의 필수 연결 설정도 해당 Thread에서 해제합니다. |
| `crates/adapters/src/codex/run.rs` | 승인 이벤트와 취소·종료 뒤 제어 차단 |
| `crates/adapters/src/codex/tests.rs` | 기존 시험과 Mock 런타임을 갱신했습니다. |
| `crates/adapters/src/codex/tests/phase1.rs` | Phase 1 Mock 시험 7개를 추가했습니다. |
| `crates/adapters/src/codex/tests/environment.rs` | Windows·Linux 제어 시험과 실환경 점검을 보완했습니다. |
| `crates/adapters/tests/fixtures/codex/task_mcp_server.cjs` | Node 표준 모듈로 만든 stdio MCP 시험 서버입니다. |
| `docs/phase-1/evidence/PH1-CODEX/README.md` | 이 검증 기록입니다. |

## 2. 구현한 기능

### 2.1 계약과 판정 P1·P2·P3

`provider`·`events`·`mcp`·`context`·`judgment`와 `mcp_contract.rs`·`judgment_contract.rs`·`policy_contract.rs`를 확인했습니다. 기존 `CodexLaunchResolver`와 공통 계약으로 구현했습니다. 계약·의존성 변경 요청은 없습니다.

- Spec §7.1, AGENT-03, FORK-01에 따라 `builtin_evidence`에 Phase 0의 통과 결과만 넣었습니다. CLI `codex-cli 0.164.0-alpha.11.1`, 확장 `openai.chatgpt` `26.1021.22027`이 기준입니다. [Windows 기본 시험](../../../phase-0/evidence/PH0-CODEX/README.md), [Linux 기본 시험](../../../phase-0/evidence/PH0-CODEX/LINUX.md), [Windows 목록](../../../phase-0/evidence/PH0-CODEX/VSCODE_LISTING.md), [Windows 제어와 Linux 목록 판정](../../../phase-0/evidence/PH0-CODEX/CAPABILITY.md)을 참조했습니다. 이번 작업에서 실환경 결과를 추가하지 않았습니다.
- `with_evidence`로 Core의 증거를 더할 수 있습니다. Provider·Host·플랫폼·키가 일치하고 통과한 증거만 사용합니다. `vscode_listing`은 설치 manifest의 확장 ID·플랫폼·버전도 확인합니다. `hidden`은 계속 `unsupported`입니다.
- `detect`와 `preflight`는 `--version` 출력 형식, `app-server --help`의 `--stdio` 정의, `app-server --stdio --help`의 옵션 수용과 종료를 검사합니다. 버전 확인 실패 시 탐지 때의 버전으로 대체하지 않습니다. `telos_schema::judge`는 같은 버전의 증거를 우선합니다. 같은 major.minor의 다른 버전은 사전 점검도 통과해야 합니다. 그 밖에는 `unverified`입니다.
- `native_resume`과 `native_fork`도 같은 기준을 씁니다. 특정 Turn 기준 Resume는 시작 전에 거부합니다. 세션 소유권 확인은 Core의 책임입니다.

### 2.2 Task MCP와 Capsule P4·P5·C1

- Spec §9.2, DELEG-01, SAFE-08에 따라 `taskMcp`가 있으면 `thread/start`·`thread/resume`·`thread/fork`의 `config`에 `mcp_servers.<서버 이름>`을 넣습니다. 서버의 `command`·`args`와 `enabled=true`·`required=true`를 지정하고 `TASK_MCP_CREDENTIAL_FILE_ENV`에 자격 파일의 절대 경로만 넣습니다. Adapter는 파일 존재를 확인하며 내용을 읽지 않습니다. 설정 파일을 만들지 않습니다.
- 기존 MCP 서버는 해당 Thread에서 끕니다. 같은 이름의 서버가 있으면 설정이 섞이지 않도록 Thread 생성 전에 거부합니다. `taskMcp`가 없으면 서버를 추가하지 않습니다. Run마다 전용 App Server를 종료하고 자식 회수 결과를 보고합니다. 자격 파일의 발급·폐기는 Core가 담당합니다.
- Spec §8.1, SESS-07에 따라 Capsule은 새 Thread를 만듭니다. `lacks_capsule_version()`이 참이거나 Version ID가 공백이면 프로세스 시작 전에 거부합니다. 이전 Thread·Turn ID는 사용하지 않습니다. `CodexLaunch.prompt`에 Core가 조립한 본문을 그대로 전달합니다.

### 2.3 승인과 진행 중 조정 P6·C2·C5

Spec §4.3·§11.2, REQ1-003에 따라 `approval_actions`와 `args_digest`를 사용합니다. 인자 JSON의 키 순서와 공백은 Digest에 영향을 주지 않습니다.

| 행위 | `target` | `argsDigest` 입력과 응답 제한 |
|---|---|---|
| `command_execution` | 명령 문자열, 없으면 네트워크 요청 Host | 원본 `params` 전체로 계산합니다. 네트워크 요청은 자동 거부합니다. |
| `file_change` | 요청 또는 같은 `itemId`의 `item/started`에서 얻은 경로입니다. 여러 경로는 JSON 배열 문자열로 표시합니다. | 원본 `changes` 배열로 계산합니다. 변경 목록이 없으면 `grantRoot` 또는 `itemId`와 원본 `params`를 쓰고 거부합니다. |
| `permissions` | 쓰기·읽기 요청의 첫 경로, 없으면 `cwd` 또는 `itemId` | 전체 범위가 담긴 원본 `params`로 계산합니다. 빈 권한으로 응답합니다. |

대상을 식별하지 못하면 `itemId`를 기록하고 거부합니다. 대화형 응답은 `Prompt` Run에서만 받습니다. Allow에는 기존 Resolver의 권한 확인이 필요합니다. 알 수 없는 서버 요청은 거부합니다. MCP 도구 호출 자체를 승인 요청으로 간주하지 않습니다.

Spec §7.3, AGENT-02·SESS-02에 따라 `turn/steer`에 현재 Thread ID와 `expectedTurnId`를 보냅니다. 응답 Turn ID가 다르면 입력 처리를 실패로 돌려줍니다. 취소·종료 뒤 새 입력과 승인 응답을 차단합니다. 같은 Thread의 추가 `turn/started`를 감지하면 추가 출력을 넣지 않고 Run을 실패 처리한 뒤 프로세스를 종료합니다.

## 3. Stub·미지원·미검증

- C2의 빈 대상·Digest Stub을 교체했습니다. Core의 승인 정책·영속 기록·재검사, 실제 Task MCP 여섯 도구, Capsule 조립·정책 허용과 Provider 간 인계는 이 시험에서 검증하지 않았습니다.
- 실환경 시험 서버에는 `telos_probe` 하나만 있습니다. 통합 담당이 Windows에서 모델의 도구 호출과 사용자 설정 전후 비교를 확인했습니다. 후속 작업에서는 설치된 CLI로 Schema를 생성하고 해당 시험 기록만 읽었습니다. 모델 호출과 새 Thread 생성은 하지 않았습니다.
- Linux에서 변경한 코드는 Windows 빌드로 검증할 수 없습니다. `psyki-nas`의 Clone과 시험은 통합 담당이 맡습니다. SSH 명령 결과만으로 Remote SSH 화면을 판정하지 않습니다.

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test --workspace --offline` | 2026-12-27 | Windows x64 / Psyki-HOME | 기본 시험 실패 0개 | 후속 수정 후 315개 통과, 54개 제외. Codex는 29개 통과, 실환경 15개 제외 | 0 | 단위·Contract·Mock·로컬 통합 |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | 2026-12-27 | 동일 | 경고 0개 | 통과 | 0 | 정적 검사 |
| `cargo fmt --all --check` | 2026-12-27 | 동일 | 포맷 차이 없음 | 통과 | 0 | 형식 검사 |
| `node crates/adapters/tests/fixtures/codex/task_mcp_server.cjs <log> OK` | 2026-12-27 | 동일 | 올바른 경로에서만 도구 호출 성공 | `initialize`·`tools/list` 응답, 정상 `tools/call`은 `OK`, 잘못된 경로는 `-32602`, 호출 로그 1건, 자격 본문 노출 없음 | 0 | 시험 서버 단독 실행 |
| §6.1의 `env_` 전체 시험 | 2026-12-27 | Windows x64 / windows-local | §6.2의 15개 조건 | 통합 담당 실행, 수정 전 12개 통과·3개 실패, 125.09초 | 실패 | 실환경 |
| `codex app-server generate-json-schema --experimental --out target\sandbox-temp\app-schema` | 2026-12-27 | Windows x64 / Psyki-HOME | 설치 버전의 요청·응답 확인 | `TurnSteerParams`·`TurnSteerResponse`와 구현 일치 | 0 | 로컬 CLI, 모델 호출 없음 |
| 후속 수정 뒤 Windows 재시험 2개 | 2026-12-27 | Windows x64 / windows-local | approval·steering 조건 | 2개 모두 통과 | 0 | 실환경 |
| §6.1의 Linux `env_` 전체 시험 | 2026-12-27 | Linux x64 / psyki-nas | §6.2의 15개 조건 | 13개 통과, 2개 실패. Task MCP 실패는 `node` 미설정 때문이며 재실행해 통과(§4.3). 최종 14개 통과·1개 실패 | 실패 | 실환경 |
| `cargo test --offline --workspace`, `cargo clippy ... -D warnings` | 2026-12-27 | Linux x64 / psyki-nas | 실패 0개, 경고 0개 | 모두 통과 | 0 | 단위·Contract·Mock |

- rustc·Cargo `1.100.0`, Node `24.22.1`을 사용했습니다. CLI·확장 버전은 §4.1에 기록했습니다. RN 버전은 측정하지 않았습니다.
- 최초 `cargo test --offline -p telos-adapters --lib codex`에서 기존 manifest 시험의 임시 폴더 생성이 Windows 오류 5로 실패했습니다. Sandbox 쓰기 범위에 맞춰 오프라인 검사 프로세스에만 아래 설정을 적용하고 다시 실행했습니다. 실환경 시험은 새 Shell에서 실행해 주십시오.
- 시험 서버 단독 검사는 임시 `<log>.credential` 파일을 만든 뒤 `TELOS_TASK_MCP_CREDENTIAL_FILE`에 해당 경로와 잘못된 경로를 각각 지정해 JSONL을 보냈습니다. Fixture는 §1에 있고 출력은 실행 콘솔에서 확인했습니다. 임시 시험 자료는 남기지 않았습니다.

```powershell
New-Item -ItemType Directory -Force -Path target\sandbox-temp | Out-Null
$env:TEMP = (Resolve-Path target\sandbox-temp).Path
$env:TMP = $env:TEMP
cargo test --workspace --offline
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo fmt --all --check
```

### 4.1 통합 담당의 Windows 실환경 결과

2026-12-27에 통합 담당이 `openai.chatgpt` `26.1218.51550`의 `codex-cli 0.180.0-alpha.5.1`과 `gpt-6-luna`, effort `low`로 실행했습니다. 원본 로그는 `D:\worktree\TelosWeaver\_logs\ph1-codex.live-windows.log`입니다. 아래 행 번호에서 시험별 Thread·Turn ID를 확인할 수 있습니다. 로그의 Thread Archive 18건 모두 성공했습니다.

| 시험 | 결과 | 로그 행 |
|---|---|---|
| `env_approval_allow_and_deny_control_the_write` | 실패했습니다. Deny 후 파일이 없었고 Allow는 시험 정책에서 거부됐습니다. | 6–20 |
| `env_cancel`, `env_capability_metadata_has_no_model_calls` | 취소와 사전 점검 3종이 통과했습니다. | 21–36 |
| `env_capsule_transfers_only_resolved_input`, `env_discovery` | 새 Thread의 `teal, NONE` 응답과 확장 CLI 탐지를 확인했습니다. | 37–48 |
| `env_file_change_request_is_denied`, `env_invalid_model`, `env_managed_smoke` | 파일 변경 요청 자동 거부, 잘못된 모델 오류, 기본 실행을 확인했습니다. | 49–71 |
| `env_permission_request_is_denied` | 실패했습니다. `UNAVAILABLE` 응답만 있어 권한 확장 승인 경로는 미검증입니다. | 72–81 |
| `env_resume_fork` | Resume의 ID 유지와 Fork의 별도 ID·부모 불변을 확인했습니다. | 82–94 |
| `env_steering_updates_the_same_turn` | 실패했습니다. 같은 Turn에 조정 입력이 기록됐지만 응답은 `ORIGINAL`이었습니다. | 95–107 |
| `env_task_mcp_only_in_bound_run_and_config_unchanged` | 주입 시 도구 호출, 미주입 시 `NO_TOOL`, 설정 불변을 확인했습니다. MCP 승인 요청은 0건이었습니다. | 108–122 |
| `env_tool_allowed`, `env_tool_denied`, `env_vscode_listing_fresh_resume_and_fork` | 임시 파일 허용·거부와 기본 DB 목록 시험이 통과했습니다. | 123–156 |

로그 27–35행의 `detect`는 8개 키를 모두 `unverified`로 보고했습니다. 사전 점검은 통과했지만 내장 증거의 `0.164`와 실행 버전의 `0.180`은 major.minor가 다릅니다. 이번 후속 수정에서는 내장 증거를 바꾸지 않았습니다.

### 4.2 실패 원인과 후속 수정

**명령 승인** — Allow 시험의 `item/commandExecution/requestApproval`은 Microsoft Store 설치본의 `WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe\pwsh.exe`를 가리켰습니다. 시험의 `known_commands`가 `Program Files` 경로만 허용해 `ToolDenied`가 발생했습니다. `environment.rs`에서 기존 단독 고정 명령을 유지하고, 실행 파일을 포함한 표기는 큰따옴표로 감싼 로컬 절대 경로의 파일 이름이 `pwsh.exe` 또는 `powershell.exe`일 때만 허용합니다. 뒤에는 `-Command 'Set-Content -LiteralPath approval.txt -Value C3_APPROVED'`만 허용하며 그 앞에 `-NoProfile`을 한 번 붙일 수 있습니다. Task·Workspace·cwd·네트워크 검사는 유지했습니다. Store 경로, 기존 경로, 상대 경로, 다른 실행 파일, 추가 인자와 변경 명령을 단위 시험으로 확인했습니다.

**진행 중 조정** — 설치 CLI의 `ClientRequest.json`, `v2/TurnSteerParams.json`, `v2/TurnSteerResponse.json`을 `RunEntry::send_input`과 대조했습니다. `turn/steer`의 필수 필드는 `threadId`·`expectedTurnId`·`input`이며 텍스트 입력에는 `type`과 `text`가 필요합니다. `expectedTurnId`는 현재 활성 Turn과 일치해야 합니다. Adapter는 응답의 필수 `turnId`가 원래 Turn ID와 같은지 검사합니다. 이 검사를 통과한 뒤 최종 응답 검사에서 실패했습니다.

Thread `01a2b34f-8ac5-7930-8b0a-511af8fed6e6`의 보관 기록 `.codex/archived_sessions/rollout-2026-12-27T02-04-24-01a2b34f-8ac5-7930-8b0a-511af8fed6e6.jsonl`에서 Turn `01a2b34f-8ae5-7470-b730-5d801d129ada`의 순서를 확인했습니다. 시각은 2026-12-27 한국 시간입니다.

| 시각 | 확인한 사건 |
|---|---|
| 02:04:29.315 | 대기 명령을 요청했습니다. |
| 02:04:30.325 | `C3_STEERED` 조정 문구가 사용자 메시지로 기록됐습니다. |
| 02:04:40.435 | 대기가 끝났습니다. |
| 02:04:41.215 | 모델이 `ORIGINAL`로 답했습니다. |

조정 입력은 대기 완료 약 10초 전에 같은 Turn에 기록됐습니다. 모델이 최초 답변 지시를 따른 사실은 확인되지만 그 이유는 기록만으로 확정할 수 없습니다. 요청 형식이나 전송 지연 문제를 뒷받침하는 근거가 없어 `send_input`을 유지했습니다. 시험은 최초 프롬프트에서 `ORIGINAL` 지시를 없애고 후속 입력에만 `RESULT_CODE=C3_STEERED`를 넣습니다. 대기를 15초로 늘리고 `command_execution` 시작 후 조정하며 같은 도구 호출의 성공도 확인합니다. 최종 답변 확인 전에 `thread/read`로 Turn 수와 ID를 검사하고 조정 문구가 조회되는지 출력합니다.

**권한 확장** — `item/permissions/requestApproval`이 관찰되지 않아 실제 거부 동작을 판정할 수 없습니다. 시험과 통과 기준은 유지했습니다.

### 4.3 후속 수정 뒤 실환경 결과와 증거 추가 (통합 담당)

**Windows 재시험** — 로그 `D:\worktree\TelosWeaver\_logs\ph1-codex.live-windows.2.log`. 같은 CLI·모델로 두 시험을 실행했습니다.

| 시험 | 결과 | Thread |
|---|---|---|
| `env_approval_allow_and_deny_control_the_write` | 통과. Deny 뒤 파일 없음, Allow 뒤 `C3_APPROVED` | `01a2b359-3287-…`(Deny), `01a2b359-54d4-…`(Allow), 모두 Archive |
| `env_steering_updates_the_same_turn` | 통과. 응답 `C3_STEERED`, `thread/read`에서 조정 입력 확인 | `01a2b359-7653-7803-b397-3819a243a7b3`, Archive |

**Linux** — `psyki-nas`의 Worktree `~/tw-ph1-codex`(Commit `47cc5a8`), 확장 `openai.chatgpt` `26.1218.51550-linux-x64`의 `codex-cli 0.180.0-alpha.5.1`, `gpt-6-luna`·`low`. 로그 `ph1-codex.live-linux.log`, `ph1-codex.live-linux.2.log`. Thread Archive 18건 모두 성공했습니다.

| 시험 | 결과 |
|---|---|
| `env_steering_updates_the_same_turn`, `env_approval_allow_and_deny_control_the_write` | 통과(SB-08 판정 대상) |
| `env_cancel`, `env_capability_metadata_has_no_model_calls`, `env_capsule_transfers_only_resolved_input`, `env_discovery`, `env_file_change_request_is_denied`, `env_invalid_model`, `env_managed_smoke`, `env_resume_fork`, `env_tool_allowed`, `env_tool_denied`, `env_vscode_listing_fresh_resume_and_fork` | 통과 |
| `env_task_mcp_only_in_bound_run_and_config_unchanged` | 첫 실행 실패: 로그인 Shell에 nvm이 올라오지 않아 `TELOS_CODEX_NODE`가 비었습니다. `. ~/.nvm/nvm.sh` 뒤 Node `v24.22.1`로 재실행해 통과, MCP 승인 요청 0건 |
| `env_permission_request_is_denied` | 실패. 응답 `UNAVAILABLE`, 권한 확장 요청 없음. Windows와 같이 미검증 |

Linux에서 Task MCP 시험을 실행할 때는 §6.1 명령 앞에 `export NVM_DIR="$HOME/.nvm"; . "$NVM_DIR/nvm.sh"`를 넣어 주십시오.

**증거 추가** — 위 결과로 `capabilities.rs`에 `phase1_evidence()`를 추가했습니다. 두 Host의 `codex-cli 0.180.0-alpha.5.1`·확장 `26.1218.51550`에서 `managed_run`·`event_stream`·`cancel`·`native_resume`·`native_fork`·`vscode_listing`(기본 DB 목록)·`send_input`·`answer_approval`(명령 승인)을 통과 증거로 넣었습니다. 추가 뒤 Windows `env_capability_metadata_has_no_model_calls`에서 8개 키가 모두 `supported`로 판정됐습니다. 권한 확장·파일 변경 Allow는 증거에 넣지 않았습니다.

## 5. 반례 결과

`codex::tests::phase1`에서 다음을 확인했습니다. 버전·플랫폼·실행 응답은 Mock입니다.

- `0.164.0-alpha.11.1`의 통과 증거와 `0.164.1`의 점검 통과를 결합하면 해당 키만 지원합니다. 옵션 정의 삭제, 옵션 거부, 잘못된 버전 출력, `0.165.0` 변경, 다른 Host·플랫폼·Provider, 실패 증거는 지원 근거가 되지 않습니다.
- Capsule Version 누락·공백은 프로세스 생성 0회였습니다. 유효한 Capsule은 이전 ID 없이 새 Thread에 Resolver 입력만 보냈습니다.
- 네 Session 모드에서 Task MCP를 지정한 Run과 지정하지 않은 다음 Run을 비교했습니다. 기존 서버 비활성화, 경로 전달 1회, 설정 쓰기 요청 없음, 이름 충돌·잘못된 이름·상대 경로 거부를 확인했습니다.
- 명령·파일·권한 요청에서 실제 대상과 공통 Digest가 일치했습니다. 자동 거부 시 권한이 부여되지 않았고 취소 직후에는 보류 중인 승인과 새 입력을 보내지 않았습니다.
- 다른 Turn ID 응답을 거부했습니다. 임의로 시작된 두 번째 Turn의 본문은 제외하고 `turn_finished` 하나와 실패 상태를 확인했습니다.

## 6. 통합 담당 인계 P7·C3·C4

### 6.1 실환경 재현 명령

실제 로그인된 확장 CLI와 Node를 사용해 주십시오. H0 D10에 따라 `gpt-6-luna`, effort `low`로 고정합니다. 시험은 저장소 밖 OS 임시 폴더를 만들고 자신이 생성한 Thread만 Archive합니다. 위임 세션은 보존합니다. 시험 후 출력된 Host·CLI·확장 버전·Thread ID·Turn ID·Archive 결과를 기록하고 시험용 폴더만 정리해 주십시오.

Windows PowerShell에서 아래 명령을 실행합니다. 후보가 여러 개이면 `env_discovery`가 고른 경로와 일치하는지 먼저 확인해 주십시오.

```powershell
Set-Location -LiteralPath 'D:\worktree\TelosWeaver\ph1-codex'
$env:TELOS_CODEX_HOST_ID = 'windows-local'
$env:TELOS_CODEX_MODEL = 'gpt-6-luna'
$env:TELOS_CODEX_NODE = (Get-Command node.exe).Source
$env:TELOS_CODEX_CLI = (Get-ChildItem "$HOME\.vscode\extensions\openai.chatgpt-*-win32-x64\bin\windows-x86_64\codex.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1).FullName
$env:TELOS_CODEX_VERSION = (& $env:TELOS_CODEX_CLI --version).Trim()
cargo test --offline -p telos-adapters --lib codex::tests::environment::env_discovery -- --ignored --exact --nocapture
cargo test --offline -p telos-adapters --lib codex::tests::environment::env_ -- --ignored --nocapture --test-threads=1
```

Windows 후속 재시험은 위 환경 변수 설정 후 아래 두 명령으로 실행해 주십시오. 수정 후 모델 시험은 아직 실행하지 않았습니다. 권한 확장은 CLI에서 실제 요청을 만들 수 있는 조건이 확인되면 `env_permission_request_is_denied`로 다시 확인해 주십시오.

```powershell
cargo test --offline -p telos-adapters --lib codex::tests::environment::env_approval_allow_and_deny_control_the_write -- --ignored --exact --nocapture
cargo test --offline -p telos-adapters --lib codex::tests::environment::env_steering_updates_the_same_turn -- --ignored --exact --nocapture
```

Linux는 OD-20·21에 따라 통합 담당이 `Psyki-NAS`에 공용 Clone을 다시 만들고 검토한 결과 Commit을 반영한 뒤 실행합니다. `ssh Psyki-NAS`로 로그인한 Bash에서 다음 명령을 사용합니다. 처음 두 제어 시험이 SB-08의 판정 대상입니다. 전체 시험 명령은 두 시험을 포함하므로 같은 버전에서 전체를 실행할 때는 개별 명령을 생략해도 됩니다.

```bash
cd "$HOME/TelosWeaver"
git rev-parse HEAD
export PATH="$HOME/.cargo/bin:$PATH"
export TELOS_CODEX_HOST_ID=psyki-nas
export TELOS_CODEX_MODEL=gpt-6-luna
export TELOS_CODEX_NODE="$(command -v node)"
export TELOS_CODEX_CLI="$(ls -1t "$HOME"/.vscode-server/extensions/openai.chatgpt-*-linux-x64/bin/linux-x86_64/codex | head -n 1)"
export TELOS_CODEX_VERSION="$("$TELOS_CODEX_CLI" --version)"
cargo test --offline -p telos-adapters --lib codex::tests::environment::env_discovery -- --ignored --exact --nocapture
cargo test --offline -p telos-adapters --lib codex::tests::environment::env_steering_updates_the_same_turn -- --ignored --exact --nocapture
cargo test --offline -p telos-adapters --lib codex::tests::environment::env_approval_allow_and_deny_control_the_write -- --ignored --exact --nocapture
cargo test --offline -p telos-adapters --lib codex::tests::environment::env_ -- --ignored --nocapture --test-threads=1
```

### 6.2 시험별 기대 결과

두 Host에서 전체 필터는 각각 15개가 대상입니다. 개별 `--exact` 실행은 1개가 실행됐는지 확인해 주십시오. 0개 실행은 통과로 세지 않습니다.

| 시험 | 통과 조건 |
|---|---|
| `env_discovery`, `env_capability_metadata_has_no_model_calls` | 선택된 확장 경로 일치, manifest·버전 확인, 사전 점검 3종 통과. 판정된 키별 상태를 기록합니다. |
| `env_managed_smoke`, `env_invalid_model`, `env_cancel` | 정상 응답, 잘못된 모델의 설정 오류, 취소된 Turn과 자식 회수가 각각 확인됩니다. |
| `env_resume_fork`, `env_vscode_listing_fresh_resume_and_fork` | Resume ID 유지, Fork의 새 ID·부모 불변, 기본 DB 목록 포함을 확인합니다. |
| `env_tool_allowed`, `env_tool_denied` | 임시 파일의 허용·거부 결과와 실제 파일 상태가 일치합니다. |
| `env_task_mcp_only_in_bound_run_and_config_unchanged` | 주입 시 `telos_probe` 1회, 응답 일치, 자식 회수, 미주입 시 서버 추가 기동 없이 `NO_TOOL`을 확인합니다. 사용자 홈의 `.codex/config.toml`과 별도 `CODEX_HOME` 설정의 존재 여부와 바이트가 시험 전·주입 후·정리 후 동일해야 합니다. `Codex RPC request method`와 `MCP approval count`를 함께 확인합니다. |
| `env_capsule_transfers_only_resolved_input` | 새 Thread가 `teal`과 `NONE`을 답하고 부모의 임의 단어가 나오지 않습니다. |
| `env_steering_updates_the_same_turn` | 전경 대기 중 조정 후 `C3_STEERED`, 완료 이벤트 1개, `thread/read`에서 원래 Turn 1개를 확인합니다. |
| `env_approval_allow_and_deny_control_the_write` | Deny·Allow 각각 명령 승인 1건, 대상·Digest, 임시 `approval.txt` 부재 또는 `C3_APPROVED` 내용을 확인합니다. 허용 대상은 시험 cwd의 고정 명령뿐입니다. |
| `env_file_change_request_is_denied`, `env_permission_request_is_denied` | 종류별 실제 승인 요청과 대상·Digest, 자동 거부 및 파일 부재를 확인합니다. CLI가 해당 요청을 만들지 않으면 시험이 실패하며 해당 승인 경로는 미검증으로 남깁니다. |

### 6.3 지원 백로그 반영 요청

| 항목 | 판정과 후속 조치 |
|---|---|
| SB-05 | 특정 Turn Resume는 미구현을 유지합니다. |
| SB-08 | 2026-12-27 `psyki-nas`에서 두 시험 통과(§4.3). 증거를 추가해 해소했습니다. |
| SB-09 | Windows에서 파일 변경 요청의 자동 거부를 확인했습니다. Allow는 미검증입니다. 권한 확장 요청은 없었고 시험 MCP 도구 호출은 승인 요청 없이 성공했습니다. 두 승인 경로는 미검증으로 유지합니다. |
| SB-10 | Codex에는 H0 공통 판정을 적용했습니다. 현재 백로그의 Antigravity 항목은 PH1-AGY에서 별도로 판정합니다. |
| SB-11 | Codex Adapter의 Version 누락 거부는 Mock에서, 새 Thread 입력과 이전 대화 분리는 Windows 실환경에서 확인했습니다. CONTEXT·MASTER 연동과 Provider 간 인계는 남아 있습니다. |
| SB-16 | Linux·Remote SSH 화면과 실시간 갱신은 미검증을 유지합니다. |

통합 담당이 [수용 대조표](../../H0_ACCEPTANCE_MAP.md)의 AGENT-02·03, SESS-02·07, FORK-01, DELEG-01에 이번 검증 범위와 추가 실환경 결과를 구분해 기록해 주십시오. 이 문서의 Mock 결과만으로 H1·H2·H3을 판정하지 않습니다.
