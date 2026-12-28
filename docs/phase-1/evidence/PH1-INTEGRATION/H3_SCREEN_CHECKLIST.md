# H3 화면 확인 점검표 (OD-23)

자동 시험으로 판정할 수 없는 실제 VS Code 화면과 Remote SSH 확인 항목입니다. 사용자가 직접 보고, 각 표의 "결과" 칸에 `통과`·`실패`와 본 내용을 적어 주십시오. 실패하면 화면에 보인 문구를 그대로 적어 주시면 됩니다. 결과를 받으면 통합 담당이 [H0 대조표](../../H0_ACCEPTANCE_MAP.md)와 [H3 보고](H3_REPORT.md)에 반영합니다.

- 기준: master `3071471` 이후. 대조표 105행 중 이 문서의 대상은 15행입니다(미검증 6행, 화면 확인만 남은 부분 9행).
- 환경 표기: **W**는 Windows 로컬(Psyki-HOME), **R**은 VS Code Remote SSH로 연 Psyki-NAS입니다. 행마다 필요한 환경을 적었습니다.
- 소요: W 전체 약 30분, R은 W에서 확인한 순서를 짧게 다시 밟습니다(약 15분). 모델은 `haiku`라 사용량이 적습니다.

> **2026-12-28: 시작할 수 있습니다.** Plan이 Worker까지 진행되지 않던 문제(SB-29~32)를 고쳤고, 결과를 원본에 합치는 단계(SB-33)도 넣었습니다. 최신 `master`로 Core와 확장을 다시 빌드하고 §0.2의 Host 설정을 확인한 뒤 시작해 주십시오. Draft Release `0.1.0`은 쓰지 마십시오.

## 0. 준비

### 0.1 Core와 확장 빌드

| 단계 | W | R (Remote SSH 창의 터미널) |
|---|---|---|
| Core 빌드 | 저장소에서 `cargo build --release -p telos-core` | 같은 명령(`--offline` 필요할 수 있음) |
| 확장 빌드 | `cd extension && npm ci && npm run build` | 같음 |
| 확장 실행 | VS Code에서 `extension/` 폴더를 열고 **F5**(Extension Development Host). 새 창이 뜨면 그 창에서 아래 시험 폴더를 엽니다 | Remote SSH 창에서 `extension/`을 열고 **F5**. Remote에서 뜨는 개발 창에서 시험 폴더를 엽니다 |
| 확장 설정 | `telosWeaver.corePath` = `<저장소>\target\release\telos-weaver.exe`의 절대 경로 | `telosWeaver.corePath` = 원격 `telos-weaver` 절대 경로, `telosWeaver.hostId` = `psyki-nas` |

### 0.2 시험 폴더

저장소 밖에 Git 저장소 하나를 만듭니다. Worker가 그 안의 Git Worktree에서 파일을 고칩니다.

```text
mkdir telos-screen && cd telos-screen && git init -b master
printf 'def add(a, b):\n    return a - b\n' > calc.py
git add . && git commit -m init
```

시험 폴더에 `.telos-weaver/config.toml`을 만들어 모델을 작게 고정합니다.

```toml
[master]
provider = "claude"
model = "haiku"
role = "master"

[providers.claude]
models = ["haiku"]
```

Host 설정은 이미 들어 있습니다. W `%APPDATA%\telos-weaver\config.toml`에는 `rnExecutable`(OD-43), R `~/.config/telos-weaver/config.toml`에는 `rnExecutable`과 `[providers.agy] vscodeListing = "hidden"`(OD-42)이 있습니다.

Host 설정에는 아래 권한도 필요합니다. W에는 2026-12-28에 넣었습니다. R에는 아직 없으므로 파일 끝에 추가합니다. `hostIds`는 W `windows-local`, R `psyki-nas`입니다(확장의 `telosWeaver.hostId`와 같은 값). 권한은 프로젝트 설정이 아니라 Host 설정에 있어야 합니다.

```toml
[permissions]
providers = ["claude", "codex", "agy"]
hostIds = ["windows-local"]
workspaceModes = ["none", "git-worktree"]
writableWorkspaceIds = []
commands = []
network = false
masterApprovableActions = []
```

### 0.3 시험 Plan

1. **TelosWeaver: Core 시작 / 연결**
2. **TelosWeaver: 새 Plan 만들기**, 목표: `calc.py의 add 함수 버그를 고쳐 주세요. 고치기 전에 반환값을 정수로 할지 실수로 할지 저에게 한 번 물어봐 주세요.`
   - 마지막 문장은 질문(UI-03)이 생기게 하려는 것입니다. 마스터가 묻지 않으면 3번 단계에서 **TelosWeaver: Plan에 메시지 보내기**로 "진행 전에 정수/실수를 저에게 물어보세요"를 보냅니다.
3. 진행하면서 아래 표를 확인합니다. 답한 뒤에는 따로 메시지를 보내지 않아도 이어서 진행합니다. Worker Task가 끝나면 변경을 원본에 합칠지 묻는 알림이 나옵니다. **변경 내용 보기**로 Diff를 연 뒤 **허용**을 고르면 이어서 진행하고, 답하지 않으면 기다립니다. 작업이 모두 끝나면 마지막 질문에 "계획 완료" 선택지가 나옵니다. UI-03의 취소를 먼저 해 보려면 그 질문은 남겨 둡니다.

## 1. W 확인 (Windows)

| ID | 할 일 | 기대 화면 | 결과 |
|---|---|---|---|
| UI-01 | Explorer의 **TelosWeaver** 트리를 펼칩니다 | `Health`에 Core 버전·Project·Host(`windows-local` 등)·Scope `client`·`persistence`·`scheduler`·`task-mcp`·`provider:claude/codex/agy`·`rn`이 보이고, `Plans` 아래 Plan → Task가 보입니다. Task에 역할(master/worker)·상태·`claude/haiku`·Host가 표시됩니다 | |
| UI-02 | Task의 Run 노드에서 **TelosWeaver: Run 출력 구독**, 그다음 **TelosWeaver: 출력 보기** | 출력 창에 그 Run의 텍스트, 도구 호출(예: `Edit`, `mcp__telos__report_task_result`), 오류가 있으면 오류가 순서대로 나옵니다. 마스터 Turn 끝(`master-turn-finished`)도 한국어로 나옵니다 | |
| UI-03 | 질문이 생기면 **TelosWeaver: 사용자 개입 목록 보기** → **사용자 개입 응답**으로 "정수"라고 답합니다. 끝난 뒤 다른 Task 하나에서 **TelosWeaver: Task 취소**도 해 봅니다(진행 중인 Task가 없으면 새 Plan으로) | 목록에 `[질문] …`이 보이고, 답한 뒤 목록에서 사라지며 Plan이 계속 진행합니다. 취소한 Task는 `cancelled` 또는 `cancelling`→`cancelled`로 바뀝니다. Worker Task가 끝나면 합치기 승인(`[승인] …`)이 나오고 Diff를 본 뒤 허용/거부를 고를 수 있습니다. 허용하면 시험 폴더의 `git log`에 Merge Commit이 생기고 `calc.py`가 고쳐져 있습니다. 진행하는 동안 콘솔 창이 깜빡이지 않아야 합니다 | |
| UI-04 · GIT-04 | Worker Task가 끝난 뒤 **TelosWeaver: Artifact / Diff 열기**에서 `workspace-diff`를 고릅니다 | 읽기 전용 편집기가 `diff` 강조로 열리고 `calc.py`의 `- return a - b` / `+ return a + b`가 보입니다. 다른 Artifact(보고 등)는 일반 텍스트로 열립니다 | |
| UI-06 | 같은 Task에서 **TelosWeaver: Task 상세 보기** | 읽기 전용 Markdown 문서에 기본 정보, 계약(목표·입출력·Workspace), 산출물 Version, Run 목록, Context Snapshot, 검증 기록이 보입니다 | |
| DELEG-03 | Worker가 진행 중일 때 트리의 Task 상태와 상세 문서의 상태를 비교하고, 그 Task를 취소합니다 | 트리·상세 문서·출력 창의 상태가 같고, 취소 뒤 세 곳 모두 취소 상태로 바뀝니다(새로 고침 없이 또는 **상태 새로 고침** 한 번으로) | |
| AGENT-05 | Claude Code 확장의 대화 목록(사이드바 과거 대화)을 엽니다 | Telos가 실행한 Worker 대화가 목록에 보입니다(`listed`). 그 대화를 Claude 확장에서 이어 쓰지 말고 보기만 합니다 | |
| UI-07 | 창 Reload(**Developer: Reload Window**) 뒤 **TelosWeaver: Core 연결** | 같은 Plan·Task·상태가 다시 보이고, 출력 구독을 다시 걸 수 있습니다 | |
| UI-10 | `Health`의 `rn` 노드에 마우스를 올립니다 | `rn`이 `ok`이고 tooltip에 RPC 버전 `0.1`, Fork Commit, Upstream Commit, Host가 보입니다 | |
| COMM-05 | **Telos: RN 메시지 보내기**로 아무 대상에게 짧은 메시지를 보냅니다(대상이 없으면 받는 쪽이 없어도 됩니다) | 먼저 접수(messageId)가 나오고, `rn` 노드 아래 최근 Receipt에 `queued`/`delivered`/`expired` 중 하나가 따로 보입니다. "완료"라는 표시는 없어야 합니다 | |
| COMM-08 | 작업 관리자에서 Core가 띄운 `telos-rn.exe`(Core의 하위 프로세스)를 끝낸 뒤 **상태 새로 고침** | `rn`이 `degraded` 또는 `unavailable`로 바뀌고 사유가 보입니다. Plan·Task 표시는 그대로입니다. Core가 RN을 곧바로 다시 띄워 `ok`로 돌아오면 그 사실을 적어 주십시오 | |
| OPS-01 | **TelosWeaver: 연결 해제 (Core 유지)** 뒤 작업 관리자에서 `telos-weaver.exe` 확인, 다시 **Core 연결**. 그다음 두 번째 VS Code 창에서 같은 시험 폴더를 열고 **Core 시작 / 연결** | 해제 뒤에도 Core가 살아 있고, 재연결하면 같은 PID에 붙습니다. 두 번째 창이 같은 프로젝트로 Core를 하나 더 돌리지 않습니다. 기존 Core에 붙거나, 이미 사용 중이라는 안내가 나와야 합니다(같은 프로젝트에 Scheduler 하나). 두 번째 Core가 함께 떠 있으면 실패입니다 | |
| SESS-03 · E2E-07 | 진행 중인 Plan이 있을 때 VS Code 창을 모두 닫고 다시 열어 **Core 연결**. 이어서 작업 관리자에서 `telos-weaver.exe`를 끝내고 **Core 시작 / 연결** | 창을 닫았다 열어도 결과·상태가 남아 있습니다. Core를 끝낸 뒤 다시 시작하면 끝난 Task의 결과는 그대로이고, 끝나지 않은 Run은 `interrupted`·재조정 대기처럼 보류 상태로 보입니다(멋대로 완료되지 않음) | |

## 2. R 확인 (Remote SSH, Psyki-NAS)

W와 같은 시험 폴더·설정을 NAS에 만들고 0.3을 다시 실행합니다. 아래 행만 확인합니다.

| ID | 할 일 | 기대 화면 | 결과 |
|---|---|---|---|
| UI-01 | 트리 펼치기 | `Health`의 Host가 `psyki-nas`, Provider 셋과 `rn`이 보임 | |
| UI-02 | Run 출력 구독 | W와 같음 | |
| UI-03 | 질문 응답, Task 취소 | W와 같음 | |
| UI-04 | `workspace-diff` 열기 | W와 같음 | |
| UI-07 | Reload 뒤 Core 연결 | W와 같음 | |
| AGENT-05 | Claude Code 확장의 대화 목록. 마스터를 Agy로 바꾸려면 시험 폴더 설정의 `[master] provider = "agy"`, `model = "gemini-4-carbon-low"` | Claude Worker 대화는 목록에 보입니다. Agy Worker 대화는 Antigravity 확장 목록에 **보이지 않아야** 합니다(R은 `hidden`, OD-42. W `listed`라도 Agy 1.6.4 헤드리스 대화는 목록에서 빠짐, OD-44) | |
| COMM-05 | RN 메시지 보내기 | W와 같음 | |
| OPS-01 | 연결 해제 뒤 터미널에서 `pgrep -a telos-weaver`, 재연결 | Core가 살아 있고 같은 PID에 붙음 | |
| SESS-03 · E2E-07 | Remote 창 닫았다 다시 열기, 이어서 `pkill -f 'telos-weaver'` 뒤 Core 시작 | W와 같음 | |

## 3. 끝난 뒤

- 시험 폴더는 지워도 됩니다. Telos가 만든 시험 세션(Claude 확장 대화 목록의 Worker 대화)은 결과를 알려 주시면 통합 담당이 정리합니다.
- 이 문서의 결과를 받아 15행을 판정한 뒤 H3 확정을 요청드립니다.
