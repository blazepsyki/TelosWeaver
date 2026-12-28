# CI와 Release 절차

GitHub Actions 워크플로 두 개의 동작과 배포 절차입니다. 결정 근거와 바꾸는 방법은 [OD-45](phase-1/OPERATING_DECISIONS.md)에 있습니다.

## CI (`.github/workflows/ci.yml`)

`master` push, Pull Request, 수동 실행 때 Windows(`windows-latest`)와 Linux(`ubuntu-24.04`)에서 돕니다.

| Job | 내용 |
|---|---|
| Rust | `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked --no-fail-fast`, `rn-fork`에서 `cargo test --locked --no-fail-fast` |
| Extension | `extension`에서 `npm ci`, `npm test`(단위 시험) |

- Rust 버전은 워크플로의 `RUST_TOOLCHAIN`(지금 `1.100.0`)으로 고정합니다. 로컬 두 Host와 같은 버전입니다.
- 실제 Provider·RN·Extension Host를 쓰는 시험(`#[ignore]`, `npm run test:core`, `test:host`)은 CI에서 돌지 않습니다. 계정과 CLI 설치가 필요하기 때문입니다. 이 시험은 지금처럼 Windows·Psyki-NAS에서 직접 돌립니다.

## Release (`.github/workflows/release.yml`)

### 배포물

| 파일 | 내용 |
|---|---|
| `telos-weaver-<버전>-windows-x64.zip` | `telos-weaver.exe`(Core), `telos-rn.exe`(RN Fork), 라이선스, `rn-fork/`(Fork 라이선스·NOTICE·변경 기록) |
| `telos-weaver-<버전>-linux-x64.tar.gz` | 같은 구성의 Linux 바이너리(ubuntu-24.04에서 빌드, glibc 2.39 이상) |
| `telos-weaver-<버전>.vsix` | VS Code 확장 |
| `SHA256SUMS.txt` | 위 파일의 SHA-256 |

### 배포 기록

| 버전 | 태그 커밋 | 상태 | 비고 |
|---|---|---|---|
| 0.1.0 | `fb821a2` (2026-12-28) | Draft | 체크섬과 Windows·Linux 바이너리의 `--version` 확인. `.vsix` 설치는 미확인. 아이콘(`eb31062`)은 태그 뒤에 추가되어 빠져 있음. Worker 위임이 되지 않으므로(SB-29~32, 태그 뒤에 고침) 공개하지 않고 다음 버전으로 대체하는 것을 권장 |

### 배포하는 순서

1. 버전을 올립니다. `Cargo.toml`의 `[workspace.package] version`과 `extension/package.json`의 `version`을 같은 값(예: `0.1.0`)으로 바꾸고, 루트와 `rn-fork` 두 곳에서 `cargo update -w`(RN Fork는 `cargo update -p telos-schema`)로 `Cargo.lock`을 갱신해 함께 커밋합니다. RN Fork는 경로 의존성으로 `telos-schema`를 쓰므로 `rn-fork/Cargo.lock`도 바뀝니다(빠뜨리면 CI의 `--locked`가 실패). RN Fork 자체 버전(`rn-fork/Cargo.toml`)은 원본을 따르므로 바꾸지 않습니다.
2. 커밋을 `master`에 push하고 CI가 통과하는지 봅니다.
3. 태그를 만들어 push합니다.

   ```text
   git tag -a v0.1.0 -m "TelosWeaver 0.1.0"
   git push origin v0.1.0
   ```

4. Release 워크플로가 태그와 두 버전이 같은지 확인합니다. 다르면 빌드 전에 멈춥니다. 같으면 배포물을 빌드해 **Draft Release**를 만듭니다.
5. GitHub의 Releases에서 Draft를 열어 파일과 자동 생성된 변경 목록을 확인한 뒤 Publish합니다.

태그 없이 배포물만 미리 빌드해 보려면 Actions 탭에서 Release 워크플로를 수동 실행합니다. 버전 확인과 Release 생성은 건너뛰고, 버전은 `<Cargo 버전>-dev.<커밋 7자리>`로 붙여 Artifact로만 남깁니다.

### 설치

- Core·RN: 압축을 풀고 VS Code 설정 `telosWeaver.corePath`에 `telos-weaver(.exe)`의 절대 경로를 넣습니다. RN을 쓰려면 `telos-rn`을 고정 위치에 두고 `telos-rn setup`을 실행한 뒤 Host 설정에 `rnExecutable`을 넣습니다(OD-43).
- 확장: VS Code에서 **Extensions: Install from VSIX...**로 `.vsix`를 설치합니다. Marketplace에는 올리지 않습니다.
- 바이너리에는 코드 서명이 없습니다. Windows SmartScreen이 경고할 수 있습니다.
