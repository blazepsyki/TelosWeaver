# PH1-CONFIG 검증 기록

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-CONFIG |
| 담당 | Codex CLI, Thread `01a2b34e-2732-7c12-b674-3b01c6e26add` |
| Branch / Worktree | `ph1/config` / `D:\worktree\TelosWeaver\ph1-config` |
| 기준 Commit | `dda0a04`에 통합 담당이 `toml` 의존성을 추가한 `6eb0c30`입니다. |
| 결과 Commit | `17b4253`(Codex 작업, 통합 담당 커밋, OD-14. `Cargo.lock`의 `toml` 한 줄 포함) |
| 계약 기준 | 배정표 §1의 `33e8292`와 REQ1-004를 포함합니다. 설정 계약 `f48eb27`과 인터페이스 `de5fd51`을 확인했습니다. |

## 1. 수정 파일

| 파일 | 내용 |
|---|---|
| `crates/core/src/config/mod.rs` | 구현과 공개 함수를 등록하고 Host 귀속 처리 주석을 바로잡았습니다. Trait 서명은 유지했습니다. |
| `crates/core/src/config/file.rs` | `FileConfigService`와 경로 함수, 크기 제한이 있는 파일 읽기를 구현했습니다. |
| `crates/core/src/config/resolve.rs` | TOML 검사, 계층 합성, 출처, Digest, 권한 교집합을 구현했습니다. |
| `crates/core/src/config/install.rs` | 설치 기록과 충돌 검사, 대상 파일 갱신과 제거를 구현했습니다. |
| `crates/core/tests/config_layers.rs` | 설정 합성·검증 시험 8개를 추가했습니다. |
| `crates/core/tests/config_install.rs` | 설치·제거 시험 8개를 추가했습니다. 1개는 Windows 전용입니다. |
| `crates/core/tests/fixtures/config/mod.rs` | 시험마다 `target/` 아래에 별도 폴더를 만들고 종료 시 정리합니다. |
| `docs/phase-1/evidence/PH1-CONFIG/README.md` | 이 문서입니다. |

## 2. 구현한 기능

### 2.1 설정 합성과 권한

- `ConfigService::resolve`는 제품 기본값, 사용자/Host, 프로젝트 순으로 합성합니다. 파일이 없으면 해당 계층을 건너뜁니다. 기본 마스터는 Claude `sonnet`, 역할은 `master`, 세 Provider의 `vscodeListing`은 `listed`, Artifact 상한은 64 MiB입니다. §7.6에 따라 Codex의 `hidden`은 거부합니다.
- 기존 `mod.rs`는 프로젝트의 Host 귀속 설정을 무시하고 경고하도록 적혀 있었습니다. Spec §13.1, `ConfigFile::host_bound_violations`, 착수 지시 §3.6을 우선했습니다. 프로젝트나 Task에 `providers.<이름>.executable` 또는 `rnExecutable`이 있으면 위반 키와 출처를 담은 `ConfigError::Invalid`를 반환합니다. 일부 설정만 적용하지 않습니다. 정상 반환의 경고 목록은 비어 있습니다.
- `ConfigFile`로 읽은 뒤 원본 키를 직렬화한 계약과 대조합니다. `PermissionSet`, `BudgetProfile`, `ControlLimits` 안에서 무시될 수 있는 키도 검사합니다. 명령과 예산의 Timeout은 양수여야 합니다. 작업별 Timeout이 없는 기본 예산 Profile은 만들지 않습니다.
- `resolve_for_task(&base, task_toml)`는 이미 읽은 설정에 명시적 Task TOML을 합성합니다. 파일을 다시 읽지 않습니다. §11.1에 따라 Task의 명령 정의는 거부합니다.
- `effective_permissions(&resolved, &scopes)`는 설정 상한과 호출자가 제공한 Plan·부모 위임·Task 요청을 `PermissionSet::intersect`로 합칩니다. 일곱 항목 모두 목록 교집합 또는 불리언 AND를 따릅니다. 사용자/Host 상한이 없으면 아무것도 허용하지 않습니다.

### 2.2 설치와 제거

- `install`은 키가 없을 때만 기록합니다. 같은 소유자·대상·키·Digest의 재시도는 기존 기록을 반환합니다. 소유 기록 없이 값만 같은 경우와 다른 소유자의 등록은 `UserModified`로 거부합니다.
- `installed`는 다시 시작한 뒤에도 기록을 읽습니다. `uninstall`은 전달받은 기록 전체와 저장 기록을 대조하고 `uninstall_decision`을 적용합니다. 설치 값이 그대로면 해당 키만 제거합니다. 사용자가 바꿨으면 값과 기록을 보존하고 `UserModified`를 반환합니다. 대상이 이미 없으면 기록만 정리합니다.
- 같은 기록 파일을 쓰는 서비스 사이에서 잠금으로 변경을 직렬화합니다. 대상과 기록을 각각 같은 디렉터리의 임시 파일에 준비합니다. 교체 직전 대상을 다시 읽고, 기록 교체가 실패하면 방금 쓴 내용과 일치할 때만 대상을 복구합니다.

## 3. Stub·미지원·미검증

- `ConfigService` 네 메서드를 구현했습니다. Daemon 연결, Phase 0 정책 전환, Run 저장, 긴급 권한 철회, 실제 Host 식별·CLI 탐지·인증·명령 실행은 이번 검증 범위 밖입니다. 실행 파일을 지정하지 않았을 때의 §7.5 탐지는 기존 Host 경로에서 처리해야 합니다. 인증 정보는 설정에 추가하지 않았습니다.
- 전역 MCP/Hook을 자동으로 등록하지 않습니다. 실제 Provider 설정, RN 설치 도구의 Backup·Diff, E2E-09, VS Code 화면, Remote SSH는 시험하지 않았습니다(Linux 단위·통합 시험은 §4의 psyki-nas 행). PH1-RN과 통합 담당이 일회용 환경에서 확인해 주십시오.
- 설치 경로는 객체 키를 점으로 구분합니다. 키 자체의 점과 배열 인덱스는 지원하지 않습니다. JSON은 다시 직렬화하므로 공백과 순서가 달라질 수 있습니다. TOML은 독립된 표를 추가하거나 제거한 뒤 전체 값을 대조합니다. 전체 재직렬화가 필요하고 원문에 `#`이 있으면 주석 유실을 피하기 위해 거부합니다.
- 두 파일의 교체는 단일 Transaction이 아닙니다. 교체 사이 프로세스 강제 종료와 잠금에 참여하지 않는 외부 편집기의 동시 쓰기는 완전히 방지하지 못합니다. 설치 전 Backup·Diff와 중단 후 기록 대조를 PH1-RN에서 확인해 주십시오.

## 4. 시험

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| `cargo test -p telos-schema --test config_contract --offline` | 2026-12-27 | Windows / Psyki-HOME | H0 계약 유지 | 4개 통과 | 0 | Contract |
| `cargo test -p telos-core --offline --test config_layers --test config_install` | 2026-12-27 | Windows / Psyki-HOME | §3.6 완료 기준과 반례 확인 | 16개 통과 | 0 | 통합, 실제 임시 파일 |
| `cargo test --workspace --offline` | 2026-12-27 | Windows / Psyki-HOME | 회귀 실패 없음 | 346개 통과, 실패 0개, 무시 50개 | 0 | 워크스페이스 회귀 |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | 2026-12-27 | Windows / Psyki-HOME | 경고 없음 | 통과 | 0 | 정적 검사 |
| `cargo fmt --all --check` | 2026-12-27 | Windows / Psyki-HOME | 포맷 차이 없음 | 통과 | 0 | 포맷 검사 |
| `cargo test --offline --workspace` | 2026-12-27 | Linux x64 / psyki-nas (Worktree `~/tw-ph1-config`, `17b4253`) | 회귀 실패 없음 | 347개 통과, 실패 0개, 무시 50개(통합 담당 실행) | 0 | 워크스페이스 회귀 |
| `cargo clippy --offline --workspace --all-targets -- -D warnings` | 2026-12-27 | Linux x64 / psyki-nas | 경고 없음 | 통과(통합 담당 실행) | 0 | 정적 검사 |

- rustc와 cargo는 1.100.0입니다. Provider CLI·Extension·RN·Node를 직접 실행하는 실환경 시험은 하지 않았습니다.
- 첫 `cargo check -p telos-core --offline`에서 `libsqlite3-sys`의 `cl.exe`가 종료 코드 2를 반환했습니다. 프로세스의 `TEMP`와 `TMP`를 이 Worktree의 `target/tmp`로 지정한 뒤 재검사와 위 Core 시험이 통과했습니다. 네트워크는 사용하지 않았습니다.
- 시험용 설정과 설치 대상은 `target/config-<난수>/`에 만들었습니다. 실제 사용자 전역 설정은 변경하지 않았습니다. 전체 시험 표준 출력은 로컬 `target/config-workspace.log`에 있습니다. 무시된 시험은 통과 수에 포함하지 않았습니다.

## 5. 반례 결과

| 시험 | 확인 결과 |
|---|---|
| `layers_record_each_origin_and_pin_a_sorted_digest`, `equal_values_from_different_sources_have_different_digests` | TOML의 순서와 주석은 Digest에 영향을 주지 않았습니다. 값 또는 출처만 달라져도 Digest가 바뀌었습니다. |
| `only_host_may_grant_and_all_scopes_can_narrow` | 프로젝트 단독 허용, 다른 Host·쓰기 Workspace 추가, 네트워크 허용 전환과 부모 위임 밖의 권한 확대를 막았습니다. |
| `host_bound_keys_reject_entire_project_and_task` | Provider와 RN 경로를 각각 프로젝트와 Task에 넣었을 때 모두 로드를 거부했습니다. |
| `unsupported_listing_syntax_and_unknown_fields_are_rejected`, `named_commands_and_profiles_are_atomic_and_validated` | 알 수 없는 키, 문법 오류, 지원하지 않는 목록 표시, 중복 Profile, 0초 Timeout, Task 명령 정의를 거부했습니다. |
| `preexisting_values_including_equal_values_are_never_adopted`, `edited_values_and_unrelated_changes_survive_removal` | 기존 사용자 값과 설치 후 수정한 값을 보존했습니다. 위조한 Digest로도 지우지 않았습니다. |
| `concurrent_services_do_not_lose_sibling_entries`, `failed_registry_replacement_rolls_back_the_target` | 동시 등록한 두 키가 남았습니다. Windows에서 기록 파일을 잠가 교체를 막았을 때 원래 대상 내용이 복구됐습니다. |

## 6. 변경 요청과 인계

### 6.1 Spec 반영 요청

아래는 이번 구현에서 정한 세부 규칙의 문장 초안입니다.

- **§13.1 일반 설정** — “설정은 계층 파일당 최대 256 KiB의 UTF-8 TOML로 읽습니다. 마스터와 Provider는 필드별로 합성합니다. 마스터 Provider가 바뀌면 따로 지정하지 않은 이전 모델은 이어받지 않습니다. 모델 목록 생략은 상속, 빈 배열은 초기화입니다. 검증 명령은 이름별, 예산 Profile은 ID별로 정의 전체를 교체합니다. 한 계층에서 같은 Profile ID를 반복할 수 없습니다.”
- **§13.1 권한과 출처** — “사용자/Host 권한이 없으면 권한을 부여하지 않습니다. `permissions` 항목은 누적 교집합을 담고 마지막으로 상한을 제공한 계층을 출처로 기록합니다. 제품 기본값과 명시적 Task 입력은 파일 경로를 생략합니다. 최종 항목을 키 순으로 정렬하고 값·계층·출처를 포함한 압축 JSON의 객체 키를 정렬하여 SHA-256을 계산합니다. 표기는 `sha256:<소문자 16진수>`입니다.”
- **§13.1 설치 기록과 §12.3 제거** — “Host가 지정한 사용자 상태 경로에 `InstalledSetting`의 JSON 배열을 저장합니다. 대상 파일은 절대 경로로 기록하며 `.toml`은 TOML, 나머지는 JSON으로 읽습니다. 대상과 기록은 파일당 최대 16 MiB입니다. 항목 값은 설정과 같은 방식으로 해시합니다. 기존 소유 기록이 없으면 같은 값도 충돌로 처리합니다. 변경 중에는 기록 파일 이름에 `.lock`을 붙인 파일을 잠급니다.”

### 6.2 변경 요청 초안

**Run별 최종 설정과 출처 저장을 위한 후속 요청입니다.** 이번 작업에서는 계약을 바꾸지 않았습니다.

- **필요한 필드** — `ContextSnapshot`에 `resolved_config: Option<ResolvedConfig>`를 추가하는 방안을 제안합니다. 이전 기록을 읽을 때만 생략을 허용하고 신규 Run은 저장 전에 존재 여부와 Digest 일치를 검사합니다.
- **이유** — §13.1은 Run별 최종 값·출처·해시 보존을 요구합니다. 현재 `ContractDigests`에 `config_digest`와 `policy_revision`이 있지만 `RunRecord`와 `ContextSnapshot`에는 `ResolvedConfig` 전체를 담는 필드가 없습니다. 파일이 바뀌면 해시만으로 이전 값을 복원할 수 없습니다.
- **영향 작업** — PH1-CONTRACT, PH1-CONTEXT, PH1-PERSIST, PH1-SCHED, PH1-HOST, PH1-INTEGRATION입니다. 사용자 경로와 명령 인자가 외부로 노출되지 않도록 공개 응답 범위도 확인해 주십시오.
- **시험 계획** — 이전 Snapshot 역직렬화, 신규 기록 누락·Digest 불일치 거부, 설정 변경 후 기존 Run 재조회, 재시작 뒤 출처 보존, 생성 Schema와 Extension 회귀를 확인합니다.

### 6.3 통합 담당이 할 일

1. OD-14에 따라 배정표에 계약 확인과 검토 결과를 적고 커밋해 주십시오. `6eb0c30`에는 `Cargo.lock`의 `telos-core` 의존성 목록에 `toml` 한 줄이 빠져 있습니다. Cargo가 자동 추가한 한 줄은 작업 범위에 맞춰 원복했습니다. 통합 시 이 변경을 함께 반영해 주십시오.
2. 실행 Host의 `APPDATA` 또는 `XDG_CONFIG_HOME`을 `user_config_path`에 넘기고, 저장소 밖 사용자 상태 디렉터리의 `installed.json` 등을 지정해 `FileConfigService::new(user_file, registry)`를 구성해 주십시오. `Arc<dyn ConfigService>`로 주입하고 `resolve(project_root)`를 호출하면 `project_config_path`의 파일도 읽습니다.
3. Phase 0 `LocalPolicyConfig::load` 전환 시 명시적 Task 값이 있으면 `resolve_for_task`를 적용해 주십시오. `ResolvedConfig.settings`에서 `master.provider`, `master.model`, `providers.<id>.models`, `providers.<id>.executable`, `providers.<id>.vscodeListing`, `rnExecutable`, `artifactMaxBytes`를 읽습니다. `commands.<이름>`과 `budgetProfiles.<id>`의 값은 각각 `ValidationCommand`와 `BudgetProfile`로 역직렬화합니다.
4. MASTER에서 `effective_permissions`에 실제 Plan·부모 위임·Task 요청 범위를 빠짐없이 넘겨 주십시오. 명령의 이름·허용 인자·최종 정의와 실행 Host, Workspace, 모델 허용 여부를 실행 전에 확인해 주십시오. Phase 0의 Workspace 경로 매핑과 Provider별 도구·인증 정책은 별도로 연결해야 합니다. 이전 정책의 토큰·사용자 전용 승인·미허가 실행 거부 회귀를 유지해 주십시오.
5. §6.2 저장 방안을 검토하고 `Psyki-NAS`에서 Linux 시험을 실행해 주십시오. RN·MCP 실제 설치·제거와 화면 검증 결과는 별도로 기록하고, 미지원·미검증 항목은 §7.1에 따라 지원 백로그 반영 여부를 확인해 주십시오.
