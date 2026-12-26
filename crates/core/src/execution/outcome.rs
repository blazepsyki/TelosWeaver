//! Provider 이벤트 열에서 Run의 최종 상태를 정합니다 (§7.3, REQ-006). Phase 0 Supervisor와 Phase 1 HOST가 같이 씁니다.
use telos_schema::{
    ErrorPayload, FailureKind, ProcessTermination, ProviderEvent, ProviderEventPayload, RunStatus,
    RunTermination, TurnStatus, check_run_events,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    pub status: RunStatus,
    pub failure: Option<FailureKind>,
    pub message: Option<String>,
}

fn payload(event: &ProviderEvent) -> Option<ProviderEventPayload> {
    ProviderEventPayload::parse(event.kind, &event.payload).ok()
}

/// 종료 이벤트까지 받은 이벤트 열의 결과입니다. 종료가 없거나 규칙에 어긋나면 `Interrupted`입니다.
/// 실제 정리가 확인되지 않은 종료(자식 회수 미확인, 외부·불명 종료)는 취소여도 `Interrupted`로 둡니다 (§7.3).
pub fn run_outcome(events: &[ProviderEvent]) -> RunOutcome {
    let outcome = |status, failure, message: Option<&str>| RunOutcome {
        status,
        failure,
        message: message.map(str::to_owned),
    };
    match check_run_events(events) {
        Ok(RunTermination::TerminalError) => match events.last().and_then(payload) {
            Some(ProviderEventPayload::Error(ErrorPayload {
                kind: FailureKind::Unknown,
                message,
                ..
            })) => outcome(
                RunStatus::Interrupted,
                Some(FailureKind::Unknown),
                Some(&message),
            ),
            Some(ProviderEventPayload::Error(ErrorPayload { kind, message, .. })) => {
                outcome(RunStatus::Failed, Some(kind), Some(&message))
            }
            _ => outcome(RunStatus::Failed, Some(FailureKind::Unknown), None),
        },
        Ok(_) => {
            let turn = events.iter().rev().find_map(|e| match payload(e)? {
                ProviderEventPayload::TurnFinished(p) => Some(p),
                _ => None,
            });
            let process = events.last().and_then(|e| match payload(e)? {
                ProviderEventPayload::ProcessExited(p) => Some(p),
                _ => None,
            });
            let uncertain = process.as_ref().is_some_and(|p| {
                p.children_reaped != Some(true)
                    || p.termination == ProcessTermination::Unknown
                    || p.termination == ProcessTermination::External
            });
            let nonzero = process.as_ref().is_some_and(|p| p.exit_code != Some(0));
            let reason = turn.as_ref().and_then(|t| t.reason.as_deref());
            match turn.as_ref().map(|t| t.status) {
                _ if uncertain => outcome(
                    RunStatus::Interrupted,
                    None,
                    Some("process teardown was not confirmed"),
                ),
                Some(TurnStatus::Cancelled) => outcome(RunStatus::Cancelled, None, reason),
                Some(TurnStatus::Interrupted | TurnStatus::Unknown) => {
                    outcome(RunStatus::Interrupted, None, reason)
                }
                Some(TurnStatus::Failed) => {
                    outcome(RunStatus::Failed, Some(FailureKind::Provider), reason)
                }
                _ if nonzero => outcome(
                    RunStatus::Failed,
                    Some(FailureKind::Provider),
                    Some("provider process exited with a failure code"),
                ),
                _ => outcome(RunStatus::Succeeded, None, None),
            }
        }
        Err(_) => outcome(
            RunStatus::Interrupted,
            None,
            Some("provider stream ended without valid termination"),
        ),
    }
}

/// 본문 채널(`assistant`)의 글을 이어 붙입니다. 마스터 결정 회수와 결과 요약에 씁니다.
pub fn assistant_text(events: &[ProviderEvent]) -> String {
    let mut text = String::new();
    for event in events {
        if let Some(ProviderEventPayload::TextDelta(delta)) = payload(event)
            && delta.channel == telos_schema::TextChannel::Assistant
        {
            text.push_str(&delta.text);
        }
    }
    text
}
