# Phase 1 작업 배정표

> **프로젝트:** TelosWeaver  
> **갱신일:** 2026-11-07  
> **범위 원본:** [Spec §19.6](../DEVELOPMENT_v1.5.md#196-phase-1-병렬-구현--작업-분할과-소유권), 절차는 §19.5를 PH1로 읽어 적용  
> **현재 상태:** Phase 0 완료(G3 통과 확정, [Phase 0 배정표](../phase-0/WORK_ALLOCATION.md)). Phase 1의 **H0(공통 계약) 준비 중**. 다른 작업도 H0 계약 검토를 위해 먼저 배정할 수 있지만, 기능 구현은 H0 확정 뒤 시작합니다.  
> **확정:** 2026-11-07 사용자 확정, `c696cb4`로 `master`에 병합(Spec v1.5.10). 이 파일이 운영 원본입니다.

## 1. 단일 원본과 갱신 주체

이 파일이 Phase 1 배정·게이트·변경 요청의 단일 원본입니다. 수정 범위와 갱신 규칙은 Phase 0 배정표 §1과 같습니다(담당은 자기 행·자기 변경 요청·§7 기록, 통합 담당은 관리 항목·게이트·요청 판정·다른 행·`integrated`/`verified` 전환. 운영 배정표 수정은 대표 저장소 `master`에서 단독 커밋, §7 표 행 사이 빈 줄 금지).

| 관리 항목 | 현재 값 |
|---|---|
| 대표 저장소 | `D:\Downloads\Vibe_dev\TelosWeaver`, Branch `master`. 공개 원격 `origin` = https://github.com/blazepsyki/TelosWeaver (`master`만 push) |
| 통합 담당자 ID | `claude-opus-5.5/session-c9336d2c` (Phase 0에서 유지, 2026-10-26 사용자 결정) |
| 공통 계약 기준 Commit | **`33e8292`** (H0 `bac970e` + REQ1-001 `f743ef4` + REQ1-002 `7a4ad16` + REQ1-003: Task MCP 자격 경로 환경 변수, 승인 행위 낱말·인자 Digest, `capsule`의 Capsule Version 필수). PH1-CODEX·PH1-AGY는 이 기준으로 착수. 이전: `7a4ad16`, `f743ef4`, `bac970e`, Phase 0 `6a4f58a` |
| Phase 0 이월 | [G3 대조표](../phase-0/evidence/PH0-INTEGRATION/G3_ACCEPTANCE.md) §3 P1-1~6, [지원 백로그](../SUPPORT_BACKLOG.md). 사용자 결정: 관련 작업에 편입 |

## 2. 배정 상태

| 작업 ID | 담당자 ID | 상태 | Branch / Worktree | 기준 Commit | 결과 Commit | 인계·요청 |
|---|---|---|---|---|---|---|
| PH1-INTEGRATION | `claude-opus-5.5/session-c9336d2c` | in-progress | `master` / 대표 저장소 작업 트리 | `f743ef4` | 계획 `56f6091`, 리뷰 반영 `9626249`(Codex)·`274ea35`(Antigravity), 정정 `b24120d`, 병합 `c696cb4` | **다른 모델에 인계(2026-11-17 사용자 지시).** 받는 쪽은 [인계 문서](evidence/PH1-INTEGRATION/HANDOFF.md)를 읽고 이 담당의 행(INTEGRATION·CONTRACT·PERSIST·SCHED·CLAUDE)의 담당자 ID를 바꿔 기록. Spec v1.5.10 §19.6·이 배정표 확정(2026-11-07 사용자 확정). H0 통과 확정(2026-11-16). 다음: 1차 작업 배정(사용자 지정)·통합, H1 수직 경로 Harness. [착수 지시](evidence/PH1-INTEGRATION/H0_KICKOFF.md) |
| PH1-CONTRACT | `claude-opus-5.5/session-c9336d2c` | integrated | `ph1/contract`(병합 뒤 삭제) / — | `b7655c1` | 계약 `b4032f6`·`880e5c3`·`f88fa84`·`5ef9484`·`5c65144`·`8d84b01`·`e891221`·`b81aaa3`·`f48eb27`·`d074957`, Spec `86d7c8b`·`b9c88cd`, 인터페이스 `de5fd51`, 문서 `12c59c5`, 병합 `bac970e` | 사용자 지정(2026-11-07, INTEGRATION 겸임). H0 결정 [H0_DECISIONS.md](H0_DECISIONS.md) D1~D15. 10종 계약·Core 인터페이스·[수용 대조표](H0_ACCEPTANCE_MAP.md) 등록 완료. 확인은 §5의 검토 대행 기록. H0 통과 확정(2026-11-16). 이후 계약 변경 요청(`REQ1-NNN`) 처리를 계속 맡음 |
| PH1-PERSIST | `claude-opus-5.5/session-c9336d2c` | integrated | `ph1/persist` / 병합 후 삭제 | `0abe108` | REQ1-001 `fc4b79e`, 구현 `77dfabb`, 병합 `f743ef4` | 사용자 지정(2026-11-16, 통합 담당이 직접). `SqliteStore` 구현·시험 24개, [증거](evidence/PH1-PERSIST/README.md). Daemon 연결은 SCHED·HOST 통합 때. Linux 미검증(서버 Clone 재생성 뒤 실행). SESS-01·03·05의 P0, SAFE-06·13, OPS-01·03의 P0 |
| PH1-SCHED | `claude-opus-5.5/session-c9336d2c` | integrated | `ph1/sched` / 병합 후 삭제 | `e25a102` | 구현 `4751f30`, 문서 `371917b`, 병합 `7a4ad16` | 사용자 지정(2026-11-16, 통합 담당이 직접). `TaskScheduler` 구현·시험 32개, REQ1-002, Spec v1.5.13, [증거](evidence/PH1-SCHED/README.md). Daemon 연결은 HOST 통합 때. Linux 미검증. TASK의 P0, DELEG-04·09·10, SESS-05의 P0, SAFE-02·13, OPS-01·03의 P0 |
| PH1-CONTEXT | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) | integrated | `ph1/context` / 병합 후 삭제 | `6f5a181` | `402d3a3`·`a6700f3`, 병합 `3e778a2`, Spec `0a09d98` | `LocalContextBuilder`(지침·입력·환경·Git·설정 고정과 차단 판정, Capsule 지정·기본 생성, 지침·자료 구분 Prompt), REQ1-005, 시험 8개, Spec v1.5.17 §6.1, [증거](evidence/PH1-CONTEXT/README.md). Windows 399·Linux 399 통과. `ProviderCatalog`·설정 Digest 실행 직전 비교는 HOST |
| PH1-WORKSPACE | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) | integrated | `ph1/workspace` / 병합 후 삭제 | `dd13ac4` | `10f4f47`·`3afec53`, 병합 `03f2f5f`, Spec `5dc6a58` | `LocalWorkspaceManager`(none·directory·git-worktree, 기준 기록, 고정·Diff Artifact, 승인 Revision 반영, 정리·보존, 일반 잠금), 시험 20개, Spec v1.5.16 §10, [증거](evidence/PH1-WORKSPACE/README.md). Windows·Linux 통과. 계약 변경 없음. Daemon 연결은 HOST 통합 때 |
| PH1-ARTIFACT | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) | integrated | `ph1/artifact` / 병합 후 삭제 | `2ff2f21` | `dd13ac4`·`7fc6d04`, 병합 `dda0a04` | `FsArtifactStore`, 출력 등록·계약 검사, 입력 연결 해석, REQ1-004, Spec v1.5.15, [증거](evidence/PH1-ARTIFACT/README.md). Windows·Linux 통과(Symlink 시험은 Linux만) |
| PH1-VALIDATION | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) | reserved | `ph1/validation` (예정) | — | — | 착수 가능(2차: Mock 개발, 실제 연결은 선행 통합 뒤). SCHED·ARTIFACT 공개 인터페이스 통합 후 연결 |
| PH1-MCP | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) | reserved | `ph1/mcp` (예정) | — | — | 착수 가능(2차: Mock 개발, 실제 연결은 선행 통합 뒤). SCHED 공개 인터페이스 통합 후 연결 |
| PH1-MASTER | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) | reserved | `ph1/master` (예정) | — | — | 착수 가능(2차: Mock 개발, 실제 연결은 선행 통합 뒤). 정식 정책(SB-11 Capsule 허용 포함), 이월 P1-2의 Core 판단·제어 연결, VALIDATION 승인 기록·HOST API·Provider·EXT와 연계 |
| PH1-HOST | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) | reserved | `ph1/host` (예정) | — | — | 착수 가능(2차: Mock 개발, 실제 연결은 선행 통합 뒤). PERSIST·SCHED 통합 후 연결. Task MCP 주입·승인/제어 라우팅, 이월 P1-5(Windows 정상 종료), SB-12·13·18 |
| PH1-CODEX | Codex CLI App Server Thread `01a2b340-1896-7a01-ad74-ed78a2044eba`, 후속 Fork `01a2b352-34c1-7252-aefd-f689fe15fcf8` (`gpt-6.3-astra`, 통합 담당이 실행, 진행 결정 OD-01·12) | integrated | `ph1/codex` / 병합 후 삭제 | `0230d85` | `47cc5a8`·`34267a6`, 병합 `7c59868` | 판정 기반 Capability·사전 점검·Task MCP 주입·승인 대상·Digest, [증거](evidence/PH1-CODEX/README.md). 실환경 Windows·Linux 각 14/15(권한 확장 요청 미발생, SB-09), 0.180 내장 증거 추가, SB-08 해소 |
| PH1-CLAUDE | `claude-opus-5.5/session-c9336d2c`의 Claude 서브 에이전트 (사용자 지시 2026-11-16) | integrated | `ph1/claude` / 병합 후 삭제 | `c5963c5` | `a24ffed`·`c7ebf8a`·`8a32cdf`, 병합 `c9df89e` | 사용자 지시(2026-11-16)로 통합 담당의 Claude 서브 에이전트가 구현, 통합 담당이 검수(범위·코드·병합 결과 시험). 판정 기준·사전 점검·Task MCP 주입·Capsule·실시간 승인(Adapter), [증거](evidence/PH1-CLAUDE/README.md). 실환경 17개 통과(Windows, CLI 2.1.325, 서브 에이전트 실행. 검수자는 재실행 안 함), Linux 미검증(SB-20·21). 변경 요청 초안 3건은 REQ1-003으로 채택. 실시간 승인은 Core에서 아직 켜지 않음(SB-07) |
| PH1-AGY | Antigravity CLI Conversation `e5e50220-185b-44ed-b6bc-5a6478ea16a0` (`gemini-4-neon-high`, 통합 담당이 실행, 진행 결정 OD-02·13) | integrated | `ph1/agy` / 병합 후 삭제 | `0230d85` | `86b1fda`·`4d64400`·`ae63020`, 병합 `f27bff2`, 백로그 `80679f8` | 판정 기반 Capability·사전 점검·Task MCP Run 주입·Capsule 거부·DONE 실패 분류, [증거](evidence/PH1-AGY/README.md). 실환경 Windows·Linux 각 13/13, 1.6.4 내장 증거 추가, SB-10 해소, 새 항목 SB-23(1.6.4 `request-review` 기본값 변화)·SB-24 |
| PH1-CONFIG | Codex CLI App Server Thread `01a2b34e-2732-7c12-b674-3b01c6e26add` (`gpt-6.3-astra`, 통합 담당이 실행, 진행 결정 OD-03) | integrated | `ph1/config` / 병합 후 삭제 | `dda0a04` | `6eb0c30`·`17b4253`·`14ea0cc`, 병합 `f7c9b07`, Fixture `3e9320d`, Spec `5dc6a58` | `FileConfigService`, 계층 합성·출처·Digest·권한 교집합·Host 귀속 거부·설치 기록, 시험 16개, Spec v1.5.16 §13.1, [증거](evidence/PH1-CONFIG/README.md). Windows·Linux 통과. Run별 `ResolvedConfig` 저장은 REQ1-005로 CONTEXT에서 처리 |
| PH1-RN | Codex CLI App Server Thread `01a2b364-138a-7151-bb98-83d0b16ef067` (`gpt-6.3-astra`, 통합 담당이 실행, 진행 결정 OD-03) | in-progress | `ph1/rn` / `D:\worktree\TelosWeaver\ph1-rn` | `f7c9b07` | — | 착수 지시 §3.7. 첫 Turn이 Codex 사용량 한도로 중단(2026-12-27 02:36, 06:35 재설정). 재설정 뒤 같은 Thread로 이어감. 설치 설정 소유권·사용자 후속 변경 보존, P0 RPC·TTL·중복·Degraded |
| PH1-EXT | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) | reserved | `ph1/ext` (예정) | — | — | 착수 가능(2차: Mock 개발, 실제 연결은 선행 통합 뒤). HOST API 확장 통합 후 연결 |

총 17개 작업입니다. 상태는 `unassigned → reserved → in-progress → review → integrated → verified`(Spec §19.5.5). H0 통과(2026-11-16)로 기능 구현을 시작할 수 있습니다. 담당은 사용자가 지정하며, 지정된 담당은 [착수 지시](evidence/PH1-INTEGRATION/H0_KICKOFF.md)를 읽고 자기 행을 기록한 뒤 계약 확인부터 합니다.

## 3. 통합 게이트

| 게이트 | 상태 | 근거 |
|---|---|---|
| H0 Phase 1 공통 계약 | **통과 확정** (2026-11-16 사용자 확정) | Spec §19.6.2. §5의 10종 계약·Core 공개 인터페이스·Contract 시험, 기준 Commit `bac970e`, [수용 대조표](H0_ACCEPTANCE_MAP.md). 확인은 검토 대행이며 각 담당이 착수 때 재확인(바꿀 점은 §4 변경 요청) |
| H1 수직 경로 | 준비 중 | Spec §19.6.4 3번. 실제 Provider 경로, 재시작 후 확정 결과 보존과 미완 실행 안전 보류를 각각 확인 |
| H2 구성 통합 | 대기 | — |
| H3 Phase 1 수용 | 대기 | Spec §19.2, §18 P0 및 혼합 항목 P0 부분, E2E-01·04·05·06·08·09·13과 E2E-02·07·14의 P0 부분, 별도 코딩·실패 시나리오. 필수 환경 미검증 시 보류 |

## 4. 계약·공통 파일 변경 요청

| 요청 ID | 요청 작업 | 변경 대상·이유 | 영향 작업 | 처리 주체 | 상태·결과 Commit |
|---|---|---|---|---|---|
| REQ1-001 | PH1-PERSIST | 계약 확인에서 찾은 `persistence::Store`·Journal 공백. (1) `crates/schema/src/journal.rs` `JournalKind`에 `WorkspaceChanged`·`BudgetChanged`·`UsageRecorded` 추가(해당 쓰기에 맞는 종류가 없음). (2) `crates/core/src/persistence/mod.rs`: `stateVersion` 필드가 없는 Plan·예산 장부의 버전을 돌려주는 `Versioned<T>`, Journal 전용 쓰기(`DecisionApplied`·`Control`), Context Snapshot·예산 장부 쓰기, 같은 멱등 키 재적용을 알리는 오류, Provider 원본 이벤트의 Run별 저장·조회(§14.3), 사용량·검증·Run Session·Snapshot 등 조회 추가. (3) 의존성 `rusqlite`(bundled SQLite, 동기 API가 `Store`와 맞음). Wire 계약의 기존 필드·메서드는 바꾸지 않음 | SCHED, HOST, MASTER, CONTEXT, WORKSPACE, VALIDATION, EXT(생성 타입) | CONTRACT·INTEGRATION(동일 담당), 사용자가 PERSIST·SCHED를 통합 담당에게 지정 | 완료(`fc4b79e`·`77dfabb`, 통합 `f743ef4`). Spec v1.5.12 반영. Schema 2개 파일 갱신, Extension 생성 타입 회귀 통과 |
| REQ1-002 | PH1-SCHED | H0에서 검토 대행으로 쓴 `scheduler::Scheduler`·`RunExecutor`를 구현에 맞게 변경. (1) `on_run_event(ProviderEvent)` → `on_run_finished(RunReport)`: 이벤트 해석·종료 판정은 HOST, Scheduler는 확정된 종료·중단 보고만 받음. (2) `create_task` → `register_tasks`(마스터·사용자)·`delegate_task`(Worker), `request_run`이 `SessionRequest`를 받고 `RunAdmission{Started,Queued}` 반환. (3) 추가: `begin_validation`·`on_validation_finished(task, validation)`·`begin_wait`·`end_wait`·`complete_task`(`propose_completion` 개명)·`reconcile_task`·`enforce_deadlines`. (4) 삭제: `Scheduler::answer_provider_approval`·`RunExecutor::answer_approval`(Scheduler가 쓰지 않음, 승인 응답 경로는 HOST·MASTER·VALIDATION이 `ProviderApprovalRequest` 위에서 정함). (5) 새 Port `SchedulerPolicy`(MASTER 정식 정책이 구현): `budget_profile`·`child_profiles`·`authorize_run`·`completion_rule`. (6) `ContextBuilder::build`의 Snapshot은 `runId`가 그 Run, `snapshotId`가 `RunContext.contextSnapshotId`와 같아야 함(주석, CONTEXT 경로). (7) `SchedulerError`에 `DependencyCycle`·`StartFailed{confirmed}`·`Conflict`, `RecoveryReport` 항목 변경. Wire 계약(`telos-schema`)은 바꾸지 않음 | HOST, MASTER, MCP, VALIDATION, CONTEXT (모두 착수 전) | CONTRACT·INTEGRATION(동일 담당), SCHED 담당 직접 | 완료(`4751f30`·`371917b`, 통합 `7a4ad16`). Spec v1.5.13 반영, 착수 지시 §3.2·§3.3·§3.9 갱신 |
| REQ1-003 | PH1-CLAUDE(초안), CONTRACT 판정 | Provider 사이에 같아야 하는 규칙을 `telos-schema`로 옮김. (A) Task MCP 자격 파일 경로를 MCP 서버 프로세스에 넘기는 환경 변수 `TELOS_TASK_MCP_CREDENTIAL_FILE`을 상수로. (B) Provider 승인 요청 `action` 낱말(`command_execution`·`file_change`·`mcp_tool_call`·`permissions`·`tool_use`)을 상수로 두고 `masterApprovableActions`의 Provider 행위도 같은 낱말을 씀, `argsDigest` 계산 함수(키 정렬 압축 JSON의 SHA-256, `sha256:<hex>`)를 공용으로. (C) `capsule` 모드는 `capsuleVersionId` 필수(Scheduler가 Snapshot의 Capsule Version으로 채우고 없으면 실행하지 않음) | CODEX·AGY(착수 전, §3.8 반영), CLAUDE(상수 교체), SCHED, MASTER, MCP, CONTEXT | CONTRACT·INTEGRATION(동일 담당) | 완료(`2101fdc`, 통합 `33e8292`). Spec v1.5.14, 착수 지시 §3.8, Schema 5개 재생성, Extension 회귀 통과 |
| REQ1-004 | PH1-ARTIFACT | `persistence::Store`에 참조가 남은 Artifact Checksum 목록 조회 `referenced_artifact_checksums()` 추가(정리가 다른 Version과 공유하는 내용을 지우지 않도록). Wire 계약 변경 없음 | ARTIFACT, PERSIST | INTEGRATION(동일 담당) | 완료(`dd13ac4`, 통합 `dda0a04`). Spec v1.5.15 |
| REQ1-005 | PH1-CONFIG(초안) | Run별 최종 설정·출처 보존(§13.1): `ContextSnapshot`에 `resolvedConfig: Option<ResolvedConfig>` 추가. 이전 기록은 생략 허용, 새 Run은 Digest 일치 검사 | CONTEXT, PERSIST, SCHED, HOST, EXT(생성 타입) | CONTRACT(동일 담당), PH1-CONTEXT 착수 때 처리 | 완료(`402d3a3`, Spec v1.5.17). [PH1-CONFIG 증거](evidence/PH1-CONFIG/README.md) §6.2, [PH1-CONTEXT 증거](evidence/PH1-CONTEXT/README.md) |

## 5. H0 계약 범위와 등록 경로

공유 타입은 `crates/schema/src/`, 시험은 `crates/schema/tests/`, Core 서비스 인터페이스는 `crates/core/src/<모듈>/mod.rs`입니다. 기준 Commit은 모두 `bac970e`입니다(2026-11-16 확정). 사용 작업이 모두 미배정이라 확인은 통합 담당(`claude-opus-5.5/session-c9336d2c`)이 검토 대행으로 했습니다. 근거는 Spec의 해당 절과 대조한 Contract 시험의 통과입니다(Workspace 225개 통과·42개 무시, strict clippy·fmt, Extension 32개, Schema 118개 최신). 각 작업 담당은 착수 때 자기 계약을 다시 확인하고, 바꿀 점이 있으면 §4 변경 요청으로 올립니다. 확인 전에는 그 계약을 사용 작업이 승인한 것으로 보지 않습니다.

| 계약 | 정의 경로 | 제공 / 사용 작업 | Contract 시험 | 계약 Commit |
|---|---|---|---|---|
| Task·Run·Session | `state.rs`(Plan·TaskRecord·RunRecord·SessionRecord·RunSession, 전이 함수) · `scheduler/mod.rs`, 구현 `scheduler/service.rs` | CONTRACT·SCHED / MASTER·PERSIST·MCP·EXT | `state_model.rs`, core `phase1_h0_interfaces.rs`, core `scheduler_tasks.rs`·`scheduler_runs.rs`·`scheduler_recovery.rs` | `b4032f6`, `b9c88cd`, `de5fd51`, REQ1-002 `4751f30`·`371917b`. **SCHED 담당 확인 완료(2026-11-17)** |
| 영속 기록 | `journal.rs`(RunIntent·ProcessEvidence·JournalEntry·멱등·DB 버전) · `persistence/mod.rs`(`Store`·`WriteBatch`), 구현 `persistence/sqlite.rs` | CONTRACT·PERSIST / SCHED·HOST·MASTER | `journal_contract.rs`, core `persistence_store.rs`·`persistence_recovery.rs` | `880e5c3`, `de5fd51`, REQ1-001 `fc4b79e`·`77dfabb`. **PERSIST 담당 확인 완료(2026-11-16)** |
| Task MCP | `mcp.rs`(도구 6종·TaskMcpScope·TaskMcpBinding), `RunContext.taskMcp` · `mcp/mod.rs` | CONTRACT·MCP / HOST·SCHED·세 Provider·MASTER | `mcp_contract.rs` | `f88fa84`, `de5fd51` |
| 산출물·검증 | `artifact.rs`·`validation.rs`(ValidationJob·ApprovalDecision) · `artifact/mod.rs`·`validation/mod.rs` | CONTRACT·ARTIFACT·VALIDATION / MASTER·CONTEXT·WORKSPACE | `verification_contract.rs` | `5ef9484`, `de5fd51` |
| Workspace | `workspace.rs`(WorkspaceRecord·ResourceLock·DiffSummary·SourceMergeRequest) · `workspace/mod.rs` | CONTRACT·WORKSPACE / SCHED·MASTER·VALIDATION·세 Provider | `workspace_contract.rs` | `5c65144`, `de5fd51` |
| 문맥 | `context.rs`(ContextSnapshot·StrategyFallback·CapsuleContent·UsageRecord) · `context/mod.rs` | CONTRACT·CONTEXT / 세 Provider·MASTER·SCHED | `context_contract.rs` | `8d84b01`, `de5fd51` |
| 마스터 결정·정책 | `policy.rs`(PermissionSet·BudgetProfile·BudgetLedger·ProviderApprovalRequest), `ApprovalRequiredPayload` 대상·Digest | CONTRACT·MASTER / SCHED·VALIDATION·HOST·세 Provider | `policy_contract.rs` | `e891221` |
| Local Core API | `api.rs`(Phase 1 메서드·`journal.entry`·`cursor_expired`·ConnectionScope) | CONTRACT·HOST / EXT·RN·SCHED·MASTER | `api_phase1_contract.rs` | `b81aaa3` |
| 설정 | `config.rs`(ConfigFile TOML·계층 규칙·ResolvedConfig·InstalledSetting) · `config/mod.rs` | CONTRACT·CONFIG / MASTER·RN·MCP·HOST | `config_contract.rs` | `f48eb27`, `de5fd51` |
| Capability 판정 | `judgment.rs`(CapabilityEvidence·PreflightReport·`judge`·`session_fallback`) | CONTRACT / 세 Provider·SCHED·CONTEXT·MASTER | `judgment_contract.rs` | `d074957` |

H0에서 다른 담당 경로에 넣은 Stub: `crates/core/src/execution/supervisor.rs`·`crates/schema/src/fixtures.rs`(`task_mcp: None`), `crates/core/src/api/server.rs`(새 메서드는 `unsupported_method`, `scope: None`), `crates/adapters/src/codex/run.rs`(`target`·`args_digest`: `None`). 모두 동작 변화 없는 컴파일 연결이며 Stub을 가용 기능으로 표시하지 않습니다. API 버전 `1.0` 상향은 HOST·EXT가 새 메서드를 연결하는 변경에서 합니다(H0 D13).

Core 연결은 SCHED↔PERSIST, SCHED↔HOST, SCHED↔WORKSPACE/CONTEXT/ARTIFACT/VALIDATION, MASTER/MCP/API↔SCHED, MCP↔HOST/세 Provider(Run별 자격 주입), HOST↔MASTER/VALIDATION(실시간 승인·제어 라우팅)의 공개 인터페이스·오류·취소 경계를 포함합니다(Spec §19.6.2). §18 P0 요구사항 95개와 §20.3 P0 시나리오 10건의 담당·필수 환경·시험 수준은 [수용 대조표](H0_ACCEPTANCE_MAP.md)에 등록했습니다. H3 때 실행 결과를 채우며, 목록 작성만으로 시험을 통과한 것으로 보지 않습니다.

이월 P1-1~6의 담당과 완료 경계는 Spec §19.6.6을 따릅니다. P1-4는 CODEX(SB-08·09), HOST(SB-13·18), 세 Provider·EXT·INTEGRATION(SB-16·17)이 나누어 검토합니다. P1-6(CI)은 INTEGRATION이 현재 보류 결정을 유지하고 변경 결정만 기록합니다.

## 6. 환경·운영 결정

Phase 0 배정표 §6의 결정(줄바꿈, Linux·Remote SSH Host `psyki-nas`, CI 보류, 대상 OS 우선순위, 실환경 시험 조건, 시험 세션 정리, RN 범위 등)을 그대로 이어받습니다. Phase 1에서 바뀌는 결정만 아래에 기록합니다.

| 항목 | 결정 | 상태 | 결정일 |
|---|---|---|---|
| Phase 1 진행 방식 | §19.6 병렬 절차, 계약 게이트(H0) 먼저, 통합 담당 유지, 이월 과제는 관련 작업에 편입 | 적용 | 2026-10-26 |
| 담당·위임 CLI·Linux·실환경 시험 | [진행 결정](OPERATING_DECISIONS.md) OD-01~26. 사용자 지정(Codex·Antigravity는 통합 담당이 CLI로 실행하고 세션 보존, Linux는 `Psyki-NAS`)과 통합 담당 권장안. 바꿀 때는 그 문서를 고침 | 적용 | 2026-12-27 |

Phase 0 환경의 설치 버전·로그인 상태가 현재도 같다고 가정하지 않습니다. 실제 시험 시 Host·탐지 경로·CLI/확장/RN 버전과 인증 조건을 다시 기록합니다. Linux SSH 명령 실행과 VS Code Remote SSH UI 증거는 구분합니다. 사용자 전역 MCP/Hook 설정 변경은 기존 결정에 따른 명시적 실행·확인 범위를 지킵니다.

## 7. 변경 기록

| 일시 (KST) | 기록자 | 변경 | 기준 Commit |
|---|---|---|---|
| 2026-10-26 18:20 | `claude-opus-5.5/session-c9336d2c` | Phase 1 착수 준비: 사용자 결정(병렬 절차·H0 먼저·통합 담당 유지·이월 과제 편입)에 따라 Spec v1.5.9 §19.6과 이 배정표 작성. PH1-INTEGRATION `in-progress`, 나머지 `unassigned` | Phase 0 최종 `master` |
| 2026-11-07 (시각 미기록) | `Codex / PH1-PLAN-REVIEW` | 사용자 요청으로 계획 초안 리뷰·수정. H0 Core 인터페이스·확인 목록, 17개 작업과 이월 책임, H3 E2E-13·14·코딩·실패 경로, 초안/운영 원본 구분 보완. 담당 배정·지원 판정·게이트 변경과 기능 구현·실환경 시험 없음 | 초안 `441a89e`, 비교 `master` `4bb6ed4` |
| 2026-11-07 17:44 | `gemini-4-argon/session-c2e931ec` | 사용자 요청으로 Codex 리뷰 수정본(`06ea45a`) 추가 리뷰·보완: H0 Task MCP Run별(`RunContext`) 자격 주입 경계·Capsule(SB-11) 정책 허용(`PH1-MASTER`) 및 전달 경계·HOST↔MASTER/VALIDATION 실시간 승인/제어 라우팅 명시, §19.6.3 작업별 P0 요구사항(`SESS`·`DELEG-06/09`·`COMM-10`·`VERIFY-06`·`SAFE-11/12/14`) 및 `docs/phase-0/WORK_ALLOCATION.md` 보존 경로 보완, §19.6.6 지원 백로그(`SB-01~19`) 매핑 정합화 | `06ea45a` |
| 2026-11-07 18:09 | `claude-opus-5.5/session-c9336d2c` | 두 리뷰 검토: 작업 17개·E2E-13·14 보완, 책임 경계·H0 계약 보강, 요구사항 ID 25개 실재 확인, §18 P0 전 항목의 작업 배정 확인. 정정: SB-19(RN 관찰 한계)를 UI 범위로 인용한 3곳 수정(`b24120d`). 사용자 결정: 이번 리뷰는 직접 배정이라 REQ1 제출 없이 수용. 최신 `master` 위로 Rebase(이전 Hash `441a89e`→`56f6091`, `06ea45a`→`9626249`, `ea209cd`→`274ea35`) 뒤 **사용자 확정으로 병합 `c696cb4`**. 운영 원본으로 전환 | `c696cb4` |
| 2026-11-07 18:15 | `claude-opus-5.5/session-c9336d2c` | 사용자 지정: PH1-CONTRACT를 통합 담당이 겸임(`unassigned → in-progress`). H0 결정 사항 D1~D13·사전 작업 A1~A3 정리(`ff29e3f`). 발견: Claude Code 2.1.318·Antigravity 1.5.2로 갱신돼 검증 버전 밖(A1) | `ff29e3f` |
| 2026-11-10 20:46 | `claude-opus-5.5/session-c9336d2c` | A1(CLI 버전 변경 재시험: Claude 2.1.318 9개·Antigravity 1.5.3 8개 통과)·A2(Antigravity Workspace 플러그인 + 세션 한정 권한으로 MCP 주입 성공) 기록(`2088bb5`). 사용자 결정: H0 결정 D15는 (b) 요약 원본 조사, 나머지 14개 권장안(`38cccec`) | `38cccec` |
| 2026-11-10 20:52 | `claude-opus-5.5/session-c9336d2c` | 사용자 지시: H0 D15(b) 조사 완료. Antigravity 요약 DB는 `jetbox_summaries_proto.pb`에서 다시 만들어짐. 원본·DB·`last_conversations.json`의 시험 항목 52개를 백업 후 함께 삭제, CLI 시작·실제 세션 뒤에도 유지 확인. 정리 도구를 증거로 등록(`4a24f65`). 후속: PH1-AGY 시험 정리 함수에 반영 | `4a24f65` |
| 2026-11-10 20:55 | `claude-opus-5.5/session-c9336d2c` | 사용자 지시로 H0 계약 작업 착수. Branch `ph1/contract`, Worktree `D:\worktree\TelosWeaver\ph1-contract`, 기준 `b7655c1`. 첫 커밋 Spec v1.5.11(H0 결정 D1~D14 반영, `86d7c8b`) | `b7655c1` |
| 2026-11-11 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | H0 계약 10종(`b4032f6`~`d074957`)과 Spec v1.5.11 반영, 사용자 결정(a)에 따라 미배정 모듈의 Core 서비스 인터페이스를 검토 대행으로 작성(`de5fd51`), 수용 대조표·문서 정합화(`12c59c5`) 뒤 `master`에 병합(`bac970e`). PH1-CONTRACT `in-progress → review`, H0 `준비 중 → 사용자 판정 대기`, §5 계약 기록 | `bac970e` |
| 2026-11-16 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | **사용자 확정: H0 통과.** 공통 계약 기준 Commit `6a4f58a → bac970e`. PH1-CONTRACT `review → integrated`, H1 `대기 → 준비 중`. 1차(PERSIST·SCHED·CONTEXT·WORKSPACE·ARTIFACT·CONFIG·RN·세 Provider)·2차(MCP·VALIDATION·MASTER·HOST·EXT) 착수 가능 표시, 착수 지시 [H0_KICKOFF.md](evidence/PH1-INTEGRATION/H0_KICKOFF.md) 등록. 담당 지정은 사용자 몫이며 이 기록은 배정이 아님 | `bac970e` |
| 2026-11-16 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | 사용자 지시: PH1-CODEX는 Codex, PH1-AGY는 Antigravity가 각자 맡음(`unassigned → reserved`, 착수 때 담당이 자기 행 기록). PH1-CLAUDE는 통합 담당의 Claude 서브 에이전트로 진행(`unassigned → in-progress`, Branch `ph1/claude`, Worktree `D:\worktree\TelosWeaver\ph1-claude`). 착수 지시 §3.8에 Provider별 할 일·완료 기준 구체화(`c5963c5`) | `c5963c5` |
| 2026-11-16 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | 사용자 지시: PH1-PERSIST·PH1-SCHED를 통합 담당이 직접 맡음. PERSIST `unassigned → in-progress`(Branch `ph1/persist`, Worktree `D:\worktree\TelosWeaver\ph1-persist`), SCHED `unassigned → reserved`(PERSIST 통합 뒤 착수). PERSIST 계약 확인: `Store` 인터페이스·Journal 종류의 공백을 REQ1-001로 제출·채택 | `0abe108` |
| 2026-11-16 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | PH1-PERSIST 통합: `SqliteStore`(조건부 쓰기·Journal·실행 의도·멱등·잠금·Schema 버전·백업)와 REQ1-001 처리, Spec v1.5.12. Windows에서 시험 24개와 전체 249개 통과, Linux 미검증. `in-progress → integrated`, 병합 `f743ef4`, Worktree·Branch 삭제. 공통 계약 기준 Commit `bac970e → f743ef4`. PH1-SCHED `reserved → in-progress`(Branch `ph1/sched`, Worktree `D:\worktree\TelosWeaver\ph1-sched`). PH1-CLAUDE 서브 에이전트는 사용량 한도로 한 번 중단됐다가 재개 | `f743ef4` |
| 2026-11-17 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | 사용자 지시로 통합 담당 작업을 다른 모델에 인계하기 위해 상태를 정리. PH1-SCHED: 구현과 시험 32개를 `ph1/sched` `4751f30`에 커밋(전체 283개 통과, clippy·fmt 통과), Spec 반영·증거·병합은 남음. PH1-CLAUDE: 서브 에이전트가 `ph1/claude` `8a32cdf`까지 완료 보고(사용량 한도로 세 번 중단 뒤 재개), `in-progress → review`, 검수 전. 남은 일과 아직 문서에 없는 설계는 [HANDOFF.md](evidence/PH1-INTEGRATION/HANDOFF.md)에 기록. 담당자 ID 변경은 받는 쪽이 기록 | `e25a102` |
| 2026-11-17 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | 인계 문서에 따라 작업 재개(모델 교체, 담당자 ID 동일하여 변경 없음). PH1-SCHED 계약 변경 REQ1-002 제출·채택(영향 작업 모두 착수 전) | `db80121` |
| 2026-11-17 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | PH1-SCHED 통합: `TaskScheduler`와 시험 32개, REQ1-002 처리, Spec v1.5.13, 착수 지시 정합. 병합 뒤 `master`에서 전체 283개 통과·clippy 경고 없음(Windows), Linux 미검증. `in-progress → integrated`, 병합 `7a4ad16`, Worktree·Branch 삭제. 공통 계약 기준 Commit `f743ef4 → 7a4ad16` | `7a4ad16` |
| 2026-11-17 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | PH1-CLAUDE 검수·통합: 수정 범위가 독점 경로 안인지 확인, 승인·취소·Task MCP 주입 코드 검토, 일회용 Worktree의 병합 결과에서 전체 303개 통과·clippy·fmt 확인(Windows). `review → integrated`, 병합 `c9df89e`, 지원 백로그 반영 `359c544`, Worktree·Branch 삭제, 시험 세션 정리. 변경 요청 초안 3건을 REQ1-003으로 채택 | `c9df89e` |
| 2026-11-17 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | REQ1-003 처리·통합(`33e8292`): `telos-schema`에 Task MCP 자격 경로 환경 변수·승인 행위 낱말·인자 Digest 함수·Capsule Version 검사, Claude Adapter의 계약 상수 사용, Scheduler의 Capsule Version 전달. 병합 뒤 전체 307개 통과·clippy·Schema·Extension 32개(Windows). 공통 계약 기준 Commit `7a4ad16 → 33e8292` | `33e8292` |
| 2026-12-27 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | 사용자 지시(Phase 1 완성, Codex·Antigravity는 통합 담당이 CLI로 실행): [진행 결정](OPERATING_DECISIONS.md) `0230d85` 작성. PH1-CODEX·PH1-AGY `reserved → in-progress`(CLI 세션 ID 기록), PH1-CONFIG·PH1-RN `unassigned → reserved`(Codex), PH1-ARTIFACT `unassigned → in-progress`, WORKSPACE·CONTEXT·HOST·MASTER·MCP·VALIDATION·EXT `unassigned → reserved`(통합 담당). 환경 점검 세션(시험, 병합 때 정리): Codex `01a2b33c-007f-7083-a13e-fcfb94bd6ba5`, Antigravity `405467e9-5f2d-4188-89ae-ca13524a2033` 외 1건 | `0230d85` |
| 2026-12-27 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | 1차 통합: PH1-ARTIFACT(`dda0a04`)·PH1-CODEX(`7c59868`)·PH1-CONFIG(`f7c9b07`)·PH1-WORKSPACE(`03f2f5f`)·PH1-AGY(`f27bff2`) `→ integrated`, Spec v1.5.15·v1.5.16, REQ1-004 완료·REQ1-005 접수. 실환경: Codex Windows·Linux 각 14/15, Antigravity 각 13/13(통합 담당 실행). 병합 뒤 `master` `80679f8`에서 전체 391개 통과·clippy·fmt(Windows). Worktree·Branch(로컬·`Psyki-NAS`) 삭제, Antigravity 실험 대화 13건·Linux 시험 색인 3건 정리, Antigravity 환경 점검 세션 2건(`405467e9-…`·`0edd1a4f-…`) 정리. Codex 환경 점검 Thread `01a2b33c-007f-7083-a13e-fcfb94bd6ba5`는 VS Code 확장이 쓰고 있어 Archive 보류(`thread/archive` 거부). PH1-RN `reserved → in-progress`(Codex 사용량 한도로 중단, 재설정 뒤 재개) | `80679f8` |
| 2026-12-27 (시각 미기록) | `claude-opus-5.5/session-c9336d2c` | PH1-CONTEXT `reserved → integrated`(병합 `3e778a2`, Spec v1.5.17 `0a09d98`, 백로그 SB-11 `cac8f45`), REQ1-005 완료. Windows·Linux(`psyki-nas`) 각 전체 399개 통과·clippy. Worktree·Branch(로컬·`Psyki-NAS`) 삭제, `Psyki-NAS`에 남은 `ph1/agy` Worktree·Branch도 삭제 | `cac8f45` |
