// Plan state store, workspace persistence, live Journal updates, and idempotent actions (Spec §9.4, §14.3, §17; UI-01, UI-07).
import { randomUUID } from "node:crypto";
import { EventEmitter } from "node:events";
import { ConnectionError, CoreClient, record } from "./client";
import { JournalCloseReason, JournalFeed } from "./journalFeed";
import type { JournalEntry } from "./generated/ApiJournalEntryParams";
import type { Plan, RunRecord, TaskRecord } from "./generated/ApiPlansInspectResult";

export const KNOWN_PLANS_KEY = "telosWeaver.knownPlans.v1";

export interface KnownPlanStorage {
  get<T>(key: string): T | undefined;
  update(key: string, value: unknown): Thenable<void> | Promise<void> | void;
}

export interface MasterTurnNote {
  event: string;
  messageId?: string;
  runId?: string;
  runStatus?: string;
  error?: string;
  recordedAt: string;
}

export interface PlanSnapshot {
  planId: string;
  status: "loading" | "ready" | "not_found" | "error";
  plan?: Plan;
  tasks: Map<string, TaskRecord>;
  runs: Map<string, RunRecord>;
  pendingInterventions: number;
  cursor: number;
  errorMessage?: string;
  lastMasterTurn?: MasterTurnNote;
}

/** 변경 요청마다 새 멱등 키를 만들고, 같은 사용자 작업의 재시도에는 같은 키를 재사용합니다 (§17, SAFE-13). */
export function newIdempotencyKey(action: string): string {
  return `ext-${action}-${randomUUID()}`;
}

export class IdempotentAction<T> {
  readonly key: string;
  private attempts = 0;

  constructor(
    action: string,
    private readonly execute: (idempotencyKey: string) => Promise<T>,
  ) {
    this.key = newIdempotencyKey(action);
  }

  get attemptCount(): number {
    return this.attempts;
  }

  run(): Promise<T> {
    this.attempts += 1;
    return this.execute(this.key);
  }
}

export function formatControlEntry(planId: string, entry: JournalEntry): string {
  const payload = entry.payload;
  const event = typeof payload.event === "string" ? payload.event : "unknown";
  const messageId =
    typeof payload.messageId === "string" ? payload.messageId : undefined;
  if (event === "master-turn-finished") {
    const runId = typeof payload.runId === "string" ? payload.runId : "-";
    const runStatus =
      typeof payload.runStatus === "string" ? payload.runStatus : "-";
    return `[Plan ${planId}] 마스터 Turn 종료 (message=${messageId ?? "-"}, run=${runId}, status=${runStatus})`;
  }
  if (event === "master-turn-failed") {
    const rawError =
      typeof payload.error === "string"
        ? payload.error.replace(/\s+/g, " ").slice(0, 300)
        : "원인 미상";
    return `[Plan ${planId}] 마스터 Turn 실패 (message=${messageId ?? "-"}): ${rawError}`;
  }
  if (event === "user-question-opened") {
    const question =
      typeof payload.question === "string"
        ? payload.question.replace(/\s+/g, " ").slice(0, 300)
        : "-";
    return `[Plan ${planId}] 사용자 질문: ${question}`;
  }
  if (event === "user-question-answered") {
    return `[Plan ${planId}] 사용자 질문에 답했습니다.`;
  }
  const oneLine = (value: unknown) =>
    typeof value === "string" ? value.replace(/\s+/g, " ").slice(0, 300) : "-";
  if (event === "source-merge-requested") {
    return `[Plan ${planId}] ${oneLine(payload.summary)} (${oneLine(payload.reason)})`;
  }
  if (event === "source-merge-finished") {
    const what = `작업 ${oneLine(payload.taskId)}의 결과를 ${oneLine(payload.branch)} Branch에`;
    switch (payload.status) {
      case "merged":
        return `[Plan ${planId}] ${what} 반영했습니다.`;
      case "denied":
        return `[Plan ${planId}] ${what} 반영하지 않기로 했습니다.`;
      case "conflict":
        return `[Plan ${planId}] ${what} 반영하지 못했습니다. 충돌한 파일: ${oneLine(Array.isArray(payload.files) ? payload.files.join(", ") : undefined)}. 원본은 그대로입니다.`;
      default:
        return `[Plan ${planId}] ${what} 반영하지 못했습니다. ${oneLine(payload.reason)}`;
    }
  }
  return `[Plan ${planId}] 제어 알림 (${event})`;
}

export class PlanStore extends EventEmitter {
  private snapshots = new Map<string, PlanSnapshot>();
  private feeds = new Map<string, JournalFeed>();
  private resyncTimers = new Map<string, NodeJS.Timeout>();
  private resyncAttempts = new Map<string, number>();
  private activeClient: CoreClient | undefined;
  private activeRoot: string | undefined;
  private generation = 0;

  constructor(
    private readonly storage: KnownPlanStorage,
    private readonly resyncBaseDelayMs = 200,
  ) {
    super();
  }

  knownPlanIds(root: string): string[] {
    const stored = this.storage.get<Record<string, unknown>>(KNOWN_PLANS_KEY);
    if (!record(stored)) return [];
    const list = stored[root];
    if (!Array.isArray(list)) return [];
    return list.filter(
      (item): item is string => typeof item === "string" && item.length > 0,
    );
  }

  private async saveKnownPlanIds(root: string, ids: string[]): Promise<void> {
    const existing = this.storage.get<Record<string, unknown>>(KNOWN_PLANS_KEY);
    const next: Record<string, string[]> = {};
    if (record(existing)) {
      for (const [k, v] of Object.entries(existing)) {
        if (Array.isArray(v)) {
          next[k] = v.filter(
            (item): item is string =>
              typeof item === "string" && item.length > 0,
          );
        }
      }
    }
    const deduped = Array.from(new Set(ids));
    if (deduped.length === 0) delete next[root];
    else next[root] = deduped;
    await this.storage.update(KNOWN_PLANS_KEY, next);
  }

  allPlans(): PlanSnapshot[] {
    return Array.from(this.snapshots.values());
  }

  getPlan(planId: string): PlanSnapshot | undefined {
    return this.snapshots.get(planId);
  }

  allTasks(): TaskRecord[] {
    const list: TaskRecord[] = [];
    for (const snap of this.snapshots.values()) {
      for (const task of snap.tasks.values()) list.push(task);
    }
    return list;
  }

  allRuns(): RunRecord[] {
    const list: RunRecord[] = [];
    for (const snap of this.snapshots.values()) {
      for (const run of snap.runs.values()) list.push(run);
    }
    return list;
  }

  /** 연결이 끊기거나 오류 상태가 되면 라이브 Snapshot과 구독을 비웁니다. 저장된 Plan ID 목록은 유지합니다 (UI-07). */
  clearLive(): void {
    ++this.generation;
    this.activeClient = undefined;
    this.activeRoot = undefined;
    for (const timer of this.resyncTimers.values()) clearTimeout(timer);
    this.resyncTimers.clear();
    this.resyncAttempts.clear();
    for (const feed of this.feeds.values()) feed.dispose();
    this.feeds.clear();
    this.snapshots.clear();
    this.emit("change");
  }

  /** Reload 또는 재연결 뒤 workspaceState에 보관한 Plan ID들을 다시 조회하고 Journal을 구독합니다 (UI-07). */
  async rehydrate(client: CoreClient, root: string): Promise<void> {
    this.clearLive();
    this.activeClient = client;
    this.activeRoot = root;
    const generation = this.generation;
    const ids = this.knownPlanIds(root);
    for (const id of ids) {
      this.snapshots.set(id, {
        planId: id,
        status: "loading",
        tasks: new Map(),
        runs: new Map(),
        pendingInterventions: 0,
        cursor: 0,
      });
    }
    this.emit("change");
    await Promise.allSettled(
      ids.map((id) => this.syncPlan(client, id, generation)),
    );
  }

  async trackPlan(
    root: string,
    planId: string,
    client?: CoreClient,
  ): Promise<void> {
    const ids = this.knownPlanIds(root);
    if (!ids.includes(planId)) {
      await this.saveKnownPlanIds(root, [...ids, planId]);
    }
    const targetClient = client ?? this.activeClient;
    if (targetClient && (this.activeRoot === undefined || this.activeRoot === root)) {
      this.activeClient = targetClient;
      this.activeRoot = root;
      await this.syncPlan(targetClient, planId, this.generation);
    }
  }

  async untrackPlan(root: string, planId: string): Promise<void> {
    const ids = this.knownPlanIds(root).filter((id) => id !== planId);
    await this.saveKnownPlanIds(root, ids);
    this.stopPlanFeed(planId);
    this.snapshots.delete(planId);
    this.emit("change");
  }

  async refreshAll(): Promise<void> {
    if (!this.activeClient || !this.activeRoot) return;
    const client = this.activeClient;
    const generation = this.generation;
    const ids = this.knownPlanIds(this.activeRoot);
    await Promise.allSettled(
      ids.map((id) => this.syncPlan(client, id, generation)),
    );
  }

  private stopPlanFeed(planId: string): void {
    const timer = this.resyncTimers.get(planId);
    if (timer) {
      clearTimeout(timer);
      this.resyncTimers.delete(planId);
    }
    const existing = this.feeds.get(planId);
    if (existing) {
      existing.dispose();
      this.feeds.delete(planId);
    }
  }

  async syncPlan(
    client: CoreClient,
    planId: string,
    generation = this.generation,
  ): Promise<void> {
    if (generation !== this.generation || client !== this.activeClient) return;
    this.stopPlanFeed(planId);
    const existing = this.snapshots.get(planId);
    if (!existing) {
      this.snapshots.set(planId, {
        planId,
        status: "loading",
        tasks: new Map(),
        runs: new Map(),
        pendingInterventions: 0,
        cursor: 0,
      });
      this.emit("change");
    }

    let inspected;
    try {
      inspected = await client.inspectPlan({ planId });
    } catch (error) {
      if (generation !== this.generation || client !== this.activeClient) return;
      const isNotFound =
        error instanceof ConnectionError && error.code === "not_found";
      this.snapshots.set(planId, {
        planId,
        status: isNotFound ? "not_found" : "error",
        tasks: new Map(),
        runs: new Map(),
        pendingInterventions: 0,
        cursor: 0,
        errorMessage: isNotFound
          ? "Core에서 이 Plan을 찾을 수 없습니다 (not_found)."
          : error instanceof Error
            ? error.message
            : "Plan을 조회하지 못했습니다.",
      });
      this.emit("change");
      return;
    }

    if (generation !== this.generation || client !== this.activeClient) return;
    const tasks = new Map<string, TaskRecord>();
    for (const task of inspected.tasks) {
      tasks.set(task.spec.id, task);
    }
    const runs = new Map<string, RunRecord>();
    for (const run of inspected.runs) {
      runs.set(run.runId, run);
    }
    const previousTurn = this.snapshots.get(planId)?.lastMasterTurn;
    this.snapshots.set(planId, {
      planId,
      status: "ready",
      plan: inspected.plan,
      tasks,
      runs,
      pendingInterventions: inspected.pendingInterventions,
      cursor: inspected.cursor,
      lastMasterTurn: previousTurn,
    });
    this.emit("change");

    // Subscribe to Journal starting from the cursor returned by `plans.inspect` (§14.3, §17).
    const feed = new JournalFeed(
      client,
      planId,
      inspected.cursor,
      (entry) => {
        if (generation !== this.generation || client !== this.activeClient)
          return;
        this.resyncAttempts.set(planId, 0);
        this.applyEntry(planId, entry);
      },
      (reason) => {
        if (generation !== this.generation || client !== this.activeClient)
          return;
        if (this.feeds.get(planId) === feed) this.feeds.delete(planId);
        this.handleFeedClosed(client, planId, generation, reason);
      },
    );
    this.feeds.set(planId, feed);
    try {
      await feed.start();
      if (generation === this.generation && client === this.activeClient) {
        this.resyncAttempts.set(planId, 0);
      }
    } catch (error) {
      if (this.feeds.get(planId) === feed) this.feeds.delete(planId);
      if (generation !== this.generation || client !== this.activeClient) return;
      if (error instanceof ConnectionError && error.code === "cursor_expired") {
        this.handleFeedClosed(client, planId, generation, "cursor_expired");
      } else {
        this.emit(
          "control",
          `[Plan ${planId}] Journal 구독 실패: ${error instanceof Error ? error.message : "알 수 없는 오류"}`,
        );
      }
    }
  }

  private handleFeedClosed(
    client: CoreClient,
    planId: string,
    generation: number,
    reason: JournalCloseReason,
  ): void {
    if (reason === "disconnected" || reason === "unsubscribed") return;
    const attempts = (this.resyncAttempts.get(planId) ?? 0) + 1;
    this.resyncAttempts.set(planId, attempts);
    if (attempts > 5) {
      this.emit(
        "control",
        `[Plan ${planId}] Journal 재동기화 한도에 도달했습니다 (${reason}). 상태를 새로 고쳐 주세요.`,
      );
      return;
    }
    this.emit(
      "control",
      `[Plan ${planId}] Journal 구독이 닫혔습니다 (${reason}). Snapshot을 다시 조회해 재구독합니다.`,
    );
    const delay =
      this.resyncBaseDelayMs <= 0
        ? 0
        : Math.min(this.resyncBaseDelayMs * attempts, 1000);
    const timer = setTimeout(() => {
      this.resyncTimers.delete(planId);
      void this.syncPlan(client, planId, generation);
    }, delay);
    timer.unref();
    this.resyncTimers.set(planId, timer);
  }

  applyEntry(planId: string, entry: JournalEntry): void {
    const snap = this.snapshots.get(planId);
    if (!snap) return;
    snap.cursor = Math.max(snap.cursor, entry.sequence);
    const payload = entry.payload;

    if (entry.kind === "plan-changed" && record(payload.plan)) {
      const plan = payload.plan as unknown as Plan;
      if (typeof plan.id === "string" && plan.id === planId) {
        snap.plan = plan;
        snap.status = "ready";
      }
    } else if (entry.kind === "task-changed" && record(payload.task)) {
      const task = payload.task as unknown as TaskRecord;
      if (record(task.spec) && typeof task.spec.id === "string") {
        const current = snap.tasks.get(task.spec.id);
        if (!current || task.stateVersion >= current.stateVersion) {
          snap.tasks.set(task.spec.id, task);
        }
      }
    } else if (entry.kind === "run-changed" && record(payload.run)) {
      const run = payload.run as unknown as RunRecord;
      if (typeof run.runId === "string") {
        const current = snap.runs.get(run.runId);
        if (!current || run.stateVersion >= current.stateVersion) {
          snap.runs.set(run.runId, run);
        }
      }
    } else if (entry.kind === "control") {
      const event = typeof payload.event === "string" ? payload.event : "unknown";
      if (event.startsWith("master-turn-")) {
        snap.lastMasterTurn = {
          event,
          messageId:
            typeof payload.messageId === "string"
              ? payload.messageId
              : undefined,
          runId: typeof payload.runId === "string" ? payload.runId : undefined,
          runStatus:
            typeof payload.runStatus === "string"
              ? payload.runStatus
              : undefined,
          error: typeof payload.error === "string" ? payload.error : undefined,
          recordedAt: entry.recordedAt,
        };
      } else if (event === "user-question-opened") {
        // `plans.inspect`의 개수에는 답하지 않은 질문이 들어 있습니다. 다음 조회 전까지 같은 기준으로 맞춥니다.
        snap.pendingInterventions += 1;
        this.emit("question", planId, formatControlEntry(planId, entry));
      } else if (event === "source-merge-requested") {
        snap.pendingInterventions += 1;
        // 마스터가 결정할 수 있는 반영은 사용자에게 따로 묻지 않습니다.
        if (payload.userOnly !== false) {
          this.emit("question", planId, formatControlEntry(planId, entry));
        }
      } else if (
        event === "user-question-answered" ||
        event === "source-merge-finished"
      ) {
        snap.pendingInterventions = Math.max(0, snap.pendingInterventions - 1);
        if (payload.status === "merged" || payload.status === "conflict") {
          this.emit("merge", planId, formatControlEntry(planId, entry));
        }
      }
      this.emit("control", formatControlEntry(planId, entry));
    } else if (entry.kind === "decision-applied") {
      const decisionKind =
        typeof payload.kind === "string" ? payload.kind : undefined;
      if (decisionKind) {
        this.emit(
          "control",
          `[Plan ${planId}] 마스터 결정 적용 (${decisionKind})`,
        );
      }
    }

    this.emit("entry", planId, entry);
    this.emit("change");
  }
}
