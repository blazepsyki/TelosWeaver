// Task detail formatting and multi-chunk Artifact/Diff reading tests (Spec §17; UI-04, UI-06, GIT-04).
const { test } = require("node:test");
const assert = require("node:assert/strict");
const Module = require("node:module");
const { CoreClient } = require("../dist/client");
const { server, reply, sampleTask, sampleRun } = require("./helpers.cjs");

function loadDocuments() {
  const vscodeStub = {
    Uri: {
      from: (parts) => ({ ...parts, toString: () => `${parts.scheme}:${parts.path}?${parts.query}` }),
    },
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
    delete require.cache[require.resolve("../dist/documents")];
    return require("../dist/documents");
  } finally {
    Module._load = originalLoad;
  }
}

test("readArtifactAll reads multiple Base64 chunks until eof and concatenates exact UTF-8 bytes", async (t) => {
  const { readArtifactAll, decodeArtifactText } = loadDocuments();
  const fullText = "--- a/foo.ts\n+++ b/foo.ts\n@@ -1 +1 @@\n-이전 한글\n+새 한글\n";
  const fullBytes = Buffer.from(fullText, "utf8");
  const offsets = [];
  const fixture = await server((r, s) => {
    if (r.method === "artifacts.read") {
      const { offset, limit } = r.params;
      offsets.push(offset);
      const slice = fullBytes.subarray(offset, offset + limit);
      const eof = offset + slice.length >= fullBytes.length;
      reply(s, r, {
        contentType: "text/x-diff",
        totalBytes: fullBytes.length,
        offset,
        dataBase64: slice.toString("base64"),
        eof,
      });
    } else {
      reply(s, r, {});
    }
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());

  // Use small chunk size (10 bytes) to exercise multi-chunk UTF-8 reassembly
  const loaded = await readArtifactAll(
    client,
    { artifactId: "art-diff", versionId: "ver-1" },
    10,
  );
  assert.ok(offsets.length > 3);
  assert.equal(loaded.contentType, "text/x-diff");
  assert.equal(loaded.totalBytes, fullBytes.length);
  assert.equal(decodeArtifactText(loaded), fullText);
});

test("readArtifactAll fails closed on mismatched offset or empty non-eof chunk", async (t) => {
  const { readArtifactAll } = loadDocuments();
  for (const mode of ["offset", "empty"]) {
    const fixture = await server((r, s) => {
      reply(s, r, {
        contentType: "text/plain",
        totalBytes: 100,
        offset: mode === "offset" ? 5 : 0,
        dataBase64: "",
        eof: false,
      });
    });
    const client = await CoreClient.connect(fixture.address);
    try {
      await assert.rejects(
        readArtifactAll(client, { artifactId: "a", versionId: "v" }, 16),
        (e) => e.code === "protocol",
      );
    } finally {
      client.close();
      await fixture.close();
    }
  }
});

test("workspace-diff and diff artifacts resolve to diff language and .diff extension", () => {
  const { isDiffArtifact, artifactLanguageId, artifactExtension, decodeArtifactText } =
    loadDocuments();
  assert.equal(isDiffArtifact({ outputName: "workspace-diff", kind: "text" }), true);
  assert.equal(artifactLanguageId({ outputName: "workspace-diff" }), "diff");
  assert.equal(artifactExtension({ outputName: "workspace-diff" }), ".diff");
  assert.equal(artifactLanguageId({ kind: "diff" }), "diff");
  assert.equal(artifactLanguageId({ kind: "structured", contentType: "application/json" }), "json");
  assert.equal(artifactLanguageId({ contentType: "text/markdown" }), "markdown");
  assert.match(
    decodeArtifactText({
      contentType: "application/octet-stream",
      totalBytes: 4,
      data: Buffer.from([0, 1, 2, 3]),
    }),
    /바이너리 Artifact/,
  );
});

test("formatTaskDetail renders contract, artifacts, snapshots, runs, validations, and approvals", () => {
  const { formatTaskDetail } = loadDocuments();
  const detail = {
    task: sampleTask({
      id: "task-detail-1",
      status: "WaitingUser",
      wait: {
        resumeStatus: "Validating",
        waitingFor: ["appr-1"],
        deadline: "2026-12-27T01:00:00Z",
      },
      inputs: [
        { name: "spec", source: "artifact", ref: { artifactId: "art-in", versionId: "v-1" } },
      ],
      validation: [
        {
          id: "val-cmd",
          kind: "command",
          parameters: { name: "test" },
          required: true,
          revision: 1,
          targetOutputNames: ["answer"],
        },
      ],
    }),
    runs: [sampleRun({ runId: "run-9", taskId: "task-detail-1", status: "Succeeded", outcome: "succeeded" })],
    results: [],
    artifacts: [
      {
        artifactId: "art-diff",
        versionId: "v-diff",
        taskId: "task-detail-1",
        taskRevision: 1,
        runId: "run-9",
        outputName: "workspace-diff",
        kind: "diff",
        contentType: "text/x-diff",
        sizeBytes: 128,
        checksum: "sha256:abcd",
        storageUri: "artifact://sha256/abcd",
        createdAt: "2026-12-27T00:01:00Z",
      },
    ],
    validations: [
      {
        validationId: "vj-1",
        taskId: "task-detail-1",
        taskRevision: 1,
        contract: {
          id: "val-cmd",
          kind: "command",
          parameters: {},
          required: true,
          revision: 1,
          targetOutputNames: ["answer"],
        },
        targets: [{ artifactId: "art-diff", versionId: "v-diff" }],
        status: "Finished",
        verdict: "passed",
        message: "all checks ok",
        evidence: [{ artifactId: "art-log", versionId: "v-log" }],
        stateVersion: 2,
        createdAt: "2026-12-27T00:01:10Z",
        finishedAt: "2026-12-27T00:01:20Z",
      },
    ],
    approvals: [
      {
        approvalId: "appr-1",
        planId: "plan-1",
        taskId: "task-detail-1",
        runId: "run-9",
        kind: "result-review",
        state: "Pending",
        userOnly: true,
        policyRevision: "sha256:pol",
        targets: [{ artifactId: "art-diff", versionId: "v-diff" }],
        action: { action: "git-merge", target: "main", argsDigest: "sha256:args" },
        stateVersion: 1,
        createdAt: "2026-12-27T00:01:25Z",
      },
    ],
    snapshots: [
      {
        snapshotId: "snap-1",
        taskId: "task-detail-1",
        runId: "run-9",
        strategy: "capsule",
        fallback: {
          requested: "native-fork",
          used: "capsule",
          capability: "native_fork",
          reason: "unsupported",
        },
        environment: {
          hostId: "fixture-host",
          workspaceId: "ws-1",
          cwd: "C:/worktree",
          executablePath: "C:/codex.exe",
          cliVersion: "0.180.0",
        },
        git: {
          gitRoot: "C:/repo",
          baseCommit: "abc123",
          branch: "master",
          staged: [],
          unstaged: ["a.ts"],
          untracked: [],
          recordedAt: "2026-12-27T00:00:05Z",
        },
        instructions: [{ path: "AGENTS.md", scope: "project", digest: "sha256:inst" }],
        inputs: [{ name: "spec", version: { artifactId: "art-in", versionId: "v-1" } }],
        selected: [],
        assumptions: [],
        exclusions: [],
        issues: [{ kind: "stale", subject: "spec", detail: "newer revision exists", blocking: false }],
        contract: {
          planRevision: 1,
          taskRevision: 1,
          policyRevision: "sha256:pol",
          configDigest: "sha256:cfg",
          permissionDigest: "sha256:perm",
          budgetDigest: "sha256:bud",
          validationDigest: "sha256:val",
        },
        createdAt: "2026-12-27T00:00:05Z",
      },
    ],
    diffs: [],
    cursor: 42,
  };

  const md = formatTaskDetail(detail);
  assert.match(md, /# Task 상세: task-detail-1/);
  assert.match(md, /대기 대상.*appr-1/);
  assert.match(md, /art-in\/v-1/);
  assert.match(md, /workspace-diff.*\[Diff\]/);
  assert.match(md, /run-9.*Succeeded/);
  assert.match(md, /전략 대체: native-fork → capsule/);
  assert.match(md, /vj-1.*passed/);
  assert.match(md, /appr-1.*사용자 전용.*Pending/);
  assert.match(md, /조회 Journal 커서.*42/);
});
