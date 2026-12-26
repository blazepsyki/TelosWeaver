// In-memory recent RN delivery receipts (Spec §12.2, §17; COMM-05, DELEG-09).
import type {
  DeliveryReceiptStatus,
  RnSendResult,
} from "./generated/ApiRnSendResult";

export const MAX_RN_RECEIPTS = 20;

export interface RnReceiptEntry {
  messageId: string;
  status?: DeliveryReceiptStatus;
  reason?: string;
  updatedAt?: string;
  recordedAt: string;
}

function cleanText(
  text: string | null | undefined,
  max = 300,
): string | undefined {
  if (typeof text !== "string") return undefined;
  const normalized = text.replace(/\s+/g, " ").trim();
  if (!normalized) return undefined;
  return normalized.length > max
    ? `${normalized.slice(0, max - 1)}…`
    : normalized;
}

/** 전송 접수와 전달 Receipt 상태를 구분해 안내합니다. 어떤 상태도 Task 종료·성공을 뜻하지 않습니다 (COMM-05, DELEG-09). */
export function formatRnSendSummary(result: RnSendResult): string {
  const messageId = result.message.messageId;
  const receipt = result.receipt;
  if (!receipt) {
    return `접수됨 (${messageId}) · Receipt 상태: 미수신`;
  }
  const reason = cleanText(receipt.reason, 200);
  return reason
    ? `접수됨 (${messageId}) · Receipt 상태: ${receipt.status} · 사유: ${reason}`
    : `접수됨 (${messageId}) · Receipt 상태: ${receipt.status}`;
}

/** TreeView RN 노드 하위 Receipt 항목의 표시 텍스트를 생성합니다 (COMM-05, DELEG-09). */
export function formatReceiptItem(entry: RnReceiptEntry): {
  label: string;
  description: string;
  tooltip: string;
} {
  const label = entry.messageId.slice(0, 8);
  const statusText = entry.status ?? "미수신";
  const shortReason = cleanText(entry.reason, 60);
  const description = shortReason
    ? `${statusText} · ${shortReason}`
    : statusText;
  const fullReason = cleanText(entry.reason, 300);
  const tooltip = [
    `메시지 ID: ${entry.messageId}`,
    `Receipt 상태: ${statusText}`,
    fullReason ? `사유: ${fullReason}` : undefined,
    entry.updatedAt ? `갱신 시각: ${entry.updatedAt}` : undefined,
    "전달 Receipt는 메시지 전달 상태만 표시합니다.",
  ]
    .filter((line): line is string => Boolean(line))
    .join("\n");
  return { label, description, tooltip };
}

/** 최근 전송 Receipt를 메모리에만 최대 20개 유지합니다 (COMM-05). */
export class RnReceiptLog {
  private entries: RnReceiptEntry[] = [];

  constructor(private readonly maxEntries = MAX_RN_RECEIPTS) {}

  record(
    result: RnSendResult,
    recordedAt = new Date().toISOString(),
  ): RnReceiptEntry {
    const entry: RnReceiptEntry = {
      messageId: result.message.messageId,
      status: result.receipt?.status,
      reason: cleanText(result.receipt?.reason, 300),
      updatedAt: result.receipt?.updatedAt,
      recordedAt,
    };
    const limit = Math.max(1, this.maxEntries);
    this.entries = [
      entry,
      ...this.entries.filter((item) => item.messageId !== entry.messageId),
    ].slice(0, limit);
    return entry;
  }

  list(): readonly RnReceiptEntry[] {
    return this.entries;
  }

  clear(): void {
    this.entries = [];
  }
}
