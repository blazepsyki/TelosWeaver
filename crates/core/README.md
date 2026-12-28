# telos-core

Extension Host와 분리된 독립 프로세스로 실행되는 TelosWeaver Core Daemon입니다 (Spec §3.3). 실행 파일 이름은 `telos-weaver`입니다. Task/Run 상태, 정책·예산, 실행 감독, Workspace, 결과·검증·승인의 원본을 소유합니다.

## 모듈

새 모듈은 `src/<module>/`에 아래 이름으로 추가합니다. 소유 작업은 Spec §19.6.3의 Phase 1 독점 경로입니다(Phase 0 모듈은 §19.5.3 경로를 이어받음). 모듈 등록(`lib.rs`·`main.rs`)과 Cargo 의존성은 PH1-INTEGRATION이 합니다.

### Phase 0 구성

`serve --policy <file>`로 띄우는 기준선 시험용 구성(API `0.2`)입니다. 기본 `serve`는 아래 Phase 1 구성을 씁니다.

| 모듈 | 책임 | Spec | 소유 | 상태 |
|---|---|---|---|---|
| `api` | Local Core API 서버: Windows Named Pipe / Unix Socket, NDJSON(1 MiB 프레임), 시작마다 바뀌는 토큰 인증(사용자 전용 권한), `core.*`·`runs.*` 메서드, 구독·재생 | §3.3, §17 | HOST | Phase 0 최소 범위 |
| `execution` | Execution Supervisor: Run ID 발급, 멱등 시작, 이벤트 수집·검사·보존(메모리), 취소 접수와 실제 종료 구분, 신뢰된 `RunAuthorizer`로만 실행 | §7.2, §7.3, §9.1 | HOST | Phase 0 최소 범위 |
| `policy` | Decision Validator: 마스터 결정의 호출자·Plan·Epoch·Revision·Payload·kind·권한·한도·Task 트리·의존성 검사, 신뢰된 조회 `TrustedLookup` | §4.2, §13 | MASTER | Phase 0 최소 범위 |
| `master` | Master Controller: 마스터를 제어용 Task로 실행, JSON 결정 회수, 멱등 재생·충돌, `create_tasks`·`request_run`·`request_cancel` 집행, Resume 결과 왕복, `controller_epoch`, 결정 기록 | §4 | MASTER | Phase 0 최소 범위 |
| `integration` | Phase 0 통합 구성: 운영자 정책 파일 기반 Run 승인(`LocalRunPolicy`)과 Provider별 실행 조건, 확장 CLI 탐지·Adapter 등록, Daemon 종료 시 활성 Run 정리, RN Fork 시작·감시·재시작·정지(`RnService`, `core.health`의 `rn`) | §19.5.8, §12.3·§12.5 | INTEGRATION | 정식 정책·Snapshot 서비스가 대체할 임시 구성 |

OS 프로세스의 시작·입출력·종료·자식 회수(Windows Job Object, Unix Process Group)는 Core가 아니라 `telos-adapters::runtime`에 있습니다. Provider Adapter와 Core가 같은 런타임을 씁니다.

Phase 0 구성의 상태는 모두 메모리에 있으며 Daemon 재시작 후 복구하지 않습니다.

### Phase 1 모듈

아래 모듈은 모두 구현되어 `integration::Phase1Core`가 조립하고 `Phase1Daemon`(`serve`)이 엽니다. 공개 Trait과 오류 타입은 각 `mod.rs`에 있습니다(Spec §19.6.2). `serve`는 마스터 결과를 다음 Turn에 이어 Plan을 끝까지 진행합니다(`master/progress.rs`, Spec §4.2). 모듈 사이는 `Arc<dyn Trait>`로 주입하며 `tests/phase1_h0_interfaces.rs`가 객체 안전성을 확인합니다.

| 모듈 | 공개 인터페이스 | 책임 | Spec | 소유 | 주요 요구사항 |
|---|---|---|---|---|---|
| `persistence` | `Store`(동기), `WriteBatch`·`StateWrite`, 구현 `SqliteStore` | 프로젝트별 SQLite(`core.db`) 독점 연결, 조건부 쓰기 한 번 = 한 Transaction, Journal 커서·정리, 실행 의도·멱등 키·잠금, Provider 원본 이벤트, Schema 버전·백업·Migration. | §14 | PH1-PERSIST | SAFE-06·13, OPS-01·03 |
| `scheduler` | `Scheduler`, `RunExecutor`(HOST가 구현), `SchedulerPolicy`(MASTER가 구현), `Actor`·`RunReport`, 구현 `TaskScheduler` | 단일 처리 순서, 등록·의존성·순환·깊이·Task 수 상한, 동시성 대기열, Run 시작과 실행 의도 기록, 재시도·재작업, 취소 전파, 검증 연결·완료 판정, 기한, 재시작 대조. | §9, §14.3 | PH1-SCHED | TASK-01~06, DELEG-04·09·10, SAFE-02·13 |
| `context` | `ContextBuilder`, 구현 `LocalContextBuilder`, `ProviderCatalog`(HOST가 구현) | Context Snapshot(지침·입력·환경·Git·설정 고정과 차단 판정), Capsule 지정·기본 생성, 지침·자료를 구분한 Provider 입력 본문. | §6, §8 | PH1-CONTEXT | CTX-01~04, SESS-06~07 |
| `workspace` | `WorkspaceManager`, 구현 `LocalWorkspaceManager` | none/directory/git-worktree, 기준 기록, 잠금, 고정·Diff Artifact, 승인 Revision 반영, 정리·보존. | §10, §12 | PH1-WORKSPACE | WS-01~02, GIT-01~05·08 |
| `artifact` | `ArtifactStore`(동기), `NewArtifact`. 구현 `FsArtifactStore`, 함수 `register_reported_outputs`·`check_output_contract`·`resolve_inputs` | 내용 주소 저장, 불변 Version, Checksum 확인 읽기, 참조·정리, 보고 출력 등록, 출력 계약 검사, 입력 연결 해석 | §5.3, §10 | PH1-ARTIFACT | ART-01~03 |
| `validation` | `Validator`, `ApprovalService`, 구현 `LocalValidator`·`StoreApprovalService` | 검증 Job(이름 붙인 명령·파일·Checksum·Schema·사용자 판단), 고정 Revision 임시 Worktree, 근거 Artifact, 승인 요청·결정·실행 직전 소비·철회. | §11 | PH1-VALIDATION | VAL-01, VERIFY-01~03·06~07 |
| `mcp` | `TaskMcpService`, 구현 `CoreTaskMcp`, `stdio`(`telos-weaver task-mcp`) | Run 범위 연결 자격 발급·폐기, 여섯 도구 처리(멱등·자손 범위), stdio MCP 서버가 `tasks.tool`로 중계. | §7.3, §9.2 | PH1-MCP | DELEG-01~03, SAFE-08 |
| `config` | `ConfigService`(동기), 구현 `FileConfigService`, 함수 `resolve_for_task`·`effective_permissions` | 사용자·프로젝트 TOML 합성, 출처·Digest, 권한 교집합, Host 귀속 거부, 설치 항목 소유권. | §13.1 | PH1-CONFIG | CFG-01~03 |
| `execution` (Phase 1) | `HostExecutor`(`RunExecutor` 구현), `LaunchBoard`·`LaunchDefaults`·Provider별 Launcher, `AdapterCatalog`(`ProviderCatalog` 구현) | 설정 Digest 확인 뒤 Adapter 실행, 이벤트 검사·저장·사용량, 고정·Diff·출력 등록·출력 계약 검사, 종료 보고, 취소·종료. Provider 승인 요청의 기록·라우팅·기한·전달 직전 재확인, 비밀정보 마스킹(`mask`) | §4.3, §7, §14.3 | PH1-HOST | AGENT-02, SESS-01~03·05 |
| `policy` (Phase 1) | 구현 `ConfigPolicy`(`SchedulerPolicy`·`TrustedLookup`) | 설정의 권한 상한·모델·예산 Profile 검사, Session 재사용 범위 | §13 | PH1-MASTER | TASK-02 |
| `master` (Phase 1) | `PlanController`, `PlanDeps`·`PlanSettings` | 제어용 Task Turn, 결정 JSON 해석, 여덟 kind 멱등 집행(검증·재작업·완료 판정·사용자 질문·Provider 승인 답 포함), 질문 기록(`questions`). | §4 | PH1-MASTER | MASTER-01~04 |
| `integration` | `Phase1Core`(`plan_deps`), `phase1_adapters`, `Phase1Daemon` | Phase 1 모듈 조립(검증·승인 서비스 포함)과 재시작 복구, `serve` 기본 Daemon(상태·설정 위치, CLI 탐지, Local API `1.0`) | §17, §19.6 | INTEGRATION | — |
| `api` (Phase 1) | `ApiBackend`·`IntoApiBackend`, 구현 `Phase0Api`·`Phase1Api` | 버전별 백엔드, 연결 범위(Client·Task MCP)별 메서드 제한, Plan·Task·Artifact·Journal 메서드, 구독 커서와 `cursor_expired`, 개입 목록·응답, RN 메서드(`rn.status`·`rn.send`) | §17 | PH1-HOST | UI-01~03, SAFE-08 |

미구현·미검증 항목은 [지원 백로그](../../docs/SUPPORT_BACKLOG.md)에 있습니다.

## Phase 0·1에서 정한 항목

| 항목 | 결정 |
|---|---|
| 비동기 런타임 | Tokio |
| Local API 전송·접근 제어 | Windows Named Pipe(현재 사용자 SID만 허용하는 DACL), Unix Socket(`${XDG_RUNTIME_DIR}`), NDJSON. 토큰 파일은 프로젝트 밖 사용자 상태 디렉터리. 보안 설정에 실패하면 시작하지 않음 |
| 파일 소유자 확인 (Windows) | 소유자가 현재 사용자(`TokenUser`)이거나 토큰의 기본 소유자(`TokenOwner`, 관리자 권한 실행이면 Administrators)일 때만 허용. RN Fork의 `src/private.rs`도 같은 규칙(Spec §3.3) |
| 프로세스 감독 | Windows Job Object(생성 시점 연결), Unix Process Group. 구현은 `telos-adapters::runtime` |
| 마스터 결정 Payload 검증 | `telos-schema`의 kind별 타입으로 역직렬화(미정의 필드 거부) 후 `policy::validate`의 순서 검사 |
| Run 승인 | Phase 1은 `policy::ConfigPolicy`가 설정 `permissions`로 판단하며, 없으면 모두 거부. Phase 0 구성은 정책 파일이 없으면 `DenyRuns`, 있으면 `integration::LocalRunPolicy` |
| 실행 파일 아이콘 (Windows) | `build.rs`가 `embed-resource`로 `assets/icons/TelosWeaver.rc`를 넣음 |
| 영속 저장소 (Phase 1) | `rusqlite`(번들 SQLite) 동기 API. 연결 하나가 파일을 독점(`locking_mode=EXCLUSIVE`), `journal_mode=WAL`·`synchronous=FULL`. Schema 버전은 `PRAGMA user_version`, Migration은 코드 안의 버전별 SQL 목록 |

## 실행

```sh
telos-weaver --version
telos-weaver serve --project-root <path> --project-id <id> --host-id <id> [--policy <file>]
telos-weaver task-mcp    # Provider가 띄우는 stdio MCP 서버. 직접 실행하지 않습니다
```

설정 형식과 실환경 시험은 저장소 [README](../../README.md)를 참고합니다.
