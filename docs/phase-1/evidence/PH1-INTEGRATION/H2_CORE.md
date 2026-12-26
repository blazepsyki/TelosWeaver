# H2 Core 통합 — 마스터 결정 kind·개입·검증 연결

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-MASTER(H2), PH1-HOST(H2: 승인 라우팅·개입), PH1-INTEGRATION |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) |
| Branch / Worktree | `ph1/h2core` / `D:\worktree\TelosWeaver\ph1-h2core` |
| 기준 Commit | `879a257` (`master`) |
| 계약 변경 | 없음(Wire·Trait 그대로). 진행 결정 OD-34 |

## 1. 수정 파일

- `crates/core/src/integration/phase1.rs`: `Phase1Core.approvals`(`StoreApprovalService`)·`validator`(`LocalValidator`), `plan_deps()`
- `crates/core/src/master/plan.rs`: `answer_action`·`request_validation`·`request_rework`·`ask_user`·`propose_completion` 집행, Plan 상태에 `pendingApprovals`·`openQuestions`
- `crates/core/src/master/questions.rs`(새 파일): 사용자 질문·답 기록
- `crates/core/src/master/output.rs`: 마스터 Prompt에 새 kind 설명
- `crates/core/src/policy/validator.rs`, `policy/mod.rs`: `validate_phase1`, `PHASE1_EXECUTED_KINDS`, Task·Revision·질문 검사
- `crates/core/src/execution/host.rs`: `PendingProviderApproval`, `pending_approvals`, `answer_approval`
- `crates/core/src/scheduler/service.rs`: 마스터 제어 Turn을 Provider 동시 실행 수에서 제외(OD-34)
- `crates/core/src/api/phase1.rs`: `interventions.list`·`interventions.answer`
- `crates/core/tests/phase1_h2.rs`(새 파일, 시험 4개), `tests/fixtures/host/phase1.rs`(가짜 Provider `approve` 모드·받은 답 기록), `tests/master_plan.rs`·`tests/phase1_h1.rs`(`plan_deps()` 사용)

## 2. 구현한 기능

### 2.1 마스터 결정 kind (§4.2)

- 검증은 Phase 1 전용 `validate_phase1`가 합니다. 여기서는 여덟 kind를 모두 받습니다. Phase 0 `validate`는 그대로 세 kind만 받습니다.
- Task를 가리키는 kind(`request_validation`·`request_rework`·`propose_completion`)는 Task가 Plan에 있고 Revision이 현재와 같은지 확인합니다. `ask_user`는 질문이 비어 있지 않은지, 관련 Task가 있는지 확인합니다.
- `request_validation`: 계약의 검증 ID를 고르고, 목록이 비면 필수 검증 전부를 씁니다. 검증 대상은 그 Run이 그 Revision에서 낸 출력 가운데 `targetOutputNames`에 맞는 Version입니다. 검증 Job은 `LocalValidator::start`로 시작합니다. 결과는 Scheduler(`on_validation_finished`)가 Task 상태에 반영합니다.
- `request_rework`: `Scheduler::request_rework`로 넘깁니다.
- `propose_completion`: `Scheduler::complete_task`로 넘깁니다. 상태나 승인 조건을 아직 채우지 못한 경우(`InvalidTransition`)에는 거부하지 않습니다. 대신 `completionEvaluated{completed: false}`로 알려 마스터가 다음 Turn에서 판단하게 합니다.
- `ask_user`: 질문을 엽니다. 효과는 `userQuestionOpened{questionId}`입니다.
- `answer_action`: 이 Plan에 대기 중인 Provider 승인 요청에만 답할 수 있고, 행위가 현재 정책의 `masterApprovableActions`에 있어야 합니다. 없으면 `user_decision_required`로 거부하며, 이 경우 사용자가 답합니다. 답은 실행 감독이 그 Run의 Adapter(`answer_approval`)로 보냅니다.
- 마스터 Prompt의 Plan 상태에는 `pendingApprovals`(요청 ID·Task·행위·대상)와 `openQuestions`가 들어갑니다.

### 2.2 질문 기록 (`master::questions`)

- 질문 ID는 Plan마다 `<Plan ID>-q<번호>`입니다.
- 질문과 답은 저장소의 멱등 기록에 한 번씩 씁니다. scope는 각각 `user-question`, `user-question-answer`입니다. 따라서 Journal 정리와 관계없이 남습니다.
- 두 번째 답은 저장소가 거부하므로 답은 한 번만 반영됩니다.
- 열고 답할 때 Journal `Control`(`user-question-opened`·`user-question-answered`)을 함께 남깁니다.

### 2.3 Provider 승인 요청 (§4.3)

- 실행 감독은 응답 가능한 `approval_required` 이벤트를 받으면 요청 ID·Run·Task·Plan을 메모리에 둡니다.
- 답을 보내거나 Run이 끝나면 목록에서 뺍니다.
- Core를 다시 시작하면 목록은 사라집니다. 이전 Run은 재조정 대상입니다(§14.3).

### 2.4 개입 API (§17, UI-03)

- `interventions.list(planId)`는 세 가지를 보여 줍니다.
  - 열린 질문(`question`)
  - `Pending` 승인 기록(`approval`, `approvalId` 포함)
  - 대기 중인 Provider 요청(`approval`, ID `provider:<요청 ID>`)
- `interventions.answer`는 멱등 키를 받습니다.
  - 질문: 보기가 있으면 그 안의 `choice`, 아니면 `choice` 또는 비어 있지 않은 `text`만 받습니다.
  - 승인 기록: `approval` 답만 받고, `ApprovalService::decide(User)`로 결정합니다. 그 승인이 실행 중인 `human` 검증의 것이면 `LocalValidator::finish_human`으로 판정까지 확정합니다.
  - Provider 요청: 실행 감독이 Adapter로 바로 보냅니다.
  - 질문의 답과 승인 결정은 새 마스터 Turn으로 알립니다. Provider 요청은 Run이 바로 이어 가므로 알리지 않습니다.
- 이미 답한 질문이나 이미 결정한 승인에 다시 답하면 `conflict`, 모르는 ID는 `not_found`, 형식이 맞지 않는 답은 `invalid_request`입니다.

### 2.5 Provider 동시 실행과 마스터 (OD-34)

- 마스터 제어 Turn(`role: master`)은 Provider 동시 실행 수에 세지 않고 대기열에도 넣지 않습니다(§13.2 제어용 여유).
- 기본 상한 1(OD-31)에서 마스터와 Worker가 같은 Provider를 쓰면, Worker가 승인이나 자식을 기다리는 동안 마스터가 판단할 수 없었기 때문입니다.
- Worker끼리는 이전과 같이 상한을 지킵니다.

## 3. Stub·미지원·미검증

- Provider 승인 요청의 답을 `ApprovalDecision`으로 기록하지 않고, 기한 처리와 전달 직전 재확인도 하지 않습니다(Spec §4.3 요구, SB-27). 답은 메모리의 요청 표를 거쳐 Adapter로 바로 갑니다.
- Provider 승인 요청이 와도 마스터 Turn을 자동으로 시작하지 않습니다. 마스터는 다음 Turn의 Plan 상태에서 요청을 보고, 사용자는 `interventions.list`에서 봅니다.
- `human` 검증과 승인 기록의 연결은 검증 Job의 안내문(`awaiting user-only approval <ID>`)으로 찾습니다. Job 계약에 승인 ID 필드가 없어서입니다(PH1-VALIDATION 변경 요청 초안 1과 함께 검토).
- `complete_task`의 결과 검토 승인 재검사 강화(PH1-VALIDATION 초안 2)는 하지 않았습니다. 지금 완료 정책은 결과 승인을 요구하지 않습니다(`CompletionRule::default()`).
- 모든 시험은 가짜 Provider로 했습니다. 실제 Provider의 승인 요청 경로는 실환경 E2E에서 확인합니다.

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --test phase1_h2` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 실패 0개 | 4개 통과 | 0 | 통합, 실제 저장소·검증·승인·Scheduler, 가짜 Provider |
| `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all` | 2026-12-27 | 동일 | 회귀·경고 없음 | 432개 통과, 실패 0개, 무시 60개. clippy 통과 | 0 | 워크스페이스 회귀 |
| `cargo test --offline --workspace`, `host_linux -- --ignored`, `cargo clippy --offline --workspace --all-targets -- -D warnings`, `cargo fmt --all --check` | 2026-12-27 | Linux x64 / Psyki-NAS | 회귀·경고 없음 | 432개 통과, 실패 0개, 무시 62개. `host_linux` 1개 통과, clippy 통과, fmt 차이 없음 | 0 | 워크스페이스 회귀(`9d0a4c6`) |

| 시험 | 확인 |
|---|---|
| `validation_rework_and_completion_follow_master_decisions` | 재작업 뒤 `Ready`, 다시 실행, 필수 검증 전 완료 제안은 `completed: false`, 모르는 검증 ID·다른 Revision 거부, `file` 검증이 그 Run의 `report` 출력을 대상으로 `passed`, `Verified` 뒤 완료 제안으로 `Completed` |
| `ask_user_opens_a_question_answered_once_through_interventions` | 모르는 관련 Task 거부, 질문 ID `<plan>-q1`, 목록의 질문·보기, 보기 밖 답·승인 형식 답 거부, 답 접수·같은 키 재생·두 번째 답 충돌, 답을 담은 마스터 Turn 실행, 답한 뒤 목록에서 빠짐, 모르는 ID `not_found` |
| `human_validation_waits_for_the_users_approval` | `human` 검증이 사용자 전용 승인을 만들고 Task를 `WaitingUser`로 둠, 목록의 승인, 사용자 허용으로 판정 `passed`·`Verified`, 결정 주체 `user`, 다시 답하면 충돌 |
| `provider_approval_requests_go_to_the_master_or_the_user` | Worker 실행 중 마스터 Turn 실행(OD-34), 목록의 Provider 요청(`provider:<ID>`, 행위·대상), 정책 밖 행위에 대한 마스터 답 `user_decision_required`, 모르는 요청 거부, 사용자 답이 Adapter로 전달되고 Run 종료, 요청 목록 비움, 정책 허용 뒤 마스터 Prompt의 `pendingApprovals`와 마스터 답 전달 |
