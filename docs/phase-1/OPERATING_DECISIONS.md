# Phase 1 진행 결정

| 항목 | 값 |
|---|---|
| 작성 | PH1-INTEGRATION (`claude-opus-5.5/session-c9336d2c`), 2026-12-27 |
| 근거 | 사용자 지시(2026-12-27): "Phase 1 완성. Codex와 Antigravity는 직접 CLI로 해당 폴더 안에서 세션이 남게 실행. Psyki-NAS 사용. 그 외에는 권장대로 결정하되 별도 문서로 남겨 나중에 바꿀 수 있게" |
| 관계 | 배정의 단일 원본은 [배정표](WORK_ALLOCATION.md)입니다. 이 문서는 배정표 §6(환경·운영 결정)이 가리키는 Phase 1 진행 방식의 상세이며, 요구사항·Spec·H0 결정(D1~D15)을 바꾸지 않습니다 |

## 바꾸는 방법

각 결정은 사용자가 언제든 바꿀 수 있습니다. 바꾸면 해당 행의 "결정"을 고치고 "상태"를 `변경(날짜)`로 적은 뒤, 아래 변경 기록에 한 줄을 남깁니다. 이미 진행 중인 작업에 영향이 있으면 배정표 §7에도 기록합니다. "사용자 지정" 표시가 없는 행은 통합 담당의 권장안이며 사용자 확인을 받지 않은 것입니다.

## 1. 담당 배정

| ID | 항목 | 결정 | 출처 | 상태 |
|---|---|---|---|---|
| OD-01 | PH1-CODEX | Codex CLI에 맡깁니다. 통합 담당이 CLI를 직접 실행합니다 | 사용자 지정 | 적용 |
| OD-02 | PH1-AGY | Antigravity CLI(`agy`)에 맡깁니다. 통합 담당이 CLI를 직접 실행합니다 | 사용자 지정 | 적용 |
| OD-03 | PH1-CONFIG, PH1-RN | PH1-CODEX를 마친 뒤 같은 방식으로 Codex CLI에 맡깁니다. 두 작업은 계약만 쓰고 다른 미완 작업에 기대지 않아 위임하기 쉽습니다 | 권장안 | 적용 |
| OD-04 | PH1-ARTIFACT, PH1-WORKSPACE, PH1-CONTEXT, PH1-HOST, PH1-MASTER, PH1-MCP | 통합 담당이 직접 합니다. 순서는 ARTIFACT → WORKSPACE → HOST·MASTER(H1) → CONTEXT → MCP·VALIDATION → EXT였습니다. H1 경로와 Core 모듈 사이의 연결이 많아 한 담당이 맡는 편이 통합 비용이 작습니다 | 권장안 | 변경(2026-12-27, PH1-VALIDATION을 OD-06, PH1-EXT를 OD-07로 이동) |
| OD-06 | PH1-VALIDATION | Antigravity CLI에 맡깁니다(OD-13 방식). H1 뒤 남은 작업을 나눠 진행하려는 것입니다. 다른 모듈과 연결이 적고(Store·Scheduler·Artifact·Workspace·Config의 공개 인터페이스만 씀) Provider 실행이 필요 없어 위임하기 쉽습니다. Codex는 PH1-RN에 쓰고 있고 사용량 한도가 공유되므로 고르지 않았습니다 | 권장안 | 적용 |
| OD-07 | PH1-EXT | Antigravity CLI에 맡깁니다(OD-13 방식). Core API `1.0` 병합 뒤 Extension만 고치는 작업이라 Core와 겹치지 않고, 통합 담당은 그동안 승인·개입 연결과 마스터 나머지 kind를 진행합니다. 실제 Core 시험에서 `plans.create`·`plans.message`는 쓰지 않게 했습니다(실제 Provider 호출 방지) | 권장안 | 적용 |
| OD-05 | 서브 에이전트 | 쓰지 않습니다. 사용자가 요청하면 다시 판단합니다 | 기존 사용자 원칙 | 적용 |

## 2. 위임 CLI 실행 방식

| ID | 항목 | 결정 | 출처 | 상태 |
|---|---|---|---|---|
| OD-10 | 작업 위치 | 작업마다 `D:\worktree\TelosWeaver\ph1-<작업>` Worktree와 `ph1/<작업>` Branch를 쓰고, CLI는 그 Worktree를 작업 폴더로 실행합니다. 대표 저장소 작업 트리에서는 실행하지 않습니다 | 착수 지시 §1 | 적용 |
| OD-11 | 세션 보존 | 위임 작업의 세션은 지우거나 Archive하지 않고 남깁니다. Codex는 App Server Thread(`source: vscode`), Antigravity는 `--app_data_dir=antigravity --project TelosWeaver`로 실행해 VS Code 확장 목록에 나오게 합니다([CLI 세션 표시 문서](../AGENT_CLI_VSCODE_SESSIONS.md) A3·C3). 병합 때 지우는 대상은 Adapter 실환경 시험이 만든 시험 세션과 환경 점검 세션뿐입니다 | 사용자 지정 | 적용 |
| OD-12 | Codex 실행 | `codex app-server`를 [참고 클라이언트](../phase-0/evidence/PH0-CODEX/req022_app_server.py)로 실행합니다. 확장에 딸린 CLI, 사용자 기본 모델(현재 `gpt-6.3-astra`), effort `high`를 씁니다. `workspace-write` Sandbox, 네트워크 꺼짐, 승인 정책 `never`, 사용자 MCP 서버는 끕니다. 첫 Turn 뒤 후속 지시는 같은 Thread에 `--resume <ID>`로 보냅니다. VS Code 확장이 그 Thread를 열고 있어 Resume가 거부되면("active writer") `--fork <ID>`로 새 Thread를 만들어 보내고 배정표에 Fork ID를 적습니다. 사용량 한도로 Turn이 중단되면 재설정 시각 뒤 같은 Thread를 이어 갑니다. 그동안 담당을 바꾸지 않습니다 | 권장안 | 적용 |
| OD-13 | Antigravity 실행 | `~\.gemini\bin\agy.exe`를 `--mode auto`, `--disable-slash-commands`, stream-json 입출력, 모델 `gemini-4-neon-high`로 실행합니다. 후속 지시는 `--conversation <ID>`로 보냅니다. Antigravity Shell에서 `rust-lld`가 Windows SDK를 찾지 못하므로, 실행 전에 `vcvars64.bat`에서 얻은 `LIB`·`LIBPATH`·`INCLUDE`를 프로세스 환경에 넣습니다(2026-12-27 점검) | 권장안 | 적용 |
| OD-14 | 커밋 | 위임받은 CLI는 파일만 고치고 커밋하지 않습니다. Codex Sandbox는 대표 저장소 `.git` 쓰기를 막으므로 Worktree에서 커밋할 수 없습니다(2026-12-27 점검). 두 Provider를 같은 방식으로 맞춥니다. 통합 담당이 변경을 검토하고 그 작업 Branch에 `Co-authored-by` 표시와 함께 커밋합니다. 배정표의 착수·완료 기록도 통합 담당이 적습니다 | 권장안 | 적용 |
| OD-15 | 지시 내용 | 착수 지시 §1·§3의 자기 절, Spec §19.6, 배정표, AGENTS.md를 읽게 하고 독점 경로만 수정하게 합니다. 계약 변경이 필요하면 코드를 바꾸지 말고 요청 초안을 증거 문서에 적고 멈추게 합니다 | 착수 지시 §1 | 적용 |

## 3. 환경·시험

| ID | 항목 | 결정 | 출처 | 상태 |
|---|---|---|---|---|
| OD-20 | Linux Host | `Psyki-NAS`(SSH 별칭, Windows OpenSSH와 Bitwarden SSH Agent, 사용자 `gth1919`)를 씁니다. Rust는 로그인 Shell의 `~/.cargo/bin`에 있습니다. Node는 nvm으로 설치돼 있어 비대화형 Shell에서는 `. ~/.nvm/nvm.sh`를 먼저 실행합니다. 시험용 Worktree는 `~/tw-<작업>`에 두고 병합 뒤 지웁니다 | 사용자 지정 | 적용 |
| OD-21 | Linux 공용 Clone | 통합 담당이 `~/TelosWeaver`를 다시 만들고, 대표 저장소의 로컬 Commit을 SSH로 직접 보냅니다. GitHub push를 거치지 않습니다 | 권장안 | 적용 |
| OD-22 | 실환경 시험 | H1·H2·H3과 Provider 실환경 시험은 매번 묻지 않고 실행합니다. 가벼운 시험 모델(H0 D10)과 저장소 밖 일회용 폴더만 쓰고, 사용량 한도에 걸리면 기다렸다가 다시 실행합니다 | 권장안 | 적용 |
| OD-23 | Remote SSH 화면 경로 | VS Code Remote SSH 화면 조작은 통합 담당이 할 수 없습니다. SSH 명령 실행 증거는 통합 담당이 모으고, 화면 경로 확인 항목은 H3 보고에서 사용자 확인 항목으로 따로 적습니다 | 권장안 | 적용 |
| OD-24 | CI | 처음에는 기존 결정(보류)을 유지했고, 2026-12-28 사용자 요청으로 도입했습니다. 내용은 OD-45 | 사용자 결정 | 변경(2026-12-28) |
| OD-25 | GitHub push | 사용자가 요청할 때만 합니다 | 기존 사용자 원칙 | 적용 |
| OD-26 | 게이트 판정 | H1·H2는 통합 담당이 판정해 배정표에 기록합니다. H3은 통합 담당이 근거를 모아 보고하고 사용자가 확정합니다(Spec §19.6.5) | Spec | 적용 |

## 4. 실행 기본값

설정 계약(§13.1)에 아직 키가 없는 Provider 실행 조건과 시험 구성입니다. 설정 키를 추가하면 그 값이 이 기본값을 대신합니다.

| ID | 항목 | 결정 | 출처 | 상태 |
|---|---|---|---|---|
| OD-30 | Provider 실행 기본값 | `execution::LaunchDefaults`. Claude: 쓰기 Run `acceptEdits`, 허용 도구 `Read·Write·Edit·Glob·Grep`, 막는 도구 `Bash·WebFetch·WebSearch`, `settingSources=user`. 읽기 전용·마스터 Run은 `default`이며 쓰기 도구를 막고 마스터는 도구 없음. Codex: `effort=medium`, 쓰기 Run `workspace-write`, 읽기·마스터 `read-only`, 실행 중 승인 거부, Run 제한 30분. Antigravity: 쓰기 Run `accept-edits`, 읽기·마스터는 CLI 기본(검토 요청), 승인된 폴더를 `--add-dir`로 지정. 모델은 Task가 정하지 않으면 설정의 `providers.<id>.models` 첫 항목(마스터는 `master.model`) | 권장안(Phase 0 실환경 시험의 값) | 적용 |
| OD-31 | 기본 예산 Profile | 설정에 `budgetProfiles`가 없으면 `default` 하나를 씁니다: 제어 한도 `ControlLimits::default()`(Provider 동시 1, 위임 깊이 3, Plan Task 32, 실행 재시도 1, 재작업 2), Run 1800초, 대기 3600초, 비용 상한 없음 | 권장안 | 적용 |
| OD-32 | H1 시험 구성 | 마스터와 Worker 모두 Claude `haiku`(H0 D6 기본 마스터 Provider, D10 가벼운 모델). `TELOS_H1_PROVIDER`·`TELOS_H1_MODEL`로 바꿉니다. 재시작 B의 미완 Run은 마스터 대신 Core(`Actor::User`)가 시작해 시점을 고정합니다 | 권장안 | 적용 |
| OD-33 | Phase 1 Daemon 구성 | `telos-weaver serve`는 `--policy`가 없으면 Phase 1 Daemon(API `1.0`), 있으면 Phase 0 구성. Worker 기본 틀은 마스터와 같은 Provider의 `providers.<id>.models` 첫 모델, 출력 하나(`answer`, 텍스트), Git 저장소면 Task별 Git Worktree 쓰기·`workspace-write`, 아니면 Workspace 없음·`read-only`, Turn 제한 1800초. Task MCP 자격은 상태 디렉터리 `task-mcp/`에 Run마다 파일 하나, Core 재시작 뒤 이어 쓰지 않음. 시작 때 세 Provider CLI를 동시에 탐지 | 권장안 | 적용(`6f04d88`) |
| OD-34 | 마스터 제어 Turn과 동시 실행 상한 | 마스터 제어 Turn(`role: master`)은 Provider 동시 실행 수에 세지 않고 대기열에도 넣지 않습니다. 기본 상한 1(OD-31)에서 마스터와 Worker가 같은 Provider를 쓰면 Worker가 승인·자식을 기다리는 동안 마스터가 판단하지 못했기 때문입니다(§13.2 제어용 여유). Worker끼리는 상한을 지킵니다. 마스터 Turn은 Plan마다 한 번에 하나입니다 | 권장안 | 적용(`a14d280`) |
| OD-35 | Provider 승인 요청의 기한과 마스터 알림 | 응답 기한은 요청을 받은 때부터 30분(`DEFAULT_APPROVAL_TIMEOUT`, `Phase1Options::approval_timeout`으로 바꿈)이고 지나면 거부합니다. Provider 프로세스가 답을 기다리며 오래 멈추지 않게 하면서 사용자가 자리를 비운 짧은 시간은 견디는 값입니다. 마스터 Turn 자동 시작은 현재 정책의 `masterApprovableActions`에 있는 행위일 때만 합니다. 사용자 전용 요청은 마스터가 답할 수 없어 Turn을 쓰지 않고 개입 목록으로만 알립니다 | 권장안 | 적용(SB-27) |
| OD-36 | Claude 실행 중 승인 기본값 | `LaunchDefaults.claude_live_approval`은 기본 끔입니다. 켜면 Claude 쓰기 Run을 `--permission-prompt-tool stdio`로 시작해 허용·차단 목록(OD-30) 밖의 도구 요청을 승인 요청으로 받습니다(§4.3). 끈 채로 두는 이유는 OD-30의 차단 목록이 이미 위험 도구를 막고, 켜면 사용자가 자리를 비운 동안 Run이 기한(OD-35)까지 멈춰 있기 때문입니다. H3 E2E-14는 켠 설정으로 확인합니다 | 권장안 | 적용(`ph1/e2e`) |
| OD-37 | 비밀정보 마스킹 범위와 형식 | 대상은 Provider 이벤트와 검증 명령 로그(저장 전)입니다. Worker 출력 Artifact는 작업 결과라 가리지 않습니다. 알려진 값(살아 있는 Task MCP 토큰)은 값 그대로, 흔한 형식(API 키 접두사·`Bearer`·PEM 개인 키·비밀 이름 대입)은 모양으로 찾아 `[masked:<종류>]`로 바꿉니다. 64자리 16진수처럼 Digest와 같은 모양은 모양만으로 가리지 않습니다(Commit·Digest 오탐 방지). 형식 목록은 `execution::mask`에 있고 늘릴 수 있습니다 | 권장안 | 적용(`ph1/safe04`) |
| OD-38 | Codex Task MCP 호출 승인 | Core가 Run에 주입한 Task MCP 서버 하나에만 Codex 설정 `default_tools_approval_mode = "approve"`를 줍니다. Codex CLI 0.180부터 MCP 도구 호출마다 승인을 묻고, Phase 1의 Codex 승인 기본값(`CodexApprovals::Deny`)이 이를 모두 거부해 Task MCP를 쓸 수 없었습니다. Task MCP 호출은 Core가 Run별 자격·범위·멱등 키로 검사하므로 Provider 승인을 한 번 더 받지 않습니다. Claude의 `mcp__<서버>` 허용과 같은 정책입니다. 사용자 MCP 서버는 지금처럼 끕니다. 승인을 받게 하려면 이 값을 빼고 Codex 실행 중 승인(`CodexApprovals::Prompt`)을 켜면 됩니다 | 권장안 | 적용 |
| OD-39 | 마스터 입력의 Worker 보고 | 마스터 Turn 입력에 Task마다 Worker의 `report_task_result` 요약(2000자까지)과 미해결 항목(10개, 각 500자까지)을 넣습니다. 출력 이름·Version만 주던 기존 입력으로는 Worker가 보고한 누락·상충을 마스터가 알 수 없어 질문 경로(E2E-02)가 이어지지 않았습니다. 본문 전체가 아니라 요약만 넣는 이유는 마스터 입력 크기와, Worker 출력 속 지시가 마스터 결정으로 넘어가는 위험(SAFE-09)을 줄이기 위해서입니다. 프롬프트는 이 내용을 자료로 표시합니다. 길이 상한은 `master/plan.rs`의 `REPORT_*` 상수로 바꿉니다 | 권장안 | 적용 |
| OD-40 | RN 설치를 맡는 명령 | Phase 1의 RN MCP·Hook 설치·제거는 사용자가 직접 실행하는 독립 도구 `telos-rn setup`(`--dry-run`·`--remove`)이 맡습니다. Core(`telos-weaver`)에는 설치 명령을 두지 않고 Core가 RN 설치를 대신 호출하지도 않습니다. Task MCP는 Adapter가 Run마다 주입하고 사용자 설정 파일에 쓰지 않습니다. 이유: Spec §13.1은 RN의 에이전트 설정 변경을 사용자가 명시적으로 실행할 때만 적용하게 하고, 현 ConfigService는 Hook 배열 안의 그룹을 다루지 못해 Hook이 필요한 에이전트를 Core 경로로 설치하면 MCP와 Hook이 다른 소유 기록으로 갈라집니다. 같은 항목을 두 설치 도구가 관리하지 않는다는 v1.5.24 원칙도 지킵니다. CFG-03·E2E-09는 `telos-rn setup` 경로(소유 기록·Backup·Diff·복원, 실제 Fork 실행 파일, 격리 Home)로 판정합니다. 나중에 Core 명령으로 옮기려면 ConfigService에 배열 그룹 편집을 추가하고 Fork의 `setup/setup.json` 기록을 Core `installed.json`으로 이관해야 합니다 | 권장안 | 적용 |
| OD-41 | Windows Provider 정상 종료 수단 | Windows에서 취소·Timeout의 정상 종료 요청은 stdin 닫기(EOF)뿐이고, 유예 뒤 Job Object를 종료합니다. 결과는 `TerminatedOnRequest`(유예 안 종료)와 `Killed`(강제 종료), 자식 회수 여부로 구분해 남깁니다. `CTRL_BREAK`를 쓰지 않는 이유: Provider는 `CREATE_NO_WINDOW`로 각자 숨은 콘솔을 받아 Core의 콘솔 이벤트가 닿지 않고, 대상 콘솔에 붙는 `AttachConsole`은 프로세스 전체 상태를 바꿔 여러 Run을 감독하는 Core에서 경합합니다. SB-12는 제한으로 유지합니다. 바꾸려면 Provider를 Core와 콘솔을 공유하는 새 프로세스 그룹으로 띄우는 실행 방식 변경이 필요합니다 | 권장안 | 적용 |
| OD-42 | Linux Remote SSH의 Antigravity 데이터 폴더 | Psyki-NAS처럼 VS Code Remote SSH로 쓰는 Linux Host에서는 Host 설정에 `[providers.agy]` `vscodeListing = "hidden"`을 둡니다. 그 환경의 Antigravity 확장은 로그인 토큰을 클라이언트 쪽에 두고, 파일 토큰은 사용자가 CLI로 로그인한 `~/.gemini/antigravity-cli`에만 있기 때문입니다(Spec AGY-DATA-02). 기본 `listed`로는 Agy Run이 `authentication`으로 실패했습니다(2026-12-27 E2E-01 L 1차). 대가는 Worker 대화가 확장 목록에 보이지 않는 것입니다(DEC-08 표시 포기, 조회는 Core 기록으로). Windows 로컬은 `listed` 그대로입니다. 확장이 Remote에서도 파일 토큰을 쓰게 되면 `listed`로 되돌립니다 | 권장안 | 적용(Daemon이 설정을 따르게 고침. 2026-12-27 사용자 지시로 Psyki-NAS `~/.config/telos-weaver/config.toml`에 설정을 새로 만듦, 되돌리려면 그 파일의 `[providers.agy]` 항목을 지움) |
| OD-43 | RN 실제 설치 위치와 Core 연결 | 사용자 승인(2026-12-27)으로 Windows·Psyki-NAS 실제 사용자 설정에 RN을 설치합니다. 실행 파일은 빌드 폴더가 아닌 고정 위치에 둡니다: Windows `%LOCALAPPDATA%\telos-weaver\bin\telos-rn.exe`, Linux `~/.local/share/telos-weaver/bin/telos-rn`. `telos-rn setup`은 실행한 실행 파일의 경로를 에이전트 설정에 적으므로, 다시 빌드해도 경로가 바뀌지 않게 하려는 것입니다. `setup`은 찾은 에이전트 전부에 설치하므로 Claude Code·Codex 외에 Gemini CLI(`~/.gemini/settings.json`)·Copilot CLI에도 들어갔습니다. Antigravity는 이 파일을 읽지 않아 연결되지 않습니다(RN-04, P1). Core가 같은 실행 파일을 쓰도록 Host 설정 `rnExecutable`을 두 Host에 넣었습니다(Windows `%APPDATA%\telos-weaver\config.toml` 새로 만듦, NAS `~/.config/telos-weaver/config.toml`에 추가). Codex Hook은 Codex가 처음 쓸 때 사용자 승인을 요구합니다. 바꾸려면: 새 버전은 같은 위치에 덮어쓰고, 제거는 그 실행 파일로 `telos-rn setup --remove`를 실행한 뒤 Host 설정의 `rnExecutable` 줄을 지웁니다 | 사용자 결정(설치), 권장안(위치·연결) | 적용 |
| OD-44 | Antigravity 헤드리스 대화의 확장 목록 표시 | Antigravity CLI 1.6.4부터 `-p`와 `--input-format stream-json`으로 실행한 헤드리스 대화는 요약 색인에 `non_top_level`로 기록돼, `listed`(확장 데이터 폴더)로 실행해도 확장 대화 목록에 나오지 않습니다. 로컬 대화형 CLI나 `agy acp` 세션에서 Turn을 한 번 보내면 목록에 올라옵니다(`agy changelog`, 2026-12-27 확인). 결정: (1) Phase 1 Agy `listed`의 판정 기준을 "확장 데이터 폴더의 프로젝트에 기록되고 Core로 조회됨"으로 좁히고 목록 표시는 보장하지 않습니다. (2) Core는 Worker 대화에 표시용 Turn을 자동으로 덧붙이지 않습니다. 대화 전체를 다시 읽어 사용량이 크고(2026-12-27 위임 대화 3개에서 Turn마다 입력 31만~42만 Token), Worker 기록에 사용자가 보내지 않은 Turn이 섞이기 때문입니다. (3) 외부 에이전트 위임(PH1-AGY·VALIDATION·EXT 등)처럼 사용자가 확장에서 봐야 하는 대화는 `agy_acp_touch.py`로 한 번 올립니다. 2026-12-27 위임 대화 `e5e50220`·`b781c36a`·`3fcf8a0b`에 적용했습니다(`gemini-4-carbon-low`로 "확인" 1 Turn). 이 방법만으로는 부족했습니다: 확장 허브는 자기 원본 `agyhub_summaries_proto.pb`를 우선하고, 다시 뜰 때 색인을 그 원본으로 되돌립니다. 그래서 허브를 끈 뒤 원본에서 세 항목의 17.25·17.12 필드를 빼자 목록에 나타났습니다(사용자 확인). 이후 사용자 지시로 세 대화를 모두 지웠습니다(대화 파일·두 요약 원본·색인·캐시, 백업은 INTEGRATION 세션 임시 폴더). 2026-12-28 사용자 지시로 백업(`agy-drop-backup`)에서 세 대화(`e5e50220`·`b781c36a`·`3fcf8a0b`)의 본문·요약 원본(17.12·17.25 숨김 필드 제거)·색인·캐시를 기존 대화와 병합해 `TelosWeaver` 프로젝트로 복원했습니다. 바꾸려면: Antigravity가 헤드리스 대화를 표시하는 설정을 확장에 내면 그 설정을 쓰고, Core가 자동으로 올리게 하려면 Adapter에 Run 뒤 ACP Turn 단계를 추가합니다 | 권장안 | 적용 |
| OD-45 | CI와 Release 방식 | 사용자 요청(2026-12-28)으로 GitHub Actions를 추가합니다. CI는 Windows·Linux에서 fmt·clippy(`-D warnings`)·`cargo test --workspace`·`rn-fork` 시험·확장 단위 시험을 돌립니다. 실제 Provider·RN·Extension Host 시험은 계정과 CLI가 필요해 CI에 넣지 않습니다. Rust 버전은 워크플로의 `RUST_TOOLCHAIN`(1.100.0, 로컬 두 Host와 같음)으로 고정하고, 저장소에 `rust-toolchain.toml`을 두지 않습니다. 두면 로컬 rustup이 같은 버전을 별도 툴체인으로 내려받으려 해 오프라인 빌드가 깨질 수 있기 때문입니다. Release는 태그 `vX.Y.Z` push 때 태그와 `Cargo.toml` workspace 버전·`extension/package.json` 버전이 같은지 확인하고, Windows·Linux 바이너리(Core·RN Fork)와 `.vsix`, SHA-256 목록을 **Draft Release**로 올립니다. 공개는 사용자가 Draft를 확인한 뒤 합니다. Linux는 ubuntu-24.04(glibc 2.39)에서 빌드합니다(Psyki-NAS glibc 2.43). `.vsix` 패키징을 위해 확장에 `publisher: "blazepsyki"`와 `repository`를 넣었고, 이로써 확장 ID가 `blazepsyki.telos-weaver`가 됩니다. Marketplace 게시와 코드 서명은 하지 않습니다. 절차는 [RELEASE.md](../RELEASE.md). 바꾸려면: 워크플로의 `RUST_TOOLCHAIN`, Release의 `runs-on`·`--draft`, 확장 `publisher`를 고칩니다 | 사용자 결정(추가), 권장안(구성) | 적용 |
| OD-46 | Git Worktree 쓰기 권한 | `permissions.workspaceModes`에 `git-worktree`가 있으면 Core가 상태 폴더에 만든 Worktree에 쓰는 것을 허용합니다. 원본 작업 트리와 Branch는 바뀌지 않기 때문입니다. `writableWorkspaceIds`는 `directory` 방식에만 적용합니다. 바꾸려면: `crates/core/src/policy/config.rs`의 `check`에서 모드 예외를 빼거나, 설정에서 `git-worktree`를 뺍니다 | 사용자 결정(2026-12-28) | 적용 |
| OD-47 | Plan 자동 진행과 종료 | Daemon은 마스터 결정의 집행 결과, Worker·검증의 종료를 다음 마스터 Turn에 이어 줍니다. 기다릴 일만 있으면 기다리고, 사용자 질문이 열려 있으면 답할 때까지 새 Turn을 시작하지 않습니다. 상태가 바뀌지 않은 Turn이 3번 이어지거나 사용자 입력 없이 100번을 넘거나 Turn이 실패하면 멈추고 이유와 함께 묻습니다. "완료" 결정은 새로 만들지 않았습니다(계약의 여덟 kind 유지). 모든 Task가 끝난 뒤의 질문에 Core가 "계획 완료" 선택지를 붙이고, 고르면 마스터 Turn 없이 Plan을 `Completed`로 둡니다. 끝낸 Plan에 메시지를 보내면 다시 `Active`가 됩니다. Core가 다시 시작하면 사용자가 메시지를 보낼 때까지 이어 가지 않습니다. 실행·대기 기한은 5초마다 확인합니다. 바꾸려면: `crates/core/src/master/progress.rs`의 `MAX_STALLED_TURNS`·`MAX_AUTO_TURNS`, `api/phase1.rs`의 `DEADLINE_CHECK`를 고칩니다 | 권장안 | 적용 |
| OD-48 | 완료된 결과의 원본 Branch 반영 | Worktree Task가 완료되고 변경이 있으면 Core가 `git-merge` 승인을 엽니다. 기본은 사용자만 답하며, 사용자가 고를 때까지 새 마스터 Turn을 시작하지 않습니다. 다음 Task가 앞 결과에서 시작하게 하려는 것이고, 대가는 답하지 않으면 Plan이 기다린다는 점입니다. 허용하면 로컬 Merge Commit만 만들고 push하지 않습니다. 거부는 그 Plan에서 최종이며 결과 Branch는 남습니다. 충돌하면 원본을 그대로 두고 마스터가 새 Task로 다시 하게 합니다. 자세한 규칙은 Spec §10. 바꾸려면: 묻지 않고 마스터가 정하게 하려면 Host 설정의 `masterApprovableActions`에 `"git-merge"`를 넣습니다. 요청 조건과 거부 처리는 `crates/core/src/master/merge.rs`, 기다리는 규칙은 `master/progress.rs`에 있습니다 | 사용자 결정(연결), 권장안(방식) | 적용 |

## 변경 기록

| 날짜 | 변경 | 기록자 |
|---|---|---|
| 2026-12-27 | 처음 작성 | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-12에 Fork·사용량 한도 처리, OD-20에 nvm·Worktree 위치 추가 | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | §4 실행 기본값(OD-30~32) 추가 | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-06 추가(PH1-VALIDATION을 Antigravity CLI로), OD-04에서 PH1-VALIDATION 제외 | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-33 추가(Phase 1 Daemon 구성) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-07 추가(PH1-EXT를 Antigravity CLI로), OD-04에서 PH1-EXT 제외 | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-34 추가(마스터 제어 Turn과 동시 실행 상한) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-35 추가(Provider 승인 요청의 기한과 마스터 알림) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-36 추가(Claude 실행 중 승인 기본값) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-37 추가(비밀정보 마스킹 범위와 형식) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-38 추가(Codex Task MCP 호출 승인) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-39 추가(마스터 입력의 Worker 보고) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-40 추가(RN 설치를 맡는 명령) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-41 추가(Windows Provider 정상 종료 수단) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-42 추가(Linux Remote SSH의 Antigravity 데이터 폴더) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-42 적용 기록: Psyki-NAS Host 설정 파일 생성(사용자 지시) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-43 추가(RN 실제 설치 위치와 Core 연결) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-44 추가(Antigravity 헤드리스 대화의 확장 목록 표시) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-27 | OD-44 보완: 허브 원본이 우선함, 위임 대화 3개 표시 확인 뒤 사용자 지시로 삭제 | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-28 | OD-45 추가(CI와 Release 방식) | `claude-opus-5.5/session-c9336d2c` |
| 2026-12-28 | OD-44 보완: 백업에서 Agy 위임 대화 3개(`e5e50220`·`b781c36a`·`3fcf8a0b`)를 `TelosWeaver` 프로젝트로 병합 복원 | `antigravity/session-b6db5bbd` |
| 2026-12-28 | OD-24 변경(CI 보류 → 도입, OD-45) | `claude-opus-5.6/session-c9336d2c` |
| 2026-12-28 | OD-46(Worktree 쓰기 권한)·OD-47(Plan 자동 진행과 종료) 추가 | `claude-opus-5.6/session-c9336d2c` |
| 2026-12-28 | OD-48 추가(완료된 결과의 원본 Branch 반영) | `claude-opus-5.6/session-c9336d2c` |
