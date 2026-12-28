# Phase 1 수용 대조표 (H0 등록)

Spec §19.6.2와 배정표 §5에 따라 §18의 P0 항목·혼합 단계 항목의 P0 부분, §20.3 P0 시나리오를 담당 작업·필수 환경·시험에 연결합니다. H0에서는 목록만 등록하고 결과 열은 비워 둡니다. H3에서 실제 실행 결과와 증거를 채우며, 목록이 있다는 이유로 통과로 보지 않습니다.

- 작성: `claude-opus-5.5/session-c9336d2c` (PH1-INTEGRATION), 2026-11-11
- 담당 열은 §19.6.3의 작업 ID에서 `PH1-`를 뺀 이름입니다. 첫 번째가 주 담당, 뒤는 연계 작업입니다. 담당이 정해지면 착수 때 자기 행을 확인하고 변경이 필요하면 변경 요청으로 올립니다.
- 시험 수준: **C** Contract·단위 시험, **I** Core 통합 시험(Mock Provider 허용), **E** 실환경(실제 CLI·확장·RN). E가 있는 항목은 Mock 통과만으로 완료하지 않습니다.
- 필수 환경: **W** Windows 로컬, **L** Linux `psyki-nas`(SSH 명령), **R** VS Code Remote SSH UI. Phase 0 G3의 환경 결정을 이어받으며(배정표 §6), 바꾸려면 사용자 결정이 필요합니다. 필수 환경을 검증하지 못하면 H3를 보류합니다.
- 시험 경로는 각 작업의 독점 경로 규칙(`crates/core/tests/<모듈>_*.rs`, Adapter·Extension·RN은 각 경로)을 따릅니다. E2E는 `crates/core/tests/phase1/`(INTEGRATION)에 둡니다.


**H3 결과 표기(2026-12-27, `claude-opus-5.5/session-c9336d2c`):** 기준은 `master` `dad043c`의 워크스페이스 회귀(Windows·Linux 각 Rust 443개 통과, 실패 0개)와 실제 Provider 시험 증거([H3 E2E](evidence/PH1-INTEGRATION/H3_E2E.md) 등)입니다. "C·I W·L"은 그 시험이 두 Host 회귀에 들어 있고 통과했다는 뜻이고, "E W"는 실제 CLI·확장으로 Windows에서 통과했다는 뜻입니다. **충족**은 표의 필수 수준·환경을 모두 채운 것(필수가 아닌 환경의 미실행은 적어 둠), **부분**은 일부 수준·환경만 채운 것, **미검증**은 화면 확인이 남은 것, **미충족**은 구현이 없는 것입니다. 2026-12-27 PH1-RN·Codex 실환경 반영 때 "충족(W)" 표기를 이 기준으로 바로잡았습니다. 돌리지 않은 시험은 통과로 적지 않았습니다.

## 1. §18 요구사항

### 1.1 Task·마스터·Provider (§18.1)

| ID | P0 범위 | 담당 | 수준 | 환경 | 결과 (H3) |
|---|---|---|---|---|---|
| TASK-01 | Task 생성·수정·조회·취소, Revision | SCHED, PERSIST, HOST | C·I | W | 충족. C·I W·L: `scheduler_tasks`(registration_*), `persistence_store::conditional_writes_follow_versions`, `master_controller::request_cancel_cancels_the_task_run` |
| TASK-02 | Task별 Provider/Model/Role, 시작 전 검사 | SCHED, CONFIG, 세 Provider | C·I·E | W | 충족. C·I W·L: `master_validation::create_tasks_permission_and_limit_violations_are_rejected`, `host_executor::policy_rejects_runs_outside_the_configured_ceiling`, `config_layers::provider_switch_never_inherits_an_unrelated_model`. E W: Claude·Agy Worker(`phase1::e2e01`, `phase1_mcp_live`). E W·L: Codex Worker(`phase1_mcp_live` `TELOS_H1_PROVIDER=codex`, `phase1::coding_*` `TELOS_E2E_CODER=codex:…`, Codex `gpt-6-luna`(OD-38)) |
| TASK-03 | Provider/Host별 큐·동시성 상한 | SCHED | C·I | W | 충족. C·I W·L: `scheduler_runs::concurrency_limit_queues_requests_in_order`, `phase1_h2`(마스터 Turn은 상한 밖, OD-34) |
| TASK-05 | 의존·순환 검사 (P1 DAG 병렬 제외) | SCHED | C | W | 충족. C W·L: `scheduler_tasks::registration_checks_dependencies_and_cycles`, `master_validation::create_tasks_tree_and_dependency_checks` |
| TASK-06 | 실패 분류·Timeout·재시도·취소·최종 상태 | SCHED, HOST | C·I | W | 충족. C·I W·L: `scheduler_runs`(failures_retry_only_within_the_limit, run_timeout_stops_the_run_and_counts_as_failure, cancel_wins_over_a_late_success, rejected_start_and_lost_start_response_differ), `host_execution`(cancel_*) |
| TASK-09 | 코딩·비코딩 Task를 같은 기본 모델로 실행 | MASTER, SCHED, INTEGRATION | I·E | W·L | 충족. I·E W: 같은 마스터 모델(Claude `haiku`)로 비코딩 `phase1::e2e01`·코딩 `phase1::coding_worktree_command_diff_complete` 통과. L: 같은 마스터 모델(Codex `gpt-6-luna`)로 코딩 `phase1::coding_*`와 비코딩 `phase1::e2e01`(초안 Codex, 검토·요약 Agy, OD-42) 통과 |
| TASK-10 | 기본 Workspace·권한·출력 계약 (P1 확장 Profile 제외) | SCHED, WORKSPACE, ARTIFACT, MASTER | C·I | W | 충족. C·I W·L: `workspace_modes`, `artifact_outputs::output_contract_check_reports_each_problem`, `host_executor::missing_required_outputs_fail_the_run` |
| MASTER-01 | 마스터 Provider 선택, 구조화 결정 검증 | MASTER, CONFIG | C·I·E | W | 충족. C·I W·L: `master_controller`(malformed_*, master_output_parsing_is_strict), `master_validation`. E W: Claude 마스터(`phase1_h1`, `phase1::*`). E W·L: Codex 마스터(`phase1::coding_worktree_command_diff_complete`, `TELOS_E2E_MASTER=codex:gpt-6-luna`). Agy 마스터 실환경 미실행(필수 아님) |
| MASTER-02 | 위임·Worker 요청·검증·재작업·통합 총괄 | MASTER, SCHED, VALIDATION | I·E | W | 충족. I W·L: `phase1_h2::validation_rework_and_completion_follow_master_decisions`. E W: `phase1::e2e01`·`coding_*`(위임·검증·완료), `e2e14`(재작업) |
| MASTER-03 | 권한 안의 판단과 사용자 개입 구분 | MASTER, HOST, EXT | C·I | W | 충족. C·I W·L: `phase1_h2`(ask_user_*, provider_approval_*), `validation_approvals::approval_user_only_rejects_master_and_enforces_master_approvable_actions`. E W: `phase1::e2e14`. UI 부분은 UI-03 |
| MASTER-04 | Epoch·중복 차단·안전 보류 (P1 자동 재개 제외) | MASTER, PERSIST, SCHED | C·I | W | 충족. C·I W·L: `master_controller::late_decisions_from_old_master_runs_or_epochs_are_rejected`, `master_plan::decisions_from_stale_runs_or_epochs_are_rejected`, `scheduler_tasks::stale_or_held_master_cannot_change_tasks` |
| MASTER-05 | 마스터 사용량·예산을 Plan에 포함 | MASTER, CONTEXT | C·I | W | 충족. C·I W·L: `phase1_h2::validation_rework_and_completion_follow_master_decisions`(마스터·Worker 사용량이 Plan 사용량에 포함), `host_executor::worker_run_records_events_usage_and_outputs` |
| AGENT-01 | Provider/Model/Role 분리, 같은 역할의 Provider 교체 | 세 Provider, SCHED | I·E | W | 충족. I W·L: `phase1_h2`(Task별 Provider). E W: Claude·Agy 교체(`phase1_mcp_live`의 `TELOS_H1_PROVIDER`, `phase1::e2e01`). E W·L: Codex로 교체(`phase1_mcp_live`, `phase1::coding_*`) |
| AGENT-02 | 세 Provider 신규 Managed Run의 공통 결과·오류 | CODEX, CLAUDE, AGY | C·E | W·L | 충족. C W·L: Adapter 시험(`claude_adapter`·`agy_adapter`·Codex 단위). E: Claude·Agy Windows 실환경(PH1-CLAUDE·PH1-AGY 증거), Codex Windows·Linux 15개 중 14개(PH1-CODEX 증거), Codex Phase 1 Task MCP·코딩 E2E W·L(OD-38 수정 뒤). Agy Linux 실환경 13/13(`agy_environment`, `eddf366`). Claude Linux 실환경 17/17(`claude_environment`, CLI 2.1.358, `af19b8d`·증거 `edce791`) |
| AGENT-03 | 필수 Capability 탐지 (P1 상세 진단 제외), 판정 기준(이월 P1-1) | 세 Provider, CONTRACT | C·E | W·L | 충족. C W·L: `detect_*`·`preflight_*`·`removed_option_makes_dependent_capabilities_unverified`. E W: `env_preflight_passes_and_capabilities_follow_the_evidence`(Claude·Agy). Linux 사전 점검 실환경은 Codex·Agy(`env_preflight_passes_and_capabilities_follow_the_evidence`, `eddf366`), Claude(`env_preflight_passes_and_capabilities_follow_the_evidence`, 2.1.358, Linux `answer_approval`까지 `supported`) |
| AGENT-05 | 확장 대화 목록 표시 `listed`/`hidden`, 판정 근거, 이중 조작 방지 | 세 Provider, CONFIG | E | W·R | 부분. E W: `claude_environment::env_vscode_listing`, `agy_environment::env_vscode_listing_summaries_and_workspace_filter`, 실제 Worker 세션이 확장 목록에 남는지(OD-23 사용자 확인 대기). R 미검증. Agy 1.6.4 헤드리스 대화는 `listed`여도 확장 목록에서 빠지므로(`non_top_level`) Agy는 기록·조회로 판정하고 목록 표시는 Claude·Codex만 봅니다(OD-44, Spec v1.5.29) |

### 1.2 Session·문맥·포크 (§18.2)

| ID | P0 범위 | 담당 | 수준 | 환경 | 결과 (H3) |
|---|---|---|---|---|---|
| SESS-01 | 내부 ID·Native Session·Turn·Run 관계 저장 | PERSIST, SCHED | C·I | W | 충족. C·I W·L: `persistence_store::remaining_records_round_trip`, `master_plan::master_delegates_to_a_worker_and_survives_restart` |
| SESS-02 | 실시간 이벤트·오류·도구·종료 분리 | HOST, 세 Provider | C·E | W | 충족. C W·L: Adapter 스트림 시험(`completed_run_maps_stream_*`, `invalid_stream_line_is_a_protocol_error_not_a_message`), `host_executor::invalid_event_sequences_are_interrupted`. E W: `phase1::*` 이벤트 저장 |
| SESS-03 | 확정 상태·결과 영속화와 UI 재접속 조회 | PERSIST, HOST, EXT | I·E | W·R | 부분. I W·L: `host_executor::restart_keeps_results_and_holds_unfinished_runs`. E W: `phase1_h1` 재시작 A, 확장 `test:core`(W·L)·`test:host`(W). R 미검증 |
| SESS-05 | 유실·불명 상태 탐지 (P1 재연결 제외) | PERSIST, SCHED, HOST | C·I | W | 충족. C·I W·L: `scheduler_recovery`(8개) |
| SESS-06 | 기본 Capsule로 계약·자료 전달 | CONTEXT | C·I | W | 충족. C·I W·L: `context_snapshot::capsule_requests_use_the_stored_version`, `scheduler_runs::capsule_runs_carry_the_stored_capsule_version`. E W: `phase1::e2e01`(기본 Capsule) |
| SESS-07 | Provider 간 Capsule 인계 (P1 고도화 제외) | CONTEXT, 세 Provider | I·E | W | 충족. E W: `phase1::e2e01`(Claude → Agy 입력 인계, Agy 포크 → Capsule). I W·L: `context_snapshot::unusable_resume_falls_back_to_a_stored_capsule` |
| CTX-01 | 실행 전 지침·입력·환경·설정 Snapshot 고정 | CONTEXT, CONFIG | C·I | W | 충족. C·I W·L: `context_snapshot::snapshot_pins_instructions_environment_git_and_config`, `host_executor::configuration_drift_after_the_snapshot_blocks_the_start` |
| CTX-02 | 필수 입력 누락·충돌의 실패·질문·제한 실행 구분 | CONTEXT, MASTER | C·I | W | 충족. C·I W·L: `context_snapshot::inputs_are_pinned_and_missing_inputs_block`, `scheduler_runs::blocking_input_issue_holds_the_task`, `artifact_inputs::missing_or_unaccepted_outputs_block`, `phase1_h2::ask_user_*` |
| CTX-03 | 출처·불확실성 표시 (P1 EvidenceRef 제외) | CONTEXT | C | W | 충족. C W·L: `context_snapshot::snapshot_pins_instructions_environment_git_and_config`(지침 출처·Digest, 가정) |
| CTX-04 | 외부 콘텐츠와 지침의 신뢰 경계 | CONTEXT | C·I | W | 충족. C·I W·L: `context_snapshot::prompt_separates_instructions_from_material` |
| FORK-01 | 네 전략 계약·Capability·PoC 결과 표기 (Native Fork는 PoC 결과만) | CONTEXT, 세 Provider | C·E | W | 충족. C W·L: `claude_adapter::native_fork_passes_resume_and_fork_flags`, `agy_adapter::resume_builds_conversation_flag_and_native_fork_is_unsupported`. E W: `env_resume_and_fork`(Claude), `env_resume_and_fork_rejection`(Agy), Codex W·L. L(필수 아님): Agy `env_resume_and_fork_rejection`·`env_fork_is_still_rejected_in_print_mode`(`eddf366`), E2E-01 L의 Agy Capsule 대체. Claude L `env_resume_and_fork` 통과(2.1.358) |
| FORK-03 | 미지원·실패 시 명시적 대체, Workspace·권한 경계 | CONTEXT, SCHED | C·I | W | 충족. C·I W·L: `scheduler_runs::session_strategy_is_checked_and_fallback_is_applied`, `context_snapshot::unusable_resume_falls_back_to_a_stored_capsule`. E W: `phase1::e2e01`(다른 Provider 포크 거부, 미지원 포크 → Capsule) |
| FORK-04 | 전체 사용량 기록 (P1 전략 비교 제외) | CONTEXT, 세 Provider | C·I·E | W | 충족. C·I W·L: `phase1_h2`(Plan 사용량), `host_executor::worker_run_records_events_usage_and_outputs`. E W: `phase1::e2e01` 사용량 기록 14건(값 비교는 P1 E2E-15) |

### 1.3 위임·통신 (§18.3)

| ID | P0 범위 | 담당 | 수준 | 환경 | 결과 (H3) |
|---|---|---|---|---|---|
| DELEG-01 | 다른 Provider의 제한된 하위 Task 생성과 ID 반환 | MCP, SCHED, 세 Provider | C·I·E | W·L | 충족. C·I W·L: `scheduler_runs::delegation_runs_the_child_and_wakes_the_waiting_parent`, `phase1_api::stdio_bridge_lists_tools_and_relays_calls`. E W: `phase1_mcp_live::real_worker_delegates_a_child_through_task_mcp`(실제 Worker가 `delegate_task`로 자식 등록, 자식 실행 완료), `real_worker_reports_through_task_mcp`. E W·L: Codex Worker의 위임(`real_worker_delegates_a_child_through_task_mcp`, Codex `gpt-6-luna`(OD-38)) |
| DELEG-02 | 비동기 결과 조회, 계약·결과 Version 연결 | MCP, ARTIFACT | C·I | W | 충족. C·I W·L: `artifact_inputs::task_output_binding_uses_the_accepted_result`. E W: `phase1_mcp_live`(`report_task_result` → `task-report` Artifact) |
| DELEG-03 | MCP와 UI의 조회·취소 상태 일치 | MCP, SCHED, EXT | C·I·E | W | 부분. C·I W·L: `phase1_api::connection_scopes_separate_clients_from_task_credentials`, `scheduler_runs::cancel_propagates_to_descendants`. UI 일치 E 미검증 |
| DELEG-04 | 깊이·전체 Task·예산 상한과 중복 자식 방지 | SCHED, MASTER | C·I | W | 충족. C·I W·L: `scheduler_tasks::depth_and_plan_task_limits_are_enforced`, `registration_is_idempotent` |
| DELEG-06 | 기본 Artifact 인계 (P1 Handoff 고도화 제외) | ARTIFACT, CONTEXT | C·I | W | 충족. C·I W·L: `artifact_inputs`(6개). E W: `phase1::e2e01` |
| DELEG-09 | ACK만으로 Task Completed 처리 금지 | SCHED, MCP | C·I | W | 충족. C·I W·L: `scheduler_tasks::completion_is_explicit_and_releases_dependents`, `phase1_h2`(필수 검증 전 완료 제안은 `completed: false`) |
| DELEG-10 | 동기 대기 자원·Lock 처리와 불가능한 위임의 명시적 거부 | SCHED, WORKSPACE | C·I | W | 충족. C·I W·L: `scheduler_runs::delegation_that_cannot_run_now_is_refused`, `busy_workspace_is_refused_without_side_effects`, `workspace_locks`. E W: `phase1::e2e01`에서 Writer 소유권 거부가 이유와 함께 마스터에 전달 |
| COMM-01 | RN Fork 연결, Health·기능·Host 조회 | RN, HOST | I·E | W·L | 충족. I W·L: `phase1_api::rn_methods_report_unavailable_without_a_connected_rn`, `client::incompatible_or_degraded_health_never_reports_available`. E W·L: `phase1_api::rn_send_through_the_api_reaches_a_cli_mailbox_once`(실제 `telos-rn`), `host_linux`(L 실 Daemon이 `rnExecutable`로 RN을 띄우고 `rn.status` 사용 가능), `phase0_rn::rn_round_trip_restart_and_stop_with_core` |
| COMM-03 | 통제된 RPC 전송 (P1 기존 세션 전달 제외) | RN, HOST | C·E | W | 충족. C W·L: `client::controlled_envelope_pins_expiry_sender_and_receipt_id`, Fork `core_reaches_attached_sessions_only_and_hears_their_receipts_and_replies`. E W·L: `phase1_api::rn_send_through_the_api_reaches_a_cli_mailbox_once`(같은 Host CLI 메일함, 다른 Host 거부) |
| COMM-05 | 전달·실행·검증을 별도 상태·UI로 구분 | EXT, HOST | C·E | W·R | 부분. C W·L: Receipt 상태(queued·delivered·expired)를 접수와 분리해 돌려줌(`phase1_api::rn_send_*`, `client::controlled_send_replay_expiry_and_disconnect`). 확장(`a85a605`): `telos.rnSend`가 접수(messageId)와 Receipt 상태·사유를 따로 보여 주고 RN 노드 아래 최근 Receipt 20개를 "완료" 없이 표시(단위 `rn.test.cjs` W·L, Extension Host 명령 등록 W). 실제 화면 E 미확인(W·R, OD-23) |
| COMM-07 | RPC 중복·TTL 검사 (P1 종단 시험 제외) | RN | C·I | W | 충족. C·I W·L: `client::controlled_send_replay_expiry_and_disconnect`(같은 키 한 번 전달, 다른 본문 충돌, TTL 범위·만료), `phase1_api::rn_send_*`(API 재시도 시 최초 접수 시각 유지, 충돌 `conflict`) |
| COMM-08 | Fork/RPC 비호환 오류와 Degraded 표시 | RN, EXT | C·E | W | 부분. C W·L: `client::incompatible_or_degraded_health_never_reports_available`, `phase1_api::rn_methods_report_unavailable_*`(Health `rn` Degraded와 이유). 확장(`a85a605`): `rnDisplay`가 unavailable·degraded 사유를 `rn.status.message` → Health detail 순으로 표시(단위 W·L, 실 Core에서 `rn:degraded` 수신 W·L). 실제 화면 E 미확인 |
| COMM-10 | Artifact 참조 원칙 (P1 Attached 제외) | ARTIFACT, RN | C | W | 충족. C W·L: Artifact 참조 원칙은 `artifact_*`. RN: `rn.send`의 `artifacts`(16개까지)를 Core가 보내기 전에 확인(`phase1_api::rn_send_checks_artifact_references_before_reaching_rn`), 실제 Fork로 참조만 CLI 메일함에 한 번 도착(`rn_send_through_the_api_reaches_a_cli_mailbox_once`, W·L), Fork 저장·멱등 충돌·이전 DB 호환(Fork 시험 W 211·L 219). Spec v1.5.27 |

### 1.4 Workspace·Artifact·Validation (§18.4)

| ID | P0 범위 | 담당 | 수준 | 환경 | 결과 (H3) |
|---|---|---|---|---|---|
| WS-01 | none/directory/git-worktree | WORKSPACE | C·I | W·L | 충족. C·I W·L: `workspace_modes`, `workspace_git`. E W: `phase1::e2e01`(directory), `coding_*`(git-worktree). L 실환경 미실행 |
| WS-02 | 비Git Writer 소유권 (P1 수명·정리·운영 제외) | WORKSPACE, SCHED | C·I | W | 충족. C·I W·L: `workspace_modes::directory_writer_owns_its_folder_exclusively` |
| GIT-01 | Task별 Worktree/Branch 생성·정리 | WORKSPACE | I | W·L | 충족. I W·L: `workspace_git`(prepare_*, release_*). E W: `phase1::coding_*` |
| GIT-02 | 같은 Worktree의 동시 Writer 차단 | WORKSPACE, SCHED | C·I | W | 충족. C·I W·L: `workspace_locks::writer_excludes_everyone_and_readers_share`, `scheduler_runs::busy_workspace_is_refused_without_side_effects` |
| GIT-03 | Base·Dirty·기존 변경 기록과 보존 | WORKSPACE | C·I | W·L | 충족. C·I W·L: `workspace_git::prepare_records_the_baseline_and_isolates_the_source` |
| GIT-04 | 대상 Revision의 변경 파일·Diff 표시 | WORKSPACE, EXT | C·I·E | W | 부분. C·I W·L: `workspace_git::freeze_and_diff_cover_every_change_kind`. E W: `phase1::coding_*`(Diff Artifact). 확장 Diff 보기 E 미검증(UI-04) |
| GIT-05 | 원본 Branch 반영에 개별 행위 정책·승인 적용 | WORKSPACE, VALIDATION, MASTER | I | W | 충족. I W·L: `workspace_git::merge_requires_the_exact_approved_head`, `merge_into_*`, `phase1_api::approved_results_reach_the_source_branch_and_the_next_task`(허용·거부), `a_master_may_merge_when_the_policy_allows_it_and_learns_about_conflicts`(정책·충돌), `a_restart_finishes_or_asks_again_about_an_answered_merge`(재시작). 실제 `serve`에서도 W·L 확인([H3_SERVE](evidence/PH1-INTEGRATION/H3_SERVE.md) §5, OD-48) |
| GIT-08 | 검증·승인·반영 대상 Revision 동일성 | WORKSPACE, VALIDATION | C·I | W | 충족. C·I W·L: `validation_validator::command_validation_pins_targets_and_runs_in_frozen_git_revision`, `workspace_git::merge_requires_the_exact_approved_head` |
| ART-01 | 텍스트·파일·JSON·Diff 등록·조회 | ARTIFACT | C·I | W | 충족. C·I W·L: `artifact_store`(bytes_round_trip_*, json_and_diff_kinds_*) |
| ART-02 | Output 이름과 Producer 기반 InputBinding | ARTIFACT, CONTEXT | C·I | W | 충족. C·I W·L: `artifact_inputs::task_output_binding_uses_the_accepted_result` |
| ART-03 | 불변 Version·Checksum·생성 Run·참조 수명 | ARTIFACT | C·I | W | 충족. C·I W·L: `artifact_store`(file_is_copied_and_later_edits_do_not_change_the_version, garbage_collection_keeps_referenced_content, versions_and_references_survive_reopen) |
| VAL-01 | Schema/File/Command/Human 기본 검증 계약 | VALIDATION, CONFIG | C·I | W | 충족. C·I W·L: `validation_validator::file_checksum_schema_human_and_unsupported_kinds`, `allowed_command_passes_*`, `phase1_h2::human_validation_waits_for_the_users_approval` |
| VERIFY-01 | 명령·종료 코드·로그·시간·대상 Version 저장 | VALIDATION | C·I | W | 충족. C·I W·L: `validation_validator::allowed_command_passes_stores_evidence_and_notifies_scheduler`. E W: `phase1::coding_*`(`cargo test` 명령 검증) |
| VERIFY-02 | 실행 완료와 검증 통과·최종 완료 구분 | VALIDATION, SCHED | C·I | W | 충족. C·I W·L: `scheduler_tasks::required_validation_gates_completion`, `phase1_h2` |
| VERIFY-03 | 사용자/마스터 승인·반려와 대상 고정 | VALIDATION, MASTER | C·I | W | 충족. C·I W·L: `validation_approvals`(6개), `phase1_h2`(human·provider 승인), E W: `phase1::e2e14` |
| VERIFY-06 | 실행 Agent의 검사 정책 완화 차단 | MASTER, VALIDATION | C·I | W | 충족. C·I W·L: `validation_validator::unknown_command_shell_string_disallowed_args_and_weakened_contract_are_rejected` |
| VERIFY-07 | 출력 후보 변경 시 재검증·재승인 | VALIDATION, SCHED | C·I | W | 충족. C·I W·L: `validation_approvals::approval_rejects_target_action_and_policy_mismatch`, `phase1_h2::provider_approval_is_rechecked_against_the_policy_before_delivery`, `scheduler_tasks::failed_validation_leads_to_rework_within_the_limit` |

### 1.5 RN·설정·운영·UI·안전 (§18.5)

| ID | P0 범위 | 담당 | 수준 | 환경 | 결과 (H3) |
|---|---|---|---|---|---|
| RN-01 | Windows/Linux Build·설치·제거 재현 | RN | E | W·L | 충족. E W·L: `rn-fork` `cargo build --offline --locked`·시험(W 208개, L 216개), 격리 설치·제거 `client::isolated_setup_and_removed_cli_entry_points`·`isolated_setup_preserves_other_agents_and_edited_plugins`(W·L). 실제 사용자 설정 W·L(2026-12-27, 사용자 승인, OD-43): 고정 위치 설치본(`telos-rn` 0.12.11, `adba8a8`)으로 `setup --dry-run` 확인 뒤 `setup`, `doctor`에서 Claude Code·Codex·Gemini CLI·Copilot CLI `wired up`. 실제 Provider 반영: Claude `mcp list` `telos-rn ✔ Connected`, Codex `exec`에서 `telos-rn` 도구 4개(`ask_user`·`check_inbox`·`list_team`·`send_message`) 확인. Core가 Host 설정 `rnExecutable`로 설치본을 띄움(`host_linux` health `rn` ok·`rn.status` available, `phase1_api::rn_send_through_the_api_reaches_a_cli_mailbox_once` W·L). Antigravity는 설치 대상이 없음(RN-04 P1). 실제 설정의 제거는 사용자가 설치 유지를 선택해 실행하지 않음(격리 제거로 판정) |
| RN-02 | Health/Discovery/Message RPC 계약·Version | RN | C·E | W | 충족. C·E W·L: `client`(hello·health·discover·send, 11개, 실제 Fork 포함), `phase1_api::rn_send_*`, `host_linux`(Health의 RPC·Fork·Upstream Commit) |
| RN-03 | Envelope·상관 ID 계약 (P1 종단 제외) | RN, CONTRACT | C | W | 충족. C W·L: `client::controlled_envelope_pins_expiry_sender_and_receipt_id`(발신자 고정, 기한·상관 ID, Receipt ID 확인) |
| RN-07 | Schema·Backup 기준 (P1 Migration 제외) | RN | C | W | 충족. C W·L: Fork `store::receipt_tests`(이전 Schema Backup, 최근 3개 보관, 재시작 뒤 상태) |
| RN-08 | Fork 패치 기록 (P1 Upstream 추적 제외) | RN | 문서 | — | 충족. 문서: `rn-fork/TELOSWEAVER.md` 패치 목록, [PH1-RN 증거](evidence/PH1-RN/README.md) |
| RN-09 | 제거·유지 처리표 (Phase 0 완료, 회귀만) | RN | 회귀 | W·L | 충족. W·L: `phase0_rn` 실제 `telos-rn` 시험 통과, [PH1-RN 증거](evidence/PH1-RN/README.md) §5 DEC-07 대조(W) |
| RN-10 | 제거 대상 정리 (Phase 0 완료, 회귀만) | RN | 회귀 | W·L | 충족(RN-09와 같음). 제거 파일·의존성 재유입 없음(W 소스·바이너리 대조, L Fork 빌드·시험) |
| RN-11 | 신원·Endpoint 정체성 (Phase 0 완료, 회귀만) | RN | 회귀 | W | 충족. W·L: `client` 실제 Fork 시험(Endpoint 신원·Host 불일치 거부), `phase1_api::rn_send_*` |
| RN-12 | 제거 결과 검증·재유입 거부 (Phase 0 완료, 회귀만) | RN | 회귀 | W·L | 충족. W: 제거 명령 종료 코드 2·RPC `unknown_method`·바이너리 문자열 0건(PH1-RN §5). L: Fork 시험 통과. Linux 프로세스·네트워크 관찰은 미실행 |
| CFG-01 | 설정 계층·우선순위·출처·해시 | CONFIG | C·I | W | 충족. C·I W·L: `config_layers`(8개) |
| CFG-02 | 권한 상한의 교집합과 하위 위임 적용 | CONFIG, MASTER | C·I | W | 충족. C·I W·L: `config_layers::only_host_may_grant_and_all_scopes_can_narrow` |
| CFG-03 | RN·Task MCP 설치 설정 소유권·사용자 변경 보존 | RN, MCP, CONFIG | I·E | W | 충족(OD-40). I W·L: `config_install`(8개), Adapter `task_mcp_*`, Fork 설치 소유 기록·Backup·Diff·복원(`setup_backs_up_and_restores_only_unchanged_files`, `remove_preserves_modified_mcp_hook_groups_and_later_additions`). E W: Claude·Agy `env_task_mcp_*`. RN 설치는 독립 도구 `telos-rn setup`이 맡고 Core에는 설치 명령을 두지 않음(OD-40). E W·L: 실제 Fork 실행 파일로 격리 Home에서 설치·제거(`client::isolated_setup_*`) |
| OPS-01 | UI 수명 분리, 프로젝트별 단일 Scheduler 소유권 | SCHED, HOST, EXT | I·E | W·R | 부분. I W·L: `persistence_recovery::second_open_is_rejected_while_in_use`. E W: 확장 `test:host`(Extension Host 종료 뒤 Core 생존). R 미검증 |
| OPS-02 | 로그·큐·컨텍스트 상한과 느린 UI | HOST, EXT | C·I | W | 충족. C·I W·L: `host_api::oversized_frame_receives_required_error_then_eof`, `api_replays_finished_run_and_unsubscribes_live_run`, `runtime_native::output_backpressure_cannot_block_termination`, `host_executor::event_count_and_size_limits_fail_the_run_as_resource_limit`(이벤트 수·총량·단일 크기 상한), 확장 `feed.test.cjs` |
| OPS-03 | 유실 탐지·안전 보류 (P1 전체 재조정 제외) | PERSIST, SCHED, HOST | C·I | W | 충족. C·I W·L: `scheduler_recovery`, `host_executor::restart_keeps_results_and_holds_unfinished_runs` |
| UI-01 | Task/Agent/마스터·Provider·Host 표시 | EXT | E | W·R | 미검증. 확장 단위 시험(Fake API, W·L)만. 실제 화면 E 미실행(W·R) |
| UI-02 | Run별 텍스트·오류·도구·검증 로그 | EXT, HOST | E | W·R | 미검증. 확장 단위 시험만 |
| UI-03 | 개입·질문·승인·취소 | EXT, HOST, MASTER | E | W·R | 미검증. 개입 API는 I·E W(`phase1_h2`, `phase1::e2e14`). 확장 화면 E 미실행 |
| UI-04 | 내장 파일·Diff 보기 | EXT | E | W·R | 미검증. 확장 단위 시험만 |
| UI-06 | Task/Artifact/검증 상세 (P1 Session 상세 제외) | EXT | E | W | 미검증. 확장 단위 시험만 |
| UI-07 | Reload 후 기록·상태 재조회 | EXT, HOST | E | W·R | 부분. 확장 `test:core`(재연결·Journal 재조회, W·L), `test:host`(W). R 미검증 |
| UI-10 | RN 오류·버전 (P1 상세 Health 제외) | EXT, RN | E | W | 미검증. Core가 `core.health`의 `rn`(버전·Commit·이유)과 `rn.status`를 제공(W·L). 확장(`a85a605`)이 RPC 버전·Fork/Upstream Commit·Host·사유를 tooltip에 표시(단위 W·L). 실제 화면 E 미확인 |
| SAFE-01 | 명령·파일·네트워크 실행 범위 집행 | MASTER, CONFIG, 세 Provider | C·I·E | W·L | 충족. C·I W·L: `host_executor::policy_rejects_runs_outside_the_configured_ceiling`, `validation_validator::unknown_command_*`. E W: Claude·Agy `env_tool_denied`, Codex W·L. Agy Linux 통과(`agy_environment` 13/13, `eddf366`), Claude Linux `env_tool_denied` 통과(Claude Linux 실환경 17/17(`claude_environment`, CLI 2.1.358, `af19b8d`·증거 `edce791`)) |
| SAFE-02 | 위임·동시성·전체 작업 상한 | SCHED, MASTER | C·I | W | 충족. C·I W·L: `scheduler_tasks::depth_and_plan_task_limits_are_enforced`, `scheduler_runs::concurrency_limit_queues_requests_in_order` |
| SAFE-03 | Timeout/Cancel/Kill과 자식 종료 확인(이월 P1-5) | HOST, 세 Provider | I·E | W·L | 충족. I W·L: `runtime_native`(19개), `host_execution::accepted_cancel_does_not_mask_unconfirmed_process_or_children`. E W: `env_cancel_terminates_process_tree`(Claude·Agy), Codex W·L. 이월 P1-5: Windows 정상 종료는 stdin EOF뿐이고 결과를 `TerminatedOnRequest`·`Killed`·자식 회수로 구분(OD-41, SB-12 제한 유지, `runtime_native::windows_eof_exit_and_job_kill_report_actual_child_termination`). SB-13 L 확인(Local API 대체 경로·다른 사용자 거부, [증거](evidence/PH1-INTEGRATION/P1_5_HOST_PROCESS.md)). Agy Linux `env_cancel_terminates_process_tree` 통과(`eddf366`). Claude Linux `env_cancel_terminates_process_tree` 통과(Claude Linux 실환경 17/17(`claude_environment`, CLI 2.1.358, `af19b8d`·증거 `edce791`)) |
| SAFE-04 | 비밀정보 마스킹·보존 정책 | HOST | C·I | W | 충족(Phase 1 범위). C·I W·L: `execution::mask` 단위 5개, `host_masking::provider_text_is_masked_before_it_is_stored`, `validation_validator::command_logs_are_masked_before_they_are_stored`(OD-37, SB-28) |
| SAFE-05 | 부작용 행위와 사용자 전용 결정의 별도 통제 | MASTER, VALIDATION | C·I | W | 충족. C·I W·L: `validation_approvals::approval_user_only_*`, `phase1_h2`. E W: `phase1::e2e14` |
| SAFE-06 | 상태·결정·이벤트 영속화 (P1 전체 복구 제외) | PERSIST | C·I | W | 충족. C·I W·L: `persistence_store`, `persistence_recovery` |
| SAFE-07 | 버전·필수 Capability 검사, 미지원 차단 | 세 Provider, SCHED | C·E | W·L | 충족. C W·L: `detect_*`, `scheduler_runs::blocked_or_unauthorized_tasks_do_not_run`. E W: Claude·Agy 사전 점검, Codex W·L. Agy Linux 통과(`agy_environment` 13/13, `eddf366`), Claude Linux 사전 점검 통과(Claude Linux 실환경 17/17(`claude_environment`, CLI 2.1.358, `af19b8d`·증거 `edce791`)) |
| SAFE-08 | Task MCP 인증·Project/Run Scope | MCP, HOST | C·I | W | 충족. C·I W·L: `phase1_api::connection_scopes_separate_clients_from_task_credentials`. E W: `phase1_mcp_live`(자격 폐기 확인) |
| SAFE-09 | 외부 콘텐츠의 권한·정책 승격 금지 | CONTEXT, MASTER | C·I | W | 충족. C·I W·L: `context_snapshot::prompt_separates_instructions_from_material` |
| SAFE-10 | 단일 실행 Host 식별 (P2 다중 Host 제외) | CONFIG, HOST | C·I | W·L | 충족. C·I W·L: `config_layers::host_bound_keys_reject_entire_project_and_task`, `workspace_modes::other_hosts_and_p1_modes_are_rejected`, `host_linux`(L 실 Daemon) |
| SAFE-11 | Agent 메시지의 출처·실행 권한 구분 | RN, MASTER | C·I | W | 충족. C·I W·L: `rn.send`는 같은 Host CLI 메일함 `pull`만, 발신자 고정(`client::controlled_envelope_*`, Fork `core_reaches_attached_sessions_only_*`), 접수는 실행 권한 아님(Spec §12.2 v1.5.24) |
| SAFE-12 | RN 장애 중 Managed Run 추적·취소·결과 보존 | RN, HOST | I·E | W | 충족. I W·L: `host_execution::degraded_rn_health_does_not_gate_run_start_tracking_replay_or_cancel`. E W: `phase0_rn::a_managed_run_goes_on_and_cancels_while_rn_is_down`(실제 Claude). L E 미실행 |
| SAFE-13 | 중복 결정·전달·재실행 방지, 결과 불명 재조정 | PERSIST, SCHED | C·I | W | 충족. C·I W·L: `persistence_store::duplicate_idempotency_key_never_applies_twice`, `master_controller::idempotency_replays_and_conflicts`, `host_execution::duplicate_start_is_single_execution_and_changed_content_conflicts`, `scheduler_recovery` |
| SAFE-14 | 메시지 수신 승인과 실행 승인 분리 | RN, MASTER | C·I | W | 충족. C·I W·L: Receipt는 전달 상태뿐이며 승인·Task 결과로 쓰지 않음(`phase1_api::rn_send_*`, Spec §12.2 v1.5.24). 실행 승인은 승인 기록 경로만(`validation_approvals`) |

§18.6(첫 확장·후속 자동화)에는 P0 항목이 없습니다.

## 2. §20.3 E2E 시나리오

E2E는 INTEGRATION이 `crates/core/tests/phase1/`에 두고 각 단계의 담당이 시험 대역·Fixture를 제공합니다. 실제 Provider가 필요한 단계는 E로 표시합니다.

| ID | P0 범위 | 연결 요구사항 | 참여 작업 | 수준 | 환경 | 결과 (H3) |
|---|---|---|---|---|---|---|
| E2E-01 | 비Git 초안 → 다른 Provider 검토 → 최종 문서, 출력 계약·Version·검증 연결 | TASK-09, MASTER-02, ART-01~03, VAL-01 | MASTER, SCHED, ARTIFACT, VALIDATION, 세 Provider | E | W | 충족. E W: `phase1::e2e01_draft_review_final`(86초). L(필수 아님): 마스터·초안 Codex, 검토·요약 Agy(`hidden`, OD-42)로 통과(98초). 마스터·초안 Claude `haiku`, 검토 Agy `hidden`으로도 통과(Phase 1 E2E 3개 127.75초, `af19b8d`) |
| E2E-02 | 필수 입력 누락·상충 조사, 질문·불확실성 (P1 주장별 근거 제외) | CTX-02·03, MASTER-03 | CONTEXT, MASTER, EXT | I·E | W | 충족. I W·L: `scheduler_runs::blocking_input_issue_holds_the_task`, `context_snapshot::inputs_are_pinned_and_missing_inputs_block`, `phase1_h2::ask_user_*`, `master_plan::master_delegates_to_a_worker_and_survives_restart`(Worker 보고가 마스터 입력에 들어감, OD-39). E W·L: `phase1_mcp_live::real_conflicting_inputs_lead_the_master_to_ask_the_user`(상충 자료 → Worker `unresolved` → 마스터가 지시 없이 `ask_user`; W Claude·Codex, L Claude·Codex) |
| E2E-04 | 동시성 1·Writer Lock 아래 자식 위임, 진행 또는 즉시 설명 가능한 거부 | TASK-03, DELEG-01·04·10, GIT-02 | SCHED, MCP, WORKSPACE | I·E | W | 충족. I W·L: `scheduler_runs`(concurrency_limit_*, busy_workspace_*, delegation_runs_*, delegation_that_cannot_run_now_is_refused). E W·L: 실제 Worker의 자식 위임(`phase1_mcp_live::real_worker_delegates_a_child_through_task_mcp`), 동시 실행 1에서 같은 Provider 위임의 즉시 거부와 이유 전달(`real_worker_delegation_at_the_concurrency_limit_is_refused_with_a_reason`; W Claude·Codex, L Claude·Codex), Writer 소유권 거부(`phase1::e2e01` 관찰) |
| E2E-05 | 승인 뒤 결과·행위 변경, 이전 승인 재사용 차단 | VERIFY-03·07, SAFE-05, GIT-05·08 | VALIDATION, WORKSPACE, MASTER | I | W | 충족. I W·L: `validation_approvals::approval_rejects_target_action_and_policy_mismatch`, `approval_consume_succeeds_exactly_once`, `workspace_git::merge_requires_the_exact_approved_head`, `phase1_h2::provider_approval_is_rechecked_*` |
| E2E-06 | 취소/완료 경합·이전 Run 지연, 확정 상태와 새 결과 보호 | TASK-06, DELEG-09, SAFE-13 | SCHED, PERSIST, HOST | I | W | 충족. I W·L: `scheduler_runs::cancel_wins_over_a_late_success`, `late_report_of_an_older_run_does_not_touch_the_task`, `host_execution::accepted_cancel_preserves_actual_completed_or_failed_outcome` |
| E2E-07 | UI/RN/Core/마스터 장애, 보존·안전 보류 (P1 재개 제외) | SESS-05, OPS-03, SAFE-06·12, MASTER-04 | PERSIST, SCHED, HOST, RN, EXT | I·E | W·R | 부분. I W·L: `scheduler_recovery`, `host_executor::restart_keeps_results_*`, `host_execution::degraded_rn_*`, `phase1_h2::restart_revokes_*`. E W: `phase1_h1` 재시작, 확장 `test:host`. E W: `phase0_rn::a_managed_run_goes_on_and_cancels_while_rn_is_down`(RN 장애 중 Managed Run). R 미검증 |
| E2E-08 | 대량 스트림·느린 UI·부분 JSON·디스크 부족, 상한·제어 이벤트·진단 | OPS-02, SAFE-04 | HOST, EXT, PERSIST | I | W | 충족. I W·L: `host_api::oversized_frame_*`, `persistence_recovery::full_storage_fails_the_write_without_partial_state`, `host_executor::invalid_event_sequences_are_interrupted`, `runtime_native::oversized_line_is_not_forwarded_as_protocol_data`, `host_executor::event_count_and_size_limits_fail_the_run_as_resource_limit`, SAFE-04 마스킹 |
| E2E-09 | 기존 MCP/Hook 환경의 설치·수정·제거, 사용자 설정 보존 | CFG-03 | RN, MCP, CONFIG | E | W | 충족(OD-40). I W·L: `config_install`, Adapter `task_mcp_preserves_existing_agents_directory_and_user_files`. E W: `env_task_mcp_*`. E W·L: 기존 MCP·Hook·사용자 플러그인이 있는 격리 Home에서 실제 Fork로 설치·수정·제거, 사용자 항목 보존(`client::isolated_setup_and_removed_cli_entry_points`, `isolated_setup_preserves_other_agents_and_edited_plugins`). 설치는 `telos-rn setup` 경로(OD-40). 사용자 실제 설정 적용은 RN-01(W·L 설치·반영 확인, OD-43) |
| E2E-13 | 다른 Provider·포크 미지원·실패, Capsule/Fresh 대체와 필수 입력 유지 | FORK-03, SESS-07, AGENT-03 | CONTEXT, 세 Provider | I·E | W | 충족. E W: `phase1::e2e01`(다른 Provider 포크 `permission_denied`, Agy `native-fork` → Capsule, 입력 유지). I W·L: `scheduler_runs::session_strategy_*` |
| E2E-14 | Worker 승인·권한 초과·마스터 장애, 권한·중복 차단 (P1 재개 제외) | VERIFY-06, SAFE-05·13, MASTER-04, 이월 P1-2(실시간 승인) | MASTER, HOST, VALIDATION, CLAUDE | I·E | W | 충족(P0). E W: `phase1::e2e14_worker_approval_routing`(35초). L(필수 아님): Claude `haiku`로 통과(`af19b8d`). I W·L: `phase1_h2`(승인 기록·기한·재확인·재시작 철회·마스터 자동 Turn), `master_controller::late_decisions_*` |

§19.2 통과 조건의 "코딩 작업 하나와 비코딩 작업 하나" 시나리오는 E2E-01(비코딩)과 E2E-04·05(코딩)의 실환경 실행으로 확인합니다. 별도 코딩·실패 시나리오는 H3 착수 때 이 표에 행을 추가합니다.
