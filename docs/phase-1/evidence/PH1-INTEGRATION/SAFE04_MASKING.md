# SAFE-04 — 저장 전 비밀정보 마스킹

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-HOST(SAFE-04), PH1-VALIDATION(로그), PH1-INTEGRATION |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04) |
| Branch / Worktree | `ph1/safe04` / `D:\worktree\TelosWeaver\ph1-safe04` |
| 기준 Commit | `cb8fbca` (`master`) |
| 계약 변경 | Wire 없음. Core 공개 API `execution::{SecretSource, mask_text, mask_value}`, `HostExecutor::attach_secrets`, `CoreTaskMcp::live_tokens`. 진행 결정 OD-37, Spec v1.5.23 §15.1 |

H3 대조 중 SAFE-04(P0)를 구현한 곳이 없음을 찾아 추가했습니다.

## 1. 수정 파일

- `crates/core/src/execution/mask.rs`(새 파일): 마스킹 함수와 단위 시험 5개
- `crates/core/src/execution/host.rs`: 이벤트 검사·저장 전에 Payload를 가림. 비밀 값 출처 연결
- `crates/core/src/mcp/core.rs`: 살아 있는 Task MCP 토큰을 비밀 값 출처로 제공
- `crates/core/src/integration/phase1.rs`: Task MCP가 있으면 실행 감독에 연결
- `crates/core/src/validation/local.rs`: 명령 로그를 가린 뒤 근거 Artifact로 저장
- `crates/core/tests/host_masking.rs`(새 파일), `tests/validation_validator.rs`(시험 1개 추가), `tests/fixtures/host/phase1.rs`(가짜 Provider `say` 모드)

## 2. 동작

- 알려진 값: 살아 있는 Task MCP 연결 토큰을 값 그대로 찾아 `[masked:known-secret]`
- 형식: API 키 접두사 → `[masked:api-key]`·`github-token`·`gitlab-token`·`slack-token`·`aws-key`·`google-key`, `Bearer <16자 이상>` → `[masked:bearer-token]`, PEM 개인 키 블록 → `[masked:private-key]`, 이름이 `password`·`secret`·`token`·`apikey`·`accesskey`·`secretkey`·`privatekey`·`clientsecret`·`credentials`로 끝나는 대입의 8자 이상 값과 같은 이름의 JSON 문자열 값 → `[masked:secret-value]`
- 64자리 16진수(Digest)·40자리 Commit, 짧은 값, 단어 중간의 접두사는 그대로 둡니다.

## 3. 한계·미검증

- 모양 기반이라 목록에 없는 형식의 비밀은 지나갈 수 있고, 이름이 비밀처럼 보이는 일반 값은 가려질 수 있습니다.
- Local API 토큰은 Provider에 주지 않으므로 알려진 값 목록에 넣지 않았습니다.
- Worker 출력 Artifact와 Diff는 작업 결과이므로 가리지 않습니다(OD-37).
- 실제 Provider로는 확인하지 않았습니다(가짜 Provider·실제 검증 명령).

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-core --lib mask` | 2026-12-27 | Windows 11 x64 / Psyki-HOME | 통과 | 5개 통과 | 0 | 단위 |
| `cargo test -p telos-core --test host_masking` | 2026-12-27 | 동일 | 통과 | 1개 통과. 저장된 응답 본문: `key [masked:api-key], env GITHUB_TOKEN=[masked:secret-value], mcp [masked:known-secret] done` | 0 | 통합, 실제 저장소·Task MCP 자격, 가짜 Provider |
| `cargo test -p telos-core --test validation_validator command_logs` | 2026-12-27 | 동일 | 통과 | 1개 통과 | 0 | 통합, 실제 검증 명령 |
| `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all` | 2026-12-27 | 동일 | 회귀·경고 없음 | 443개 통과, 실패 0개, 무시 64개. clippy 통과 | 0 | 워크스페이스 회귀 |
| `cargo test --offline --workspace`, `host_linux -- --ignored`, clippy, `cargo fmt --all --check` | 2026-12-27 | Linux x64 / Psyki-NAS | 회귀·경고 없음 | 443개 통과, 실패 0개, 무시 66개. `host_linux` 통과, clippy 통과, fmt 차이 없음 | 0 | 워크스페이스 회귀(`862b51f`) |
