// Explicit live Phase 1 Core test (API 1.0); NO model or provider invocation (Spec §17, §19.5.8).
const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");
const net = require("node:net");
const { CoreConnection } = require("../dist/core");
const { CoreClient, PROTOCOL_VERSION } = require("../dist/client");
const { JournalFeed } = require("../dist/journalFeed");
const { environment } = require("./helpers.cjs");

test(
  "real Phase 1 Core (API 1.0): startup, scope, health, error paths, journal, stubs, detach and reattach (no model calls)",
  { skip: !process.env.TELOS_CORE_EXECUTABLE, timeout: 90000 },
  async (t) => {
    const env = await environment();
    const pids = [];
    const first = new CoreConnection();
    const second = new CoreConnection();
    first.on("started", (pid) => pids.push(pid));
    second.on("started", (pid) => pids.push(pid));
    t.after(async () => {
      first.disconnect();
      second.disconnect();
      for (const pid of pids) {
        try {
          process.kill(pid);
        } catch {}
      }
      await new Promise((r) => setTimeout(r, 300));
      await env.close();
    });

    const options = {
      executable: process.env.TELOS_CORE_EXECUTABLE,
      env: env.env,
      startupTimeoutMs: 60000,
    };

    const startedAt = Date.now();
    await first.connect(env.root, options, true);
    const readyMs = Date.now() - startedAt;
    assert.equal(first.state.phase, "connected");
    assert.equal(first.state.hello.protocolVersion, PROTOCOL_VERSION);
    assert.deepEqual(first.state.hello.scope, { kind: "client" });
    assert.equal(first.state.hello.projectId, `project-${env.location.key}`);
    assert.ok(
      ["ok", "degraded"].includes(first.state.health.status),
      `unexpected health status: ${first.state.health.status}`,
    );
    for (const required of ["persistence", "scheduler", "task-mcp"]) {
      const comp = first.state.health.components.find((c) => c.name === required);
      assert.ok(comp, `missing health component: ${required}`);
      assert.equal(comp.status, "ok");
    }

    // Check actual Core credentials and Unix IPC permissions (§3.3, SAFE-10).
    const token = await fs.readFile(env.location.tokenPath, "utf8");
    assert.match(token, /^[0-9a-f]{64}$/);
    assert.notEqual(token, env.token, "Core must replace the fixture token");
    if (process.platform !== "win32") {
      const socket = await fs.stat(env.location.endpoint);
      assert.ok(socket.isSocket());
      assert.equal(socket.mode & 0o777, 0o600);
      const credentials = await fs.stat(env.location.tokenPath);
      assert.equal(credentials.mode & 0o777, 0o600);
      for (const directory of [
        path.dirname(env.location.endpoint),
        path.dirname(env.location.tokenPath),
      ]) {
        const info = await fs.stat(directory);
        assert.equal(info.mode & 0o777, 0o700);
        assert.equal(info.uid, process.getuid());
      }
      assert.equal(socket.uid, process.getuid());
      assert.equal(credentials.uid, process.getuid());
      console.log("Unix Socket/token 0600; directories 0700; current UID owns IPC");
    }

    // Invalid token rejected
    const unauthenticated = await CoreClient.connect(env.location.endpoint);
    try {
      await assert.rejects(
        unauthenticated.request("core.hello", {
          clientName: "telos-weaver-extension-negative-test",
          clientVersion: "0.0.0",
          token: `${token[0] === "0" ? "1" : "0"}${token.slice(1)}`,
        }),
        (e) => e.code === "unauthenticated",
      );
    } finally {
      unauthenticated.close();
    }

    // Phase 0 protocol (0.2) rejected with unsupported_protocol_version (H0 D13)
    await new Promise((resolve, reject) => {
      const raw = net.createConnection(env.location.endpoint);
      let buf = "";
      raw.on("error", reject);
      raw.on("connect", () => {
        raw.write(
          JSON.stringify({
            protocolVersion: "0.2",
            requestId: "legacy-1",
            method: "core.hello",
            params: { clientName: "legacy", clientVersion: "0", token },
          }) + "\n",
        );
      });
      raw.on("data", (chunk) => {
        buf += chunk.toString();
        const nl = buf.indexOf("\n");
        if (nl >= 0) {
          const msg = JSON.parse(buf.slice(0, nl));
          raw.destroy();
          try {
            assert.equal(msg.error?.code, "unsupported_protocol_version");
            resolve();
          } catch (err) {
            reject(err);
          }
        }
      });
    });

    // Error paths without model calls: plans.inspect / tasks.inspect / artifacts.read -> not_found
    await assert.rejects(
      first.client.inspectPlan({ planId: "plan-nonexistent" }),
      (e) => e.code === "not_found",
    );
    await assert.rejects(
      first.client.inspectTask({ taskId: "task-nonexistent" }),
      (e) => e.code === "not_found",
    );
    await assert.rejects(
      first.client.readArtifact({
        artifact: { artifactId: "art-nonexistent", versionId: "ver-nonexistent" },
        offset: 0,
        limit: 1024,
      }),
      (e) => e.code === "not_found",
    );

    // Client scope cannot call tasks.tool -> forbidden (SAFE-08)
    await assert.rejects(
      first.client.request("tasks.tool", { tool: "list_tasks", input: {} }),
      (e) => e.code === "forbidden",
    );

    // Phase 0 runs.start is unsupported in Phase 1 API 1.0
    await assert.rejects(
      first.client.request("runs.start", {}),
      (e) => e.code === "unsupported_method",
    );

    // journal.subscribe from cursor 0 and clean unsubscribe
    const jfeed = new JournalFeed(
      first.client,
      undefined,
      0,
      () => {},
      () => {},
    );
    await jfeed.start();
    jfeed.dispose();

    // interventions.* (H2): unknown Plan and unknown intervention are not_found. rn.* is still a stub.
    await assert.rejects(
      first.client.listInterventions({ planId: "plan-nonexistent" }),
      (e) => e.code === "not_found",
    );
    await assert.rejects(
      first.client.answerIntervention({
        idempotencyKey: "live-stub-int-1",
        interventionId: "int-nonexistent",
        answer: { kind: "text", text: "test" },
      }),
      (e) => e.code === "not_found",
    );

    const rn = await first.client.rnStatus();
    assert.equal(rn.available, false);
    await assert.rejects(
      first.client.rnSend({
        idempotencyKey: "live-stub-rn-1",
        endpoint: {
          hostId: first.state.hello.hostId,
          provider: "claude",
          nativeSessionId: "sess-nonexistent",
          fingerprint: "fp-nonexistent",
        },
        text: "test",
        ttlSecs: 60,
      }),
      (e) => e.code === "unavailable",
    );

    // Detach keeps Core alive; second connection reuses same PID
    assert.equal(pids.length, 1);
    const pid = pids[0];
    first.disconnect();
    process.kill(pid, 0);
    await second.connect(env.root, options, true);
    assert.equal(pids.length, 1, "existing Core must be reused");
    assert.equal(second.state.phase, "connected");
    console.log(
      `Phase 1 Core PID ${pid}: ready in ${readyMs}ms, API 1.0 client scope, health=${second.state.health.status}, components=${second.state.health.components.map((c) => `${c.name}:${c.status}`).join(",")}, rn.available=${rn.available}, all error/stub/journal/reattach checks passed`,
    );

    // Actual IPC loss clears stale Health and identity
    process.kill(pid);
    pids.splice(pids.indexOf(pid), 1);
    const deadline = Date.now() + 5000;
    while (second.state.phase !== "error" && Date.now() < deadline)
      await new Promise((resolve) => setTimeout(resolve, 10));
    assert.equal(second.state.phase, "error");
    assert.equal(second.state.health, undefined);
    assert.equal(second.state.hello, undefined);
    assert.equal(second.state.root, env.location.root);
    console.log(`Core PID ${pid}: connection loss removed stale Health and identity`);
  },
);
