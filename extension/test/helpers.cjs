// Local socket fixtures for API 1.0 tests; no provider or model calls (Spec §19.5.7, H0 D13).
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const fs = require("node:fs/promises");
const crypto = require("node:crypto");

exports.PROTOCOL_VERSION = "1.0";

exports.endpoint = () =>
  process.platform === "win32"
    ? `\\\\.\\pipe\\telos-ext-test-${crypto.randomUUID()}`
    : path.join(os.tmpdir(), `telos-${crypto.randomUUID()}.sock`);

exports.server = async (handler, address = exports.endpoint()) => {
  const sockets = new Set();
  const server = net.createServer((socket) => {
    sockets.add(socket);
    socket.on("error", () => {});
    socket.on("close", () => sockets.delete(socket));
    let buffer = "";
    socket.on("data", (chunk) => {
      buffer += chunk.toString();
      let index;
      while ((index = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, index);
        buffer = buffer.slice(index + 1);
        handler(JSON.parse(line), socket);
      }
    });
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(address, resolve);
  });
  return {
    address,
    close: async () => {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolve) => server.close(resolve));
    },
  };
};

exports.reply = (socket, request, result) =>
  socket.write(
    JSON.stringify({
      protocolVersion: exports.PROTOCOL_VERSION,
      requestId: request.requestId,
      result,
    }) + "\n",
  );

exports.replyError = (socket, request, code, message = "fixture error", details) =>
  socket.write(
    JSON.stringify({
      protocolVersion: exports.PROTOCOL_VERSION,
      requestId: request.requestId,
      error: {
        code,
        message,
        ...(details !== undefined ? { details } : {}),
      },
    }) + "\n",
  );

exports.notify = (socket, method, params) =>
  socket.write(
    JSON.stringify({
      protocolVersion: exports.PROTOCOL_VERSION,
      method,
      params,
    }) + "\n",
  );

exports.environment = async () => {
  const base = await fs.mkdtemp(path.join(os.tmpdir(), "telos-ext-"));
  const root = path.join(base, "project");
  const state = path.join(base, "state");
  const config = path.join(base, "config");
  await fs.mkdir(root);
  await fs.mkdir(state);
  await fs.mkdir(config);
  const env = {
    ...process.env,
    LOCALAPPDATA: state,
    APPDATA: config,
    XDG_STATE_HOME: state,
    XDG_CONFIG_HOME: config,
    XDG_RUNTIME_DIR: state,
  };
  const location = await require("../dist/locations").locations(root, env);
  await fs.mkdir(path.dirname(location.tokenPath), { recursive: true });
  const token = crypto.randomBytes(32).toString("hex");
  await fs.writeFile(location.tokenPath, token);
  if (process.platform !== "win32")
    await fs.mkdir(path.dirname(location.endpoint), { recursive: true });
  return {
    base,
    root,
    state,
    config,
    env,
    location,
    token,
    close: () => fs.rm(base, { recursive: true, force: true }),
  };
};

exports.hello = {
  serverVersion: "0.0.0",
  protocolVersion: "1.0",
  projectId: "fixture-project",
  hostId: "fixture-host",
  connectionId: "fixture-connection",
  scope: { kind: "client" },
};

exports.health = {
  serverVersion: "0.0.0",
  status: "degraded",
  components: [
    { name: "persistence", status: "ok" },
    { name: "scheduler", status: "ok" },
    { name: "task-mcp", status: "ok" },
    { name: "provider:claude", status: "ok", detail: "2.1.325" },
  ],
};

exports.rnStatus = {
  available: false,
  health: null,
  message: "RN is not connected to the Phase 1 core yet",
};

exports.samplePlan = (id = "plan-1", goal = "Phase 1 기능 검토") => ({
  id,
  projectId: "fixture-project",
  revision: 1,
  goal,
  constraints: ["새 의존성 금지"],
  status: "Active",
  masterTaskId: `${id}-master`,
  controllerEpoch: 1,
  createdAt: "2026-12-27T00:00:00Z",
  updatedAt: "2026-12-27T00:00:00Z",
});

exports.sampleTask = (overrides = {}) => ({
  spec: {
    id: overrides.id ?? "task-1",
    revision: overrides.revision ?? 1,
    projectId: "fixture-project",
    planId: overrides.planId ?? "plan-1",
    parentTaskId: overrides.parentTaskId ?? null,
    type: overrides.type ?? "coding",
    objective: overrides.objective ?? "테스트 추가",
    constraints: overrides.constraints ?? ["기존 동작 유지"],
    dependencies: overrides.dependencies ?? [],
    agent: {
      provider: overrides.provider ?? "codex",
      model: overrides.model !== undefined ? overrides.model : "gpt-6-luna",
      role: overrides.role ?? "worker",
    },
    workspace: {
      mode: overrides.workspaceMode ?? "git-worktree",
      workspaceId: overrides.workspaceId ?? "ws-1",
      hostId: overrides.hostId ?? "fixture-host",
      readOnly: overrides.readOnly ?? false,
    },
    inputs: overrides.inputs ?? [],
    outputs: overrides.outputs ?? [
      {
        id: "out-1",
        name: "answer",
        kind: "text",
        contentType: "text/markdown",
        required: true,
        minCount: 1,
        maxCount: 1,
      },
    ],
    validation: overrides.validation ?? [],
    permissionProfileId: "workspace-write",
    budgetProfileId: "default",
    completionPolicyId: "default",
  },
  status: overrides.status ?? "Running",
  stateVersion: overrides.stateVersion ?? 2,
  delegationDepth: overrides.delegationDepth ?? 0,
  wait: overrides.wait ?? null,
  createdAt: "2026-12-27T00:00:00Z",
  updatedAt: "2026-12-27T00:01:00Z",
});

exports.sampleRun = (overrides = {}) => ({
  runId: overrides.runId ?? "run-1",
  taskId: overrides.taskId ?? "task-1",
  taskRevision: overrides.taskRevision ?? 1,
  attempt: overrides.attempt ?? 1,
  provider: overrides.provider ?? "codex",
  hostId: overrides.hostId ?? "fixture-host",
  sessionMode: overrides.sessionMode ?? "fresh",
  status: overrides.status ?? "Running",
  outcome: overrides.outcome ?? null,
  stateVersion: overrides.stateVersion ?? 1,
  createdAt: "2026-12-27T00:00:10Z",
  finishedAt: overrides.finishedAt ?? null,
});
