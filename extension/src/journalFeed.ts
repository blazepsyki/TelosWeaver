// Live Journal subscription over Local Core API 1.0 (Spec §14.3, §17; UI-07).
import { CoreClient, ConnectionError, record } from "./client";
import type { ApiNotification } from "./generated/ApiNotification";
import type { JournalEntry } from "./generated/ApiJournalEntryParams";
import type { SubscriptionCloseReason } from "./generated/ApiSubscriptionClosedParams";
import { journalKinds } from "./generated/journalKinds";

export type JournalCloseReason =
  | SubscriptionCloseReason
  | "cursor_expired"
  | "disconnected"
  | "protocol";

export function parseJournalEntry(value: unknown): JournalEntry {
  if (
    !record(value) ||
    !Number.isSafeInteger(value.sequence) ||
    (value.sequence as number) <= 0 ||
    typeof value.recordedAt !== "string" ||
    !record(value.scope) ||
    !journalKinds.some((kind) => kind === value.kind) ||
    !Number.isSafeInteger(value.entityVersion) ||
    (value.entityVersion as number) < 0 ||
    !record(value.payload)
  ) {
    throw new ConnectionError("protocol", "Journal 항목 형식이 잘못됐습니다.");
  }
  return value as unknown as JournalEntry;
}

export class JournalFeed {
  private id: string | undefined;
  private cursor: number;
  private disposed = false;
  private started = false;

  constructor(
    private client: CoreClient,
    private planId: string | undefined,
    afterSequence: number,
    private onEntry: (entry: JournalEntry) => void,
    private onClosed: (reason: JournalCloseReason) => void,
  ) {
    this.cursor = afterSequence;
  }

  get lastSequence(): number {
    return this.cursor;
  }

  async start(): Promise<void> {
    if (this.started || this.disposed) {
      throw new ConnectionError(
        "configuration",
        "이미 시작하거나 종료한 Journal 구독입니다.",
      );
    }
    this.started = true;
    this.client.on("notification", this.receive);
    this.client.on("closed", this.handleClientClosed);
    try {
      // Core acknowledges before replay; bind synchronously without speculative queues (§17, REQ-016).
      await this.client.subscribeJournal(
        this.planId
          ? { planId: this.planId, afterSequence: this.cursor }
          : { afterSequence: this.cursor },
        (result) => {
          if (this.disposed) {
            void this.client
              .unsubscribeJournal({ subscriptionId: result.subscriptionId })
              .catch(() => {});
            return;
          }
          this.id = result.subscriptionId;
        },
      );
    } catch (error) {
      this.cleanup(false);
      throw error;
    }
  }

  private receive = (notification: ApiNotification): void => {
    if (this.disposed) return;
    const params = notification.params;
    if (!this.id || !record(params) || params.subscriptionId !== this.id) return;
    try {
      if (notification.method === "journal.entry") {
        const entry = parseJournalEntry(params.entry);
        // `plans.inspect` captures the cursor before reading state, so already-applied entries may replay (§17).
        if (entry.sequence <= this.cursor) return;
        this.cursor = entry.sequence;
        this.onEntry(entry);
      } else if (notification.method === "runs.subscriptionClosed") {
        if (
          !Number.isSafeInteger(params.lastSequence) ||
          (params.lastSequence as number) < 0 ||
          typeof params.reason !== "string"
        ) {
          throw new ConnectionError(
            "protocol",
            "Journal 종료 커서가 잘못됐습니다.",
          );
        }
        const reason = params.reason as SubscriptionCloseReason;
        this.cleanup(false);
        if (reason !== "unsubscribed") {
          this.onClosed(reason);
        }
      }
    } catch {
      this.cleanup(true);
      this.onClosed("protocol");
    }
  };

  private handleClientClosed = (): void => {
    if (this.disposed) return;
    this.cleanup(false);
    this.onClosed("disconnected");
  };

  dispose(): void {
    this.cleanup(true);
  }

  private cleanup(unsubscribe: boolean): void {
    if (this.disposed) return;
    this.disposed = true;
    this.client.removeListener("notification", this.receive);
    this.client.removeListener("closed", this.handleClientClosed);
    const id = this.id;
    this.id = undefined;
    if (unsubscribe && id) {
      void this.client.unsubscribeJournal({ subscriptionId: id }).catch(() => {});
    }
  }
}
