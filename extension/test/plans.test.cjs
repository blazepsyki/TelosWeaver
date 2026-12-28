// PlanStore, JournalFeed, workspaceState persistence, resync and idempotency tests (Spec §14.3, §17; UI-01, UI-07).
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { CoreClient } = require("../dist/client");
const { JournalFeed } = require("../dist/journalFeed");
const { PlanStore, IdempotentAction, KNOWN_PLANS_KEY } = require("../dist/planStore");
const {
  server,
  reply,
  replyError,
  notify,
  samplePlan,
  sampleTask,
  sampleRun,
} = require("./helpers.cjs");

function memoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    get: (key) => map.get(key),
    update: (key, value) => {
      map.set(key, value);
    },
    dump: () => Object.fromEntries(map.entries()),
  };
}

const waitFor = async (predicate, timeoutMs = 3000) => {
  const until = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > until) throw new Error("condition timeout");
    await new Promise((r) => setTimeout(r, 10));
  }
};

test("JournalFeed binds synchronously on same-chunk replay, deduplicates cursor, and filters foreign subscriptions", async (t) => {
  const fixture = await server((r, s) => {
    if (r.method !== "journal.subscribe") return reply(s, r, {});
    const frames = [
      JSON.stringify({
        protocolVersion: "1.0",
        requestId: r.requestId,
        result: { subscriptionId: "jsub-1" },
      }) + "\n",
      JSON.stringify({
        protocolVersion: "1.0",
        method: "journal.entry",
        params: {
          subscriptionId: "foreign",
          entry: {
            sequence: 99,
            recordedAt: "2026-12-27T00:00:00Z",
            scope: { planId: "plan-other" },
            kind: "control",
            entityVersion: 0,
            payload: { event: "ignored" },
          },
        },
      }) + "\n",
      // Already-applied sequence <= cursor (5) must be ignored
      JSON.stringify({
        protocolVersion: "1.0",
        method: "journal.entry",
        params: {
          subscriptionId: "jsub-1",
          entry: {
            sequence: 5,
            recordedAt: "2026-12-27T00:00:00Z",
            scope: { planId: "plan-1" },
            kind: "control",
            entityVersion: 0,
            payload: { event: "duplicate" },
          },
        },
      }) + "\n",
      JSON.stringify({
        protocolVersion: "1.0",
        method: "journal.entry",
        params: {
          subscriptionId: "jsub-1",
          entry: {
            sequence: 6,
            recordedAt: "2026-12-27T00:00:01Z",
            scope: { planId: "plan-1" },
            kind: "control",
            entityVersion: 0,
            payload: { event: "master-turn-finished", messageId: "m1", runId: "run-m1", runStatus: "Succeeded" },
          },
        },
      }) + "\n",
    ];
    s.write(frames.join(""));
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());
  const received = [];
  const feed = new JournalFeed(
    client,
    "plan-1",
    5,
    (entry) => received.push(entry.sequence),
    () => assert.fail("unexpected close"),
  );
  t.after(() => feed.dispose());
  await feed.start();
  await waitFor(() => received.length === 1);
  assert.deepEqual(received, [6]);
  assert.equal(feed.lastSequence, 6);
  feed.dispose();
});

test("PlanStore inspects, subscribes from returned cursor, updates Tasks/Runs live and logs Control turns", async (t) => {
  const subscribeCursors = [];
  let activeSocket;
  const fixture = await server((r, s) => {
    activeSocket = s;
    if (r.method === "plans.inspect") {
      reply(s, r, {
        plan: samplePlan("plan-1", "목표 테스트"),
        tasks: [sampleTask({ id: "task-1", status: "Running", stateVersion: 2 })],
        runs: [sampleRun({ runId: "run-1", taskId: "task-1", status: "Running", stateVersion: 1 })],
        pendingInterventions: 0,
        cursor: 10,
      });
    } else if (r.method === "journal.subscribe") {
      subscribeCursors.push(r.params);
      reply(s, r, { subscriptionId: "sub-plan-1" });
    } else {
      reply(s, r, {});
    }
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());

  const storage = memoryStorage();
  const store = new PlanStore(storage, 0);
  const controls = [];
  store.on("control", (line) => controls.push(line));

  await store.trackPlan("C:/proj", "plan-1", client);
  assert.deepEqual(subscribeCursors, [{ planId: "plan-1", afterSequence: 10 }]);
  assert.deepEqual(store.knownPlanIds("C:/proj"), ["plan-1"]);

  // Push live journal entries: task-changed, run-changed, control (finished & failed)
  notify(activeSocket, "journal.entry", {
    subscriptionId: "sub-plan-1",
    entry: {
      sequence: 11,
      recordedAt: "2026-12-27T00:02:00Z",
      scope: { planId: "plan-1", taskId: "task-1" },
      kind: "task-changed",
      entityVersion: 3,
      payload: {
        task: sampleTask({ id: "task-1", status: "Executed", stateVersion: 3 }),
      },
    },
  });
  notify(activeSocket, "journal.entry", {
    subscriptionId: "sub-plan-1",
    entry: {
      sequence: 12,
      recordedAt: "2026-12-27T00:02:05Z",
      scope: { planId: "plan-1", taskId: "task-1", runId: "run-1" },
      kind: "run-changed",
      entityVersion: 2,
      payload: {
        run: sampleRun({
          runId: "run-1",
          taskId: "task-1",
          status: "Succeeded",
          outcome: "succeeded",
          stateVersion: 2,
        }),
      },
    },
  });
  notify(activeSocket, "journal.entry", {
    subscriptionId: "sub-plan-1",
    entry: {
      sequence: 13,
      recordedAt: "2026-12-27T00:02:10Z",
      scope: { planId: "plan-1" },
      kind: "control",
      entityVersion: 0,
      payload: {
        event: "master-turn-finished",
        messageId: "msg-1",
        runId: "run-m1",
        runStatus: "Succeeded",
      },
    },
  });
  notify(activeSocket, "journal.entry", {
    subscriptionId: "sub-plan-1",
    entry: {
      sequence: 14,
      recordedAt: "2026-12-27T00:02:15Z",
      scope: { planId: "plan-1" },
      kind: "control",
      entityVersion: 0,
      payload: {
        event: "master-turn-failed",
        messageId: "msg-2",
        error: "provider unavailable",
      },
    },
  });

  await waitFor(() => controls.length === 2);
  const snap = store.getPlan("plan-1");
  assert.equal(snap.cursor, 14);
  assert.equal(snap.tasks.get("task-1").status, "Executed");
  assert.equal(snap.runs.get("run-1").status, "Succeeded");
  assert.match(controls[0], /마스터 Turn 종료.*msg-1.*run-m1.*Succeeded/);
  assert.match(controls[1], /마스터 Turn 실패.*msg-2.*provider unavailable/);

  // 열린 질문은 개수에 바로 반영하고 알립니다. 마지막 마스터 Turn 표시는 그대로입니다.
  const questions = [];
  store.on("question", (planId, line) => questions.push([planId, line]));
  const pending = snap.pendingInterventions;
  const control = (sequence, payload) =>
    notify(activeSocket, "journal.entry", {
      subscriptionId: "sub-plan-1",
      entry: {
        sequence,
        recordedAt: "2026-12-27T00:03:00Z",
        scope: { planId: "plan-1" },
        kind: "control",
        entityVersion: 0,
        payload,
      },
    });
  control(15, {
    event: "user-question-opened",
    questionId: "plan-1-q1",
    question: "끝낼까요?",
  });
  await waitFor(() => controls.length === 3);
  assert.equal(store.getPlan("plan-1").pendingInterventions, pending + 1);
  assert.equal(questions[0][0], "plan-1");
  assert.match(questions[0][1], /끝낼까요/);
  assert.equal(
    store.getPlan("plan-1").lastMasterTurn.event,
    "master-turn-failed",
  );
  control(16, { event: "user-question-answered", questionId: "plan-1-q1" });
  await waitFor(() => controls.length === 4);
  assert.equal(store.getPlan("plan-1").pendingInterventions, pending);

  // 원본 반영 승인도 개수에 넣고 알립니다. 마스터가 결정할 수 있는 요청은 사용자에게 묻지 않습니다 (GIT-05).
  const merges = [];
  store.on("merge", (_planId, line) => merges.push(line));
  const requested = {
    event: "source-merge-requested",
    approvalId: "approval-1",
    taskId: "w1",
    summary: "작업 w1의 결과를 master Branch에 반영할까요?",
    reason: "바뀐 파일 1개: out.txt",
  };
  control(17, { ...requested, userOnly: true });
  await waitFor(() => controls.length === 5);
  assert.equal(store.getPlan("plan-1").pendingInterventions, pending + 1);
  assert.equal(questions.length, 2);
  assert.match(questions[1][1], /반영할까요\? \(바뀐 파일 1개: out\.txt\)/);
  const finished = {
    event: "source-merge-finished",
    approvalId: "approval-1",
    taskId: "w1",
    branch: "master",
  };
  control(18, { ...finished, status: "conflict", files: ["out.txt"] });
  await waitFor(() => controls.length === 6);
  assert.equal(store.getPlan("plan-1").pendingInterventions, pending);
  assert.match(merges[0], /충돌한 파일: out\.txt/);
  control(19, { ...requested, userOnly: false });
  control(20, { ...finished, status: "merged" });
  control(21, { ...requested, userOnly: true });
  control(22, { ...finished, status: "failed", reason: "이유" });
  await waitFor(() => controls.length === 10);
  assert.equal(questions.length, 3);
  assert.equal(merges.length, 2);
  assert.match(controls[9], /반영하지 못했습니다\. 이유/);
  store.clearLive();
  assert.equal(store.allPlans().length, 0);
  // Persisted IDs survive clearLive() for reload/reconnect (UI-07)
  assert.deepEqual(store.knownPlanIds("C:/proj"), ["plan-1"]);
});

test("PlanStore re-inspects and re-subscribes on cursor_expired and unexpected subscription close", async (t) => {
  let inspectCount = 0;
  let subscribeCount = 0;
  const fixture = await server((r, s) => {
    if (r.method === "plans.inspect") {
      inspectCount++;
      const cursor = inspectCount === 1 ? 5 : inspectCount === 2 ? 20 : 35;
      reply(s, r, {
        plan: samplePlan("plan-resync", `Resync #${inspectCount}`),
        tasks: [sampleTask({ id: "t1", status: inspectCount >= 3 ? "Completed" : "Running" })],
        runs: [],
        pendingInterventions: 0,
        cursor,
      });
    } else if (r.method === "journal.subscribe") {
      subscribeCount++;
      if (subscribeCount === 1) {
        // First subscribe hits cursor_expired
        replyError(s, r, "cursor_expired", "pruned");
      } else if (subscribeCount === 2) {
        // Second subscribe succeeds, then closes with events_unavailable
        reply(s, r, { subscriptionId: "sub-2" });
        notify(s, "runs.subscriptionClosed", {
          subscriptionId: "sub-2",
          reason: "events_unavailable",
          lastSequence: 20,
        });
      } else {
        reply(s, r, { subscriptionId: "sub-3" });
      }
    } else {
      reply(s, r, {});
    }
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());

  const store = new PlanStore(memoryStorage(), 10);
  await store.trackPlan("C:/proj", "plan-resync", client);
  await waitFor(() => inspectCount === 3 && subscribeCount === 3);
  assert.equal(store.getPlan("plan-resync").cursor, 35);
  assert.equal(store.getPlan("plan-resync").tasks.get("t1").status, "Completed");
  store.clearLive();
});

test("PlanStore rehydrates saved Plan IDs on reload and reports missing Plans honestly as not_found", async (t) => {
  const fixture = await server((r, s) => {
    if (r.method === "plans.inspect") {
      if (r.params.planId === "plan-missing") {
        replyError(s, r, "not_found", "unknown Plan");
      } else {
        reply(s, r, {
          plan: samplePlan(r.params.planId, "복원된 Plan"),
          tasks: [],
          runs: [],
          pendingInterventions: 1,
          cursor: 3,
        });
      }
    } else if (r.method === "journal.subscribe") {
      reply(s, r, { subscriptionId: `sub-${r.params.planId}` });
    } else {
      reply(s, r, {});
    }
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());

  const storage = memoryStorage({
    [KNOWN_PLANS_KEY]: { "C:/proj": ["plan-ok", "plan-missing"] },
  });
  const store = new PlanStore(storage, 0);
  await store.rehydrate(client, "C:/proj");
  assert.equal(store.getPlan("plan-ok").status, "ready");
  assert.equal(store.getPlan("plan-ok").pendingInterventions, 1);
  assert.equal(store.getPlan("plan-missing").status, "not_found");
  assert.match(store.getPlan("plan-missing").errorMessage, /not_found/);
  store.clearLive();
});

test("IdempotentAction uses a fresh key per action and reuses the same key on retry", async (t) => {
  const receivedKeys = [];
  let failFirst = true;
  const fixture = await server((r, s) => {
    if (r.method === "plans.message") {
      receivedKeys.push(r.params.idempotencyKey);
      if (failFirst) {
        failFirst = false;
        replyError(s, r, "unavailable", "transient");
      } else {
        reply(s, r, { messageId: "msg-ok" });
      }
    } else {
      reply(s, r, {});
    }
  });
  t.after(fixture.close);
  const client = await CoreClient.connect(fixture.address);
  t.after(() => client.close());

  const action1 = new IdempotentAction("plan-message", (key) =>
    client.sendPlanMessage({ idempotencyKey: key, planId: "plan-1", text: "안녕" }),
  );
  await assert.rejects(action1.run(), (e) => e.code === "unavailable");
  const retryResult = await action1.run();
  assert.equal(retryResult.messageId, "msg-ok");
  assert.equal(action1.attemptCount, 2);

  const action2 = new IdempotentAction("plan-message", (key) =>
    client.sendPlanMessage({ idempotencyKey: key, planId: "plan-1", text: "다음" }),
  );
  await action2.run();

  assert.equal(receivedKeys.length, 3);
  assert.equal(receivedKeys[0], receivedKeys[1], "retry must reuse idempotencyKey");
  assert.notEqual(receivedKeys[0], receivedKeys[2], "new action must use fresh idempotencyKey");
});
