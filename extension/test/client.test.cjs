const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {
  CoreClient,
  PROTOCOL_VERSION,
  MAX_FRAME_BYTES,
  MAX_ARTIFACT_READ_BYTES,
  helloResult,
  healthResult,
  rnStatusResult,
} = require("../dist/client");
const { normalizeRoot, projectKey } = require("../dist/locations");
const {
  server,
  reply,
  replyError,
  notify,
  hello,
  health,
  rnStatus,
} = require("./helpers.cjs");

test("project identity agrees with shared Windows/UNC/Unicode/Unix vectors", () => {
  for (const vector of JSON.parse(
    fs.readFileSync(
      path.join(__dirname, "../../schemas/vectors/project-key.json"),
      "utf8",
    ),
  )) {
    assert.equal(
      normalizeRoot(vector.canonical, vector.platform === "windows"),
      vector.normalized,
    );
    assert.equal(projectKey(vector.normalized), vector.projectKey);
  }
});

test("protocol 1.0 constants and scope validation agree with the Rust contract", () => {
  const source = fs.readFileSync(
    path.join(__dirname, "../../crates/schema/src/api.rs"),
    "utf8",
  );
  assert.equal(PROTOCOL_VERSION, "1.0");
  assert.ok(
    source.includes(`PHASE1_API_PROTOCOL_VERSION: &str = "${PROTOCOL_VERSION}"`),
  );
  assert.equal(MAX_FRAME_BYTES, 1024 * 1024);
  assert.ok(source.includes("MAX_FRAME_BYTES: usize = 1024 * 1024"));
  assert.equal(MAX_ARTIFACT_READ_BYTES, 512 * 1024);
  assert.ok(source.includes("MAX_ARTIFACT_READ_BYTES: u32 = 512 * 1024"));
  const eventSource = fs.readFileSync(
    path.join(__dirname, "../../crates/schema/src/events.rs"),
    "utf8",
  );
  assert.ok(
    eventSource.includes(
      `PROVIDER_EVENT_SCHEMA_VERSION: &str = "${require("../dist/runFeed").EVENT_SCHEMA_VERSION}"`,
    ),
  );
  assert.equal(helloResult(hello).projectId, "fixture-project");
  assert.equal(helloResult(hello).scope.kind, "client");
  assert.equal(healthResult(health).status, "degraded");
  assert.equal(rnStatusResult(rnStatus).available, false);
  assert.throws(() => helloResult({ ...hello, hostId: "" }));
  assert.throws(
    () => helloResult({ ...hello, protocolVersion: "0.2" }),
    (e) => e.code === "version",
  );
  assert.throws(
    () => helloResult({ ...hello, scope: undefined }),
    (e) => e.code === "scope",
  );
  assert.throws(
    () => helloResult({ ...hello, scope: { kind: "task-mcp", runId: "run-1" } }),
    (e) => e.code === "scope",
  );
  assert.throws(() => healthResult({ status: "ok", components: [] }));
});

test("split UTF-8 frames and mixed notifications including journal.entry preserve request correlation", async (t) => {
  const requests = [];
  const fixture = await server((request, socket) => {
    requests.push(request);
    if (requests.length === 2) {
      notify(socket, "runs.subscriptionClosed", {
        subscriptionId: "unrelated",
        reason: "run_finished",
        lastSequence: 0,
      });
      notify(socket, "journal.entry", {
        subscriptionId: "sub-j",
        entry: {
          sequence: 1,
          recordedAt: "2026-12-27T00:00:00Z",
          scope: { planId: "plan-1" },
          kind: "control",
          entityVersion: 0,
          payload: { event: "master-turn-finished" },
        },
      });
      const frame = Buffer.from(
        JSON.stringify({
          protocolVersion: "1.0",
          requestId: requests[1].requestId,
          result: "한글",
        }) + "\n",
      );
      const at = frame.indexOf(Buffer.from("한글")) + 1;
      socket.write(frame.subarray(0, at));
      socket.write(frame.subarray(at));
      reply(socket, requests[0], "first");
    }
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());
  const methods = [];
  client.on("notification", (n) => methods.push(n.method));
  assert.deepEqual(
    await Promise.all([
      client.request("core.health", {}),
      client.request("core.health", {}),
    ]),
    ["first", "한글"],
  );
  assert.deepEqual(methods, ["runs.subscriptionClosed", "journal.entry"]);
});

test("malformed, incompatible (including 0.2) and oversized frames fail closed", async () => {
  for (const data of [
    Buffer.from("{bad\n"),
    Buffer.from([255, 10]),
    Buffer.from(
      JSON.stringify({
        protocolVersion: "0.2",
        requestId: "ext-1",
        result: {},
      }) + "\n",
    ),
    Buffer.from(
      JSON.stringify({
        protocolVersion: "99",
        requestId: "ext-1",
        result: {},
      }) + "\n",
    ),
    Buffer.alloc(MAX_FRAME_BYTES + 1, 65),
  ]) {
    const fixture = await server((_, socket) => socket.write(data));
    const client = await CoreClient.connect(fixture.address, 1000);
    try {
      await assert.rejects(client.request("core.health", {}), (e) =>
        ["protocol", "version"].includes(e.code),
      );
    } finally {
      client.close();
      await fixture.close();
    }
  }
});

test("timeout rejects concurrent requests without provider diagnostics or tokens", async (t) => {
  const fixture = await server(() => {});
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address, 30);
  t.after(() => client.close());
  const results = await Promise.allSettled([
    client.request("core.health", {}),
    client.request("core.hello", { token: "private-token" }),
  ]);
  assert.ok(
    results.every(
      (r) =>
        r.status === "rejected" &&
        r.reason.code === "timeout" &&
        !r.reason.message.includes("private-token"),
    ),
  );
});

test("remote errors redact their message and details while preserving error codes", async (t) => {
  const fixture = await server((request, socket) => {
    const code = request.params.code || "unauthenticated";
    replyError(socket, request, code, "fixture-secret", "fixture-secret");
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());
  for (const code of [
    "unauthenticated",
    "forbidden",
    "unsupported_method",
    "cursor_expired",
    "not_found",
    "conflict",
    "unavailable",
  ]) {
    await assert.rejects(
      client.request("core.hello", { code }),
      (e) => e.code === code && !String(e).includes("fixture-secret"),
    );
  }
});

test("a denied plan names the setting to fix without echoing server text", async (t) => {
  const fixture = await server((request, socket) => {
    replyError(
      socket,
      request,
      "forbidden",
      "fixture-secret",
      request.params.details,
    );
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());
  const denied = (details) =>
    client.request("plans.create", { details }).then(
      () => assert.fail("must be rejected"),
      (e) => {
        assert.equal(e.code, "forbidden");
        assert.ok(!e.message.includes("fixture-secret"));
        return e.message;
      },
    );
  assert.match(
    await denied({
      kind: "permission",
      role: "worker",
      setting: "permissions.workspaceModes",
      value: "git-worktree",
    }),
    /작업 에이전트.*config\.toml.*permissions\.workspaceModes.*"git-worktree"/,
  );
  assert.match(
    await denied({ kind: "permission", setting: "config", value: "" }),
    /설정을 읽지 못해/,
  );
  // 정해진 형태가 아니면 기존 문장입니다.
  for (const details of [
    { kind: "permission", role: "worker", setting: "fixture-secret" },
    { kind: "other", setting: "permissions.providers" },
  ]) {
    assert.match(await denied(details), /현재 연결 범위/);
  }
  const odd = await denied({
    kind: "permission",
    setting: "permissions.providers",
    value: "fixture-secret with spaces",
  });
  assert.match(odd, /필요한 값/);
});

test("request bounds and unknown response IDs are explicit failures", async (t) => {
  const fixture = await server((request, socket) =>
    reply(socket, { requestId: "wrong" }, {}),
  );
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());
  await assert.rejects(
    client.request("core.health", { text: "x".repeat(MAX_FRAME_BYTES) }),
    (e) => e.code === "limit",
  );
  await assert.rejects(
    client.request("core.health", {}),
    (e) => e.code === "protocol",
  );
});

test("disconnect during a partial frame rejects instead of accepting a truncated reply", async (t) => {
  const fixture = await server((_, socket) =>
    socket.end('{"protocolVersion":'),
  );
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());
  await assert.rejects(
    client.request("core.health", {}),
    (e) => e.code === "protocol",
  );
});

test("pending requests remain bounded while subscription responses are delayed", async (t) => {
  const fixture = await server(() => {});
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());
  const pending = Promise.allSettled(
    Array.from({ length: 32 }, () =>
      client.request("runs.subscribe", { runId: "fixture", afterSequence: 0 }),
    ),
  );
  await assert.rejects(
    client.request("runs.subscribe", { runId: "overflow", afterSequence: 0 }),
    (error) => error.code === "limit",
  );
  client.close();
  assert.ok((await pending).every((result) => result.status === "rejected"));
});
