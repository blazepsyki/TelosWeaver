//! Capability 판정 근거와 사전 점검 (Spec §7.1, §7.5, H0 D11·D14, PH1-AGY P2·P3·A2·A5).
//!
//! - 수단이 있는 기능의 `supported`/`unverified`는 [`telos_schema::judge`]로 정합니다. 입력은 같은 플랫폼에서
//!   통과한 실환경 증거([`builtin_evidence`])의 버전, 지금 `--version`이 보고한 버전, 그 기능에 필요한 점검만
//!   모은 [`PreflightReport`]입니다.
//! - 사전 점검은 모델을 호출하지 않습니다.
//!   1. `agy --version`: 출력 형식(`<major>.<minor>.<patch>...`) 확인.
//!   2. `agy --help`: Adapter가 쓰는 공개 옵션 정의 줄 확인(`--app_data_dir`는 비공개 옵션이라 실행 점검으로 확인).
//!   3. `agy <사용 옵션 전부> --version`: Go `flag` 파서가 모든 옵션 이름(비공개 `--app_data_dir=antigravity` 포함)을
//!      수용하는지 확인. 모르는 옵션은 `flags provided but not defined: -<name>`으로 즉시 거부됩니다.
//!   4. `agy <사용 옵션> --conversation <0 UUID>` (`stdin` 없음): 값 검증(`--input-format stream-json`,
//!      `--output-format stream-json`, `--mode plan`, `--settings '{"permissions":{"allow":[...]}}'`) 확인.
//!      없는 대화 ID를 가리키므로 모델 호출·대화 생성 없이 `num_turns: 0`·사용량 0으로 끝납니다.

use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};

use futures::StreamExt;
use telos_schema::{
    CapabilityEvidence, PreflightCheck, PreflightReport, PreflightResult, capability_keys as keys,
};

use super::{AgyDataDirMode, EXTENSION_APP_DATA_DIR, PROVIDER_ID};
use crate::runtime::{
    CommandSpec, OutputEvent, OutputLimits, OutputStream, ProcessRuntime, StdinMode,
};

const EVIDENCE_PHASE0: &str = "docs/phase-0/evidence/PH0-AGY/README.md";
const EVIDENCE_PHASE0_LISTING: &str = "docs/phase-0/evidence/PH0-AGY/VSCODE_LISTING.md";
const EVIDENCE_PHASE0_LINUX: &str = "docs/phase-0/evidence/PH0-AGY/LINUX.md";
const EVIDENCE_H0_A1: &str = "docs/phase-1/H0_DECISIONS.md A1";
const EVIDENCE_PH1: &str = "docs/phase-1/evidence/PH1-AGY/README.md";

const WINDOWS: (&str, &str) = ("windows-local", "win32-x64");
const LINUX: (&str, &str) = ("psyki-nas", "linux-x64");

/// (Host·플랫폼, CLI 버전, 확장 버전, 확인 날짜, 근거, [(키, 시험 이름)]). 실행해 통과한 시험만 적습니다.
type EvidenceGroup = (
    (&'static str, &'static str),
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const BASIC: &[(&str, &str)] = &[
    (
        keys::MANAGED_RUN,
        "env_completed_run_and_data_dir_comparison",
    ),
    (
        keys::EVENT_STREAM,
        "env_completed_run_and_data_dir_comparison",
    ),
    (keys::CANCEL, "env_cancel_terminates_process_tree"),
    (keys::NATIVE_RESUME, "env_resume_and_fork_rejection"),
];
const LISTING: &[(&str, &str)] = &[(
    keys::VSCODE_LISTING,
    "env_vscode_listing_summaries_and_workspace_filter",
)];

const EVIDENCE: &[EvidenceGroup] = &[
    (
        WINDOWS,
        "1.4.7",
        Some("1.9.0"),
        "2026-10-24",
        EVIDENCE_PHASE0,
        BASIC,
    ),
    (
        WINDOWS,
        "1.4.7",
        Some("1.9.0"),
        "2026-10-25",
        EVIDENCE_PHASE0_LISTING,
        LISTING,
    ),
    // Linux Remote SSH의 `vscode_listing`은 확장 디렉터리 토큰 제한으로 미검증입니다 (SB-17).
    (
        LINUX,
        "1.4.7",
        Some("1.9.0"),
        "2026-10-25",
        EVIDENCE_PHASE0_LINUX,
        BASIC,
    ),
    (WINDOWS, "1.5.3", None, "2026-11-07", EVIDENCE_H0_A1, BASIC),
    (
        WINDOWS,
        "1.5.3",
        None,
        "2026-11-07",
        EVIDENCE_H0_A1,
        LISTING,
    ),
    // PH1-AGY 실환경(통합 담당 실행, Windows 13/13·Linux 13/13). README §4.4
    (WINDOWS, "1.6.4", None, "2026-12-27", EVIDENCE_PH1, BASIC),
    (WINDOWS, "1.6.4", None, "2026-12-27", EVIDENCE_PH1, LISTING),
    (LINUX, "1.6.4", None, "2026-12-27", EVIDENCE_PH1, BASIC),
];

/// 이 Adapter와 함께 기록한 실환경 시험 통과 증거입니다 (Spec §7.1 `CapabilityEvidence`, P2·A2).
/// Core가 `provider_capabilities`에 쌓은 증거는 `AgyAdapter::with_evidence`로 더합니다.
pub fn builtin_evidence() -> Vec<CapabilityEvidence> {
    EVIDENCE
        .iter()
        .flat_map(
            |((host, platform), version, ext_version, date, reference, tests)| {
                tests.iter().map(move |(key, test)| CapabilityEvidence {
                    key: (*key).into(),
                    provider: PROVIDER_ID.into(),
                    host_id: (*host).into(),
                    platform: (*platform).into(),
                    cli_version: (*version).into(),
                    extension_version: ext_version.map(str::to_owned),
                    test: (*test).into(),
                    passed: true,
                    checked_at: format!("{date}T00:00:00Z"),
                    evidence_ref: (*reference).into(),
                })
            },
        )
        .collect()
}

/// Adapter가 실행되는 Host의 VS Code `targetPlatform` 표기입니다. CLI는 Adapter와 같은 Host에서 실행합니다 (§3.3).
pub fn host_platform() -> String {
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

/// `1.6.4` → `1.6.4`. 기대 형식(`<major>.<minor>.<patch>...`, 단일 토큰)이 아니면 `None`입니다.
pub(crate) fn parse_version(output: &str) -> Option<&str> {
    let trimmed = output.trim();
    if trimmed.is_empty() || trimmed.split_whitespace().count() != 1 {
        return None;
    }
    let mut parts = trimmed.split('.');
    let numeric = |part: Option<&str>| {
        part.is_some_and(|p| p.chars().next().is_some_and(|c| c.is_ascii_digit()))
    };
    (numeric(parts.next()) && numeric(parts.next()) && numeric(parts.next())).then_some(trimmed)
}

/// 점검 하나가 어떤 기능에 필요한지입니다. 관계없는 옵션이 없어졌다고 다른 기능을 `unverified`로 내리지 않습니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// 모든 Managed Run
    Base,
    /// `native_resume`
    Resume,
    /// `--app_data_dir=antigravity` (`vscode_listing`, 그리고 `--app_data_dir`를 쓰는 데이터 디렉터리 모드 전체)
    DataDir,
}

impl Need {
    fn applies_to(self, key: &str, uses_data_dir_arg: bool) -> bool {
        match self {
            Self::Base => true,
            Self::Resume => key == keys::NATIVE_RESUME,
            Self::DataDir => key == keys::VSCODE_LISTING || uses_data_dir_arg,
        }
    }
}

/// 없는 대화 ID입니다. 옵션 해석이 끝난 뒤 CLI가 Turn·파일 생성 없이 끝나게 합니다.
const NO_CONVERSATION: &str = "00000000-0000-4000-8000-000000000000";

/// 세션 한정 Task MCP 권한 규칙을 검증하기 위한 예시 `--settings` 값입니다 (H0 D5, A1).
const PROBE_SETTINGS: &str = r#"{"permissions":{"allow":["mcp(telos-task_telosweaver/*)"]}}"#;

/// `--help`에 정의가 있어야 하는 공개 옵션입니다. `--app_data_dir`는 비공개 옵션이라 도움말에 나오지 않으며
/// 아래 실행 점검(`OptionAccepted`)으로만 확인합니다.
const HELP_FLAGS: &[(&str, Need)] = &[
    ("--input-format", Need::Base),
    ("--output-format", Need::Base),
    ("--mode", Need::Base),
    ("--effort", Need::Base),
    ("--model", Need::Base),
    ("--add-dir", Need::Base),
    ("--disable-slash-commands", Need::Base),
    ("--settings", Need::Base),
    ("--conversation", Need::Resume),
];

/// 이름·값 수용 점검에 쓰는 옵션 목록입니다 (`command_args`가 실제로 쓰는 옵션 전부).
struct ProbeOption {
    /// CLI에 넘길 플래그 이름(예: `--input-format`, `--app_data_dir`)
    flag: &'static str,
    /// 보고서에 적을 표기(예: `--input-format stream-json`, `--app_data_dir=antigravity`)
    label: String,
    /// 명령줄 인자 조각
    args: Vec<OsString>,
    need: Need,
    /// 값 검증(빈 stdin 실행)에도 포함할지 여부
    check_value: bool,
}

fn probe_options(data_dir_mode: &AgyDataDirMode) -> Vec<ProbeOption> {
    let temp = std::env::temp_dir().into_os_string();
    let data_dir_arg = match data_dir_mode {
        AgyDataDirMode::Custom(_) => data_dir_mode
            .cli_arg()
            .unwrap_or_else(|| format!("--app_data_dir={EXTENSION_APP_DATA_DIR}").into()),
        AgyDataDirMode::ExtensionShared | AgyDataDirMode::DefaultCli => {
            format!("--app_data_dir={EXTENSION_APP_DATA_DIR}").into()
        }
    };
    let data_dir_label = data_dir_arg.to_string_lossy().into_owned();
    vec![
        ProbeOption {
            flag: "--app_data_dir",
            label: data_dir_label,
            args: vec![data_dir_arg],
            need: Need::DataDir,
            // 값 검증 실행에서는 설정된 `data_dir_mode`에 따라 별도로 붙입니다.
            check_value: false,
        },
        ProbeOption {
            flag: "--input-format",
            label: "--input-format stream-json".into(),
            args: vec!["--input-format".into(), "stream-json".into()],
            need: Need::Base,
            check_value: true,
        },
        ProbeOption {
            flag: "--output-format",
            label: "--output-format stream-json".into(),
            args: vec!["--output-format".into(), "stream-json".into()],
            need: Need::Base,
            check_value: true,
        },
        ProbeOption {
            flag: "--mode",
            label: "--mode plan".into(),
            args: vec!["--mode".into(), "plan".into()],
            need: Need::Base,
            check_value: true,
        },
        ProbeOption {
            flag: "--effort",
            label: "--effort low".into(),
            args: vec!["--effort".into(), "low".into()],
            need: Need::Base,
            check_value: true,
        },
        ProbeOption {
            flag: "--model",
            label: "--model".into(),
            args: vec!["--model".into(), "probe-model".into()],
            need: Need::Base,
            // 모델 이름은 계정에 따라 달라지므로 플래그 수용만 확인합니다.
            check_value: false,
        },
        ProbeOption {
            flag: "--disable-slash-commands",
            label: "--disable-slash-commands".into(),
            args: vec!["--disable-slash-commands".into()],
            need: Need::Base,
            check_value: true,
        },
        ProbeOption {
            flag: "--add-dir",
            label: "--add-dir".into(),
            args: vec!["--add-dir".into(), temp],
            need: Need::Base,
            check_value: true,
        },
        ProbeOption {
            flag: "--settings",
            label: "--settings".into(),
            args: vec!["--settings".into(), PROBE_SETTINGS.into()],
            need: Need::Base,
            check_value: true,
        },
        ProbeOption {
            flag: "--conversation",
            label: "--conversation".into(),
            args: vec!["--conversation".into(), NO_CONVERSATION.into()],
            need: Need::Resume,
            check_value: true,
        },
    ]
}

const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const CHECK_LIMITS: OutputLimits = OutputLimits {
    max_line_bytes: 256 * 1024,
    max_buffered_bytes: 1024 * 1024,
};

/// 사전 점검 결과와 각 점검이 필요한 기능입니다.
#[derive(Debug, Clone)]
pub(crate) struct Preflight {
    /// `--version`이 지금 보고한 버전(예: `1.6.4`). 읽지 못하면 `None`이며 어떤 증거와도 맞지 않습니다.
    pub version: Option<String>,
    provider_version: String,
    host_id: String,
    checked_at: String,
    uses_data_dir_arg: bool,
    results: Vec<(Need, PreflightResult)>,
}

impl Preflight {
    /// 전체 점검 결과입니다.
    pub fn report(&self) -> PreflightReport {
        self.build(|_| true)
    }

    /// `key` 기능에 필요한 점검만 모은 결과입니다. [`telos_schema::judge`]에 넘깁니다.
    pub fn report_for(&self, key: &str) -> PreflightReport {
        self.build(|need| need.applies_to(key, self.uses_data_dir_arg))
    }

    fn build(&self, include: impl Fn(Need) -> bool) -> PreflightReport {
        PreflightReport {
            provider: PROVIDER_ID.into(),
            host_id: self.host_id.clone(),
            cli_version: self.provider_version.clone(),
            results: self
                .results
                .iter()
                .filter(|(need, _)| include(*need))
                .map(|(_, result)| result.clone())
                .collect(),
            checked_at: self.checked_at.clone(),
        }
    }
}

pub(crate) struct PreflightRequest<'a> {
    pub runtime: &'a dyn ProcessRuntime,
    pub executable: &'a Path,
    /// 탐지 때의 버전 문자열. `--version`을 읽지 못했을 때 보고서에 적습니다.
    pub discovered_version: &'a str,
    pub host_id: &'a str,
    pub data_dir_mode: &'a AgyDataDirMode,
    pub checked_at: String,
}

pub(crate) async fn run(request: PreflightRequest<'_>) -> Preflight {
    let mut results = Vec::new();
    let run_capture = |args: Vec<OsString>| capture(&request, args);

    // 1. --version 출력 형식 점검
    let version_output = run_capture(vec!["--version".into()]).await;
    let observed = version_output
        .as_ref()
        .ok()
        .and_then(|out| out.first_stdout_line())
        .map(str::to_owned);
    let version = observed
        .as_deref()
        .and_then(parse_version)
        .map(str::to_owned);
    results.push((
        Need::Base,
        PreflightResult {
            check: PreflightCheck::VersionOutput,
            passed: version.is_some(),
            detail: match (&version, &version_output) {
                (Some(_), _) => None,
                (None, Ok(_)) => Some(format!(
                    "unexpected --version output: {}",
                    shorten(observed.as_deref().unwrap_or("<empty>"))
                )),
                (None, Err(error)) => Some(error.clone()),
            },
        },
    ));

    // 2. --help 필수 공개 옵션 정의 점검 (`agy --help`는 stderr로 출력됩니다)
    let help = run_capture(vec!["--help".into()]).await;
    let defined = help.as_ref().map(|out| help_flags(&out.all_lines()));
    for (flag, need) in HELP_FLAGS {
        let (passed, detail) = match &defined {
            Ok(flags) if flags.iter().any(|f| f == flag) => (true, None),
            Ok(_) => (false, Some("not defined in --help".to_owned())),
            Err(error) => (false, Some((*error).clone())),
        };
        results.push((
            *need,
            PreflightResult {
                check: PreflightCheck::HelpContains {
                    flag: (*flag).into(),
                },
                passed,
                detail,
            },
        ));
    }

    // 3. 플래그 이름 수용 점검 (`<옵션들> --version`): Go flag 파서는 `--version` 실행 전에
    //    정의되지 않은 플래그를 즉시 거부합니다. 한 번에 하나만 보고되므로 거부된 옵션을 빼고 반복합니다.
    let options = probe_options(request.data_dir_mode);
    let mut active: Vec<usize> = (0..options.len()).collect();
    let mut failed: Vec<(usize, String)> = Vec::new();

    while !active.is_empty() {
        let mut args: Vec<OsString> = active
            .iter()
            .flat_map(|&i| options[i].args.iter().cloned())
            .collect();
        args.push("--version".into());
        let rejected: Vec<(usize, String)> = match run_capture(args).await {
            Err(error) => active.iter().map(|&i| (i, error.clone())).collect(),
            Ok(out) => {
                if out.exit_code == Some(0)
                    && out.first_stdout_line().and_then(parse_version).is_some()
                {
                    break;
                }
                match out.option_error_line() {
                    Some(line) => {
                        let named: Vec<usize> = active
                            .iter()
                            .copied()
                            .filter(|&i| names_option(line, options[i].flag))
                            .collect();
                        let targets = if named.is_empty() {
                            active.clone()
                        } else {
                            named
                        };
                        targets.into_iter().map(|i| (i, shorten(line))).collect()
                    }
                    None => {
                        let detail = out
                            .first_diagnostic_line()
                            .map(shorten)
                            .unwrap_or_else(|| format!("exited with code {:?}", out.exit_code));
                        active.iter().map(|&i| (i, detail.clone())).collect()
                    }
                }
            }
        };
        for (index, detail) in rejected {
            if !active.contains(&index) {
                continue;
            }
            active.retain(|&i| i != index);
            failed.push((index, detail));
        }
    }

    // 4. 값 검증 (빈 stdin + 없는 대화 ID `--conversation <0 UUID>`):
    //    `--input-format stream-json`, `--output-format stream-json`, `--mode plan`, `--settings` 값이
    //    실제로 수용되는지 모델 호출 없이 확인합니다. `--conversation`이 살아 있을 때만 실행합니다.
    let mut value_active: Vec<usize> = active
        .iter()
        .copied()
        .filter(|&i| options[i].check_value)
        .collect();
    let has_conversation = value_active
        .iter()
        .any(|&i| options[i].flag == "--conversation");
    let has_stream_formats = value_active
        .iter()
        .any(|&i| options[i].flag == "--input-format")
        && value_active
            .iter()
            .any(|&i| options[i].flag == "--output-format");
    if has_conversation && has_stream_formats {
        while !value_active.is_empty() {
            let mut args: Vec<OsString> = Vec::new();
            if let Some(dir_arg) = request.data_dir_mode.cli_arg()
                && active.iter().any(|&i| options[i].flag == "--app_data_dir")
            {
                args.push(dir_arg);
            }
            for &i in &value_active {
                args.extend(options[i].args.iter().cloned());
            }
            let rejected: Vec<(usize, String)> = match run_capture(args).await {
                Err(error) => value_active.iter().map(|&i| (i, error.clone())).collect(),
                Ok(out) => match out.value_rejection_line() {
                    None => break,
                    Some(line) => {
                        let named: Vec<usize> = value_active
                            .iter()
                            .copied()
                            .filter(|&i| names_option(line, options[i].flag))
                            .collect();
                        let targets = if named.is_empty() {
                            value_active.clone()
                        } else {
                            named
                        };
                        targets.into_iter().map(|i| (i, shorten(line))).collect()
                    }
                },
            };
            let mut removed_any = false;
            for (index, detail) in rejected {
                if !value_active.contains(&index) {
                    continue;
                }
                value_active.retain(|&i| i != index);
                failed.push((index, detail));
                removed_any = true;
            }
            if !removed_any {
                break;
            }
            // `--conversation`이나 `--input-format`/`--output-format`이 빠지면 빈 stdin 안전 실행을 멈춥니다.
            let still_safe = value_active
                .iter()
                .any(|&i| options[i].flag == "--conversation")
                && value_active
                    .iter()
                    .any(|&i| options[i].flag == "--input-format")
                && value_active
                    .iter()
                    .any(|&i| options[i].flag == "--output-format");
            if !still_safe {
                break;
            }
        }
    }

    for (index, option) in options.iter().enumerate() {
        let detail = failed
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, d)| d.clone());
        results.push((
            option.need,
            PreflightResult {
                check: PreflightCheck::OptionAccepted {
                    option: option.label.clone(),
                },
                passed: detail.is_none(),
                detail,
            },
        ));
    }

    Preflight {
        provider_version: observed
            .filter(|_| version.is_some())
            .unwrap_or_else(|| request.discovered_version.to_owned()),
        version,
        host_id: request.host_id.to_owned(),
        checked_at: request.checked_at,
        uses_data_dir_arg: request.data_dir_mode.cli_arg().is_some(),
        results,
    }
}

struct Captured {
    stdout: Vec<String>,
    stderr: Vec<String>,
    exit_code: Option<i32>,
}

impl Captured {
    fn first_stdout_line(&self) -> Option<&str> {
        self.stdout
            .iter()
            .map(|line| line.trim())
            .find(|line| !line.is_empty())
    }

    fn all_lines(&self) -> Vec<String> {
        self.stderr.iter().chain(&self.stdout).cloned().collect()
    }

    fn first_diagnostic_line(&self) -> Option<&str> {
        self.stderr
            .iter()
            .chain(&self.stdout)
            .map(|line| line.trim())
            .find(|line| !line.is_empty())
    }

    /// `--version` 플래그 점검에서 CLI가 알 수 없는 옵션·인자 누락을 거부한 줄입니다.
    fn option_error_line(&self) -> Option<&str> {
        self.stderr
            .iter()
            .chain(&self.stdout)
            .map(|line| line.trim())
            .find(|line| is_option_error_line(line))
    }

    /// 빈 stdin 값 검증 실행에서 CLI가 옵션 값(`--input-format`, `--output-format`, `--settings`,
    /// `--mode`, `--effort`)을 거부한 줄입니다.
    /// `conversation "..." not found`나 인증 오류·로그 접근 오류는 옵션 거부가 아닙니다.
    fn value_rejection_line(&self) -> Option<&str> {
        self.stderr
            .iter()
            .chain(&self.stdout)
            .map(|line| line.trim())
            .find(|line| is_value_rejection_line(line))
    }
}

fn is_option_error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("flags provided but not defined")
        || lower.contains("flag provided but not defined")
        || lower.contains("flag needs an argument")
        || lower.contains("unknown option")
        || lower.contains("unknown flag")
        || lower.starts_with("error:")
}

fn is_value_rejection_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower.contains("not found") && lower.contains("conversation") {
        return false;
    }
    lower.contains("flags provided but not defined")
        || lower.contains("flag provided but not defined")
        || lower.contains("flag needs an argument")
        || lower.contains("unknown --input-format")
        || lower.contains("unknown --output-format")
        || lower.contains("--input-format") && lower.contains("requires --output-format")
        || lower.contains("--settings:")
        || lower.contains("unrecognized --mode")
        || lower.contains("invalid --mode")
        || lower.contains("invalid --effort")
}

/// 짧게 끝나는 명령을 실행해 출력을 모읍니다. stdin은 주지 않으며 시간 제한을 넘기면 끝냅니다.
async fn capture(request: &PreflightRequest<'_>, args: Vec<OsString>) -> Result<Captured, String> {
    let handle = request
        .runtime
        .spawn(CommandSpec {
            program: request.executable.to_path_buf(),
            args,
            cwd: std::env::temp_dir(),
            env: vec![],
            stdin: StdinMode::Null,
            limits: CHECK_LIMITS,
        })
        .await
        .map_err(|error| format!("could not run the CLI: {error}"))?;
    let mut output = handle
        .take_output()
        .map_err(|error| format!("could not read CLI output: {error}"))?;
    let mut captured = Captured {
        stdout: Vec::new(),
        stderr: Vec::new(),
        exit_code: None,
    };
    let deadline = Instant::now() + CHECK_TIMEOUT;
    let mut open = 2;
    while open > 0 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let Ok(event) = tokio::time::timeout(remaining, output.next()).await else {
            let _ = handle.terminate(Duration::ZERO).await;
            return Err(format!(
                "the CLI did not finish within {}s",
                CHECK_TIMEOUT.as_secs()
            ));
        };
        match event {
            None => break,
            Some(OutputEvent::Line { stream, data, .. }) => {
                let line = String::from_utf8_lossy(&data).trim_end().to_owned();
                match stream {
                    OutputStream::Stdout => captured.stdout.push(line),
                    OutputStream::Stderr => captured.stderr.push(line),
                }
            }
            Some(OutputEvent::LineTooLong { .. }) => {}
            Some(OutputEvent::Closed { .. } | OutputEvent::ReadError { .. }) => open -= 1,
        }
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if let Ok(Ok(status)) = tokio::time::timeout(remaining, handle.wait()).await {
        captured.exit_code = status.code;
    }
    let _ = handle.terminate(Duration::ZERO).await;
    Ok(captured)
}

/// `--help`에서 옵션 정의 줄(두 칸 들여쓰기 뒤 `-`)의 옵션 이름을 모읍니다. 설명 속에 언급된 옵션은 세지 않습니다.
fn help_flags(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .filter(|line| line.starts_with("  -"))
        .flat_map(|line| {
            line.split_whitespace()
                .map(|token| token.trim_end_matches(','))
                .take_while(|token| token.starts_with('-'))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// 오류·경고 줄이 `flag`(예: `--conversation` 또는 Go 형식 `-conversation`)를 가리키는지 봅니다.
fn names_option(line: &str, flag: &str) -> bool {
    let bare = flag.trim_start_matches('-');
    let single = format!("-{bare}");
    let double = format!("--{bare}");
    line.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\'' | '"' | ',' | ':' | '=' | '(' | ')' | '<' | '[' | ']'
            )
    })
    .any(|token| token == double || token == single)
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(200) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_output_must_match_the_expected_format() {
        assert_eq!(parse_version("1.6.4\n"), Some("1.6.4"));
        assert_eq!(parse_version("1.5.3-rc.1"), Some("1.5.3-rc.1"));
        assert_eq!(parse_version("agy 1.6.4"), None);
        assert_eq!(parse_version("1.6"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn help_flags_come_from_definition_lines_only() {
        let lines: Vec<String> = [
            "Usage of agy.exe:",
            "  --conversation                  Resume a previous conversation by ID",
            "  --input-format                  Input format (requires --output-format stream-json)",
            "  -r                              Short alias for --conversation",
        ]
        .map(String::from)
        .to_vec();
        let flags = help_flags(&lines);
        assert_eq!(flags, ["--conversation", "--input-format", "-r"]);
    }

    #[test]
    fn option_errors_name_the_rejected_option() {
        assert!(names_option(
            "flags provided but not defined: -app_data_dir",
            "--app_data_dir"
        ));
        assert!(!names_option(
            "flags provided but not defined: -app_data_dir",
            "--mode"
        ));
        assert!(names_option(
            "Error: --settings: unknown setting \"mcpServers\"",
            "--settings"
        ));
        assert!(names_option(
            "Error: unknown --input-format \"stream-json\" (want text)",
            "--input-format"
        ));
        assert!(names_option(
            "warning: unrecognized --mode value \"plan\" (valid: accept-edits, auto)",
            "--mode"
        ));
        assert!(names_option(
            "Error: --input-format stream-json requires --output-format stream-json",
            "--output-format"
        ));
    }

    #[test]
    fn builtin_evidence_is_recorded_per_platform_and_version() {
        let evidence = builtin_evidence();
        assert!(
            evidence
                .iter()
                .all(|e| e.passed && e.provider == PROVIDER_ID)
        );
        let has = |key: &str, platform: &str, version: &str| {
            evidence
                .iter()
                .any(|e| e.key == key && e.platform == platform && e.cli_version == version)
        };
        assert!(has(keys::MANAGED_RUN, "win32-x64", "1.4.7"));
        assert!(has(keys::NATIVE_RESUME, "win32-x64", "1.4.7"));
        assert!(has(keys::VSCODE_LISTING, "win32-x64", "1.4.7"));
        assert!(has(keys::MANAGED_RUN, "win32-x64", "1.5.3"));
        assert!(has(keys::NATIVE_RESUME, "win32-x64", "1.5.3"));
        assert!(has(keys::VSCODE_LISTING, "win32-x64", "1.5.3"));
        assert!(has(keys::MANAGED_RUN, "linux-x64", "1.4.7"));
        assert!(has(keys::NATIVE_RESUME, "linux-x64", "1.4.7"));
        // Linux Antigravity의 `vscode_listing`은 SB-17 미검증입니다.
        assert!(!has(keys::VSCODE_LISTING, "linux-x64", "1.4.7"));
        // 미지원 기능은 증거에 넣지 않습니다.
        assert!(!has(keys::NATIVE_FORK, "win32-x64", "1.4.7"));
        assert!(!has(keys::ANSWER_APPROVAL, "win32-x64", "1.4.7"));
    }
}
