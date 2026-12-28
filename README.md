<img src="assets/icons/TelosWeaver.svg" alt="" width="96" height="96">

# TelosWeaver

서로 다른 AI 에이전트(Codex, Claude Code, Antigravity)를 사용하여 **목표 확인 → 계획 → 위임 → 실행 → 산출물 수집 → 검증 → 승인 판단 → 재작업 또는 완료**를 관리하는 로컬 우선 오케스트레이터입니다.

- 기준 설계: [docs/DEVELOPMENT_v1.5.md](docs/DEVELOPMENT_v1.5.md)
- 진행 현황: [docs/phase-1/WORK_ALLOCATION.md](docs/phase-1/WORK_ALLOCATION.md) (Phase 1 작업 배정·게이트·변경 요청의 단일 원본). Phase 0 기록은 [docs/phase-0/WORK_ALLOCATION.md](docs/phase-0/WORK_ALLOCATION.md)
- 에이전트 작업 지침: [AGENTS.md](AGENTS.md)
- 외부 에이전트가 실행한 CLI 세션 표시(Codex·Claude Code·Antigravity): [VS Code에서 세션 확인](docs/AGENT_CLI_VSCODE_SESSIONS.md)
- 지원하지 않거나 아직 검증하지 않은 기능과 지원 조건: [지원 백로그](docs/SUPPORT_BACKLOG.md)

## 현재 상태 — Phase 0 완료, Phase 1 구현·자동 시험 완료, 실사용 경로 수정과 화면 확인 남음

버전은 `0.1.0`(Core·확장)이며 GitHub에는 Draft Release로만 올라가 있습니다. **아직 실사용할 수 있는 상태가 아닙니다.** 아래 "알려진 문제"를 먼저 읽어 주십시오.

| 게이트 | 상태 |
|---|---|
| G0~G3 Phase 0 | 통과 확정(2026-10-26, [대조표](docs/phase-0/evidence/PH0-INTEGRATION/G3_ACCEPTANCE.md)): Windows 로컬·Linux(`psyki-nas`)·단일 Remote SSH |
| H0 공통 계약 | 통과 확정(2026-11-16) |
| H1 수직 경로 | 통과(2026-12-27, [기록](docs/phase-1/evidence/PH1-INTEGRATION/H1_VERTICAL.md)) |
| H2 구성 통합 | 진행 중. 구성 요소는 모두 병합했고 `serve` 경로의 문제(SB-29~31)가 남음 |
| H3 Phase 1 수용 | 진행 중. [대조표](docs/phase-1/H0_ACCEPTANCE_MAP.md) 105행 중 충족 90, 부분 9, 미검증 6 ([보고](docs/phase-1/evidence/PH1-INTEGRATION/H3_REPORT.md), [화면 확인 점검표](docs/phase-1/evidence/PH1-INTEGRATION/H3_SCREEN_CHECKLIST.md)) |

**알려진 문제** (2026-12-28 Windows에서 실제 `telos-weaver serve`로 확인, [지원 백로그](docs/SUPPORT_BACKLOG.md))

| ID | 문제 |
|---|---|
| SB-29 | `serve`가 마스터에게 주는 Worker Task 틀의 `planId`가 실제 Plan ID가 아니어서, 마스터가 만든 Task가 등록되지 않고 거부됩니다. VS Code 확장도 이 경로를 쓰므로 Worker 위임이 되지 않습니다 |
| SB-30 | Host 설정에 `[permissions]`가 없으면 모든 Run이 거부됩니다. Plan은 `Active`로 만들어지지만 마스터가 시작되지 않고, Plan 조회 결과에 이유가 나오지 않습니다 |
| SB-31 | 쓰기 허용 목록은 Workspace ID를 정확히 적어야 하는데 그 ID(`ws-<Task ID>`)는 마스터가 실행 중에 정합니다. Git 저장소에서 Worker 쓰기를 미리 허용할 방법이 없습니다(코드로 확인) |

Phase 1 실환경 E2E는 Core를 시험 코드에서 직접 조립하고 Task 틀과 권한을 지정해 통과했기 때문에 이 문제가 드러나지 않았습니다.

**구현하고 시험한 것**

- **Provider 실행:** 각 에이전트의 VS Code 확장이 포함·관리하는 CLI를 찾아(DEC-06) Managed 실행합니다. Capability는 버전·Host별 실환경 증거로 판정합니다.

  | Provider | 확장 | 증거가 있는 최신 CLI | 비고 |
  |---|---|---|---|
  | Claude Code | `anthropic.claude-code` | Windows 2.1.325, Linux 2.1.358 | Resume·Fork, 실행 중 승인(기본 꺼짐) |
  | Codex | `openai.chatgpt` | 0.180.0-alpha.5.1 | App Server, Resume·Fork, 진행 중 조정 |
  | Antigravity | `google.google-antigravity` (`~/.gemini/bin/agy`) | 1.6.4 | Resume. Fork 미지원, 확장 목록 표시 보장 안 함(OD-44) |

- **Core Daemon (`telos-weaver serve`):** 토큰 인증 Local API `1.0`(Windows Named Pipe / Unix Socket, NDJSON). 프로젝트별 SQLite 저장소와 재시작 복구, 단일 Scheduler, Context Snapshot·Capsule, Git Worktree, 불변 Artifact, 검증·승인, 비밀정보 마스킹을 포함합니다.
- **마스터:** 결정 8종을 Core가 검증해 집행하고, 필요한 질문만 사용자에게 올립니다.
- **Task MCP:** Worker가 `telos-weaver task-mcp`로 하위 작업 위임과 결과 보고를 합니다. 연결 자격은 Run마다 다릅니다.
- **실제 Provider E2E:** 초안 → 다른 Provider 검토 → 최종, 코딩(Worktree → 명령 검증 → Diff → 완료), Worker 승인, 상충 자료 질문이 Windows·Linux에서 통과했습니다([증거](docs/phase-1/evidence/PH1-INTEGRATION/H3_E2E.md)).
- **Reason Network Fork (`telos-rn`):** Reason CLI 연동·자동 업데이트·계정 로그인을 제거한 Fork입니다. Core가 Host 설정 `rnExecutable`의 실행 파일을 띄우고 `rn.send`로 메시지를 보냅니다. 에이전트 연결은 사용자가 `telos-rn setup`으로 직접 합니다.
- **VS Code Extension:** Plan 생성·대화·취소, Plan → Task → Run 트리, Artifact·Diff 보기, 개입 응답, Health 화면을 구현했습니다. 단위 시험과 Extension Host 시험은 통과했고 실제 화면 확인이 남았습니다. 사용법은 [extension/README.md](extension/README.md).
- **CI·Release:** GitHub Actions가 Windows·Linux에서 형식·정적 검사·시험을 돌립니다([절차](docs/RELEASE.md)).

미지원·미검증 기능은 [지원 백로그](docs/SUPPORT_BACKLOG.md)에 있으며 지원하는 것처럼 표시하지 않습니다.

## 저장소 구조 (Spec §3.4)

```
crates/
  schema/      telos-schema     공통 계약 타입, JSON Schema 생성 원본 (§4~§13)
  adapters/    telos-adapters   AgentAdapter Trait, 공용 프로세스 런타임(runtime), 확장 CLI 탐지(discovery),
                                Provider Adapter(claude·codex·agy) (§7)
  rn-client/   telos-rn-client  RN Fork Local RPC 클라이언트 — 계약 재노출만 (§12)
  core/        telos-core       Core Daemon, 실행 파일 telos-weaver (§3~§15)
                 api/           Local Core API 서버·인증, Phase 1 메서드
                 execution/     실행 감독, Host 실행기, Provider별 실행 설정, 마스킹
                 policy/        마스터 결정 검증, 설정 기반 권한·예산 정책
                 master/        Plan Controller, 결정 해석·집행, 사용자 질문
                 scheduler/     Task 등록·의존성·동시성·재시도·취소·재시작 대조
                 persistence/   프로젝트별 SQLite 저장소와 Journal
                 context/ workspace/ artifact/ validation/ config/
                                문맥 고정, Git Worktree, 산출물, 검증·승인, 설정 계층
                 mcp/           Task MCP 서비스와 stdio 서버
                 integration/   Phase 1 Daemon 조립, RN 시작·감시, Phase 0 기준선 구성
schemas/       telos-schema에서 생성한 JSON Schema (커밋 대상)
extension/     VS Code Extension, TypeScript (§17) — 생성 타입만 사용
rn-fork/       Reason Network Fork `telos-rn`(원본 v0.12.11, subtree) — DEC-07 정리 완료(PH0-RN-08), 독립 Cargo Workspace
assets/icons/  프로젝트 아이콘 원본(SVG)과 실행 파일·확장용 변환본
.github/       CI·Release 워크플로
(docs/archive/의 이전 설계 문서는 로컬에만 보관하며 원격 저장소에 올리지 않습니다)
docs/          설계 문서, phase-0/·phase-1/에 배정표·결정·작업별 검증 증거
```

의존 방향은 `schema ← adapters, rn-client ← core`이며 Cargo 의존 선언으로 강제합니다. Extension은 Rust 코드에 의존하지 않고 `schemas/`에서 생성한 TypeScript 타입만 사용합니다.

```
telos-schema (Rust 타입) ──생성──▶ schemas/*.schema.json ──생성──▶ extension/src/generated/*.ts
```

## 설치와 실행

직접 빌드하거나, Release의 압축 파일과 `.vsix`를 설치합니다([설치 방법](docs/RELEASE.md#설치)). Draft Release는 저장소에 쓰기 권한이 있는 계정만 볼 수 있습니다.

```sh
cargo build --release -p telos-core          # target/release/telos-weaver
cd rn-fork && cargo build --release          # RN을 쓸 때만: rn-fork/target/release/telos-rn

telos-weaver --version
telos-weaver serve --project-root <path> --project-id <id> --host-id <id>
```

보통은 `serve`를 직접 부르지 않고 VS Code의 **TelosWeaver: Core 시작 / 연결**로 시작합니다. 확장이 쓰는 Host ID의 기본값은 Windows `windows-local`, Linux `unix-local`이며, Remote SSH에서는 `telosWeaver.hostId`를 직접 지정해야 합니다.

### 설정

설정은 TOML이며 두 계층을 합칩니다(Spec §13.1).

| 계층 | 위치 |
|---|---|
| 사용자/Host | Windows `%APPDATA%\telos-weaver\config.toml`, Linux `~/.config/telos-weaver/config.toml` |
| 프로젝트 | `<프로젝트>/.telos-weaver/config.toml` (권한을 좁힐 수만 있음) |

```toml
# 사용자/Host 설정 예
rnExecutable = 'C:\path\to\telos-rn.exe'       # 선택. 없으면 RN만 Degraded

[master]
provider = "claude"
model = "haiku"
role = "master"

[providers.claude]
models = ["haiku"]

[permissions]                                   # 없으면 모든 Run이 거부됩니다 (SB-30)
providers = ["claude", "codex", "agy"]
hostIds = ["windows-local"]                     # Core의 --host-id와 같아야 합니다
workspaceModes = ["none", "git-worktree"]
writableWorkspaceIds = []                       # Workspace ID를 정확히 적어야 합니다 (SB-31)
commands = []
network = false
masterApprovableActions = []                    # 여기 없는 행위는 사용자만 승인합니다
```

위 권한으로 마스터 Run이 시작되는 것까지 확인했습니다. 그다음 Worker 위임은 SB-29 때문에 되지 않습니다. Linux Remote SSH에서는 `[providers.agy]`에 `vscodeListing = "hidden"`을 둬야 Antigravity가 인증됩니다(OD-42).

기본 예산은 Provider별 동시 실행 1개라서 Worker는 같은 Provider의 하위 작업을 위임할 수 없습니다(OD-31).

`--policy <file>`을 붙이면 Phase 0 구성(API `0.2`)으로 뜹니다. Phase 0 기준선 시험용이며 확장은 이 방식을 쓰지 않습니다.

## 개발

### Rust

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cd rn-fork && cargo test --locked      # RN Fork는 별도 Workspace입니다
```

`master` push와 Pull Request 때 CI가 같은 검사를 Windows·Linux에서 돌립니다.

실제 CLI를 실행하는 실환경 시험은 사용량을 쓰므로 기본 실행에서 제외(`#[ignore]`)되어 있습니다. 명시적으로 실행합니다.

```sh
cargo test -p telos-core --test phase0_g1 -- --ignored --test-threads=1      # G1: Claude
cargo test -p telos-core --test phase0_g2 -- --ignored --test-threads=1      # G2: 세 Provider
cargo test -p telos-core --test phase0_master -- --ignored --test-threads=1  # 마스터
TELOS_RN_EXECUTABLE=<telos-rn 경로> cargo test -p telos-core --test phase0_rn -- --ignored --test-threads=1  # RN 연결
cargo test -p telos-core --test phase1 -- --ignored --test-threads=1           # Phase 1 E2E
cargo test -p telos-core --test phase1_mcp_live -- --ignored --test-threads=1  # Task MCP 보고·위임
```

시험은 저장소 밖 임시 폴더에서 실행하며, 시험 세션은 코드 병합 시점에 정리합니다([배정표](docs/phase-0/WORK_ALLOCATION.md) §6).

`telos-schema`의 타입을 바꾸면 JSON Schema를 다시 생성합니다. 생성하지 않으면 `json_schemas` 테스트가 실패합니다.

```sh
UPDATE_SCHEMAS=1 cargo test -p telos-schema --test json_schemas
```

### Extension

```sh
cd extension
npm ci
npm run build   # schemas/ → src/generated/ 타입 생성 후 tsc
npm test        # 단위 시험 (실제 Core·Extension Host 시험은 extension/README.md 참고)
```

### 병렬 작업

Phase 1은 작업 ID(PH1-*)별 독점 경로로 나누어 여러 에이전트가 병렬로 구현합니다(Spec §19.6, Phase 0은 §19.5). 착수 전 [배정표](docs/phase-1/WORK_ALLOCATION.md)에 자기 행을 기록하고, Worktree는 `D:\worktree\TelosWeaver\` 아래에 만듭니다. 공통 파일·계약 변경은 변경 요청(REQ-xxx)으로 처리합니다.

## 라이선스

다음 중 하나를 선택해 사용할 수 있습니다.

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

별도로 밝히지 않는 한, 이 저장소에 제출한 기여는 Apache-2.0 정의에 따라 위 두 라이선스로 이중 라이선스되며 추가 조건은 붙지 않습니다.

`rn-fork/`의 Reason Network Fork는 원본의 LICENSE·NOTICE를 그대로 유지하고 수정한 파일에 변경 사실을 표시합니다.
