// Bounded Local Core API 1.0 transport and generated-type validators (Spec §3.3, §17; H0 D13, REQ1-007).
import { EventEmitter } from "node:events";
import { createConnection, Socket } from "node:net";
import type { ApiMethod, ApiRequest } from "./generated/ApiRequest";
import type { ApiErrorCode, ApiResponse } from "./generated/ApiResponse";
import type { ApiNotification } from "./generated/ApiNotification";
import type { HelloResult } from "./generated/ApiHelloResult";
import type { HealthResult } from "./generated/ApiHealthResult";
import type { AcceptedResult } from "./generated/ApiAcceptedResult";
import type { ArtifactsReadParams } from "./generated/ApiArtifactsReadParams";
import type { ArtifactsReadResult } from "./generated/ApiArtifactsReadResult";
import type { InterventionsAnswerParams } from "./generated/ApiInterventionsAnswerParams";
import type { InterventionsListResult } from "./generated/ApiInterventionsListResult";
import type { JournalSubscribeParams } from "./generated/ApiJournalSubscribeParams";
import type { JournalSubscribeResult } from "./generated/ApiJournalSubscribeResult";
import type { PlanRef } from "./generated/ApiPlanRef";
import type { PlansCancelParams } from "./generated/ApiPlansCancelParams";
import type { PlansCreateParams } from "./generated/ApiPlansCreateParams";
import type { PlansCreateResult } from "./generated/ApiPlansCreateResult";
import type { PlansInspectResult } from "./generated/ApiPlansInspectResult";
import type { PlansMessageParams } from "./generated/ApiPlansMessageParams";
import type { PlansMessageResult } from "./generated/ApiPlansMessageResult";
import type { RnSendParams } from "./generated/ApiRnSendParams";
import type { RnSendResult } from "./generated/ApiRnSendResult";
import type { RnStatusResult } from "./generated/ApiRnStatusResult";
import { receiptStatuses } from "./generated/receiptStatuses";
import type { RunsCancelParams } from "./generated/ApiRunsCancelParams";
import type { RunsCancelResult } from "./generated/ApiRunsCancelResult";
import type { RunsInspectResult } from "./generated/ApiRunsInspectResult";
import type { RunRef } from "./generated/ApiRunRef";
import type { SubscriptionRef } from "./generated/ApiSubscriptionRef";
import type { TaskRef } from "./generated/ApiTaskRef";
import type { TasksCancelParams } from "./generated/ApiTasksCancelParams";
import type { TasksInspectResult } from "./generated/ApiTasksInspectResult";

export const PROTOCOL_VERSION = "1.0";
export const MAX_FRAME_BYTES = 1024 * 1024;
export const MAX_ARTIFACT_READ_BYTES = 512 * 1024;

export class ConnectionError extends Error {
  constructor(
    public readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

export function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

function apiErrorMessage(code: ApiErrorCode | string): string {
  // Never reflect raw server error messages or details into user-visible text (SAFE-04).
  switch (code) {
    case "unauthenticated":
      return "Core 인증에 실패했습니다.";
    case "forbidden":
      return "현재 연결 범위에서는 이 요청을 수행할 수 없습니다.";
    case "frame_too_large":
      return "요청 또는 응답 프레임 크기가 상한을 초과했습니다.";
    case "invalid_request":
      return "요청 형식이 올바르지 않습니다.";
    case "unsupported_method":
      return "현재 Core에서는 이 기능을 지원하지 않습니다 (unsupported_method).";
    case "unsupported_protocol_version":
      return "Core API 버전이 호환되지 않습니다.";
    case "not_found":
      return "요청한 대상을 찾을 수 없습니다.";
    case "conflict":
      return "요청이 현재 상태 또는 멱등 키와 충돌했습니다.";
    case "unavailable":
      return "필요한 구성 요소를 지금 사용할 수 없습니다 (unavailable).";
    case "cursor_expired":
      return "구독 커서가 보존 범위를 벗어났습니다. 상태를 다시 조회해 주세요.";
    case "internal":
      return "Core 내부 오류가 발생했습니다.";
    default:
      return "Core가 요청을 거부했습니다.";
  }
}

/**
 * `plans.create`의 권한 거부 사유입니다 (Spec §17, SB-30). Core의 문장은 그대로 보여 주지 않고(SAFE-04),
 * 정해진 설정 항목과 짧은 식별자만 확인해 안내 문장을 만듭니다.
 */
function permissionMessage(details: unknown): string | undefined {
  if (
    !record(details) ||
    details.kind !== "permission" ||
    typeof details.setting !== "string"
  ) {
    return undefined;
  }
  const file =
    process.platform === "win32"
      ? "%APPDATA%\\telos-weaver\\config.toml"
      : "~/.config/telos-weaver/config.toml";
  if (details.setting === "config" || details.setting === "permissions") {
    return `TelosWeaver 설정을 읽지 못해 Plan을 만들지 않았습니다. 설정 파일(${file}, 프로젝트의 .telos-weaver/config.toml)을 확인해 주세요.`;
  }
  if (
    !/^(permissions\.(providers|hostIds|workspaceModes|writableWorkspaceIds)|providers\.[\w-]{1,32}\.models|budgetProfiles)$/.test(
      details.setting,
    )
  ) {
    return undefined;
  }
  const role = details.role === "worker" ? "작업 에이전트" : "마스터";
  const value =
    typeof details.value === "string" && /^[\w.:-]{1,64}$/.test(details.value)
      ? ` "${details.value}"`
      : " 필요한 값";
  return `${role}를 실행할 권한이 없어 Plan을 만들지 않았습니다. 설정 파일(${file})의 ${details.setting}에${value} 항목을 추가해 주세요. 프로젝트 설정에서 권한을 좁혔다면 그 설정도 확인해 주세요.`;
}

export function helloResult(value: unknown): HelloResult {
  if (
    !record(value) ||
    [
      "serverVersion",
      "protocolVersion",
      "projectId",
      "hostId",
      "connectionId",
    ].some((k) => !isNonEmptyString(value[k]))
  ) {
    throw new ConnectionError(
      "protocol",
      "Core 인증 응답 형식이 잘못됐습니다.",
    );
  }
  if (value.protocolVersion !== PROTOCOL_VERSION) {
    throw new ConnectionError("version", "Core API 버전이 호환되지 않습니다.");
  }
  // Phase 1 API 1.0 requires an explicit `client` connection scope (§17, SAFE-08).
  const scope = value.scope;
  if (!record(scope) || scope.kind !== "client") {
    throw new ConnectionError(
      "scope",
      "Core 연결 범위가 client가 아닙니다. 프로젝트 API 토큰을 확인해 주세요.",
    );
  }
  return value as unknown as HelloResult;
}

export function healthResult(value: unknown): HealthResult {
  const status = (v: unknown) =>
    v === "ok" || v === "degraded" || v === "unavailable";
  if (
    !record(value) ||
    !status(value.status) ||
    typeof value.serverVersion !== "string" ||
    !Array.isArray(value.components) ||
    value.components.length > 128 ||
    value.components.some(
      (c) =>
        !record(c) ||
        typeof c.name !== "string" ||
        !status(c.status) ||
        (c.detail !== undefined &&
          c.detail !== null &&
          typeof c.detail !== "string"),
    )
  ) {
    throw new ConnectionError(
      "protocol",
      "Core Health 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as HealthResult;
}

export function rnStatusResult(value: unknown): RnStatusResult {
  if (!record(value) || typeof value.available !== "boolean") {
    throw new ConnectionError(
      "protocol",
      "RN 상태 응답 형식이 잘못됐습니다.",
    );
  }
  if (
    value.message !== undefined &&
    value.message !== null &&
    typeof value.message !== "string"
  ) {
    throw new ConnectionError(
      "protocol",
      "RN 상태 응답 형식이 잘못됐습니다.",
    );
  }
  if (value.health !== undefined && value.health !== null) {
    const h = value.health;
    if (
      !record(h) ||
      (h.status !== "ok" && h.status !== "degraded") ||
      typeof h.rpcVersion !== "string" ||
      typeof h.hostId !== "string" ||
      typeof h.forkCommit !== "string" ||
      typeof h.upstreamCommit !== "string"
    ) {
      throw new ConnectionError(
        "protocol",
        "RN Health 응답 형식이 잘못됐습니다.",
      );
    }
  }
  return value as unknown as RnStatusResult;
}

export function rnSendResult(value: unknown): RnSendResult {
  if (
    !record(value) ||
    !record(value.message) ||
    !isNonEmptyString(value.message.messageId)
  ) {
    throw new ConnectionError(
      "protocol",
      "RN 전송 응답 형식이 잘못됐습니다.",
    );
  }
  if (value.receipt !== undefined && value.receipt !== null) {
    const r = value.receipt;
    if (
      !record(r) ||
      !isNonEmptyString(r.messageId) ||
      !receiptStatuses.some((status) => status === r.status) ||
      typeof r.updatedAt !== "string" ||
      (r.reason !== undefined &&
        r.reason !== null &&
        typeof r.reason !== "string")
    ) {
      throw new ConnectionError(
        "protocol",
        "RN Receipt 응답 형식이 잘못됐습니다.",
      );
    }
  }
  return value as unknown as RnSendResult;
}

export function plansCreateResult(value: unknown): PlansCreateResult {
  if (
    !record(value) ||
    !isNonEmptyString(value.planId) ||
    !isNonEmptyString(value.masterTaskId)
  ) {
    throw new ConnectionError(
      "protocol",
      "Plan 생성 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as PlansCreateResult;
}

export function plansMessageResult(value: unknown): PlansMessageResult {
  if (!record(value) || !isNonEmptyString(value.messageId)) {
    throw new ConnectionError(
      "protocol",
      "Plan 메시지 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as PlansMessageResult;
}

export function acceptedResult(value: unknown): AcceptedResult {
  if (
    !record(value) ||
    !isNonEmptyString(value.requestId) ||
    typeof value.accepted !== "boolean"
  ) {
    throw new ConnectionError(
      "protocol",
      "요청 접수 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as AcceptedResult;
}

export function plansInspectResult(value: unknown): PlansInspectResult {
  if (
    !record(value) ||
    !record(value.plan) ||
    !isNonEmptyString(value.plan.id) ||
    !Array.isArray(value.tasks) ||
    !Array.isArray(value.runs) ||
    !Number.isSafeInteger(value.pendingInterventions) ||
    (value.pendingInterventions as number) < 0 ||
    !Number.isSafeInteger(value.cursor) ||
    (value.cursor as number) < 0
  ) {
    throw new ConnectionError(
      "protocol",
      "Plan 조회 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as PlansInspectResult;
}

export function tasksInspectResult(value: unknown): TasksInspectResult {
  if (
    !record(value) ||
    !record(value.task) ||
    !record(value.task.spec) ||
    !isNonEmptyString(value.task.spec.id) ||
    !Array.isArray(value.runs) ||
    !Array.isArray(value.results) ||
    !Array.isArray(value.artifacts) ||
    !Array.isArray(value.validations) ||
    !Array.isArray(value.approvals) ||
    !Array.isArray(value.snapshots) ||
    !Array.isArray(value.diffs) ||
    !Number.isSafeInteger(value.cursor) ||
    (value.cursor as number) < 0
  ) {
    throw new ConnectionError(
      "protocol",
      "Task 상세 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as TasksInspectResult;
}

export function artifactsReadResult(value: unknown): ArtifactsReadResult {
  if (
    !record(value) ||
    typeof value.contentType !== "string" ||
    !Number.isSafeInteger(value.totalBytes) ||
    (value.totalBytes as number) < 0 ||
    !Number.isSafeInteger(value.offset) ||
    (value.offset as number) < 0 ||
    typeof value.dataBase64 !== "string" ||
    typeof value.eof !== "boolean"
  ) {
    throw new ConnectionError(
      "protocol",
      "Artifact 읽기 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as ArtifactsReadResult;
}

export function interventionsListResult(
  value: unknown,
): InterventionsListResult {
  if (
    !record(value) ||
    !Array.isArray(value.interventions) ||
    value.interventions.some(
      (item) =>
        !record(item) ||
        !isNonEmptyString(item.interventionId) ||
        !isNonEmptyString(item.planId) ||
        (item.kind !== "question" && item.kind !== "approval") ||
        typeof item.summary !== "string" ||
        typeof item.reason !== "string" ||
        !Array.isArray(item.options) ||
        (item.targets !== undefined &&
          (!Array.isArray(item.targets) ||
            item.targets.some(
              (target) =>
                !record(target) ||
                !isNonEmptyString(target.artifactId) ||
                !isNonEmptyString(target.versionId),
            ))) ||
        typeof item.createdAt !== "string",
    )
  ) {
    throw new ConnectionError(
      "protocol",
      "개입 목록 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as InterventionsListResult;
}

export function runsInspectResult(value: unknown): RunsInspectResult {
  if (
    !record(value) ||
    !isNonEmptyString(value.runId) ||
    !isNonEmptyString(value.status) ||
    !Number.isSafeInteger(value.lastSequence) ||
    (value.lastSequence as number) < 0
  ) {
    throw new ConnectionError(
      "protocol",
      "Run 조회 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as RunsInspectResult;
}

export function runsCancelResult(value: unknown): RunsCancelResult {
  if (!record(value) || typeof value.accepted !== "boolean") {
    throw new ConnectionError(
      "protocol",
      "Run 취소 응답 형식이 잘못됐습니다.",
    );
  }
  return value as unknown as RunsCancelResult;
}

type Pending = {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  timer: NodeJS.Timeout;
};

export class CoreClient extends EventEmitter {
  private buffer = Buffer.alloc(0);
  private pending = new Map<string, Pending>();
  private serial = 0;
  private ended = false;
  private constructor(
    private socket: Socket,
    private timeoutMs: number,
  ) {
    super();
    socket.on("data", (data) => this.receive(data));
    socket.on("error", () =>
      this.finish(
        new ConnectionError("unavailable", "Core 연결이 끊어졌습니다."),
      ),
    );
    socket.on("close", () =>
      this.finish(
        this.buffer.length
          ? new ConnectionError(
              "protocol",
              "완성되지 않은 Core 프레임에서 연결이 종료됐습니다.",
            )
          : new ConnectionError("unavailable", "Core 연결이 종료됐습니다."),
      ),
    );
  }

  static connect(endpoint: string, timeoutMs = 5000): Promise<CoreClient> {
    return new Promise((resolve, reject) => {
      const socket = createConnection(endpoint);
      const timer = setTimeout(() => {
        socket.destroy();
        reject(
          new ConnectionError("timeout", "Core 연결 시간이 초과됐습니다."),
        );
      }, timeoutMs);
      const failed = (error: NodeJS.ErrnoException) => {
        clearTimeout(timer);
        socket.destroy();
        reject(
          ["EACCES", "EPERM"].includes(error.code ?? "")
            ? new ConnectionError(
                "authentication",
                "Core 연결 권한이 없습니다.",
              )
            : new ConnectionError(
                "unavailable",
                "실행 중인 Core에 연결할 수 없습니다.",
              ),
        );
      };
      socket.once("error", failed);
      socket.once("connect", () => {
        clearTimeout(timer);
        socket.removeListener("error", failed);
        resolve(new CoreClient(socket, timeoutMs));
      });
    });
  }

  request(
    method: ApiMethod,
    params: unknown,
    accepted?: (result: unknown) => void,
  ): Promise<unknown> {
    if (this.ended) {
      return Promise.reject(
        new ConnectionError("unavailable", "Core 연결이 없습니다."),
      );
    }
    if (this.pending.size >= 32) {
      return Promise.reject(
        new ConnectionError("limit", "대기 요청 상한에 도달했습니다."),
      );
    }
    const requestId = `ext-${++this.serial}`;
    const request: ApiRequest = {
      protocolVersion: PROTOCOL_VERSION,
      requestId,
      method,
      params,
    };
    const frame = Buffer.from(JSON.stringify(request) + "\n");
    if (frame.length - 1 > MAX_FRAME_BYTES) {
      return Promise.reject(
        new ConnectionError("limit", "요청 프레임이 너무 큽니다."),
      );
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(
        () =>
          this.finish(
            new ConnectionError("timeout", "Core 응답 시간이 초과됐습니다."),
          ),
        this.timeoutMs,
      );
      this.pending.set(requestId, {
        resolve: (result) => {
          // Bind subscription IDs before parsing same-chunk notifications (§17, REQ-016).
          try {
            accepted?.(result);
            resolve(result);
          } catch (error) {
            reject(error);
          }
        },
        reject,
        timer,
      });
      this.socket.write(frame, (error) => {
        if (error) {
          this.finish(
            new ConnectionError(
              "unavailable",
              "Core 요청을 전송하지 못했습니다.",
            ),
          );
        }
      });
    });
  }

  // --- Typed Phase 1 Local Core API 1.0 helpers (Spec §17, H0 D13) ---

  async health(): Promise<HealthResult> {
    return healthResult(await this.request("core.health", {}));
  }

  async rnStatus(): Promise<RnStatusResult> {
    return rnStatusResult(await this.request("rn.status", {}));
  }

  async rnSend(params: RnSendParams): Promise<RnSendResult> {
    return rnSendResult(await this.request("rn.send", params));
  }

  async createPlan(params: PlansCreateParams): Promise<PlansCreateResult> {
    return plansCreateResult(await this.request("plans.create", params));
  }

  async inspectPlan(params: PlanRef): Promise<PlansInspectResult> {
    return plansInspectResult(await this.request("plans.inspect", params));
  }

  async cancelPlan(params: PlansCancelParams): Promise<AcceptedResult> {
    return acceptedResult(await this.request("plans.cancel", params));
  }

  async sendPlanMessage(
    params: PlansMessageParams,
  ): Promise<PlansMessageResult> {
    return plansMessageResult(await this.request("plans.message", params));
  }

  async inspectTask(params: TaskRef): Promise<TasksInspectResult> {
    return tasksInspectResult(await this.request("tasks.inspect", params));
  }

  async cancelTask(params: TasksCancelParams): Promise<AcceptedResult> {
    return acceptedResult(await this.request("tasks.cancel", params));
  }

  async readArtifact(
    params: ArtifactsReadParams,
  ): Promise<ArtifactsReadResult> {
    return artifactsReadResult(await this.request("artifacts.read", params));
  }

  async listInterventions(params: PlanRef): Promise<InterventionsListResult> {
    return interventionsListResult(
      await this.request("interventions.list", params),
    );
  }

  async answerIntervention(
    params: InterventionsAnswerParams,
  ): Promise<AcceptedResult> {
    return acceptedResult(await this.request("interventions.answer", params));
  }

  async subscribeJournal(
    params: JournalSubscribeParams,
    accepted?: (result: JournalSubscribeResult) => void,
  ): Promise<JournalSubscribeResult> {
    const raw = await this.request("journal.subscribe", params, (result) => {
      if (
        !record(result) ||
        typeof result.subscriptionId !== "string" ||
        !result.subscriptionId
      ) {
        throw new ConnectionError(
          "protocol",
          "Journal 구독 응답이 잘못됐습니다.",
        );
      }
      accepted?.(result as unknown as JournalSubscribeResult);
    });
    return raw as JournalSubscribeResult;
  }

  async unsubscribeJournal(params: SubscriptionRef): Promise<void> {
    await this.request("journal.unsubscribe", params);
  }

  async inspectRun(params: RunRef): Promise<RunsInspectResult> {
    return runsInspectResult(await this.request("runs.inspect", params));
  }

  async cancelRun(params: RunsCancelParams): Promise<RunsCancelResult> {
    return runsCancelResult(await this.request("runs.cancel", params));
  }

  private receive(data: Buffer): void {
    try {
      let start = 0;
      while (start < data.length) {
        const end = data.indexOf(10, start);
        const piece = data.subarray(start, end < 0 ? data.length : end);
        if (this.buffer.length + piece.length > MAX_FRAME_BYTES) {
          throw new ConnectionError(
            "protocol",
            "Core 프레임 크기 상한을 초과했습니다.",
          );
        }
        this.buffer = Buffer.concat([this.buffer, piece]);
        if (end < 0) return;
        const line = new TextDecoder("utf-8", { fatal: true }).decode(
          this.buffer,
        );
        this.buffer = Buffer.alloc(0);
        this.message(JSON.parse(line));
        start = end + 1;
      }
    } catch (error) {
      this.finish(
        error instanceof ConnectionError
          ? error
          : new ConnectionError("protocol", "Core 프레임 형식이 잘못됐습니다."),
      );
    }
  }

  private message(value: unknown): void {
    if (!record(value) || value.protocolVersion !== PROTOCOL_VERSION) {
      throw new ConnectionError(
        "version",
        "Core API 버전이 호환되지 않습니다.",
      );
    }
    if (typeof value.requestId === "string") {
      if ("result" in value === "error" in value) {
        throw new ConnectionError("protocol", "Core 응답 형식이 잘못됐습니다.");
      }
      const response = value as unknown as ApiResponse;
      const pending = this.pending.get(response.requestId);
      if (!pending) {
        throw new ConnectionError(
          "protocol",
          "Core 응답의 요청 ID가 일치하지 않습니다.",
        );
      }
      if (
        "error" in response &&
        (!record(response.error) || typeof response.error.code !== "string")
      ) {
        throw new ConnectionError("protocol", "Core 오류 형식이 잘못됐습니다.");
      }
      this.pending.delete(response.requestId);
      clearTimeout(pending.timer);
      if ("error" in response) {
        pending.reject(
          new ConnectionError(
            response.error.code,
            permissionMessage(response.error.details) ??
              apiErrorMessage(response.error.code),
          ),
        );
      } else {
        pending.resolve(response.result);
      }
    } else if (
      (value.method === "runs.event" ||
        value.method === "runs.subscriptionClosed" ||
        value.method === "journal.entry") &&
      record(value.params)
    ) {
      this.emit("notification", value as unknown as ApiNotification);
    } else {
      throw new ConnectionError("protocol", "알 수 없는 Core 메시지입니다.");
    }
  }

  close(): void {
    this.finish(
      new ConnectionError("disconnected", "Core 연결을 해제했습니다."),
    );
  }

  private finish(error: ConnectionError): void {
    if (this.ended) return;
    this.ended = true;
    this.socket.destroy();
    this.buffer = Buffer.alloc(0);
    for (const pending of this.pending.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.pending.clear();
    this.emit("closed", error);
  }
}
