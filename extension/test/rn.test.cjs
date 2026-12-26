// RN display, rn.send validation, receipt log cap, and telos.rnSend UI tests (Spec §12, §17; COMM-05, COMM-08, UI-10, DELEG-09).
const { test } = require("node:test");
const assert = require("node:assert/strict");
const Module = require("node:module");
const { CoreClient, rnSendResult } = require("../dist/client");
const { CoreConnection } = require("../dist/core");
const {
  RnReceiptLog,
  MAX_RN_RECEIPTS,
  formatRnSendSummary,
  formatReceiptItem,
} = require("../dist/rnReceipts");
const {
  server,
  reply,
  replyError,
  environment,
  hello,
  health,
} = require("./helpers.cjs");

function loadTree() {
  const vscodeStub = {
    TreeItem: class {
      constructor(label, collapsibleState) {
        this.label = label;
        this.collapsibleState = collapsibleState;
      }
    },
    TreeItemCollapsibleState: { None: 0, Collapsed: 1, Expanded: 2 },
    EventEmitter: class {
      event = () => {};
      fire() {}
      dispose() {}
    },
  };
  const originalLoad = Module._load;
  Module._load = function (name, ...args) {
    return name === "vscode" ? vscodeStub : originalLoad.call(this, name, ...args);
  };
  try {
    delete require.cache[require.resolve("../dist/tree")];
    return require("../dist/tree");
  } finally {
    Module._load = originalLoad;
  }
}

function loadExtensionUi(opts = {}) {
  const commands = new Map();
  const infos = [];
  const warnings = [];
  const errors = [];
  const output = [];
  const inputBoxQueue = [...(opts.inputBoxes ?? [])];
  const errorChoiceQueue = [...(opts.errorChoices ?? [])];
  let provider;

  const disposable = () => ({ dispose() {} });
  const vscode = {
    workspace: {
      isTrusted: true,
      workspaceFolders: [
        { name: "proj", uri: { scheme: "file", fsPath: opts.root ?? "C:/proj" } },
      ],
      getConfiguration: () => ({
        get: (key, fallback) => (key === "corePath" ? "C:/core.exe" : fallback),
        update: async () => {},
      }),
      registerTextDocumentContentProvider: () => disposable(),
      openTextDocument: async (uri) => ({ uri, content: "", languageId: "plaintext" }),
    },
    languages: {
      setTextDocumentLanguage: async (doc) => doc,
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
        return undefined;
      },
      showWarningMessage: async (message) => {
        warnings.push(message);
        return undefined;
      },
      showErrorMessage: async (message) => {
        errors.push(message);
        return errorChoiceQueue.length ? errorChoiceQueue.shift() : undefined;
      },
      showQuickPick: async (values) => values[0],
      showInputBox: async (options) => {
        if (inputBoxQueue.length) {
          const val = inputBoxQueue.shift();
          if (typeof val === "string" && options?.validateInput) {
            const problem = options.validateInput(val);
            if (problem) throw new Error(`unexpected validation error: ${problem}`);
          }
          return val;
        }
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
        toString: () => `${parts.scheme}:${parts.path}`,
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

  const stateMap = new Map();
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
    commands,
    infos,
    warnings,
    errors,
    output,
    api,
    items: (parent) =>
      provider.getChildren(parent).map((node) => ({
        node,
        item: provider.getTreeItem(node),
      })),
    close: () => context.subscriptions.forEach((item) => item.dispose()),
  };
}

test("rnDisplay covers ok, degraded, unavailable+message, component detail only, and empty states (COMM-08, UI-10)", () => {
  const { rnDisplay } = loadTree();

  // 1) ok with health metadata
  const okView = rnDisplay({
    available: true,
    health: {
      status: "ok",
      rpcVersion: "0.1",
      forkCommit: "1234567890abcdef",
      upstreamCommit: "fedcba0987654321",
      hostId: "win-host-1",
    },
    message: null,
  });
  assert.match(okView.description, /^ok · RPC 0\.1 \(1234567\)$/);
  assert.match(okView.tooltip, /RPC 버전: 0\.1/);
  assert.match(okView.tooltip, /Host: win-host-1/);
  assert.match(okView.tooltip, /Fork Commit: 1234567/);
  assert.match(okView.tooltip, /Upstream Commit: fedcba0/);

  // 2) degraded is visually distinct from ok and includes reason
  const degView = rnDisplay({
    available: true,
    health: {
      status: "degraded",
      rpcVersion: "0.1",
      forkCommit: "aaaaaaa1111",
      upstreamCommit: "bbbbbbb2222",
      hostId: "nas-host",
    },
    message: "RPC version mismatch",
  });
  assert.notEqual(degView.description, okView.description);
  assert.match(degView.description, /^degraded · RPC 0\.1 \(aaaaaaa\) — RPC version mismatch$/);
  assert.match(degView.tooltip, /RN 상태: degraded/);
  assert.match(degView.tooltip, /RPC version mismatch/);
  assert.match(degView.tooltip, /Host: nas-host/);
  assert.match(degView.tooltip, /Upstream Commit: bbbbbbb/);

  // 3) unavailable + message prioritizes rn.status message over component detail
  const unavailMsg = rnDisplay(
    {
      available: false,
      health: null,
      message: "RN fork incompatible",
    },
    { status: "unavailable", detail: "older component detail" },
  );
  assert.equal(unavailMsg.description, "unavailable (RN fork incompatible)");
  assert.match(unavailMsg.tooltip, /RN fork incompatible/);

  // 4a) unavailable without rn.status message falls back to component detail
  const fallbackComp = rnDisplay(
    { available: false, health: null, message: null },
    { status: "unavailable", detail: "pipe not found" },
  );
  assert.equal(fallbackComp.description, "unavailable (pipe not found)");
  assert.match(fallbackComp.tooltip, /pipe not found/);

  // 4b) component detail only (rnStatus undefined)
  const compOnly = rnDisplay(undefined, {
    status: "degraded",
    detail: "reconnecting to RN",
  });
  assert.equal(compOnly.description, "degraded — reconnecting to RN");
  assert.match(compOnly.tooltip, /reconnecting to RN/);

  // 5) neither rnStatus nor component
  const noneView = rnDisplay(undefined, undefined);
  assert.equal(noneView.description, "unavailable");
  assert.match(noneView.tooltip, /unavailable/);
});

test("rnSendResult validates message and all 7 DeliveryReceiptStatus values and rejects invalid status", () => {
  for (const status of [
    "accepted",
    "queued",
    "delivered",
    "held",
    "refused",
    "expired",
    "failed",
  ]) {
    const parsed = rnSendResult({
      message: { messageId: `msg-${status}` },
      receipt: {
        messageId: `msg-${status}`,
        status,
        updatedAt: "2026-12-27T07:00:00Z",
        reason: status === "refused" ? "session not attached" : null,
      },
    });
    assert.equal(parsed.receipt.status, status);
  }

  // Receipt may be omitted or null
  assert.equal(
    rnSendResult({ message: { messageId: "msg-no-receipt" }, receipt: null })
      .message.messageId,
    "msg-no-receipt",
  );
  assert.equal(
    rnSendResult({ message: { messageId: "msg-undef-receipt" } }).message
      .messageId,
    "msg-undef-receipt",
  );

  // Invalid receipt status must be rejected
  for (const badStatus of ["completed", "succeeded", "unknown", "", 42, null]) {
    assert.throws(
      () =>
        rnSendResult({
          message: { messageId: "msg-bad" },
          receipt: {
            messageId: "msg-bad",
            status: badStatus,
            updatedAt: "2026-12-27T07:00:00Z",
          },
        }),
      (e) => e.code === "protocol",
    );
  }

  // Missing messageId or malformed receipt fields must be rejected
  assert.throws(
    () => rnSendResult({ message: { messageId: "" } }),
    (e) => e.code === "protocol",
  );
  assert.throws(
    () =>
      rnSendResult({
        message: { messageId: "msg-1" },
        receipt: { messageId: "msg-1", status: "queued" },
      }),
    (e) => e.code === "protocol",
  );
  assert.throws(
    () =>
      rnSendResult({
        message: { messageId: "msg-1" },
        receipt: {
          messageId: "msg-1",
          status: "queued",
          updatedAt: "2026-12-27T07:00:00Z",
          reason: 123,
        },
      }),
    (e) => e.code === "protocol",
  );
});

test("RnReceiptLog caps entries at 20, formats without '완료', and deduplicates by messageId (COMM-05, DELEG-09)", () => {
  assert.equal(MAX_RN_RECEIPTS, 20);
  const log = new RnReceiptLog();
  for (let i = 1; i <= 25; i++) {
    const id = `msg${String(i).padStart(5, "0")}-abcdef1234`;
    log.record({
      message: { messageId: id },
      receipt: {
        messageId: id,
        status: i % 2 === 0 ? "delivered" : "queued",
        updatedAt: "2026-12-27T07:00:00Z",
        reason: i === 25 ? "forwarded to mailbox" : null,
      },
    });
  }
  const items = log.list();
  assert.equal(items.length, 20);
  assert.equal(items[0].messageId, "msg00025-abcdef1234");
  assert.equal(items[19].messageId, "msg00006-abcdef1234");

  // Re-recording an existing messageId updates it in place without growing count
  log.record({
    message: { messageId: "msg00006-abcdef1234" },
    receipt: {
      messageId: "msg00006-abcdef1234",
      status: "refused",
      updatedAt: "2026-12-27T07:05:00Z",
      reason: "target offline",
    },
  });
  assert.equal(log.list().length, 20);
  assert.equal(log.list()[0].messageId, "msg00006-abcdef1234");
  assert.equal(log.list()[0].status, "refused");

  const treeItem = formatReceiptItem(log.list()[0]);
  assert.equal(treeItem.label, "msg00006");
  assert.equal(treeItem.description, "refused · target offline");
  assert.ok(!treeItem.label.includes("완료"));
  assert.ok(!treeItem.description.includes("완료"));
  assert.ok(!treeItem.tooltip.includes("완료"));

  const summary = formatRnSendSummary({
    message: { messageId: "msg00025-abcdef1234" },
    receipt: {
      messageId: "msg00025-abcdef1234",
      status: "delivered",
      updatedAt: "2026-12-27T07:00:00Z",
      reason: "mailbox accepted",
    },
  });
  assert.match(summary, /접수됨 \(msg00025-abcdef1234\)/);
  assert.match(summary, /Receipt 상태: delivered/);
  assert.match(summary, /사유: mailbox accepted/);
  assert.ok(!summary.includes("완료"));
});

test("telos.rnSend command sends with QuickInput, reuses idempotencyKey on retry, renders Receipt under RN node, and shows Unavailable when RN is absent", async (t) => {
  const env = await environment();
  t.after(env.close);

  const sendCalls = [];
  let mode = "fail-once";
  const fakeServer = await server((r, s) => {
    switch (r.method) {
      case "core.hello":
        return reply(s, r, hello);
      case "core.health":
        return reply(s, r, {
          ...health,
          components: [
            ...health.components,
            { name: "rn", status: "ok", detail: "RPC 0.1" },
          ],
        });
      case "rn.status":
        return reply(s, r, {
          available: true,
          health: {
            status: "ok",
            rpcVersion: "0.1",
            forkCommit: "1234567890",
            upstreamCommit: "abcdef1234",
            hostId: "fixture-host",
          },
          message: null,
        });
      case "rn.send":
        sendCalls.push(r.params);
        if (mode === "fail-once") {
          mode = "ok";
          return replyError(s, r, "unavailable", "RN reconnecting");
        }
        if (mode === "unavailable") {
          return replyError(s, r, "unavailable", "RN is not connected");
        }
        return reply(s, r, {
          message: { messageId: "abcdefgh12345678" },
          receipt: {
            messageId: "abcdefgh12345678",
            status: "queued",
            updatedAt: "2026-12-27T07:10:00Z",
            reason: "awaiting session poll",
          },
        });
      default:
        return reply(s, r, {});
    }
  }, env.location.endpoint);
  t.after(fakeServer.close);

  const origConnect = CoreConnection.prototype.connect;
  CoreConnection.prototype.connect = function (root, options, start) {
    return origConnect.call(this, root, { ...options, env: env.env }, start);
  };
  t.after(() => {
    CoreConnection.prototype.connect = origConnect;
  });

  const fixture = loadExtensionUi({
    root: env.root,
    inputBoxes: [
      // First invocation (blank TTL -> defaults to 300)
      "fixture-host",
      "claude",
      "sess-native-1",
      "fp-abc123",
      "상태를 확인해 주세요.",
      "",
      // Second invocation (RN unavailable, user declines retry)
      "fixture-host",
      "codex",
      "sess-native-2",
      "fp-def456",
      "두 번째 메시지",
      "120",
    ],
    errorChoices: ["다시 시도", undefined],
  });
  t.after(() => fixture.close());

  await fixture.commands.get("telosWeaver.connect")();
  assert.ok(fixture.commands.has("telos.rnSend"));

  // 1) First send: fails once with unavailable, retries with same idempotencyKey and succeeds
  await fixture.commands.get("telos.rnSend")();
  assert.equal(sendCalls.length, 2);
  assert.equal(sendCalls[0].idempotencyKey, sendCalls[1].idempotencyKey);
  assert.deepEqual(sendCalls[0].endpoint, {
    hostId: "fixture-host",
    provider: "claude",
    nativeSessionId: "sess-native-1",
    fingerprint: "fp-abc123",
  });
  assert.equal(sendCalls[0].text, "상태를 확인해 주세요.");
  assert.equal(sendCalls[0].ttlSecs, 300);

  const summaryMsg = fixture.infos.find((m) => m.includes("abcdefgh12345678"));
  assert.ok(summaryMsg);
  assert.match(summaryMsg, /접수됨 \(abcdefgh12345678\)/);
  assert.match(summaryMsg, /Receipt 상태: queued/);
  assert.match(summaryMsg, /사유: awaiting session poll/);
  assert.ok(!summaryMsg.includes("완료"));

  // Verify TreeView RN node has receipt child
  const healthRoot = fixture.items().find((r) => r.node.kind === "health-root").node;
  const rnNode = fixture.items(healthRoot).find((r) => r.node.kind === "rn-root");
  assert.ok(rnNode);
  assert.equal(rnNode.item.label, "rn");
  const receiptNodes = fixture.items(rnNode.node);
  assert.equal(receiptNodes.length, 1);
  assert.equal(receiptNodes[0].item.label, "abcdefgh");
  assert.equal(receiptNodes[0].item.description, "queued · awaiting session poll");
  assert.ok(!receiptNodes[0].item.description.includes("완료"));
  assert.ok(!receiptNodes[0].item.tooltip.includes("완료"));

  // 2) Second send when RN is unavailable: shows Unavailable error, uses fresh idempotencyKey, does not append receipt
  mode = "unavailable";
  await fixture.commands.get("telos.rnSend")();
  assert.equal(sendCalls.length, 3);
  assert.notEqual(sendCalls[2].idempotencyKey, sendCalls[0].idempotencyKey);
  assert.equal(sendCalls[2].ttlSecs, 120);
  assert.ok(fixture.errors.some((m) => m.includes("unavailable")));
  assert.equal(fixture.api.rnReceipts().length, 1);
});
