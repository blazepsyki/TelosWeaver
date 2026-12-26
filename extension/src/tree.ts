// Explorer TreeView for Plans -> Tasks -> Runs and Health (Spec §17; UI-01, UI-10, COMM-05, COMM-08).
import * as vscode from "vscode";
import type { ConnectionState, CoreConnection } from "./core";
import type { PlanSnapshot, PlanStore } from "./planStore";
import type { RnStatusResult } from "./generated/ApiRnStatusResult";
import type { RunRecord, TaskRecord } from "./generated/ApiPlansInspectResult";
import { RnReceiptEntry, formatReceiptItem } from "./rnReceipts";

export type TelosTreeNode =
  | { kind: "info"; label: string; description?: string; tooltip?: string }
  | { kind: "health-root" }
  | { kind: "health-item"; label: string; description?: string; tooltip?: string }
  | { kind: "rn-root"; description: string; tooltip: string }
  | { kind: "rn-receipt"; entry: RnReceiptEntry }
  | { kind: "plans-root" }
  | { kind: "plan"; snapshot: PlanSnapshot }
  | { kind: "task"; planId: string; task: TaskRecord; runs: RunRecord[] }
  | { kind: "run"; planId: string; taskId: string; run: RunRecord };

export function phaseName(state: ConnectionState): string {
  if (state.phase === "connected") {
    return state.health?.status === "ok"
      ? "연결됨"
      : `연결됨 (${state.health?.status ?? "확인 중"})`;
  }
  return {
    disconnected: "미연결",
    connecting: "연결 중",
    error: "연결 오류",
  }[state.phase];
}

function truncate(text: string, max = 60): string {
  const clean = text.replace(/\s+/g, " ").trim();
  return clean.length > max ? `${clean.slice(0, max - 1)}…` : clean;
}

/** Task의 대기 사유 또는 오류 요약을 생성합니다 (UI-01, §9.4). */
export function taskWaitOrError(
  task: TaskRecord,
  runs: RunRecord[],
): string | undefined {
  if (task.wait) {
    const targets = task.wait.waitingFor.join(", ");
    return targets
      ? `대기: ${targets} (복귀 ${task.wait.resumeStatus})`
      : `대기 (복귀 ${task.wait.resumeStatus})`;
  }
  if (task.status === "Failed") {
    const failedRun = [...runs]
      .reverse()
      .find((r) => r.status === "Failed" || r.outcome === "failed");
    return failedRun ? `오류 (Run ${failedRun.runId} 실패)` : "오류 (실패)";
  }
  if (task.status === "Blocked") return "차단됨 (선행 조건 또는 입력 문제)";
  if (task.status === "Interrupted") return "중단됨 (상태 확인 필요)";
  if (task.status === "NeedsReconciliation") return "재조정 필요";
  return undefined;
}

function cleanReason(
  value: string | null | undefined,
  max = 300,
): string | undefined {
  if (typeof value !== "string") return undefined;
  const clean = value.replace(/\s+/g, " ").trim();
  if (!clean) return undefined;
  return clean.length > max ? `${clean.slice(0, max - 1)}…` : clean;
}

function shortCommit(commit: string | null | undefined): string {
  if (typeof commit !== "string") return "-";
  const clean = commit.trim();
  if (!clean) return "-";
  return clean.length > 7 ? clean.slice(0, 7) : clean;
}

/** RN 상태·버전·Commit 및 비호환/Degraded 사유를 표시합니다 (COMM-08, UI-10). */
export function rnDisplay(
  rnStatus: RnStatusResult | undefined,
  componentRn?: { status: string; detail?: string | null },
): { description: string; tooltip: string } {
  if (rnStatus) {
    const reason =
      cleanReason(rnStatus.message, 300) ?? cleanReason(componentRn?.detail, 300);
    const shortReason =
      cleanReason(rnStatus.message, 80) ?? cleanReason(componentRn?.detail, 80);
    const h = rnStatus.health ?? undefined;
    if (rnStatus.available && h) {
      const fork = shortCommit(h.forkCommit);
      const upstream = shortCommit(h.upstreamCommit);
      const description =
        h.status === "degraded"
          ? `degraded · RPC ${h.rpcVersion} (${fork})${shortReason ? ` — ${shortReason}` : ""}`
          : `ok · RPC ${h.rpcVersion} (${fork})`;
      const tooltip = [
        `RN 상태: ${h.status}`,
        `RPC 버전: ${h.rpcVersion}`,
        `Host: ${h.hostId}`,
        `Fork Commit: ${fork}`,
        `Upstream Commit: ${upstream}`,
        reason ? `사유: ${reason}` : undefined,
      ]
        .filter((line): line is string => Boolean(line))
        .join("\n");
      return { description, tooltip };
    }
    if (rnStatus.available) {
      const statusLabel =
        componentRn?.status === "degraded" ? "degraded" : "ok";
      const description =
        statusLabel === "degraded"
          ? shortReason
            ? `degraded — ${shortReason}`
            : "degraded"
          : shortReason
            ? `ok (${shortReason})`
            : "ok";
      const tooltip = [
        `RN 상태: ${statusLabel}`,
        reason ? `사유: ${reason}` : undefined,
      ]
        .filter((line): line is string => Boolean(line))
        .join("\n");
      return { description, tooltip };
    }
    const description = shortReason
      ? `unavailable (${shortReason})`
      : "unavailable";
    const tooltipLines = ["RN을 현재 사용할 수 없습니다 (unavailable)."];
    if (reason) tooltipLines.push(`사유: ${reason}`);
    if (h) {
      tooltipLines.push(
        `RPC 버전: ${h.rpcVersion}`,
        `Host: ${h.hostId}`,
        `Fork Commit: ${shortCommit(h.forkCommit)}`,
        `Upstream Commit: ${shortCommit(h.upstreamCommit)}`,
      );
    }
    return { description, tooltip: tooltipLines.join("\n") };
  }
  if (componentRn) {
    const reason = cleanReason(componentRn.detail, 300);
    const shortReason = cleanReason(componentRn.detail, 80);
    const description =
      componentRn.status === "degraded"
        ? shortReason
          ? `degraded — ${shortReason}`
          : "degraded"
        : shortReason
          ? `${componentRn.status} (${shortReason})`
          : componentRn.status;
    const tooltip = reason
      ? `RN 상태: ${componentRn.status}\n사유: ${reason}`
      : `RN 상태: ${componentRn.status}`;
    return { description, tooltip };
  }
  return {
    description: "unavailable",
    tooltip: "RN 상태를 확인할 수 없습니다 (unavailable).",
  };
}

export class StatusTreeProvider
  implements vscode.TreeDataProvider<TelosTreeNode>
{
  private changed = new vscode.EventEmitter<TelosTreeNode | void>();
  readonly onDidChangeTreeData = this.changed.event;

  constructor(
    private readonly connection: CoreConnection,
    private readonly plans: PlanStore,
    private readonly getRnStatus: () => RnStatusResult | undefined,
    private readonly getRnReceipts: () => readonly RnReceiptEntry[] = () => [],
  ) {}

  refresh(): void {
    this.changed.fire();
  }

  getTreeItem(node: TelosTreeNode): vscode.TreeItem {
    const state = this.connection.state;
    switch (node.kind) {
      case "info": {
        const item = new vscode.TreeItem(node.label);
        item.description = node.description;
        if (node.tooltip) item.tooltip = node.tooltip;
        return item;
      }
      case "health-root": {
        const item = new vscode.TreeItem(
          "Health",
          vscode.TreeItemCollapsibleState.Expanded,
        );
        item.description = state.health
          ? `${state.health.status} · Core ${state.hello?.serverVersion ?? ""}`
          : "확인 중";
        item.contextValue = "telosHealth";
        return item;
      }
      case "health-item": {
        const item = new vscode.TreeItem(node.label);
        item.description = node.description;
        if (node.tooltip) item.tooltip = node.tooltip;
        return item;
      }
      case "rn-root": {
        const receipts = this.getRnReceipts();
        const item = new vscode.TreeItem(
          "rn",
          receipts.length > 0
            ? vscode.TreeItemCollapsibleState.Expanded
            : vscode.TreeItemCollapsibleState.None,
        );
        item.description = node.description;
        item.tooltip = node.tooltip;
        item.contextValue = "telosRn";
        return item;
      }
      case "rn-receipt": {
        const formatted = formatReceiptItem(node.entry);
        const item = new vscode.TreeItem(
          formatted.label,
          vscode.TreeItemCollapsibleState.None,
        );
        item.description = formatted.description;
        item.tooltip = formatted.tooltip;
        item.contextValue = "telosRnReceipt";
        return item;
      }
      case "plans-root": {
        const count = this.plans.allPlans().length;
        const item = new vscode.TreeItem(
          "Plans",
          vscode.TreeItemCollapsibleState.Expanded,
        );
        item.description = count > 0 ? `${count}개` : "없음";
        item.contextValue = "telosPlansRoot";
        return item;
      }
      case "plan": {
        const snap = node.snapshot;
        const label = snap.plan
          ? truncate(snap.plan.goal, 50)
          : snap.planId;
        const hasTasks = snap.tasks.size > 0;
        const item = new vscode.TreeItem(
          label,
          hasTasks
            ? vscode.TreeItemCollapsibleState.Expanded
            : vscode.TreeItemCollapsibleState.None,
        );
        if (snap.status === "ready" && snap.plan) {
          const pending =
            snap.pendingInterventions > 0
              ? ` · 개입 ${snap.pendingInterventions}`
              : "";
          item.description = `${snap.plan.status} · ${snap.planId}${pending}`;
          const lines = [
            `Plan: ${snap.planId}`,
            `상태: ${snap.plan.status} (rev ${snap.plan.revision}, epoch ${snap.plan.controllerEpoch})`,
            `목표: ${snap.plan.goal}`,
            `Journal 커서: ${snap.cursor}`,
          ];
          if (snap.lastMasterTurn) {
            lines.push(
              `최근 마스터 Turn: ${snap.lastMasterTurn.event} (${snap.lastMasterTurn.recordedAt})`,
            );
          }
          item.tooltip = lines.join("\n");
        } else if (snap.status === "not_found") {
          item.description = "not_found";
          item.tooltip = snap.errorMessage;
        } else if (snap.status === "error") {
          item.description = "조회 오류";
          item.tooltip = snap.errorMessage;
        } else {
          item.description = "조회 중";
        }
        item.contextValue = "telosPlan";
        return item;
      }
      case "task": {
        const { task, runs } = node;
        const providerModel = task.spec.agent.model
          ? `${task.spec.agent.provider}/${task.spec.agent.model}`
          : task.spec.agent.provider;
        const issue = taskWaitOrError(task, runs);
        const item = new vscode.TreeItem(
          `[${task.spec.agent.role}] ${truncate(task.spec.objective || task.spec.id, 44)}`,
          runs.length > 0
            ? vscode.TreeItemCollapsibleState.Expanded
            : vscode.TreeItemCollapsibleState.None,
        );
        item.description = [
          task.status,
          providerModel,
          task.spec.workspace.hostId,
          issue,
        ]
          .filter(Boolean)
          .join(" · ");
        item.tooltip = [
          `Task: ${task.spec.id} (rev ${task.spec.revision}, v${task.stateVersion})`,
          `상태: ${task.status}`,
          `역할: ${task.spec.agent.role} (${task.spec.type})`,
          `Provider/Model: ${providerModel}`,
          `Host: ${task.spec.workspace.hostId} (${task.spec.workspace.mode})`,
          issue ? `사유: ${issue}` : undefined,
        ]
          .filter(Boolean)
          .join("\n");
        item.contextValue = "telosTask";
        item.command = {
          command: "telosWeaver.inspectTask",
          title: "Task 상세 보기",
          arguments: [node],
        };
        return item;
      }
      case "run": {
        const { run } = node;
        const item = new vscode.TreeItem(
          `Run #${run.attempt} (${run.runId})`,
          vscode.TreeItemCollapsibleState.None,
        );
        item.description = [
          run.status,
          run.outcome ?? undefined,
          run.provider,
          run.sessionMode,
        ]
          .filter(Boolean)
          .join(" · ");
        item.tooltip = [
          `Run: ${run.runId}`,
          `Task: ${run.taskId} (rev ${run.taskRevision}, attempt ${run.attempt})`,
          `상태: ${run.status}${run.outcome ? ` (${run.outcome})` : ""}`,
          `Provider: ${run.provider} · Host: ${run.hostId} · Session: ${run.sessionMode}`,
          `시작: ${run.createdAt}${run.finishedAt ? `\n종료: ${run.finishedAt}` : ""}`,
        ].join("\n");
        item.contextValue = "telosRun";
        item.command = {
          command: "telosWeaver.watchRun",
          title: "Run 출력 구독",
          arguments: [node],
        };
        return item;
      }
    }
  }

  getChildren(element?: TelosTreeNode): TelosTreeNode[] {
    const state = this.connection.state;
    if (!element) {
      // Spec §2.1/§17, G3 finding 3: never render retained Health, identity, or Plans when not connected.
      if (state.phase !== "connected") {
        return [
          { kind: "info", label: "연결", description: phaseName(state) },
          ...(state.root
            ? [{ kind: "info" as const, label: "프로젝트 경로", description: state.root }]
            : []),
          ...(state.message
            ? [{ kind: "info" as const, label: "진단", description: state.message }]
            : []),
        ];
      }
      return [
        { kind: "info", label: "연결", description: phaseName(state) },
        ...(state.root
          ? [{ kind: "info" as const, label: "프로젝트 경로", description: state.root }]
          : []),
        { kind: "health-root" },
        { kind: "plans-root" },
      ];
    }

    if (state.phase !== "connected") return [];

    if (element.kind === "health-root") {
      const rows: TelosTreeNode[] = [];
      if (state.hello) {
        rows.push(
          { kind: "health-item", label: "Core", description: state.hello.serverVersion },
          { kind: "health-item", label: "Project", description: state.hello.projectId },
          { kind: "health-item", label: "Host", description: state.hello.hostId },
          {
            kind: "health-item",
            label: "Scope",
            description: state.hello.scope?.kind ?? "unknown",
          },
        );
      }
      const components = state.health?.components ?? [];
      let componentRn: { status: string; detail?: string | null } | undefined;
      for (const c of components) {
        if (c.name === "rn") {
          componentRn = c;
          continue;
        }
        rows.push({
          kind: "health-item",
          label: c.name,
          description: c.detail ? `${c.status} (${c.detail})` : c.status,
          tooltip: c.detail ? `${c.name}: ${c.status} (${c.detail})` : `${c.name}: ${c.status}`,
        });
      }
      const rn = rnDisplay(this.getRnStatus(), componentRn);
      rows.push({
        kind: "rn-root",
        description: rn.description,
        tooltip: rn.tooltip,
      });
      return rows;
    }

    if (element.kind === "rn-root") {
      return this.getRnReceipts().map((entry) => ({
        kind: "rn-receipt",
        entry,
      }));
    }

    if (element.kind === "plans-root") {
      const plans = this.plans.allPlans();
      if (plans.length === 0) {
        return [
          {
            kind: "info",
            label: "등록된 Plan 없음",
            description: "새 Plan 만들기 또는 Plan 열기",
          },
        ];
      }
      return plans.map((snapshot) => ({ kind: "plan", snapshot }));
    }

    if (element.kind === "plan") {
      const snap = element.snapshot;
      const tasks = Array.from(snap.tasks.values()).sort((a, b) => {
        const aMaster = a.spec.agent.role === "master" ? 0 : 1;
        const bMaster = b.spec.agent.role === "master" ? 0 : 1;
        if (aMaster !== bMaster) return aMaster - bMaster;
        return a.createdAt.localeCompare(b.createdAt) || a.spec.id.localeCompare(b.spec.id);
      });
      const runsByTask = new Map<string, RunRecord[]>();
      for (const run of snap.runs.values()) {
        const list = runsByTask.get(run.taskId) ?? [];
        list.push(run);
        runsByTask.set(run.taskId, list);
      }
      for (const list of runsByTask.values()) {
        list.sort(
          (a, b) =>
            a.taskRevision - b.taskRevision ||
            a.attempt - b.attempt ||
            a.createdAt.localeCompare(b.createdAt),
        );
      }
      return tasks.map((task) => ({
        kind: "task",
        planId: snap.planId,
        task,
        runs: runsByTask.get(task.spec.id) ?? [],
      }));
    }

    if (element.kind === "task") {
      return element.runs.map((run) => ({
        kind: "run",
        planId: element.planId,
        taskId: element.task.spec.id,
        run,
      }));
    }

    return [];
  }

  dispose(): void {
    this.changed.dispose();
  }
}
