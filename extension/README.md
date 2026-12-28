# TelosWeaver Extension — Phase 1

Phase 1 Local Core API `1.0`에 연결해 마스터 Plan 생성·대화·취소, Plans → Tasks → Runs 트리, Task 상세, Artifact/Diff 보기, Run 출력 구독, 사용자 개입 조회·응답, Core·Provider·RN Health를 제공하는 VS Code Workspace Extension입니다(Spec §17, H0 D12·D13). Core는 별도 프로세스이며 Extension을 닫아도 계속 실행됩니다. P0에서는 Webview 없이 VS Code 기본 명령·QuickInput·TreeView·OutputChannel·읽기 전용 가상 문서를 사용합니다.

## 준비

> Host 설정에 `[permissions]`가 있어야 Plan을 만들 수 있습니다. 없으면 추가할 항목을 알려 줍니다. 설정 예는 저장소 [README](../README.md#설정)에 있습니다. 마스터가 질문을 열면 알림의 **답하기**로 바로 답할 수 있고, 모든 작업이 끝난 뒤 "계획 완료"를 고르면 Plan이 끝납니다. Worker 작업이 끝나면 고친 파일을 원본 브랜치에 합칠지 묻습니다. **변경 내용 보기**로 Diff를 확인한 뒤 허용하면 로컬 Merge Commit이 만들어지고(push 안 함), 거부하면 결과는 `telos/ws-<Task ID>` 브랜치에 남습니다. 답하기 전에는 다음 작업이 시작되지 않습니다.

### 배포 파일로 설치

VS Code의 **Extensions: Install from VSIX...**로 `telos-weaver-<버전>.vsix`를 설치하고, 압축을 푼 Core의 절대 경로를 `telosWeaver.corePath`에 넣습니다. Remote SSH에서는 원격 쪽에 설치하고 `telosWeaver.hostId`도 지정합니다. 배포 파일은 [배포 절차](../docs/RELEASE.md)를 참고합니다.

### 직접 빌드

저장소 루트에서 Core를 빌드합니다.

```powershell
cargo build -p telos-core --bin telos-weaver --locked
```

Extension 폴더에서 의존성과 생성 타입·TypeScript를 준비합니다.

```powershell
npm ci --ignore-scripts
npm run build
```

개발 중에는 이 `extension` 폴더를 VS Code로 열고 **TelosWeaver Extension** 디버그 구성을 실행합니다(F5). `.vscode/launch.json`의 사전 작업이 Extension을 빌드합니다. Core 바이너리는 별도로 준비해야 합니다.

## 연결과 설정

**TelosWeaver: Core 실행 파일 선택**으로 빌드한 실행 파일을 지정합니다. 또는 사용자/Host 설정에 절대 경로를 넣습니다.

```json
{
  "telosWeaver.corePath": "D:/path/to/telos-weaver.exe",
  "telosWeaver.projectId": "",
  "telosWeaver.hostId": ""
}
```

- **Core 시작 / 연결:** 먼저 선택한 프로젝트의 기존 Core에 연결하고, 없으면 지정한 바이너리를 검증해 `--policy` 없이 Phase 1 Daemon(`telos-weaver serve`)으로 시작합니다. 시작 시 Provider CLI 탐지를 고려해 준비 대기는 기본 60초까지 허용합니다.
- **Core 연결:** 기존 Core에만 연결합니다. Core가 없으면 오류를 표시합니다.
- **연결 해제 (Core 유지):** 연결·Heartbeat·구독·재시도를 닫습니다. Core는 종료하지 않습니다.
- **상태 새로 고침:** `core.health`, `rn.status`, 등록된 Plan의 `plans.inspect`와 Journal 구독을 다시 조회합니다.
- **새 Plan 만들기 / Plan 열기:** 목표·제약(선택)·마스터 Provider/모델(선택)을 QuickInput으로 입력해 `plans.create`를 호출합니다. 등록된 Plan ID는 `workspaceState`에 보관되어 창을 다시 열면 자동으로 재조회·재구독합니다(UI-07).
- **Plan에 메시지 보내기 / Plan 취소 / Task 취소:** QuickInput과 취소 확인 대화상자를 거쳐 `plans.message`·`plans.cancel`·`tasks.cancel`을 호출합니다. 변경 요청마다 새 멱등 키를 생성하며, 일시 오류로 같은 작업을 다시 시도하면 같은 멱등 키를 재사용합니다.
- **Task 상세 보기:** `tasks.inspect` 결과를 읽기 전용 가상 문서(`telos-task:`)로 엽니다(UI-06). 계약, 입출력 산출물 Version, Snapshot, 실행·검증·승인 기록을 표시합니다.
- **Artifact / Diff 열기:** `artifacts.read`(512 KiB 이하 Base64 조각)를 끝까지 읽어 읽기 전용 가상 문서(`telos-artifact:`)로 엽니다. `workspace-diff` 및 `diff` 산출물은 `diff` 언어로 엽니다(UI-04, GIT-04).
- **Run 출력 구독:** `runs.subscribe`로 Run별 정규화 이벤트를 OutputChannel에 표시합니다(UI-02).
- **사용자 개입 목록 보기 / 응답:** `interventions.list`를 조회하고 응답 시 `interventions.answer`를 호출합니다(UI-03).
- **Telos: RN 메시지 보내기 (`telos.rnSend`):** QuickInput으로 Endpoint 4개 필드(`hostId`, `provider`, `nativeSessionId`, `fingerprint`), 메시지 본문, TTL(초, 기본 300)을 입력해 `rn.send`를 호출합니다. 입력 단위로 멱등 키를 한 번 생성해 재시도 때 재사용하며, 결과는 접수(`messageId`)와 전달 Receipt 상태·사유를 구분해 표시합니다(COMM-05, DELEG-09). 최근 전송 Receipt(최대 20개, 메모리만)는 TreeView의 `rn` 노드 아래에 표시합니다.
- **출력 보기:** 크기 상한(256 KiB, 한 줄 4096자)이 있는 OutputChannel을 엽니다. 마스터 Turn 결과(`Control` Journal 항목)와 Run 출력, 연결 상태 전환을 표시합니다.

Explorer의 **TelosWeaver** 패널은 연결되었을 때 `Health`(Core 정보·구성 요소·Provider·`rn` 상태/RPC 버전/Commit/비호환·Degraded 사유 및 최근 전송 Receipt)와 `Plans → Tasks → Runs` 트리를 표시합니다(UI-10, COMM-08). 연결이 끊기거나 오류 상태가 되면 이전 Health·Core 정보·라이브 Plan 상태·Receipt 목록을 숨기고 프로젝트 경로와 진단만 표시합니다.

API 토큰은 계약상 사용자 파일에서 읽어 `core.hello` 인증에만 사용하며 `scope.kind === "client"`를 확인합니다. 설정·로그·UI에는 저장하지 않습니다.

## 프로토콜과 제한

- 확장 버전은 `package.json`에서 읽어 `core.hello`의 `clientVersion`으로 보냅니다.
- Local Core API 버전 `1.0`(Phase 0 `0.2`와 비호환, H0 D13), UTF-8 NDJSON 한 줄 1 MiB, 대기 요청 32개, 요청/연결 기본 제한 5초, 새 Core 시작 준비 대기 기본 60초입니다.
- `plans.inspect`가 반환한 커서부터 `journal.subscribe`를 열어 `journal.entry` 알림으로 트리를 실시간 갱신합니다. `cursor_expired`나 예기치 않은 구독 종료 시 `plans.inspect` 후 다시 구독합니다.
- `plans.message`·`plans.cancel`·`tasks.cancel`·`rn.send`는 접수 상태와 실제 완료/전달 상태를 구분해 표시합니다. 어떤 RN Receipt 상태도 Task 완료로 표시하지 않으며, RN 미가용·비호환·Degraded 사유를 그대로 표시합니다.
- Extension의 새 Core 시작에는 자동 설치·다운로드·Cargo 빌드·정책 파일·권한 우회를 넣지 않습니다.

## 시험

```powershell
npm test
```

생성·TypeScript 빌드와 로컬 Socket 시험 대역·UI·Plan/Journal/문서 단위 시험을 실행합니다. 실제 Provider나 모델은 호출하지 않습니다.

실제 Phase 1 Core 및 설치된 VS Code를 사용하는 시험은 명시적으로 실행합니다(실제 모델 호출 없음).

```powershell
$env:TELOS_CORE_EXECUTABLE = '<빌드한 Core의 절대 경로>'
npm run test:core

$env:TELOS_VSCODE_EXECUTABLE = '<Code.exe의 절대 경로>'
npm run test:host
```

실제 시험은 임시 프로젝트·격리된 `LOCALAPPDATA`/`APPDATA`(Windows) 또는 `XDG_STATE_HOME`/`XDG_CONFIG_HOME`/`XDG_RUNTIME_DIR`(Linux)와 별도 VS Code 프로필·확장 디렉터리를 사용합니다. 계약 원본은 `../schemas/`와 `../crates/schema/src/api.rs`이며, 생성물은 직접 편집하거나 커밋하지 않습니다. 검증 증거는 [PH1-EXT 기록](../docs/phase-1/evidence/PH1-EXT/README.md)을 참고합니다.
