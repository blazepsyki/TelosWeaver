# PH1-ARTIFACT 검증 기록

> Spec §19.5.8 형식입니다. 실행하지 않은 시험을 통과로 적지 않습니다.

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-ARTIFACT |
| 담당 | `claude-opus-5.5/session-c9336d2c` (진행 결정 OD-04, 통합 담당이 직접) |
| Branch / Worktree | `ph1/artifact` / `D:\worktree\TelosWeaver\ph1-artifact` |
| 기준 Commit | `2ff2f21` |
| 결과 Commit | 배정표의 PH1-ARTIFACT 행에 기록 |
| 계약 기준 | `33e8292` + REQ1-004 |

## 1. 수정 파일

- **독점 경로**
  - `crates/core/src/artifact/mod.rs`(구현 등록, 오류 표시)
  - `crates/core/src/artifact/fs.rs`, `outputs.rs`, `inputs.rs`
  - `crates/core/tests/artifact_store.rs`, `artifact_outputs.rs`, `artifact_inputs.rs`
  - `crates/core/tests/fixtures/artifact/mod.rs`
  - 이 문서
- **REQ1-004로 처리한 다른 경로**
  - `crates/core/src/persistence/mod.rs`·`sqlite.rs`: `Store::referenced_artifact_checksums` 추가
  - `docs/DEVELOPMENT_v1.5.md`(v1.5.15)
  - `crates/core/README.md`
- `telos-schema`(Wire 계약)는 바꾸지 않았습니다. Schema 생성물에는 변화가 없습니다.

## 2. 구현한 기능

### 2.1 저장소 `artifact::FsArtifactStore`

`ArtifactStore` Trait을 구현했습니다. 저장 위치 규칙은 Spec §5.3 "저장소 구현"에 있습니다.

- **등록**
  - 내용은 `artifacts/sha256/<앞 2자>/<hex>`에 한 번만 저장합니다.
  - 임시 파일에 쓰면서 해시를 계산하고, 상한을 넘으면 중단합니다. 다 쓴 뒤 이름을 바꿔 넣습니다.
  - Version 기록은 Core DB에 따로 만듭니다.
- **파일 등록:** 내용을 복사합니다. 등록 뒤 원본 파일이 바뀌어도 Version 내용은 그대로입니다.
- **상한:** 기본 64 MiB, 설정할 수 있습니다. 넘으면 `TooLarge`로 거부하고, Version 기록·내용·임시 파일을 남기지 않습니다.
- **읽기:** 전체 Checksum과 크기를 확인한 뒤 요청 범위를 돌려줍니다. 내용이 다르거나 없으면 `Corrupt`입니다.
- **참조:** 없는 Version에 참조를 붙이면 거부합니다. 같은 참조는 한 번만 저장합니다.
- **정리:**
  - 참조가 남은 Checksum의 내용은 지우지 않습니다.
  - 유예 시간(기본 24시간) 안의 내용과 임시 파일도 지우지 않습니다.
  - 정리한 내용 수를 돌려줍니다.

### 2.2 출력 등록 `register_reported_outputs`와 계약 검사 `check_output_contract`

규칙은 Spec §10 "출력 등록과 입력 연결"에 있습니다.

- **등록**
  - 보고 전체를 먼저 검사합니다. 계약에 없는 이름, 파일 출력 경로, JSON 형식 중 하나라도 맞지 않으면 아무것도 등록하지 않습니다.
  - Workspace 밖 경로와 주입 경로(`.agents/`)를 거부합니다. 절대 경로, 드라이브, `..`, Symlink 우회, 대소문자를 바꾼 경로를 모두 막습니다.
  - 계약의 `relativePath`와 경로가 다르면 거부합니다.
  - 계약의 종류와 Content Type(없으면 종류별 기본값)으로 등록합니다.
  - 파일 출력의 출처는 고정 Commit, 없으면 Workspace 상대 경로입니다.
- **계약 검사:** 필수 누락, 개수, 종류, Content Type, 계약에 없는 이름을 항목별로 돌려줍니다.

### 2.3 입력 연결 해석 `resolve_inputs`

- **`artifact`:** Version이 있는지 확인합니다.
- **`task-output`:** Producer Revision의 결과로 채택된(`task-result` 참조) Version 중 Output 이름이 같은 것을 고릅니다.
  - 같은 Run의 Version이 여럿이면 모두 넘깁니다.
- **문제 판정**

  | 상황 | 판정 | 실행을 막는지 |
  |---|---|---|
  | 결과가 없거나 채택되지 않음 | `missing` | 막음 |
  | 서로 다른 Run에서 채택됨 | `conflict` | 막음 |
  | 같은 이름의 연결이 여럿 | `conflict` | 막음 |
  | Producer가 더 새 Revision | `stale` | 막지 않음 |

## 3. Stub·미지원

- **Diff 생성:** WORKSPACE가 만듭니다. ARTIFACT는 그 결과를 `diff` 종류로 받아 보관합니다.
- **사용처 연결은 아직 없습니다.**
  - Task MCP `report_task_result`의 출력 등록과 `task-result` 참조는 PH1-MCP가 연결합니다.
  - Run 입력 고정(`run-input` 참조)은 PH1-CONTEXT가 연결합니다.
  - 그 전까지 이 모듈은 라이브러리로만 쓰입니다.
- **주기적 정리:** 정리 호출 주기는 HOST가 정합니다.
- **내용 해시 재계산:** 같은 내용을 다시 등록할 때는 기존 파일의 크기만 확인합니다. 크기가 같고 내용이 다른 기존 파일은 다음 읽기에서 `Corrupt`로 드러납니다.

## 4. 시험

| 명령 | 날짜 | Host | 결과 | 종류 |
|---|---|---|---|---|
| `cargo test -p telos-core --test artifact_store --test artifact_outputs --test artifact_inputs` | 2026-12-27 | Windows 11 로컬 | 23개 통과 | 단위·통합(SQLite 실제 파일, 임시 폴더) |
| `cargo clippy --workspace --all-targets -- -D warnings` | 2026-12-27 | Windows 11 로컬 | 경고 없음 | 정적 검사 |
| `cargo test --workspace` | 2026-12-27 | Windows 11 로컬 | 전체 통과, 실패 0개(실환경 시험은 무시 대상) | 회귀 |
| `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings` | 2026-12-27 | `Psyki-NAS`(Ubuntu, Linux 7.0.0-48, rustc 1.100.0) | 332개 통과, 실패 0개, 무시 50개, Clippy 경고 없음 | 회귀(Linux) |
| `cargo test -p telos-core --test artifact_outputs symlink -- --nocapture` | 2026-12-27 | `Psyki-NAS` | 통과, 건너뜀 표시 없음(Symlink 우회 거부를 실제로 확인) | 통합 |

`symlink_escaping_the_workspace_is_rejected`는 Symlink를 만들 수 있는 환경에서만 검사합니다. 만들 수 없으면 건너뛰었다고 출력하고 통과로 끝납니다. Windows(개발자 모드 꺼짐)에서는 `symlink creation not permitted; skipped`로 건너뛰었으므로 **Windows에서는 미검증**이며, Linux에서는 실제로 실행해 통과했습니다.

## 5. 변경 요청

**REQ1-004 (PERSIST 인터페이스 추가):** `Store::referenced_artifact_checksums() -> Result<Vec<String>, StoreError>`를 추가합니다.

- **이유:** 참조가 하나라도 남은 Version의 Checksum 목록이 없으면 내용 정리가 참조 수명(ART-03)을 지킬 수 없습니다. 지금 조회는 Version 하나·Task 하나 단위뿐입니다.
- **영향:** 영향받는 작업은 없습니다. 이미 있던 메서드를 바꾸지 않고 메서드만 추가했고, DB Schema도 바뀌지 않습니다(JSON 열 조회).
- **시험:** `versions_and_references_survive_reopen`, `garbage_collection_keeps_referenced_content`

PERSIST 담당과 통합 담당이 같으므로 이 작업 안에서 처리했습니다.
