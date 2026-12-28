// Phase 1 UI commands, TreeView, virtual documents, interventions, and reload persistence tests (Spec §17; UI-01~07, UI-10).
const { test } = require("node:test");
const assert = require("node:assert/strict");
const Module = require("node:module");
const { CoreConnection } = require("../dist/core");
const {
  server,
  reply,
  replyError,
  notify,
  environment,
  hello,
  health,
  rnStatus,
  samplePlan,
  sampleTask,
  sampleRun,
} = require("./helpers.cjs");

function ui(opts = {}) {
  const commands = new Map();
  const docProviders = new Map();
  const messages = [];
  const infos = [];
  const warnings = [];
  const errors = [];
  const output = [];
  const openedDocs = [];
  const stateMap = opts.workspaceStateMap ?? new Map();
  const quickPickQueue = [...(opts.quickPicks ?? [])];
  const inputBoxQueue = [...(opts.inputBoxes ?? [])];
  const warningChoiceQueue = [...(opts.warningChoices ?? [])];
  const errorChoiceQueue = [...(opts.errorChoices ?? [])];
  let provider;

  const disposable = () => ({ dispose() {} });
  const folder = (name, fsPath) => ({
    name,
    uri: { scheme: "file", fsPath: fsPath ?? `C:/${name}` },
  });
  const folders = opts.folders ?? [folder("one"), folder("two")];

  const vscode = {
    workspace: {
      isTrusted: opts.isTrusted ?? false,
      workspaceFolders: folders,
      getConfiguration: () => ({
        get: (key, fallback) => (key === "corePath" ? "C:/core.exe" : fallback),
        update: async () => {},
      }),
      registerTextDocumentContentProvider: (scheme, p) => {
        docProviders.set(scheme, p);
        return disposable();
      },
      openTextDocument: async (uri) => {
        const p = docProviders.get(uri.scheme);
        const content = p ? await p.provideTextDocumentContent(uri) : "";
        const doc = { uri, content, languageId: "plaintext" };
        openedDocs.push(doc);
        return doc;
      },
    },
    languages: {
      setTextDocumentLanguage: async (doc, lang) => {
        doc.languageId = lang;
        return doc;
      },
    },
    window: {
      createOutputChannel: () => ({
        ...disposable(),
        appendLine: (line) => output.push(line),
        clear() {},
        show() {},
      }),
      createStatusBarItem: () => ({ ...disposable(), show() {} }),
      createTreeView: (_, options) => {
        provider = options.treeDataProvider;
        return disposable();
      },
      showInformationMessage: async (message) => {
        infos.push(message);
        return opts.infoChoice?.(message);
        messages.push(message);
        return undefined;
      },
      showWarningMessage: async (message) => {
        warnings.push(message);
        messages.push(message);
        return warningChoiceQueue.length ? warningChoiceQueue.shift() : undefined;
      },
      showErrorMessage: async (message) => {
        errors.push(message);
        messages.push(message);
        return errorChoiceQueue.length ? errorChoiceQueue.shift() : undefined;
      },
      showQuickPick: async (values) => {
        if (quickPickQueue.length) {
          const next = quickPickQueue.shift();
          return typeof next === "function" ? next(values) : values[next];
        }
        return values[1] ?? values[0];
      },
      showInputBox: async () => {
        if (inputBoxQueue.length) return inputBoxQueue.shift();
        return undefined;
      },
      showTextDocument: async (doc) => doc,
    },
    commands: {
      registerCommand: (name, handler) => {
        commands.set(name, handler);
        return disposable();
      },
    },
    TreeItem: class {
      constructor(label, collapsibleState) {
        this.label = label;
        this.collapsibleState = collapsibleState;
      }
    },
    TreeItemCollapsibleState: { None: 0, Collapsed: 1, Expanded: 2 },
    Uri: {
      from: (parts) => ({
        ...parts,
        toString: () => `${parts.scheme}:${parts.path}${parts.query ? `?${parts.query}` : ""}`,
      }),
    },
    EventEmitter: class {
      event = () => {};
      fire() {}
      dispose() {}
    },
    StatusBarAlignment: { Left: 1 },
    env: {},
    ConfigurationTarget: { Global: 1 },
  };

  const originalLoad = Module._load;
  Module._load = function (name, ...args) {
    return name === "vscode" ? vscode : originalLoad.call(this, name, ...args);
  };
  let extension;
  try {
    for (const mod of ["../dist/extension", "../dist/documents", "../dist/tree"]) {
      delete require.cache[require.resolve(mod)];
    }
    extension = require("../dist/extension");
  } finally {
    Module._load = originalLoad;
  }

  const context = {
    subscriptions: [],
    workspaceState: {
      get: (key) => stateMap.get(key),
      update: async (key, value) => {
        stateMap.set(key, value);
      },
    },
  };
  const api = extension.activate(context);
  return {
    vscode,
    commands,
    messages,
    infos,
    warnings,
    errors,
    output,
    openedDocs,
    stateMap,
    api,
    provider: () => provider,
    items: (parent) => {
      const p = provider;
      return p.getChildren(parent).map((node) => ({
        node,
        item: p.getTreeItem(node),
      }));
    },
    close: () => context.subscriptions.forEach((item) => item.dispose()),
  };
}

const waitFor = async (predicate, timeoutMs = 3000) => {
  const until = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > until) throw new Error("condition timeout");
    await new Promise((r) => setTimeout(r, 10));
  }
};

test("Restricted Mode and empty workspaces block programmatic start/connect", async () => {
  const fixture = ui();
  const original = CoreConnection.prototype.connect;
  let calls = 0;
  CoreConnection.prototype.connect = async () => {
    calls++;
  };
  try {
    await fixture.commands.get("telosWeaver.startCore")();
    await fixture.commands.get("telosWeaver.connect")();
    assert.equal(calls, 0);
    assert.equal(fixture.messages.length, 2);
    fixture.vscode.workspace.isTrusted = true;
    fixture.vscode.workspace.workspaceFolders = [];
    await fixture.commands.get("telosWeaver.startCore")();
    assert.equal(calls, 0);
  } finally {
    fixture.close();
    CoreConnection.prototype.connect = original;
  }
});

test("multi-root selection displays Health node with identity, providers, and rn without auto-start", async () => {
  const fixture = ui();
  const original = CoreConnection.prototype.connect;
  const calls = [];
  CoreConnection.prototype.connect = async function (root, options, start) {
    calls.push({ root, options, start });
    this.state = { phase: "connected", root, hello, health };
    this.emit("state", this.state);
  };
  try {
    assert.equal(calls.length, 0);
    fixture.vscode.workspace.isTrusted = true;
    await fixture.commands.get("telosWeaver.connect")();
    assert.equal(calls[0].root, "C:/two");
    assert.equal(calls[0].start, false);
    const rootRows = fixture.items();
    const healthRoot = rootRows.find((r) => r.node.kind === "health-root");
    assert.ok(healthRoot);
    const healthRows = fixture.items(healthRoot.node);
    assert.ok(
      healthRows.some(
        (r) => r.item.label === "Host" && r.item.description === "fixture-host",
      ),
    );
    assert.ok(
      healthRows.some(
        (r) =>
          r.item.label === "provider:claude" &&
          r.item.description === "ok (2.1.325)",
      ),
    );
    assert.ok(
      healthRows.some(
        (r) => r.item.label === "rn" && r.item.description === "unavailable",
      ),
    );
    assert.deepEqual(fixture.output, ["연결됨 (degraded)"]);
  } finally {
    fixture.close();
    CoreConnection.prototype.connect = original;
  }
});

test("repeated Health refreshes update the view and log only status transitions", async () => {
  const fixture = ui();
  const original = CoreConnection.prototype.connect;
  let connection;
  CoreConnection.prototype.connect = async function (root) {
    connection = this;
    this.state = { phase: "connected", root, hello, health };
    this.emit("state", this.state);
  };
  const publish = (state) => {
    connection.state = state;
    connection.emit("state", state);
  };
  try {
    fixture.vscode.workspace.isTrusted = true;
    await fixture.commands.get("telosWeaver.connect")();
    for (let count = 0; count < 4; count++) publish({ ...connection.state });
    publish({
      ...connection.state,
      health: {
        ...health,
        components: [{ name: "scheduler", status: "ok" }],
      },
    });
    assert.deepEqual(fixture.output, ["연결됨 (degraded)"]);
    const healthNode = fixture.items().find((r) => r.node.kind === "health-root").node;
    assert.ok(
      fixture
        .items(healthNode)
        .some((r) => r.item.label === "scheduler" && r.item.description === "ok"),
    );
    publish({ ...connection.state, health: { ...health, status: "ok" } });
    publish({ ...connection.state, phase: "error", message: "fixture" });
    publish({ ...connection.state, phase: "connected", message: undefined });
    assert.deepEqual(fixture.output, [
      "연결됨 (degraded)",
      "연결됨",
      "연결 오류",
      "연결됨",
    ]);
  } finally {
    fixture.close();
    CoreConnection.prototype.connect = original;
  }
});

test("non-connected views hide retained Health, identity, and Plans and restore only fresh values", async () => {
  const fixture = ui();
  const original = CoreConnection.prototype.connect;
  let connection;
  CoreConnection.prototype.connect = async function (root) {
    connection = this;
    this.state = { phase: "connected", root, hello, health };
    this.emit("state", this.state);
  };
  try {
    fixture.vscode.workspace.isTrusted = true;
    await fixture.commands.get("telosWeaver.connect")();
    for (const phase of ["error", "connecting", "disconnected"]) {
      connection.state = {
        ...connection.state,
        phase,
        message: "fixture diagnostic",
      };
      connection.emit("state", connection.state);
      const rows = fixture.items();
      assert.ok(!rows.some((r) => r.node.kind === "health-root"));
      assert.ok(!rows.some((r) => r.node.kind === "plans-root"));
      assert.ok(rows.some((r) => r.item.label === "프로젝트 경로"));
      assert.ok(rows.some((r) => r.item.label === "진단"));
    }
    connection.state = {
      phase: "connected",
      root: connection.state.root,
      hello: { ...hello, hostId: "fresh-host" },
      health: {
        ...health,
        status: "ok",
        components: [{ name: "fresh", status: "ok" }],
      },
    };
    connection.emit("state", connection.state);
    const healthNode = fixture.items().find((r) => r.node.kind === "health-root").node;
    const healthRows = fixture.items(healthNode);
    assert.ok(
      healthRows.some(
        (r) => r.item.label === "Host" && r.item.description === "fresh-host",
      ),
    );
    assert.ok(
      healthRows.some(
        (r) => r.item.label === "fresh" && r.item.description === "ok",
      ),
    );
  } finally {
    fixture.close();
    CoreConnection.prototype.connect = original;
  }
});

test("Phase 1 end-to-end UI flows against fake API 1.0 server: plans, live journal, retry idempotency, cancel confirm, task detail, diff artifact, interventions, reload", async (t) => {
  const env = await environment();
  t.after(env.close);

  const calls = [];
  let messageFailOnce = true;
  let activeSocket;
  const planObj = samplePlan("plan-ui-1", "Phase 1 UI 시나리오");
  const taskObj = sampleTask({
    id: "task-ui-1",
    planId: "plan-ui-1",
    status: "WaitingUser",
    wait: { resumeStatus: "Validating", waitingFor: ["int-1"] },
  });
  const runObj = sampleRun({
    runId: "run-ui-1",
    taskId: "task-ui-1",
    status: "Running",
  });
  const diffText = "--- a/demo.txt\n+++ b/demo.txt\n@@ -1 +1 @@\n-old\n+new\n";
  const diffBuf = Buffer.from(diffText, "utf8");

  const fakeServer = await server((r, s) => {
    activeSocket = s;
    calls.push(r);
    switch (r.method) {
      case "core.hello":
        return reply(s, r, hello);
      case "core.health":
        return reply(s, r, health);
      case "rn.status":
        return reply(s, r, rnStatus);
      case "plans.create":
        return reply(s, r, {
          planId: "plan-ui-1",
          masterTaskId: "plan-ui-1-master",
        });
      case "plans.inspect":
        return reply(s, r, {
          plan: planObj,
          tasks: [taskObj],
          runs: [runObj],
          pendingInterventions: 1,
          cursor: 7,
        });
      case "journal.subscribe":
        return reply(s, r, { subscriptionId: "sub-ui-1" });
      case "journal.unsubscribe":
        return reply(s, r, {});
      case "plans.message":
        if (messageFailOnce) {
          messageFailOnce = false;
          return replyError(s, r, "unavailable", "transient busy");
        }
        return reply(s, r, { messageId: "msg-ui-1" });
      case "plans.cancel":
      case "tasks.cancel":
        return reply(s, r, { requestId: "req-cancel-1", accepted: true });
      case "tasks.inspect":
        return reply(s, r, {
          task: taskObj,
          runs: [runObj],
          results: [],
          artifacts: [
            {
              artifactId: "art-diff-1",
              versionId: "ver-diff-1",
              taskId: "task-ui-1",
              taskRevision: 1,
              runId: "run-ui-1",
              outputName: "workspace-diff",
              kind: "diff",
              contentType: "text/x-diff",
              sizeBytes: diffBuf.length,
              checksum: "sha256:1234",
              storageUri: "artifact://sha256/1234",
              createdAt: "2026-12-27T00:00:00Z",
            },
          ],
          validations: [],
          approvals: [],
          snapshots: [],
          diffs: [],
          cursor: 7,
        });
      case "artifacts.read": {
        const slice = diffBuf.subarray(r.params.offset, r.params.offset + r.params.limit);
        return reply(s, r, {
          contentType: "text/x-diff",
          totalBytes: diffBuf.length,
          offset: r.params.offset,
          dataBase64: slice.toString("base64"),
          eof: r.params.offset + slice.length >= diffBuf.length,
        });
      }
      case "interventions.list":
        return reply(s, r, {
          interventions: [
            {
              interventionId: "int-1",
              planId: "plan-ui-1",
              kind: "question",
              taskId: "task-ui-1",
              summary: "계속 진행할까요?",
              reason: "확인 필요",
              options: ["진행", "중단"],
              createdAt: "2026-12-27T00:00:00Z",
            },
            {
              interventionId: "approval-merge-1",
              planId: "plan-ui-1",
              kind: "approval",
              taskId: "task-ui-1",
              summary: "작업 task-ui-1의 결과를 master Branch에 반영할까요?",
              reason: "바뀐 파일 1개: out.txt",
              options: ["allow", "deny"],
              targets: [{ artifactId: "art-merge-1", versionId: "ver-merge-1" }],
              approvalId: "approval-merge-1",
              createdAt: "2026-12-27T00:00:01Z",
            },
          ],
        });
      case "interventions.answer":
        return r.params.interventionId === "approval-merge-1"
          ? reply(s, r, { requestId: "answer-1", accepted: true })
          : replyError(s, r, "unsupported_method", "stubbed in Phase 1");
      default:
        return reply(s, r, {});
    }
  }, env.location.endpoint);
  t.after(fakeServer.close);

  // Use env.env for CoreConnection in this test
  const origConnect = CoreConnection.prototype.connect;
  CoreConnection.prototype.connect = function (root, options, start) {
    return origConnect.call(this, root, { ...options, env: env.env }, start);
  };
  t.after(() => {
    CoreConnection.prototype.connect = origConnect;
  });

  const sharedWorkspaceState = new Map();
  const fixture = ui({
    isTrusted: true,
    folders: [{ name: "proj", uri: { scheme: "file", fsPath: env.root } }],
    workspaceStateMap: sharedWorkspaceState,
    // Queue inputs for:
    // 1) createPlan: goal, constraints, provider pick (codex), model
    // 2) sendPlanMessage: message text + retry choice
    // 3) cancelPlan (declined): reason + warning undefined
    // 4) cancelTask (confirmed): reason + warning "취소 요청"
    // 5) openArtifact: pick first artifact
    // 6) listInterventions: pick intervention 0, pick choice 0
    inputBoxes: [
      "Phase 1 UI 시나리오",
      "새 의존성 금지; 기존 API 유지",
      "gpt-6-luna",
      "마스터에게 전달할 지시",
      "취소 보류",
      "작업 중단 요청",
    ],
    quickPicks: [
      (items) => items.find((i) => i.provider === "codex"),
      0, // openArtifact -> workspace-diff
      0, // listInterventions -> int-1
      0, // option -> "진행"
      1, // listInterventions -> approval-merge-1
      (items) => items.find((i) => i.value === "view"),
    ],
    infoChoice: (message) =>
      message.includes("반영할까요?") ? "허용" : undefined,
    errorChoices: ["다시 시도"],
    warningChoices: [undefined, "취소 요청"],
  });
  t.after(() => fixture.close());

  await fixture.commands.get("telosWeaver.connect")();
  assert.equal(fixture.api.state().phase, "connected");
  await waitFor(() => fixture.api.rnStatus()?.available === false);

  // 1) Create Plan
  await fixture.commands.get("telosWeaver.createPlan")();
  const createCall = calls.find((c) => c.method === "plans.create");
  assert.ok(createCall);
  assert.equal(createCall.params.goal, "Phase 1 UI 시나리오");
  assert.deepEqual(createCall.params.constraints, ["새 의존성 금지", "기존 API 유지"]);
  assert.deepEqual(createCall.params.master, {
    provider: "codex",
    model: "gpt-6-luna",
    role: "master",
  });
  assert.ok(fixture.infos.some((m) => m.includes("첫 마스터 Turn이 백그라운드에서 진행")));

  // Verify TreeView Plans -> Tasks -> Runs hierarchy
  const plansRoot = fixture.items().find((r) => r.node.kind === "plans-root").node;
  const planNodes = fixture.items(plansRoot);
  assert.equal(planNodes.length, 1);
  assert.equal(planNodes[0].node.snapshot.planId, "plan-ui-1");
  const taskNodes = fixture.items(planNodes[0].node);
  assert.equal(taskNodes.length, 1);
  assert.match(taskNodes[0].item.label, /\[worker\]/);
  assert.match(taskNodes[0].item.description, /WaitingUser/);
  assert.match(taskNodes[0].item.description, /codex\/gpt-6-luna/);
  assert.match(taskNodes[0].item.description, /fixture-host/);
  assert.match(taskNodes[0].item.description, /대기: int-1/);
  const runNodes = fixture.items(taskNodes[0].node);
  assert.equal(runNodes.length, 1);
  assert.match(runNodes[0].item.description, /Running/);

  // Live update from journal.entry Control
  notify(activeSocket, "journal.entry", {
    subscriptionId: "sub-ui-1",
    entry: {
      sequence: 8,
      recordedAt: "2026-12-27T00:05:00Z",
      scope: { planId: "plan-ui-1" },
      kind: "control",
      entityVersion: 0,
      payload: {
        event: "master-turn-finished",
        messageId: "msg-0",
        runId: "run-m0",
        runStatus: "Succeeded",
      },
    },
  });
  await waitFor(() => fixture.output.some((l) => l.includes("마스터 Turn 종료")));

  // 2) Send Plan Message with transient failure + retry reusing idempotencyKey
  await fixture.commands.get("telosWeaver.sendPlanMessage")(planNodes[0].node);
  const msgCalls = calls.filter((c) => c.method === "plans.message");
  assert.equal(msgCalls.length, 2);
  assert.equal(
    msgCalls[0].params.idempotencyKey,
    msgCalls[1].params.idempotencyKey,
    "retrying plans.message must reuse idempotencyKey",
  );
  assert.ok(fixture.infos.some((m) => m.includes("메시지가 접수됐습니다 (msg-ui-1)")));

  // 3) Cancel Plan declined -> no RPC sent
  await fixture.commands.get("telosWeaver.cancelPlan")(planNodes[0].node);
  assert.equal(calls.filter((c) => c.method === "plans.cancel").length, 0);

  // 4) Cancel Task confirmed -> RPC sent + honest accepted message
  await fixture.commands.get("telosWeaver.cancelTask")(taskNodes[0].node);
  assert.equal(calls.filter((c) => c.method === "tasks.cancel").length, 1);
  assert.ok(fixture.infos.some((m) => m.includes("취소 요청이 접수됐습니다")));

  // 5) Task detail virtual document (UI-06)
  await fixture.commands.get("telosWeaver.inspectTask")(taskNodes[0].node);
  const taskDoc = fixture.openedDocs.find((d) => d.uri.scheme === "telos-task");
  assert.ok(taskDoc);
  assert.equal(taskDoc.languageId, "markdown");
  assert.match(taskDoc.content, /# Task 상세: task-ui-1/);

  // 6) Artifact / workspace-diff virtual document (UI-04, GIT-04)
  await fixture.commands.get("telosWeaver.openArtifact")(taskNodes[0].node);
  const artDoc = fixture.openedDocs.find((d) => d.uri.scheme === "telos-artifact");
  assert.ok(artDoc);
  assert.equal(artDoc.languageId, "diff");
  assert.equal(artDoc.content, diffText);

  // 7) Interventions list + answer returning unsupported_method (UI-03)
  await fixture.commands.get("telosWeaver.listInterventions")(planNodes[0].node);
  assert.equal(calls.filter((c) => c.method === "interventions.answer").length, 1);
  assert.ok(
    fixture.errors.some((m) => m.includes("unsupported_method")),
    "must show clear Korean message for unsupported_method",
  );

  // 7-1) 원본 반영 승인: Diff를 먼저 열고 알림에서 허용합니다 (GIT-04·05).
  await fixture.commands.get("telosWeaver.listInterventions")(planNodes[0].node);
  const mergeDoc = fixture.openedDocs.at(-1);
  assert.match(String(mergeDoc.uri), /art-merge-1/);
  assert.equal(mergeDoc.languageId, "diff");
  const mergeAnswer = calls.filter((c) => c.method === "interventions.answer").at(-1);
  assert.equal(mergeAnswer.params.interventionId, "approval-merge-1");
  assert.deepEqual(mergeAnswer.params.answer, { kind: "approval", answer: "allow" });

  // 8) Reload persistence (UI-07): new extension instance with same workspaceState re-reads plan-ui-1
  fixture.close();
  const inspectCountBefore = calls.filter((c) => c.method === "plans.inspect").length;
  const reloaded = ui({
    isTrusted: true,
    folders: [{ name: "proj", uri: { scheme: "file", fsPath: env.root } }],
    workspaceStateMap: sharedWorkspaceState,
  });
  t.after(() => reloaded.close());
  await reloaded.commands.get("telosWeaver.connect")();
  await waitFor(
    () =>
      calls.filter((c) => c.method === "plans.inspect").length >
        inspectCountBefore && reloaded.api.plans().length === 1,
  );
  assert.equal(reloaded.api.plans()[0].planId, "plan-ui-1");
  assert.equal(reloaded.api.plans()[0].status, "ready");
});
