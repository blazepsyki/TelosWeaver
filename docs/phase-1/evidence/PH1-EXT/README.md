# PH1-EXT 검증 기록

> Spec §19.5.8 형식입니다. 실행하지 않은 시험을 통과로 적지 않으며, 단위 시험·실 Core 연동 시험·VS Code Extension Host 시험을 구분해 기록합니다.

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-EXT |
| 담당 | Antigravity CLI Conversation `3fcf8a0b-ebb8-4a72-aff0-b4ad635e6dc0` (통합 담당이 실행, 진행 결정 OD-13·14) |
| Branch / Worktree | `ph1/ext` / `D:\worktree\TelosWeaver\ph1-ext` |
| 기준 Commit | `4446ef1` (`master`) |
| 결과 Commit | 통합 담당 검수 뒤 커밋(OD-14) |
| 계약 변경 | 없음 (기존 Phase 1 Local Core API `1.0` 및 생성 타입 그대로 사용) |

## 1. 수정 파일

수정은 독점 경로인 `extension/**`와 이 증거 문서에만 적용했습니다. `crates/**`, `schemas/**`, Spec, 배정표, `AGENTS.md`, 사용자 전역 설정(`~/.vscode/**`, `~/.claude/**`, `~/.codex/**`, `~/.gemini/**`)은 수정하지 않았습니다. 새 npm 의존성(`devDependencies` 포함)과 새 Rust Crate를 추가하지 않았습니다.

- `extension/scripts/gen-types.mjs`: `JournalEntry.schema.json`에서 `journalKinds.ts`를 함께 생성하도록 확장(기존 `eventKinds.ts`와 동일 방식, 손으로 복제하지 않음)
- `extension/src/client.ts`: Local Core API `1.0`(`PROTOCOL_VERSION = "1.0"`, `MAX_ARTIFACT_READ_BYTES = 512 * 1024`)으로 전환, `HelloResult.scope`의 `client` 범위 검증, `journal.entry` 알림 수신, `ApiErrorCode`별 원문 비노출 한국어 오류 매핑(SAFE-04), 생성 타입 기반 Phase 1 메서드 래퍼 추가
- `extension/src/core.ts`: Phase 1 Daemon 시작 준비 대기 기본값을 60초(`startupTimeoutMs`, Provider CLI 탐지 고려, OD-33)로 상향. 기존 Core 탐지·`--policy` 없는 시작·연결·해제·독립 수명·Heartbeat·5회 재연결·연결 유실 시 오래된 상태 제거 규칙 유지
- `extension/src/runFeed.ts`: API `1.0`의 `runs.subscribe` 유지 및 출력 창용 정규화 이벤트 정리 함수 `formatRunEvent` 추가(UI-02)
- `extension/src/journalFeed.ts`(새 파일): `journal.subscribe` / `journal.unsubscribe` 구독 관리. 응답 처리 중 동기 구독 ID 바인딩, `sequence <= cursor` 중복 제거, `runs.subscriptionClosed` 처리(§14.3, §17)
- `extension/src/planStore.ts`(새 파일): 알려진 Plan ID의 `workspaceState` 영속 저장(UI-07), `plans.inspect` → `journal.subscribe` 실시간 반영(`plan-changed`, `task-changed`, `run-changed`, `control`, `decision-applied`), `cursor_expired`·예기치 않은 구독 종료 시 재조회·재구독, 변경 요청별 새 멱등 키 생성 및 재시도 시 동일 키 재사용 `IdempotentAction`(§17, SAFE-13)
- `extension/src/documents.ts`(새 파일): `tasks.inspect` 읽기 전용 가상 문서(`telos-task:`, UI-06), `artifacts.read` 전체 Base64 조각 합치기 `readArtifactAll`과 읽기 전용 가상 문서(`telos-artifact:`, UI-04), `workspace-diff`·`diff` 산출물의 `diff` 언어 판별(GIT-04)
- `extension/src/tree.ts`(새 파일): `Health`(Core·Project·Host·Scope·구성 요소·Provider·`rn`) 노드와 `Plans → Tasks(상태·역할·Provider/Model·Host·대기 사유 또는 오류) → Runs(상태·결과·Provider·세션 전략)` 트리 구성(UI-01, UI-10). 비연결·연결 중·오류 상태에서는 이전 Health·정체성·Plan 상태를 숨김
- `extension/src/extension.ts`: Master View 명령·QuickInput(H0 D12, Webview 미사용), Plan/Task 취소 확인 대화상자, 재시도 시 동일 멱등 키 재사용, `rn.status` 갱신, Task 상세·Artifact/Diff 가상 문서 열기, 개입 목록·응답(`unsupported_method` 정직 안내), `workspaceState` 기반 Reload 복원 연결
- `extension/package.json`: Phase 1 명령 17개 및 `view/title`·`view/item/context` 메뉴 등록(`isWorkspaceTrusted` 유지, 의존성 변경 없음)
- `extension/README.md`: Phase 1 API `1.0` 기준 사용법·명령·제한·시험 안내 갱신
- 시험: `extension/test/helpers.cjs`, `extension/test/client.test.cjs`, `extension/test/core.test.cjs`, `extension/test/feed.test.cjs`, `extension/test/plans.test.cjs`(새 파일), `extension/test/documents.test.cjs`(새 파일), `extension/test/ui.test.cjs`, `extension/test/live-core.cjs`, `extension/src/test/host.ts`, `extension/scripts/test-host.cjs`
- 이 문서(`docs/phase-1/evidence/PH1-EXT/README.md`)

## 2. 구현한 기능

### 2.1 Local Core API `1.0` 및 연결 수명 (Spec §3.3, §17, H0 D13, REQ1-007, OPS-01, SAFE-08)

- 프로토콜 버전을 `1.0`으로 전환했습니다. Phase 0(`0.2`) 응답이나 호환되지 않는 프레임은 실패로 닫습니다.
- `core.hello` 응답에서 `scope.kind === "client"`를 확인합니다. `scope`가 없거나 `task-mcp` 범위이면 연결을 거부하며 새 Core 시작이나 자동 재연결을 시도하지 않습니다.
- 생성 타입(`extension/src/generated/`)과 Schema에서 생성한 `eventKinds`·`journalKinds`만 사용합니다.
- 기존 Core 수명 규칙을 유지합니다. Extension 활성화는 Core를 시작하지 않으며, 연결 해제·Extension 종료 시 Core를 종료하지 않습니다.

### 2.2 Master View 명령·QuickInput과 멱등성 (Spec §17, H0 D12, SAFE-13)

- Webview를 사용하지 않고 VS Code 명령과 QuickInput으로 제어합니다.
  - `telosWeaver.createPlan`: 목표, 제약 사항(선택, `;`/줄바꿈 구분), 마스터 Provider·모델(선택)을 입력받아 `plans.create`를 호출합니다. 생성 뒤 첫 마스터 Turn이 백그라운드에서 진행됨을 안내합니다.
  - `telosWeaver.openPlan` / `telosWeaver.removePlan`: 기존 Plan ID를 목록에 추가하거나 목록에서 제거합니다.
  - `telosWeaver.sendPlanMessage`: `plans.message`를 호출하고 접수(`messageId`) 상태를 안내합니다.
  - `telosWeaver.cancelPlan` / `telosWeaver.cancelTask`: 사유 입력과 모달 확인 대화상자(`취소 요청`)를 거친 뒤 `plans.cancel` / `tasks.cancel`을 호출하고 접수 여부(`accepted`, `requestId`)를 정직하게 표시합니다.
- 모든 변경 요청은 `IdempotentAction`으로 작업마다 새 UUID 기반 멱등 키를 생성합니다. 일시 오류(`unavailable`, `timeout`, `internal`)로 사용자가 `다시 시도`를 선택하면 같은 멱등 키를 그대로 재사용합니다.

### 2.3 TreeView와 Reload 복원 (Spec §17, UI-01, UI-07, UI-10)

- 연결 시 Explorer의 **TelosWeaver** 트리에 `Health` 노드(Core 버전·Project·Host·Scope·`persistence`·`scheduler`·`task-mcp`·`provider:*`·`rn`)와 `Plans → Tasks → Runs` 트리를 표시합니다.
- 각 Task 노드는 역할, 상태, `provider/model`, `hostId`, 대기 사유(`wait.waitingFor`·`resumeStatus`) 또는 오류/차단/재조정 상태를 표시합니다.
- 알려진 Plan ID는 프로젝트 루트별로 `context.workspaceState`에 저장합니다. 연결이 끊기면 라이브 Snapshot과 구독만 비우고, 재연결·창 Reload 시 저장된 Plan ID를 다시 `plans.inspect`로 조회해 `journal.subscribe`를 재개합니다. Core에 없는 Plan은 `not_found`로 그대로 표시합니다.

### 2.4 실시간 Journal 갱신과 마스터 Turn 출력 (Spec §14.3, §17)

- `plans.inspect`가 반환한 `cursor`부터 `journal.subscribe`를 열어 `journal.entry` 알림으로 Plan·Task·Run(`stateVersion` 비교)을 갱신합니다.
- `journal.subscribe`에서 `cursor_expired` 오류가 반환되거나 구독이 `events_unavailable`·`slow_consumer`·`shutdown` 등으로 닫히면 자동으로 `plans.inspect`를 다시 호출하고 새 커서부터 재구독합니다(최대 5회).
- `Control` 항목의 `master-turn-finished`·`master-turn-failed` 결과를 OutputChannel에 한국어로 출력합니다.

### 2.5 Task 상세 및 Artifact / Diff 가상 문서 (Spec §17, UI-04, UI-06, GIT-04)

- `telosWeaver.inspectTask`: `tasks.inspect` 결과를 읽기 전용 가상 문서(`telos-task:`, Markdown)로 엽니다. 기본 정보, 대기 상태, 계약(목표·제약·선행·Workspace·Profile·입출력·검증), 산출물 Version, Diff 요약, Run, 결과, Context Snapshot(전략 대체·Git 기준·차단 문제·설정 Digest 포함), 검증 기록, 승인 기록, 커서를 표시합니다.
- `telosWeaver.openArtifact`: 읽기 전용 가상 문서(`telos-artifact:`)를 통해 `artifacts.read`의 Base64 조각(최대 512 KiB)을 `eof`까지 모두 읽어 표시합니다. `workspace-diff` 이름 또는 `kind: "diff"` / `text/x-diff` 산출물은 `diff` 언어로 엽니다.

### 2.6 Run 출력 구독과 사용자 개입 (Spec §15, §17, UI-02, UI-03)

- `telosWeaver.watchRun`: 기존 Run별 `runs.subscribe` 관찰을 Phase 1 Core API `1.0`에서 유지하며, TreeView의 Run 노드나 QuickPick에서 바로 구독할 수 있습니다.
- `telosWeaver.listInterventions` / `telosWeaver.answerIntervention`: `interventions.list`를 조회하고 응답 시 `interventions.answer`를 호출합니다. Core가 `unsupported_method`로 답하면 미지원 사실을 한국어로 명확히 안내합니다.

## 3. Stub·미지원·미검증

- **Core 측 Stub 반영(정직한 상태 표시):** 현재 Phase 1 Core(`PH1-MCP/README.md` §3)에서 `interventions.list`는 빈 목록, `interventions.answer`와 `rn.send`는 `unsupported_method`, `rn.status`는 `available: false`를 반환합니다. Extension은 이를 성공·지원으로 위장하지 않고 `unavailable` 및 `unsupported_method` 안내로 그대로 표시합니다.
- **Task 결과·Diff 요약 필드:** `tasks.inspect`의 `results`·`diffs`는 현재 Core가 빈 배열로 반환합니다. Diff는 `artifacts` 목록의 `workspace-diff` 산출물로 열어 확인합니다.
- **실제 모델 호출 미수행:** 실 Core 연동 시험(`test:core`)과 Extension Host 시험(`test:host`)에서는 `plans.create`·`plans.message`를 호출하지 않았습니다(실제 Provider·모델 호출 없음). Plan·Task·Journal·Artifact·개입 흐름은 로컬 Fake API `1.0` 서버 단위 시험으로 검증했습니다.
- **Remote SSH 미검증:** Linux(`Psyki-NAS`)의 `npm test`·`npm run test:core`는 통합 담당이 실행했습니다(§4). VS Code Remote SSH UI 확인은 사용자 확인 범위로 남아 있습니다(OD-23).

## 4. 시험

환경(Windows 로컬):
- OS/Host: Windows 11 x64 (`Windows_NT 10.0.26300 x64`) / `Psyki-HOME`
- Node / npm: `v24.22.1` / `11.19.1`
- VS Code: `1.151.1` (`5333c1dd678257d8b3d71cbd683e0923ad2d3d0d`, x64)
- Core 바이너리: Worktree 안 `CARGO_TARGET_DIR=D:\worktree\TelosWeaver\ph1-ext\target`에서 `cargo build -p telos-core --bin telos-weaver --locked --offline`로 빌드한 `telos-weaver 0.0.0` (API `1.0`)

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `npm test` (`extension/`) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 생성·빌드 및 단위 시험 전체 통과 | 생성 117개 계약 파일 + `eventKinds` + `journalKinds`, 단위 시험 43개 통과, 실패 0개(12.7초) | 0 | 단위 시험(Fake API `1.0` 서버·가상 `vscode` 대역, 모델 호출 없음) |
| `TELOS_CORE_EXECUTABLE=... npm run test:core` (`extension/`) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 실 Phase 1 Core(API `1.0`) 시작·인증·오류·Stub·Journal·재연결 통과 | 1개 통과(4.45초). PID 3516 준비 4,030ms, API `1.0` `client` 범위, `health=ok`(`persistence`·`scheduler`·`task-mcp`·`provider:claude`·`provider:codex`·`provider:agy` 모두 `ok`), `rn.available=false`, `not_found`/`forbidden`/`unsupported_method`/`unsupported_protocol_version`/`journal.subscribe`·재연결·연결 유실 상태 초기화 통과 | 0 | 실 Core 연동 시험(격리된 임시 프로젝트·`LOCALAPPDATA`·`APPDATA`, 모델 호출 없음) |
| `TELOS_CORE_EXECUTABLE=... TELOS_VSCODE_EXECUTABLE=... npm run test:host` (`extension/`) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 실 VS Code Extension Host에서 Phase 1 Core 연결·분리·생존 통과 | 1개 통과(종료 0, 7개 확인 항목 통과, PID 13508, `coreSurvivedHostExit=true`, 결과 `C:\Users\PSYKI-~1\AppData\Local\Temp\telos-ext-host-5YVvfU\result.json`) | 0 | VS Code Extension Host 시험(격리된 프로필·확장·`LOCALAPPDATA`·`APPDATA`, 모델 호출 없음) |
| `git diff --check` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 공백·줄바꿈 오류 없음 | 통과(출력 없음) | 0 | 정적 확인 |
| `npm test`, `TELOS_CORE_EXECUTABLE=... npm run test:core` (통합 담당 실행, `1ae6e57`) | 2026-12-27 | Linux x64 / Psyki-NAS | 단위 시험과 실 Phase 1 Core(Unix Socket) 통과 | 단위 43개 통과, 실패 0개. 실 Core 1개 통과: PID 349601 준비 5,984ms, API `1.0` `client` 범위, health `ok`(세 Provider 포함), `rn.available=false`, 오류·Stub·Journal·재연결 통과 | 0 | 단위·실 Core 연동(모델 호출 없음) |
| Windows `npm test`·`test:core`·`test:host` 재실행(통합 담당) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 같은 결과 | 단위 43개, 실 Core 1개, Extension Host 1개 통과. Host 시험 뒤 남은 Core 프로세스 없음 | 0 | 검토 재현 |
| H2 Core 병합(`a14d280`) 뒤 Windows `npm test`·`test:core`·`test:host`, Linux `npm test`·`test:core` | 2026-12-27 | Windows 11 x64 / Psyki-HOME, Linux x64 / Psyki-NAS | Core가 `interventions.*`를 구현한 뒤에도 통과 | `live-core.cjs`의 개입 기대값을 `unsupported_method`에서 `not_found`(없는 Plan·개입 ID)로 바꿈. Windows: 단위 43개, 실 Core 1개(준비 4,380ms), Host 1개 통과. Linux(`107b6f8`): 단위 43개, 실 Core 1개(준비 6,074ms) 통과 | 0 | 회귀 |

> 참고: Windows 표준 Sandbox 안에서는 `telos-weaver`의 사용자 전용 Named Pipe ACL(`D:P(A;;GA;;;<user_sid>)`)과 Electron 중첩 Sandbox 제한 때문에 `test:core`·`test:host`가 차단되어 Sandbox 밖에서 실행했습니다. 격리된 임시 프로젝트·임시 `LOCALAPPDATA`/`APPDATA`·임시 VS Code 프로필만 사용했으며 시험 종료 시 시작한 Core PID를 정리했습니다.

### 시험별 확인 내용

| 파일 / 시험 | 종류 | 확인 내용 |
|---|---|---|
| `test/client.test.cjs` (9개) | 단위 | Windows/UNC/Unicode/Unix `projectKey` 공통 벡터 일치, `PHASE1_API_PROTOCOL_VERSION` `"1.0"`·`MAX_FRAME_BYTES`·`MAX_ARTIFACT_READ_BYTES`·`PROVIDER_EVENT_SCHEMA_VERSION` Rust 계약 일치, `scope.kind === "client"` 강제(`undefined`·`task-mcp` 거부), 분할 UTF-8·`journal.entry` 알림 상관 유지, `0.2`·불량·초과 프레임 차단, 시간 초과 및 오류 원문 비노출, 요청 상한·부분 프레임 종료 |
| `test/core.test.cjs` (11개) | 단위 | 인증·Degraded·연결 해제 후 서버 유지, 정체성 불일치·비`client` 범위 시 Core 미시작, 토큰 회전 재읽기, 늦은 Handshake 무시, 잘못된 토큰·상대 경로 거부, 6회 단절 복구, 5회 연속 실패 상한, 재연결 중 해제 안전성, 연결 유실·Heartbeat 실패 시 오래된 Health/정체성 제거 |
| `test/feed.test.cjs` (9개) | 단위 | `runs.subscribe` API `1.0` 느린 구독자 재구독·중복 제거·다른 구독 차단, 순서 유실·커서 유실 중단, 미지원 Schema/kind 거부, 응답과 같은 청크 재생·동시 구독 분리·지연 응답 해제 정리, `formatRunEvent` 도구·오류 출력 |
| `test/plans.test.cjs` (5개) | 단위 | `JournalFeed` 같은 청크 동기 바인딩·중복 제거·다른 구독 필터링, `PlanStore`의 `plans.inspect` → `journal.subscribe` 실시간 Task/Run 갱신과 `Control` 마스터 Turn(`master-turn-finished`·`master-turn-failed`) 로그, `cursor_expired` 및 `events_unavailable` 종료 시 자동 재조회·재구독, `workspaceState` Reload 복원과 `not_found` 정직 표시, `IdempotentAction` 작업별 새 키 및 재시도 동일 키 재사용 |
| `test/documents.test.cjs` (4개) | 단위 | `readArtifactAll` 다중 Base64 조각 UTF-8 복원, offset 불일치·빈 비EOF 조각 차단, `workspace-diff`·`diff` 산출물의 `diff` 언어·`.diff` 확장자 판별 및 바이너리 안내, `formatTaskDetail` 계약·입출력·산출물·Snapshot(전략 대체 포함)·Run·검증·승인·커서 출력 |
| `test/ui.test.cjs` (5개) | 단위 | Restricted Mode·빈 Workspace 차단, 다중 루트 선택·`Health` 노드(Core·Host·Provider·`rn: unavailable`), 반복 Health 갱신 시 전환만 로그, 비연결 시 오래된 Health·정체성·Plan 숨김, Fake API `1.0` 서버 대상 전체 UI 흐름(`createPlan`, `Plans → Tasks → Runs` 트리, `journal.entry` 실시간 반영, `sendPlanMessage` 실패 재시도 동일 멱등 키, `cancelPlan` 취소 보류/`cancelTask` 확인 후 접수, `inspectTask` Markdown 문서, `openArtifact` `workspace-diff` `diff` 언어, `listInterventions`+`interventions.answer` `unsupported_method` 안내, Reload 복원) |
| `test/live-core.cjs` (1개) | 실 Core 연동 | 실 `telos-weaver serve`(API `1.0`, `--policy` 없음) 시작·준비 대기·토큰 교체·`scope: client`·`health`(`persistence`·`scheduler`·`task-mcp`·`provider:*`), 잘못된 토큰(`unauthenticated`)·`0.2` 요청(`unsupported_protocol_version`), `plans.inspect`/`tasks.inspect`/`artifacts.read` `not_found`, `tasks.tool` `forbidden`, `runs.start` `unsupported_method`, `journal.subscribe(0)`+해제, `interventions.list`(빈 배열)·`interventions.answer`(`unsupported_method`)·`rn.status`(`available: false`)·`rn.send`(`unsupported_method`), 연결 해제 후 Core 생존·재연결 PID 재사용·Core 종료 시 상태 초기화 |
| `src/test/host.ts` (7개 항목) | VS Code Extension Host | 활성화 시 Core 미시작, Phase 1 명령 15종 등록 확인, `startCore`로 실 Phase 1 Core(API `1.0`, `client` 범위, `health=ok`) 인증, `rn.status` `unavailable`·`plans.inspect` `not_found`·`tasks.tool` `forbidden`(모델 호출 없음), `disconnect` 시 Health/RN/정체성 제거 및 Core 생존, `connect` 시 기존 PID 재사용, Extension Host 종료 후 Core 생존(`coreSurvivedHostExit=true`) |

## 5. 변경 요청

P0 구현을 막는 계약 변경 요청은 없습니다.

- (비차단 참고) 현재 API `1.0`에는 프로젝트에 저장된 Plan ID 목록을 돌려주는 `plans.list` 메서드가 없어, UI는 `context.workspaceState`에 알려진 Plan ID를 저장하고 외부에서 생성된 Plan은 `TelosWeaver: Plan 열기 (ID 입력)` 명령으로 추가합니다(UI-07). 향후 CLI 등으로 생성한 Plan을 ID 입력 없이 자동으로 목록에 띄우려면 `plans.list` 추가를 후속 변경 요청으로 검토할 수 있습니다.

## 6. 통합 담당 인계

- **커밋 및 병합(OD-14):** 이 Worktree(`D:\worktree\TelosWeaver\ph1-ext`, Branch `ph1/ext`)에는 커밋하지 않고 파일만 수정했습니다. 변경을 검토하신 뒤 `ph1/ext`에 커밋하고 배정표(`docs/phase-1/WORK_ALLOCATION.md`)의 `PH1-EXT` 행을 갱신해 주시기 바랍니다. Worktree 안 `target/` 디렉터리는 실 Core 시험용 로컬 빌드 산출물(`.gitignore` 대상)입니다.
- **Windows 재검증 명령:**
  ```powershell
  cargo build -p telos-core --bin telos-weaver --locked --offline
  cd extension
  npm test
  $env:TELOS_CORE_EXECUTABLE = "<저장소>\target\debug\telos-weaver.exe"
  npm run test:core
  $env:TELOS_VSCODE_EXECUTABLE = "$env:LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe"
  npm run test:host
  ```
- **Linux (`Psyki-NAS`, OD-20) 재검증 명령:** (비대화형 Shell에서는 nvm 초기화 필요)
  ```bash
  . ~/.nvm/nvm.sh
  cargo build --offline -p telos-core --bin telos-weaver --locked
  cd extension
  npm ci --ignore-scripts
  npm test
  TELOS_CORE_EXECUTABLE="$(pwd)/../target/debug/telos-weaver" npm run test:core
  ```
  `live-core.cjs`는 Unix 환경에서 Socket(`0600`)·토큰 파일(`0600`)·상태/런타임 디렉터리(`0700`)와 현재 UID 소유권을 자동으로 함께 검증합니다.
- **VS Code Remote SSH UI 확인(OD-23):** 통합 담당이 자동 조작할 수 없는 화면 경로이므로 H3 때 사용자가 아래 절차를 확인합니다.
  1. VS Code에서 `Psyki-NAS` Remote SSH로 저장소를 열고 `extension/`을 빌드(`npm run build`)한 뒤 Extension Development Host 또는 설치된 확장을 활성화합니다.
  2. `telosWeaver.corePath`에 원격 Linux `telos-weaver` 절대 경로를, `telosWeaver.hostId`에 원격 Host ID(예: `psyki-nas`)를 설정합니다.
  3. **TelosWeaver: Core 시작 / 연결** 실행 후 Explorer **TelosWeaver** 트리에서 `Health`(Core·Project·Host·Scope `client`·구성 요소·Provider·`rn: unavailable`)와 **TelosWeaver: 상태 새로 고침** 동작을 확인합니다.
  4. **TelosWeaver: 연결 해제 (Core 유지)** 뒤 원격 Core 프로세스가 살아 있고, 창 Reload 및 **TelosWeaver: Core 연결** 뒤 기존 PID와 `workspaceState`에 저장된 Plan 목록이 복원되는지 확인합니다(UI-07).

---

## 7. 후속 보강: RN 상태·오류·전송 UI (`ph1/extrn`, 2026-12-27)

통합 담당이 Core에 `rn.status`, `rn.send`, `core.health`의 `rn` 구성 요소를 연결한 뒤, H0 기준(`COMM-05`, `COMM-08`, `UI-10`, `DELEG-09`)에 맞춰 Extension의 RN 표시와 전송 명령을 보강했습니다.

| 항목 | 값 |
|---|---|
| 작업 Branch / Worktree | `ph1/extrn` / `D:\worktree\TelosWeaver\ph1-extrn` |
| 담당 | Antigravity CLI Conversation `3fcf8a0b-ebb8-4a72-aff0-b4ad635e6dc0` |
| 커밋 상태 | 통합 담당 검수 뒤 커밋 `a85a605` |

### 7.1 수정·추가 파일

- `extension/scripts/gen-types.mjs`: `ApiRnSendResult.schema.json`에서 `DeliveryReceiptStatus` 열거형(`receiptStatuses.ts`) 생성 추가
- `extension/src/client.ts`: 생성 타입(`ApiRnSendParams`, `ApiRnSendResult`, `receiptStatuses`) 기반 `rnSendResult` 검증 함수 및 `CoreClient.rnSend` 추가
- `extension/src/rnReceipts.ts`(새 파일): 메모리 전용 최근 전송 Receipt 저장소 `RnReceiptLog`(최대 20개, 중복 `messageId` 갱신), `formatRnSendSummary`(접수 `messageId`와 Receipt 상태·사유 분리, `"완료"` 미사용), `formatReceiptItem`(앞 8자·상태·사유, `"완료"` 미사용)
- `extension/src/tree.ts`: `rnDisplay` 보강(`available`일 때 상태·`rpcVersion`·짧은 `forkCommit`, tooltip에 `rpcVersion`·짧은 `forkCommit`/`upstreamCommit`·`hostId`·사유 표시, `degraded`를 정상과 구분되는 description으로 표시, `available: false`일 때 `rn.status.message` → Health `rn` component `detail` 순으로 사유 표시), TreeView `rn` 노드(`rn-root`) 하위에 최근 전송 Receipt(`rn-receipt`) 표시
- `extension/src/extension.ts`: 명령 `telos.rnSend` 추가(QuickInput으로 `hostId`, `provider`, `nativeSessionId`, `fingerprint`, 본문, TTL(초, 기본 300) 입력, 입력 단위 멱등 키 1회 생성 및 재시도 시 재사용, 접수/Receipt 분리 안내, RN 미가용 시 Core `unavailable` 오류 표시, 연결 해제 시 메모리 Receipt 정리)
- `extension/package.json`: `telos.rnSend`("Telos: RN 메시지 보내기") 명령 및 `telosRn` 컨텍스트 메뉴 등록
- `extension/src/test/host.ts`: `telos.rnSend` 명령 등록 확인 추가
- `extension/test/rn.test.cjs`(새 파일): `rnDisplay` 5종 경우(`ok`, `degraded`, `unavailable+message`, component `detail`만, 없음), `rnSendResult` 검증(7종 정상 상태 및 잘못된 상태 거부), `RnReceiptLog` 20개 상한 및 `"완료"` 미포함 포맷, `telos.rnSend` QuickInput·재시도 멱등 키·RN 노드 하위 Receipt·`unavailable` 오류 단위 시험 4개 추가
- `extension/test/live-core.cjs`: `rn.send` 실 Core 검증을 `client.rnSend`(4개 Endpoint 필드)와 `unavailable` 오류 기대값으로 갱신
- `extension/README.md`, `docs/phase-1/evidence/PH1-EXT/README.md`

### 7.2 시험 실행 상태 (2026-12-27, `ph1/extrn`)

| 명령 | 날짜 | OS/Host | 결과 | 비고 |
|---|---|---|---|---|
| `npm test` (`extension/`) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | 단위 47개(새 RN 시험 4개 포함) |
| `npm run test:core` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | 실 Core 1개. `rn.send`는 RN 미설정 Core에서 `unavailable` |
| `npm run test:host` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | 실 VS Code Extension Host 1개(확인 7개, `telos.rnSend` 등록 포함), 시험 뒤 남은 Core 프로세스 없음 |
| `npm test`, `npm run test:core` | 2026-12-27 | Linux x64 / Psyki-NAS | 통과 | 단위 47개, 실 Core 1개(준비 5,875ms, Health `rn:degraded`, `rn.available=false`) |

위 시험은 통합 담당이 실행했습니다. Antigravity 세션에서는 재개된 대화의 Shell 작업 폴더가 이전 병합 뒤 삭제된 `ph1-ext`로 고정되어 명령을 실행하지 못했습니다. 실제 RN에 연결한 상태의 화면(Receipt 목록·버전 tooltip)은 실제 VS Code 화면 확인(OD-23)으로 남습니다. Fake API 단위 시험과 Core 쪽 `phase1_api::rn_send_through_the_api_reaches_a_cli_mailbox_once`로 각 부분을 확인했습니다.

### 7.3 통합 담당 확인 명령 (`D:\worktree\TelosWeaver\ph1-extrn`)

```powershell
cd D:\worktree\TelosWeaver\ph1-extrn\extension
npm test
$env:TELOS_CORE_EXECUTABLE = "<빌드한 Core의 절대 경로>"
npm run test:core
$env:TELOS_VSCODE_EXECUTABLE = "$env:LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe"
npm run test:host
```

