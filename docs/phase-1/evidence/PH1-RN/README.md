# PH1-RN 검증 기록

| 항목 | 값 |
|---|---|
| 작업 ID | PH1-RN |
| 담당 | Codex CLI, Thread `01a2b364-138a-7151-bb98-83d0b16ef067` |
| Branch / Worktree | `ph1/rn` / `D:\worktree\TelosWeaver\ph1-rn` |
| 기준 Commit | 착수 `f7c9b07`, 통합 담당의 `master` `1a37425` 병합 뒤 `abc01ac`에서 검증했습니다. |
| 결과 Commit | OD-14에 따라 커밋하지 않았습니다. 검토와 커밋은 통합 담당이 맡습니다. |
| 계약 기준 | [배정표 §1·§5](../../WORK_ALLOCATION.md)의 `33e8292`, RN RPC `0.1`, 병합된 Phase 1 Local API `1.0`과 PH1-CONFIG 구현을 확인했습니다. 계약을 변경하지 않았습니다. |

## 1. 수정 파일

| 파일 | 변경 내용 |
|---|---|
| `rn-fork/src/setup.rs` | 에이전트별 사전 검사, 소유 기록, 백업, 변경 내역, 설치·제거와 반례 시험을 구현했습니다. |
| `rn-fork/src/setup/zcode.rs` | 기본 설정과 대체 설정에 같은 소유 규칙을 적용했습니다. |
| `rn-fork/src/daemon/rpc.rs` | 발신자 검증과 중복·충돌·제거 메서드 회귀 시험을 추가했습니다. |
| `rn-fork/TELOSWEAVER.md` | [패치 목록](../../../../rn-fork/TELOSWEAVER.md)에 31·32번을 추가했습니다(RN-08). |
| `crates/rn-client/src/lib.rs` | `rn_status`, `rn_send`, `degraded_status`와 연결·버전·응답 검사를 추가했습니다. |
| `crates/rn-client/tests/client.rs` | 가짜 RPC와 실제 Fork를 이용하는 시험을 추가했습니다. |
| `docs/phase-1/evidence/PH1-RN/README.md` | 이 문서를 작성했습니다. |

## 2. 구현한 기능

### 2.1 설치와 제거 (§12.3·§13.1, RN-01, CFG-03, E2E-09)

- 명시적으로 실행한 `telos-rn setup`은 에이전트별로 대상 파일을 모두 검사한 뒤 반영합니다. `--dry-run`은 설치 기록과 백업을 만들지 않습니다. 한 에이전트에서 충돌하면 해당 에이전트의 설치를 건너뛰고 다른 에이전트를 처리합니다. 비대화식 명령은 실패를 종료 코드로 알립니다.
- `<RN 상태>/setup/setup.json`의 `settings`에 `InstalledSetting`을 저장합니다. 소유자는 `InstallOwner::RnFork`이고 파일의 절대 경로, 키, `args_digest`로 계산한 SHA-256, 설치 시각을 기록합니다. [PH1-CONFIG](../PH1-CONFIG/README.md)와 같은 `install_decision`과 `uninstall_decision`을 사용합니다. 같은 값도 기존 소유 기록이 없으면 가져오지 않습니다.
- MCP는 등록 키, Hook은 이벤트별 그룹, 권한은 개별 규칙, 독립 플러그인은 파일, dsh는 표시한 블록을 비교합니다. Hook 순서가 달라져도 같은 그룹을 찾습니다. 사용자가 수정한 그룹과 중복돼 구분할 수 없는 그룹은 보존하고 알립니다. Claude Code는 CLI의 출력 문자열을 근거로 제거하던 경로를 사용자 범위 JSON 직접 편집으로 바꿨습니다.
- `setup.lock`으로 같은 RN 상태의 편집을 직렬화합니다. 변경 전에 원문을 `<ULID>.bak-telos-rn`에, 키의 추가·제거와 Digest, 백업 대응을 `<ULID>.diff`에 저장합니다. 변경 내역에는 설정값을 넣지 않습니다. 백업에는 비밀이 포함될 수 있어 Windows 사용자 전용 DACL과 Unix 0600을 적용합니다.
- 교체 직전에 파일을 다시 읽습니다. 중간 실패 시 이번에 쓴 내용이 남은 파일만 되돌립니다. `--remove`는 현재 파일 전체가 설치 직후와 같고 소유 항목이 모두 정리됐을 때만 백업 Digest를 확인한 뒤 원문으로 복원하거나 새로 만든 파일을 지웁니다. 후속 변경이 있으면 일치한 항목만 제거합니다.

### 2.2 RPC와 장애 (§12.1·§12.2·§12.5, RN-02·03·11, COMM-01·03·07·08)

- `rpc.json`, 응답 프레임, `rn.hello`, `health.get`의 버전과 Host 일관성을 검사합니다. Health의 두 Commit이 비어 있거나 연결이 끊기거나 RN이 장애를 보고하면 사용 가능으로 표시하지 않습니다. 송신 대기와 응답 대기에 한 요청의 제한 시간을 적용합니다. 쓰기가 중단되면 불완전한 프레임을 재사용하지 않습니다.
- `rn_send`는 같은 Host의 통제된 `cli` 메일함에 `pull`로만 보냅니다. 발신자는 `rn.hello`의 Core 메일함으로 고정하며 Fork도 다른 발신자를 거부합니다. 수신자 Fingerprint와 연결 여부는 Fork가 확인합니다. 본문은 최대 64 KiB 텍스트입니다. 승인처럼 보이는 문자열도 실행 권한으로 해석하지 않습니다(SAFE-11·14).
- 최초 접수 시각에 TTL 1초부터 604800초까지를 더해 절대 기한을 고정합니다. Core 발신자와 API 멱등 키의 Digest로 RN의 ID와 키를 정합니다. 재시도할 때 같은 시각을 넘기면 같은 Envelope가 됩니다. Fork가 보관한 Receipt를 반환하고 다른 내용은 거부합니다. 전달과 실행·검증·Task 완료는 별도 상태입니다.

## 3. Stub·미지원·미검증

- 이 변경은 RN Fork와 Client 범위입니다. Phase 1 Daemon, Local API, 설치 명령과 UI 연결은 §6에 남겼습니다. 실제 IDE 전달, Agy Probe, 원격·팀, Managed Run 주소 등록은 추가하지 않았습니다. Artifact 참조가 있는 Envelope는 기존처럼 거부합니다.
- 설치 시험은 10종 설정 형식의 일회용 파일을 사용했습니다. 실제 Provider가 읽고 실행하는 동작, 대화형 마법사, 사용자 전역 설정, 실제 Claude CLI를 쓰는 장애 시험, Linux와 Remote SSH는 검증하지 않았습니다.
- JSON은 편집 후 다시 직렬화할 수 있습니다. 설정 내용의 복원과 접근 권한·타임스탬프의 원상 복구는 구분합니다. 여러 파일과 기록을 한 번에 교체하지 못하므로 강제 종료나 잠금에 참여하지 않는 외부 편집기와의 경합이 남습니다. 백업·Diff와 현재 값을 대조하고 소유권이 불명확한 값을 자동 삭제하지 마십시오.
- 버전 호환과 Commit 필드의 존재를 확인했습니다. 배포 허용 SHA 목록의 집행과 특정 릴리스의 검증은 통합 단계에 남습니다.

## 4. 시험

실행 환경은 Windows 11 빌드 26300, `Psyki-HOME`, rustc·cargo 1.100.0, `telos-rn` 0.12.11입니다. 실제 Health 응답에서 RPC `0.1`, Upstream `b3557ff454cd26a04c2a18804ba83ae5db8b119d`, Fork `abc01ac5afae3296257766ad31f1bc335d9fbda8-dirty`를 확인했습니다. 미커밋 상태의 결과입니다. Provider CLI, Extension, Node는 사용하지 않았습니다.

| 명령 | 날짜 | OS/Host | 기대 결과 | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|---|
| 루트 `cargo test --workspace --offline` | 2026-12-27 | Windows / Psyki-HOME | 공통 회귀 | 447개 통과, 68개 기본 제외 | 0 | Contract·Mock·통합 |
| 루트 `cargo clippy --workspace --all-targets --offline -- -D warnings` | 2026-12-27 | Windows / Psyki-HOME | 경고 없음 | 통과 | 0 | 정적 검사 |
| 루트 `cargo fmt --all --check` | 2026-12-27 | Windows / Psyki-HOME | 차이 없음 | 통과 | 0 | 정적 검사 |
| `rn-fork`에서 `cargo build --offline --locked` | 2026-12-27 | Windows / Psyki-HOME | 독립 빌드 | 통과 | 0 | 실제 빌드 |
| `rn-fork`에서 `cargo test --workspace --offline` | 2026-12-27 | Windows / Psyki-HOME | 설치·RPC·DB 회귀 | 208개 통과, 제외 없음 | 0 | 단위·통합 |
| `rn-fork`에서 `cargo clippy --workspace --all-targets --offline -- -D warnings` | 2026-12-27 | Windows / Psyki-HOME | 경고 없음 | 통과 | 0 | 정적 검사 |
| `rn-fork`에서 `cargo fmt --all --check` | 2026-12-27 | Windows / Psyki-HOME | 차이 없음 | 통과 | 0 | 정적 검사 |
| 루트 `cargo test -p telos-rn-client --offline --test client -- --include-ignored` | 2026-12-27 | Windows / Psyki-HOME | 실제 Fork와 격리 설정 확인 | 11개 통과. 기본 8개와 실제 바이너리 3개입니다. | 0 | Mock·실환경 |
| 루트 `cargo test -p telos-core --offline --test phase0_rn -- --ignored --exact rn_round_trip_restart_and_stop_with_core` | 2026-12-27 | Windows / Psyki-HOME | Core가 띄운 RN 왕복과 재시작 | 왕복 뒤 `taskkill` 실패로 재시작·종료 미검증 | 101 | 추가 실환경 |
| `cargo tree --manifest-path rn-fork/Cargo.toml --offline --locked --depth 1`, 소스·바이너리 검색, `telos-rn daemon`, `telos-rn rpc health.get` | 2026-12-27 | Windows / Psyki-HOME | DEC-07 제거 경로 재유입 검사 | §5의 관찰 범위에서 재유입을 찾지 못했습니다. | 0 | 정적 검사·실환경 |

- Windows에서는 기존 Cargo·Rustup 캐시 경로를 먼저 지정하고 프로세스의 HOME·USERPROFILE·APPDATA·LOCALAPPDATA·XDG_CONFIG_HOME과 Provider 설정 경로를 `target/rn-home` 아래에 두었습니다. TEMP·TMP는 `target/tmp`, `GIT_CEILING_DIRECTORIES`는 루트 `target`의 절대 경로입니다. `TELOS_RN_EXECUTABLE`은 `rn-fork/target/debug/telos-rn.exe`의 절대 경로입니다. 새 CLI 시험은 자식 환경을 비우고 별도 임시 HOME과 RN 상태를 지정합니다.
- 최초 전체 시험에서 `workspace_modes::other_hosts_and_p1_modes_are_rejected`가 실패했습니다. `git -C target/tmp rev-parse --show-toplevel`이 상위 작업 트리를 찾았습니다. Git 탐색 상한을 지정한 뒤 같은 위치가 비 Git 폴더로 판정됐고 단독·전체 시험이 통과했습니다. Core 소스는 수정하지 않았습니다.
- 로컬 로그는 `target/verified1.log`부터 `verified4.log`까지, `target/rnFinal1.log`부터 `rnFinal4.log`까지와 `target/rootA5.log`입니다. 임시 관찰 도구 `target/observe.py`와 로그는 Git에 넣지 않습니다. 설치 시험은 백업·Diff·원문 복원을 검증하고 임시 설정 폴더를 회수합니다.

## 5. 반례 결과

| 대상 | 시험과 관찰 결과 |
|---|---|
| 소유권·충돌 | `setup_preflights_both_files_and_never_adopts_an_unowned_value`에서 기존 MCP, 같은 이름의 Hook, 잘못된 JSON과 배열, 기록을 잃은 동일 값을 거부했습니다. Hook 충돌 때 먼저 검사한 MCP도 쓰지 않았습니다. |
| 백업·Diff·복원 | `setup_backs_up_and_restores_only_unchanged_files`에서 Codex MCP 1건과 Hook 5건의 기록, 백업 원문, Diff의 키, 재설치와 미리 보기 무변경, 제거 뒤 CRLF 원문 일치와 새 파일 삭제를 확인했습니다. `intervening_edit_rolls_back_only_our_earlier_writes`에서 외부 편집을 보존하고 앞선 쓰기를 되돌렸습니다. |
| 사용자 후속 변경 | `remove_preserves_modified_mcp_hook_groups_and_later_additions`와 `ambiguous_hooks_and_tampered_backups_are_not_used_for_removal`에서 수정된 MCP·Hook, 순서 변경, 사용자 추가 항목, 중복 그룹을 보존하고 변조된 백업을 거부했습니다. |
| CLI 설치·제거 | `isolated_setup_and_removed_cli_entry_points`와 `isolated_setup_preserves_other_agents_and_edited_plugins`에서 실제 Fork로 Codex·Gemini·Claude·Grok·Cursor·ZCode·Copilot·opencode·pi·dsh 형식을 시험했습니다. 기존 Task MCP 이름, 사용자 서버, 변경한 pi 파일이 남았습니다. |
| 전송·권한 | `controlled_envelope_pins_expiry_sender_and_receipt_id`에서 기한과 상관 ID를 확인하고 잘못된 Receipt ID를 거부했습니다. Fork의 `core_reaches_attached_sessions_only_and_hears_their_receipts_and_replies`에서 위조 발신자와 미연결 수신자를 거부했습니다. 첫 시험에서 후속 응답을 기다리다가 대기 알림을 건너뛰어 시간 초과가 발생했습니다. 대기 알림을 먼저 확인하도록 시험 순서를 고친 뒤 통과했습니다. |
| TTL·장애 | `controlled_send_replay_expiry_and_disconnect`에서 같은 요청은 한 번만 수신했고 다른 본문은 충돌했습니다. TTL 0·604801초와 이미 지난 기한은 거부했습니다. 1초 기한이 지난 대기 메시지는 수신되지 않았고 상태는 `expired`였습니다. 직접 띄운 RN을 종료하면 사용 불가였고 같은 상태 폴더에서 재시작하니 기존 `delivered`와 ID가 유지됐습니다. |
| 비호환·SAFE-12 | `incompatible_or_degraded_health_never_reports_available`에서 버전·Host 불일치와 장애를 확인했습니다. `host_execution::degraded_rn_health_does_not_gate_run_start_tracking_replay_or_cancel`은 통과했습니다. 추가 Core 실환경 시험은 `phase0_rn.rs:216`에서 중단됐습니다. 별도로 띄운 일회용 자식에 대한 `taskkill /F /PID`도 종료 코드 1과 접근 거부를 반환했습니다. Client가 직접 수행한 재시작과 Core 자동 재시작은 구분합니다. |
| RN-07 | Fork의 `store::receipt_tests`에서 이전 Schema 백업, 최근 3개 보관, 재시작 시 수신 미확인 상태를 확인했습니다. |

### DEC-07 제거 경로 회귀 (RN-09·10·11·12)

[Phase 0 처리표](../../../phase-0/evidence/PH0-RN/RN-00/README.md)와 [제거 검증](../../../phase-0/evidence/PH0-RN/RN-08/README.md)을 기준으로 확인했습니다.

- `src/daemon/reason.rs`, `src/daemon/update.rs`, `src/proof.rs`, `src/migrate.rs`, 두 설치 스크립트와 기존 스크립트 시험은 없었습니다. 프로세스 생성과 설정·진입점, 직접 의존성을 대조했습니다. `ring::` 직접 참조는 Relay 목록의 서명 검증과 시험을 담은 `signed.rs`에만 있었습니다. 팀·Relay와 사용자가 지정한 Codex 경로는 유지합니다.
- 실행 파일에서 `reason session`, `install.sh`, `install.ps1`, `auto_update`, `REASON_NETWORK_BIN_DIR`, `Request::Proof`, `verified_people`, `__relay`, `reason.session.list` 문자열은 각각 0건입니다. CLI는 제거된 명령을 종료 코드 2로 거부했습니다. 인증 뒤 RPC도 제거 메서드에 `unknown_method`를 반환했습니다. Provider 목록과 Endpoint 신원은 기존 RPC 시험으로 확인했습니다.
- 팀 미가입 Daemon PID 20284에서 Health 확인 뒤 약 3.44초 동안 Windows Toolhelp의 부모 PID와 `netstat -ano`를 12회 대조했습니다. 자식과 TCP·UDP 항목은 매회 0건이었습니다. 임시 HOME에는 RN 상태 폴더의 잠금, 기계 키, SQLite·WAL·SHM, RPC 토큰과 주소만 생겼습니다. 표본 사이의 짧은 활동, 다른 폴더의 모든 쓰기, 팀 가입 동작은 이 관찰로 판정할 수 없습니다. 구현 담당의 자체 검토입니다.

## 6. 인계

### Spec 반영 요청

기존 계약 안에서 정한 구현 세부 사항입니다. 다음 문구를 검토해 주십시오.

- §12.2에 “P0 Local API의 통제된 대상은 같은 Host에서 RN에 연결한 CLI 메일함으로 제한하고 `pull`로 전송합니다. 최초 접수 시각과 TTL로 정한 기한은 같은 키의 재시도에도 유지합니다. 발신자와 API 멱등 키의 Digest를 RN의 메시지 ID, 상관 ID, 멱등 키로 사용합니다.”를 제안합니다.
- §12.3·§13.1에 “독립 RN 설치 도구는 상태 디렉터리 아래에 에이전트별 변경 내역과 설정 원문 백업, 항목별 소유 기록을 남깁니다. Hook 배열에서는 이벤트별 등록 그룹 전체를 비교합니다. 설치 직후 파일과 바이트가 일치할 때만 검증된 원문을 복원합니다. 동일한 항목을 두 설치 도구가 동시에 관리하지 않습니다.”를 제안합니다.

### 통합 담당이 할 일

1. **Daemon과 상태 보고** — `Phase1Daemon::start`에서 `Phase1Core.settings.resolve(project_root)`의 Host 설정 `rnExecutable`을 확인해 주십시오. 기존 `integration::RnLaunch { executable, home: state_dir.join("rn"), host_id, codex_bin }`과 공용 런타임을 `RnService::start(launch, runtime).await`에 넘기고 미설정이면 `RnService::not_configured(runtime)`을 사용하십시오. `Arc<RnService>`를 보관하고 `Phase1Api::health`에 `component()`를 넣어 주십시오. 연결한 Host가 요청 Host와 같은지 확인하고, 종료 시 `shutdown().await`를 호출하십시오. RN 장애 중에도 Supervisor의 추적·취소·결과 보존을 유지하십시오.
2. **Local API** — `crates/core/src/api/phase1.rs`의 `Phase1Api::call`에서 `RnStatus` 고정 응답을 교체하고 `RnSend`를 연결하십시오. 재시작 후 바뀐 연결을 쓰도록 요청마다 `RnService::client()`를 조회하십시오. `rn.status`는 빈 객체에 대해 `RnClient::rn_status().await -> RnStatusResult`를 반환합니다. 연결 전 오류에는 `ClientError::degraded_status()`를 쓸 수 있습니다. 연결이 없으면 `available=false`, Health 없음, 비밀을 제외한 사유를 반환하십시오.
3. **전송** — Client 범위의 인증과 프로젝트·Host·대상 허용을 확인한 뒤 `RnClient::rn_send(&RnSendParams, admitted_at: SystemTime).await -> Result<RnSendResult, ClientError>`를 사용하십시오. `Phase1Api`의 `replay`와 `remember`를 참고해 메서드·키·요청 Digest를 대조하고 최초 접수 시각을 송신 전에 고정·보존하십시오. 응답이 유실된 뒤 새 시각으로 재계산하면 같은 키에 다른 기한이 되어 충돌합니다. 기존 결과가 있으면 `RnClient::status(message_id)`로 최신 Receipt를 확인할 수 있습니다. 충돌은 `Conflict`, 잘못된 입력은 `InvalidRequest`, 거부·신원 불일치는 `Forbidden`, 통신 장애는 `Unavailable`로 매핑하는 방안을 권합니다. 수신 이벤트를 실행 승인이나 Task 결과로 넘기지 마십시오.
4. **설치 명령** — 사용자가 명시적으로 선택한 대상만 미리 보여 주고 백업·Diff를 남기십시오. Core가 관리할 객체 키는 `Phase1Core.settings`의 `ConfigService::install(InstallOwner::RnFork, &target, "mcpServers.telos-rn", value)` 또는 Codex의 `"mcp_servers.telos-rn"`을 사용하십시오. `value`는 해당 서버 하나의 설정입니다. 제거는 `installed()`에서 소유자·파일·키를 대조한 원본 기록만 `uninstall(&setting)`에 전달하고 `UserModified`를 보존·보고하십시오. Task MCP는 별도 소유자입니다. Core의 `installed.json`과 Fork의 `setup/setup.json`은 별도 기록입니다. 같은 파일에 두 경로를 연이어 실행하지 마십시오. 현 ConfigService는 배열 내부 그룹을 다루지 못합니다. Hook까지 필요한 에이전트의 독립 설치는 해당 에이전트의 MCP와 Hook을 함께 관리하는 명시적 `telos-rn setup` 경로에서 검증했습니다. 현재 비대화식 `setup`은 탐지한 전체 대상에 적용되므로 개별 대상만 요청한 Core 명령에서 자동 호출하지 마십시오.
5. **수용 확인** — 아래 Linux 시험과 Core 재시작 시험을 실행해 주십시오. Windows에서도 `taskkill`을 사용할 수 있는 환경에서 추가 시험을 다시 실행하십시오. 실제 Managed Run 중 RN 장애와 취소·결과 보존, UI 표시, Core 설치 명령 통합 후 E2E-09를 별도로 확인해 주십시오. 결과를 배정표와 수용 대조표에 기록하고 미검증 항목은 지원 백로그에 반영하십시오.

### Psyki-NAS에서 실행할 명령

저장소 루트에서 실행합니다. 아래 명령은 이 세션에서 실행하지 않았습니다. 기존 Rust 캐시와 짧은 임시 경로를 사용하고 설정 경로는 하위 Shell에서만 바꿉니다.

```bash
(
  set -eu
  root="$PWD"
  export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
  export PATH="$CARGO_HOME/bin:$PATH" CARGO_NET_OFFLINE=true
  mkdir -p "$root/target"
  dir="$(mktemp -d "$root/target/rn.XXXXXX")"
  export HOME="$dir" TMPDIR="$dir" GIT_CEILING_DIRECTORIES="$root/target"
  export XDG_CONFIG_HOME="$dir/.config" XDG_STATE_HOME="$dir/state"
  export CODEX_HOME="$dir/.codex" CLAUDE_CONFIG_DIR="$dir/.claude" GEMINI_CLI_HOME="$dir/.gemini"
  unset TELOS_RN_HOME TELOS_RN_CODEX_BIN
  (cd rn-fork
    cargo build --offline --locked
    cargo test --workspace --offline
    cargo clippy --workspace --all-targets --offline -- -D warnings
    cargo fmt --all --check
    cargo tree --offline --locked --depth 1
  )
  export TELOS_RN_EXECUTABLE="$root/rn-fork/target/debug/telos-rn"
  cargo test --workspace --offline
  cargo clippy --workspace --all-targets --offline -- -D warnings
  cargo fmt --all --check
  cargo test -p telos-rn-client --offline --test client -- --include-ignored
  cargo test -p telos-core --offline --test phase0_rn -- --ignored --exact rn_round_trip_restart_and_stop_with_core
)
```

DEC-07은 §5의 소스·바이너리 대조도 반복해 주십시오. 별도 임시 HOME의 팀 미가입 Daemon에서 `rpc.json` PID와 실행 PID를 대조하고 `ps --ppid`, `ss -tunap`, `stat -c '%a %n'`으로 자식, 해당 PID의 통신, 소켓과 토큰 권한 0600을 확인하십시오. 직접 시작한 프로세스만 종료하고 실행 시간과 표본 수를 기록해 주십시오.

## 7. 통합 결과 (PH1-INTEGRATION, 2026-12-27)

작성: `claude-opus-5.5/session-c9336d2c`. 위 1~6절은 Codex(Thread `01a2b364-138a-7151-bb98-83d0b16ef067`)가 썼고, 이 절은 통합 담당이 덧붙였습니다.

### Core 연결

- `Phase1Api::attach_rn`, `rn.status`(요청마다 지금 연결 조회), `rn.send`(최초 접수 시각을 보내기 전에 `api` 멱등 기록 `rn.send.admitted:<키>`에 저장하고 재시도에 다시 씀, 같은 키 재요청은 최신 Receipt를 붙여 돌려줌, 오류 매핑 `conflict`·`invalid_request`·`forbidden`·`not_found`·`unavailable`). `core.health`에 `rn` 구성 요소.
- `Phase1Daemon::start`가 Host 설정 `rnExecutable`이 있으면 `RnService::start`로 프로젝트별 상태 폴더 아래 `rn`에 띄우고, 종료 때 정지합니다. 없으면 Degraded(설정 안 됨)입니다.
- Spec v1.5.24 §12.2·§12.3에 위 6절의 Spec 반영 요청과 연결 방식을 넣었습니다.
- 남은 것: Core 설치 명령에서 RN 설치·제거 호출(6절 4번), 확장 표시.

### 통합 담당이 다시 실행한 시험

| 명령 | 날짜 | OS/Host | 실제 결과 | 종료 상태 | 종류 |
|---|---|---|---|---|---|
| `rn-fork`에서 build·`cargo test --workspace --offline`·clippy·fmt | 2026-12-27 | Windows / Psyki-HOME | 208개 통과, clippy·fmt 통과 | 0 | 단위·통합 |
| 루트 `cargo test --workspace --offline`, clippy, fmt | 2026-12-27 | Windows / Psyki-HOME | 448개 통과, 실패 0개, 무시 69개 | 0 | 회귀 |
| `client -- --include-ignored`, `phase1_api rn_ -- --include-ignored`, `phase0_rn -- --ignored` | 2026-12-27 | Windows / Psyki-HOME | 11개, 2개, 2개 통과. Codex Sandbox에서 `taskkill`로 실패한 `rn_round_trip_restart_and_stop_with_core`도 통과. `a_managed_run_goes_on_and_cancels_while_rn_is_down`은 실제 Claude 사용 | 0 | 실환경 |
| `_logs/nas-rn.sh`(Fork build·시험·clippy·fmt, 루트 회귀, `host_linux` RN 있음·없음, 실제 RN 시험, `phase1_h2` 3회, clippy, fmt) | 2026-12-27 | Linux / Psyki-NAS | Fork 216개, 루트 448개 통과(무시 71개). `host_linux`: RN 있음 `rn` ok·`rn.status` available, 없음 degraded. `client` 11개, `phase1_api` RN 2개, `phase0_rn` 재시작 1개 통과 | 0 | 회귀·실환경 |

Linux DEC-07 프로세스·네트워크 관찰(6절 마지막 문단)은 실행하지 않았습니다.

## 8. COMM-10 P0 후속 작업 — Artifact Version 참조

2026-12-27에 `ph1/comm10`의 계약 기준 `de0db08`에서 작업했습니다. 담당은 PH1-RN이며 커밋은 통합 담당에게 맡겼습니다. §3의 Artifact 참조 거부는 이 변경 전의 결과입니다.

### 수정 파일과 동작

| 파일 | 변경 내용 |
|---|---|
| `crates/rn-client/src/lib.rs`, `crates/rn-client/tests/client.rs` | `rn_send`가 16개를 넘는 요청을 RPC 전에 거부하고 참조 목록을 순서대로 Envelope에 담습니다. Mock과 실제 Fork 시험을 보강했습니다. |
| `rn-fork/src/daemon/envelope.rs` | `messages.send`가 각 `artifactId`와 `versionId`에 기존 `check_id`를 적용합니다. 16개 초과, 잘못된 ID, 동일한 ID 쌍의 중복은 `InvalidParams`입니다. 같은 Artifact의 다른 Version은 허용합니다. 전체 Envelope의 기존 Digest에 참조 목록도 포함되므로 같은 키에서 Version만 바꿔도 `IdempotencyConflict`입니다. |
| `rn-fork/src/proto.rs`, `rn-fork/src/store.rs` | 로컬 메시지에 `Vec<ArtifactVersionRef>`를 추가했습니다. 메시지·Receipt와 함께 저장하던 `envelopes.envelope`에서 참조를 읽습니다. 단건·미확인·보류 조회에 같은 규칙을 적용했습니다. Envelope 행이나 필드가 없으면 빈 목록입니다. DB Schema 2를 유지하며 열 추가와 신규 Migration은 없습니다. |
| `rn-fork/src/daemon/rpc.rs`, `rn-fork/src/render.rs` | 해당 메시지의 참조를 `InboundMessage.artifacts`에 담고 `listen`과 `held`에 `artifact <artifactId>@<versionId>` 형식으로 표시합니다. 본문과 첨부 파일은 그대로 유지합니다. |
| `rn-fork/src/daemon/mail.rs`, `rn-fork/src/daemon/ask.rs`, `rn-fork/src/daemon/sessions.rs`, `rn-fork/src/main.rs` | 기존 메시지 생성부와 시험에서 빈 목록을 초기화합니다. 원격 Peer가 주장하는 로컬 참조는 제거하고 이를 시험했습니다. |
| `rn-fork/TELOSWEAVER.md`, `docs/phase-1/evidence/PH1-RN/README.md` | 패치 목록 33번과 이 절을 추가했습니다. |

### Windows 시험

실행일은 2026-12-27이고 Host는 Windows `Psyki-HOME`입니다. rustc·cargo 1.100.0과 로컬에서 빌드한 `telos-rn` 0.12.11을 사용했습니다. §4와 같이 임시 HOME·설정·TMP를 루트 `target/` 아래에 격리했습니다. 실제 RN 시험의 `TELOS_RN_EXECUTABLE`은 이 작업 트리의 `rn-fork/target/debug/telos-rn.exe` 절대 경로입니다.

| 위치 | 명령 | 종류 | 결과 | 종료 코드 |
|---|---|---|---|---|
| 루트 | `cargo test --workspace --offline` | 전체 회귀 | 449개 통과, 71개 기본 제외 | 0 |
| `rn-fork` | `cargo build --offline --locked` | 독립 빌드 | 통과 | 0 |
| `rn-fork` | `cargo test --offline` | 단위·통합 | 211개 통과, 제외 없음 | 0 |
| 루트·`rn-fork` 각각 | `cargo clippy --workspace --all-targets --offline -- -D warnings` | 정적 검사 | 두 곳 모두 통과 | 각각 0 |
| 루트·`rn-fork` 각각 | `cargo fmt --all --check` | 포맷 검사 | 두 곳 모두 통과 | 각각 0 |
| 루트 | `cargo test -p telos-rn-client --offline --test client -- --include-ignored` | Mock·실제 Fork | 11개 통과 | 0 |
| 루트 | `cargo test -p telos-core --offline --test phase1_api rn_ -- --include-ignored` | 기존 API 회귀·실제 Fork | 2개 통과. 참조 생략 요청과 RN 미연결 동작을 확인했습니다. | 0 |

- `artifact_versions_are_bounded_preserved_and_part_of_the_digest`에서 기존 거부 사례 `e-7`을 유효한 참조 16개 수용으로 바꿨습니다. 17개, 중복, 빈 ID, 길이 초과와 허용하지 않는 문자를 거부했고 거부 뒤 Receipt가 없었습니다.
- `artifact_references_survive_reopen_and_legacy_messages_have_none`에서 DB를 닫고 다시 열어 Version과 보류 출력을 확인했습니다. 이전 형식과 빈 목록, 일반 메시지를 읽었고 기존 Schema 0 이관 시험에서도 빈 목록을 확인했습니다.
- `core_mailbox_events_keep_the_envelopes_artifact_versions`는 Fork 시험용 Core 메일함으로 보낸 Envelope의 참조가 구독 이벤트에 들어오는지 확인했습니다. 일반 답장에는 참조가 없습니다.
- `controlled_send_replay_expiry_and_disconnect`에서 실제 CLI 메일함이 같은 키 재시도 뒤 `artifact review-report@v1`을 한 번만 표시했습니다. Version만 바꾼 요청은 충돌했고, 다시 읽거나 TTL이 만료되거나 RN 재시작 후 재요청해도 참조가 다시 표시되지 않았습니다.

### 남은 제한과 통합 확인

Fork는 참조의 형식만 확인합니다. Artifact 내용과 존재 여부를 조회하지 않습니다. 통합 담당은 Core에서 같은 프로젝트에 해당 Version이 있는지 확인하고 `Phase1Api::rn_send`의 `rn.send.admitted`와 `rn.send` 양쪽 요청 Digest에 참조 목록을 반영해 주십시오. 기준 커밋의 Digest는 Endpoint·본문·TTL만 포함해 참조가 달라도 기존 응답을 반환할 수 있습니다. 빈 목록은 기존 Digest와 호환되는지, 존재하지 않는 Version을 전송 전에 거부하는지, 같은 키에서 Version만 바꾸면 충돌하는지 확인해 주십시오.

이번 변경의 Linux 실행, Core의 참조 포함 전송, 실제 Attached Session 전달은 미검증입니다. Linux에서는 §6의 격리 환경에서 위 시험을 실행해 주십시오. 이번 작업에서는 `taskkill`을 사용하는 Phase 0 강제 종료 시험을 실행하지 않았습니다.

## 9. 실제 사용자 설정 설치 (RN-01, 2026-12-27, OD-43)

사용자가 Windows·Psyki-NAS 양쪽 설치를 선택했습니다. 기준은 master `adba8a8`, `telos-rn` 0.12.11 Release입니다.

| 단계 | Windows (Psyki-HOME) | Linux (Psyki-NAS) |
|---|---|---|
| 실행 파일 | `%LOCALAPPDATA%\telos-weaver\bin\telos-rn.exe` | `~/.local/share/telos-weaver/bin/telos-rn` |
| `setup --dry-run` | Claude Code(`~/.claude.json` `mcpServers`, `~/.claude/settings.json` `permissions.allow`), Codex(`config.toml` MCP, `hooks.json` Hook 5개), Gemini CLI(`settings.json` MCP·Hook 5개), Copilot CLI(MCP·Hook 파일) | 같음 |
| `setup` | 종료 0 | 종료 0 |
| `doctor` | 네 에이전트 `wired up`, Daemon 실행 중, 팀 없음 | 같음 |
| Claude 반영 | `claude mcp list`: `telos-rn ✔ Connected` | 같음 |
| Codex 반영 | `codex exec`(gpt-6-luna, 읽기 전용): `mcp__telos_rn__ask_user`·`check_inbox`·`list_team`·`send_message`. 시험 Thread Archive | 같음, 시험 Thread Archive |
| Core 설정 해석 | `rnExecutable` 해석·파일 존재(임시 시험, 커밋 안 함) | 같음, `providers.agy.vscodeListing = hidden`도 확인 |
| Core 연동 | `phase1_api::rn_send_through_the_api_reaches_a_cli_mailbox_once` 통과(3.42초) | 같은 시험 통과, `host_linux`: 실제 Daemon이 설치본을 띄워 health `rn` ok(`rpc 0.1`, Fork `adba8a8`), `rn.status` available |

제한: Antigravity CLI는 `~/.gemini/settings.json`을 읽지 않아(`agy mcp list`: 서버 없음) RN이 연결되지 않습니다(RN-04, P1). Codex Hook은 Codex가 처음 실행할 때 사용자가 승인해야 합니다. 실제 설정의 제거는 사용자가 설치 유지를 선택해 실행하지 않았고, 제거 절차는 격리 Home 시험으로 판정합니다(§4).
