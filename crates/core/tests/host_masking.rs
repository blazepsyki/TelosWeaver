//! 저장 전 비밀정보 마스킹 (Spec §15.1, SAFE-04, OD-37). 가짜 Provider가 응답 본문에 비밀을 내면 저장된 이벤트에는
//! 가린 표시만 남습니다. Core가 발급한 Task MCP 토큰은 모양과 상관없이 값 그대로 가립니다.

#[path = "fixtures/host/phase1.rs"]
mod phase1;
#[path = "fixtures/workspace/mod.rs"]
mod support;

use phase1::*;
use telos_core::persistence::Store;
use telos_schema::*;

fn texts(core: &Core, run_id: &str) -> String {
    core.core
        .store
        .run_events(run_id, 0, 1000)
        .unwrap()
        .into_iter()
        .map(|e| serde_json::Value::Object(e.payload).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_text_is_masked_before_it_is_stored() {
    let core = Core::with_task_mcp("mask").await;
    // 자격 파일만 만들면 되므로 실제 API 서버 없이 Endpoint 값만 넣습니다.
    core.core
        .task_mcp
        .as_ref()
        .unwrap()
        .set_endpoint("test-endpoint", "1.0");
    let mut task = spec(
        "w1",
        "say key sk-ant-api03-abcdefghijklmnopqrstuvwx, env GITHUB_TOKEN=ghx1234567890abc, mcp $TOKEN done",
        WorkspaceMode::None,
        None,
    );
    task.outputs.clear();
    let (run_id, report) = core.run(task).await;
    assert_eq!(report.status, RunStatus::Succeeded, "{report:?}");
    let stored = texts(&core, &run_id);
    println!("{stored}");
    assert!(!stored.contains("sk-ant-api03"), "{stored}");
    assert!(!stored.contains("ghx1234567890abc"), "{stored}");
    assert!(stored.contains("[masked:api-key]"), "{stored}");
    assert!(
        stored.contains("GITHUB_TOKEN=[masked:secret-value]"),
        "{stored}"
    );
    // Task MCP 토큰(64자리 16진수)은 Core가 아는 값이라 가립니다.
    assert!(
        stored.contains("mcp [masked:known-secret] done"),
        "{stored}"
    );
    assert!(stored.contains("key "), "the rest of the text is kept");
}
