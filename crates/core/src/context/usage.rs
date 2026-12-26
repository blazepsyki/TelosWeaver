//! 사용량 기록 (FORK-04 P0, §8.3·§15.2). Provider가 보고한 값만 옮기고, 없는 값을 0으로 채우지 않습니다.
use telos_schema::{ProviderEvent, TaskSpec, UsagePayload, UsageRecord, UsageRole};

/// Task 역할 이름을 사용량 역할로 바꿉니다. 모르는 역할은 Worker입니다.
pub fn usage_role(role: &str) -> UsageRole {
    match role {
        "master" => UsageRole::Master,
        "validator" => UsageRole::Validator,
        _ => UsageRole::Worker,
    }
}

/// `usage` 이벤트 하나의 기록입니다. ID와 시각은 이벤트에서 정하므로 같은 이벤트를 다시 기록해도 같은 값입니다.
pub fn usage_record(
    task: &TaskSpec,
    provider: &str,
    event: &ProviderEvent,
    usage: UsagePayload,
) -> UsageRecord {
    UsageRecord {
        usage_id: format!("usage-{}-{}", event.run_id, event.sequence),
        plan_id: task.plan_id.clone(),
        task_id: task.id.clone(),
        run_id: event.run_id.clone(),
        native_turn_id: event.native_turn_id.clone(),
        provider: provider.to_owned(),
        role: usage_role(&task.agent.role),
        usage,
        included_in_parent: false,
        recorded_at: event.occurred_at.clone(),
    }
}
