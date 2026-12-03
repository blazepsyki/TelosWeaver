# 에이전트 하네스 비교와 TelosWeaver 설계 검토

에이전트 하네스는 모델에 어떤 정보를 보낼지 정하고, 모델이 요청한 도구를 실행하고, 결과를 다음 호출에 돌려주는 실행 계층입니다. 같은 모델을 사용해도 하네스가 제공하는 도구, 권한, 세션 저장 방식에 따라 수행할 수 있는 작업과 이어서 작업할 수 있는 범위가 달라집니다. TelosWeaver에서는 Provider CLI가 이 실행 루프를 담당하고, Core는 Provider를 가로지르는 Task의 실행과 검증을 조율합니다. [원문](https://newsletter.maartengrootendorst.com/p/a-visual-guide-to-agent-harnesses) · [TelosWeaver 설계 §3.2](../DEVELOPMENT_v1.5.md)

- 원문은 Maarten Grootendorst의 *A Visual Guide to Agent Harnesses*이며, 2026-11-30에 게시됐습니다. [원문](https://newsletter.maartengrootendorst.com/p/a-visual-guide-to-agent-harnesses)
- 2026-12-03 기준으로 TelosWeaver Commit `01302d3`과 설계 문서 개정 1.5.14를 대조했습니다. [구현 기준 문서](../DEVELOPMENT_v1.5.md)

## 1. 모델 호출과 도구 실행

TinyAgent는 Python으로 만든 교육용 구현입니다. 원문은 이를 통해 모델의 응답과 외부 작업이 어떻게 이어지는지 ReAct 방식으로 설명합니다. [원문 TinyAgent 절](https://newsletter.maartengrootendorst.com/p/a-visual-guide-to-agent-harnesses)

```text
하네스가 문맥과 도구 정의를 모델에 전달
  → 모델이 도구 호출을 요청하거나 최종 응답을 반환
  → 도구 요청이 있으면 하네스가 실행하고 결과를 기록
  → 하네스가 결과를 포함해 모델을 다시 호출
```

예를 들어 사용자가 빌드 오류의 원인을 물으면 모델은 먼저 빌드 도구 호출을 요청할 수 있습니다. 하네스가 실제 명령을 실행하고 오류 메시지를 돌려주면 모델은 그 결과를 바탕으로 관련 파일을 읽거나 원인을 설명합니다. 실행 가능 여부, 다음 호출에 넣을 출력 분량, 세션을 다시 열 수 있는지는 하네스가 정합니다.

## 2. 하네스별 설계

아래 버전은 원문이 비교한 스냅샷입니다. 기능과 수치는 해당 비교 조건을 기준으로 읽어야 합니다. [원문 비교 범위](https://newsletter.maartengrootendorst.com/p/a-visual-guide-to-agent-harnesses)

| 하네스 | 원문 기준 | 주요 설계 |
|---|---|---|
| TinyAgent | [v0.1.1](https://github.com/HandsOnLLM/An-Illustrated-Guide-To-AI-Agents/tree/2fbd07e593) | 도구 결과를 같은 프로세스의 메시지 목록에 넣어 ReAct 루프를 구성합니다. 프로세스가 끝나면 세션 문맥도 사라집니다. |
| Pi | [v1.2.0](https://github.com/earendil-works/pi/tree/381a2d8eb62b9f7e4c710cf66aa516f8a92cb9bd) | 터미널 중심입니다. 기본 도구 네 개와 JSONL 세션 트리를 사용합니다. 실행 중 들어온 지시는 다음 모델 호출에, 후속 요청은 현재 실행이 끝나는 시점에 전달할 수 있습니다. |
| OpenCode | [v2.0.29](https://github.com/anomalyco/opencode/tree/34d8ded0c58dd66808c1d60e081e8c66da12a896) | HTTP 서버와 SQLite 세션을 여러 클라이언트가 공유합니다. Code Mode는 여러 도구 호출을 스크립트로 묶고, Plan Mode는 같은 루프에서 편집 권한을 제한합니다. 탐색을 서브에이전트에 넘겨 요약을 받을 수도 있습니다. |
| Hermes | [0e427d7](https://github.com/NousResearch/hermes-agent/tree/0e427d788d253630d38a3a51cd76849e73cd6925) | 여러 채팅 채널을 연결하고 사용자 정보와 환경 지식을 `USER.md`와 `MEMORY.md`에 기록합니다. 스킬 본문은 필요할 때 읽으며, 작업 후 실행 기록을 검토해 재사용할 절차를 스킬로 남길 수 있습니다. |
| OpenClaw | [v2026.10.3](https://github.com/openclaw/openclaw/tree/a05ccb5b279d513b3248955fb79265d2dbd55c70) | 개인 대화와 그룹 대화의 세션 범위를 나눕니다. Heartbeat로 주기적으로 작업 필요 여부를 확인하고, 압축 전에 필요한 메모를 파일로 기록합니다. 검색과 주기적 정리로 일일 기록에서 장기 기억을 구성합니다. |

Pi의 세션 분기는 이전 대화 지점에서 작업을 다시 이어가는 방식입니다. OpenCode의 서버 분리는 같은 세션을 다른 화면에서 이어가는 방식입니다. Hermes와 OpenClaw의 장기 기억은 이후 세션에서 지식이나 절차를 다시 사용하는 데 쓰입니다. [원문의 세션 저장 및 기억 비교](https://newsletter.maartengrootendorst.com/p/a-visual-guide-to-agent-harnesses)

OpenClaw의 Cron은 정해진 작업을 예약합니다. Heartbeat는 정해진 간격으로 `HEARTBEAT.md`의 기준을 읽고 지금 할 일이 있는지 확인하며, 필요할 때만 작업하거나 알립니다. [원문의 OpenClaw 절](https://newsletter.maartengrootendorst.com/p/a-visual-guide-to-agent-harnesses)

## 3. 문맥을 줄이는 방법과 저장 범위

| 방식 | 작동 방식 | 원문 사례 |
|---|---|---|
| 도구 출력 잘라내기 | 큰 출력의 일부를 모델에 보내고 전체 출력은 경로로 다시 읽을 수 있게 합니다. | Pi는 긴 테스트 로그의 끝부분과 파일 경로를 전달합니다. |
| 문맥 압축 | 오래된 턴을 요약하고 최근 턴은 원문으로 유지해 다음 호출에 쓸 공간을 확보합니다. | 원문의 20만 토큰 문맥 예시에서 Pi는 18만 4천 토큰 부근에서 압축하고 최근 약 2만 토큰을 유지합니다. |
| 별도 실행에 탐색 위임 | 파일 검색과 조회 결과는 서브에이전트의 문맥에 두고, 상위 에이전트에 탐색 결과를 요약해 돌려줍니다. | OpenCode의 읽기 중심 탐색이 해당합니다. |
| 장기 기억 기록과 검색 | 이후에도 필요한 정보를 파일에 기록하고, 다음 세션에서 관련 기록을 찾아 입력에 넣습니다. | OpenClaw는 압축 전 기록을 남기고, 기억 검색에 키워드 검색과 벡터 검색을 함께 사용합니다. |

세션을 복원하는 데 필요한 기록, 한 번의 모델 호출에 넣는 문맥, 다른 작업에도 재사용할 지식은 수명과 목적이 다릅니다. 예를 들어 과거 로그가 디스크에 남아 있어도 현재 호출에 포함될 필요는 없습니다. 반대로 로그의 요약만으로는 조사에 필요한 원본 출력을 복원할 수 없습니다. [원문의 압축 및 기억 비교](https://newsletter.maartengrootendorst.com/p/a-visual-guide-to-agent-harnesses)

첫 턴의 문맥은 사용자 메시지를 받기 전부터 사용됩니다. 원문 도표에서 Hermes와 OpenClaw의 초기 문맥은 각각 약 13,900토큰과 14,200토큰입니다. Hermes는 도구 스키마 비중이 높고 OpenClaw는 시스템 지침과 작업공간 파일 비중이 높습니다. 도구 수, 도구 정의의 길이, 처음 읽는 파일이 각각 문맥 예산에 영향을 줍니다. 도표의 토큰 수와 압축 기준은 원문의 비교 조건에 해당합니다. [원문의 첫 턴 토큰 및 압축 도표](https://newsletter.maartengrootendorst.com/p/a-visual-guide-to-agent-harnesses)

## 4. TelosWeaver에서 확인한 설계와 적용 검토

**저장소 확인.** Provider Adapter는 외부 CLI의 시작·입력·이벤트·취소와 Provider별 차이를 처리합니다. Core는 Task·Run 상태, 정책·예산, 실행 감독, 검증·승인 기록을 맡습니다. `SqliteStore`와 `TaskScheduler`는 라이브러리 구현이 있으며 Core README는 Daemon 연결을 후속 통합 범위로 기록합니다. [설계 §3.2·§7·§9·§11](../DEVELOPMENT_v1.5.md) · [Core 모듈 현황](../../crates/core/README.md)

아래는 원문을 기존 설계에 대조한 해석입니다.

| 원문의 사례 | TelosWeaver 설계에 적용할 때의 해석 |
|---|---|
| Pi의 압축과 세션 분기 | `ContextSnapshot`으로 Run에 사용한 지침·입력과 출처를 고정합니다. 다른 Provider로 넘기거나 긴 이력을 요약해 재개할 때는 `Capsule`에 결정, 근거, 제약, 미해결 사항을 담는 설계가 대응합니다. Provider의 내부 압축 시점은 해당 CLI 동작에 따릅니다. [설계 §6·§8](../DEVELOPMENT_v1.5.md) |
| OpenCode의 서버와 공유 세션 | 화면과 실행의 수명을 분리한다는 점이 Core Daemon과 닮았습니다. TelosWeaver에서는 Core의 Task·Run과 Provider의 Native Session을 함께 추적하므로, 화면 재연결과 Native Session 재개에는 각기 다른 상태 정보가 필요합니다. [설계 §3.3·§8.1·§14](../DEVELOPMENT_v1.5.md) |
| OpenCode의 탐색 위임과 Plan Mode | 탐색 결과를 요약해 넘기는 방식은 Worker의 결과를 마스터에 전달하는 비용을 줄이는 데 참고할 수 있습니다. 완료 판단에는 요약과 함께 검증 대상 Artifact Version 및 검증 결과가 필요합니다. 도구 권한 제한은 Core가 허용하는 실행 범위와 Adapter가 실제로 제공하는 제어 범위에 맞춰 해석해야 합니다. [설계 §7·§9·§11](../DEVELOPMENT_v1.5.md) |
| Hermes와 OpenClaw의 기억 | 여러 Run에서 재사용할 항목은 근거와 적용 조건을 가진 `KnowledgeEntry`에, 반복 절차는 버전이 있는 Workflow Template에 대응합니다. 두 항목은 설계상 P1이며, 기존 실행에서 템플릿 후보를 자동 추출하는 기능은 P2입니다. [설계 §16.1·§16.2](../DEVELOPMENT_v1.5.md) |

예를 들어 Codex Worker가 빌드 실패를 조사한 뒤 Claude Code Worker에 넘기는 경우를 가정할 수 있습니다. 기존 설계에 따르면 Core는 목표, 재현 조건, 확인한 사실, 남은 질문을 Capsule로 전달하고, 빌드 로그 원본은 Artifact 참조로 연결할 수 있습니다. 이렇게 하면 다음 Worker는 전체 대화를 읽지 않고 필요한 로그를 찾아 검토할 수 있습니다. Task 완료 여부는 대화 요약과 별개로 검증 계약과 승인 상태에 따라 판단합니다. [설계 §5.3·§8·§11](../DEVELOPMENT_v1.5.md)

원문은 구현 방식과 용도별 차이를 보여주는 비교입니다. 구성 변경이 성공률과 비용에 미치는 실험 결과는 기존 [Harness 논문 분석](HARNESS_PAPER_ANALYSIS.md)에서 다룹니다.
