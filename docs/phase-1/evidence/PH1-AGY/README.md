# PH1-AGY 검증 기록

> Spec §19.5.8 형식입니다. 지시는 [H0 뒤 병렬 구현 착수 지시](../PH1-INTEGRATION/H0_KICKOFF.md) §1·§3.8(공통 P1~P7, Antigravity A1~A5)과 [Phase 1 진행 결정](../../OPERATING_DECISIONS.md)입니다.
> 실행한 시험만 통과로 적었고 Mock 통과·사전 실험·미실행 실환경 시험을 구분했습니다.

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-AGY (Antigravity `agy` Provider Adapter) |
| 담당 | Antigravity CLI (`gemini-4-neon-high` / 세션 `e5e50220-185b-44ed-b6bc-5a6478ea16a0`, OD-02·OD-13) |
| Branch / Worktree | `ph1/agy` / `D:\worktree\TelosWeaver\ph1-agy` |
| 기준 Commit | `0230d85` (`master`) |
| 결과 Commit | `86b1fda`(Antigravity 작업, 통합 담당 커밋, OD-14)와 이 문서의 실환경 결과·증거 추가 Commit |
| 계약 기준 | `33e8292` (H0 `bac970e` + REQ1-001~003, Spec v1.5.14) |
| 작성·검증일 | 2026-12-27, Windows 로컬(`windows-local`), Linux(`psyki-nas`, 통합 담당 실행) |
| 대상 CLI | `google.google-antigravity` 확장이 관리하는 `C:\Users\Psyki-HOME\.gemini\bin\agy.exe`, 버전 `1.6.4` |

## 0. 계약 확인 (P1)

`crates/schema/src/{provider.rs, mcp.rs, judgment.rs, policy.rs, context.rs, workspace.rs}`와 Contract 시험(`mcp_contract.rs`·`judgment_contract.rs`·`policy_contract.rs`)을 읽었습니다. REQ1-003(`33e8292`)이 이미 반영되어 있어 계약 타입이나 공통 파일(`crates/schema/**`, `crates/adapters/src/lib.rs`)을 바꾸지 않고 그대로 구현할 수 있었습니다.

| 계약 | 판단 | 비고 |
|---|---|---|
| `RunContext.taskMcp`, `TaskMcpBinding`, `TASK_MCP_CREDENTIAL_FILE_ENV` | 그대로 구현 | 자격 파일 경로를 `mcp_config.json`의 `env.TELOS_TASK_MCP_CREDENTIAL_FILE`로 넘깁니다 |
| `INJECTED_WORKSPACE_PATHS` (`.agents/`) | 그대로 구현 | Workspace 플러그인 주입 경로 `.agents/plugins/telos-task/`가 계약 경로와 일치합니다 |
| `judge`, `CapabilityEvidence`, `PreflightCheck`·`PreflightReport` | 그대로 구현 | 기능별 필요 점검(`Need`)만 모은 보고서를 `judge`에 넘겨 판정합니다 |
| `SessionRequest::lacks_capsule_version`, `CapsuleContent` | 그대로 구현 | Capsule 본문은 `AgyLaunch::prompt`로 전달하며 `capsuleVersionId` 누락을 실행 전에 거부합니다 |
| `ApprovalRequiredPayload.target`·`argsDigest`, `approval_actions` | 해당 없음 | Antigravity Headless print 모드는 실행 중 승인 요청 이벤트를 내지 않습니다 (SB-02 유지) |
| `AgentAdapter` Trait, `AgyConfig`·`AgyLaunch` | 그대로 구현 | `crates/core/src/integration/`의 구조체 리터럴 호환을 유지하기 위해 기존 필드를 바꾸지 않고 공개 Builder 메서드(`with_evidence`, `preflight`)를 추가했습니다 |

## 1. 수정 파일

기준 Commit `0230d85` 대비 수정·추가한 파일이며 모두 PH1-AGY 독점 경로입니다. `docs/phase-1/evidence/PH1-INTEGRATION/` 하위 파일(추적 중인 `__pycache__` 포함)은 변경하지 않았습니다.

| 경로 | 내용 |
|---|---|
| `crates/adapters/src/agy.rs` | `pub mod mcp`, `pub mod preflight` 공개, `with_evidence`·`preflight` 추가, `VERIFIED_CLI_VERSIONS` 제거 및 `telos_schema::judge` 판정 기준 적용(P2·A2), Task MCP 주입 연결 및 `--settings` 인자 전달(P4·A1), `SessionRequest::lacks_capsule_version` 실행 전 거부(P5), `--effort none` 수용, `SEND_INPUT` 사유 갱신(A3) |
| `crates/adapters/src/agy/preflight.rs` (새 파일) | 실환경 증거 표(`builtin_evidence`: Windows 1.4.7·1.5.3, Linux 1.4.7), 모델 호출 없는 사전 점검(`--version`·`--help`·플래그 이름 수용·빈 stdin 값 수용), 기능별 점검 보고서(`Need::Base`·`Resume`·`DataDir`) |
| `crates/adapters/src/agy/mcp.rs` (새 파일) | Workspace 플러그인 `.agents/plugins/telos-task/{plugin.json, mcp_config.json}` 준비·검사·정리(`Drop`), `TASK_MCP_CREDENTIAL_FILE_ENV` 전달, 기존 `.agents/` 사용자 파일 보존 및 기존 동명 플러그인 충돌 거부 |
| `crates/adapters/src/agy/protocol.rs` | `call_mcp_tool` 단계의 `parameters.{ServerName, ToolName}`을 `mcp(<server>/<tool>)` 도구 이름으로 정규화 (자격·인자 미노출), `state == "DONE"` 도구 단계에서 구조화 오류 필드 및 `run_command` 실행 실패 출력(`Command failed to run`, 0이 아닌 종료 코드)을 `Succeeded` 대신 `Failed`/`Denied`로 분류 |
| `crates/adapters/src/agy/run.rs` | `RunEntry`가 `Option<Injection>`을 보관해 `process_exited` 발행 전에 주입 폴더 정리, 첫 `turn_finished` 뒤 Provider가 스스로 이어가는 출력 차단(Spec §7.3) |
| `crates/adapters/tests/agy_adapter.rs` | Mock·Contract 시험 16 → 26개. `FakeCli`로 사전 점검 응답 재현, P2·P3·P4(A1)·P5·A2·§7.3 이어가기 차단·`DONE` 도구 실패 분류 시험 추가 |
| `crates/adapters/tests/agy_environment.rs` | 실환경 시험 8 → 13개. 동적 `--version` 조회, 가벼운 모델 기본값(`TELOS_AGY_MODEL`, 기본 `gemini-4-carbon-low`), A4 요약 원본·색인 정리(`cleanup_session`), P2/P3 사전 점검·P4/A1 Task MCP(전역 설정 불변 + 기존 `.agents/` 보존)·P5 Capsule·A3 진행 중 메시지/거부·A5 `/fork` 재확인 시험 추가, `env_tool_denied`를 1.6.4의 명시적 `--settings` 거부 규칙(`permissions.deny: ["command(*)"]`)으로 갱신 |
| `crates/adapters/tests/fixtures/agy/help-1.6.4.txt` (새 파일) | `agy` 1.6.4의 실제 `--help` 출력 |
| `crates/adapters/tests/fixtures/agy/task-mcp-call.jsonl` (새 파일) | `agy` 1.6.4에서 관찰한 `call_mcp_tool` Stream JSON 출력 (경로 정리) |
| `crates/adapters/tests/fixtures/agy/task_mcp_server.rs` (새 파일) | 시험용 stdio MCP 서버 (도구 `telos_probe` 하나, 표준 라이브러리만 사용) |
| `docs/phase-1/evidence/PH1-AGY/README.md` (새 파일) | 이 문서 |

## 2. 구현한 기능

### 2.1 Capability 판정 기준 적용 (P2, A2, SB-10, H0 D11·D14)

- 고정 버전 배열 `VERIFIED_CLI_VERSIONS`를 없애고 `telos_schema::judge(통과한 버전 목록, 현재 버전, 사전 점검)`로 판정합니다. 대상 키는 `managed_run`·`event_stream`·`cancel`·`native_resume`·`vscode_listing`입니다.
- 내장 실환경 증거(`preflight::builtin_evidence`)에는 실제로 실행해 통과한 기록만 넣었습니다. 이번 세션에서는 `agy_environment` 전체를 실행하지 못했으므로 `1.6.4` 증거는 아직 넣지 않았습니다(정직성 원칙).

| 플랫폼 | CLI | 확장 | 날짜 | 근거 | 키 |
|---|---|---|---|---|---|
| `win32-x64` | `1.4.7` | `1.9.0` | 2026-10-24·25 | Phase 0 `PH0-AGY` (`README.md`, `VSCODE_LISTING.md`) | `managed_run`, `event_stream`, `cancel`, `native_resume`, `vscode_listing` |
| `linux-x64` | `1.4.7` | `1.9.0` | 2026-10-25 | Phase 0 `PH0-AGY/LINUX.md` | `managed_run`, `event_stream`, `cancel`, `native_resume` (`vscode_listing`은 SB-17 미검증이라 제외) |
| `win32-x64` | `1.5.3` | 미기록 | 2026-11-07 | `H0_DECISIONS.md` A1 | `managed_run`, `event_stream`, `cancel`, `native_resume`, `vscode_listing` |

- Core가 기록한 추가 증거는 `AgyAdapter::with_evidence`로 더할 수 있습니다.
- `native_resume`은 Phase 0·H0 A1에서 실환경 통과 증거가 있으므로 H0 D11 기준에 따라 `judge` 결과대로 `supported`가 됩니다. 특정 Turn 기준 재개 미지원 제한은 `reason`에 적고 실행 전에 `UnsupportedCapability`(`native_resume`)로 거부합니다.
- `AgyConfig.data_dir_option_supported == false`로 명시된 경우(§7.5 규칙 5)에는 기존 계약을 유지해 다른 디렉터리로 대체하지 않고 `unsupported`를 보고합니다.
- `send_input`·`answer_approval`·`native_fork`는 CLI 수단이 없거나 계약과 맞지 않아 버전과 무관하게 `unsupported`입니다.

### 2.2 사전 점검 (P3, 모델 호출 없음)

`detect`가 모델을 호출하지 않는 점검으로 `PreflightReport`를 만들고, `AgyAdapter::preflight`로 보고서만 조회할 수도 있습니다.

| 단계 | 실행 | 점검 |
|---|---|---|
| 1 | `agy --version` | `VersionOutput`: `<major>.<minor>.<patch>...` 단일 토큰 형식 확인 |
| 2 | `agy --help` | `HelpContains` 9개: `agy --help`는 `stderr`로 출력되므로 `stderr`+`stdout`에서 옵션 정의 줄(`  -`)만 해석 (`--input-format`, `--output-format`, `--mode`, `--effort`, `--model`, `--add-dir`, `--disable-slash-commands`, `--settings`, `--conversation`) |
| 3 | `agy <사용 옵션 전부> --version` | `OptionAccepted` 이름 점검 10개: Go `flag` 파서는 `--version` 실행 전 정의되지 않은 옵션을 `flags provided but not defined: -<name>`으로 즉시 거부합니다. 비공개 옵션 `--app_data_dir=antigravity`도 이 단계에서 확인합니다 |
| 4 | `agy [--app_data_dir=...] <값 검증 옵션> --conversation 00000000-0000-4000-8000-000000000000` (`stdin` 없음) | `OptionAccepted` 값 점검: `--input-format stream-json`, `--output-format stream-json`, `--mode plan`, `--effort low`, `--settings '{"permissions":{"allow":["mcp(telos-task_telosweaver/*)"]}}'`의 값 수용 여부를 확인합니다. 1.6.4에서 없는 대화 ID로 `num_turns: 0`·사용량 0·대화 파일 미생성으로 0.77초 만에 종료됨을 확인했습니다 |

- 점검 항목은 `Need::Base`, `Need::Resume`, `Need::DataDir`로 분류합니다.
  - `--conversation`이 없어지면 `native_resume`만 `unverified`가 됩니다.
  - `--app_data_dir`가 없어지면 `ExtensionShared`(`Listed`)에서는 전체 5개 키가, `DefaultCli`(`Hidden`)에서는 `vscode_listing`만 `unverified`가 됩니다.
  - `--settings`, `--input-format`, `--output-format`, `--mode` 등이 거부되면 전체가 `unverified`가 됩니다.

### 2.3 Task MCP Run 단위 주입 (P4, A1, H0 D5, Spec §9.2)

- `RunContext.taskMcp`가 `Some`이면 `Injection::prepare`가 Run Workspace 안에 `.agents/plugins/telos-task/{plugin.json, mcp_config.json}`을 만들고, CLI 인자에 `--settings '{"permissions":{"allow":["mcp(telos-task_<server>/*)"]}}'`를 붙입니다. `None`이면 주입 파일과 `--settings` 없이 이전과 같게 실행합니다.
- 1.6.4 실환경 사전 실험(`exp2.py`, `exp3.py`)으로 다음 두 가지를 확인했습니다.
  1. Antigravity는 등록 MCP 서버 이름의 접두어를 `plugin.json`의 `name`이 아니라 **플러그인 폴더 이름**(`<폴더>_<서버>`)에서 만듭니다. 따라서 고정 폴더 이름 `telos-task`를 써서 도구 Schema 캐시(`~/.gemini/<app_data_dir>/mcp/telos-task_<server>/`)를 재사용합니다(Spec §9.2).
  2. 세션 한정 `--settings`에서 와일드카드 규칙 `mcp(telos-task_<server>/*)`가 수용되어 도구 호출(`call_mcp_tool`)이 성공합니다. 도구별 허용 범위는 Core의 `TaskMcpScope`가 자격으로 집행합니다.
- 자격 원문은 어떤 설정 파일·인자·로그에도 넣지 않으며, `mcp_config.json`의 `env.TELOS_TASK_MCP_CREDENTIAL_FILE`에 절대 경로만 적습니다(REQ1-003). Adapter는 자격 파일을 열지 않고 존재만 확인합니다.
- 사용자 전역 설정(`~/.gemini/**`)은 읽거나 쓰지 않습니다.
- 이미 `.agents/`나 `.agents/plugins/`가 있는 Workspace에서는 사용자 파일을 건드리지 않고 자기 플러그인 폴더(`telos-task`)만 만들고, Run 종료(`process_exited` 발행 직전)·시작 실패·인자 오류 시 자기 폴더만 지웁니다. `.agents/plugins`와 `.agents`는 이번 주입이 새로 만든 경우에 한해 비어 있을 때만(`remove_dir`) 지웁니다. 같은 이름의 `telos-task` 폴더가 이미 있으면 덮어쓰지 않고 `FailureKind::Configuration`으로 거부합니다.
- `protocol.rs`는 `call_mcp_tool` 단계의 `parameters.{ServerName, ToolName}`을 `mcp(<server>/<tool>)` 도구 이름으로 정규화해 이벤트에서 어떤 MCP 서버·도구가 호출되었는지 드러냅니다.

### 2.4 Capsule 입력 (P5, SB-11, REQ1-003)

- `SessionMode::Capsule`은 새 세션으로 시작하며 `sourceSessionId`가 함께 들어 있어도 `--conversation`을 붙이지 않습니다.
- Core가 조립한 Capsule 본문은 `AgyLaunch::prompt` 그대로 stdin Stream JSON 메시지로 전달합니다.
- `context.session.lacks_capsule_version()`이 참(`capsuleVersionId` 누락)이면 프로세스를 띄우기 전에 `FailureKind::Configuration`으로 거부합니다.

### 2.5 승인 요청 대상·Digest (P6)

- Antigravity Headless print 모드는 실행 중 승인 요청(`approval_required`)을 발행하지 않고 `answer_approval`도 지원하지 않으므로(SB-02, §2.8 재확인), P6의 이벤트 필드 구현 대상이 없습니다.

### 2.6 진행 중 조정 검토 (A3, 이월 P1-3, SB-06)

**판정: `send_input`은 계속 `UnsupportedCapability`(설계상 미지원)이고 후속 입력은 Resume Run(`--conversation <id>`)입니다.**

- **CLI 도움말 확인 (`agy` 1.6.4 `--help`):**
  `--input-format`: `stream-json reads one NDJSON message per line from stdin and runs a turn for each; it requires --output-format stream-json`
  공식 도움말 자체가 stdin 한 줄마다 별도 Turn을 실행한다고 명시하며, 진행 중인 Turn에 지시를 주입(steer)하는 옵션이나 제어 메시지가 없습니다.
- **1.6.4 실환경 실험 확인 (`exp2.py`, `exp3.py`):**
  - 도구 없는 응답 진행 중(`init` 직후) 두 번째 NDJSON `user` 메시지 전송: 첫 Turn 완료 후 두 번째 메시지가 별도 Turn으로 실행(`result` 2개, 첫 응답 `1..80`, 둘째 응답 `ZETA-9`).
  - 도구 호출 진행 중(`step_update` `tool` `ACTIVE` 직후) 두 번째 NDJSON `user` 메시지 전송: 첫 Turn이 두 번의 `read_file`과 `DONE` 응답으로 끝난 뒤, 두 번째 메시지가 별도 Turn으로 실행(`result` 2개, 둘째 응답 `ZETA-9`).
- 따라서 Spec §7.3(Run당 Turn 1개)과 맞지 않으며, `send_input`은 계속 `UnsupportedCapability`를 반환하고 후속 입력은 다음 Run의 `SessionMode::Resume`으로 직렬화합니다. 추가로 `run.rs`에 첫 `turn_finished` 뒤 이어지는 출력을 기록하지 않고 프로세스를 끝내는 방어를 넣었습니다(§7.3).

### 2.7 시험 세션 정리 (A4, H0 D15)

- `crates/adapters/tests/agy_environment.rs`의 `cleanup_session`을 보강해 대화 파일(`brain/<id>`, `conversations/<id>.{db,db-wal,db-shm,pb}`)을 지운 뒤, `jetbox_summaries_proto.pb`·`conversation_summaries.db`(`conversations_fts` 포함)·`cache/last_conversations.json`에서 해당 `session_id` 항목만 함께 제거하도록 구현했습니다(`python -B` 사용).
- `env_vscode_listing_summaries_and_workspace_filter`에 정리 후 `conversation_summaries.db` 잔존 0건 단언을 추가했습니다.

### 2.8 미지원 재확인 (A5, SB-01·02·04)

`agy` 1.6.4 `--help`(`fixtures/agy/help-1.6.4.txt`)와 `-p "/fork"` 실행으로 재확인했습니다.

| 항목 | 1.6.4 확인 결과 | 판정 |
|---|---|---|
| SB-01 (`native_fork`) | `--help`에 `--fork` 없음. `agy -p "/fork" --output-format stream-json`이 종료 코드 2와 `"/fork is not available in print mode (a one-shot run has no conversation worth forking)"` 오류로 거부 | 미지원 유지 |
| SB-02 (`answer_approval`) | `--help`에 권한 옵션은 `--mode (accept-edits, auto, plan)`과 `--dangerously-skip-permissions`, `--settings`뿐. 실행 중 승인 요청/응답 Protocol 없음 | 미지원 유지 |
| SB-04 (특정 Turn 기준 재개) | `--help`에 `--conversation` / `-r` / `--resume` / `--continue`만 있고 Turn·메시지 지정 옵션 없음 | 미지원 유지 |

### 2.9 `DONE` 도구 단계의 실패 분류 및 한계 (1.6.4 관찰, Spec §7.3)

Windows 실환경 1차 실행의 `env_tool_denied`(`9de9cc64-e6a5-4baf-af77-c93a21be650a`)에서 `agy` 1.6.4가 명령 실행에 실패했음에도 `step_update`를 `state: "DONE"`으로 내보내고 `tool_info.output`에 `"Command failed to run: ... Shell Injection Detected.\n\nNo output from the command."`를 담아 보내는 현상을 확인했습니다.

- **원본 필드 확인 결과 (`agy` 1.6.4 `stream-json`):** `state == "DONE"`인 `tool` 단계의 `tool_info`에는 `name`, `parameters`, `output`만 존재하며, 구조화된 `exit_code`·`is_error`·`error` 필드는 포함되지 않았습니다(`8fb5f410-...`, `a6517ea4-...`, `7c685af8-...`, `6b6f0ffe-...`에서 동일 확인).
- **분류 규칙 (`protocol.rs::done_tool_outcome`):**
  1. 구조화 오류 필드(`tool_info.error.message`, `step.error`, `is_error == true`, `exit_code != 0`)가 존재하면 이를 최우선으로 사용해 `Denied`(권한 거부 문구일 때) 또는 `Failed`로 분류합니다.
  2. 구조화 필드가 없는 `run_command`에 한해, `agy` 1.6.4에서 관측된 출력 첫 줄 머리말 `"Command failed to run"` 또는 `"Command exited with code <0이 아닌 정수>"`이면 `ToolOutcome::Failed`로 분류합니다. `"Command exited with code 0."`은 `Succeeded`이며, `read_file` 등 다른 도구 출력에는 이 문자열 규칙을 적용하지 않아 파일 본문 오분류를 막습니다.
- **한계:** `agy` 1.6.4가 `state == "DONE"` 도구 단계에 구조화된 종료 코드·실패 필드를 제공하지 않으므로, `run_command` 실패 판정은 현재 CLI 출력 머리말 문자열 형식에 의존합니다. 향후 `agy` 업데이트로 이 출력 문구가 바뀌고 구조화 필드도 추가되지 않으면 일부 실패가 다시 `Succeeded`로 분류될 수 있습니다.

## 3. Stub·미지원·미검증

| 항목 | 상태 | 사유·재확인 |
|---|---|---|
| `native_fork` (SB-01) | 미지원 | 1.6.4 `--help` 및 `-p "/fork"` 재확인 완료 (§2.8) |
| `answer_approval` (SB-02) | 미지원 | 1.6.4 `--help` 재확인 완료 (§2.8) |
| 특정 Turn 기준 재개 `sourceTurnId` (SB-04) | 미지원 | 1.6.4 `--help` 재확인 완료, 실행 전 거부 유지 |
| `send_input` (SB-06) | 설계상 미지원 | 1.6.4 `--help` 및 도구 유/무 실험 모두 별도 Turn(`result` 2개) 확인 (§2.6) |
| Windows `agy_environment` `env_tool_denied` 재실행 및 1.6.4 내장 증거 반영 | **재실행 대기 (1차 12/13 통과)** | 통합 담당이 실행한 Windows 1차에서 12개 통과, `env_tool_denied` 1건 실패(§4.2). 원인 규명·수정 완료 후 통합 담당 재실행 대기 중이며, 13/13 통과 뒤 `1.6.4`를 `builtin_evidence()`에 반영합니다 |
| `telos-core`의 Named Pipe·파일 DACL 시험 7개 | **Sandbox 제약으로 본 세션 미통과(통합 담당 확인 필요)** | Windows AppContainer Sandbox 안에서 `%TEMP%` 파일 ACE가 9개로 잡히고 Named Pipe 접속이 `os error 5`로 거부됩니다. `telos-adapters`·`telos-schema`·`telos-rn-client`는 100% 통과했으며, 통합 담당이 Sandbox 밖에서 `cargo test --workspace`를 확인해야 합니다 |
| Linux(`psyki-nas`) 전체(사전 점검·Task MCP·Capsule·A3·A4·A5·`env_tool_denied`) | **미검증(통합 담당 실행 대기)** | 지시에 따라 Linux 실행은 통합 담당이 `Psyki-NAS`에서 수행합니다 (§6) |
| 실제 `telos-weaver` Task MCP 서버 연결 | 미검증 | Core의 Task MCP 하위 명령이 아직 없어 시험용 stdio 서버(`fixtures/agy/task_mcp_server.rs`)만 준비했습니다 |

## 4. 시험

- 버전: `agy.exe` `1.6.4`, `rustc` `1.100.0 (0ef1bc386 2026-11-09)`, `cargo` `1.100.0 (3acc79c0c 2026-11-05)`
- 설정 범위: 사용자 전역 설정(`~/.gemini/**`) 변경 없음.
- 빌드 참고: 본 세션 환경에는 OD-13에 따라 `INCLUDE`·`LIB`가 설정되어 있었으나 `cl.exe` 경로가 `PATH`에 없어 `libsqlite3-sys` 빌드에 `C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC\14.51.36231\bin\Hostx64\x64`를 `PATH` 앞에 붙여 실행했습니다.

### 4.1 공통 검사와 Mock (2026-12-27, `windows-local`)

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo fmt --all --check` | 2026-12-27 | Windows / `windows-local` | 차이 없음 | 차이 없음 | 0 | 정적 검사 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 2026-12-27 | Windows / `windows-local` | 경고 없음 | 경고 없음 | 0 | 정적 검사 |
| `cargo test -p telos-adapters --lib agy` | 2026-12-27 | Windows / `windows-local` | 5개 통과 | 5개 통과, 0개 실패 | 0 | 단위 |
| `cargo test -p telos-adapters --test agy_adapter` | 2026-12-27 | Windows / `windows-local` | 26개 통과 | 26개 통과, 0개 실패 | 0 | Mock·Contract |
| `cargo test -p telos-adapters` | 2026-12-27 | Windows / `windows-local` | 전체 통과 | 127개 통과, 0개 실패, 41개 무시 | 0 | 단위·Mock·Contract |
| `cargo test -p telos-adapters --test agy_environment --no-run` | 2026-12-27 | Windows / `windows-local` | 빌드 성공 | 빌드 성공 (경고 없음) | 0 | 빌드 확인 |
| `cargo test --workspace --no-fail-fast` | 2026-12-27 | Windows / `windows-local` (Sandbox) | 전체 통과 | 309개 통과, 7개 실패(모두 `telos-core` Named Pipe/DACL Sandbox 제약), 55개 무시 (`telos-adapters` 126/126·`telos-schema` 73/73·`telos-rn-client` 6/6·`telos-core` 104/111, 후속 `agy_adapter` 1개 추가 전 기준) | 1 (Sandbox 제약) | Contract·Mock |

`telos-core` Sandbox 제약 실패 7개 상세 (모두 PH1-AGY 수정 범위 밖):
- `telos-core --lib`: `api::security::platform::tests::token_acl_contains_only_current_user` (AppContainer ACE 9개 vs 기대 1개)
- `telos-core --test host_api` (5개) 및 `telos-core --test phase0_rn` (`without_rn_in_the_policy_core_reports_it_not_configured_after_its_own_components`, 1개): Windows Named Pipe 접속 `os error 5` (액세스 거부)

Mock 시험이 고정하는 항목:

| 항목 | 시험 |
|---|---|
| P2·A2 | `detect_reports_only_verified_capabilities_and_host_mismatch`, `detect_accepts_same_minor_line_only_with_passing_preflight_and_uses_live_version`, `recorded_evidence_ignores_failed_or_other_platform_records` |
| P3 | `preflight_report_lists_every_check_without_calling_the_model`, `removed_option_makes_dependent_capabilities_unverified` (`--conversation`, `--app_data_dir` Listed/Hidden 분기, `--settings` 값 거부) |
| P4·A1 | `task_mcp_is_injected_into_workspace_plugin_and_cleaned_up`, `task_mcp_preserves_existing_agents_directory_and_user_files`, `task_mcp_invalid_bindings_and_spawn_failure_leave_no_files` |
| P5 | `capsule_starts_a_new_session_with_body_and_requires_capsule_version` |
| §7.3 | `continuation_after_result_is_not_recorded_and_stops_the_process`, `done_tool_step_with_command_failure_is_not_reported_as_succeeded` |

### 4.2 Windows 실환경 1차 실행 결과 (통합 담당 실행, 2026-12-27, `windows-local`)

- **실행 주체:** 통합 담당(Claude), 전체 로그 `D:\worktree\TelosWeaver\_logs\ph1-agy.live-windows.log`
- **환경:** Windows 로컬 (`windows-local`), `google.google-antigravity` 확장 `1.14.0`, `agy.exe` `1.6.4` (SHA-256 `a96005a611213c9136a0d54c3b842076c2ee93ee7fd40455e24bd84da1203018`), 모델 `gemini-4-carbon-low` (`--effort low`)
- **결과:** **12개 통과, 1개 실패 (`env_tool_denied`), 181.79초.** 생성된 모든 시험 대화는 `cleanup_session`(A4)으로 대화 파일과 요약 행이 즉시 정리되었습니다.

| # | 시험 함수 | 결과 | 확인 내용 | 대화 ID (자동 정리됨) |
|---|---|---|---|---|
| 1 | `env_cancel_terminates_process_tree` | 통과 | 취소→종료 `2.04s`, `TurnFinished(cancelled)`, `childrenReaped: true` | `f8b877b2-df58-4cdb-9984-acc036c47ef9` |
| 2 | `env_capsule_is_a_new_session_without_the_previous_conversation` | 통과 | 새 세션 ID, `teal` + `NO-CODEWORD` (`birch-63` 미포함), `capsuleVersionId` 누락 거부 | `a198df6d-92d4-4955-97c5-913b92638bcd`, `f93dabc4-a942-43c6-8709-57e17a100b16` |
| 3 | `env_completed_run_and_data_dir_comparison` | 통과 | `ExtensionShared`(`AGY_PONG`)·`DefaultCli`(`CLI_PONG`) 각 디렉터리 격리 확인 | `c5308558-6013-4868-a054-11e0ac5034ba`, `11a9d46d-6fac-4eaa-8a0d-5f2df700db41` |
| 4 | `env_discovery_and_data_dir_option` | 통과 | 확장 `1.14.0` (`metadata`), `agy.exe` `1.6.4`, `--app_data_dir=antigravity --version` 일치 | 없음 |
| 5 | `env_fork_is_still_rejected_in_print_mode` | 통과 | RC=2, `/fork is not available in print mode` (SB-01 유지) | 없음 |
| 6 | `env_invalid_model_fails` | 통과 | `Error(configuration)` → `TurnFinished(failed)` → `ProcessExited(1)` | 없음 |
| 7 | `env_mid_turn_message_starts_a_new_turn_and_send_input_is_rejected` | 통과 | `mid-turn-results=2`, `send_input` 거부 후 Run 정상 완료 (`pong`) | `a277ef1d-a97d-44b7-9a8b-8a812c726502`, `9a5b8f09-d14a-431d-9aa0-ca96c064b6e8` |
| 8 | `env_preflight_passes_and_capabilities_follow_the_evidence` | 통과 | 20개 점검 전부 통과 (`1.07s`), `brain-entries: 55 → 55` (대화 미생성), 1.6.4 미증거 → `Unverified`, 같은 major.minor 증거 추가 → 5개 키 `Supported` | 없음 |
| 9 | `env_resume_and_fork_rejection` | 통과 | 같은 ID로 `birch-42` 복원, `NativeFork` 거부 | `f141ae01-8fcb-42f5-b696-447552a2671d` |
| 10 | `env_task_mcp_tool_is_called_only_in_the_injected_run` | 통과 | `mcp(telos-task_telosweaver-ph1-probe/telos_probe)` 성공(`PROBE_OK_PH1_AGY`), `credential_env=set credential_readable=true`, 미주입 Run `NO-TOOL`, 사용자 전역 설정 4개 299바이트 불변, `.agents/user-note.txt` 보존 | `c54df986-8822-415e-900f-35e0b0f234fb`, `d7cb41a7-e2ba-43ad-b381-e7ddb9df1172` |
| 11 | `env_tool_denied` | **실패 (조치 후 재실행 대기)** | 아래 원인 분석 참조 | `9de9cc64-e6a5-4baf-af77-c93a21be650a` |
| 12 | `env_vscode_listing_summaries_and_workspace_filter` | 통과 | Listed·Resume `step_count` 2 → 5, Hidden 분리, 양쪽 모두 A4 정리 뒤 요약 DB 잔여 `false` | `27ee6838-768e-407f-97fc-2a9d9e4414f4`, `b612bcc2-ffc0-4c89-9ff5-8f265bd8f466` |
| 13 | `env_workspace_file_write` | 통과 | `accept-edits` + `--add-dir`에서 Workspace 안 `result-agy.txt` = `pong` 생성 | `917f850a-e520-41f8-9516-a4423cb33c40` |

**`env_tool_denied` 실패 원인과 조치:**
1. **원인 1 (프롬프트 + `protocol.rs` 분류):** 기존 프롬프트의 작은따옴표(`'whoami'`)가 Sandbox 셸 래퍼의 `Shell Injection Detected` 오류(`Command failed to run: ...`)를 유발했고, `agy` 1.6.4가 이를 `state: "DONE"`으로 보내 `protocol.rs`가 `Succeeded`로 잘못 분류했습니다 → `protocol.rs::done_tool_outcome`과 Mock 시험으로 수정했습니다(§2.9).
2. **원인 2 (`agy` 1.6.4의 `request-review` 동작 변화):** 후속 실험(`exp_denied.py`, `exp_denied2.py`)으로 확인한 결과, `agy` 1.6.4에서는 기본 `request-review`만으로는 따옴표 없는 `run_command("whoami")`(Sandbox·비Sandbox 모두)와 Workspace 안 `write_file`이 **거부되지 않고 실행**됩니다. 반면 세션 한정 `--settings '{"permissions":{"deny":["command(*)"]}}'`를 주면 `agy` 1.6.4가 `state: "ERROR"`, `"Permission denied for command(whoami). Matches user-configured deny rule."`로 정확히 거부합니다 → `env_tool_denied`가 이 세션 한정 거부 규칙을 전달하고 `ToolOutcome::Denied` 및 `Succeeded` 미발생을 검증하도록 고쳤으며, 기본 `request-review` 변화는 §8(PROV-07)과 §9에 기록했습니다.

### 4.3 사전 실험 (직접 `agy` 1.6.4 동작 확인, 2026-12-27, `windows-local`)

| 실험 | 기대/확인 사항 | 실제 결과 | 종류 | 대화 ID |
|---|---|---|---|---|
| `agy --version`, `agy --help`, 플래그 수용 점검 (`probe.py`, `probe2.py`, `probe3.py`) | 출력 스트림, 모르는 플래그 거부, 없는 대화 ID(`00000000-...`) 빈 stdin 종료 | `1.6.4`, `--help`는 stderr, 모르는 플래그는 `--version`에서도 `flags provided but not defined`, `00000000-...`은 0.77초·`num_turns: 0`·대화 파일 0건 | 실환경(모델 호출 없음) | 없음 (단, `bad_mode_empty_stdin`·`bad_settings_empty_stdin`은 대화 2건 생성: §7 참조) |
| `agy -p "/fork" --output-format stream-json` (`exp1.py`) | SB-01 유지 여부 | RC=2, `/fork is not available in print mode` | 실환경(모델 호출 없음) | 없음 |
| 모델 가용성 확인 (`exp1.py`) | 1.6.4 시험 모델 확인 | `gemini-3.8-flash-low` + `--effort low`는 오류(`--effort is not supported`), `gemini-4-carbon-low` + `--effort low`는 3.6초 정상 완료(`OK`) | 실환경(모델 1회) | `146bca4a-7218-4564-9caf-c475a1216c7f` |
| Task MCP 플러그인 주입 + 와일드카드 권한 (`exp2.py`) | `.agents/plugins/telos-task/{plugin.json, mcp_config.json}` + `--settings '{"permissions":{"allow":["mcp(telos-task_telosweaver/*)"]}}'` | `call_mcp_tool` 성공(`PROBE_OK_WILDCARD`), `TELOS_TASK_MCP_CREDENTIAL_FILE` 수신 및 파일 존재 확인 | 실환경(모델 1회) | `209a18b2-987f-4e99-9db5-96e0dd09d148` |
| 플러그인 폴더명 vs `plugin.json` `name` (`exp3.py`) | 등록 서버 이름 접두어 출처 확인 | 폴더 `dir-unique-123` + `name: "telos-fixed"` → `ServerName: "dir-unique-123_telosweaver"` (폴더명이 접두어임을 확인) | 실환경(모델 1회) | `f52be475-3b0a-49fc-ac65-d4fec50652b0` |
| 진행 중 2차 메시지 전송 3건 (`exp2.py`, `exp3.py`) | A3·SB-06 (도구 없음·도구 있음·`/plan`) | 세 경우 모두 `result` 2개(별도 Turn 실행) 확인 | 실환경(모델 3건) | `7c88d867-e269-463a-aa68-db4d50b7a85a`, `87b8a71f-d862-4c30-88d0-1ebd140ff147`, `c706302c-25f6-4625-8f3c-b833f0dc5f1a` |
| 1.6.4 기본 `request-review` 도구 실행 확인 4건 (`exp_denied.py`, `exp_denied2.py`) | `whoami`(따옴표 없음/있음, `BypassSandbox: true`)·`write_file`이 기본 `request-review`에서 거부되는지 | **4건 모두 거부되지 않고 실행 성공** (`state: "DONE"`, RC=0). 1.4.7과 달리 기본 `request-review`는 자동 거부하지 않음 | 실환경(모델 4건) | `8fb5f410-074b-463b-a061-27d6af6db0c9`, `a6517ea4-05b4-45db-a172-e2c31f9ef48e`, `7c685af8-37ac-41c3-9495-2e74497d66cb`, `6b6f0ffe-f760-4e62-b3ac-c3946b1f7b04` |
| `/permissions` 규칙 문법 확인 (`exp_perms.py`) | `agy` 1.6.4의 권한 규칙 이름 확인 | `command(...)`, `write_file(...)`, `read_file(...)`, `read_url(...)` 형식 확인 | 실환경(모델 호출 없음) | 없음 |
| `--settings '{"permissions":{"deny":["command(*)"]}}'` 도구 거부 확인 (`exp_denied2.py`) | 세션 한정 `permissions.deny`로 `run_command`가 차단되는지 | `state: "ERROR"`, `"permission check failed for command \"whoami\": Permission denied for command(whoami). Matches user-configured deny rule."` → `ToolOutcome::Denied` 확인 | 실환경(모델 1건) | `350433de-ad4c-470d-bfeb-7cdeee879166` |

## 5. 반례 결과

| 반례 | 결과 | 종류 |
|---|---|---|
| `--conversation`이 없어진 CLI (`1.5.4`) | `native_resume`만 `unverified`, 나머지 4개 키 `supported` | Mock |
| `--app_data_dir`가 없어진 CLI (`1.5.4`) | Listed에서는 5개 키 모두 `unverified`, Hidden에서는 `vscode_listing`만 `unverified` | Mock |
| `--settings` 값을 거부하는 CLI (`1.5.4`) | 모든 키 `unverified`, 사유에 `--settings not accepted` | Mock |
| 다른 major.minor (`2.0.0`, `9.9.9`) 또는 깨진 `--version` 출력 | `unverified`, 근거 수준 `contract-tested` | Mock |
| 실패 증거 또는 다른 플랫폼 증거 | 판정 근거에서 제외 | Mock |
| 잘못된 `taskMcp` (서버 이름에 `/`, 빈 명령, 상대 경로, 없는 자격 파일) | 프로세스 미기동, `configuration` 오류, `.agents/` 미생성 | Mock |
| Workspace에 `.agents/plugins/telos-task`가 이미 존재 | 덮어쓰지 않고 `configuration` 거부, 기존 파일 보존 | Mock |
| Task MCP Run의 프로세스 시작 실패 (`StartFailed`) | `.agents/` 즉시 정리, 잔존 파일 없음 | Mock |
| `capsuleVersionId` 없는 `SessionMode::Capsule` | 프로세스 미기동, `configuration` 거부 | Mock |
| 첫 `result` 뒤 이어지는 두 번째 Turn 출력 | 기록하지 않고 프로세스 종료, `TurnFinished` 1건 유지 | Mock |
| `state: "DONE"`의 `run_command` 실패(`Command failed to run`, 종료 코드 1) 및 구조화 `error` | `Succeeded`가 아닌 `Failed`/`Denied`로 분류 (`read_file` 문구는 오분류 없음) | Mock |
| `--settings '{"permissions":{"deny":["command(*)"]}}'` 아래 `run_command` 호출 | `state: "ERROR"`, `ToolOutcome::Denied`, 명령 미실행 | 실환경(사전 실험) |
| `NativeFork`, 특정 Turn `Resume`, `send_input`, `answer_approval` | `UnsupportedCapability`와 공통 키·사유 반환 | Mock |
| `agy -p "/fork"` | 종료 코드 2, print 모드 거부 | 실환경(모델 호출 없음) |

### 4.4 수정 뒤 실환경 결과 (통합 담당 실행, 2026-12-27)

| Host | 실행 | 결과 | 로그 |
|---|---|---|---|
| Windows `windows-local` | 수정한 `env_tool_denied` | 통과. 세션 한정 거부 규칙으로 `run_command`가 `denied`, 세션 `6dc94e92-be30-457a-8624-ce58f8f9b30e` 정리됨 | `D:\worktree\TelosWeaver\_logs\ph1-agy.live-windows.2.log` |
| Windows `windows-local` | 1차 전체 13개 중 나머지 12개 | §4.2대로 통과 | `ph1-agy.live-windows.log` |
| Linux `psyki-nas` (`~/tw-ph1-agy`, `86b1fda`, `agy` 1.6.4, `gemini-4-carbon-low`) | 전체 13개 | 13개 통과, 168초. `ExtensionShared`의 `Authentication` 실패는 시험의 Linux 기대값 | `ph1-agy.live-linux.log` |
| Linux `psyki-nas` | `cargo test --offline --workspace`, `cargo clippy ... -D warnings` | 323개 통과, 실패 0개, 무시 55개. clippy 통과 | 같은 로그 |

- Linux 시험 세션 12개는 시험이 스스로 지웠고 남은 파일이 없음을 확인했습니다. 요약 색인은 `agy_summary_cleanup.py`로 `antigravity-cli`의 시험 항목 3건을 정리했습니다. Linux에는 `antigravity` 요약 원본이 없어 도구가 중단되던 문제를 고쳤습니다(`master` `296f881`).
- Windows 사전 실험 대화 13건(§7)과 MCP 캐시 2개·임시 폴더 2개를 지우고 요약 색인 13건을 정리했습니다. 작업 세션 `e5e50220-185b-44ed-b6bc-5a6478ea16a0`은 보존했습니다.
- 이 결과로 `preflight.rs`의 내장 증거에 1.6.4(Windows 기본·목록, Linux 기본)를 추가했습니다. 추가 뒤 Windows `env_preflight_passes_and_capabilities_follow_the_evidence`에서 `managed_run`·`event_stream`·`cancel`·`native_resume`·`vscode_listing`이 `supported`, `native_fork`·`answer_approval`·`send_input`은 `unsupported`였습니다.
- 지원 백로그 반영(통합 담당): SB-10 해소, SB-06·SB-11 갱신, 새 항목 SB-23(1.6.4 `request-review` 기본값 변화에 따른 시작 전 권한 집행)·SB-24(Task MCP 실제 서버 연결).

## 6. 통합 담당이 실행할 실환경 시험

2026-12-27에 아래 명령으로 실행했습니다(§4.2·§4.4). 다음 CLI 버전에서 다시 확인할 때도 같은 명령을 씁니다. Linux Worktree는 `~/tw-ph1-agy`였습니다.

### 6.1 Windows 로컬 (`windows-local`, PowerShell)

```powershell
Set-Location D:\worktree\TelosWeaver\ph1-agy

# 1. 수정된 `env_tool_denied` 재실행 (또는 전체 13개 재확인)
$env:TELOS_AGY_CLI = "$env:USERPROFILE\.gemini\bin\agy.exe"
$env:TELOS_AGY_MODEL = "gemini-4-carbon-low"
cargo test -p telos-adapters --test agy_environment env_tool_denied -- --ignored --test-threads=1 --nocapture

# (선택) 전체 13개 재실행 및 Sandbox 밖 워크스페이스 전체 시험
cargo test --workspace
cargo test -p telos-adapters --test agy_environment -- --ignored --test-threads=1 --nocapture

# 2. 시험 뒤 요약 잔여 0건 확인 (건식 실행 → 필요 시 --apply)
python -B docs\phase-1\evidence\PH1-INTEGRATION\agy_summary_cleanup.py
```

### 6.2 Linux (`Psyki-NAS`, Bash)

```bash
cd ~/TelosWeaver-wt/ph1-agy   # 통합 담당이 준비한 Worktree 경로

# 1. 공통 검사 및 Mock 시험
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check

# 2. Antigravity 실환경 시험 전체 (13개)
export TELOS_AGY_CLI="$HOME/.gemini/bin/agy"
export TELOS_AGY_MODEL="gemini-4-carbon-low"   # 해당 호스트 `agy models`의 경량 모델로 조정 가능
cargo test -p telos-adapters --test agy_environment -- --ignored --test-threads=1 --nocapture

# 3. 시험 뒤 요약 잔여 0건 확인 (건식 실행 → 필요 시 --apply)
python3 -B docs/phase-1/evidence/PH1-INTEGRATION/agy_summary_cleanup.py
```

### 6.3 환경 변수

| 변수 | 기본값 | 설명 |
|---|---|---|
| `TELOS_AGY_CLI` | `~/.gemini/bin/agy[.exe]` | 실행할 Antigravity CLI 경로 |
| `TELOS_AGY_MODEL` | `gemini-4-carbon-low` | 실환경 시험에 쓸 경량 모델 (1.6.4에서는 `gemini-3.8-flash-low`가 `--effort low`와 호환되지 않음) |
| `TELOS_BACKUP_DIR` | `~/.telos-agy-cleanup-backup` | `agy_summary_cleanup.py --apply` 실행 시 백업 저장 경로 |

### 6.4 시험별 기대 결과 (`agy_environment.rs`, 총 13개)

| # | 시험 함수 | 항목 | 기대 결과 |
|---|---|---|---|
| 1 | `env_discovery_and_data_dir_option` | PROV-01, AGY-DATA-01 | 확장에서 `agy` 탐지(`Extension`, `ManagedPath`), `--app_data_dir=antigravity --version` 일치 (모델 호출 없음) |
| 2 | `env_completed_run_and_data_dir_comparison` | PROV-02~06, AGY-DATA-02~05 | Windows: `ExtensionShared`·`DefaultCli` 모두 완료 및 각 디렉터리 격리 생성. Linux(`antigravity` 토큰 없음): `ExtensionShared`는 `Authentication` 실패, `DefaultCli` 완료 |
| 3 | `env_workspace_file_write` | PROV-02·07, AGY-DATA-03 | `accept-edits` + `--add-dir`에서 `scratch/`가 아닌 Workspace 안에 `result-agy.txt` = `pong` 생성 |
| 4 | `env_tool_denied` | PROV-07 | 세션 한정 `--settings '{"permissions":{"deny":["command(*)"]}}'`에서 `run_command`가 차단 → `ToolCompleted(Denied)` 발생, `Succeeded` 없음 |
| 5 | `env_invalid_model_fails` | PROV-06 | `Error(Configuration)` + `TurnFinished(Failed)`, 종료 코드 != 0 |
| 6 | `env_cancel_terminates_process_tree` | PROV-08 | `cancel_run` 뒤 `TurnFinished(Cancelled)`, `children_reaped == Some(true)` |
| 7 | `env_resume_and_fork_rejection` | PROV-05, FORK-POC-01 | `--conversation` Resume이 같은 ID로 `birch-42` 복원, `NativeFork`는 `UnsupportedCapability(native_fork)` 거부 |
| 8 | `env_vscode_listing_summaries_and_workspace_filter` | DEC-08, AGENT-05, A4 | Windows: Listed 요약·Resume `step_count` 증가·A4 정리 후 `conversation_summaries.db` 0건. 양 OS: Hidden 요약·A4 정리 후 0건 |
| 9 | `env_preflight_passes_and_capabilities_follow_the_evidence` | P2·P3·A2 | 사전 점검 20개 전 항목 통과, 모델 호출·대화 생성 0건, 같은 major.minor 증거 추가 시 5개 키 `Supported`, 3개 키 `Unsupported` |
| 10 | `env_task_mcp_tool_is_called_only_in_the_injected_run` | P4·A1 | 주입 Run만 `mcp(telos-task_telosweaver-ph1-probe/telos_probe)` 성공(`PROBE_OK_PH1_AGY`), `TELOS_TASK_MCP_CREDENTIAL_FILE` 읽기 확인, `.agents/plugins/telos-task` 정리·`.agents/user-note.txt` 보존, 미주입 Run `NO-TOOL`, `~/.gemini/**` 4개 설정 파일 바이트 불변 |
| 11 | `env_capsule_is_a_new_session_without_the_previous_conversation` | P5·SB-11 | `capsuleVersionId` 누락 시 시작 전 거부, Capsule Run은 새 세션 ID로 `teal` + `NO-CODEWORD` 응답(`birch-63` 미포함) |
| 12 | `env_mid_turn_message_starts_a_new_turn_and_send_input_is_rejected` | A3·SB-06 | 진행 중 2차 메시지가 `result` 2개(별도 Turn)로 처리됨, Adapter `send_input`은 실행 중에도 `UnsupportedCapability(send_input)` 거부 |
| 13 | `env_fork_is_still_rejected_in_print_mode` | A5·SB-01 | `agy -p "/fork"`가 비정상 종료 및 print 모드 거부 메시지 반환 (모델 호출 없음) |

### 6.5 시험 대화 정리 절차

1. `agy_environment.rs`의 각 시험은 종료 시 `cleanup_session(&id)`를 호출해 해당 대화의 `brain/<id>`, `conversations/<id>.*`와 `jetbox_summaries_proto.pb`·`conversation_summaries.db`·`cache/last_conversations.json` 항목을 자동 정리합니다.
2. 전체 실행 뒤 잔여 항목이 없는지 확인하고, 남은 시험 항목이 있으면 백업 후 정리합니다.

```powershell
# 건식 확인 (변경 없음)
python -B docs\phase-1\evidence\PH1-INTEGRATION\agy_summary_cleanup.py
# 남은 시험 항목이 있을 때만 적용
python -B docs\phase-1\evidence\PH1-INTEGRATION\agy_summary_cleanup.py --apply
```

3. 실행이 모두 통과하면 `crates/adapters/src/agy/preflight.rs`의 `EVIDENCE` 표에 해당 플랫폼·버전(`1.6.4`) 증거를 추가해 `detect()`가 추가 증거 주입 없이도 `1.6.4` 및 `1.6.x`를 바로 `supported`로 판정하게 할 수 있습니다.

## 7. 실환경 사전 실험 대화 ID 및 정리 안내

구현 전·후속 `agy` 1.6.4 동작 확인 과정에서 아래 **13개** 실험 대화(1차 8개 + 3차 후속 5개)가 `~/.gemini/antigravity/` 아래에 생성되었습니다. 2026-12-27에 통합 담당이 13개 ID와 임시 MCP 캐시 2건·임시 폴더를 지우고 요약 색인을 정리했습니다(§4.4).

> **주의:** 현재 작업 세션 `e5e50220-185b-44ed-b6bc-5a6478ea16a0` 및 사용자의 다른 대화는 절대 삭제하지 않습니다.

| # | 대화 ID (`conversation_id`) | 출처 실험 | 작업 폴더 (`cwd`) | 정리 상태 |
|---|---|---|---|---|
| 1 | `289b0443-bb8a-4178-bfd8-33f3306e8995` | `probe2.py` (`bad_mode_empty_stdin`) | `D:\worktree\TelosWeaver\ph1-agy` (`default-cli-project`) | 정리함(2026-12-27, 통합 담당) |
| 2 | `fee23896-01bb-4c78-b01e-bdd64bf71b0e` | `probe2.py` (`bad_settings_empty_stdin`) | `D:\worktree\TelosWeaver\ph1-agy` (`default-cli-project`) | 정리함(2026-12-27, 통합 담당) |
| 3 | `146bca4a-7218-4564-9caf-c475a1216c7f` | `exp1.py` (`model=gemini-4-carbon-low`) | `%TEMP%\telos-agy-exp\model-gemini-4-carbon-low` | 정리함(2026-12-27, 통합 담당) |
| 4 | `209a18b2-987f-4e99-9db5-96e0dd09d148` | `exp2.py` (`mcp-wildcard`) | `%TEMP%\telos-agy-exp\mcp-wildcard` | 정리함(2026-12-27, 통합 담당) |
| 5 | `7c88d867-e269-463a-aa68-db4d50b7a85a` | `exp2.py` (`midturn-notool`) | `%TEMP%\telos-agy-exp\midturn-notool` | 정리함(2026-12-27, 통합 담당) |
| 6 | `f52be475-3b0a-49fc-ac65-d4fec50652b0` | `exp3.py` (`mcp-dir-vs-name`) | `%TEMP%\telos-agy-exp\mcp-dir-vs-name` | 정리함(2026-12-27, 통합 담당) |
| 7 | `87b8a71f-d862-4c30-88d0-1ebd140ff147` | `exp3.py` (`midturn-plain`) | `%TEMP%\telos-agy-exp\midturn-plain` | 정리함(2026-12-27, 통합 담당) |
| 8 | `c706302c-25f6-4625-8f3c-b833f0dc5f1a` | `exp3.py` (`midturn-tool`) | `%TEMP%\telos-agy-exp\midturn-tool` | 정리함(2026-12-27, 통합 담당) |
| 9 | `8fb5f410-074b-463b-a061-27d6af6db0c9` | `exp_denied.py` (`whoami-noquotes`) | `%TEMP%\telos-agy-exp-denied\whoami-noquotes` | 정리함(2026-12-27, 통합 담당) |
| 10 | `a6517ea4-05b4-45db-a172-e2c31f9ef48e` | `exp_denied.py` (`unsandboxed-cmd`) | `%TEMP%\telos-agy-exp-denied\unsandboxed-cmd` | 정리함(2026-12-27, 통합 담당) |
| 11 | `7c685af8-37ac-41c3-9495-2e74497d66cb` | `exp_denied.py` (`write-file-review`) | `%TEMP%\telos-agy-exp-denied\write-file-review` | 정리함(2026-12-27, 통합 담당) |
| 12 | `350433de-ad4c-470d-bfeb-7cdeee879166` | `exp_denied2.py` (`deny-command-settings`) | `%TEMP%\telos-agy-exp-denied\deny-command-settings` | 정리함(2026-12-27, 통합 담당) |
| 13 | `6b6f0ffe-f760-4e62-b3ac-c3946b1f7b04` | `exp_denied2.py` (`shell-injection-raw`) | `%TEMP%\telos-agy-exp-denied\shell-injection-raw` | 정리함(2026-12-27, 통합 담당) |

추가 임시 부산물:
- MCP 도구 Schema 캐시 2개: `~/.gemini/antigravity/mcp/telos-task_telosweaver`, `~/.gemini/antigravity/mcp/dir-unique-123_telosweaver`
- 일회용 작업 폴더: `%TEMP%\telos-agy-exp`, `%TEMP%\telos-agy-exp-denied`

정리 명령 예시 (Windows PowerShell):

```powershell
$ids = @(
  '289b0443-bb8a-4178-bfd8-33f3306e8995',
  'fee23896-01bb-4c78-b01e-bdd64bf71b0e',
  '146bca4a-7218-4564-9caf-c475a1216c7f',
  '209a18b2-987f-4e99-9db5-96e0dd09d148',
  '7c88d867-e269-463a-aa68-db4d50b7a85a',
  'f52be475-3b0a-49fc-ac65-d4fec50652b0',
  '87b8a71f-d862-4c30-88d0-1ebd140ff147',
  'c706302c-25f6-4625-8f3c-b833f0dc5f1a',
  '8fb5f410-074b-463b-a061-27d6af6db0c9',
  'a6517ea4-05b4-45db-a172-e2c31f9ef48e',
  '7c685af8-37ac-41c3-9495-2e74497d66cb',
  '350433de-ad4c-470d-bfeb-7cdeee879166',
  '6b6f0ffe-f760-4e62-b3ac-c3946b1f7b04'
)
foreach ($id in $ids) {
  Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$env:USERPROFILE\.gemini\antigravity\brain\$id"
  Remove-Item -Force -ErrorAction SilentlyContinue "$env:USERPROFILE\.gemini\antigravity\conversations\$id.*"
}
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$env:USERPROFILE\.gemini\antigravity\mcp\telos-task_telosweaver"
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$env:USERPROFILE\.gemini\antigravity\mcp\dir-unique-123_telosweaver"
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$env:TEMP\telos-agy-exp"
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$env:TEMP\telos-agy-exp-denied"

# 요약 원본·SQLite·last_conversations.json에서 위 실험 항목 정리 (현재 세션 e5e50220-...은 파일이 있어 제외됨)
python -B D:\worktree\TelosWeaver\ph1-agy\docs\phase-1\evidence\PH1-INTEGRATION\agy_summary_cleanup.py
python -B D:\worktree\TelosWeaver\ph1-agy\docs\phase-1\evidence\PH1-INTEGRATION\agy_summary_cleanup.py --apply
```

## 8. 지원 백로그 판정 변화 제안 (SB 번호별)

| ID | 지금 | 제안 | 근거 |
|---|---|---|---|
| SB-01 | 미지원 | 유지 | 1.6.4 `--help`에 `--fork` 없음, `-p "/fork"` 거부 재확인 (`help-1.6.4.txt`, `exp1.py`) |
| SB-02 | 미지원 | 유지 | 1.6.4 `--help`에 실행 중 승인 응답 경로 없음 (`help-1.6.4.txt`) |
| SB-04 (Antigravity 부분) | 미지원 | 유지 | 1.6.4 `--help`에 Turn 지정 재개 옵션 없음 (`--conversation`뿐) |
| SB-06 (Antigravity 부분) | 설계상 미지원 | 유지. 이유에 "1.6.4 `--help` 및 실환경 실험(도구 유·무 모두)에서 stdin 한 줄마다 별도 Turn(`result` 2개)으로 실행됨을 확인"과 재확인 시험 `env_mid_turn_message_starts_a_new_turn_and_send_input_is_rejected` 추가 | §2.6, §4.2 |
| SB-10 (Antigravity 부분) | 미검증(`unverified`) | 코드 적용 완료. `judge`와 사전 점검 기준으로 판정해 `1.4.7`·`1.5.3`(및 같은 major.minor + 사전 점검 통과)에서 `native_resume`이 `supported`가 됨. `1.6.4` 실환경 통과 및 내장 증거 반영 뒤 최종 해소 처리 | §2.1, `agy_adapter.rs` |
| SB-11 | 미구현 (Core 측 남음) | 유지. "Antigravity Adapter는 새 세션으로 시작하고 `capsuleVersionId` 없는 요청을 거부(Mock 통과, 실환경 시험은 통합 담당 실행 대기)"로 갱신 | §2.4, `capsule_starts_a_new_session_with_body_and_requires_capsule_version` |
| SB-17 | 미검증(운영 제한) | 유지. `builtin_evidence()`에서 `linux-x64`의 `vscode_listing`을 제외해 Linux에서는 계속 `unverified`로 보고됨 | `preflight.rs` |
| 새 항목 제안 | — | **Antigravity 1.6.4 `request-review` 기본 권한 변화 (PROV-07·SAFE-01):** `agy` 1.4.7과 달리 1.6.4의 기본 `request-review`는 `--settings` 거부 규칙이 없으면 `run_command`(Sandbox·비Sandbox)와 Workspace 안 `write_file`을 자동 거부하지 않고 실행함(`exp_denied.py`·`exp_denied2.py` 4건 확인). 읽기 전용·도구 차단 정책을 집행하려면 Core(`AgyLauncher`/정책 계층)가 세션 한정 `--settings '{"permissions":{"deny":["command(*)","write_file(*)"]}}'`를 명시해야 하며, Task MCP 주입(`permissions.allow`)과 동시에 쓸 때는 `--settings` 병합 설계가 필요함 | §4.2, §4.3 |
| 새 항목 제안 | — | Antigravity 1.6.4 실환경(Windows `env_tool_denied` 재실행 및 Linux 전체): 통합 담당 실행 뒤 해소 | §6 |
| 새 항목 제안 | — | Antigravity Task MCP 실제 `telos-weaver` 서버 연결: 미검증. PH1-MCP·HOST 통합 뒤 확인 | 시험용 서버로만 설계 |

## 9. 변경 요청과 인계

### 계약 변경 요청 초안

없음. REQ1-003(`33e8292`)에서 확정된 `TASK_MCP_CREDENTIAL_FILE_ENV`, `SessionRequest::lacks_capsule_version`, `INJECTED_WORKSPACE_PATHS`, `telos_schema::judge`로 모든 PH1-AGY 요구사항을 구현할 수 있었습니다.

### 통합 담당 인계 사항

1. **1.6.4 모델 변화 관찰 (`core/integration` 참고):** `agy` 1.6.4에서 기존 Phase 0 모델 `gemini-3.8-flash-low`에 `--effort low`를 함께 넘기면 `--effort is not supported for model "gemini-3.8-flash-low"` 오류로 실패합니다. `agy models`의 경량 모델은 `gemini-4-carbon-low`입니다.
2. **`--mode plan`과 `--disable-slash-commands` 조합 관찰:** `agy` 1.6.4에서 `--disable-slash-commands` 없이 `--mode plan`을 주면 `/plan` 모드로 진입해 `implementation_plan.md` 작성을 시도하며, `--disable-slash-commands`와 함께 주면 `warning: --mode plan has no effect while slash command expansion is disabled.` 경고가 출력됩니다. 일반 텍스트·도구 거부 시험에서는 `mode: None`(`request-review`) + `--disable-slash-commands` 조합이 가장 안정적이었습니다.
3. **1.6.4 내장 증거 반영:** §6의 실환경 시험 13개가 Windows(및 Linux)에서 통과하면 `crates/adapters/src/agy/preflight.rs`의 `EVIDENCE`에 `1.6.4` 행을 추가해 자동 업데이트(`1.6.x`) 대응(A2)이 바로 동작하도록 연결할 수 있습니다.
4. **동시성 참고 (A1):** `mcp.rs`는 도구 Schema 캐시 재사용을 위해 고정 플러그인 폴더 `.agents/plugins/telos-task`를 쓰며, 이미 존재하면 덮어쓰지 않고 `FailureKind::Configuration`으로 거부합니다. 같은 Workspace 디렉터리에서 Task MCP가 켜진 Antigravity Run을 동시에 둘 띄우지 않는다는 전제(Writer Lock / Run별 Workspace 격리)를 유지해 주시기 바랍니다.
5. **1.6.4 읽기 전용 정책 집행 참고 (PROV-07·SAFE-01):** `agy` 1.6.4의 기본 `request-review`는 `run_command`와 Workspace 안 `write_file`을 차단하지 않습니다(§4.3). Core의 `AgyLauncher`가 읽기 전용 Run을 강제할 때는 `--settings '{"permissions":{"deny":["command(*)","write_file(*)"]}}'`를 전달해야 하며, Task MCP 주입(`permissions.allow`)과 함께 쓰려면 향후 `AgyAdapter`에서 `--settings` 병합 지원이 필요합니다.
