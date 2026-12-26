//! Google Antigravity (`agy`) Managed 실행 (Spec §7.1, §7.2, §7.3, §7.4, §7.5, §7.6, §9.2, DEC-08, AGENT-05, PH0-AGY·PH1-AGY).
//!
//! - 실행 파일은 `google.google-antigravity` 확장이 `~/.gemini/bin/agy[.exe]`에 내려받아 관리하는 CLI입니다 ([`cli_rule`], DEC-06, §7.5).
//! - Run 하나는 `agy [--app_data_dir=antigravity] --input-format stream-json --output-format stream-json`
//!   프로세스 하나와 Turn 하나입니다. 프롬프트를 stdin의 Stream JSON 메시지(`{"event":"user","message":{"role":"user","content":...}}`)로
//!   보내고 즉시 stdin을 닫습니다. `stdin`을 열어 둔 채 프로세스 종료만 기다리지 않으며(§7.4),
//!   명령줄 인용·길이 문제와 `-p` 인자 파싱 모호성을 피합니다.
//! - 후속 Turn은 같은 Run의 추가 입력이 아니라 다음 Run의 `SessionMode::Resume`(`--conversation <id>`)으로 직렬화해 실행합니다 (§7.4, §8.1).
//!   `agy --help`와 1.6.4 실환경 실험에서 확인한 대로 `--input-format stream-json`은 stdin의 각 줄을 별도 Turn으로
//!   실행하며 진행 중인 Turn에 주입하는 수단이 없으므로 `send_input`은 미지원(`UnsupportedCapability`, SB-06)입니다.
//! - Capability의 `supported`/`unverified`는 실환경 증거의 버전과 사전 점검으로 정합니다([`preflight`], §7.1 판정 기준, H0 D11·D14).
//! - 특정 Turn 기준 재개(`SessionMode::Resume`의 `source_turn_id`)는 CLI 수단이 없으므로 최신 지점으로 대체하지 않고 `UnsupportedCapability`로 거부합니다 (Spec §2.1, §7.1, SB-04).
//! - Headless Print 모드에는 실행 중 승인 응답(`control_request`/`control_response`) 경로가 없습니다 (§7.4, SB-02).
//!   권한 확인이 필요한 동작은 소프트 거부되고 `result.denied_actions` 및 `step_update` 오류로 보고됩니다.
//!   따라서 `answer_approval`은 `UnsupportedCapability`를 반환하고, 시작 전 모드·권한 설정을 사용합니다.
//! - Headless Print 모드에서 `/fork`는 거부되고 `--fork` 플래그도 없으므로 `SessionMode::NativeFork`는 `UnsupportedCapability`로 거부합니다 (`FORK-POC-01`, SB-01).
//! - `RunContext.taskMcp`가 있으면 그 Run에만 Workspace의 `.agents/plugins/telos-task/{plugin.json, mcp_config.json}`과
//!   세션 한정 `--settings '{"permissions":{"allow":["mcp(telos-task_<server>/*)"]}}'`로 Task MCP 서버를 연결합니다([`mcp`], §9.2, H0 D5, A1).
//!   사용자 전역 설정(`~/.gemini/**`)은 바꾸지 않으며 Run 종료 때 자기 플러그인 폴더만 정리합니다.
//! - `SessionMode::Capsule`은 새 세션으로 시작하며 이전 세션(`source_session_id`)을 쓰지 않고 Core가 만든 본문을 전달합니다.
//!   `capsule_version_id`가 없으면 실행 전에 거부합니다 (REQ1-003, SB-11).
//! - 데이터 디렉터리와 VS Code 확장 대화 목록 표시(`vscode_listing`, §7.5·§7.6·`DEC-08`·`AGENT-05`)는 `AGY-DATA-01~05` 검증에 따라
//!   기본값 `listed`(`AgyVsCodeListing::Listed` ↔ `AgyDataDirMode::ExtensionShared`, `--app_data_dir=antigravity`)를 쓰며,
//!   `hidden`(`AgyVsCodeListing::Hidden` ↔ `AgyDataDirMode::DefaultCli`)은 플래그를 생략해 `~/.gemini/antigravity-cli`에 분리 기록합니다.
//!   옵션 수용 여부를 확인해 거부되면 조용히 다른 디렉터리로 바꾸지 않고 `unsupported`로 보고합니다 (§7.5).

use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use telos_schema::{
    ApprovalAnswer, Capability, CapabilityEvidence, CapabilityState, EvidenceLevel, FailureKind,
    PreflightReport, ProviderEvent, RunContext, RunInspection, RunStarted, SessionMode, TaskSpec,
    capability_keys, judge, major_minor,
};

use crate::{
    AdapterError, AgentAdapter, CliBinaryRule, ProviderCliRule,
    runtime::{
        CommandSpec, OutputEvent, OutputLimits, OutputStream, ProcessRuntime, RuntimeError,
        StdinMode,
    },
};

pub mod mcp;
pub mod preflight;
mod protocol;
mod run;

use mcp::Injection;
use run::{Clock, RunEntry};

pub const PROVIDER_ID: &str = "agy";
pub const EXTENSION_ID: &str = "google.google-antigravity";

/// `--app_data_dir=antigravity`에 전달하는 확장 데이터 디렉터리 이름입니다 (§7.5).
pub const EXTENSION_APP_DATA_DIR: &str = "antigravity";

const SEND_INPUT_REASON: &str = "stream-json runs one turn per stdin line with no mid-turn steering (--help and 1.6.4 experiment); a run holds one turn, so follow-up turns run as a new resumed run (§7.3, §7.4, SB-06)";
const NATIVE_RESUME_LIMITS: &str = "resumes from the latest point via --conversation; resuming at a specific turn is unsupported and rejected before start (§7.1, SB-04)";
const VSCODE_LISTING_LIMITS: &str = "listed uses --app_data_dir=antigravity to record in ~/.gemini/antigravity/conversation_summaries.db; hidden omits --app_data_dir (~/.gemini/antigravity-cli) where login state is isolated per directory and Linux Remote SSH uses <app_data_dir>/antigravity-oauth-token (AGY-DATA-02, §7.6)";
const ANSWER_APPROVAL_REASON: &str = "headless print mode has no live approval response path; permissions are configured before start (§7.4, SB-02)";
const NATIVE_FORK_REASON: &str =
    "headless print mode rejects /fork and has no --fork flag (FORK-POC-01, SB-01)";

/// Stream JSON 한 줄의 상한. 상한을 넘으면 Protocol 오류로 처리합니다 (§7.3, REQ-003).
const OUTPUT_LIMITS: OutputLimits = OutputLimits {
    max_line_bytes: 4 * 1024 * 1024,
    max_buffered_bytes: 16 * 1024 * 1024,
};

/// 실행 Host의 VS Code `targetPlatform`에 맞는 확장 관리형 실행 파일 규칙입니다 (§7.5 표, PROV-01).
pub fn cli_rule(target_platform: &str) -> Option<ProviderCliRule> {
    let (os, _arch) = target_platform.split_once('-')?;
    let binary = match os {
        "win32" => "agy.exe",
        "linux" | "alpine" | "darwin" => "agy",
        _ => return None,
    };
    Some(ProviderCliRule {
        extension_id: EXTENSION_ID.into(),
        binary: CliBinaryRule::Managed {
            home_relative_path: PathBuf::from(".gemini/bin").join(binary),
        },
        binary_name: binary.into(),
        version_args: vec!["--version".into()],
    })
}

/// VS Code 확장(`google.google-antigravity`)의 대화 목록 표시 모드입니다 (Spec §7.6, DEC-08, AGENT-05).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgyVsCodeListing {
    /// `--app_data_dir=antigravity`(`AgyDataDirMode::ExtensionShared`)를 전달해
    /// 확장과 같은 `~/.gemini/antigravity/conversation_summaries.db` 및 `conversations/<id>.db`에 기록합니다 (기본값).
    #[default]
    Listed,
    /// `--app_data_dir` 옵션을 생략(`AgyDataDirMode::DefaultCli`)해
    /// CLI 기본 디렉터리(`~/.gemini/antigravity-cli`)에 분리 기록합니다.
    /// 확장 허브가 실행 중이면 확장 인덱스에 `source = CORTEX_TRAJECTORY_SOURCE_CLI` 행이 생길 수 있으나,
    /// 확장 UI가 이를 목록에서 걸러 표시하지 않음(숨겨짐)을 사용자 화면 확인(`07b7210`, Windows 로컬, 확장 1.9.0·`agy` 1.4.7)으로 확인했습니다
    /// (`docs/phase-0/evidence/PH0-AGY/VSCODE_LISTING.md` §3.3·§4, Linux·Remote SSH는 미판정).
    /// 디렉터리별로 로그인 상태가 분리되므로(`AGY-DATA-02`) 별도 CLI 로그인이 없으면 인증 실패로 보고합니다.
    Hidden,
}

impl AgyVsCodeListing {
    /// 표시 모드에 대응하는 데이터 디렉터리 모드를 돌려줍니다 (§7.5, §7.6).
    pub const fn data_dir_mode(self) -> AgyDataDirMode {
        match self {
            Self::Listed => AgyDataDirMode::ExtensionShared,
            Self::Hidden => AgyDataDirMode::DefaultCli,
        }
    }
}

impl From<AgyVsCodeListing> for AgyDataDirMode {
    fn from(listing: AgyVsCodeListing) -> Self {
        listing.data_dir_mode()
    }
}

/// Antigravity Managed 실행의 데이터 디렉터리 선택 규칙입니다 (§7.5, §7.6, AGY-DATA-01~05, DEC-08).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AgyDataDirMode {
    /// `--app_data_dir=antigravity`를 전달해 VS Code 확장의 로그인 상태와 대화 목록(`~/.gemini/antigravity`)을 공유합니다 ([`AgyVsCodeListing::Listed`]).
    #[default]
    ExtensionShared,
    /// `--app_data_dir` 옵션을 생략해 CLI 기본 디렉터리(`~/.gemini/antigravity-cli`)를 씁니다 ([`AgyVsCodeListing::Hidden`]).
    DefaultCli,
    /// 지정한 이름 또는 경로를 `--app_data_dir=<value>`로 전달합니다.
    Custom(OsString),
}

impl AgyDataDirMode {
    /// VS Code 대화 목록 표시 모드로 데이터 디렉터리 모드를 만듭니다 (§7.6, DEC-08).
    pub const fn from_vscode_listing(listing: AgyVsCodeListing) -> Self {
        listing.data_dir_mode()
    }

    /// 현재 데이터 디렉터리 모드가 대응하는 VS Code 대화 목록 표시 모드를 돌려줍니다 (§7.6).
    /// `Custom` 디렉터리는 표준 `listed`·`hidden` 모드에 해당하지 않으므로 `None`입니다.
    pub const fn vscode_listing(&self) -> Option<AgyVsCodeListing> {
        match self {
            Self::ExtensionShared => Some(AgyVsCodeListing::Listed),
            Self::DefaultCli => Some(AgyVsCodeListing::Hidden),
            Self::Custom(_) => None,
        }
    }

    pub fn cli_arg(&self) -> Option<OsString> {
        match self {
            Self::ExtensionShared => {
                Some(format!("--app_data_dir={EXTENSION_APP_DATA_DIR}").into())
            }
            Self::DefaultCli => None,
            Self::Custom(value) => {
                let mut arg = OsString::from("--app_data_dir=");
                arg.push(value);
                Some(arg)
            }
        }
    }
}

/// Run마다 Core가 정하는 실행 조건입니다. 경로·권한은 승인된 Workspace·Policy에서 나와야 합니다 (§7.2, §7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyLaunch {
    /// 검증된 Workspace 경로. 사용자 임의 경로를 그대로 쓰지 않습니다.
    pub cwd: PathBuf,
    pub prompt: String,
    /// `None`이면 CLI 기본 모델입니다 (예: `Some("gemini-3.8-flash-low".into())`).
    pub model: Option<String>,
    /// 추론 강도 (`low`, `medium`, `high`, `xhigh`, `max`).
    pub effort: Option<String>,
    /// 에이전트 실행 모드 (`accept-edits`, `auto`, `plan`). `None`이면 CLI 기본(`request-review`)입니다.
    /// `dangerously-skip-permissions`나 `bypassPermissions`는 거부합니다.
    pub mode: Option<String>,
    /// 추가 허용 디렉터리 (`--add-dir`).
    pub add_dirs: Vec<PathBuf>,
    /// 프롬프트 앞의 `/`가 로컬 슬래시 명령으로 해석되지 않게 막습니다 (`--disable-slash-commands`).
    pub disable_slash_commands: bool,
    /// 추가 CLI 인자. 보안·비대화형 규칙에 어긋나는 플래그는 거부합니다.
    pub extra_args: Vec<String>,
}

/// Task·Run에서 [`AgyLaunch`]를 만듭니다. Core가 승인된 Workspace·Policy·문맥 조립으로 구현합니다.
pub trait AgyLaunchResolver: Send + Sync {
    fn resolve(&self, task: &TaskSpec, context: &RunContext) -> Result<AgyLaunch, AdapterError>;
}

impl AgyLaunchResolver for AgyLaunch {
    fn resolve(&self, _task: &TaskSpec, _context: &RunContext) -> Result<AgyLaunch, AdapterError> {
        Ok(self.clone())
    }
}

pub struct AgyConfig {
    /// §7.5 탐지 결과의 실행 파일. Adapter 수명 동안 바꾸지 않습니다.
    pub executable: PathBuf,
    /// 탐지 결과의 CLI 버전 (예: `1.4.7`).
    pub cli_version: String,
    pub host_id: String,
    pub runtime: Arc<dyn ProcessRuntime>,
    pub launcher: Arc<dyn AgyLaunchResolver>,
    /// 취소 시 정상 종료를 기다리는 시간. 지나면 강제 종료합니다.
    pub cancel_grace: Duration,
    /// 데이터 디렉터리 모드 (§7.5, §7.6). 기본값 [`AgyDataDirMode::ExtensionShared`]는 [`AgyVsCodeListing::Listed`]와 같습니다.
    pub data_dir_mode: AgyDataDirMode,
    /// `--app_data_dir` 옵션을 쓰는 모드일 때 실행 전 버전 확인(§7.5 규칙 5)에서 옵션 수용이 확인되었는지 여부.
    /// `false`이면 다른 디렉터리로 조용히 바꾸지 않고 Capability를 `unsupported`로 둡니다.
    pub data_dir_option_supported: bool,
}

impl AgyConfig {
    /// VS Code 확장 대화 목록 표시 모드(`listed` 기본 / `hidden`)를 데이터 디렉터리 모드에 반영합니다 (§7.6, DEC-08).
    pub fn with_vscode_listing(mut self, listing: AgyVsCodeListing) -> Self {
        self.data_dir_mode = listing.data_dir_mode();
        self
    }

    /// 현재 데이터 디렉터리 모드가 대응하는 VS Code 대화 목록 표시 모드를 돌려줍니다 (§7.6).
    pub const fn vscode_listing(&self) -> Option<AgyVsCodeListing> {
        self.data_dir_mode.vscode_listing()
    }
}

pub struct AgyAdapter {
    config: Option<AgyConfig>,
    evidence: Vec<CapabilityEvidence>,
    runs: Mutex<HashMap<String, Arc<RunEntry>>>,
    keys: Mutex<HashMap<String, String>>,
    clock: Clock,
}

impl Default for AgyAdapter {
    /// 실행 파일이 없는 Adapter. 모든 실행을 `unsupported`로 거부합니다.
    fn default() -> Self {
        Self::with_config(None)
    }
}

impl AgyAdapter {
    #[allow(private_interfaces)]
    pub fn new(config: AgyConfig) -> Self {
        Self::with_config(Some(config))
    }

    /// 실행 Host의 VS Code `targetPlatform`에 맞는 확장 실행 파일 규칙입니다 (§7.5 표).
    pub fn cli_rule(target_platform: &str) -> Option<ProviderCliRule> {
        cli_rule(target_platform)
    }

    /// 외부 호출자와 통합 시험에서 공개 타입만으로 `AgyAdapter`를 구성합니다.
    #[allow(clippy::too_many_arguments)]
    pub fn configured(
        executable: PathBuf,
        cli_version: String,
        host_id: String,
        runtime: Arc<dyn ProcessRuntime>,
        cancel_grace: Duration,
        cwd: PathBuf,
        prompt: String,
        model: Option<String>,
        effort: Option<String>,
        mode: Option<String>,
    ) -> Self {
        let launch = AgyLaunch {
            cwd,
            prompt,
            model,
            effort,
            mode,
            add_dirs: Vec::new(),
            disable_slash_commands: false,
            extra_args: Vec::new(),
        };
        Self::new(AgyConfig {
            executable,
            cli_version,
            host_id,
            runtime,
            launcher: Arc::new(launch),
            cancel_grace,
            data_dir_mode: AgyVsCodeListing::default().data_dir_mode(),
            data_dir_option_supported: true,
        })
    }

    /// VS Code 확장 대화 목록 표시 모드(`listed` 기본 / `hidden`)를 설정합니다 (Spec §7.6, DEC-08, AGENT-05).
    ///
    /// - [`AgyVsCodeListing::Listed`] (기본값): `--app_data_dir=antigravity`(`ExtensionShared`)
    /// - [`AgyVsCodeListing::Hidden`]: 옵션 생략(`DefaultCli`, `~/.gemini/antigravity-cli`)
    pub fn with_vscode_listing(mut self, listing: AgyVsCodeListing) -> Self {
        if let Some(config) = &mut self.config {
            config.data_dir_mode = listing.data_dir_mode();
        }
        self
    }

    /// 현재 Adapter에 설정된 VS Code 대화 목록 표시 모드를 돌려줍니다 (§7.6).
    pub fn vscode_listing(&self) -> Option<AgyVsCodeListing> {
        self.config.as_ref().and_then(AgyConfig::vscode_listing)
    }

    /// `--app_data_dir` 옵션을 생략하고 CLI 기본 디렉터리(`~/.gemini/antigravity-cli`, [`AgyVsCodeListing::Hidden`])를 쓰도록 설정합니다.
    pub fn with_default_cli_data_dir(self) -> Self {
        self.with_vscode_listing(AgyVsCodeListing::Hidden)
    }

    /// 지정한 `--app_data_dir=<value>` 값을 쓰도록 설정합니다.
    pub fn with_custom_data_dir(mut self, dir: impl Into<OsString>) -> Self {
        if let Some(config) = &mut self.config {
            config.data_dir_mode = AgyDataDirMode::Custom(dir.into());
        }
        self
    }

    /// 실행 전 버전 확인에서 `--app_data_dir` 옵션 수용 여부를 기록합니다 (§7.5).
    pub fn with_data_dir_option_supported(mut self, supported: bool) -> Self {
        if let Some(config) = &mut self.config {
            config.data_dir_option_supported = supported;
        }
        self
    }

    /// Core가 기록한 실환경 증거를 내장 증거([`preflight::builtin_evidence`])에 더합니다 (§7.1, P2).
    pub fn with_evidence(mut self, evidence: impl IntoIterator<Item = CapabilityEvidence>) -> Self {
        self.evidence.extend(evidence);
        self
    }

    /// 모델을 호출하지 않는 사전 점검을 실행합니다 (H0 D14, P3). `detect`도 같은 점검을 실행해 판정에 씁니다.
    pub async fn preflight(&self, host_id: &str) -> Result<PreflightReport, AdapterError> {
        let config = self.config()?;
        Ok(self.run_preflight(config, host_id).await.report())
    }

    async fn run_preflight(&self, config: &AgyConfig, host_id: &str) -> preflight::Preflight {
        preflight::run(preflight::PreflightRequest {
            runtime: config.runtime.as_ref(),
            executable: &config.executable,
            discovered_version: &config.cli_version,
            host_id,
            data_dir_mode: &config.data_dir_mode,
            checked_at: (self.clock)(),
        })
        .await
    }

    /// 이 플랫폼에서 `key`의 실환경 시험을 통과한 CLI 버전입니다.
    fn passed_versions(&self, key: &str, platform: &str) -> Vec<&str> {
        let mut versions: Vec<&str> = self
            .evidence
            .iter()
            .filter(|e| {
                e.passed && e.provider == PROVIDER_ID && e.key == key && e.platform == platform
            })
            .map(|e| e.cli_version.as_str())
            .collect();
        versions.sort_unstable();
        versions.dedup();
        versions
    }

    /// `--disable-slash-commands` 플래그 사용 여부를 설정합니다.
    #[allow(clippy::too_many_arguments)]
    pub fn with_disable_slash_commands(
        executable: PathBuf,
        cli_version: String,
        host_id: String,
        runtime: Arc<dyn ProcessRuntime>,
        cancel_grace: Duration,
        cwd: PathBuf,
        prompt: String,
        model: Option<String>,
        effort: Option<String>,
        mode: Option<String>,
        disable_slash_commands: bool,
        add_dirs: Vec<PathBuf>,
        extra_args: Vec<String>,
    ) -> Self {
        let launch = AgyLaunch {
            cwd,
            prompt,
            model,
            effort,
            mode,
            add_dirs,
            disable_slash_commands,
            extra_args,
        };
        Self::new(AgyConfig {
            executable,
            cli_version,
            host_id,
            runtime,
            launcher: Arc::new(launch),
            cancel_grace,
            data_dir_mode: AgyDataDirMode::ExtensionShared,
            data_dir_option_supported: true,
        })
    }

    /// `agy --app_data_dir=<dir> --version`을 실행해 비공개 데이터 디렉터리 옵션이 현재 CLI 버전에서
    /// 받아들여지는지 확인합니다 (Spec §7.5 규칙 5, AGY-DATA-01).
    pub async fn verify_extension_data_dir(
        runtime: &dyn ProcessRuntime,
        executable: &Path,
        cwd: &Path,
    ) -> Result<String, AdapterError> {
        Self::verify_data_dir_mode(runtime, executable, cwd, &AgyDataDirMode::ExtensionShared).await
    }

    #[allow(private_interfaces)]
    pub async fn verify_data_dir_mode(
        runtime: &dyn ProcessRuntime,
        executable: &Path,
        cwd: &Path,
        mode: &AgyDataDirMode,
    ) -> Result<String, AdapterError> {
        let mut args = Vec::new();
        if let Some(arg) = mode.cli_arg() {
            args.push(arg);
        }
        args.push("--version".into());
        let handle = runtime
            .spawn(CommandSpec {
                program: executable.to_path_buf(),
                args,
                cwd: cwd.to_path_buf(),
                env: vec![],
                stdin: StdinMode::Null,
                limits: OUTPUT_LIMITS,
            })
            .await
            .map_err(start_failed)?;

        let mut stdout_line = None;
        if let Ok(mut output) = handle.take_output() {
            let mut open = 2;
            while open > 0 {
                let Some(event) = output.next().await else {
                    break;
                };
                match event {
                    OutputEvent::Line {
                        stream: OutputStream::Stdout,
                        data,
                        ..
                    } if stdout_line.is_none() => {
                        if let Ok(text) = String::from_utf8(data) {
                            let trimmed = text.trim().to_owned();
                            if !trimmed.is_empty() {
                                stdout_line = Some(trimmed);
                            }
                        }
                    }
                    OutputEvent::Closed { .. } | OutputEvent::ReadError { .. } => open -= 1,
                    _ => {}
                }
            }
        }
        let status = handle.wait().await.map_err(start_failed)?;
        let _ = handle.terminate(Duration::ZERO).await;
        if status.code == Some(0)
            && let Some(version) = stdout_line
        {
            Ok(version)
        } else {
            Err(unsupported(
                capability_keys::MANAGED_RUN,
                "--app_data_dir option was rejected by the CLI; refusing to fall back to another data directory (§7.5)",
            ))
        }
    }

    fn with_config(config: Option<AgyConfig>) -> Self {
        Self {
            config,
            evidence: preflight::builtin_evidence(),
            runs: Mutex::new(HashMap::new()),
            keys: Mutex::new(HashMap::new()),
            clock: Arc::new(timestamp),
        }
    }

    fn config(&self) -> Result<&AgyConfig, AdapterError> {
        self.config.as_ref().ok_or_else(|| {
            unsupported(
                capability_keys::MANAGED_RUN,
                "Antigravity CLI was not discovered",
            )
        })
    }

    fn run(&self, run_id: &str) -> Result<Arc<RunEntry>, AdapterError> {
        self.runs
            .lock()
            .unwrap()
            .get(run_id)
            .cloned()
            .ok_or_else(|| AdapterError::UnknownRun {
                run_id: run_id.to_owned(),
            })
    }

    /// 같은 멱등 키·같은 Run이면 처음 결과를, 다른 Run이면 충돌을 돌려줍니다.
    fn replay(&self, context: &RunContext) -> Option<Result<RunStarted, AdapterError>> {
        let keys = self.keys.lock().unwrap();
        let conflict = || AdapterError::IdempotencyConflict {
            idempotency_key: context.idempotency_key.clone(),
        };
        match keys.get(&context.idempotency_key) {
            Some(run_id) if *run_id == context.run_id => {
                Some(self.run(run_id).map(|entry| entry.started.clone()))
            }
            Some(_) => Some(Err(conflict())),
            None if self.runs.lock().unwrap().contains_key(&context.run_id) => {
                Some(Err(conflict()))
            }
            None => None,
        }
    }
}

/// CLI 인자를 만듭니다. 프롬프트는 인자가 아니라 stdin(`--input-format stream-json`)으로 보냅니다.
fn command_args(
    config: &AgyConfig,
    launch: &AgyLaunch,
    context: &RunContext,
    injection: Option<&Injection>,
) -> Result<Vec<OsString>, AdapterError> {
    if config.data_dir_mode.cli_arg().is_some() && !config.data_dir_option_supported {
        return Err(unsupported(
            capability_keys::MANAGED_RUN,
            "--app_data_dir option is not supported by this Antigravity CLI version; refusing to fall back to another data directory (§7.5)",
        ));
    }

    if let Some(mode) = &launch.mode {
        let normalized = mode.trim();
        if normalized.eq_ignore_ascii_case("dangerously-skip-permissions")
            || normalized.eq_ignore_ascii_case("--dangerously-skip-permissions")
            || normalized.eq_ignore_ascii_case("bypassPermissions")
            || normalized.eq_ignore_ascii_case("bypass")
        {
            return Err(configuration(
                "skipping permissions is not allowed for managed Antigravity runs (§7.4)",
            ));
        }
        if !matches!(normalized, "accept-edits" | "auto" | "plan") {
            return Err(configuration(&format!(
                "unsupported Antigravity mode '{normalized}'; expected accept-edits, auto, or plan"
            )));
        }
    }

    if let Some(effort) = &launch.effort
        && !matches!(
            effort.as_str(),
            "none" | "low" | "medium" | "high" | "xhigh" | "max"
        )
    {
        return Err(configuration(&format!(
            "unsupported Antigravity effort '{effort}'; expected none, low, medium, high, xhigh, or max"
        )));
    }

    for extra in &launch.extra_args {
        if extra.contains("dangerously-skip-permissions")
            || extra == "--hub"
            || extra.starts_with("--hub=")
            || extra == "--remote-control"
            || extra == "-i"
            || extra == "--prompt-interactive"
        {
            return Err(configuration(&format!(
                "disallowed Antigravity flag '{extra}' for managed runs"
            )));
        }
        if injection.is_some() && (extra == "--settings" || extra.starts_with("--settings=")) {
            return Err(configuration(
                "extra_args may not set --settings when taskMcp injection is active",
            ));
        }
    }

    let mut args = Vec::new();
    if let Some(data_dir_arg) = config.data_dir_mode.cli_arg() {
        args.push(data_dir_arg);
    }

    match context.session.mode {
        SessionMode::Fresh => {}
        // 새 세션으로 시작하고 이전 세션(`sourceSessionId`)은 쓰지 않습니다. 본문은 Core가 만든 프롬프트에 들어 있습니다.
        // Capsule 참조가 없는 요청을 `fresh`처럼 조용히 실행하지 않습니다 (§2.1, REQ1-003, SB-11).
        SessionMode::Capsule => {
            if context.session.lacks_capsule_version() {
                return Err(configuration("capsule requires capsuleVersionId"));
            }
        }
        SessionMode::Resume => {
            // 특정 Turn 기준 재개는 CLI 수단이 없어 프로세스를 띄우기 전에 거부합니다 (Spec §2.1·§7.1, SB-04).
            if context.session.source_turn_id.is_some() {
                return Err(unsupported(
                    capability_keys::NATIVE_RESUME,
                    "resume at a specific turn is not supported by this CLI (only --conversation, which continues from the latest point)",
                ));
            }
            let source = context
                .session
                .source_session_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| configuration("resume requires sourceSessionId"))?;
            args.extend(["--conversation".into(), source.into()]);
        }
        SessionMode::NativeFork => {
            return Err(unsupported(
                capability_keys::NATIVE_FORK,
                "Antigravity CLI headless print mode does not support conversation forking (/fork is rejected in print mode and --fork is absent)",
            ));
        }
    }

    args.extend([
        "--input-format".into(),
        "stream-json".into(),
        "--output-format".into(),
        "stream-json".into(),
    ]);

    if launch.disable_slash_commands {
        args.push("--disable-slash-commands".into());
    }
    if let Some(model) = &launch.model {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = &launch.effort {
        args.extend(["--effort".into(), effort.into()]);
    }
    if let Some(mode) = &launch.mode {
        args.extend(["--mode".into(), mode.into()]);
    }
    for dir in &launch.add_dirs {
        args.extend(["--add-dir".into(), dir.as_os_str().to_owned()]);
    }
    // Task MCP 주입 Run에만 세션 한정 권한 규칙을 넘깁니다 (H0 D5, Spec §9.2, A1).
    if let Some(injection) = injection {
        args.extend(["--settings".into(), injection.settings_arg().into()]);
    }
    for extra in &launch.extra_args {
        args.push(extra.into());
    }
    Ok(args)
}

/// Antigravity `--input-format stream-json`의 사용자 메시지 한 줄입니다.
///
/// `agy` 1.4.7 `DecodeStreamInput`은 최상위 `"event": "user"`와 `"message": {"role": "user", "content": ...}`를 요구합니다.
fn prompt_line(prompt: &str) -> Vec<u8> {
    let mut line = serde_json::to_vec(&serde_json::json!({
        "event": "user",
        "message": { "role": "user", "content": prompt },
    }))
    .expect("prompt message serializes");
    line.push(b'\n');
    line
}

/// `judge`의 결과를 설명하는 근거입니다. 같은 버전의 증거로 `supported`이면 덧붙일 말이 없습니다.
fn judgment_basis(
    passed: &[&str],
    current: &str,
    platform: &str,
    report: &PreflightReport,
) -> Option<String> {
    if passed.contains(&current) {
        return None;
    }
    if current.is_empty() {
        return Some("the CLI version could not be read, so no evidence applies".into());
    }
    if passed.is_empty() {
        return Some(format!(
            "no environment test has passed on {platform} for this capability"
        ));
    }
    let tested = passed.join(", ");
    let same_line =
        major_minor(current).is_some_and(|mm| passed.iter().any(|v| major_minor(v) == Some(mm)));
    if !same_line {
        return Some(format!(
            "environment-tested on {tested}; {current} is a different major.minor and needs the environment tests again"
        ));
    }
    if report.passed() {
        return Some(format!(
            "environment-tested on {tested}; {current} is the same major.minor and passed the preflight checks"
        ));
    }
    let failed: Vec<String> = report
        .results
        .iter()
        .filter(|result| !result.passed)
        .map(|result| match &result.check {
            telos_schema::PreflightCheck::VersionOutput => "--version output".to_owned(),
            telos_schema::PreflightCheck::OptionAccepted { option } => {
                format!("{option} not accepted")
            }
            telos_schema::PreflightCheck::HelpContains { flag } => format!("{flag} not in --help"),
        })
        .collect();
    Some(format!(
        "environment-tested on {tested}; preflight failed for {current}: {}",
        failed.join(", ")
    ))
}

pub(crate) fn configuration(message: &str) -> AdapterError {
    AdapterError::Failure {
        kind: FailureKind::Configuration,
        message: message.into(),
    }
}

fn start_failed(error: RuntimeError) -> AdapterError {
    AdapterError::Failure {
        kind: FailureKind::StartFailed,
        message: error.to_string(),
    }
}

fn unsupported(capability: &str, reason: &str) -> AdapterError {
    AdapterError::UnsupportedCapability {
        capability: capability.into(),
        reason: reason.into(),
    }
}

#[async_trait]
impl AgentAdapter for AgyAdapter {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    async fn detect(&self, host_id: &str) -> Result<HashMap<String, Capability>, AdapterError> {
        let Some(config) = &self.config else {
            return Ok(HashMap::new());
        };
        let checked_at = (self.clock)();
        let capability = |state, evidence_level, reason: Option<&str>| Capability {
            state,
            provider_version: config.cli_version.clone(),
            host_id: host_id.to_owned(),
            checked_at: checked_at.clone(),
            evidence_level,
            reason: reason.map(str::to_owned),
        };
        let mut caps = HashMap::new();
        if host_id != config.host_id {
            caps.insert(
                capability_keys::MANAGED_RUN.into(),
                capability(
                    CapabilityState::Unsupported,
                    EvidenceLevel::Documented,
                    Some("the CLI was discovered on a different host"),
                ),
            );
            return Ok(caps);
        }

        if config.data_dir_mode.cli_arg().is_some() && !config.data_dir_option_supported {
            for name in [
                capability_keys::MANAGED_RUN,
                capability_keys::EVENT_STREAM,
                capability_keys::CANCEL,
                capability_keys::NATIVE_RESUME,
                capability_keys::VSCODE_LISTING,
            ] {
                caps.insert(
                    name.into(),
                    capability(
                        CapabilityState::Unsupported,
                        EvidenceLevel::EnvironmentTested,
                        Some(
                            "--app_data_dir option is not accepted by this CLI version; refusing to fall back to another data directory (§7.5, §7.6)",
                        ),
                    ),
                );
            }
            caps.insert(
                capability_keys::SEND_INPUT.into(),
                capability(
                    CapabilityState::Unsupported,
                    EvidenceLevel::ContractTested,
                    Some(SEND_INPUT_REASON),
                ),
            );
            caps.insert(
                capability_keys::ANSWER_APPROVAL.into(),
                capability(
                    CapabilityState::Unsupported,
                    EvidenceLevel::Documented,
                    Some(ANSWER_APPROVAL_REASON),
                ),
            );
            caps.insert(
                capability_keys::NATIVE_FORK.into(),
                capability(
                    CapabilityState::Unsupported,
                    EvidenceLevel::EnvironmentTested,
                    Some(NATIVE_FORK_REASON),
                ),
            );
            return Ok(caps);
        }

        // §7.1 판정 기준(H0 D11·D14): 같은 플랫폼의 통과 증거, 지금 보고된 버전, 그 기능에 필요한 사전 점검으로 정합니다.
        let preflight = self.run_preflight(config, host_id).await;
        let provider_version = preflight.report().cli_version;
        let platform = preflight::host_platform();
        // 버전을 읽지 못하면 어떤 증거와도 맞지 않아 `unverified`입니다.
        let current = preflight.version.as_deref().unwrap_or("");
        let judged_cap = |state, evidence_level, reason: Option<String>| Capability {
            state,
            provider_version: provider_version.clone(),
            host_id: host_id.to_owned(),
            checked_at: checked_at.clone(),
            evidence_level,
            reason,
        };

        for (key, limits) in [
            (capability_keys::MANAGED_RUN, None),
            (capability_keys::EVENT_STREAM, None),
            (capability_keys::CANCEL, None),
            (capability_keys::NATIVE_RESUME, Some(NATIVE_RESUME_LIMITS)),
        ] {
            let passed = self.passed_versions(key, &platform);
            let report = preflight.report_for(key);
            let state = judge(&passed, current, Some(&report));
            let basis = judgment_basis(&passed, current, &platform, &report);
            let reason = match (basis, limits) {
                (Some(basis), Some(limits)) => Some(format!("{basis}; {limits}")),
                (basis, limits) => basis.or(limits.map(str::to_owned)),
            };
            let level = if state == CapabilityState::Supported {
                EvidenceLevel::EnvironmentTested
            } else {
                EvidenceLevel::ContractTested
            };
            caps.insert(key.into(), judged_cap(state, level, reason));
        }

        // Spec §7.6 (DEC-08, AGENT-05): 운영자 설정이 `hidden`(`DefaultCli`)이어도 Capability는
        // 표시 수단(`--app_data_dir=antigravity`)의 지원 여부를 나타냅니다.
        let vscode_listing = if !config.data_dir_option_supported {
            judged_cap(
                CapabilityState::Unsupported,
                EvidenceLevel::EnvironmentTested,
                Some(
                    "--app_data_dir option is not accepted by this CLI version; VS Code conversation listing requires --app_data_dir=antigravity (§7.5, §7.6)".into(),
                ),
            )
        } else {
            let key = capability_keys::VSCODE_LISTING;
            let passed = self.passed_versions(key, &platform);
            let report = preflight.report_for(key);
            let state = judge(&passed, current, Some(&report));
            let basis = judgment_basis(&passed, current, &platform, &report);
            let reason = match basis {
                Some(basis) => Some(format!("{basis}; {VSCODE_LISTING_LIMITS}")),
                None => Some(VSCODE_LISTING_LIMITS.to_owned()),
            };
            let level = if state == CapabilityState::Supported {
                EvidenceLevel::EnvironmentTested
            } else {
                EvidenceLevel::ContractTested
            };
            judged_cap(state, level, reason)
        };
        caps.insert(capability_keys::VSCODE_LISTING.into(), vscode_listing);

        // 수단이 없거나 계약과 맞지 않는 기능은 버전과 관계없이 `unsupported`입니다 (SB-01·02·06).
        caps.insert(
            capability_keys::SEND_INPUT.into(),
            judged_cap(
                CapabilityState::Unsupported,
                EvidenceLevel::ContractTested,
                Some(SEND_INPUT_REASON.into()),
            ),
        );
        caps.insert(
            capability_keys::ANSWER_APPROVAL.into(),
            judged_cap(
                CapabilityState::Unsupported,
                EvidenceLevel::Documented,
                Some(ANSWER_APPROVAL_REASON.into()),
            ),
        );
        caps.insert(
            capability_keys::NATIVE_FORK.into(),
            judged_cap(
                CapabilityState::Unsupported,
                EvidenceLevel::EnvironmentTested,
                Some(NATIVE_FORK_REASON.into()),
            ),
        );
        Ok(caps)
    }

    async fn start_run(
        &self,
        task: &TaskSpec,
        context: &RunContext,
    ) -> Result<RunStarted, AdapterError> {
        let config = self.config()?;
        if let Some(result) = self.replay(context) {
            return result;
        }
        if context.host_id != config.host_id {
            return Err(configuration(
                "run host differs from the host where the CLI was discovered",
            ));
        }
        let launch = config.launcher.resolve(task, context)?;
        // Task MCP가 없는 Run에서도 먼저 공통 인자를 검사해 불필요한 파일 쓰기를 막습니다.
        // 주입 폴더는 버려질 때 지워지므로 시작 실패·경합에서도 Workspace에 남지 않습니다 (A1).
        let injection = context
            .task_mcp
            .as_ref()
            .map(|binding| Injection::prepare(binding, &launch.cwd))
            .transpose()?;
        let args = command_args(config, &launch, context, injection.as_ref())?;
        let handle = config
            .runtime
            .spawn(CommandSpec {
                program: config.executable.clone(),
                args,
                cwd: launch.cwd.clone(),
                env: vec![],
                stdin: StdinMode::Piped,
                limits: OUTPUT_LIMITS,
            })
            .await
            .map_err(start_failed)?;
        let wrote = async {
            handle.write_stdin(&prompt_line(&launch.prompt)).await?;
            handle.close_stdin().await
        }
        .await;
        if let Err(error) = wrote {
            let _ = handle.terminate(Duration::ZERO).await;
            return Err(start_failed(error));
        }

        let entry = RunEntry::new(
            context.run_id.clone(),
            context.idempotency_key.clone(),
            Some(config.cli_version.clone()),
            handle,
            injection,
            self.clock.clone(),
        );
        // 같은 키의 동시 요청이 경합하면 먼저 등록한 Run을 돌려주고 나중 프로세스는 끝냅니다.
        if let Some(result) = self.replay(context) {
            entry.cancel(Duration::ZERO);
            tokio::spawn(entry.supervise(Duration::ZERO));
            return result;
        }
        self.keys
            .lock()
            .unwrap()
            .insert(entry.idempotency_key.clone(), entry.run_id.clone());
        self.runs
            .lock()
            .unwrap()
            .insert(entry.run_id.clone(), entry.clone());
        let started = entry.started.clone();
        tokio::spawn(entry.supervise(config.cancel_grace));
        Ok(started)
    }

    fn events(
        &self,
        run_id: &str,
        after_sequence: u64,
    ) -> BoxStream<'static, Result<ProviderEvent, AdapterError>> {
        match self.run(run_id) {
            Ok(entry) => entry.subscribe(after_sequence),
            Err(error) => futures::stream::once(async move { Err(error) }).boxed(),
        }
    }

    async fn send_input(
        &self,
        _run_id: &str,
        _input_id: &str,
        _text: &str,
    ) -> Result<(), AdapterError> {
        Err(unsupported(capability_keys::SEND_INPUT, SEND_INPUT_REASON))
    }

    async fn answer_approval(
        &self,
        _run_id: &str,
        _request_id: &str,
        _decision: ApprovalAnswer,
    ) -> Result<(), AdapterError> {
        Err(unsupported(
            capability_keys::ANSWER_APPROVAL,
            ANSWER_APPROVAL_REASON,
        ))
    }

    async fn cancel_run(&self, run_id: &str) -> Result<bool, AdapterError> {
        let grace = self.config()?.cancel_grace;
        Ok(self.run(run_id)?.cancel(grace))
    }

    async fn inspect_run(&self, run_id: &str) -> Result<RunInspection, AdapterError> {
        Ok(self.run(run_id)?.inspect())
    }
}

/// RFC 3339 UTC 초 단위 시각.
fn timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let (days, rem) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Howard Hinnant의 civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_is_rfc3339_utc() {
        let t = timestamp();
        assert_eq!(t.len(), 20);
        assert!(t.ends_with('Z') && t.as_bytes()[10] == b'T');
    }
}
