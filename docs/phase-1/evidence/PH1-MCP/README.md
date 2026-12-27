# PH1-MCP 검증 기록 (PH1-HOST Local API `1.0` 포함)

> Spec §19.5.8 형식입니다. 실행하지 않은 시험을 통과로 적지 않습니다.

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-MCP, PH1-HOST(H2: Local API `1.0`·Daemon) |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04, 통합 담당이 직접) |
| Branch / Worktree | `ph1/api` / `D:\worktree\TelosWeaver\ph1-api` |
| 기준 Commit | `4c1cf0f` (`master`) |
| 결과 Commit | 배정표의 PH1-MCP·PH1-HOST 행에 기록 |
| 계약 변경 | REQ1-007(`PHASE1_API_PROTOCOL_VERSION = "1.0"` 상수 추가) |

## 1. 수정 파일

- `crates/schema/src/api.rs`: `PHASE1_API_PROTOCOL_VERSION` (REQ1-007)
- `crates/core/src/api/backend.rs`(새 파일): 서버와 메서드 처리의 경계 `ApiBackend`, Phase 0 처리기 `Phase0Api`
- `crates/core/src/api/server.rs`: 연결·인증·구독을 `ApiBackend` 위로 옮김. 연결 범위(`client`·`task-mcp`) 검사, `journal.subscribe`·`journal.unsubscribe`, Phase 1 구독의 기다려 보내기
- `crates/core/src/api/phase1.rs`(새 파일): Phase 1 처리기 `Phase1Api`
- `crates/core/src/api/security.rs`: 사용자 전용 파일 쓰기 `write_private_file`
- `crates/core/src/mcp/core.rs`(새 파일): `TaskMcpService` 구현 `CoreTaskMcp`
- `crates/core/src/mcp/stdio.rs`(새 파일): `telos-weaver task-mcp` stdio MCP 서버
- `crates/core/src/execution/launch.rs`: `AdapterCatalog::agents`(`get_agent_status`용)
- `crates/core/src/execution/host.rs`: Task MCP로 이미 보고한 출력을 Run 결과에 포함
- `crates/core/src/integration/phase1.rs`: `Phase1Options.task_mcp`, `Phase1Core.catalog`·`task_mcp`
- `crates/core/src/integration/daemon.rs`(새 파일): Phase 1 Daemon 구성 `Phase1Daemon`, 마스터·Worker 틀 `plan_settings`(OD-33)
- `crates/core/src/main.rs`: `serve`(Phase 1)·`serve --policy`(Phase 0)·`task-mcp`
- `crates/core/Cargo.toml`: tokio `io-std` 기능(새 Crate 아님)
- 시험: `crates/core/tests/phase1_api.rs`(새 시험 3개), `crates/core/tests/fixtures/host/phase1.rs`(`with_task_mcp`, `wait` 모드), `crates/core/tests/host_linux.rs`(Phase 1 Daemon으로 갱신)

## 2. 구현한 기능

### 2.1 Task MCP (`CoreTaskMcp`, §9.2·§9.3, H0 D4, SAFE-08)

- **자격 발급**: Scheduler가 Run 시작 때 `issue_binding`을 부르면 32바이트 난수 토큰을 만들어 `<상태>/task-mcp/<run>.json`(현재 사용자 전용)에 Local API 주소·`protocolVersion`·Run ID와 함께 씁니다. Adapter에는 실행 파일·`task-mcp` 인자·파일 경로만 넘깁니다. 자격은 Core 메모리에 범위(`TaskMcpScope`)와 함께 두며 Core가 다시 시작하면 모두 무효입니다.
- **폐기**: Run이 끝나면 Scheduler가 `revoke`를 부르고 파일을 지웁니다. 폐기·만료 뒤 호출과 `core.hello`는 `unauthenticated`입니다.
- **도구 처리**: 호출자는 자격의 Run·Task로 고정됩니다. 허용 도구는 Scheduler가 위임 깊이로 정한 목록입니다.
  - `delegate_task`: `Scheduler::delegate_task`(Worker 주체). 권한·예산 Profile은 입력에 없습니다.
  - `get_task_result`·`list_tasks`: 같은 Project·Plan의 Task만 봅니다. 결과는 최신 Revision의 마지막 종료 Run에서 TaskResult 참조 Artifact, 보고 요약·미해결 사항, 검증 요약으로 만듭니다.
  - `cancel_task`: 자기가 위임한 후손 Task만 취소합니다.
  - `get_agent_status`: HOST가 감지한 Provider·CLI 버전·Capability.
  - `report_task_result`: 출력을 바로 불변 Artifact로 등록(`register_reported_outputs`, 계약 이름·경로 검사)하고 요약·미해결 사항을 `task-report` Structured Artifact로 남깁니다. 끝난 Run의 보고는 거부합니다.
  - 변경 도구는 멱등 키를 받습니다(범위 `task-mcp`, 키 `<run>:<key>`). 같은 키·같은 입력은 처음 결과, 다른 입력은 `idempotency_conflict`입니다.
- **HOST 결과 수집**: Run이 성공하면 HOST가 같은 Run·Revision에서 이미 보고된 출력 이름은 다시 모으지 않고 그 Version을 출력 계약 검사와 TaskResult 참조에 씁니다. `task-report`는 계약 검사에서 셈하지 않습니다.

### 2.2 stdio MCP 서버 (`telos-weaver task-mcp`)

- 환경 변수 `TELOS_TASK_MCP_CREDENTIAL_FILE`의 자격 파일을 읽어 Local API에 연결하고 `core.hello`로 Run 범위를 받습니다.
- MCP `initialize`·`ping`·`tools/list`·`tools/call`을 처리합니다. 도구 여섯 개의 입력 Schema는 공통 계약 `Mcp*Input`에서 만듭니다. `tools/call`은 `tasks.tool`로 중계하고, Core 오류는 `isError: true`와 `TaskToolError` JSON으로 답합니다. 모르는 도구는 JSON-RPC `-32602`입니다.
- 자격이 없거나 Core에 연결하지 못하면 도구 목록은 주고 호출은 오류로 답합니다. 자격 원문은 출력하지 않습니다.

### 2.3 Local API `1.0` (`Phase1Api`, §17, H0 D13)

- 서버는 연결·인증·구독만 맡고 메서드는 `ApiBackend`가 처리합니다. `serve --policy`는 Phase 0 처리기(`0.2`)를 그대로 씁니다. `protocolVersion`이 다르면 `unsupported_protocol_version`입니다.
- `core.hello`: 프로젝트 토큰이면 `client`, Task MCP 자격이면 `task-mcp`(`runId`) 범위입니다. `task-mcp` 연결은 `tasks.tool`만, `client` 연결은 `tasks.tool`을 뺀 메서드만 부릅니다(`forbidden`).
- `plans.create`: Plan ID는 멱등 키에서 정합니다(`plan-` + Digest 앞 16자). 제어용 Task를 만들고 첫 마스터 Turn을 뒤에서 시작합니다. 마스터 기본값은 설정 `master.*`입니다.
- `plans.message`: 접수만 하고(`messageId`) 마스터 Turn을 뒤에서 실행합니다. Plan마다 한 Turn씩 실행하고 결과·실패를 Journal `Control`(`master-turn-finished`·`master-turn-failed`)로 남깁니다.
- `plans.inspect`·`tasks.inspect`: 상태를 읽기 전의 Journal 마지막 순서를 `cursor`로 줍니다.
- `plans.cancel`·`tasks.cancel`·`runs.cancel`: Scheduler 취소(사용자 주체). 멱등 키 기록은 범위 `api`입니다.
- `artifacts.read`: 512 KiB 이하 조각을 Base64로 줍니다.
- `journal.subscribe`: 저장된 Journal을 커서 뒤부터 보내고 새 항목을 200 ms 간격으로 읽어 보냅니다. 보존 범위 밖은 `cursor_expired`입니다. `runs.subscribe`는 저장된 Provider 원본 이벤트를 같은 방식으로 보냅니다.
- Phase 1 구독은 출력 큐가 차면 5초까지 기다려 보내고, 그래도 못 보내면 느린 구독자로 닫습니다. Phase 0은 기존대로 기다리지 않습니다.
- `core.health`: `persistence`·`scheduler`·`task-mcp`·`provider:<id>` 구성 요소.

### 2.4 Daemon (`Phase1Daemon`, OD-33)

- 상태는 `LOCALAPPDATA`(Windows) 또는 `XDG_STATE_HOME`(Linux)의 `telos-weaver/<프로젝트 키>`, 설정은 `APPDATA` 또는 `XDG_CONFIG_HOME`의 `telos-weaver/config.toml`입니다.
- 세 Provider CLI를 확장에서 찾아 Adapter를 만들고 시작 대조 뒤 Local API를 엽니다. Task MCP 자격에는 그 Local API 주소를 넣습니다.
- CLI 탐지는 실행 파일 전체의 SHA-256과 버전 확인을 포함하므로 세 Provider를 동시에 탐지합니다. 개발 빌드에서는 `sha2`를 최적화해 컴파일합니다(`[profile.dev.package.sha2]`). 최적화 전에는 데몬 준비에 NAS 기준 40초 넘게 걸렸습니다. 지금은 Windows 4.6초, NAS 5.9초입니다.
- 마스터는 설정 `master.provider`·`master.model`, Worker 틀은 같은 Provider의 `providers.<id>.models` 첫 모델입니다. 프로젝트가 Git 저장소면 Task별 Git Worktree 쓰기, 아니면 Workspace 없는 읽기 전용입니다.

## 3. Stub·미지원·미검증

- `interventions.list`는 빈 목록, `interventions.answer`는 `unsupported_method`입니다. 마스터 `ask_user`와 승인 경로 연결(VALIDATION `StoreApprovalService`)은 다음 단계입니다.
- `rn.status`는 `available: false`, `rn.send`는 `unsupported_method`입니다(PH1-RN 통합 전).
- `tasks.inspect`의 `results`·`diffs`는 비어 있습니다. 결과 묶음은 Task MCP `get_task_result`, Diff는 `artifacts`의 `workspace-diff`로 봅니다.
- Task MCP 자격은 Core 재시작 뒤 이어지지 않습니다. 재시작 뒤 이전 Run은 재조정 대상입니다(§14.3).
- 실제 Provider가 `telos-weaver task-mcp`를 띄워 도구를 부르는 실환경 시험(`tests/phase1_mcp_live.rs`, H2)은 Windows의 Claude·Antigravity에서 통과했습니다(§4). Linux(`Psyki-NAS`)에서는 처음에 Claude(OAuth 세션 만료)와 Antigravity(인증 실패)가 인증 단계에서 끝났습니다. 2026-12-27 사용자의 Claude 재로그인 뒤 Claude 4개가 통과했고, Antigravity는 목록 숨김(`hidden`, OD-42)으로 인증됩니다(아래 §4). Codex는 Windows·Linux 통과(H3 기록).

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --test phase1_api` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 실패 0개 | 3개 통과 | 0 | 통합, 실제 Named Pipe·저장소, Fake Provider |
| `cargo test -p telos-core --test host_api --test phase0_g1 --test phase0_g2` | 2026-12-27 | 동일 | Phase 0 API 회귀 없음 | 7개 통과(나머지는 실환경 무시) | 0 | 회귀 |
| `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 회귀·경고 없음 | 414개 통과, 실패 0개, 무시 60개. clippy 통과 | 0 | 워크스페이스 회귀 |
| `cargo test --workspace` (Phase 1 데몬 수정 후 재실행) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 회귀 없음 | 414개 통과, 실패 0개, 무시 60개. clippy 통과 | 0 | 워크스페이스 회귀(`9659897`) |
| `cargo test --offline --workspace`, `cargo clippy --offline --workspace --all-targets -- -D warnings`, `cargo fmt --all --check` | 2026-12-27 | Linux x64 / Psyki-NAS | 회귀·경고 없음 | 414개 통과, 실패 0개, 무시 62개. clippy 통과, fmt 차이 없음 | 0 | 워크스페이스 회귀(`9659897`) |
| `cargo test --offline -p telos-core --test host_linux -- --ignored` | 2026-12-27 | Linux x64 / Psyki-NAS | 실제 Phase 1 데몬 연결·권한·정리 | 1개 통과. 준비 5,858 ms, `1.0` hello `client` 범위, health에 세 Provider `ok`. 첫 실행(`bc620c6`)은 준비 10초 한도 초과로 실패했고, 탐지 속도 수정과 한도 60초 조정 뒤 통과 | 0 | 실환경 데몬(모델 호출 없음) |
| `cargo test -p telos-core --test phase1_mcp_live -- --ignored` | 2026-12-27 | Windows 11 x64 / Psyki-HOME, Claude Code 2.1.358 `haiku` | 실제 Worker가 Task MCP로 보고 | 1개 통과. Run 10.9초 `succeeded`, 도구 `mcp__telos__get_agent_status`·`mcp__telos__report_task_result`(앞에 Claude의 `ToolSearch`), 출력 `answer`=`pong`, `task-report` Artifact, Run 종료 뒤 자격 파일 삭제 | 0 | 실환경(모델 호출) |
| 같은 시험, `TELOS_H1_PROVIDER=agy TELOS_H1_MODEL=gemini-4-carbon-low` | 2026-12-27 | Windows 11 x64 / Psyki-HOME, Antigravity CLI 1.6.4 | 같음 | 1개 통과. Run 21.3초 `succeeded`, 도구 `mcp(telos-task_telos/get_agent_status)`·`mcp(telos-task_telos/report_task_result)`, 출력·보고·자격 폐기 같음 | 0 | 실환경(모델 호출) |
| 같은 시험(Claude·Antigravity) | 2026-12-27 | Linux x64 / Psyki-NAS | 같음 | 실패(환경). Claude: `authentication` "OAuth session expired and could not be refreshed"(0.8초), Antigravity: `authentication` "authentication failed or timed out"(0.5초). Provider가 모델을 부르기 전에 끝남 | 101 | 실환경, 인증 필요 |
| 같은 시험 4개(Claude `haiku`, 재로그인 뒤) | 2026-12-27 | Linux x64 / Psyki-NAS (`62be5c0`, Claude 2.1.358) | 같음 | 4개 통과(50.01초): Task MCP 보고, 자식 위임, 동시 실행 1 위임 거부, 상충 자료 → 마스터 질문. 시험 세션 폴더 삭제 | 0 | 실환경(모델 호출) |
| 같은 시험 4개, `TELOS_H1_PROVIDER=agy TELOS_H1_MODEL=gemini-4-carbon-low TELOS_E2E_HIDDEN_LISTING=agy` | 2026-12-27 | Linux x64 / Psyki-NAS (`62be5c0`, agy 1.6.4) | 통과(필수 아님) | 3개 통과(보고·위임·동시 실행 거부). E2E-02 1개 실패(두 번 재현): Agy Worker가 읽기 전용 Task에서 `Bash`를 쓰려다 headless 자동 거부(`tool_denied`)로 11초 만에 Run `Failed`, Task는 재시도용 `Ready`. Core 동작은 정상이고 모델 행동 문제. 시험이 실패한 Run을 기다리느라 600초를 쓰던 것을 고침(Run 종료 감지, 진단 출력) | 101 | 실환경(모델 호출) |

| 시험 | 확인 |
|---|---|
| `connection_scopes_separate_clients_from_task_credentials` | `1.0` hello와 `client` 범위, `task-mcp` 구성 요소, Client의 `tasks.tool` 거부, `0.2` 요청 거부, Run 자격 파일 내용, Task MCP 연결의 `task-mcp` 범위와 다른 메서드 거부, `list_tasks`·`get_task_result`(Running), 없는 Task `not_found`(`details`에 `TaskToolError`), 보고 등록·멱등 재생·충돌·계약 밖 이름 거부, `artifacts.read` Base64, Run 종료 뒤 보고 출력으로 계약 충족(`Executed`), 자격 폐기(`unauthenticated`, 파일 삭제, 새 연결 거부), 다른 Run에서 본 결과 묶음(요약·미해결·결과 Artifact 1개·`succeeded`), 위임하지 않은 Task 취소 거부(`out_of_scope`) |
| `stdio_bridge_lists_tools_and_relays_calls` | MCP `initialize` 버전 반영, 알림 무응답, 도구 6개 이름·순서, 입력 Schema가 계약에서 오고 권한 Profile 필드가 없음, `tools/call` 중계와 오류 표시, 모르는 도구 `-32602`, 자격 없을 때 오류 답 |
| `plans_are_idempotent_and_journal_streams_from_the_cursor` | `plans.create` Plan ID 규칙·재생·충돌, 첫 마스터 Turn이 Worker Task 생성, `plans.inspect` 커서, `journal.subscribe` 0부터 Plan 항목을 순서대로 받음·구독 ID, `journal.unsubscribe`, `plans.message` 재생, `tasks.inspect`, `plans.cancel` 접수 |

## 5. 변경 요청

REQ1-007: `telos-schema`에 `PHASE1_API_PROTOCOL_VERSION = "1.0"`을 더합니다. `API_PROTOCOL_VERSION`(`0.2`)은 Phase 0 처리기와 확장이 `1.0`으로 바뀔 때까지 둡니다. 확장 생성 타입에는 영향이 없습니다(상수는 생성 대상이 아님).
