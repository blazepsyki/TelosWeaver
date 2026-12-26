//! Spec §7.1, AGENT-03, H0 D14: no Thread, model call or config mutation.
use super::{CodexConfig, PROVIDER_ID, timestamp};
use crate::runtime::{
    CommandSpec, OutputEvent, OutputLimits, OutputStream, StdinMode, TerminationCause,
};
use futures::StreamExt;
use std::time::Duration;
use telos_schema::{PreflightCheck, PreflightReport, PreflightResult};

async fn capture(config: &CodexConfig, args: &[&str]) -> Option<Vec<String>> {
    let handle = config
        .runtime
        .spawn(CommandSpec {
            program: config.executable.clone(),
            args: args.iter().map(Into::into).collect(),
            cwd: std::env::temp_dir(),
            env: vec![],
            stdin: StdinMode::Null,
            limits: OutputLimits {
                max_line_bytes: 65536,
                max_buffered_bytes: 1024 * 1024,
            },
        })
        .await
        .ok()?;
    let result = tokio::time::timeout(config.request_timeout, async {
        let mut output = handle.take_output().ok()?;
        let mut lines = Vec::new();
        let mut remaining = 1024_usize * 1024;
        let mut closed = 0;
        while closed < 2 {
            match output.next().await? {
                OutputEvent::Line { stream, data, .. } => {
                    remaining = remaining.checked_sub(data.len() + 1)?;
                    if stream == OutputStream::Stdout {
                        lines.push(String::from_utf8(data).ok()?.trim_end().to_owned());
                    }
                }
                OutputEvent::Closed { .. } => closed += 1,
                _ => return None,
            }
        }
        let status = handle.wait().await.ok()?;
        (status.code == Some(0) && status.cause == TerminationCause::Exited).then_some(lines)
    })
    .await
    .ok()
    .flatten();
    handle.terminate(Duration::ZERO).await.ok()?;
    result
}

fn valid_version(line: &str) -> bool {
    let Some(version) = line.strip_prefix("codex-cli ") else {
        return false;
    };
    let plain = version.split(['-', '+']).next().unwrap_or_default();
    let mut parts = plain.split('.');
    (0..3).all(|_| parts.next().is_some_and(|part| part.parse::<u64>().is_ok()))
        && parts.next().is_none()
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

pub(super) async fn run(config: &CodexConfig) -> PreflightReport {
    let version = capture(config, &["--version"])
        .await
        .filter(|lines| lines.len() == 1 && valid_version(&lines[0]))
        .map(|mut lines| lines.remove(0));
    let help = capture(config, &["app-server", "--help"]).await;
    let defined = help.is_some_and(|lines| {
        lines.iter().any(|line| {
            line.split_whitespace()
                .take_while(|word| word.starts_with('-'))
                .any(|word| word.trim_end_matches(',') == "--stdio")
        })
    });
    let accepted = capture(config, &["app-server", "--stdio", "--help"])
        .await
        .is_some_and(|lines| lines.iter().any(|line| line.contains("app-server")));
    let check = |check, passed: bool, failure: &str| PreflightResult {
        check,
        passed,
        detail: (!passed).then(|| failure.to_owned()),
    };
    PreflightReport {
        provider: PROVIDER_ID.into(),
        host_id: config.host_id.clone(),
        checked_at: timestamp(),
        results: vec![
            check(
                PreflightCheck::VersionOutput,
                version.is_some(),
                "unexpected or unavailable codex-cli version",
            ),
            check(
                PreflightCheck::HelpContains {
                    flag: "--stdio".into(),
                },
                defined,
                "app-server help lacks --stdio",
            ),
            check(
                PreflightCheck::OptionAccepted {
                    option: "app-server --stdio".into(),
                },
                accepted,
                "app-server --stdio probe failed",
            ),
        ],
        // Never substitute a stale discovery version when the executable no longer identifies itself.
        cli_version: version.unwrap_or_else(|| "unverified".into()),
    }
}
