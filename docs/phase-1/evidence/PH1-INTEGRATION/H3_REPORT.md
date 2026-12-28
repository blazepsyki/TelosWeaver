# H3 확인 보고(초안)

- 작성: `claude-opus-5.5/session-c9336d2c`(PH1-INTEGRATION), 2026-12-27
- 기준: `master` `dad043c` + `ph1/h3map`(MASTER-05 사용량 확인 추가) + `ph1/evcap`(이벤트 상한 시험) + `ph1/deleg`(실제 위임 시험) + `ph1/rn`(PH1-RN 통합) + `ph1/codexlive`(Codex 실환경, OD-38) + `ph1/e2e04`(E2E-02·04 실환경, OD-39)
- 판정 권한: H3는 사용자가 확정합니다. 이 문서는 확정 요청 자료이며, 아직 H3 통과가 아닙니다.
- 항목별 근거: [H0_ACCEPTANCE_MAP.md](../../H0_ACCEPTANCE_MAP.md)의 "결과 (H3)" 열

## 1. 회귀

| Host | Rust 워크스페이스 | 추가 |
| --- | --- | --- |
| Windows | 448개 통과, 실패 0개, 무시 69개 | `rn-fork` 208개, 실제 `telos-rn` 시험(`client` 11개, `phase1_api` RN 2개, `phase0_rn` 2개), clippy, fmt 통과 |
| Linux(Psyki-NAS) | 448개 통과, 실패 0개, 무시 71개 | `rn-fork` 216개, `host_linux --ignored`(RN 있음·없음 두 번), 실제 `telos-rn` 시험(`client` 11개, `phase1_api` RN 2개, `phase0_rn` 재시작 1개), `phase1_h2` 3회, clippy, fmt 통과 |

2026-12-28 추가: `master` `fb821a2`에서 GitHub Actions CI가 통과했습니다(Windows·Ubuntu, Core Workspace·RN Fork·확장 단위 시험, [실행](https://github.com/blazepsyki/TelosWeaver/actions/runs/52203536535)). 로컬 Windows는 Workspace 451개, RN Fork 211개 통과입니다. CI에서 관리자 권한 실행 때 파일 소유자 확인이 실패하는 결함을 찾아 Core와 RN Fork에서 고쳤습니다.

무시된 시험은 실제 Provider·`telos-rn`이 필요한 `#[ignore]` 시험입니다. 그중 이번에 실제로 돌린 것은 아래 2절에 있는 것뿐입니다.

## 2. 실제 Provider P0 E2E

| 시험 | 결과 | 근거 |
| --- | --- | --- |
| E2E-01 초안 → 검토 → 최종 | 통과(86초) | [H3_E2E.md](H3_E2E.md) |
| Claude Linux 실환경·Phase 1 E2E 3개(Psyki-NAS) | 통과(17개 94.41초, E2E 3개 127.75초) | [PH1-CLAUDE](../PH1-CLAUDE/README.md) §4.4, [H3_E2E.md](H3_E2E.md) |
| 코딩: worktree → 명령 검증 → Diff → 완료 | 통과(30초) | [H3_E2E.md](H3_E2E.md) |
| E2E-13 다른 Provider 포크 거부, 미지원 포크 → Capsule | 통과(E2E-01 안) | [H3_E2E.md](H3_E2E.md) |
| E2E-14 Worker 승인 경로(사용자 거부, 마스터 자동 허용) | 통과(35초) | [H3_E2E.md](H3_E2E.md) |
| Task MCP 실제 호출 | 통과(H1) | [H1_VERTICAL.md](H1_VERTICAL.md) |
| DELEG-01 실제 Worker의 하위 Task 위임 | 통과(18.8초, 보고 시험 포함) | [H3_E2E.md](H3_E2E.md) |
| Codex Task MCP 보고·위임(Windows·Linux) | 통과(OD-38 수정 뒤) | [H3_E2E.md](H3_E2E.md) |
| Codex 코딩 E2E: 마스터·코더 Codex(Windows·Linux) | 통과(Linux는 지시문 보강 뒤) | [H3_E2E.md](H3_E2E.md) |
| E2E-02 상충 자료 → Worker 미해결 보고 → 마스터 질문 | 통과(W Claude·Codex, L Claude·Codex) | [H3_E2E.md](H3_E2E.md) |
| E2E-04 동시 실행 1에서 같은 Provider 위임 즉시 거부와 이유 | 통과(W Claude·Codex, L Claude·Codex) | [H3_E2E.md](H3_E2E.md) |
| SAFE-12 RN 장애 중 실제 Claude Managed Run 진행·취소 | 통과 | `phase0_rn::a_managed_run_goes_on_and_cancels_while_rn_is_down`, [PH1-RN](../PH1-RN/README.md) |

## 3. 표 집계(105행)

| 판정 | 행 수 |
| --- | --- |
| 충족 | 90 |
| 부분 | 9 |
| 미검증(UI 화면) | 6 |
| 미충족(구현 없음) | 0 |

"충족(W)" 표기는 없앴습니다. 필수 환경이 W뿐이거나 필수 수준이 C·I뿐인데도 "충족(W)"로 적은 행이 있어 기준을 바로잡았습니다(대조표 머리말).

## 4. H3 통과 전에 남은 것

**먼저 고칠 것(2026-12-28 발견):** 실제 `telos-weaver serve`를 확장의 Client 코드로 연결해 Plan을 만들어 보니 Worker 위임이 되지 않았습니다. 원인은 [지원 백로그](../../../SUPPORT_BACKLOG.md) SB-29(Task 틀의 `planId`), SB-30(권한 설정이 없을 때 이유 미표시), SB-31(쓰기 Workspace 허용 방식)입니다. 2절의 E2E는 Core를 시험 코드에서 조립하고 Task 틀과 권한을 지정했으므로 이 경로를 확인하지 못했습니다. 3절의 집계는 각 행에 적힌 시험 기준이라 바꾸지 않았지만, 고친 뒤 `serve`를 거치는 E2E를 추가하고 관련 행을 다시 확인해야 합니다. 아래 3번의 화면 확인도 그 뒤에 할 수 있습니다.

1. **PH1-RN 남은 연결**: RN Fork·Client·Core API(`rn.status`·`rn.send`)·Daemon 연결은 끝났습니다(W·L). 확장의 RN 상태·사유·버전 표시와 `telos.rnSend`의 접수·Receipt 분리 표시도 구현했습니다(`a85a605`, 단위 W·L·Extension Host W). 실제 화면 확인만 남았습니다(COMM-05·08, UI-10). RN 설치·제거는 독립 도구 `telos-rn setup`이 맡고 Core에 설치 명령을 두지 않기로 했습니다(OD-40, CFG-03·E2E-09 충족). 실제 사용자 설정 설치(RN-01)도 W·L에서 끝났습니다(OD-43, [PH1-RN §9](../PH1-RN/README.md)).
2. **Linux 실제 Provider E2E**: 끝났습니다. Antigravity는 Linux 실환경 13/13과 E2E-01(Codex 마스터·초안, Agy 검토·요약)이 통과했습니다. Remote SSH에서는 Agy를 `hidden`으로 써야 인증되며, Psyki-NAS Host 설정에 넣었습니다(OD-42). Claude는 사용자가 NAS에서 다시 로그인한 뒤 실환경 17/17(CLI 2.1.358)과 Phase 1 E2E 3개(e2e01·coding·e2e14, 마스터·Worker Claude `haiku`, 검토 Agy `hidden`, 127.75초)가 통과했습니다. Linux 승인 경로 증거를 추가했습니다(`edce791`).
3. **Remote SSH와 확장 화면 확인**: UI-01~04·06, AGENT-05, R 환경(SESS-03, OPS-01, UI-07, E2E-07)이 남았습니다. 실제 VS Code 화면은 사용자 확인이 필요합니다(OD-23). 15행(미검증 6, 부분 9)의 절차와 기대 화면은 [화면 확인 점검표](H3_SCREEN_CHECKLIST.md)에 있습니다.
4. **이월 P1-5·P1-4(HOST)**: 끝났습니다. Windows 정상 종료는 stdin EOF만 쓰고 결과를 구분해 남기며 SB-12는 제한으로 유지합니다(OD-41). Linux Local API 대체 경로와 다른 사용자 거부(SB-13)는 NAS에서 확인했습니다([증거](P1_5_HOST_PROCESS.md)). SAFE-03의 Claude·Agy Linux 실환경도 통과했습니다.

## 5. 이번 확인에서 고친 결함

- **이벤트 검사가 제곱 시간**: Host가 이벤트를 하나 받을 때마다 그 Run의 이벤트 전체를 다시 파싱했습니다(`check_run_events`). 상한 시험(50,000개)이 10분 넘게 끝나지 않아 드러났습니다. schema에 증분 검사기 `RunEventChecker`를 추가했고, Host는 이벤트 하나마다 일정한 시간만 쓰도록 바꿨습니다. 같은 시험은 이제 약 3초 걸립니다. `check_run_events`는 같은 검사기를 쓰므로 규칙은 바뀌지 않았습니다(`contracts::incremental_checker_matches_the_whole_run_check_and_keeps_state_on_rejection`).
- **마스터가 Worker의 불확실성을 알 수 없음**(OD-39): 마스터 입력에 Task의 출력 이름·Version만 있어, Worker가 `unresolved`로 보고한 누락·상충이 마스터에게 전달되지 않았습니다. 보고의 요약·미해결 항목을 길이 제한으로 넣고 자료로 표시했습니다.
- **Codex Task MCP 호출이 모두 거부됨**(OD-38): Codex CLI 0.180부터 MCP 도구 호출마다 승인을 묻고, Phase 1의 Codex 승인 기본값이 이를 거부해 Task MCP를 쓸 수 없었습니다. Core가 주입한 Task MCP 서버에만 승인 없이 부르는 설정을 줘서 고쳤습니다. MCP 호출 이벤트에는 서버·도구 이름 요약을 붙였습니다(인자는 넣지 않음).

## 6. 사용자가 알아 둘 기본값

- 기본 예산(OD-31)은 Provider·Host별 동시 실행이 1입니다. 그래서 Worker는 **자기와 같은 Provider**의 자식을 위임할 수 없고, 위임은 이유와 함께 즉시 거부됩니다(교착 방지, DELEG-10). 같은 Provider 위임을 쓰려면 설정의 `budgetProfiles`에서 `providerConcurrency`를 2 이상으로 올려야 합니다. 이 값은 OD-31에서 바꿀 수 있습니다.
- Windows에서는 Claude·Codex Worker가 사용자 전역 지침(예: 응답 언어)을 따르는 것으로 보입니다(Linux Codex는 영어). 지침 출처 고정(CTX-03) 범위를 다시 확인할 항목으로 남깁니다.

