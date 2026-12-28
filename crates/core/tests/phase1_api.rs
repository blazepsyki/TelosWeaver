//! PH1-HOST·PH1-MCP: Phase 1 Local API(`1.0`)와 Task MCP (Spec §9.2·§9.3·§17, H0 D4·D13, SAFE-08·13).
//!
//! 실제 Local API 서버(Named Pipe/Unix Socket)에 연결합니다. Provider는 가짜입니다.

#[path = "fixtures/host/phase1.rs"]
mod phase1;
#[path = "fixtures/workspace/mod.rs"]
mod support;

use std::{sync::Arc, time::Duration};

use phase1::*;
use serde_json::{Value, json};
use support::HOST;
use telos_core::{
    api::{ApiServer, ApiServerConfig, PHASE1_API_PROTOCOL_VERSION, Phase1Api},
    integration::Phase1Core,
    master::PlanSettings,
    mcp::{TaskMcpCredential, stdio},
    persistence::Store,
    scheduler::{Actor, RunAdmission, Scheduler},
};
use telos_schema::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[cfg(windows)]
type Stream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
type Stream = tokio::net::UnixStream;

struct Client {
    read: BufReader<tokio::io::ReadHalf<Stream>>,
    write: tokio::io::WriteHalf<Stream>,
    next: u64,
    notifications: Vec<Value>,
}

impl Client {
    async fn connect(endpoint: &str) -> Self {
        #[cfg(windows)]
        let stream = loop {
            match tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint) {
                Ok(stream) => break stream,
                Err(e) if e.raw_os_error() == Some(231) => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(e) => panic!("connect: {e}"),
            }
        };
        #[cfg(unix)]
        let stream = tokio::net::UnixStream::connect(endpoint).await.unwrap();
        let (read, write) = tokio::io::split(stream);
        Self {
            read: BufReader::new(read),
            write,
            next: 0,
            notifications: Vec::new(),
        }
    }

    async fn receive(&mut self) -> Value {
        let mut line = String::new();
        let n = tokio::time::timeout(Duration::from_secs(10), self.read.read_line(&mut line))
            .await
            .expect("message within timeout")
            .unwrap();
        assert!(n > 0, "connection closed");
        serde_json::from_str(&line).unwrap()
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = format!("r{}", self.next);
        let frame = json!({"protocolVersion": PHASE1_API_PROTOCOL_VERSION, "requestId": id, "method": method, "params": params});
        self.write
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .unwrap();
        loop {
            let message = self.receive().await;
            if message["requestId"] == id {
                return message;
            }
            self.notifications.push(message);
        }
    }

    async fn hello(&mut self, token: &str) -> Value {
        self.call(
            "core.hello",
            json!({"clientName": "phase1-api-test", "clientVersion": "0", "token": token}),
        )
        .await
    }
}

struct Api {
    dir: support::TempDir,
    api: Arc<Phase1Api>,
    fake: Arc<Fake>,
    core: Arc<Phase1Core>,
    server: ApiServer,
    token: String,
}

fn plan_settings() -> PlanSettings {
    let mut template = spec("template", "", WorkspaceMode::None, None);
    template.outputs = vec![OutputContract {
        id: "out-answer".into(),
        name: "answer".into(),
        kind: ArtifactKind::Text,
        content_type: Some("text/plain".into()),
        relative_path: None,
        schema_id: None,
        required: true,
        min_count: 1,
        max_count: 1,
    }];
    PlanSettings {
        project_id: fixtures::PROJECT_ID.into(),
        host_id: HOST.into(),
        master: AgentSelection {
            provider: "codex".into(),
            model: Some("light".into()),
            role: "master".into(),
        },
        master_budget_profile_id: "default".into(),
        master_permission_profile_id: "read-only".into(),
        worker_template: template,
        turn_timeout: Duration::from_secs(20),
    }
}

async fn api(name: &str) -> Api {
    let Core {
        dir,
        project,
        fake,
        core,
    } = Core::with_task_mcp(name).await;
    let core = Arc::new(core);
    let api = Arc::new(Phase1Api::new(
        core.clone(),
        fixtures::PROJECT_ID.into(),
        plan_settings(),
    ));
    let mut config = ApiServerConfig::new(project);
    config.state_base = Some(dir.root.join("api-state"));
    config.runtime_base = Some(dir.root.join("runtime"));
    let server = ApiServer::start(config, api.clone()).await.unwrap();
    let mcp = core.task_mcp.as_ref().unwrap();
    mcp.set_endpoint(server.endpoint(), PHASE1_API_PROTOCOL_VERSION);
    let token = std::fs::read_to_string(server.token_path()).unwrap();
    Api {
        dir,
        api,
        fake,
        core,
        server,
        token,
    }
}

fn answer_task(id: &str, objective: &str) -> TaskSpec {
    let mut task = spec(id, objective, WorkspaceMode::None, None);
    task.outputs = plan_settings().worker_template.outputs;
    task
}

async fn start(core: &Phase1Core, task: TaskSpec) -> String {
    let id = task.id.clone();
    core.scheduler
        .register_tasks(Actor::User, vec![task], &format!("reg-{id}"))
        .await
        .unwrap();
    match core
        .scheduler
        .request_run(Actor::User, &id, fresh(), &format!("run-{id}"))
        .await
        .unwrap()
    {
        RunAdmission::Started { run_id } => run_id,
        other => panic!("expected a started run, got {other:?}"),
    }
}

/// 자격 디렉터리에서 그 Run의 자격 파일을 읽습니다(Provider가 받는 파일과 같음).
fn read_credential(dir: &std::path::Path, run_id: &str) -> TaskMcpCredential {
    let path = dir.join(format!("{run_id}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Run이 끝나고 Task 상태까지 반영될 때까지 기다립니다.
async fn report(core: &Phase1Core, run_id: &str) -> RunStatus {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(run) = core.store.run(run_id).unwrap()
                && run.status.is_terminal()
                && core.host.active_runs().is_empty()
            {
                return run.status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("run finished")
}

fn tool(name: &str, input: Value) -> Value {
    json!({"tool": name, "input": input})
}

#[tokio::test]
async fn connection_scopes_separate_clients_from_task_credentials() {
    let a = api("api-scope").await;
    let mut client = Client::connect(a.server.endpoint()).await;
    let hello = client.hello(&a.token).await;
    assert_eq!(hello["result"]["protocolVersion"], "1.0");
    assert_eq!(hello["result"]["scope"], json!({"kind": "client"}));
    let health = client.call("core.health", json!({})).await;
    let names: Vec<_> = health["result"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains(&"task-mcp".to_string()), "{names:?}");
    // Client 범위는 Task MCP 도구를 부르지 못합니다.
    let refused = client
        .call("tasks.tool", tool("list_tasks", json!({})))
        .await;
    assert_eq!(refused["error"]["code"], "forbidden");
    assert_eq!(
        client
            .call("plans.inspect", json!({"planId": "missing"}))
            .await["error"]["code"],
        "not_found"
    );
    // Phase 0 버전 요청은 거부합니다(H0 D13).
    client.next += 1;
    let old = json!({"protocolVersion": "0.2", "requestId": "old", "method": "core.health", "params": {}});
    client
        .write
        .write_all(format!("{old}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(
        client.receive().await["error"]["code"],
        "unsupported_protocol_version"
    );

    let run_id = start(&a.core, answer_task("w1", "wait")).await;
    let credentials = a.dir.root.join("state").join("task-mcp");
    let credential = read_credential(&credentials, &run_id);
    assert_eq!(credential.run_id, run_id);
    assert_eq!(credential.protocol_version, "1.0");
    assert_ne!(credential.token, a.token);

    let mut worker = Client::connect(&credential.endpoint).await;
    let hello = worker.hello(&credential.token).await;
    assert_eq!(
        hello["result"]["scope"],
        json!({"kind": "task-mcp", "runId": run_id})
    );
    // Task MCP 범위는 `tasks.tool`만 부릅니다.
    assert_eq!(
        worker.call("plans.inspect", json!({"planId": PLAN})).await["error"]["code"],
        "forbidden"
    );
    let listed = worker
        .call("tasks.tool", tool("list_tasks", json!({})))
        .await;
    let tasks = listed["result"]["tasks"].as_array().unwrap();
    assert!(tasks.iter().any(|t| t["taskId"] == "w1"), "{listed}");
    let status = worker
        .call(
            "tasks.tool",
            tool("get_task_result", json!({"taskId": "w1"})),
        )
        .await;
    assert_eq!(status["result"]["status"], "Running", "{status}");
    let unknown = worker
        .call(
            "tasks.tool",
            tool("get_task_result", json!({"taskId": "nope"})),
        )
        .await;
    assert_eq!(unknown["error"]["code"], "not_found");
    assert_eq!(unknown["error"]["details"]["code"], "not_found");

    // 보고: 출력은 바로 Artifact로 등록하고, 같은 키·같은 입력은 처음 결과입니다.
    let input = json!({
        "idempotencyKey": "report-1",
        "summary": "answered",
        "outputs": [{"source": "inline", "outputName": "answer", "contentType": "text/plain", "text": "forty-two"}],
        "unresolved": ["none"]
    });
    let first = worker
        .call("tasks.tool", tool("report_task_result", input.clone()))
        .await;
    let artifacts = first["result"]["artifacts"].as_array().unwrap().clone();
    assert_eq!(artifacts.len(), 2, "{first}");
    let again = worker
        .call("tasks.tool", tool("report_task_result", input))
        .await;
    assert_eq!(again["result"], first["result"]);
    let conflict = worker
        .call(
            "tasks.tool",
            tool(
                "report_task_result",
                json!({"idempotencyKey": "report-1", "summary": "other", "outputs": []}),
            ),
        )
        .await;
    assert_eq!(conflict["error"]["details"]["code"], "idempotency_conflict");
    // 계약에 없는 출력 이름은 거부합니다.
    let unknown_output = worker
        .call(
            "tasks.tool",
            tool(
                "report_task_result",
                json!({"idempotencyKey": "report-2", "summary": "", "outputs": [{"source": "inline", "outputName": "other", "contentType": "text/plain", "text": "x"}]}),
            ),
        )
        .await;
    assert_eq!(unknown_output["error"]["details"]["code"], "invalid_input");

    // 보고한 내용은 Client가 `artifacts.read`로 읽습니다.
    let read = client
        .call(
            "artifacts.read",
            json!({"artifact": artifacts[0], "offset": 0, "limit": 1024}),
        )
        .await;
    assert_eq!(read["result"]["dataBase64"], "Zm9ydHktdHdv", "{read}");
    assert_eq!(read["result"]["eof"], true);

    // Run이 끝나면 HOST가 보고한 출력으로 계약을 채우고, 자격은 폐기됩니다.
    a.fake.release(&run_id);
    let finished = report(&a.core, &run_id).await;
    assert_eq!(finished, RunStatus::Succeeded);
    assert_eq!(
        a.core.store.task("w1").unwrap().unwrap().status,
        TaskStatus::Executed
    );
    let revoked = worker
        .call("tasks.tool", tool("list_tasks", json!({})))
        .await;
    assert_eq!(revoked["error"]["code"], "unauthenticated", "{revoked}");
    assert!(!credentials.join(format!("{run_id}.json")).exists());
    let mut late = Client::connect(a.server.endpoint()).await;
    assert_eq!(
        late.hello(&credential.token).await["error"]["code"],
        "unauthenticated"
    );

    // 결과 묶음: 보고 요약·미해결 사항과 결과 Artifact
    let w2 = start(&a.core, answer_task("w2", "wait")).await;
    let second = read_credential(&credentials, &w2);
    let mut peer = Client::connect(&second.endpoint).await;
    peer.hello(&second.token).await;
    let result = peer
        .call(
            "tasks.tool",
            tool("get_task_result", json!({"taskId": "w1"})),
        )
        .await;
    assert_eq!(
        result["result"]["result"]["summary"], "answered",
        "{result}"
    );
    assert_eq!(result["result"]["unresolved"], json!(["none"]));
    assert_eq!(result["result"]["result"]["executionOutcome"], "succeeded");
    assert_eq!(
        result["result"]["result"]["artifacts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // 다른 Task의 자식이 아닌 Task는 취소하지 못합니다 (SAFE-08).
    let cancel = peer
        .call(
            "tasks.tool",
            tool(
                "cancel_task",
                json!({"idempotencyKey": "c1", "taskId": "w1", "reason": "no"}),
            ),
        )
        .await;
    assert_eq!(cancel["error"]["details"]["code"], "out_of_scope");
    a.fake.release(&w2);
    report(&a.core, &w2).await;
    let _ = credential;
}

/// Workspace ID를 정하지 않은 Task(`serve`의 기본)도 파일 출력을 보고하고, 형식이 다르면 같은 실행 안에서 고칩니다.
#[tokio::test]
async fn a_worker_reports_files_from_its_default_workspace_and_can_fix_a_refused_report() {
    let a = api("api-report-file").await;
    let mut task = spec("w1", "wait", WorkspaceMode::Directory, None);
    task.outputs = plan_settings().worker_template.outputs;
    let mut file = task.outputs[0].clone();
    file.id = "out-note".into();
    file.name = "note".into();
    file.kind = ArtifactKind::File;
    file.content_type = None;
    task.outputs.push(file);
    let run_id = start(&a.core, task).await;
    let root = a.core.store.workspace("ws-w1").unwrap().unwrap().root_path;
    std::fs::write(std::path::Path::new(&root.unwrap()).join("note.txt"), "hi").unwrap();
    let credential = read_credential(&a.dir.root.join("state").join("task-mcp"), &run_id);
    let mut worker = Client::connect(&credential.endpoint).await;
    worker.hello(&credential.token).await;
    let input = |key: &str, content_type: &str| {
        tool(
            "report_task_result",
            json!({
                "idempotencyKey": key,
                "summary": "done",
                "outputs": [
                    {"source": "inline", "outputName": "answer", "contentType": content_type, "text": "ok"},
                    {"source": "workspace-file", "outputName": "note", "relativePath": "note.txt"}
                ],
                "unresolved": []
            }),
        )
    };
    let refused = worker
        .call("tasks.tool", input("r1", "text/markdown"))
        .await;
    assert_eq!(refused["error"]["code"], "invalid_request", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("expected: \"text/plain\""),
        "{refused}"
    );
    let accepted = worker.call("tasks.tool", input("r2", "text/plain")).await;
    assert!(accepted["error"].is_null(), "{accepted}");
    a.fake.release(&run_id);
    assert_eq!(report(&a.core, &run_id).await, RunStatus::Succeeded);
    a.server.shutdown().await.unwrap();
}

#[tokio::test]
async fn stdio_bridge_lists_tools_and_relays_calls() {
    let a = api("api-stdio").await;
    let run_id = start(&a.core, answer_task("w1", "wait")).await;
    let credential = read_credential(&a.dir.root.join("state").join("task-mcp"), &run_id);
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "list_tasks", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "get_task_result", "arguments": {"taskId": "missing"}}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "nope", "arguments": {}}}),
    ];
    let input: String = requests.iter().map(|r| format!("{r}\n")).collect();
    let mut output = Vec::new();
    stdio::serve(
        Some(credential),
        BufReader::new(input.as_bytes()),
        &mut output,
    )
    .await
    .unwrap();
    let replies: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 5, "notifications get no reply");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "delegate_task",
            "get_task_result",
            "list_tasks",
            "cancel_task",
            "get_agent_status",
            "report_task_result"
        ]
    );
    // 입력 Schema는 공통 계약에서 옵니다. 권한·예산 Profile은 입력에 없습니다 (§9.3).
    let delegate = &tools[0]["inputSchema"];
    assert!(
        delegate["properties"]["objective"].is_object(),
        "{delegate}"
    );
    assert!(delegate["properties"].get("permissionProfileId").is_none());
    assert_eq!(replies[2]["result"]["isError"], false);
    let listed: Value =
        serde_json::from_str(replies[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(listed["tasks"][0]["taskId"], "w1");
    assert_eq!(replies[3]["result"]["isError"], true);
    assert_eq!(replies[4]["error"]["code"], -32602);

    // 자격이 없으면 도구 호출은 오류로 답하고 목록은 그대로 줍니다.
    let mut output = Vec::new();
    stdio::serve(
        None,
        BufReader::new(
            format!(
                "{}\n{}\n",
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
                json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "list_tasks", "arguments": {}}})
            )
            .as_bytes(),
        ),
        &mut output,
    )
    .await
    .unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("\"isError\":true"), "{text}");
    a.fake.release(&run_id);
    report(&a.core, &run_id).await;
}

#[tokio::test]
async fn plans_are_idempotent_and_journal_streams_from_the_cursor() {
    let a = api("api-plans").await;
    let mut worker = plan_settings().worker_template;
    worker.id = "w1".into();
    worker.objective = "quiet".into();
    // `plans.create`의 Plan ID는 멱등 키에서 정해집니다.
    let expected = format!(
        "plan-{}",
        &args_digest(&json!({"key": "p1"}))["sha256:".len()..][..16]
    );
    worker.plan_id = expected.clone();
    a.fake.replies.lock().unwrap().push_back(format!(
        "```json\n{}\n```",
        json!({"kind": "create_tasks", "payload": {"tasks": [worker]}, "rationale": "one task"})
    ));
    let mut client = Client::connect(a.server.endpoint()).await;
    client.hello(&a.token).await;
    let created = client
        .call(
            "plans.create",
            json!({"idempotencyKey": "p1", "goal": "answer", "constraints": []}),
        )
        .await;
    let plan_id = created["result"]["planId"].as_str().unwrap().to_owned();
    assert_eq!(plan_id, expected);
    assert_eq!(
        created["result"]["masterTaskId"],
        format!("{plan_id}-master")
    );
    let replay = client
        .call(
            "plans.create",
            json!({"idempotencyKey": "p1", "goal": "answer", "constraints": []}),
        )
        .await;
    assert_eq!(replay["result"], created["result"]);
    let conflict = client
        .call(
            "plans.create",
            json!({"idempotencyKey": "p1", "goal": "other", "constraints": []}),
        )
        .await;
    assert_eq!(conflict["error"]["code"], "conflict");

    // 첫 마스터 Turn이 끝나 Task가 생길 때까지 Snapshot을 봅니다.
    let snapshot = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let inspect = client
                .call("plans.inspect", json!({"planId": plan_id}))
                .await;
            if inspect["result"]["tasks"]
                .as_array()
                .is_some_and(|t| t.iter().any(|t| t["spec"]["id"] == "w1"))
            {
                return inspect;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let entries = a.core.store.journal_after(None, 0, 500).unwrap().unwrap();
        for e in entries {
            println!(
                "{} {:?} {}",
                e.sequence,
                e.kind,
                serde_json::to_string(&e.payload).unwrap()
            );
        }
        panic!("master created the task")
    });
    assert!(snapshot["result"]["cursor"].as_u64().unwrap() > 0);

    // 처음부터 구독하면 Plan의 Journal을 빠짐없이 받습니다.
    let subscribed = client
        .call(
            "journal.subscribe",
            json!({"planId": plan_id, "afterSequence": 0}),
        )
        .await;
    let subscription = subscribed["result"]["subscriptionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let cursor = snapshot["result"]["cursor"].as_u64().unwrap();
    let mut seen = Vec::new();
    for message in client.notifications.drain(..) {
        seen.push(message);
    }
    // Plan 범위로 거르므로 전역 커서가 아니라 마스터가 만든 Task의 항목까지 받습니다.
    let _ = cursor;
    while !seen
        .iter()
        .any(|m| m["params"]["entry"]["payload"]["task"]["spec"]["id"] == "w1")
    {
        let message = client.receive().await;
        if message["method"] == "journal.entry" {
            seen.push(message);
        }
    }
    let sequences: Vec<u64> = seen
        .iter()
        .filter(|m| m["method"] == "journal.entry")
        .map(|m| m["params"]["entry"]["sequence"].as_u64().unwrap())
        .collect();
    assert!(sequences.windows(2).all(|w| w[0] < w[1]), "{sequences:?}");
    assert!(
        seen.iter()
            .all(|m| m["params"]["subscriptionId"] == subscription.as_str())
    );
    let closed = client
        .call(
            "journal.unsubscribe",
            json!({"subscriptionId": subscription}),
        )
        .await;
    assert_eq!(closed["result"], json!({}));

    // 메시지 멱등과 Task 상세
    let message = client
        .call(
            "plans.message",
            json!({"idempotencyKey": "m1", "planId": plan_id, "text": "status?"}),
        )
        .await;
    let again = client
        .call(
            "plans.message",
            json!({"idempotencyKey": "m1", "planId": plan_id, "text": "status?"}),
        )
        .await;
    assert_eq!(message["result"], again["result"]);
    let detail = client.call("tasks.inspect", json!({"taskId": "w1"})).await;
    assert_eq!(detail["result"]["task"]["spec"]["id"], "w1");
    let cancelled = client
        .call(
            "plans.cancel",
            json!({"idempotencyKey": "x1", "planId": plan_id, "reason": "done"}),
        )
        .await;
    assert!(cancelled["result"]["requestId"].is_string(), "{cancelled}");
}

/// RN이 없거나 아직 연결되지 않았을 때 (§12.3, COMM-08, SAFE-12): `rn.status`는 사용 불가와 이유를, `rn.send`는
/// `unavailable`을 돌려주고 Core의 다른 기능은 그대로입니다.
#[tokio::test(flavor = "multi_thread")]
async fn rn_methods_report_unavailable_without_a_connected_rn() {
    let a = api("rn-none").await;
    let mut client = Client::connect(a.server.endpoint()).await;
    client.hello(&a.token).await;
    let status = client.call("rn.status", json!({})).await;
    assert_eq!(status["result"]["available"], false, "{status}");
    assert!(
        status["result"]["message"]
            .as_str()
            .unwrap()
            .contains("not configured")
    );
    let endpoint =
        json!({"hostId": HOST, "provider": "cli", "nativeSessionId": "review", "fingerprint": "x"});
    let send = json!({"idempotencyKey": "k1", "endpoint": endpoint, "text": "hi", "ttlSecs": 60});
    let sent = client.call("rn.send", send.clone()).await;
    assert_eq!(sent["error"]["code"], "unavailable", "{sent}");

    // 연결하지 못한 RN도 Health에 `rn` 구성 요소로 나타납니다.
    let runtime: Arc<dyn telos_adapters::runtime::ProcessRuntime> =
        Arc::new(telos_adapters::runtime::NativeRuntime);
    a.api
        .attach_rn(telos_core::integration::RnService::not_configured(runtime));
    let health = client.call("core.health", json!({})).await;
    let rn = health["result"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "rn")
        .cloned()
        .expect("rn component");
    assert_eq!(rn["status"], "degraded", "{rn}");
    assert_eq!(
        client.call("rn.send", send).await["error"]["code"],
        "unavailable"
    );
    a.server.shutdown().await.unwrap();
}

/// 메시지는 이 프로젝트에 있는 Artifact Version의 참조만 싣습니다 (COMM-10). RN 연결 전에 확인합니다.
#[tokio::test(flavor = "multi_thread")]
async fn rn_send_checks_artifact_references_before_reaching_rn() {
    use telos_core::artifact::{ArtifactStore, NewArtifact};
    let a = api("rn-artifacts").await;
    let version = a
        .core
        .artifacts
        .put_bytes(
            NewArtifact {
                artifact_id: None,
                task_id: "task-ref".into(),
                task_revision: 1,
                run_id: "run-ref".into(),
                output_name: "report".into(),
                kind: ArtifactKind::Text,
                content_type: "text/plain".into(),
                source_revision: None,
            },
            b"large result kept out of the message",
        )
        .unwrap();
    let known = json!({"artifactId": version.artifact_id, "versionId": version.version_id});
    let mut client = Client::connect(a.server.endpoint()).await;
    client.hello(&a.token).await;
    let endpoint =
        json!({"hostId": HOST, "provider": "cli", "nativeSessionId": "review", "fingerprint": "x"});
    let send = |key: &str, artifacts: Value| json!({"idempotencyKey": key, "endpoint": endpoint, "text": "see the report", "ttlSecs": 60, "artifacts": artifacts});
    let code = |v: Value| v["error"]["code"].as_str().unwrap_or("none").to_owned();
    // 없는 Version, 중복, 상한 초과는 RN에 닿기 전에 거부합니다.
    let missing =
        json!({"artifactId": version.artifact_id, "versionId": "artifact-version-missing"});
    assert_eq!(
        code(client.call("rn.send", send("a1", json!([missing]))).await),
        "not_found"
    );
    assert_eq!(
        code(
            client
                .call("rn.send", send("a2", json!([known, known])))
                .await
        ),
        "invalid_request"
    );
    let many: Vec<Value> = (0..17)
        .map(|i| json!({"artifactId": format!("artifact-{i}"), "versionId": "v"}))
        .collect();
    assert_eq!(
        code(client.call("rn.send", send("a3", json!(many))).await),
        "invalid_request"
    );
    // 있는 참조는 통과하고, RN이 없으니 그다음 단계에서 unavailable입니다.
    assert_eq!(
        code(client.call("rn.send", send("a4", json!([known]))).await),
        "unavailable"
    );
    // 내용 자체를 본문 대신 넣을 수는 없습니다(알 수 없는 필드).
    let mut inline = send("a5", json!([]));
    inline["artifactContent"] = json!("raw");
    assert_eq!(
        code(client.call("rn.send", inline).await),
        "invalid_request"
    );
    a.server.shutdown().await.unwrap();
}

/// 실제 `telos-rn`으로 `rn.status`·`rn.send` (§12.1·§12.2, RN-02·03, COMM-01·03·07, SAFE-11·14).
/// 실행: `TELOS_RN_EXECUTABLE=<rn-fork/target/debug/telos-rn(.exe)> cargo test -p telos-core --test phase1_api rn_send -- --ignored`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the real telos-rn (TELOS_RN_EXECUTABLE)"]
async fn rn_send_through_the_api_reaches_a_cli_mailbox_once() {
    let exe = std::path::PathBuf::from(
        std::env::var_os("TELOS_RN_EXECUTABLE").expect("TELOS_RN_EXECUTABLE is required"),
    );
    assert!(exe.is_absolute() && exe.is_file(), "{}", exe.display());
    let a = api("rn-send").await;
    let home = a.dir.root.join("rn");
    let runtime: Arc<dyn telos_adapters::runtime::ProcessRuntime> =
        Arc::new(telos_adapters::runtime::NativeRuntime);
    let rn = telos_core::integration::RnService::start(
        telos_core::integration::RnLaunch {
            executable: exe.clone(),
            home: home.clone(),
            host_id: HOST.into(),
            codex_bin: None,
        },
        runtime,
    )
    .await;
    a.api.attach_rn(rn.clone());
    let mut client = Client::connect(a.server.endpoint()).await;
    client.hello(&a.token).await;
    let status = client.call("rn.status", json!({})).await;
    assert_eq!(status["result"]["available"], true, "{status}");

    let listen = || {
        let out = std::process::Command::new(&exe)
            .args(["listen", "--as", "review", "--wait", "0"])
            .env("TELOS_RN_HOME", &home)
            .env("TELOS_RN_HOST_ID", HOST)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    listen();
    let found = rn
        .client()
        .unwrap()
        .discover(&telos_schema::rn::SessionQuery {
            provider: Some("cli".into()),
            host_id: None,
            workspace: None,
        })
        .await
        .unwrap();
    let mailbox = found
        .into_iter()
        .find(|s| s.endpoint.native_session_id == "review")
        .expect("the review mailbox");
    let endpoint = serde_json::to_value(&mailbox.endpoint).unwrap();
    let send = json!({"idempotencyKey": "send-1", "endpoint": endpoint, "text": "controlled-body", "ttlSecs": 60});
    let first = client.call("rn.send", send.clone()).await;
    let message_id = first["result"]["message"]["messageId"].clone();
    assert!(message_id.is_string(), "{first}");
    // 같은 키·같은 내용은 같은 메시지이고 한 번만 전달됩니다.
    let again = client.call("rn.send", send.clone()).await;
    assert_eq!(
        again["result"]["message"]["messageId"], message_id,
        "{again}"
    );
    assert_eq!(listen().matches("controlled-body").count(), 1);
    let after = client.call("rn.send", send.clone()).await;
    assert_eq!(after["result"]["receipt"]["status"], "delivered", "{after}");
    // Artifact는 내용이 아니라 참조로 도착합니다 (COMM-10).
    {
        use telos_core::artifact::{ArtifactStore, NewArtifact};
        let version = a
            .core
            .artifacts
            .put_bytes(
                NewArtifact {
                    artifact_id: None,
                    task_id: "task-ref".into(),
                    task_revision: 1,
                    run_id: "run-ref".into(),
                    output_name: "report".into(),
                    kind: ArtifactKind::Text,
                    content_type: "text/plain".into(),
                    source_revision: None,
                },
                b"artifact-content-stays-in-core",
            )
            .unwrap();
        let with_ref = json!({"idempotencyKey": "send-ref", "endpoint": endpoint, "text": "see-the-report", "ttlSecs": 60,
            "artifacts": [{"artifactId": version.artifact_id, "versionId": version.version_id}]});
        let sent = client.call("rn.send", with_ref).await;
        assert!(sent["result"]["message"]["messageId"].is_string(), "{sent}");
        let inbox = listen();
        let line = format!("artifact {}@{}", version.artifact_id, version.version_id);
        assert_eq!(inbox.matches(&line).count(), 1, "{inbox}");
        assert!(!inbox.contains("artifact-content-stays-in-core"), "{inbox}");
    }
    // 같은 키에 다른 내용은 충돌, 다른 Host 대상은 거부입니다.
    let mut changed = send.clone();
    changed["text"] = json!("other");
    assert_eq!(
        client.call("rn.send", changed).await["error"]["code"],
        "conflict"
    );
    let mut foreign = send.clone();
    foreign["idempotencyKey"] = json!("send-2");
    foreign["endpoint"]["hostId"] = json!("other-host");
    assert_eq!(
        client.call("rn.send", foreign).await["error"]["code"],
        "forbidden"
    );
    rn.shutdown().await;
    let down = client.call("rn.status", json!({})).await;
    assert_eq!(down["result"]["available"], false, "{down}");
    a.server.shutdown().await.unwrap();
}

struct GitServe {
    /// 끝날 때 임시 폴더를 지웁니다.
    _dir: support::TempDir,
    project: std::path::PathBuf,
    fake: Arc<Fake>,
    core: Arc<Phase1Core>,
    server: ApiServer,
    client: Client,
}

impl GitServe {
    fn starts(&self) -> usize {
        self.fake.starts.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn reply(&self, replies: impl IntoIterator<Item = String>) {
        self.fake.replies.lock().unwrap().extend(replies);
    }
}

/// Daemon과 같은 구성(설정에서 만든 Worker 틀, 자동 진행)으로 Git 프로젝트의 Local API를 띄웁니다.
async fn serve_git(name: &str, settings: &str) -> GitServe {
    let Core {
        dir,
        project,
        fake,
        core,
    } = Core::new(name, true).await;
    support::write(
        &telos_core::config::user_config_path(&dir.root.join("host")),
        settings,
    );
    let core = Arc::new(core);
    let template = telos_core::integration::plan_settings(
        core.settings.as_ref(),
        &project,
        fixtures::PROJECT_ID,
        HOST,
    );
    let api = Arc::new(Phase1Api::new(
        core.clone(),
        fixtures::PROJECT_ID.into(),
        template,
    ));
    Phase1Api::start_auto_progress(&api).unwrap();
    let mut config = ApiServerConfig::new(project.clone());
    config.state_base = Some(dir.root.join("api-state"));
    config.runtime_base = Some(dir.root.join("runtime"));
    let server = ApiServer::start(config, api).await.unwrap();
    let token = std::fs::read_to_string(server.token_path()).unwrap();
    let mut client = Client::connect(server.endpoint()).await;
    client.hello(&token).await;
    GitServe {
        _dir: dir,
        project,
        fake,
        core,
        server,
        client,
    }
}

/// 쓰기 허용 목록 없이 `git-worktree`만 허용한 설정입니다.
const GIT_SETTINGS: &str = r#"
[master]
provider = "codex"
model = "light"
role = "master"

[permissions]
providers = ["codex"]
hostIds = ["host-a"]
workspaceModes = ["none", "git-worktree"]
writableWorkspaceIds = []
commands = []
network = false
masterApprovableActions = []

[providers.codex]
models = ["light"]
"#;

fn decision(kind: &str, payload: Value) -> String {
    format!(
        "```json\n{}\n```",
        json!({"kind": kind, "payload": payload, "rationale": "test"})
    )
}

/// 사용자 질문이 열릴 때까지 기다립니다.
async fn question(client: &mut Client, plan_id: &str) -> Value {
    for _ in 0..200 {
        let listed = client
            .call("interventions.list", json!({"planId": plan_id}))
            .await;
        if let Some(first) = listed["result"]["interventions"]
            .as_array()
            .and_then(|items| items.first())
        {
            return first.clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let state = client
        .call("plans.inspect", json!({"planId": plan_id}))
        .await;
    panic!("no question was opened: {state}");
}

/// 설명 없이 저장된 원본 반영 승인이 보이는지 시험 내내 살핍니다. 승인과 설명은 한 번에 저장해야 합니다.
struct OfferWatch {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<usize>,
}

fn watch_merge_offers(core: &Arc<Phase1Core>) -> OfferWatch {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = Arc::new(AtomicBool::new(false));
    let (stopped, core) = (stop.clone(), core.clone());
    let thread = std::thread::spawn(move || {
        let mut bare = 0;
        while !stopped.load(Ordering::SeqCst) {
            for plan in core.store.plans().unwrap() {
                for approval in core.store.plan_approvals(&plan.value.id).unwrap() {
                    if core.merges.offer(&approval.approval_id).unwrap().is_none() {
                        bare += 1;
                    }
                }
            }
            std::thread::yield_now();
        }
        bare
    });
    OfferWatch { stop, thread }
}

impl OfferWatch {
    fn finish(self) -> usize {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        self.thread.join().unwrap()
    }
}

/// 원본 반영 승인에 답합니다.
async fn answer_merge(client: &mut Client, key: &str, asked: &Value, answer: &str) {
    let answered = client
        .call(
            "interventions.answer",
            json!({"idempotencyKey": key, "interventionId": asked["interventionId"],
                   "answer": {"kind": "approval", "answer": answer}}),
        )
        .await;
    assert_eq!(answered["result"]["accepted"], true, "{answered}");
}

/// `seen`과 다른 개입이 열릴 때까지 기다립니다.
async fn next_question(client: &mut Client, plan_id: &str, seen: &Value) -> Value {
    for _ in 0..200 {
        let next = question(client, plan_id).await;
        if next["interventionId"] != seen["interventionId"] {
            return next;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no new intervention after {seen}");
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=user",
            "-c",
            "user.email=user@example.invalid",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// 파일 하나를 쓰는 Task를 만들어 실행하고 완료하는 마스터 결정들입니다.
fn write_task(id: &str, file: &str, text: &str) -> [String; 3] {
    [
        format!("copy-task {id} write {file} {text}"),
        decision(
            "request_run",
            json!({"taskId": id, "taskRevision": 1, "session": {"mode": "fresh"}}),
        ),
        decision(
            "propose_completion",
            json!({"taskId": id, "taskRevision": 1, "runId": "$RUN", "artifacts": [], "summary": "done"}),
        ),
    ]
}

fn ask(text: &str) -> String {
    decision(
        "ask_user",
        json!({"question": text, "reason": "r", "options": [], "relatedTaskIds": []}),
    )
}

async fn create_plan(client: &mut Client, key: &str) -> Value {
    client
        .call(
            "plans.create",
            json!({"idempotencyKey": key, "goal": "write out.txt", "constraints": []}),
        )
        .await
}

/// 목표 하나로 Task 생성·실행·완료까지 사용자 입력 없이 이어지고, 마지막 질문의 선택으로 Plan이 끝납니다
/// (SB-29·31·32, §4.2). 거부된 결정은 이유와 함께 마스터에게 돌아갑니다.
#[tokio::test(flavor = "multi_thread")]
async fn one_goal_runs_to_completion_in_a_git_project() {
    let mut c = serve_git("api-auto", GIT_SETTINGS).await;
    c.reply([
        "I will think about it.".to_owned(),
        "copy-task w1 write out.txt hello".to_owned(),
        decision(
            "request_run",
            json!({"taskId": "w1", "taskRevision": 1, "session": {"mode": "fresh"}}),
        ),
        // 결과를 돌려보내면 사유가 다음 Worker Run에 전달됩니다.
        decision(
            "request_rework",
            json!({"taskId": "w1", "taskRevision": 1, "failedRunId": "$RUN", "reason": "use a friendlier greeting"}),
        ),
        decision(
            "request_run",
            json!({"taskId": "w1", "taskRevision": 1, "session": {"mode": "fresh"}}),
        ),
        decision(
            "propose_completion",
            json!({"taskId": "w1", "taskRevision": 1, "runId": "$RUN", "artifacts": [], "summary": "done"}),
        ),
        decision(
            "ask_user",
            json!({"question": "Finish?", "reason": "all done", "options": [], "relatedTaskIds": []}),
        ),
    ]);
    let created = create_plan(&mut c.client, "auto").await;
    let plan_id = created["result"]["planId"].as_str().unwrap().to_owned();
    // 완료된 결과를 원본에 반영할지 먼저 묻습니다. 답할 때까지 새 Turn이 없고 원본은 그대로입니다 (GIT-05).
    let merge = question(&mut c.client, &plan_id).await;
    assert_eq!(merge["kind"], "approval", "{merge}");
    assert_eq!(
        merge["summary"],
        "작업 w1의 결과를 master Branch에 반영할까요?"
    );
    assert_eq!(merge["reason"], "바뀐 파일 1개: out.txt");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(c.starts(), 8);
    assert!(!c.project.join("out.txt").exists());
    assert_eq!(git(&c.project, &["show", "telos/ws-w1:out.txt"]), "hello");
    // 결정하기 전에 바뀐 내용을 열어 볼 수 있습니다.
    let diff = c
        .client
        .call(
            "artifacts.read",
            json!({"artifact": merge["targets"][0], "offset": 0, "limit": 4096}),
        )
        .await;
    assert_eq!(diff["result"]["contentType"], "text/x-diff", "{diff}");
    answer_merge(&mut c.client, "merge", &merge, "allow").await;
    let asked = next_question(&mut c.client, &plan_id, &merge).await;
    assert_eq!(asked["summary"], "Finish?", "{asked}");
    assert_eq!(asked["options"], json!(["계획 완료"]));
    let inspect = c
        .client
        .call("plans.inspect", json!({"planId": plan_id}))
        .await;
    assert_eq!(inspect["result"]["pendingInterventions"], 1);
    assert_eq!(
        c.core.store.task("w1").unwrap().unwrap().status,
        TaskStatus::Completed
    );
    // 반영한 뒤 Task Branch는 정리합니다.
    assert_eq!(
        std::fs::read_to_string(c.project.join("out.txt"))
            .unwrap()
            .trim(),
        "hello"
    );
    assert_eq!(git(&c.project, &["branch", "--list", "telos/*"]), "");
    // Turn 일곱 번과 Worker Run 두 번입니다. 질문이 열린 동안 새 Turn이 없습니다.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(c.starts(), 9);
    let workers: Vec<bool> = c
        .fake
        .plans()
        .iter()
        .filter(|p| !p.prompt.contains("You are the master controller"))
        .map(|p| p.prompt.contains("use a friendlier greeting"))
        .collect();
    assert_eq!(workers, [false, true]);
    let retry = &c.fake.plans()[1].prompt;
    assert!(
        retry.contains("Core rejected your previous decision"),
        "{retry}"
    );
    // 마스터에게 반영 결과를 알립니다.
    let last = c.fake.plans().last().unwrap().prompt.clone();
    assert!(
        last.contains("The result of task w1 was merged into master."),
        "{last}"
    );
    assert!(
        last.contains(r#""sourceMerge":{"branch":"master","status":"merged"}"#),
        "{last}"
    );
    assert!(!last.contains("\"resultBranch\":\""), "{last}");

    let answered = c
        .client
        .call(
            "interventions.answer",
            json!({"idempotencyKey": "finish", "interventionId": asked["interventionId"],
                   "answer": {"kind": "choice", "option": "계획 완료"}}),
        )
        .await;
    assert_eq!(answered["result"]["accepted"], true, "{answered}");
    let core = c.core.clone();
    let status = || core.store.plan(&plan_id).unwrap().unwrap().value.status;
    assert_eq!(status(), PlanStatus::Completed);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(c.starts(), 9);

    // 끝낸 Plan도 메시지를 보내면 이어지고, 취소하면 Plan이 닫힙니다.
    c.reply([decision(
        "ask_user",
        json!({"question": "What next?", "reason": "r", "options": [], "relatedTaskIds": []}),
    )]);
    c.client
        .call(
            "plans.message",
            json!({"idempotencyKey": "more", "planId": plan_id, "text": "one more thing"}),
        )
        .await;
    let asked = question(&mut c.client, &plan_id).await;
    assert_eq!(asked["summary"], "What next?");
    assert_eq!(status(), PlanStatus::Active);
    c.client
        .call(
            "plans.cancel",
            json!({"idempotencyKey": "stop", "planId": plan_id, "reason": "enough"}),
        )
        .await;
    assert_eq!(status(), PlanStatus::Cancelled);
    c.server.shutdown().await.unwrap();
}

/// 권한이 없으면 Plan을 만들지 않고, 고칠 설정 항목을 알려 줍니다 (SB-30).
#[tokio::test(flavor = "multi_thread")]
async fn plan_creation_names_the_missing_permission() {
    let master = GIT_SETTINGS.replace("providers = [\"codex\"]", "providers = []");
    let worker = GIT_SETTINGS.replace("\"none\", \"git-worktree\"", "\"none\"");
    for (name, settings, role, setting, value) in [
        (
            "api-deny-master",
            master,
            "master",
            "permissions.providers",
            "codex",
        ),
        (
            "api-deny-worker",
            worker,
            "worker",
            "permissions.workspaceModes",
            "git-worktree",
        ),
    ] {
        let mut c = serve_git(name, &settings).await;
        let denied = create_plan(&mut c.client, "deny").await;
        assert_eq!(denied["error"]["code"], "forbidden", "{denied}");
        assert_eq!(
            denied["error"]["details"],
            json!({"kind": "permission", "role": role, "setting": setting, "value": value})
        );
        // `Core::new`가 넣은 Plan 하나만 있습니다.
        assert_eq!(c.core.store.plans().unwrap().len(), 1);
        assert_eq!(c.starts(), 0);
        c.server.shutdown().await.unwrap();
    }
}

/// 마스터가 계속 진전을 내지 못하면 멈추고 사용자에게 이유를 묻습니다. 답하면 이어집니다.
#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_master_stops_and_asks_the_user() {
    let mut c = serve_git("api-stuck", GIT_SETTINGS).await;
    let created = create_plan(&mut c.client, "stuck").await;
    let plan_id = created["result"]["planId"].as_str().unwrap().to_owned();
    // 답이 비어 있어 결정을 읽지 못하는 Turn이 이어집니다.
    let asked = question(&mut c.client, &plan_id).await;
    assert_eq!(asked["options"], json!(["계속"]), "{asked}");
    assert!(
        asked["reason"]
            .as_str()
            .unwrap()
            .contains("no JSON decision"),
        "{asked}"
    );
    assert_eq!(c.starts(), 3);
    c.reply([decision(
        "ask_user",
        json!({"question": "Which file?", "reason": "r", "options": [], "relatedTaskIds": []}),
    )]);
    c.client
        .call(
            "interventions.answer",
            json!({"idempotencyKey": "go", "interventionId": asked["interventionId"],
                   "answer": {"kind": "choice", "option": "계속"}}),
        )
        .await;
    let asked = question(&mut c.client, &plan_id).await;
    assert_eq!(asked["summary"], "Which file?");
    assert_eq!(c.starts(), 4);
    c.server.shutdown().await.unwrap();
}

/// 실행 시간 상한을 넘긴 Worker를 Core가 멈추고, 그 결과로 다음 Turn을 이어 갑니다 (§13.2).
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_over_its_time_limit_does_not_hold_the_plan() {
    let settings = format!(
        "{GIT_SETTINGS}\n[[budgetProfiles]]\nid = \"default\"\nrunTimeoutSecs = 1\nwaitTimeoutSecs = 60\n\
         requireExactCost = false\nmasterReserveTasks = 0\n[budgetProfiles.limits]\nproviderConcurrency = 1\n\
         maxDelegationDepth = 3\nmaxPlanTasks = 32\nexecutionRetryLimit = 0\nreworkLimit = 2\n"
    );
    let mut c = serve_git("api-timeout", &settings).await;
    c.reply([
        "copy-task w1 hold".to_owned(),
        decision(
            "request_run",
            json!({"taskId": "w1", "taskRevision": 1, "session": {"mode": "fresh"}}),
        ),
        decision(
            "ask_user",
            json!({"question": "It timed out.", "reason": "r", "options": [], "relatedTaskIds": []}),
        ),
    ]);
    let created = create_plan(&mut c.client, "timeout").await;
    let plan_id = created["result"]["planId"].as_str().unwrap().to_owned();
    let asked = question(&mut c.client, &plan_id).await;
    assert_eq!(asked["summary"], "It timed out.");
    let run = c.core.store.task_runs("w1").unwrap().pop().unwrap();
    assert_eq!(
        run.failure_reason.as_deref(),
        Some("the run exceeded its time limit")
    );
    assert!(
        c.fake
            .plans()
            .last()
            .unwrap()
            .prompt
            .contains(r#""failureReason":"the run exceeded its time limit""#)
    );
    assert_eq!(
        c.core.store.task("w1").unwrap().unwrap().status,
        TaskStatus::Failed
    );
    c.server.shutdown().await.unwrap();
}

/// 사용자가 풀 수 있는 이유로 반영하지 못하면 이유를 적어 다시 묻고, 반영한 파일은 다음 Task가 봅니다.
/// 거부하면 원본은 그대로이고 결과는 Task Branch에 남습니다 (GIT-03·05, SB-33).
#[tokio::test(flavor = "multi_thread")]
async fn approved_results_reach_the_source_branch_and_the_next_task() {
    let mut c = serve_git("api-merge", GIT_SETTINGS).await;
    let watch = watch_merge_offers(&c.core);
    c.reply(write_task("w1", "first.txt", "one"));
    c.reply(write_task("w2", "second.txt", "two"));
    c.reply([ask("What next?")]);
    let created = create_plan(&mut c.client, "merge").await;
    let plan_id = created["result"]["planId"].as_str().unwrap().to_owned();
    let first = question(&mut c.client, &plan_id).await;

    // 커밋하지 않은 사용자 변경이 있으면 반영하지 않습니다.
    let before = git(&c.project, &["rev-parse", "HEAD"]);
    let readme = std::fs::read_to_string(c.project.join("README.md")).unwrap();
    std::fs::write(c.project.join("README.md"), "user edit\n").unwrap();
    answer_merge(&mut c.client, "dirty", &first, "allow").await;
    let again = next_question(&mut c.client, &plan_id, &first).await;
    assert!(
        again["reason"]
            .as_str()
            .unwrap()
            .starts_with("커밋하지 않은 변경이 있거나"),
        "{again}"
    );
    assert_eq!(git(&c.project, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        std::fs::read_to_string(c.project.join("README.md")).unwrap(),
        "user edit\n"
    );
    // 이미 쓴 승인은 다시 쓸 수 없습니다.
    let reused = c
        .client
        .call(
            "interventions.answer",
            json!({"idempotencyKey": "reuse", "interventionId": first["interventionId"],
                   "answer": {"kind": "approval", "answer": "allow"}}),
        )
        .await;
    assert_eq!(reused["error"]["code"], "conflict", "{reused}");

    // 승인을 요청한 뒤 설정이 바뀌면 그 승인으로 반영하지 않습니다 (§11.2).
    std::fs::write(c.project.join("README.md"), readme).unwrap();
    support::write(
        &telos_core::config::user_config_path(&c._dir.root.join("host")),
        &GIT_SETTINGS.replace("models = [\"light\"]", "models = [\"light\", \"other\"]"),
    );
    answer_merge(&mut c.client, "policy", &again, "allow").await;
    let third = next_question(&mut c.client, &plan_id, &again).await;
    assert!(
        third["reason"].as_str().unwrap().contains("설정이 바뀌어"),
        "{third}"
    );
    assert_eq!(git(&c.project, &["rev-parse", "HEAD"]), before);

    answer_merge(&mut c.client, "clean", &third, "allow").await;
    let second = next_question(&mut c.client, &plan_id, &third).await;
    assert_eq!(
        second["summary"],
        "작업 w2의 결과를 master Branch에 반영할까요?"
    );
    assert!(c.project.join("first.txt").is_file());
    // 두 번째 Task는 첫 번째 결과에서 시작했습니다.
    assert_eq!(git(&c.project, &["show", "telos/ws-w2:first.txt"]), "one");

    answer_merge(&mut c.client, "deny", &second, "deny").await;
    let asked = next_question(&mut c.client, &plan_id, &second).await;
    assert_eq!(asked["summary"], "What next?", "{asked}");
    assert!(!c.project.join("second.txt").exists());
    assert_eq!(git(&c.project, &["show", "telos/ws-w2:second.txt"]), "two");
    let last = c.fake.plans().last().unwrap().prompt.clone();
    assert!(last.contains("into master was declined"), "{last}");
    assert!(last.contains("\"resultBranch\":\"telos/ws-w2\""), "{last}");
    c.server.shutdown().await.unwrap();
    assert_eq!(
        watch.finish(),
        0,
        "a merge approval was visible without its description"
    );
}

/// 정책이 허용하면 마스터가 반영을 결정합니다. 충돌하면 원본을 바꾸지 않고 파일 이름을 마스터에게 알립니다.
#[tokio::test(flavor = "multi_thread")]
async fn a_master_may_merge_when_the_policy_allows_it_and_learns_about_conflicts() {
    let settings = GIT_SETTINGS.replace(
        "masterApprovableActions = []",
        "masterApprovableActions = [\"git-merge\"]",
    );
    let mut c = serve_git("api-merge-master", &settings).await;
    c.reply(write_task("w1", "out.txt", "task"));
    c.reply([ask("Ready?")]);
    let created = create_plan(&mut c.client, "delegated").await;
    let plan_id = created["result"]["planId"].as_str().unwrap().to_owned();
    // 승인이 먼저 열리고, 마스터 Turn도 이어집니다.
    let mut listed = Value::Null;
    for _ in 0..200 {
        listed = c
            .client
            .call("interventions.list", json!({"planId": plan_id}))
            .await["result"]["interventions"]
            .clone();
        if listed.as_array().is_some_and(|items| items.len() == 2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(listed[0]["summary"], "Ready?", "{listed}");

    // 그 사이에 사용자가 같은 파일을 커밋했습니다.
    std::fs::write(c.project.join("out.txt"), "user\n").unwrap();
    git(&c.project, &["add", "out.txt"]);
    git(&c.project, &["commit", "-qm", "user change"]);
    let before = git(&c.project, &["rev-parse", "HEAD"]);
    let allow = || {
        decision(
            "answer_action",
            json!({"requestId": "$REQUEST", "answer": "allow"}),
        )
    };
    c.reply([allow()]);
    c.reply(write_task("w2", "other.txt", "fine"));
    c.reply([allow(), ask("Done?")]);
    c.client
        .call(
            "interventions.answer",
            json!({"idempotencyKey": "go", "interventionId": listed[0]["interventionId"],
                   "answer": {"kind": "text", "text": "yes"}}),
        )
        .await;
    let mut asked = Value::Null;
    for _ in 0..200 {
        asked = question(&mut c.client, &plan_id).await;
        if asked["summary"] == "Done?" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(asked["summary"], "Done?", "{asked}");
    let prompts: Vec<String> = c.fake.plans().iter().map(|p| p.prompt.clone()).collect();
    assert!(
        prompts
            .iter()
            .any(|p| p.contains("The result of task w1 conflicts with master in out.txt")),
        "{prompts:?}"
    );
    assert_eq!(
        std::fs::read_to_string(c.project.join("out.txt")).unwrap(),
        "user\n"
    );
    assert_eq!(git(&c.project, &["show", "telos/ws-w1:out.txt"]), "task");
    // 충돌하지 않은 w2만 들어갔습니다.
    assert!(c.project.join("other.txt").is_file());
    assert_eq!(git(&c.project, &["rev-parse", "HEAD^1"]), before);
    assert_eq!(git(&c.project, &["status", "--porcelain"]), "");
    c.server.shutdown().await.unwrap();
}

/// 답한 뒤 Core가 멈춰도 다시 시작할 때 이어서 처리합니다. 끝났는지 모르는 반영은 다시 묻습니다 (§14.3).
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_finishes_or_asks_again_about_an_answered_merge() {
    use telos_core::validation::ApprovalService;
    use telos_schema::{ApprovalActor, ApprovalAnswer};
    let mut c = serve_git("api-merge-restart", GIT_SETTINGS).await;
    c.reply(write_task("w1", "out.txt", "hello"));
    let created = create_plan(&mut c.client, "restart").await;
    let plan_id = created["result"]["planId"].as_str().unwrap().to_owned();
    let asked = question(&mut c.client, &plan_id).await;
    let first = asked["interventionId"].as_str().unwrap().to_owned();
    // 자동 진행이 멈춘 상태를 만듭니다.
    c.server.shutdown().await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    // 소비까지 하고 멈춘 승인: 원본에 없으므로 다시 묻습니다.
    let approvals = &c.core.approvals;
    let granted = approvals
        .decide(&first, ApprovalActor::User, ApprovalAnswer::Allow)
        .await
        .unwrap();
    assert!(
        approvals
            .consume(&first, &granted.targets, granted.action.as_ref())
            .await
            .unwrap()
    );
    c.core.recover().await.unwrap();
    assert!(!c.project.join("out.txt").exists());
    let pending = c.core.merges.pending(&plan_id).unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].1.reason().contains("Core가 멈췄습니다"));

    // 허용만 저장하고 멈춘 승인: 이어서 반영합니다. 답하지 않은 승인은 재시작해도 남습니다.
    let second = pending[0].0.approval_id.clone();
    c.core.recover().await.unwrap();
    assert_eq!(c.core.merges.pending(&plan_id).unwrap().len(), 1);
    // 답한 뒤 반영을 끝내기 전에는 새 마스터 Turn을 시작하지 않습니다. 다음 Task가 반영된 파일에서 시작해야 합니다.
    let plan = telos_core::master::PlanController::open(
        c.core.plan_deps(),
        telos_core::integration::plan_settings(
            c.core.settings.as_ref(),
            &c.project,
            fixtures::PROJECT_ID,
            HOST,
        ),
        &plan_id,
    )
    .unwrap();
    assert!(!plan.view().await.unwrap().open);
    approvals
        .decide(&second, ApprovalActor::User, ApprovalAnswer::Allow)
        .await
        .unwrap();
    assert!(!plan.view().await.unwrap().open);
    c.core.recover().await.unwrap();
    assert!(plan.view().await.unwrap().open);
    assert!(c.project.join("out.txt").is_file());
    let head = git(&c.project, &["rev-parse", "HEAD"]);
    let outcome = c.core.merges.outcome(&second).unwrap().unwrap();
    assert_eq!(outcome.merge_commit.as_deref(), Some(head.as_str()));
    // 이미 처리한 승인은 다시 처리하지 않습니다.
    c.core.recover().await.unwrap();
    assert_eq!(git(&c.project, &["rev-parse", "HEAD"]), head);
}
