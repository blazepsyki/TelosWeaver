//! `telos-weaver task-mcp`: Provider가 띄우는 stdio MCP 서버입니다 (PH1-MCP, Spec §9.2, H0 D4).
//!
//! 환경 변수 [`TASK_MCP_CREDENTIAL_FILE_ENV`]의 자격 파일을 읽어 Local API에 Run 범위로 연결하고, MCP `tools/call`을
//! `tasks.tool`로 중계합니다. 도구 목록과 입력 Schema는 공통 계약(`Mcp*Input`)에서 만듭니다.
//! 자격 원문은 출력·오류에 넣지 않습니다. Core 연결이 끊기면 도구 호출은 오류로 답하고, stdin이 닫히면 끝납니다.
use std::time::Duration;

use serde_json::{Value, json};
use telos_schema::{TASK_MCP_CREDENTIAL_FILE_ENV, TaskTool};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use super::TaskMcpCredential;

#[cfg(windows)]
type Stream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
type Stream = tokio::net::UnixStream;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

const TOOLS: [(TaskTool, &str, &str, &str); 6] = [
    (
        TaskTool::DelegateTask,
        "delegate_task",
        "McpDelegateTaskInput",
        "Register a bounded child task for another agent. Returns the child task ID. Permissions and budget come from your own scope.",
    ),
    (
        TaskTool::GetTaskResult,
        "get_task_result",
        "McpGetTaskResultInput",
        "Read the status, pinned result and validations of a task in this plan.",
    ),
    (
        TaskTool::ListTasks,
        "list_tasks",
        "McpListTasksInput",
        "List tasks in this plan, optionally by parent task and status.",
    ),
    (
        TaskTool::CancelTask,
        "cancel_task",
        "McpCancelTaskInput",
        "Request cancellation of a child task you delegated. Acceptance is not the same as stopping.",
    ),
    (
        TaskTool::GetAgentStatus,
        "get_agent_status",
        "McpGetAgentStatusInput",
        "Show detected agent providers, versions and capabilities on this host.",
    ),
    (
        TaskTool::ReportTaskResult,
        "report_task_result",
        "McpReportTaskResultInput",
        "Report your task outputs (workspace files or inline text), a summary and unresolved items.",
    ),
];

fn input_schema(name: &str) -> Value {
    telos_schema::json_schemas()
        .into_iter()
        .find(|(n, _)| *n == name)
        .and_then(|(_, schema)| serde_json::to_value(schema).ok())
        .unwrap_or_else(|| json!({"type": "object"}))
}

struct Core {
    read: BufReader<tokio::io::ReadHalf<Stream>>,
    write: tokio::io::WriteHalf<Stream>,
    version: String,
    next: u64,
}

impl Core {
    async fn connect(credential: &TaskMcpCredential) -> std::io::Result<Self> {
        #[cfg(windows)]
        let stream = {
            let mut tries = 0;
            loop {
                match tokio::net::windows::named_pipe::ClientOptions::new()
                    .open(&credential.endpoint)
                {
                    Ok(stream) => break stream,
                    // ERROR_PIPE_BUSY
                    Err(e) if e.raw_os_error() == Some(231) && tries < 200 => {
                        tries += 1;
                        tokio::time::sleep(Duration::from_millis(10)).await
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        #[cfg(unix)]
        let stream = tokio::net::UnixStream::connect(&credential.endpoint).await?;
        let (read, write) = tokio::io::split(stream);
        let mut core = Self {
            read: BufReader::new(read),
            write,
            version: credential.protocol_version.clone(),
            next: 0,
        };
        let hello = core
            .call(
                "core.hello",
                json!({"clientName": "telos-task-mcp", "clientVersion": env!("CARGO_PKG_VERSION"), "token": credential.token}),
            )
            .await?;
        if hello.get("result").is_none() {
            return Err(std::io::Error::other("core rejected the task credential"));
        }
        Ok(core)
    }

    async fn call(&mut self, method: &str, params: Value) -> std::io::Result<Value> {
        self.next += 1;
        let id = format!("mcp-{}", self.next);
        let frame = json!({"protocolVersion": self.version, "requestId": id, "method": method, "params": params});
        let mut line = serde_json::to_string(&frame).map_err(std::io::Error::other)?;
        line.push('\n');
        self.write.write_all(line.as_bytes()).await?;
        loop {
            let mut response = String::new();
            let read = tokio::time::timeout(CALL_TIMEOUT, self.read.read_line(&mut response))
                .await
                .map_err(|_| std::io::Error::other("core did not answer in time"))??;
            if read == 0 {
                return Err(std::io::Error::other("core closed the connection"));
            }
            let value: Value = serde_json::from_str(&response).map_err(std::io::Error::other)?;
            if value.get("requestId").and_then(Value::as_str) == Some(id.as_str()) {
                return Ok(value);
            }
        }
    }
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

async fn handle(
    core: &mut Option<Core>,
    method: &str,
    params: &Value,
) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(MCP_PROTOCOL_VERSION),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "telos-task-mcp", "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": TOOLS.iter().map(|(_, name, schema, description)| json!({
                "name": name,
                "description": description,
                "inputSchema": input_schema(schema),
            })).collect::<Vec<_>>()
        })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some((tool, ..)) = TOOLS.iter().find(|(_, n, ..)| *n == name) else {
                return Err((-32602, format!("unknown tool: {name}")));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let Some(connection) = core.as_mut() else {
                return Ok(text_result(
                    "TelosWeaver core is not reachable".into(),
                    true,
                ));
            };
            match connection
                .call("tasks.tool", json!({"tool": tool, "input": arguments}))
                .await
            {
                Ok(response) => match (response.get("result"), response.get("error")) {
                    (Some(result), _) => Ok(text_result(result.to_string(), false)),
                    (_, Some(error)) => {
                        let detail = error.get("details").unwrap_or(error);
                        Ok(text_result(detail.to_string(), true))
                    }
                    _ => Ok(text_result("invalid core response".into(), true)),
                },
                Err(e) => {
                    *core = None;
                    Ok(text_result(
                        format!("TelosWeaver core connection failed: {e}"),
                        true,
                    ))
                }
            }
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    }
}

/// MCP 메시지를 처리합니다. 시험이 stdin·stdout 대신 다른 스트림을 줄 수 있습니다.
pub async fn serve<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
    credential: Option<TaskMcpCredential>,
    mut input: R,
    mut output: W,
) -> std::io::Result<()> {
    let mut core = match &credential {
        Some(credential) => Core::connect(credential).await.ok(),
        None => None,
    };
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        // `id`가 없으면 알림입니다. 응답하지 않습니다.
        let (Some(id), Some(method)) = (
            message.get("id"),
            message.get("method").and_then(Value::as_str),
        ) else {
            continue;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let reply = match handle(&mut core, method, &params).await {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, text)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}})
            }
        };
        let mut text = serde_json::to_string(&reply).map_err(std::io::Error::other)?;
        text.push('\n');
        output.write_all(text.as_bytes()).await?;
        output.flush().await?;
    }
}

/// 자격 파일을 읽습니다. 없거나 읽을 수 없으면 `None`이며, 이때 도구 호출은 오류로 답합니다.
pub fn read_credential() -> Option<TaskMcpCredential> {
    let path = std::env::var_os(TASK_MCP_CREDENTIAL_FILE_ENV)?;
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// `telos-weaver task-mcp` 진입점입니다.
pub async fn run() -> std::io::Result<()> {
    serve(
        read_credential(),
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
    )
    .await
}
