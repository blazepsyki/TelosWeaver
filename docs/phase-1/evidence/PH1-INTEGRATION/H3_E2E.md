# H3 실환경 E2E — 실제 Provider로 돈 시나리오

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-INTEGRATION(H3 E2E), PH1-HOST(Claude 실시간 승인 설정) |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) |
| Branch / Worktree | `ph1/e2e` / `D:\worktree\TelosWeaver\ph1-e2e` |
| 기준 Commit | `51d429d` (`master`) |
| 계약 변경 | Wire 없음. `LaunchDefaults.claude_live_approval`(기본 끔, OD-36), 마스터 Prompt의 `propose_completion` 참조 형식 설명 |

## 1. 수정 파일

- `crates/core/tests/phase1/main.rs`(새 시험 대상 `phase1`, 실제 Provider, 모두 `#[ignore]`)
- `crates/core/src/execution/launch.rs`: `LaunchDefaults.claude_live_approval`
- `crates/core/src/integration/phase1.rs`: 설정이 켜져 있으면 Claude Adapter를 `ClaudeApprovals::Prompt`로 만듦
- `crates/core/src/master/output.rs`: `propose_completion`의 `artifacts` 항목 형식(`artifactId`·`versionId`) 설명
- `crates/core/src/api/phase1.rs`: 승인 요청 알림 문장에 남은 시간(분)

## 2. 시나리오

마스터는 실제 Provider(기본 Claude `haiku`)이며 단계마다 지시문을 받아 결정 하나를 냅니다. 결정이 거부되거나 다른 kind면 세 번까지 다시 묻습니다. Provider는 `TELOS_E2E_MASTER`·`TELOS_E2E_DRAFT`·`TELOS_E2E_REVIEW`·`TELOS_E2E_CODER`·`TELOS_E2E_APPROVER`(`provider:model`)로 바꿉니다.

| 시험 | 대응 | 확인 |
|---|---|---|
| `e2e01_draft_review_final` | E2E-01, E2E-13, TASK-09, MASTER-02, ART-01~03, VAL-01, SESS-07 | 비Git `directory` Workspace에서 Claude가 `draft.md`를 쓰고 `file` 검증 통과·완료. 다른 Provider(Agy) 검토 Task가 초안 출력을 `producerTaskId + outputName`으로 받아 Run 입력에 그 Version을 고정하고 `final.md`를 씀, `file` 검증 통과·완료. 원본 프로젝트 폴더는 그대로. 다른 Provider의 Session 포크 요청은 `permission_denied`("the source session belongs to another provider")로 거부. Agy Session의 `native-fork` 요청은 Capability가 없어 기본 Capsule로 대체(`fallback: native-fork → capsule`, `capability: native_fork`)되고 필수 입력은 그대로 |
| `coding_worktree_command_diff_complete` | §20.3 코딩 경로, GIT-01·04, VERIFY-01·02, WS-01 | Git 저장소에서 Task별 Worktree, Claude가 `src/lib.rs` 수정, Diff Artifact(`workspace-diff`)에 변경, 원본 Branch 파일은 그대로, `command` 검증(설정에 이름 붙인 `cargo-test`, 고정 Revision 임시 Worktree)이 종료 코드 0으로 통과, 완료 |
| `e2e14_worker_approval_routing` | E2E-14, MASTER-03, SAFE-05, VERIFY-03, UI-03(API 수준), SB-27, 이월 P1-2 | Claude 실행 중 승인을 켠 설정(OD-36, Bash를 차단 목록에서 뺌)에서 Worker가 `git --version`을 Bash로 부르려 하자 `approval_required`(행위 `command_execution`, 대상 `git --version`, 인자 Digest)가 오고 개입 목록에 승인 기록 ID·기한과 함께 보임. 정책이 사용자 전용이면 기록 `userOnly`, 마스터의 `answer_action`은 `user_decision_required`로 거부, 사용자 거부가 전달되어 명령은 실행되지 않고 결과는 `denied`, 기록 `denied`·주체 `user`, 같은 요청의 두 번째 답은 `not_found`. 정책에 `command_execution`을 넣고 재작업하면 요청 도착 때 마스터 Turn이 저절로 시작해 마스터가 허용, 기록 `consumed`·주체 `master`, 결과에 실제 `git version` 출력 |

## 3. 관찰과 미검증

- Agy(`gemini-4-carbon-low`)가 첫 실행에서 파일을 쓰려고 Bash를 부르다 헤드리스 `accept-edits` 정책에 자동 거부되어 Run이 실패했습니다(`tool_denied`, "headless mode auto-denied required actions (Bash)"). Worker 지시에 "파일 쓰기 도구로 쓰고 셸 명령은 쓰지 말 것"을 넣은 뒤로는 통과했습니다. 실패는 설명 가능한 거부로 기록되고 Task는 `Ready`로 돌아왔습니다.
- 마스터가 `propose_completion`의 `artifacts`에 ID 문자열이나 다른 필드를 넣어 두 번 거부된 뒤 세 번째에 맞췄습니다. 마스터 Prompt에 항목 형식을 적은 뒤의 실행에서는 첫 번에 받아들였습니다.
- 마스터가 막혔을 때(Writer 잠금으로 실행 거부가 반복될 때) 스스로 `ask_user`로 질문을 연 사례가 있었습니다.
- E2E-14 첫 시도에서 마스터가 알림의 UTC 기한(`2026-12-26T20:45Z`)을 현지 날짜(12-27)와 비교해 지난 기한으로 오해하고 사용자에게 물었습니다. 알림 문장에 남은 분을 함께 적은 뒤로는 바로 답했습니다. 시험은 마스터가 질문을 열면 사용자로서 "허용으로 답하라"고 답하도록 했습니다(이번 통과 실행에서는 질문 없이 답함).
- Linux(`psyki-nas`)는 Claude·Antigravity 로그인이 만료되어 실제 Provider 시험을 돌리지 못했습니다(사용자 재로그인 필요). Codex는 사용량 한도가 풀린 뒤 실행합니다.

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --test phase1 coding -- --ignored --nocapture --test-threads 1` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | 1개 통과(30초). 마스터·Worker Claude `haiku` | 0 | 실환경 |
| `cargo test -p telos-core --test phase1 e2e01 -- --ignored --nocapture --test-threads 1` | 2026-12-27 | 동일 | 통과 | 1개 통과(86초). 마스터·초안 Claude `haiku`, 검토·요약 Agy `gemini-4-carbon-low` | 0 | 실환경 |
| `cargo test -p telos-core --test phase1 e2e14 -- --ignored --nocapture --test-threads 1` | 2026-12-27 | 동일 | 통과 | 1개 통과(35초). 마스터·Worker Claude `haiku`. 앞선 두 번은 실패: 마스터가 기한을 오해해 질문(위 §3), 진단 추가 전 15분 대기 | 0 | 실환경 |
| `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check` | 2026-12-27 | 동일 | 회귀·경고 없음 | 436개 통과, 실패 0개, 무시 64개. clippy 통과, fmt 차이 없음 | 0 | 워크스페이스 회귀 |
| `cargo test --offline --workspace`, `host_linux -- --ignored`, `phase1_h2`(3회), clippy, `cargo fmt --all --check` | 2026-12-27 | Linux x64 / Psyki-NAS | 회귀·경고 없음 | 436개 통과, 실패 0개, 무시 66개. `host_linux` 통과, `phase1_h2` 매회 8개 통과, clippy 통과, fmt 차이 없음 | 0 | 워크스페이스 회귀(`4487eb3`). 실제 Provider E2E는 돌리지 않음(§3) |
| `cargo test -p telos-core --test phase1_mcp_live -- --ignored --nocapture --test-threads=1` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | 2개 통과(18.8초). Claude `haiku`. `real_worker_delegates_a_child_through_task_mcp`: Worker가 `mcp__telos__delegate_task`로 자식을 등록했고(깊이 1), Scheduler가 자식을 실제 Provider로 실행해 Executed가 됐습니다. 시험 설정은 `default` 예산의 Provider 동시 실행을 2로 둡니다. 기본값 1에서는 같은 Provider 자식을 지금 실행할 수 없어 위임이 거부됩니다(OD-31, DELEG-10) | 0 | 실환경(DELEG-01). 시험 세션 3개 삭제 |
| `TELOS_H1_PROVIDER=codex TELOS_H1_MODEL=gpt-6-luna cargo test -p telos-core --test phase1_mcp_live -- --ignored --nocapture --test-threads=1` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 처음 실패, 수정 뒤 통과 | 처음: 두 Run 모두 성공했지만 MCP 호출이 모두 `failed`. Codex rollout의 결과는 `user rejected MCP tool call`(Codex 0.180의 MCP 호출 승인을 `CodexApprovals::Deny`가 거부). Task MCP 서버에만 `default_tools_approval_mode = "approve"`(OD-38)를 준 뒤 2개 통과(21.8초): 보고, 위임 자식 실행 완료 | 0 | 실환경. Codex CLI `0.180.0-alpha.5.1` |
| 같은 명령 | 2026-12-27 | Linux x64 / Psyki-NAS | 통과 | 2개 통과(23.1초). Codex Worker 위임 자식 Executed | 0 | 실환경(DELEG-01 L) |
| `TELOS_E2E_CODER=codex:gpt-6-luna cargo test -p telos-core --test phase1 coding -- --ignored --nocapture --test-threads 1` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | 1개 통과(27.5초). 마스터 Claude `haiku`, 코더 Codex. 지시문 보강(`c4db632`) 전 | 0 | 실환경 |
| `TELOS_E2E_MASTER=codex:gpt-6-luna TELOS_E2E_CODER=codex:gpt-6-luna cargo test -p telos-core --test phase1 coding -- --ignored --nocapture --test-threads 1` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | 1개 통과(38.7초). 마스터·코더 Codex. 지시문 보강 전 | 0 | 실환경 |
| 같은 명령 | 2026-12-27 | Linux x64 / Psyki-NAS | 처음 실패, 수정 뒤 통과 | 처음: Codex가 명령 없이 파일 내용을 짐작해 `apply_patch`가 맞지 않아 빈 Diff. 시험 지시문에 파일의 다섯 줄을 넣은 뒤(`c4db632`) 1개 통과(31.4초) | 0 | 실환경(TASK-09·MASTER-01 L). Codex 시험 Thread Windows 15개·NAS 14개 Archive |
| `cargo test -p telos-core --test phase1_mcp_live real_conflicting -- --ignored --nocapture --test-threads=1`(Claude `haiku`, `TELOS_H1_PROVIDER=codex`로 Codex) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | Claude 26.2초, Codex 32.4초. Worker가 상충(8080·9090)을 `unresolved`로 보고하고, 마스터가 다음 단계 지시 없이 `ask_user`로 질문. 처음에는 마스터 입력에 Worker 보고가 없어 이 경로가 불가능했음(OD-39로 추가) | 0 | 실환경(E2E-02) |
| `cargo test -p telos-core --test phase1_mcp_live concurrency_limit -- --ignored --nocapture --test-threads=1`(Claude, Codex) | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | Claude 10.8초, Codex 12.0초. `delegate_task`가 "provider … is at its concurrency limit (1); the child cannot run now"로 거부, 자식 미등록, 부모 Executed | 0 | 실환경(E2E-04) |
| `TELOS_H1_PROVIDER=codex … phase1_mcp_live -- --ignored`(4개) | 2026-12-27 | Linux x64 / Psyki-NAS | 통과 | 4개 통과(60.7초): E2E-02, 위임, 거부, 보고. 시험 Thread 8개 Archive | 0 | 실환경 |
| `TELOS_AGY_CLI=~/.gemini/bin/agy TELOS_AGY_MODEL=gemini-4-carbon-low cargo test -p telos-adapters --test agy_environment -- --ignored --test-threads=1` | 2026-12-27 | Linux x64 / Psyki-NAS (`eddf366`, agy 1.6.4) | 통과 | 13개 통과(159초). 새 대화 파일 없음, 요약 색인 정리 0건 | 0 | 실환경 |
| `TELOS_E2E_MASTER=codex:gpt-6-luna TELOS_E2E_DRAFT=codex:gpt-6-luna TELOS_E2E_REVIEW=agy:gemini-4-carbon-low cargo test -p telos-core --test phase1 e2e01 -- --ignored --nocapture --test-threads 1` | 2026-12-27 | Linux x64 / Psyki-NAS (`eddf366`) | 통과 | 실패. 초안·검증·완료는 진행했지만 Agy 검토 Run이 `authentication`으로 실패. Phase 1 Daemon이 `vscodeListing`을 무시하고 항상 확장 데이터 폴더를 써서, Remote SSH에서 토큰이 없는 폴더를 씀(AGY-DATA-02). 시험 Thread 8개 Archive | 101 | 실환경 |
| 같은 명령에 `TELOS_E2E_HIDDEN_LISTING=agy` | 2026-12-27 | Linux x64 / Psyki-NAS (`f581af9`, 설정을 따르게 고친 뒤) | 통과 | 1개 통과(98초). 초안 Codex → 다른 Provider 포크 거부 → Agy 검토 → 검증 → Agy Capsule 요약(Native Fork 미지원 대체), 사용량 기록 15건. 시험 Thread 12개 Archive, Agy 대화 2건(brain·conversations)과 요약 색인 2건 삭제 | 0 | 실환경(TASK-09 L, OD-42) |
| `TELOS_CLAUDE_CLI=<확장 2.1.358> TELOS_HOST_ID=psyki-nas cargo test --offline -p telos-adapters --test claude_environment -- --ignored --test-threads=1` | 2026-12-27 | Linux x64 / Psyki-NAS (`af19b8d`, Claude 2.1.358) | 통과 | 17개 통과(94.41초). 시험 세션 폴더 18개 삭제. 증거 추가(`edce791`) 뒤 사전 점검 재실행에서 `answer_approval` `Supported` | 0 | 실환경 |
| `TELOS_E2E_HIDDEN_LISTING=agy TELOS_AGY_CLI=~/.gemini/bin/agy cargo test --offline -p telos-core --test phase1 -- --ignored --nocapture --test-threads 1` | 2026-12-27 | Linux x64 / Psyki-NAS (`af19b8d`) | 통과 | 3개 통과(127.75초): e2e01(마스터·초안 Claude `haiku`, 검토·요약 Agy `gemini-4-carbon-low` `hidden`), coding(마스터·코더 Claude), e2e14(마스터·Worker Claude). Claude 세션 폴더 7개, Agy 대화 2개·요약 색인 2행 삭제 | 0 | 실환경 |
| `phase1_mcp_live -- --ignored`(4개, Claude `haiku`) | 2026-12-27 | Linux x64 / Psyki-NAS (`62be5c0`) | 통과 | 4개 통과(50.01초): E2E-02, 위임, 거부, 보고 | 0 | 실환경 |
| 같은 시험 4개, `TELOS_H1_PROVIDER=agy TELOS_H1_MODEL=gemini-4-carbon-low TELOS_E2E_HIDDEN_LISTING=agy` | 2026-12-27 | Linux x64 / Psyki-NAS (`62be5c0`, agy 1.6.4) | 통과(필수 아님) | 3개 통과(보고·위임·동시 실행 거부). E2E-02 1개 실패(두 번 재현): Agy Worker가 읽기 전용 Task에서 `Bash`를 쓰려다 headless 자동 거부(`tool_denied`)로 11초 만에 Run `Failed`, Task는 재시도용 `Ready`. Core 동작은 정상이고 모델 행동 문제. 시험이 실패한 Run을 기다리느라 600초를 쓰던 것을 고침(Run 종료 감지, 진단 출력) | 101 | 실환경(모델 호출) |
| `cargo test --offline --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check` | 2026-12-27 | Windows 11 x64 / Psyki-HOME, Linux x64 / Psyki-NAS (`a24c601`) | 회귀·경고 없음 | 각 451개 통과, 실패 0개(무시 W 71, L 73). Linux 첫 실행에서 `claude_adapter::detect_reports_tested_versions_as_supported`가 Linux 승인 증거 추가로 실패해 기대값을 고침 | 0 | 워크스페이스 회귀 |

관찰: Windows에서는 Claude·Codex Worker의 보고가 한국어였고 Linux Codex는 영어였습니다. Windows의 사용자 전역 지침(`~/.claude/CLAUDE.md` 등)이 Worker Run에 읽히는 것으로 보입니다. 기능 판정에는 영향이 없지만 지침 출처 고정(CTX-03)의 범위를 다시 확인할 항목입니다.

