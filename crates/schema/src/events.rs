//! Spec §7.2 ProviderEvent의 kind별 정규 Payload (G0 이벤트·취소 계약).
//!
//! `ProviderEvent::payload`는 Wire에서 JSON 객체이며, 각 `kind`의 Payload는 아래 타입을 따릅니다.
//! Provider 원본 이벤트는 `raw_event_ref`로 연결하고 이 타입으로 변환해 보냅니다.
//!
//! # 순서 규칙
//! - `sequence`는 Run마다 1부터 시작해 1씩 증가합니다. 재구독은 `after_sequence` 다음부터 이어지며 다시 매기지 않습니다.
//! - Turn 완료(`turn_finished`)와 프로세스 종료(`process_exited`)는 별도 사건입니다.
//! - 취소 접수 뒤에 도착한 이벤트도 순서대로 보존합니다 (§9.5).
//! - 사용량을 알 수 없는 값은 0이 아니라 생략(`None`)합니다 (§15.2).
//!
//! # 종료 규칙 (G0 개정 1 REQ-006)
//! Run의 마지막 이벤트(종료 이벤트)는 [`RunTermination`] 중 하나이며 그 뒤에는 어떤 이벤트도 없습니다.
//! - `process_exited`: 그 Run 전용 프로세스가 끝났을 때. 두 출력 스트림이 닫히고(`Closed`/`ReadError`)
//!   자식 회수를 시도한 뒤 보냅니다.
//! - `turn_finished`: 프로세스가 Run보다 오래 사는 경우. 공유 프로세스의 종료는 Run 이벤트로 보내지 않습니다.
//! - `error`(`terminal: true`): 프로세스가 시작되지 않았거나 추적을 잃어 종료를 확인할 수 없을 때.
//!   존재하지 않은 프로세스의 `process_exited`를 만들지 않습니다.
//!
//! 전용 프로세스 Run에서 `turn_finished` 뒤에는 `usage`·`error`·`process_exited`만 올 수 있습니다.
//! `start_run`이 오류를 반환한 Run에는 이벤트가 없습니다. 이 규칙은 [`check_run_events`]로 검사합니다.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{FailureKind, JsonObject, ProviderEvent, ProviderEventKind};

/// `ProviderEvent::schema_version`의 현재 값입니다. 0.2: 종료 규칙 확정(G0 개정 1).
pub const PROVIDER_EVENT_SCHEMA_VERSION: &str = "0.2";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionStartedPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextChannel {
    /// 에이전트의 응답 본문
    Assistant,
    /// 진행 상황 등 Provider가 표시용으로 보낸 텍스트
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextDeltaPayload {
    pub channel: TextChannel,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolStartedPayload {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Succeeded,
    Failed,
    /// 권한 정책이나 Provider가 실행을 거부했습니다.
    Denied,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolCompletedPayload {
    pub name: String,
    pub outcome: ToolOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequiredPayload {
    pub request_id: String,
    /// 행위 분류. [`approval_actions`]의 낱말 중 하나입니다 (REQ1-003).
    pub action: String,
    pub summary: String,
    /// 실행 중 응답을 보낼 수 있는지. Agy처럼 응답 경로가 없으면 `false`입니다 (§7.4).
    pub answerable: bool,
    /// 행위 대상(명령·파일 경로 등). 승인 대상 고정에 씁니다 (H0, §11.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// 행위 인자의 SHA-256. 원문 대신 고정합니다. 계산은 [`args_digest`]입니다 (REQ1-003).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_digest: Option<String>,
}

/// Provider 승인 요청의 행위 분류입니다 (§4.3, REQ1-003). 세 Provider가 같은 낱말을 써서 같은 행위가 같은 경로로 갑니다.
/// `PermissionSet::master_approvable_actions`에서 Provider 승인 요청에 해당하는 항목도 이 낱말을 씁니다.
pub mod approval_actions {
    /// 셸 명령 실행
    pub const COMMAND_EXECUTION: &str = "command_execution";
    /// 파일 생성·수정·삭제
    pub const FILE_CHANGE: &str = "file_change";
    /// MCP 도구 호출(Task MCP 포함)
    pub const MCP_TOOL_CALL: &str = "mcp_tool_call";
    /// 네트워크·쓰기 범위 등 권한 확장
    pub const PERMISSIONS: &str = "permissions";
    /// 위 분류에 들지 않는 도구 사용
    pub const TOOL_USE: &str = "tool_use";

    pub const ALL: &[&str] = &[
        COMMAND_EXECUTION,
        FILE_CHANGE,
        MCP_TOOL_CALL,
        PERMISSIONS,
        TOOL_USE,
    ];
}

/// 행위 인자의 Digest(`sha256:<hex>`)입니다 (REQ1-003). 인자 JSON을 객체 키 순서로 정렬한 압축 표기(공백 없음,
/// 문자열은 `serde_json` 표기)로 바꿔 계산하므로 같은 인자는 표기 순서와 관계없이 같은 값입니다.
/// Adapter는 Provider가 보낸 인자 원문에 이 함수를 쓰고, Core는 실행 직전 같은 함수로 다시 계산해 비교합니다.
pub fn args_digest(args: &serde_json::Value) -> String {
    use sha2::{Digest, Sha256};
    fn write(value: &serde_json::Value, out: &mut Vec<u8>) {
        match value {
            serde_json::Value::Array(items) => {
                out.push(b'[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(b',');
                    }
                    write(item, out);
                }
                out.push(b']');
            }
            serde_json::Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort_unstable();
                out.push(b'{');
                for (index, key) in keys.into_iter().enumerate() {
                    if index > 0 {
                        out.push(b',');
                    }
                    out.extend(
                        serde_json::Value::String(key.clone())
                            .to_string()
                            .into_bytes(),
                    );
                    out.push(b':');
                    write(&map[key], out);
                }
                out.push(b'}');
            }
            scalar => out.extend(scalar.to_string().into_bytes()),
        }
    }
    let mut canonical = Vec::new();
    write(args, &mut canonical);
    let hex: String = Sha256::digest(&canonical)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256:{hex}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsageScope {
    /// 직전 usage 이벤트 이후의 증가량
    Delta,
    /// Run 시작 이후 누적값
    Cumulative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    ProviderReported,
    Estimated,
}

/// 캐시 값이 입력 합계에 포함되어 있으면 `cache_included_in_input`을 `true`로 보고합니다 (§8.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsagePayload {
    pub scope: UsageScope,
    pub source: UsageSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_included_in_input: Option<bool>,
    /// API 실제 비용만 기록합니다. CLI 구독 사용량을 비용으로 환산하지 않습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnFinishedPayload {
    pub status: TurnStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProcessTermination {
    Exited,
    TerminatedOnRequest,
    Killed,
    External,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProcessExitedPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub termination: ProcessTermination,
    /// 자식 프로세스까지 회수했는지. 확인할 수 없으면 생략합니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children_reaped: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ErrorPayload {
    pub kind: FailureKind,
    pub message: String,
    /// 이 오류 뒤 Run이 더 진행되지 않는지. 종료 이벤트는 별도로 보냅니다.
    pub terminal: bool,
}

/// kind별 Payload의 합. Wire에서는 태그 없이 Payload 객체만 보냅니다.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ProviderEventPayload {
    SessionStarted(SessionStartedPayload),
    TextDelta(TextDeltaPayload),
    ToolStarted(ToolStartedPayload),
    ToolCompleted(ToolCompletedPayload),
    ApprovalRequired(ApprovalRequiredPayload),
    Usage(UsagePayload),
    TurnFinished(TurnFinishedPayload),
    ProcessExited(ProcessExitedPayload),
    Error(ErrorPayload),
}

impl ProviderEventPayload {
    pub fn kind(&self) -> ProviderEventKind {
        match self {
            Self::SessionStarted(_) => ProviderEventKind::SessionStarted,
            Self::TextDelta(_) => ProviderEventKind::TextDelta,
            Self::ToolStarted(_) => ProviderEventKind::ToolStarted,
            Self::ToolCompleted(_) => ProviderEventKind::ToolCompleted,
            Self::ApprovalRequired(_) => ProviderEventKind::ApprovalRequired,
            Self::Usage(_) => ProviderEventKind::Usage,
            Self::TurnFinished(_) => ProviderEventKind::TurnFinished,
            Self::ProcessExited(_) => ProviderEventKind::ProcessExited,
            Self::Error(_) => ProviderEventKind::Error,
        }
    }

    /// `kind`에 맞는 Payload 타입으로 해석합니다.
    pub fn parse(kind: ProviderEventKind, payload: &JsonObject) -> serde_json::Result<Self> {
        let value = serde_json::Value::Object(payload.clone());
        Ok(match kind {
            ProviderEventKind::SessionStarted => {
                Self::SessionStarted(serde_json::from_value(value)?)
            }
            ProviderEventKind::TextDelta => Self::TextDelta(serde_json::from_value(value)?),
            ProviderEventKind::ToolStarted => Self::ToolStarted(serde_json::from_value(value)?),
            ProviderEventKind::ToolCompleted => Self::ToolCompleted(serde_json::from_value(value)?),
            ProviderEventKind::ApprovalRequired => {
                Self::ApprovalRequired(serde_json::from_value(value)?)
            }
            ProviderEventKind::Usage => Self::Usage(serde_json::from_value(value)?),
            ProviderEventKind::TurnFinished => Self::TurnFinished(serde_json::from_value(value)?),
            ProviderEventKind::ProcessExited => Self::ProcessExited(serde_json::from_value(value)?),
            ProviderEventKind::Error => Self::Error(serde_json::from_value(value)?),
        })
    }

    pub fn to_object(&self) -> JsonObject {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => unreachable!("event payloads always serialize to JSON objects"),
        }
    }
}

/// 끝난 Run의 종료 이벤트 종류입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunTermination {
    ProcessExited,
    TurnFinished,
    TerminalError,
}

/// [`check_run_events`]가 찾은 규칙 위반입니다. `index`는 0부터 센 이벤트 위치입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEventViolation {
    Empty,
    MixedRun {
        index: usize,
    },
    SequenceGap {
        index: usize,
        expected: u64,
        actual: u64,
    },
    InvalidPayload {
        index: usize,
        message: String,
    },
    EventAfterTermination {
        index: usize,
    },
    NotAllowedAfterTurn {
        index: usize,
        kind: ProviderEventKind,
    },
    MissingTermination,
}

impl fmt::Display for RunEventViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("run has no events"),
            Self::MixedRun { index } => write!(f, "event {index} belongs to another run"),
            Self::SequenceGap {
                index,
                expected,
                actual,
            } => write!(
                f,
                "event {index}: expected sequence {expected}, got {actual}"
            ),
            Self::InvalidPayload { index, message } => {
                write!(f, "event {index}: payload does not match kind: {message}")
            }
            Self::EventAfterTermination { index } => {
                write!(f, "event {index} follows the termination event")
            }
            Self::NotAllowedAfterTurn { index, kind } => {
                write!(
                    f,
                    "event {index} ({kind:?}) is not allowed after turn_finished"
                )
            }
            Self::MissingTermination => f.write_str("last event is not a termination event"),
        }
    }
}

impl std::error::Error for RunEventViolation {}

/// 끝난 Run의 전체 이벤트가 순서·Payload·종료 규칙을 지키는지 검사합니다.
/// Provider 담당은 자기 Adapter가 만든 이벤트를 이 함수로 Contract 시험합니다.
pub fn check_run_events(events: &[ProviderEvent]) -> Result<RunTermination, RunEventViolation> {
    let mut checker = RunEventChecker::default();
    for event in events {
        checker.push(event)?;
    }
    checker.finish()
}

/// 이벤트를 하나씩 받으며 [`check_run_events`]와 같은 규칙을 검사합니다.
/// 받은 이벤트 수와 상관없이 이벤트 하나마다 일정한 시간이 듭니다.
#[derive(Debug, Clone, Default)]
pub struct RunEventChecker {
    run_id: Option<String>,
    count: usize,
    termination: Option<RunTermination>,
    turn_finished: bool,
    last_kind: Option<ProviderEventKind>,
}

impl RunEventChecker {
    /// 지금까지 받은 이벤트 수입니다.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// 다음 이벤트를 검사합니다. 규칙을 어기면 상태를 바꾸지 않고 오류를 돌려줍니다.
    pub fn push(&mut self, event: &ProviderEvent) -> Result<(), RunEventViolation> {
        let index = self.count;
        if self.run_id.as_deref().is_some_and(|id| id != event.run_id) {
            return Err(RunEventViolation::MixedRun { index });
        }
        let expected = index as u64 + 1;
        if event.sequence != expected {
            return Err(RunEventViolation::SequenceGap {
                index,
                expected,
                actual: event.sequence,
            });
        }
        let payload = ProviderEventPayload::parse(event.kind, &event.payload).map_err(|e| {
            RunEventViolation::InvalidPayload {
                index,
                message: e.to_string(),
            }
        })?;
        if self.termination.is_some() {
            return Err(RunEventViolation::EventAfterTermination { index });
        }
        if self.turn_finished
            && !matches!(
                event.kind,
                ProviderEventKind::Usage
                    | ProviderEventKind::Error
                    | ProviderEventKind::ProcessExited
            )
        {
            return Err(RunEventViolation::NotAllowedAfterTurn {
                index,
                kind: event.kind,
            });
        }
        match payload {
            ProviderEventPayload::ProcessExited(_) => {
                self.termination = Some(RunTermination::ProcessExited)
            }
            ProviderEventPayload::Error(ErrorPayload { terminal: true, .. }) => {
                self.termination = Some(RunTermination::TerminalError)
            }
            ProviderEventPayload::TurnFinished(_) => self.turn_finished = true,
            _ => {}
        }
        if self.run_id.is_none() {
            self.run_id = Some(event.run_id.clone());
        }
        self.count += 1;
        self.last_kind = Some(event.kind);
        Ok(())
    }

    /// 받은 이벤트가 끝난 Run으로 완결되는지 확인합니다.
    pub fn finish(&self) -> Result<RunTermination, RunEventViolation> {
        if self.count == 0 {
            return Err(RunEventViolation::Empty);
        }
        match self.termination {
            Some(termination) => Ok(termination),
            None if self.last_kind == Some(ProviderEventKind::TurnFinished) => {
                Ok(RunTermination::TurnFinished)
            }
            None => Err(RunEventViolation::MissingTermination),
        }
    }
}
