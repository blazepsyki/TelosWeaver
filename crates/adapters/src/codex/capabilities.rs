//! Version/Host evidence for Capability reporting (Spec §7.1, C3-X1/X2/X5).
use super::CodexVscodeListing;
use std::{collections::HashMap, io::Read, path::Path};
use telos_schema::{
    Capability, CapabilityEvidence, CapabilityState, EvidenceLevel, PreflightCheck,
    PreflightReport, capability_keys as keys, judge,
};

const CLI: &str = "codex-cli 0.164.0-alpha.11.1";
const EXTENSION: &str = "26.1021.22027";
/// Phase 0 and PH1-CODEX environment evidence. See Spec §7.1, REQ-024 and H0 D11/D14.
pub fn builtin_evidence() -> Vec<CapabilityEvidence> {
    let mut evidence = Vec::new();
    for (host, platform) in [("windows-local", "win32-x64"), ("psyki-nas", "linux-x64")] {
        let mut record = |key: &str, test: &str, date: &str, doc: &str| {
            evidence.push(CapabilityEvidence {
                key: key.into(),
                provider: super::PROVIDER_ID.into(),
                host_id: host.into(),
                platform: platform.into(),
                cli_version: CLI.into(),
                extension_version: Some(EXTENSION.into()),
                test: test.into(),
                passed: true,
                checked_at: format!("{date}T00:00:00Z"),
                evidence_ref: format!("docs/phase-0/evidence/PH0-CODEX/{doc}.md"),
            });
        };
        let windows = platform == "win32-x64";
        for (key, test) in [
            (keys::MANAGED_RUN, "env_managed_smoke"),
            (keys::EVENT_STREAM, "env_managed_smoke"),
            (keys::CANCEL, "env_cancel"),
            (keys::NATIVE_RESUME, "env_resume_fork"),
            (keys::NATIVE_FORK, "env_resume_fork"),
        ] {
            if windows {
                record(key, test, "2026-10-24", "README");
            } else {
                record(key, test, "2026-10-25", "LINUX");
            }
        }
        if windows {
            record(
                keys::VSCODE_LISTING,
                "env_vscode_listing_fresh_resume_and_fork",
                "2026-10-25",
                "VSCODE_LISTING",
            );
            record(
                keys::SEND_INPUT,
                "env_steering_updates_the_same_turn",
                "2026-10-26",
                "CAPABILITY",
            );
            record(
                keys::ANSWER_APPROVAL,
                "env_approval_allow_and_deny_control_the_write",
                "2026-10-26",
                "CAPABILITY",
            );
        } else {
            record(
                keys::VSCODE_LISTING,
                "default DB listing",
                "2026-10-26",
                "CAPABILITY",
            );
        }
    }
    evidence.extend(phase1_evidence());
    evidence
}

/// PH1-CODEX 실환경 결과(통합 담당 실행, 2026-12-27). `docs/phase-1/evidence/PH1-CODEX/README.md` §4.1·§4.3.
/// `permissions` 승인 경로는 요청이 관찰되지 않아 넣지 않았습니다(SB-09).
fn phase1_evidence() -> Vec<CapabilityEvidence> {
    const CLI_PH1: &str = "codex-cli 0.180.0-alpha.5.1";
    const EXTENSION_PH1: &str = "26.1218.51550";
    let mut evidence = Vec::new();
    for (host, platform) in [("windows-local", "win32-x64"), ("psyki-nas", "linux-x64")] {
        for (key, test) in [
            (keys::MANAGED_RUN, "env_managed_smoke"),
            (keys::EVENT_STREAM, "env_managed_smoke"),
            (keys::CANCEL, "env_cancel"),
            (keys::NATIVE_RESUME, "env_resume_fork"),
            (keys::NATIVE_FORK, "env_resume_fork"),
            (
                keys::VSCODE_LISTING,
                "env_vscode_listing_fresh_resume_and_fork",
            ),
            (keys::SEND_INPUT, "env_steering_updates_the_same_turn"),
            (
                keys::ANSWER_APPROVAL,
                "env_approval_allow_and_deny_control_the_write",
            ),
        ] {
            evidence.push(CapabilityEvidence {
                key: key.into(),
                provider: super::PROVIDER_ID.into(),
                host_id: host.into(),
                platform: platform.into(),
                cli_version: CLI_PH1.into(),
                extension_version: Some(EXTENSION_PH1.into()),
                test: test.into(),
                passed: true,
                checked_at: "2026-12-27T00:00:00Z".into(),
                evidence_ref: "docs/phase-1/evidence/PH1-CODEX/README.md".into(),
            });
        }
    }
    evidence
}

#[derive(Debug, Clone)]
pub(super) struct ExtensionIdentity {
    pub id: String,
    pub version: String,
    pub platform: String,
}

pub(super) fn extension_identity(executable: &Path) -> Option<ExtensionIdentity> {
    let executable = executable.canonicalize().ok()?;
    for directory in executable.parent()?.ancestors() {
        let Ok(file) = std::fs::File::open(directory.join("package.json")) else {
            continue;
        };
        let mut bytes = vec![];
        file.take(1024 * 1024 + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() > 1024 * 1024 {
            continue;
        }
        let Ok(package) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        if package["publisher"] != "openai" || package["name"] != "chatgpt" {
            continue;
        }
        return Some(ExtensionIdentity {
            id: "openai.chatgpt".into(),
            version: package["version"].as_str()?.into(),
            platform: package
                .pointer("/__metadata/targetPlatform")?
                .as_str()?
                .into(),
        });
    }
    None
}

pub(super) fn report(
    evidence: &[CapabilityEvidence],
    preflight: &PreflightReport,
    platform: &str,
    listing: CodexVscodeListing,
    extension: Option<&ExtensionIdentity>,
) -> HashMap<String, Capability> {
    let mut capabilities = HashMap::new();
    let host = &preflight.host_id;
    let current = &preflight.cli_version;
    let identified = preflight
        .results
        .iter()
        .any(|result| result.check == PreflightCheck::VersionOutput && result.passed);
    for &key in keys::ALL {
        let passed: Vec<_> = evidence
            .iter()
            .filter(|e| {
                identified
                    && e.passed
                    && e.provider == super::PROVIDER_ID
                    && e.key == key
                    && e.host_id == *host
                    && e.platform == platform
                    && !e.cli_version.is_empty()
                    && (key != keys::VSCODE_LISTING
                        || extension.is_some_and(|ext| {
                            ext.id == "openai.chatgpt"
                                && ext.platform == platform
                                && Some(&ext.version) == e.extension_version.as_ref()
                        }))
            })
            .map(|e| e.cli_version.as_str())
            .collect();
        let hidden = key == keys::VSCODE_LISTING && listing == CodexVscodeListing::Hidden;
        let state = if hidden {
            CapabilityState::Unsupported
        } else {
            judge(&passed, current, Some(preflight))
        };
        let verified = state.permits_use();
        let reason = if hidden {
            "hidden creation has no verified native mechanism and is rejected".into()
        } else if !verified {
            format!(
                "no applicable environment evidence for {key} on {host}/{platform} / {current} (preflight passed: {})",
                preflight.passed()
            )
        } else {
            let limit = match key {
                keys::VSCODE_LISTING
                    if host == "windows-local"
                        && extension.is_some_and(|ext| ext.version == EXTENSION) =>
                {
                    "default DB listing; UI listing/opening user-confirmed on 2026-10-25; live refresh unverified"
                }
                keys::VSCODE_LISTING => {
                    "default DB listing; UI listing/opening and live refresh unverified"
                }
                keys::SEND_INPUT => "turn/steer updates the active Turn only",
                keys::ANSWER_APPROVAL => {
                    "command approval only; other approval types unverified; trusted policy required"
                }
                keys::NATIVE_RESUME => {
                    "owned session only; resume at a specific turn is not implemented"
                }
                keys::NATIVE_FORK => "owned session only; verify the requested fork point",
                _ => "managed App Server Run, one Turn per process",
            };
            if passed.contains(&current.as_str()) {
                format!("{host}/{platform} / {current}: {limit}")
            } else {
                format!(
                    "{host}/{platform} tested {passed:?}; same major.minor preflight passed for {current}; {limit}"
                )
            }
        };
        capabilities.insert(
            key.into(),
            Capability {
                state,
                provider_version: current.clone(),
                host_id: host.clone(),
                checked_at: preflight.checked_at.clone(),
                evidence_level: if verified {
                    EvidenceLevel::EnvironmentTested
                } else {
                    EvidenceLevel::MockTested
                },
                reason: Some(reason),
            },
        );
    }
    capabilities
}
