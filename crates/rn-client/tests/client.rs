//! `telos-rn-client`를 스크립트한 가짜 RN(실제 Pipe/Socket)에 붙여 시험합니다 (PH0-RN-07).
//! 실제 RN Fork Daemon과의 왕복은 `telos-core`의 `phase0_rn` 실환경 시험이 합니다.

use std::{
    fs,
    path::PathBuf,
    process::{Child, Command},
    time::{Duration, SystemTime},
};
use telos_schema::{
    ArtifactVersionRef, DeliveryReceiptStatus, api::RnSendParams, rn::SessionQuery,
};

use serde_json::{Value, json};
use telos_rn_client::{
    ClientError, ClientOptions, RN_PROTOCOL_VERSION, RnClient, RnErrorCode, RnEventKind,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[cfg(windows)]
type Server = tokio::net::windows::named_pipe::NamedPipeServer;
#[cfg(unix)]
type Server = tokio::net::UnixStream;

/// 가짜 RN 하나: 상태 디렉터리(`rpc.json`·`rpc-token`)와 연결을 받는 Task.
struct Fake {
    home: PathBuf,
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn unique(what: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "telos-rn-client-{what}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// 연결 하나를 받아 `script`에 넘기는 가짜 RN. `pid`는 `rpc.json`에 적을 값입니다.
async fn fake<F, Fut>(pid: u32, script: F) -> Fake
where
    F: FnOnce(Server) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send,
{
    let home = std::env::temp_dir().join(unique("home"));
    std::fs::create_dir_all(&home).unwrap();
    #[cfg(windows)]
    let (endpoint, listener) = {
        let name = format!(r"\\.\pipe\{}", unique("pipe"));
        let server = tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(true)
            .create(&name)
            .unwrap();
        (name, server)
    };
    #[cfg(unix)]
    let (endpoint, listener) = {
        let path = home.join("rpc.sock");
        (
            path.display().to_string(),
            tokio::net::UnixListener::bind(&path).unwrap(),
        )
    };
    std::fs::write(home.join("rpc-token"), TOKEN).unwrap();
    std::fs::write(
        home.join("rpc.json"),
        json!({"endpoint": endpoint, "rpcVersion": "0.1", "pid": pid}).to_string(),
    )
    .unwrap();
    tokio::spawn(async move {
        #[cfg(windows)]
        let conn = {
            listener.connect().await.unwrap();
            listener
        };
        #[cfg(unix)]
        let conn = listener.accept().await.unwrap().0;
        script(conn).await;
    });
    Fake { home }
}

/// 가짜 RN 쪽에서 요청을 읽고 답하는 도구.
struct Peer {
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<Server>>>,
    wr: tokio::io::WriteHalf<Server>,
}

impl Peer {
    fn new(conn: Server) -> Self {
        let (rd, wr) = tokio::io::split(conn);
        Peer {
            lines: BufReader::new(rd).lines(),
            wr,
        }
    }

    async fn request(&mut self) -> Value {
        serde_json::from_str(&self.lines.next_line().await.unwrap().unwrap()).unwrap()
    }

    async fn write(&mut self, frames: &[Value]) {
        let text: String = frames.iter().map(|f| format!("{f}\n")).collect();
        self.wr.write_all(text.as_bytes()).await.unwrap();
    }

    async fn ok(&mut self, id: &Value, result: Value) {
        self.write(&[
            json!({"protocolVersion": RN_PROTOCOL_VERSION, "requestId": id, "result": result}),
        ])
        .await;
    }

    /// `rn.hello`에 답합니다.
    async fn hello(&mut self) {
        let r = self.request().await;
        assert_eq!(r["method"], "rn.hello");
        assert_eq!(r["params"]["token"], TOKEN);
        let endpoint = json!({"hostId": "h", "provider": "telosweaver", "nativeSessionId": "core", "fingerprint": "f"});
        self.ok(
            &r["requestId"],
            json!({"rpcVersion": "0.1", "hostId": "h", "connectionId": "c1", "endpoint": endpoint}),
        )
        .await;
    }
}

fn options() -> ClientOptions {
    ClientOptions {
        request_timeout: Duration::from_millis(500),
        ..ClientOptions::default()
    }
}

#[tokio::test]
async fn it_says_hello_with_the_token_and_maps_refusals() {
    let rn = fake(std::process::id(), |conn| async move {
        let mut p = Peer::new(conn);
        p.hello().await;
        let r = p.request().await;
        assert_eq!(r["method"], "health.get");
        p.ok(&r["requestId"], json!({"status": "ok", "rpcVersion": "0.1", "upstreamCommit": "u", "forkCommit": "f", "hostId": "h"}))
            .await;
        let r = p.request().await;
        assert_eq!((r["method"].as_str(), r["params"]["messageId"].as_str()), (Some("messages.status"), Some("m-9")));
        p.write(&[json!({"protocolVersion": "0.1", "requestId": r["requestId"],
                          "error": {"code": "not_found", "message": "no message m-9 here"}})])
            .await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    })
    .await;
    let c = RnClient::connect(&rn.home, &options()).await.unwrap();
    assert_eq!(
        (
            c.hello().host_id.as_str(),
            c.hello().endpoint.provider.as_str()
        ),
        ("h", "telosweaver")
    );
    assert_eq!(c.health().await.unwrap().fork_commit, "f");
    match c.status("m-9").await {
        Err(ClientError::Rejected(e)) => assert_eq!(e.code, RnErrorCode::NotFound),
        other => panic!("{:?}", other.map(|_| ())),
    }
}

#[tokio::test]
async fn a_slow_answer_times_out_and_the_connection_carries_on() {
    let rn = fake(std::process::id(), |conn| async move {
        let mut p = Peer::new(conn);
        p.hello().await;
        let slow = p.request().await;
        let next = p.request().await;
        // The late answer to the first, then the second's.
        p.ok(&slow["requestId"], json!({"status": "ok", "rpcVersion": "0.1", "upstreamCommit": "late", "forkCommit": "x", "hostId": "h"}))
            .await;
        p.ok(&next["requestId"], json!([])).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    })
    .await;
    let c = RnClient::connect(&rn.home, &options()).await.unwrap();
    assert_eq!(c.health().await.unwrap_err(), ClientError::Timeout);
    assert!(c.providers().await.unwrap().is_empty());
    assert!(!c.is_closed());
}

#[tokio::test]
async fn events_in_the_same_chunk_as_the_subscribe_answer_reach_the_subscription() {
    let rn = fake(std::process::id(), |conn| async move {
        let mut p = Peer::new(conn);
        p.hello().await;
        let r = p.request().await;
        assert_eq!(r["method"], "messages.subscribe");
        assert_eq!(r["params"]["cursor"], "7:3");
        let event = |seq: u64, sub: &str| {
            json!({"protocolVersion": "0.1", "method": "messages.event", "params": {"subscriptionId": sub,
                   "event": {"cursor": format!("7:{seq}"), "sequence": seq, "kind": "receipt", "payload": {}}}})
        };
        // One write: the answer, its replay, and an event of another subscription in between.
        p.write(&[
            json!({"protocolVersion": "0.1", "requestId": r["requestId"], "result": {"subscriptionId": "s1"}}),
            event(4, "s1"),
            event(5, "other"),
            event(6, "s1"),
        ])
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        // Then it goes away.
    })
    .await;
    let c = RnClient::connect(&rn.home, &options()).await.unwrap();
    let mut sub = c.subscribe(Some("7:3".into())).await.unwrap();
    assert_eq!(sub.id, "s1");
    let first = sub.next().await.unwrap();
    assert_eq!((first.sequence, first.kind), (4, RnEventKind::Receipt));
    assert_eq!(sub.next().await.unwrap().sequence, 6);
    // Its connection closed: the subscription ends, and so does the client.
    assert!(sub.next().await.is_none());
    assert!(c.is_closed());
    assert_eq!(c.health().await.unwrap_err(), ClientError::Closed);
}

#[tokio::test]
async fn a_frame_over_the_limit_or_out_of_contract_closes_the_connection() {
    let rn = fake(std::process::id(), |conn| async move {
        let mut p = Peer::new(conn);
        p.hello().await;
        let _ = p.request().await;
        p.wr.write_all(&vec![b'a'; telos_schema::api::MAX_FRAME_BYTES + 1])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
    })
    .await;
    let c = RnClient::connect(&rn.home, &options()).await.unwrap();
    // The waiting request hears why; later ones that it is closed.
    assert_eq!(
        c.health().await.unwrap_err(),
        ClientError::Protocol("a frame over the limit".into())
    );
    assert!(c.is_closed());
    assert_eq!(c.providers().await.unwrap_err(), ClientError::Closed);
}

#[tokio::test]
async fn no_rn_or_one_whose_pipe_isnt_the_engines_is_unavailable() {
    let empty = std::env::temp_dir().join(unique("empty"));
    std::fs::create_dir_all(&empty).unwrap();
    assert!(matches!(
        RnClient::connect(&empty, &options()).await,
        Err(ClientError::Unavailable(_))
    ));
    // Retries a few times, then says why.
    let started = tokio::time::Instant::now();
    assert!(matches!(
        RnClient::connect_retrying(&empty, &options(), 3).await,
        Err(ClientError::Unavailable(_))
    ));
    assert!(started.elapsed() >= Duration::from_millis(750));
    let _ = std::fs::remove_dir_all(&empty);
    // A token that isn't one.
    let rn = fake(std::process::id(), |_| async {}).await;
    std::fs::write(rn.home.join("rpc-token"), "nope").unwrap();
    assert!(matches!(
        RnClient::connect(&rn.home, &options()).await,
        Err(ClientError::Unavailable(_))
    ));
    #[cfg(windows)]
    {
        // Someone else's pipe under that name (`rpc.json` names another process).
        let rn = fake(1, |_| async {
            tokio::time::sleep(Duration::from_secs(2)).await
        })
        .await;
        match RnClient::connect(&rn.home, &options()).await {
            Err(ClientError::Unavailable(why)) => {
                assert!(why.contains("not held by the RN"), "{why}")
            }
            other => panic!("{:?}", other.map(|_| ())),
        }
    }
}

#[tokio::test]
async fn a_refused_hello_is_not_retried() {
    let rn = fake(std::process::id(), |conn| async move {
        let mut p = Peer::new(conn);
        let r = p.request().await;
        p.write(&[json!({"protocolVersion": "0.1", "requestId": r["requestId"],
                          "error": {"code": "unauthenticated", "message": "the token isn't this engine's"}})])
            .await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    })
    .await;
    match RnClient::connect_retrying(&rn.home, &options(), 5).await {
        Err(ClientError::Rejected(e)) => assert_eq!(e.code, RnErrorCode::Unauthenticated),
        other => panic!("{:?}", other.map(|_| ())),
    }
}

// §12.1/12.3 RN-02, COMM-08, SAFE-12. Keep diagnostics independent of
// the error text returned by the peer, which may contain secrets.
#[tokio::test]
async fn incompatible_or_degraded_health_never_reports_available() {
    for (version, host, state) in [
        ("9.9", "h", "ok"),
        ("0.1", "other", "ok"),
        ("0.1", "h", "degraded"),
    ] {
        let rn = fake(std::process::id(), move |conn| async move {
            let mut peer = Peer::new(conn);
            peer.hello().await;
            let req = peer.request().await;
            peer.ok(
                &req["requestId"],
                json!({"status":state, "hostId":host, "rpcVersion":version,
                "forkCommit":"fork","upstreamCommit":"upstream"}),
            )
            .await;
            tokio::time::sleep(Duration::from_secs(1)).await;
        })
        .await;
        let c = RnClient::connect(&rn.home, &options()).await.unwrap();
        let status = c.rn_status().await;
        assert!(!status.available && status.message.is_some());
        assert_eq!(status.health.is_some(), state == "degraded");
    }
    let rn = fake(std::process::id(), |_| async {}).await;
    fs::write(
        rn.home.join("rpc.json"),
        json!({"endpoint":"invalid","pid":1,"rpcVersion":"9.9"}).to_string(),
    )
    .unwrap();
    let err = RnClient::connect(&rn.home, &options()).await.err().unwrap();
    assert!(matches!(err, ClientError::Protocol(_)));
    assert!(!err.degraded_status().available);
    assert!(
        !ClientError::Unavailable(TOKEN.into())
            .degraded_status()
            .message
            .unwrap()
            .contains(TOKEN)
    );
}

fn artifact(version: usize) -> ArtifactVersionRef {
    ArtifactVersionRef {
        artifact_id: "review-report".into(),
        version_id: format!("v{version}"),
    }
}

// §10, §12.2 RN-03, COMM-07/10, SAFE-11/14. Even an approval-shaped string is inert
// text. Correlate the receipt to the envelope as well as the RPC response.
#[tokio::test]
async fn controlled_envelope_pins_expiry_sender_and_receipt_id() {
    let rn = fake(std::process::id(), |conn| async move {
        let mut peer = Peer::new(conn);
        peer.hello().await;
        let health = peer.request().await;
        peer.ok(
            &health["requestId"],
            json!({"status":"ok", "hostId":"h", "rpcVersion":"0.1",
            "forkCommit":"fork","upstreamCommit":"upstream"}),
        )
        .await;
        let send = peer.request().await;
        assert_eq!(send["method"], "messages.send");
        let env = &send["params"];
        assert_eq!(env["sender"]["provider"], "telosweaver");
        assert_eq!(env["sender"]["fingerprint"], "f");
        assert_eq!(env["recipient"]["fingerprint"], "target");
        assert_eq!(env["tier"], "pull");
        assert_eq!(env["correlationId"], env["messageId"]);
        assert_eq!(env["bodyType"], "text");
        assert_eq!(
            env["artifacts"],
            json!((1..=16).map(artifact).collect::<Vec<_>>())
        );
        assert_eq!(env["body"], r#"{"allow":true}"#);
        assert_eq!(env["expiresAt"], "2024-02-29T00:00:00.123Z");
        assert!(env.get("runId").is_none() && env.get("taskId").is_none());
        peer.ok(
            &send["requestId"],
            json!({"messageId":"wrong","status":"delivered","updatedAt":"2024-02-28T23:59:59Z"}),
        )
        .await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    })
    .await;
    let client = RnClient::connect(&rn.home, &options()).await.unwrap();
    let mut endpoint = client.hello().endpoint.clone();
    endpoint.provider = "cli".into();
    endpoint.fingerprint = "target".into();
    let mut p = RnSendParams {
        endpoint,
        idempotency_key: "key".into(),
        text: r#"{"allow":true}"#.into(),
        ttl_secs: 1,
        artifacts: (1..=17).map(artifact).collect(),
    };
    let time = SystemTime::UNIX_EPOCH + Duration::from_millis(1_709_164_799_123);
    assert!(matches!(
        client.rn_send(&p, time).await,
        Err(ClientError::Rejected(e)) if e.code == RnErrorCode::InvalidParams
    ));
    p.artifacts.pop();
    assert!(matches!(
        client.rn_send(&p, time).await,
        Err(ClientError::Protocol(_))
    ));
}

fn isolated() -> Fake {
    let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target")
        .join(unique("isolated"));
    fs::create_dir(&home).unwrap();
    Fake { home }
}

impl Fake {
    fn command(&self) -> Command {
        let exe =
            PathBuf::from(std::env::var_os("TELOS_RN_EXECUTABLE").expect("TELOS_RN_EXECUTABLE"));
        assert!(exe.is_absolute() && exe.is_file());
        let mut cmd = Command::new(exe);
        cmd.current_dir(&self.home).env_clear();
        for key in ["SystemRoot", "WINDIR", "COMSPEC"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        for key in [
            "USERPROFILE",
            "HOME",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "TMPDIR",
        ] {
            cmd.env(key, &self.home);
        }
        cmd.env("PATH", &self.home)
            .env("USER", "test")
            .env("USERNAME", "test")
            .env("TELOS_RN_HOME", self.home.join("state"))
            .env("TELOS_RN_HOST_ID", "test-host");
        cmd
    }

    fn cli(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().unwrap();
        assert!(output.status.success(), "{args:?} {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
}

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// §10, §12.1/12.2 RN-02/03, SAFE-11/12/14, COMM-03/07/08/10. Only a local CLI mailbox.
#[tokio::test]
#[ignore = "requires a built TELOS_RN_EXECUTABLE"]
async fn controlled_send_replay_expiry_and_disconnect() {
    let rn = isolated();
    let daemon = Daemon(rn.command().arg("daemon").spawn().unwrap());
    let home = rn.home.join("state");
    let client = RnClient::connect_retrying(&home, &ClientOptions::default(), 6)
        .await
        .unwrap();
    assert!(client.rn_status().await.available);
    assert_eq!(client.hello().host_id, "test-host");
    let listen = ["listen", "--as", "review", "--wait", "0"];
    rn.cli(&listen);
    let found = client
        .discover(&SessionQuery {
            provider: Some("cli".into()),
            host_id: None,
            workspace: None,
        })
        .await
        .unwrap();
    let mailbox = found
        .into_iter()
        .find(|s| s.endpoint.native_session_id == "review")
        .unwrap();
    assert!(mailbox.attached);
    let admitted = SystemTime::now();
    let mut p = RnSendParams {
        endpoint: mailbox.endpoint,
        idempotency_key: "key/".repeat(64),
        text: "controlled-body".into(),
        ttl_secs: 60,
        artifacts: vec![artifact(1)],
    };
    let first = client.rn_send(&p, admitted).await.unwrap();
    let original_request = p.clone();
    assert_eq!(
        first.receipt.as_ref().unwrap().status,
        DeliveryReceiptStatus::Queued
    );
    assert_eq!(client.rn_send(&p, admitted).await.unwrap(), first);
    let rejected = |e| match e {
        ClientError::Rejected(e) => e.code,
        other => panic!("{other}"),
    };
    p.artifacts[0] = artifact(2);
    assert_eq!(
        rejected(client.rn_send(&p, admitted).await.unwrap_err()),
        RnErrorCode::IdempotencyConflict
    );
    p.artifacts[0] = artifact(1);
    p.text.push('!');
    assert_eq!(
        rejected(client.rn_send(&p, admitted).await.unwrap_err()),
        RnErrorCode::IdempotencyConflict
    );
    let shown = rn.cli(&listen);
    assert_eq!(shown.matches("controlled-body").count(), 1);
    assert_eq!(
        shown
            .lines()
            .filter(|line| line.starts_with("artifact "))
            .collect::<Vec<_>>(),
        ["artifact review-report@v1"]
    );
    assert!(!rn.cli(&listen).contains("review-report@"));
    assert_eq!(
        client
            .status(&first.message.message_id)
            .await
            .unwrap()
            .status,
        DeliveryReceiptStatus::Delivered
    );
    p.idempotency_key = "request-2".into();
    for ttl in [0, 604801] {
        p.ttl_secs = ttl;
        assert_eq!(
            rejected(client.rn_send(&p, admitted).await.unwrap_err()),
            RnErrorCode::InvalidParams
        );
    }
    p.ttl_secs = 1;
    assert_eq!(
        rejected(
            client
                .rn_send(&p, admitted - Duration::from_secs(5))
                .await
                .unwrap_err()
        ),
        RnErrorCode::Expired
    );
    let pending = client.rn_send(&p, SystemTime::now()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1250)).await;
    let expired = rn.cli(&listen);
    assert!(!expired.contains("controlled-body") && !expired.contains("review-report@"));
    assert_eq!(
        client
            .status(&pending.message.message_id)
            .await
            .unwrap()
            .status,
        DeliveryReceiptStatus::Expired
    );
    p.endpoint.provider = "claude".into();
    assert_eq!(
        rejected(client.rn_send(&p, SystemTime::now()).await.unwrap_err()),
        RnErrorCode::Refused
    );
    drop(daemon);
    assert!(!client.rn_status().await.available);
    let _restarted = Daemon(rn.command().arg("daemon").spawn().unwrap());
    let next = RnClient::connect_retrying(&home, &ClientOptions::default(), 6)
        .await
        .unwrap();
    assert!(next.rn_status().await.available);
    let replay = next.rn_send(&original_request, admitted).await.unwrap();
    assert_eq!(replay.message, first.message);
    assert_eq!(
        replay.receipt.unwrap().status,
        DeliveryReceiptStatus::Delivered
    );
    let after_replay = rn.cli(&listen);
    assert!(!after_replay.contains("controlled-body") && !after_replay.contains("review-report@"));
}

// §12.3/12.4, RN-01, RN-09 through RN-12, CFG-03, E2E-09.
#[test]
#[ignore = "requires a built TELOS_RN_EXECUTABLE"]
fn isolated_setup_and_removed_cli_entry_points() {
    let rn = isolated();
    for name in ["upgrade", "proof", "endpoint", "__relay", "login", "reason"] {
        let output = rn.command().args([name, "--help"]).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{name}: {output:?}");
    }
    let codex = rn.home.join(".codex");
    let gemini = rn.home.join(".gemini");
    fs::create_dir(&codex).unwrap();
    fs::create_dir(&gemini).unwrap();
    let toml = codex.join("config.toml");
    let hooks = codex.join("hooks.json");
    let settings = gemini.join("settings.json");
    let before = "# keep\n[mcp_servers.user]\ncommand = 'user'\n";
    let hook = r#"{"hooks":{"Stop":[{"command":"other hook codex stop"}]}}"#;
    fs::write(&toml, before).unwrap();
    fs::write(&hooks, hook).unwrap();
    fs::write(&settings, r#"{"mcpServers":{"user":{"args":["keep"]}}}"#).unwrap();
    assert!(
        rn.cli(&["setup", "--dry-run"])
            .contains("mcp_servers.telos-rn")
    );
    assert!(!rn.home.join("state/setup").exists());
    rn.cli(&["setup"]);
    rn.cli(&["setup"]);
    assert!(
        fs::read_to_string(&toml)
            .unwrap()
            .contains("mcp_servers.telos-rn")
    );
    let read = |path: &PathBuf| serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap();
    assert_eq!(read(&hooks)["hooks"]["Stop"].as_array().unwrap().len(), 2);
    let mut v = read(&settings);
    v["mcpServers"]["telos-rn"]["command"] = json!("edited");
    v["later"] = json!(true);
    fs::write(&settings, v.to_string()).unwrap();
    assert!(!rn.command().arg("setup").output().unwrap().status.success());
    rn.cli(&["setup", "--remove"]);
    assert_eq!(fs::read_to_string(&toml).unwrap(), before);
    assert_eq!(fs::read_to_string(&hooks).unwrap(), hook);
    let after = read(&settings);
    assert_eq!(after["mcpServers"], v["mcpServers"]);
    assert_eq!(after["later"], true);
    assert!(after["hooks"].as_object().unwrap().is_empty());
}

// §12.3 CFG-03. No provider CLI is executed. Exercise the remaining file formats.
#[test]
#[ignore = "requires a built TELOS_RN_EXECUTABLE"]
fn isolated_setup_preserves_other_agents_and_edited_plugins() {
    let rn = isolated();
    let dirs = [
        ".claude",
        ".grok",
        ".cursor",
        ".zcode/cli",
        ".copilot",
        ".config/opencode",
        ".pi/agent",
        ".dsh",
    ];
    for dir in dirs {
        fs::create_dir_all(rn.home.join(dir)).unwrap();
    }
    let config = rn.home.join(".claude.json");
    let before = r#"{"mcpServers":{"telos-weaver":{"command":"keep"}}}"#;
    fs::write(&config, before).unwrap();
    let files = [
        ".claude/settings.json",
        ".grok/config.toml",
        ".grok/hooks/telos-rn.json",
        ".cursor/mcp.json",
        ".cursor/hooks.json",
        ".zcode/cli/config.json",
        ".copilot/mcp-config.json",
        ".copilot/hooks/telos-rn.json",
        ".config/opencode/opencode.json",
        ".config/opencode/plugins/telos-rn.ts",
        ".dsh/cordis.patch.yml",
    ];
    rn.cli(&["setup"]);
    rn.cli(&["setup"]);
    for name in files {
        assert!(rn.home.join(name).is_file(), "{name}");
    }
    let plugin = rn.home.join(".pi/agent/extensions/telos-rn.ts");
    assert!(plugin.is_file());
    fs::write(&plugin, "edited").unwrap();
    rn.cli(&["setup", "--remove"]);
    for name in files {
        assert!(!rn.home.join(name).exists(), "{name}");
    }
    assert_eq!(fs::read_to_string(config).unwrap(), before);
    assert_eq!(fs::read_to_string(plugin).unwrap(), "edited");
}
